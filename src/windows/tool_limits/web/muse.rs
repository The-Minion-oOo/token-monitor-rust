//! The weekly allowance of muse.ai. The page has no fixed address for it: its scripts hold
//! the ID of the action that answers, and every release of the site changes that ID.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::super::readings::{Amount, Reading, Snapshot, balance, meter, plan_name};
use super::{Error, http};

pub(super) const HOST: &str = "muse.ai";
const ORIGIN: &str = "https://muse.ai";
const ACTION: &str = "\"fetchSubscriptionAction\"";
const SCRIPT_LIMIT: usize = 4 * 1024 * 1024;
const SCRIPTS_LIMIT: usize = 12 * 1024 * 1024;
const PAGE_SCRIPTS: usize = 192;
const SETTINGS_SCRIPTS: usize = 32;
const AT_ONCE: usize = 8;
const DEADLINE: Duration = Duration::from_secs(20);
const WEEK: f64 = 10_080.0;
/// Without a session the site sends its signed-out page, and a bot check isn't about the session.
const SIGNS: http::Signs = &[
    ("cf-mitigated", "challenge", 503),
    ("x-matched-path", "/oidc/logged-out", 401),
];

/// The ID that answered last. It is the same for everyone and isn't saved.
static FOUND: Mutex<Option<String>> = Mutex::new(None);

pub(super) fn check(cookie: &str, cancel: &AtomicBool) -> Result<Snapshot, Error> {
    let send = |route: &str, method: http::Method<'_>, headers: &[(&str, &str)]| {
        http::request_page(HOST, route, method, headers, SCRIPT_LIMIT, SIGNS)
    };
    check_with(cookie, cancel, &FOUND, Instant::now() + DEADLINE, send)
}

fn check_with(
    cookie: &str,
    cancel: &AtomicBool,
    found: &Mutex<Option<String>>,
    deadline: Instant,
    send: impl Fn(&str, http::Method<'_>, &[(&str, &str)]) -> Result<Vec<u8>, http::Error> + Sync,
) -> Result<Snapshot, Error> {
    let site = Site {
        send: |route: &str, method: http::Method<'_>, headers: &[(&str, &str)]| {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            let result = send(route, method, headers);
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            result.map_err(|error| match error {
                // What the site answers when it doesn't have the action any more.
                http::Error::Status(400 | 404 | 409) => Error::NotFound,
                error => error.into(),
            })
        },
        cookie,
    };
    let known = found.lock().expect("Muse action").take();
    let mut answer = known.map(|id| (site.ask(&id), id));
    if matches!(answer, None | Some((Err(Error::NotFound), _))) {
        let id = site.action()?;
        answer = Some((site.ask(&id), id));
    }
    let (body, id) = answer.expect("asked");
    let (rows, plan) = subscription(&body?).ok_or(Error::Invalid)?;
    *found.lock().expect("Muse action") = Some(id);
    Ok(Snapshot {
        rows,
        observed: Utc::now(),
        spending_enabled: None,
        plan,
        notices: Vec::new(),
        accounts: Vec::new(),
        name: None,
    })
}

struct Site<'a, S> {
    send: S,
    cookie: &'a str,
}

impl<S> Site<'_, S>
where
    S: Fn(&str, http::Method<'_>, &[(&str, &str)]) -> Result<Vec<u8>, Error> + Sync,
{
    fn ask(&self, id: &str) -> Result<Vec<u8>, Error> {
        let headers = [
            ("Cookie", self.cookie),
            ("Accept", "text/x-component"),
            ("Next-Action", id),
            ("Origin", ORIGIN),
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Mode", "cors"),
            ("Sec-Fetch-Dest", "empty"),
        ];
        let method = http::Method::PostText(br#"[{"includeAgreement":true}]"#);
        (self.send)("/", method, &headers)
    }

    /// Only the page gets the cookie. The scripts are public.
    fn action(&self) -> Result<String, Error> {
        let headers = [("Cookie", self.cookie), ("Accept", "text/html")];
        let page = (self.send)("/", http::Method::Get, &headers)?;
        let page = String::from_utf8_lossy(&page);
        let mut read = String::new();
        let mut settings = None;
        for routes in scripts(&page, PAGE_SCRIPTS).chunks(AT_ONCE) {
            let bodies = self.scripts(routes)?;
            if let Some(id) = bodies.iter().find_map(|body| action_id(body)) {
                return Ok(id);
            }
            // A release can move the action, so the other scripts of the page come first.
            if settings.is_some() {
                continue;
            }
            for body in &bodies {
                read.push('\n');
                read.push_str(body);
            }
            if read.len() > SCRIPTS_LIMIT {
                return Err(Error::Invalid);
            }
            settings = settings_scripts(&read).map(|list| scripts(list, SETTINGS_SCRIPTS));
        }
        for routes in settings.unwrap_or_default().chunks(AT_ONCE) {
            let bodies = self.scripts(routes)?;
            if let Some(id) = bodies.iter().find_map(|body| action_id(body)) {
                return Ok(id);
            }
        }
        Err(Error::Invalid)
    }

    /// A script that can't be read is left out. One of the others can have the action.
    fn scripts(&self, routes: &[String]) -> Result<Vec<String>, Error> {
        let read = |route: &String| {
            let body = (self.send)(route, http::Method::Get, &[("Accept", "*/*")]);
            match body {
                Ok(body) => Ok(String::from_utf8_lossy(&body).into_owned()),
                // Nothing more is asked of a busy server or after the time is up.
                Err(error @ (Error::Throttled | Error::ThrottledFor(_) | Error::Timeout)) => {
                    Err(error)
                }
                Err(_) => Ok(String::new()),
            }
        };
        std::thread::scope(|scope| {
            let read = &read;
            let started: Vec<_> = routes
                .iter()
                .map(|route| scope.spawn(move || read(route)))
                .collect();
            let bodies = started.into_iter().map(|thread| thread.join());
            bodies
                .map(|body| body.unwrap_or(Err(Error::Unavailable)))
                .collect()
        })
    }
}

/// The scripts a text names, each once.
fn scripts(text: &str, most: usize) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (at, start) in text.match_indices("static/") {
        let rest = &text[at + start.len()..];
        let (folder, rest) = match rest.strip_prefix("immutable/") {
            Some(rest) => ("immutable/", rest),
            None => ("", rest),
        };
        let Some(rest) = rest.strip_prefix("chunks/") else {
            continue;
        };
        let named = |byte: u8| byte.is_ascii_alphanumeric() || b"_~.-".contains(&byte);
        let length = rest.bytes().take_while(|&byte| named(byte)).count();
        let Some(end) = rest[..length].rfind(".js").filter(|&end| end > 0) else {
            continue;
        };
        let route = format!("/_next/static/{folder}chunks/{}.js", &rest[..end]);
        if !found.contains(&route) {
            found.push(route);
        }
        if found.len() == most {
            break;
        }
    }
    found
}

/// The ID in `"4f…","…"fetchSubscriptionAction"`, which no other quote comes between.
fn action_id(script: &str) -> Option<String> {
    script.match_indices(ACTION).find_map(|(at, _)| {
        let before = &script.as_bytes()[..at];
        let quote = before.iter().rposition(|&byte| byte == b'"')?;
        if before.get(quote + 1) != Some(&b',') || at - quote > 202 {
            return None;
        }
        let id = &before[..quote];
        let start = id.iter().rposition(|&byte| byte == b'"')? + 1;
        let id = std::str::from_utf8(&id[start..]).ok()?;
        let digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        ((40..=128).contains(&id.len()) && id.bytes().all(digit)).then(|| id.to_owned())
    })
}

/// The list of scripts the page loads before it opens its settings.
fn settings_scripts(read: &str) -> Option<&str> {
    let module = read.match_indices(".A(").find_map(|(at, start)| {
        let (id, rest) = read[at + start.len()..].split_once(')')?;
        let names = rest.strip_prefix(".then(({")?;
        let names = &names[..names.find('}').unwrap_or(names.len())];
        let number = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
        (number && names.contains("Settings")).then_some(id)
    })?;
    let start = format!("{module},");
    read.match_indices(&start).find_map(|(at, _)| {
        let before = read[..at].bytes().next_back()?;
        if !b",{[".contains(&before) {
            return None;
        }
        let rest = word(&read[at + start.len()..])?.strip_prefix("=>{")?;
        let rest = word(word(rest)?.strip_prefix(".v(")?)?;
        let list = rest.strip_prefix("=>Promise.all([")?;
        Some(&list[..list.find(']').unwrap_or(list.len())])
    })
}

/// What follows a name in a script.
fn word(text: &str) -> Option<&str> {
    let named = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    let length = text
        .as_bytes()
        .iter()
        .take_while(|byte| named(byte))
        .count();
    (length > 0).then(|| &text[length..])
}

/// The answer has one JSON value to a line, each with a number before it.
fn subscription(body: &[u8]) -> Option<(Vec<Reading>, Option<String>)> {
    let body = std::str::from_utf8(body).ok()?;
    // The last one counts, as in the desktop app.
    let answer = body.lines().rev().find_map(|line| {
        let (number, json) = line.split_once(':')?;
        let digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        if number.is_empty() || !number.bytes().all(digit) || !json.starts_with('{') {
            return None;
        }
        let answer: Value = serde_json::from_str(json).ok()?;
        (answer["success"] == true).then_some(answer)
    })?;
    let own = &answer["subscription"];
    let used = own["usage"]["percentUsed"]
        .as_f64()
        .filter(|used| *used >= 0.0)?;
    let reset = own["usage"]["resetsAt"].as_f64().filter(|at| *at > 0.0)?;
    let reset = DateTime::from_timestamp_millis((reset * 1000.0) as i64)?;
    let mut weekly = meter("Weekly", Amount::Used(used.min(100.0)), Some(reset));
    weekly.minutes = Some(WEEK);
    weekly.detail = tokens_left(&own["usageRowValueLabel"]);
    let mut rows = vec![weekly];
    // Bought balance is in millionths of a dollar and isn't part of the weekly allowance.
    let amount = |name: &str| own[name].as_f64().filter(|amount| *amount >= 0.0);
    if let (Some(left), Some(1.0..)) = (amount("topupBalance"), amount("topupTotal")) {
        let mut bought = balance("Additional balance", "USD", left / 1e6);
        bought.detail = tokens_left(&own["topupRowValueLabel"]);
        rows.push(bought);
    }
    Some((rows, own["tier"]["name"].as_str().and_then(plan_name)))
}

/// "1.2M tokens left" from a label such as "40% used (1.2M tokens left)".
fn tokens_left(label: &Value) -> Option<String> {
    label.as_str()?.split('(').find_map(|part| {
        let text = part.split_once(')')?.0;
        let amount = text.strip_suffix(" tokens left")?;
        (!amount.is_empty() && text.len() <= 48).then(|| text.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "4f0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "ff0123456789abcdef0123456789abcdef01234567";
    const PAGE: &str = r#"<script src="/_next/static/chunks/main-a~1.js"></script>
        <script src="/_next/static/immutable/chunks/app.b_2.js?v=3"></script>
        <script src="/_next/static/chunks/main-a~1.js"></script>
        <link href="/_next/static/css/a.css"><a href="static/chunks/.js">"#;
    const ANSWER: &str = concat!(
        "0:{\"a\":\"$@1\",\"f\":\"\",\"b\":\"fixture\"}\n",
        "1:{\"success\":true,\"subscription\":{\"tier\":{\"name\":\"plus\"},",
        "\"usage\":{\"percentUsed\":42.5,\"resetsAt\":1893456000},",
        "\"usageRowValueLabel\":\"42.5% used (1.2M tokens left)\",",
        "\"topupBalance\":12500000,\"topupTotal\":20000000,",
        "\"topupRowValueLabel\":\"$12.50 (3M tokens left)\"}}\n",
    );

    fn action(id: &str) -> String {
        format!("x=(0,r.createServerReference)(\"{id}\",a.call,void 0,b,{ACTION});")
    }

    /// The requests of one check and its result. `answer` gets a request as it was sent.
    fn run(
        found: &Mutex<Option<String>>,
        answer: impl Fn(&str, &str) -> Result<String, http::Error> + Sync,
    ) -> (Vec<String>, Result<Snapshot, Error>) {
        let sent = Mutex::new(Vec::new());
        let later = Instant::now() + DEADLINE;
        let result = check_with(
            "hatch_sess=fixture",
            &AtomicBool::new(false),
            found,
            later,
            |route, method, headers| {
                let header = |name| {
                    let mut headers = headers.iter();
                    headers
                        .find(|(own, _)| *own == name)
                        .map(|(_, value)| *value)
                };
                let id = header("Next-Action").unwrap_or_default();
                if let http::Method::PostText(body) = method {
                    assert_eq!(body, br#"[{"includeAgreement":true}]"#);
                    assert_eq!(header("Origin"), Some(ORIGIN));
                }
                let own = header("Cookie").is_some();
                assert_eq!(own, route == "/", "the scripts get no cookie");
                sent.lock().unwrap().push(format!("{route} {id}"));
                answer(route, id).map(String::into_bytes)
            },
        );
        let mut sent = sent.into_inner().unwrap();
        sent.sort();
        (sent, result)
    }

    #[test]
    fn the_action_is_found_once_and_again_after_a_release() {
        let found = Mutex::new(None);
        let site = |id: &'static str| {
            move |route: &str, asked: &str| match route {
                "/" if asked.is_empty() => Ok(PAGE.into()),
                "/" if asked == id => Ok(ANSWER.into()),
                "/_next/static/immutable/chunks/app.b_2.js" => Ok(action(id)),
                _ => Err(http::Error::Status(404)),
            }
        };
        let (sent, result) = run(&found, site(ID));
        let [main, app] = ["chunks/main-a~1.js", "immutable/chunks/app.b_2.js"];
        let scripts = [main, app].map(|name| format!("/_next/static/{name} "));
        let mut all = vec!["/ ".to_owned(), format!("/ {ID}")];
        all.extend(scripts.clone());
        all.sort();
        assert_eq!(sent, all);
        let snapshot = result.unwrap();
        assert_eq!(snapshot.plan.as_deref(), Some("Plus"));
        let [weekly, bought] = &snapshot.rows[..] else {
            panic!("two rows");
        };
        assert_eq!(weekly.amount, Amount::Used(42.5));
        assert_eq!(weekly.minutes, Some(WEEK));
        assert_eq!(weekly.resets_at, DateTime::from_timestamp(1_893_456_000, 0));
        assert_eq!(weekly.detail.as_deref(), Some("1.2M tokens left"));
        let (currency, total) = ("USD".into(), "12.50".into());
        assert_eq!(bought.amount, Amount::Balance { currency, total });

        assert_eq!(run(&found, site(ID)).0, [format!("/ {ID}")]);
        let (sent, result) = run(&found, site(OTHER));
        assert!(result.is_ok());
        assert_eq!(
            sent.len(),
            5,
            "the old ID, the page, two scripts and the new ID"
        );
        assert_eq!(found.into_inner().unwrap().as_deref(), Some(OTHER));
    }

    #[test]
    fn the_scripts_of_the_settings_are_read_after_those_of_the_page() {
        let loader = "e.A(77).then(({UserSettings:t})=>t)";
        let module = concat!(
            "[12,e=>{},77,e=>{e.v(t=>Promise.all([\"static/chunks/set.js\"]",
            ".map(t=>e.l(t))).then(()=>t(9)))}]",
        );
        let (sent, result) = run(&Mutex::new(None), |route, asked| match route {
            "/" if asked.is_empty() => Ok(PAGE.into()),
            "/" => Ok(ANSWER.into()),
            "/_next/static/chunks/main-a~1.js" => Ok(loader.into()),
            "/_next/static/chunks/set.js" => Ok(action(ID)),
            _ => Ok(module.into()),
        });
        assert!(result.is_ok());
        assert!(sent.contains(&"/_next/static/chunks/set.js ".into()));
        assert_eq!(settings_scripts("e.A(77).then(({Other:t})=>t)"), None);
    }

    #[test]
    fn an_ended_session_a_busy_site_and_another_answer_are_told_apart() {
        let status = |status| move |_: &str, _: &str| Err(http::Error::Status(status));
        for (code, expected) in [
            (401, Error::Unauthorized),
            (302, Error::Redirected),
            (429, Error::Throttled),
            (503, Error::Unavailable),
        ] {
            let found = Mutex::new(Some(ID.into()));
            let (sent, result) = run(&found, status(code));
            assert_eq!((sent.len(), result), (1, Err(expected)), "{code}");
        }
        for answer in [
            "",
            "1:{\"success\":false,\"subscription\":{\"usage\":{\"percentUsed\":1,\"resetsAt\":9}}}",
            "1:{\"success\":true,\"subscription\":{\"usage\":{\"percentUsed\":-1,\"resetsAt\":9}}}",
            "1:{\"success\":true,\"subscription\":{\"usage\":{\"percentUsed\":1}}}",
        ] {
            let found = Mutex::new(Some(ID.into()));
            let (_, result) = run(&found, |_, _| Ok(answer.into()));
            assert_eq!(result, Err(Error::Invalid), "{answer}");
        }
        let (_, result) = run(&Mutex::new(None), |_, _| Ok(PAGE.into()));
        assert_eq!(result, Err(Error::Invalid));
    }

    #[test]
    fn only_a_whole_action_id_counts() {
        assert_eq!(action_id(&action(ID)).as_deref(), Some(ID));
        for script in [
            action(&ID[..39]),
            action(&ID.to_uppercase()),
            format!("\"{ID}\",\"other\",{ACTION}"),
            format!("\"{ID}\",{}{ACTION}", "a".repeat(201)),
            ACTION.into(),
        ] {
            assert_eq!(action_id(&script), None, "{script}");
        }
        let far = format!("\"{ID}\",{}{ACTION}", "a".repeat(200));
        assert_eq!(action_id(&far).as_deref(), Some(ID));
    }
}
