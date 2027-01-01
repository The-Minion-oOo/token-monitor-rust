//! The limits of the accounts behind a claude.ai session. The website tells more than Claude
//! Code: money that was paid ahead, saved resets and every organization of the session.

use chrono::Utc;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use super::super::readings::{
    Amount, Reading, Snapshot, balance, field, identify, label, meter, money, number, plan_name,
    reset_at,
};
use super::{Error, http};
use crate::windows::currency::written;
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use crate::windows::limit_readings::Foot;
use crate::windows::limit_readings::{Account, End};

pub(super) const HOST: &str = "claude.ai";
/// A bot check isn't about the session.
const SIGNS: http::Signs = &[("cf-mitigated", "challenge", 503)];
const DEADLINE: Duration = Duration::from_secs(45);
const ORGANIZATIONS: usize = 8;
const KEPT: usize = 16;
/// Who an account is and the money that was paid ahead change less often than its limits.
const IDENTITY_AGE: Duration = Duration::from_secs(60 * 60);
const POOL_AGE: Duration = Duration::from_secs(10 * 60);
/// An account that never paid ahead isn't asked about it as often.
const IDLE_POOL_AGE: Duration = Duration::from_secs(60 * 60);

/// An organization of a session with the account in it.
#[derive(Clone)]
struct Place {
    id: String,
    account: Account,
}

#[derive(Clone)]
struct Pool {
    row: Option<Reading>,
    funded: bool,
    at: Instant,
}

/// What earlier checks found out. Nothing of it is saved.
#[derive(Default)]
pub(super) struct Memory {
    /// By the hash of the session and the chosen organization.
    places: BTreeMap<[u8; 32], (Instant, Vec<Place>)>,
    pools: BTreeMap<String, Pool>,
}

static MEMORY: Mutex<Memory> = Mutex::new(Memory {
    places: BTreeMap::new(),
    pools: BTreeMap::new(),
});

/// The part of a cookie that is the session. A key for the API or a sign-in of Claude Code
/// doesn't open the website.
pub(super) fn session_key(raw: &str) -> Option<&str> {
    let key = super::named_cookie(raw, "sessionKey")?;
    let kind = key.strip_prefix("sk-ant-")?;
    let other = ["api", "admin", "oat", "ort"];
    let session = !kind.is_empty() && !other.iter().any(|other| kind.starts_with(other));
    (session && super::super::valid_key(key)).then_some(key)
}

/// An organization by its ID or its name.
pub(super) fn organization(input: &str) -> bool {
    let input = input.trim();
    input.len() <= 128 && !input.chars().any(char::is_control)
}

/// The reading, and the session if the website gave it a new key, which it can also do before a
/// reading fails.
pub(in crate::windows::tool_limits) fn check(
    raw: &str,
    chosen: &str,
    cancel: &AtomicBool,
) -> (Result<Snapshot, Error>, Option<Zeroizing<String>>) {
    let limit = http::RESPONSE_LIMIT;
    check_with(raw, chosen, cancel, &MEMORY, |route, headers, cookies| {
        http::request_session(HOST, route, headers, limit, SIGNS, cookies)
    })
}

fn check_with(
    raw: &str,
    chosen: &str,
    cancel: &AtomicBool,
    memory: &Mutex<Memory>,
    send: impl Fn(
        &str,
        &[(&str, &str)],
        &RefCell<Vec<Zeroizing<String>>>,
    ) -> Result<Vec<u8>, http::Error>,
) -> (Result<Snapshot, Error>, Option<Zeroizing<String>>) {
    let Some(first) = session_key(raw) else {
        return (Err(Error::Unauthorized), None);
    };
    let key = RefCell::new(Zeroizing::new(first.to_owned()));
    let snapshot = read(first, &key, chosen.trim(), cancel, memory, send);
    let last = key.into_inner();
    (snapshot, (*last != first).then_some(last))
}

/// Reads every organization. `key` starts as `first` and becomes what the website sets.
fn read(
    first: &str,
    key: &RefCell<Zeroizing<String>>,
    chosen: &str,
    cancel: &AtomicBool,
    memory: &Mutex<Memory>,
    send: impl Fn(
        &str,
        &[(&str, &str)],
        &RefCell<Vec<Zeroizing<String>>>,
    ) -> Result<Vec<u8>, http::Error>,
) -> Result<Snapshot, Error> {
    let deadline = Instant::now() + DEADLINE;
    let get = |route: &str| -> Result<Value, Error> {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        if Instant::now() >= deadline {
            return Err(Error::Timeout);
        }
        let cookie = super::secret(&["sessionKey=", &key.borrow()]);
        let headers = [("Cookie", cookie.as_str()), ("Accept", "application/json")];
        let cookies = RefCell::default();
        let body = send(route, &headers, &cookies)?;
        for cookie in cookies.take() {
            let value = cookie.split(';').next().unwrap_or_default();
            if let Some(next) = value.trim().strip_prefix("sessionKey=")
                && session_key(next).is_some()
            {
                *key.borrow_mut() = Zeroizing::new(next.to_owned());
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        serde_json::from_slice(&body).map_err(|_| Error::Invalid)
    };

    let mark = |key: &str| -> [u8; 32] {
        let hash = Sha256::new().chain_update(key).chain_update([0]);
        hash.chain_update(chosen).finalize().into()
    };
    // The lock ends here, because the answers below need it again.
    let known = {
        let memory = memory.lock().expect("Claude accounts");
        memory.places.get(&mark(first)).cloned()
    };
    let fresh = known
        .as_ref()
        .filter(|(at, _)| at.elapsed() <= IDENTITY_AGE);
    let (at, places) = match fresh {
        Some(known) => known.clone(),
        None => {
            let organizations = eligible(&get("/api/organizations")?, chosen)?;
            match get("/api/account") {
                Ok(account) => {
                    let places = organizations.iter().map(|own| place(&account, own));
                    (Instant::now(), places.collect())
                }
                // Limits that can't be told apart from another account's aren't shown.
                Err(error) => known.ok_or(error)?,
            }
        }
    };

    let mut rows = Vec::new();
    let mut accounts = Vec::new();
    let mut failed = None;
    for place in &places {
        // The query also asks for the saved resets.
        let route = format!("/api/organizations/{}/usage?cedar_ember=1", place.id);
        let usage = get(&route).and_then(|usage| Ok((windows(&usage)?, usage)));
        let (mut own, usage) = match usage {
            Ok(read) => read,
            // One organization that doesn't answer doesn't hide the others.
            Err(error) => {
                failed = failed.or(Some(error));
                continue;
            }
        };
        let credits = uses_credits(&usage);
        own.extend(credits.then(|| spending(&usage)).flatten());
        own.extend(pool(place, credits, memory, &get));
        let mut account = place.account.clone();
        (account.reset_credits, account.reset_ends) = resets(&usage);
        rows.extend(identify(own, account.key.clone()));
        accounts.push(account);
    }

    let mut memory = memory.lock().expect("Claude accounts");
    if memory.places.len() >= KEPT {
        memory.places.clear();
    }
    memory.places.remove(&mark(first));
    memory.places.insert(mark(&key.borrow()), (at, places));
    drop(memory);
    if rows.is_empty() {
        return Err(failed.unwrap_or(Error::Unavailable));
    }
    Ok(Snapshot {
        rows,
        observed: Utc::now(),
        spending_enabled: None,
        plan: None,
        notices: Vec::new(),
        accounts,
        name: None,
    })
}

fn id(organization: &Value) -> Option<&str> {
    let id = field(organization, &["uuid", "id", "organization_uuid"]).as_str()?;
    let id = id.trim();
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    (!id.is_empty() && id.len() <= 128 && id.bytes().all(plain)).then_some(id)
}

fn capabilities(organization: &Value) -> BTreeSet<String> {
    let own = organization["capabilities"].as_array();
    let own = own.into_iter().flatten().filter_map(Value::as_str);
    own.map(|name| name.trim().to_lowercase()).collect()
}

/// The organizations with a Claude plan. One that is only for the API has no such limits.
fn eligible(body: &Value, chosen: &str) -> Result<Vec<Value>, Error> {
    let list = [body, &body["organizations"], &body["data"]];
    let list = list.into_iter().find_map(Value::as_array);
    let all = list.ok_or(Error::Invalid)?.iter();
    let all: Vec<_> = all.filter(|own| id(own).is_some()).cloned().collect();
    let api_only = |own: &Value| {
        let own = capabilities(own);
        own.len() == 1 && own.contains("api")
    };
    let pick = |test: &dyn Fn(&Value) -> bool| -> Vec<Value> {
        all.iter().filter(|own| test(own)).cloned().collect()
    };
    let mut found = pick(&|own| capabilities(own).contains("chat"));
    if found.is_empty() {
        found = pick(&|own| !api_only(own));
    }
    if found.is_empty() {
        found = all.clone();
    }
    if !chosen.is_empty() {
        let named = |own: &Value| {
            let names = ["name", "display_name"].map(|name| own[name].as_str());
            let mut names = names.into_iter().flatten().chain(id(own));
            names.any(|name| name.trim().eq_ignore_ascii_case(chosen))
        };
        found.retain(named);
    }
    found.truncate(ORGANIZATIONS);
    if found.is_empty() {
        return Err(Error::NotFound);
    }
    Ok(found)
}

fn place(body: &Value, organization: &Value) -> Place {
    let id = id(organization).expect("an organization with an ID");
    let account = Some(&body["account"]).filter(|own| own.is_object());
    let account = account.unwrap_or(body);
    let lists = [account, body].map(|own| own["memberships"].as_array());
    let mut members = lists.into_iter().flatten().flatten();
    let membership = members.find(|own| {
        let place = Some(&own["organization"]).filter(|place| place.is_object());
        self::id(place.unwrap_or(own)) == Some(id)
    });
    let person = field(account, &["uuid", "id", "account_uuid"]).as_str();
    let person = person.map(str::trim).filter(|person| !person.is_empty());
    let stable = match person {
        Some(person) => format!("account:{person}:organization:{id}"),
        None => format!("organization:{id}"),
    };
    Place {
        id: id.to_owned(),
        account: Account {
            key: Some(AccountIdentity::from_verified_parts(
                AccountProvider::Claude,
                &[&stable],
            )),
            plan: plan(organization, membership.unwrap_or(&Value::Null), account),
            name: super::super::readings::person(field(account, &["email_address", "email"]))
                .or_else(|| super::super::readings::person(&organization["name"])),
            ..Account::default()
        },
    }
}

/// The organization names the plan. The seat of a member only implies it.
fn plan(organization: &Value, membership: &Value, account: &Value) -> Option<String> {
    let own = capabilities(organization);
    let team = organization["raven_type"].as_str().unwrap_or_default();
    let seat = membership["seat_tier"].as_str().unwrap_or_default();
    let seat = seat.split(['_', '-', ' ']).next().unwrap_or_default();
    let named = if own.contains("claude_max") {
        Some("max")
    } else if own.contains("claude_pro") {
        Some("pro")
    } else if own.contains("raven") && !team.trim().is_empty() {
        let enterprise = team.trim().eq_ignore_ascii_case("enterprise");
        Some(if enterprise { "enterprise" } else { "team" })
    } else {
        let seats = ["free", "pro", "max", "ultra", "team", "enterprise"];
        let seat = seats.into_iter().find(|own| seat.eq_ignore_ascii_case(own));
        seat.or_else(|| account["subscription_type"].as_str())
    };
    let tier = [membership, organization, account];
    let tier = tier
        .into_iter()
        .find_map(|own| own["rate_limit_tier"].as_str());
    let tier = tier.unwrap_or_default().to_lowercase();
    let words = tier.split(['_', '-', ' ']);
    let words = words.filter(|word| !["", "default", "claude", "ai", "raven"].contains(word));
    let tier = plan_name(&words.collect::<Vec<_>>().join(" "));
    let named = named.and_then(plan_name);
    let shown = match (named.as_deref(), tier.as_deref()) {
        (Some("Max") | None, Some("Max 5x")) => "Max",
        (Some("Max") | None, Some("Max 20x")) => "Ultra",
        (named, tier) => named.or(tier)?,
    };
    Some(shown.to_owned())
}

fn used(window: &Value) -> Option<f64> {
    let names = ["used_percent", "usedPercent", "utilization", "percent"];
    number(field(window, &names))
}

fn windows(usage: &Value) -> Result<Vec<Reading>, Error> {
    let timed = |name: &str, minutes, window: &Value| -> Result<Option<Reading>, Error> {
        let Some(used) = used(window) else {
            return Ok(None);
        };
        let reset = reset_at(field(window, &["resets_at", "resetsAt"]))?;
        let mut row = meter(name, Amount::Timed(used), reset);
        row.minutes = Some(minutes);
        Ok(Some(row))
    };
    let mut rows = Vec::new();
    rows.extend(timed("", 300.0, field(usage, &["five_hour", "fiveHour"]))?);
    rows.extend(timed(
        "",
        10_080.0,
        field(usage, &["seven_day", "sevenDay"]),
    )?);
    let scoped = usage["limits"].as_array().into_iter().flatten();
    for window in scoped.filter(|window| window["kind"] == "weekly_scoped") {
        let name = label(&window["scope"]["model"]["display_name"]).map(str::trim);
        if let Some(name) = name.filter(|name| name.eq_ignore_ascii_case("fable")) {
            rows.extend(timed(name, 10_080.0, window)?);
            break;
        }
    }
    Ok(rows)
}

/// Whether the account may spend money once a limit is reached.
fn uses_credits(usage: &Value) -> bool {
    let extra = field(usage, &["extra_usage", "extraUsage"]);
    usage["spend"]["enabled"] == true || *field(extra, &["is_enabled", "isEnabled"]) == true
}

/// Both parts of the answer are the same money, and `spend` also names its unit.
fn spending(usage: &Value) -> Option<Reading> {
    let extra = field(usage, &["extra_usage", "extraUsage"]);
    let places = number(field(extra, &["decimal_places", "decimalPlaces"]));
    let own = |name: &str, other: &str| {
        let value = &usage["spend"][name];
        if let Some(minor) = number(field(value, &["amount_minor", "amountMinor"])) {
            let exponent = number(&value["exponent"]).unwrap_or(2.0);
            return Some(minor / 10_f64.powf(exponent));
        }
        let minor = number(&extra[other])?;
        Some(minor / 10_f64.powf(places.filter(|places| *places >= 0.0).unwrap_or(2.0)))
    };
    let spent = own("used", "used_credits").filter(|spent| spent.is_finite())?;
    let limit = own("limit", "monthly_limit").filter(|limit| limit.is_finite() && *limit > 0.0);
    let currency = &usage["spend"]["used"]["currency"];
    let currency = currency.as_str().or_else(|| extra["currency"].as_str());
    let currency = code(currency.unwrap_or("USD"))?;
    let total = money(spent);
    let name = "Usage credits";
    let Some(limit) = limit else {
        return Some(meter(name, Amount::Spent { currency, total }, None));
    };
    let share = (spent / limit * 100.0).clamp(0.0, 100.0);
    let mut row = meter(name, Amount::Used(share), None);
    let [spent, limit] = [total, money(limit)].map(|amount| written(&currency, &amount));
    row.foot = Some(Foot::Lead(format!("{spent} / {limit}")));
    row.spending_detail(format!("{spent} of {limit} used"));
    Some(row)
}

fn code(currency: &str) -> Option<String> {
    let currency = currency.trim().to_uppercase();
    let plain = currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_uppercase());
    plain.then_some(currency)
}

/// The money an organization paid ahead. It is also shown while its use is off, because the
/// money and the day it ends are still there.
fn pool(
    place: &Place,
    credits: bool,
    memory: &Mutex<Memory>,
    get: &impl Fn(&str) -> Result<Value, Error>,
) -> Option<Reading> {
    let key = place.account.key.as_ref()?.key.clone();
    let last = memory
        .lock()
        .expect("Claude accounts")
        .pools
        .get(&key)
        .cloned();
    let fresh = last.as_ref().filter(|last| {
        let idle = !credits && !last.funded;
        last.at.elapsed() <= if idle { IDLE_POOL_AGE } else { POOL_AGE }
    });
    let pool = match fresh {
        Some(fresh) => fresh.clone(),
        None => {
            let route = format!("/api/organizations/{}/prepaid/credits", place.id);
            let answer = match get(&route) {
                Ok(body) => Some(paid_ahead(&body)),
                Err(Error::Forbidden | Error::Unauthorized | Error::NotFound) => Some(None),
                // The last amount is better than none while the website is busy.
                Err(_) => None,
            };
            match answer {
                Some(found) => {
                    let (row, funded) =
                        found.map_or((None, false), |(row, funded)| (Some(row), funded));
                    let at = Instant::now();
                    let next = Pool { row, funded, at };
                    let mut memory = memory.lock().expect("Claude accounts");
                    if memory.pools.len() >= KEPT {
                        memory.pools.clear();
                    }
                    memory.pools.insert(key, next.clone());
                    next
                }
                None => last?,
            }
        }
    };
    pool.row.filter(|_| credits || pool.funded)
}

/// The balance, and whether anything was ever paid.
fn paid_ahead(body: &Value) -> Option<(Reading, bool)> {
    let minor = number(&body["amount"]).filter(|minor| *minor >= 0.0)?;
    let currency = code(body["currency"].as_str().unwrap_or("USD"))?;
    let mut row = balance("Balance", &currency, minor / 100.0);
    row.resets_at = reset_at(field(body, &["next_expires_at", "nextExpiresAt"])).ok()?;
    row.end = End::Expiry;
    let parts = ["tranches", "promo_tranches"].map(|name| body[name].as_array());
    let funded = minor > 0.0 || parts.into_iter().flatten().any(|parts| !parts.is_empty());
    Some((row, funded))
}

/// The saved resets that can still be used, and when they end.
fn resets(usage: &Value) -> (Option<u64>, Vec<chrono::DateTime<Utc>>) {
    let now = Utc::now();
    let grants = usage["cedar_ember"]["grants"].as_array();
    let mut left = 0;
    let mut ends = Vec::new();
    for grant in grants.into_iter().flatten() {
        let end = reset_at(&grant["ends_at"]).ok().flatten();
        let own = number(&grant["resets_left"]).unwrap_or_default();
        if own < 1.0 || end.is_some_and(|end| end <= now) {
            continue;
        }
        left += own as u64;
        ends.extend(end);
    }
    ends.sort_unstable();
    ((left > 0).then_some(left), ends)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Days;
    use serde_json::json;

    const KEY: &str = "sk-ant-sid01-synthetic";

    type Read = Result<Snapshot, Error>;
    type Renewed = Option<Zeroizing<String>>;

    /// Answers like the website and writes down what it was asked for.
    fn site(answers: Value, chosen: &str, memory: &Mutex<Memory>) -> (Read, Renewed, Vec<String>) {
        let asked = RefCell::new(Vec::new());
        let (read, renewed) = check_with(
            &format!("sessionKey={KEY}"),
            chosen,
            &AtomicBool::new(false),
            memory,
            |route, headers, cookies| {
                assert!(headers[0].1.starts_with("sessionKey=sk-ant-sid01-"));
                asked.borrow_mut().push(route.to_owned());
                let answer = &answers[route];
                if let Some(cookie) = answer["cookie"].as_str() {
                    cookies.borrow_mut().push(Zeroizing::new(cookie.into()));
                }
                match answer["status"].as_u64() {
                    Some(status) => Err(http::Error::Status(status as u32)),
                    None => Ok(answer["body"].to_string().into_bytes()),
                }
            },
        );
        (read, renewed, asked.into_inner())
    }

    fn answers() -> Value {
        let later = Utc::now() + Days::new(3);
        json!({
            "/api/organizations": {"body": [
                {"uuid": "org-1", "name": "Ada", "capabilities": ["chat", "claude_max"],
                 "rate_limit_tier": "default_claude_max_20x"},
                {"uuid": "org-2", "name": "Company", "capabilities": ["chat", "raven"],
                 "raven_type": "team"},
                {"uuid": "org-3", "name": "Keys", "capabilities": ["api"]},
            ]},
            "/api/account": {"body": {"uuid": "person", "memberships": []}},
            "/api/organizations/org-1/usage?cedar_ember=1": {"body": {
                "five_hour": {"utilization": 12.0, "resets_at": later},
                "seven_day": {"utilization": 40.5, "resets_at": later},
                "limits": [{"kind": "weekly_scoped", "percent": 7,
                    "scope": {"model": {"display_name": "Fable"}}, "resets_at": later}],
                "spend": {"enabled": true,
                    "used": {"amount_minor": 235, "currency": "USD", "exponent": 2},
                    "limit": {"amount_minor": 2000, "currency": "USD", "exponent": 2}},
                "cedar_ember": {"grants": [
                    {"resets_left": 2, "ends_at": later},
                    {"resets_left": 1, "ends_at": "2020-01-01T00:00:00Z"},
                    {"resets_left": 0, "ends_at": later}]},
            }},
            "/api/organizations/org-1/prepaid/credits": {"body": {
                "amount": 1250, "currency": "usd", "next_expires_at": later}},
            "/api/organizations/org-2/usage?cedar_ember=1": {"body": {
                "five_hour": null,
                "seven_day": {"utilization": 3.0, "resets_at": null}}},
            "/api/organizations/org-2/prepaid/credits": {"status": 403},
        })
    }

    #[test]
    fn a_session_shows_the_limits_of_each_organization() {
        let memory = Mutex::default();
        let answers = answers();
        let (read, renewed, asked) = site(answers.clone(), "", &memory);
        let snapshot = read.unwrap();
        assert!(renewed.is_none());
        assert_eq!(asked.len(), 6);
        let quota = snapshot.quota("claude-web", chrono::TimeDelta::minutes(5));
        let rows: Vec<_> = quota
            .windows
            .iter()
            .map(|own| (own.owner, &*own.label))
            .collect();
        let names = ["5h", "7d", "Fable 7d", "Usage credits", "Balance"];
        let mut expected: Vec<_> = names.into_iter().map(|name| (0, name)).collect();
        expected.push((1, "7d"));
        assert_eq!(rows, expected);
        assert_eq!(quota.windows[0].used, Some(12.0));
        assert_eq!(quota.windows[3].used, Some(11.75));
        assert_eq!(
            quota.windows[3].detail.as_deref(),
            Some("$2.35 of $20.00 used")
        );
        assert_eq!(quota.windows[4].amount.as_deref(), Some("$12.50"));
        let plans = quota.accounts.iter().map(|own| own.plan.as_deref());
        assert_eq!(plans.collect::<Vec<_>>(), [Some("Ultra"), Some("Team")]);
        assert_eq!(quota.accounts[0].reset_credits, Some(2));
        assert_eq!(quota.accounts[0].reset_ends.len(), 1);
        // The account the desktop app finds behind the same session.
        let mut hash = Sha256::new();
        hash.update(b"claude-account\0account:person:organization:org-1\0");
        let key = quota.accounts[0].key.as_ref().unwrap();
        assert_eq!(key.key, format!("sha256:{:x}", hash.finalize()));

        // Who the accounts are and the money paid ahead aren't asked for each time.
        let (read, _, asked) = site(answers, "", &memory);
        assert_eq!(read.unwrap().rows, snapshot.rows);
        assert_eq!(asked.len(), 2);
    }

    #[test]
    fn one_organization_can_be_chosen_by_its_name() {
        let (read, _, asked) = site(answers(), " company ", &Mutex::default());
        assert_eq!(read.unwrap().accounts.len(), 1);
        assert!(asked.iter().all(|route| !route.contains("org-1")));
        let (read, ..) = site(answers(), "Nobody", &Mutex::default());
        assert_eq!(read.unwrap_err(), Error::NotFound);
    }

    #[test]
    fn a_new_key_of_the_session_is_kept() {
        let mut answers = answers();
        let cookie = "sessionKey=sk-ant-sid01-next; Domain=claude.ai; Secure";
        answers["/api/organizations"]["cookie"] = cookie.into();
        let (_, renewed, _) = site(answers.clone(), "Company", &Mutex::default());
        assert_eq!(*renewed.unwrap(), "sk-ant-sid01-next");
        // The website doesn't give it again when the limits come later.
        answers["/api/organizations/org-2/usage?cedar_ember=1"] = json!({"status": 500});
        let (read, renewed, _) = site(answers, "Company", &Mutex::default());
        assert_eq!(read.unwrap_err(), Error::Unavailable);
        assert_eq!(*renewed.unwrap(), "sk-ant-sid01-next");
    }

    #[test]
    fn a_failed_organization_does_not_hide_the_others() {
        let mut answers = answers();
        let route = "/api/organizations/org-1/usage?cedar_ember=1";
        let unreadable = json!({"body": {"five_hour": {"utilization": 1.0, "resets_at": "soon"}}});
        for failure in [unreadable, json!({"status": 500})] {
            answers[route] = failure;
            let (read, ..) = site(answers.clone(), "", &Mutex::default());
            assert_eq!(read.unwrap().accounts.len(), 1);
        }
        let (read, ..) = site(answers.clone(), "Ada", &Mutex::default());
        assert!(read.is_err());
        answers["/api/organizations"] = json!({"status": 403});
        let (read, ..) = site(answers, "", &Mutex::default());
        assert_eq!(read.unwrap_err(), Error::Forbidden);
    }

    #[test]
    fn only_a_session_of_the_website_is_accepted() {
        for good in [
            KEY,
            "sessionKey=sk-ant-sid02-a_b-c",
            "a=b; sessionKey=sk-ant-sid01-x",
        ] {
            assert!(session_key(good).is_some(), "{good}");
        }
        for bad in [
            "",
            "sessionKey=",
            "sk-ant-",
            "sk-ant-api03-x",
            "sk-ant-oat01-x",
            "other",
        ] {
            assert!(session_key(bad).is_none(), "{bad}");
        }
    }
}
