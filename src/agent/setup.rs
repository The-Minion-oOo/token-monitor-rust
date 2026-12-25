//! The questions of `token-monitor-agent setup`.

use super::settings::{Role, Secret, Settings, path};
use super::{invalid, parse_clients, term, valid_name};
use crate::hub::HubSettings;
use crate::hub_endpoint::Endpoint;
use crate::language::Language;
use crate::output::say;
use std::io::{self, BufRead};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::{Path, PathBuf};

/// Where the questions go and the answers come from.
pub(super) trait Ask {
    fn say(&mut self, text: &str);
    fn line(&mut self, question: &str) -> io::Result<String>;
    /// The answer isn't shown.
    fn secret(&mut self, question: &str) -> io::Result<String>;
}

pub(super) struct Terminal;

impl Ask for Terminal {
    fn say(&mut self, text: &str) {
        // A reader that has gone answers no question either.
        let _ = say(term::printable(text));
    }

    fn line(&mut self, question: &str) -> io::Result<String> {
        term::print(&term::printable(question))?;
        let mut answer = String::new();
        if io::stdin().lock().read_line(&mut answer)? == 0 {
            say("")?;
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(answer)
    }

    fn secret(&mut self, question: &str) -> io::Result<String> {
        term::print(&term::printable(question))?;
        let answer = term::hidden_line();
        say("")?;
        answer
    }
}

/// What setup finds out about this computer.
pub(super) struct Computer<'a> {
    pub(super) name: Option<String>,
    pub(super) scanner: PathBuf,
    /// Its address in a private network.
    pub(super) address: Option<Ipv4Addr>,
    /// Whether the app or another agent sends the usage of this computer now.
    pub(super) sent_elsewhere: bool,
    /// Tries the address and the secret of a Hub.
    pub(super) check: &'a dyn Fn(&str, &str) -> Result<(), &'static str>,
}

/// The address that other devices reach this computer at. Choosing the way to an address sends
/// nothing.
pub(super) fn private_address() -> Option<Ipv4Addr> {
    // Tailscale's own address first, then any on the way out.
    ["100.100.100.100:9", "192.0.2.1:9"].iter().find_map(|to| {
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect(to).ok()?;
        match socket.local_addr().ok()?.ip() {
            std::net::IpAddr::V4(ip) if !ip.is_loopback() && crate::hub::allowed_bind(ip) => {
                Some(ip)
            }
            _ => None,
        }
    })
}

/// The name this computer has for its user.
pub(super) fn computer_name() -> Option<String> {
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()?;
    valid_name(&name).ok()
}

struct Questions<'a, A> {
    ask: &'a mut A,
}

impl<A: Ask> Questions<'_, A> {
    /// Asks until `read` accepts the answer. Enter alone takes the value in brackets.
    fn value<T>(
        &mut self,
        question: &str,
        current: &str,
        read: impl Fn(&str) -> io::Result<T>,
    ) -> io::Result<T> {
        let question = if current.is_empty() {
            format!("{question}: ")
        } else {
            format!("{question} [{current}]: ")
        };
        loop {
            let answer = self.ask.line(&question)?;
            let answer = answer.trim();
            match read(if answer.is_empty() { current } else { answer }) {
                Ok(value) => return Ok(value),
                Err(error) => self.ask.say(&error.to_string()),
            }
        }
    }

    fn choice(&mut self, title: &str, choices: &[&str], current: usize) -> io::Result<usize> {
        self.ask.say(&format!("\n{title}"));
        for (index, choice) in choices.iter().enumerate() {
            self.ask.say(&format!("  {}  {choice}", index + 1));
        }
        self.value("Choice", &(current + 1).to_string(), |answer| {
            answer
                .parse::<usize>()
                .ok()
                .filter(|choice| (1..=choices.len()).contains(choice))
                .map(|choice| choice - 1)
                .ok_or_else(|| invalid("Enter the number of a choice."))
        })
    }

    fn yes(&mut self, question: &str, current: bool) -> io::Result<bool> {
        let hint = if current { "Y/n" } else { "y/N" };
        self.value(question, hint, |answer| match answer {
            "Y/n" => Ok(true),
            "y/N" => Ok(false),
            _ if answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes") => Ok(true),
            _ if answer.eq_ignore_ascii_case("n") || answer.eq_ignore_ascii_case("no") => Ok(false),
            _ => Err(invalid("Answer y or n.")),
        })
    }

    /// Asks for a secret. Enter alone keeps a saved one, which is never shown.
    fn secret(&mut self, saved: Option<&Secret>, optional: bool) -> io::Result<Option<Secret>> {
        let question = match (saved, optional) {
            (Some(_), _) => "Secret (hidden, Enter keeps the saved one): ",
            (None, true) => "Secret (hidden, Enter creates one): ",
            (None, false) => "Secret (hidden): ",
        };
        loop {
            let answer = self.ask.secret(question)?;
            let answer = answer.trim();
            if answer.is_empty() && (saved.is_some() || optional) {
                return Ok(saved.cloned());
            }
            // Any address will do for a check of the secret alone.
            match Endpoint::new("http://127.0.0.1", answer) {
                Ok(_) => return Secret::new(answer).map(Some),
                Err(error) => self.ask.say(error),
            }
        }
    }
}

/// Asks for everything the role needs and saves it. Returns whether anything was saved.
pub(super) fn run(ask: &mut impl Ask, folder: &Path, computer: &Computer<'_>) -> io::Result<bool> {
    let mut settings = Settings::open(folder)?;
    let mut questions = Questions { ask };
    questions.ask.say(
        "Token Monitor setup. Enter alone takes the value in brackets, and Ctrl+C leaves without saving.",
    );
    let roles = [Role::Agent, Role::Hub, Role::Both];
    let current = roles.iter().position(|role| Some(*role) == settings.role);
    let role = roles[questions.choice(
        "What should this computer do?",
        &[
            "Agent: send its usage to a Hub",
            "Hub: collect the usage of other computers",
            "Both: collect it and add its own usage",
        ],
        current.unwrap_or(0),
    )?];
    settings.role = Some(role);
    if role.serves() {
        own_hub(&mut questions, &mut settings, role, computer)?;
    } else {
        remote_hub(&mut questions, &mut settings, computer)?;
    }
    if role.sends() {
        usage(&mut questions, &mut settings, computer)?;
    }
    settings.language = questions.value(
        "Language of the dashboard: auto, en, zh-TW, zh-CN, ko, ja, pt-BR or es",
        settings.language.tag(),
        |tag| Language::choice(tag).ok_or_else(|| invalid("Enter one of these languages.")),
    )?;

    questions.ask.say("");
    for (name, value) in review(&settings, role) {
        questions.ask.say(&format!("{name:<10} {value}"));
    }
    if !questions.yes("Save", true)? {
        questions.ask.say("Nothing was saved.");
        return Ok(false);
    }
    settings.save(folder)?;
    let file = path(folder);
    questions.ask.say(&format!("Saved in {}.", file.display()));
    if !cfg!(windows) {
        questions
            .ask
            .say("The secret is in that file as plain text. Only your user can read the file.");
    }
    questions.ask.say(
        "Nothing starts by itself when you sign in. Start it with token-monitor-agent, or with token-monitor-agent run for a service.",
    );
    Ok(true)
}

fn own_hub<A: Ask>(
    questions: &mut Questions<'_, A>,
    settings: &mut Settings,
    role: Role,
    computer: &Computer<'_>,
) -> io::Result<()> {
    let saved: Option<SocketAddrV4> = settings.bind.parse().ok();
    let open = saved.is_some_and(|bind| !bind.ip().is_loopback());
    let open = questions.choice(
        "Who can reach the Hub?",
        &[
            "Only this computer",
            "Other devices in a private network or over Tailscale",
        ],
        usize::from(open),
    )? == 1;
    let ip = if open {
        let current = saved
            .map(|bind| *bind.ip())
            .filter(|ip| !ip.is_loopback())
            .or(computer.address);
        let current = current.map_or_else(String::new, |ip| ip.to_string());
        questions.value("Address of this computer", &current, |answer| {
            answer
                .parse::<Ipv4Addr>()
                .ok()
                .filter(|ip| !ip.is_loopback() && crate::hub::allowed_bind(*ip))
                .ok_or_else(|| invalid("Enter a private or Tailscale IPv4 address."))
        })?
    } else {
        Ipv4Addr::LOCALHOST
    };
    let port = saved.map_or(17324, |bind| bind.port());
    let port = questions.value("Port", &port.to_string(), |answer| {
        answer
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or_else(|| invalid("Enter a port from 1 to 65535."))
    })?;
    // Nobody else has to know the secret of a Hub that only this agent uses.
    let private = role == Role::Both && !open;
    let secret = questions.secret(settings.own_secret.as_ref(), private)?;
    settings.own_secret = Some(match secret {
        Some(secret) => secret,
        None => {
            let id = || uuid::Uuid::new_v4().simple().to_string();
            Secret::new(&(id() + &id()))?
        }
    });
    settings.bind = SocketAddrV4::new(ip, port).to_string();
    HubSettings::new(&settings.bind, "generated".to_owned())?;
    settings.session_titles = questions.yes(
        "Let devices share session titles through this Hub",
        settings.session_titles,
    )?;
    Ok(())
}

fn remote_hub<A: Ask>(
    questions: &mut Questions<'_, A>,
    settings: &mut Settings,
    computer: &Computer<'_>,
) -> io::Result<()> {
    loop {
        let hub = questions.value("Hub address", &settings.hub, |answer| {
            Endpoint::address(answer)
                .map(|_| answer.to_owned())
                .map_err(invalid)
        })?;
        let same = |saved: &str| {
            let address = |text| Endpoint::address(text).ok();
            address(saved).is_some_and(|saved| Some(saved) == address(&hub))
        };
        // Another Hub never gets the secret of this one.
        let saved = settings.secret.as_ref().filter(|_| same(&settings.hub));
        let local = Endpoint::address(&hub).is_ok_and(|url| {
            url.scheme() == "https" || matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
        });
        if !local {
            questions.ask.say(
                "HTTP shows the secret and the usage to others in that network. Use it over Tailscale or in a network you trust.",
            );
        }
        settings.secret = questions.secret(saved, false)?;
        settings.hub = hub;
        let secret = settings.hub_secret(None)?;
        match (computer.check)(&settings.hub, &secret) {
            Ok(()) => questions
                .ask
                .say("The Hub answered and accepts the secret."),
            Err(problem) => {
                questions.ask.say(problem);
                if !questions.yes("Keep this Hub anyway", false)? {
                    continue;
                }
            }
        }
        return Ok(());
    }
}

fn usage<A: Ask>(
    questions: &mut Questions<'_, A>,
    settings: &mut Settings,
    computer: &Computer<'_>,
) -> io::Result<()> {
    if computer.sent_elsewhere {
        questions.ask.say(
            "Token Monitor sends the usage of this computer right now. It is counted once, so this agent can only start after the app or the other agent stops sending.",
        );
    }
    let name = Some(settings.name.clone())
        .filter(|name| !name.is_empty())
        .or_else(|| computer.name.clone())
        .unwrap_or_else(|| "Token Monitor Agent".to_owned());
    settings.name = questions.value("Name of this computer on the Hub", &name, valid_name)?;
    settings.clients = questions.value(
        "Tools to read, as Tokscale client IDs",
        &settings.clients,
        |answer| parse_clients(answer).map(|_| answer.to_owned()),
    )?;
    let scanner = if settings.scanner.as_os_str().is_empty() {
        &computer.scanner
    } else {
        &settings.scanner
    };
    settings.scanner = questions.value(
        "Tokscale program",
        &scanner.display().to_string(),
        |answer| {
            if answer.is_empty() {
                return Err(invalid("Enter the path of the Tokscale program."));
            }
            Ok(PathBuf::from(answer))
        },
    )?;
    settings.interval = questions.value(
        "Seconds between updates",
        &settings.interval.to_string(),
        |answer| {
            answer
                .parse()
                .ok()
                .filter(|seconds| (1..=1800).contains(seconds))
                .ok_or_else(|| invalid("Choose an interval from 1 to 1800 seconds."))
        },
    )?;
    Ok(())
}

/// The choices, without a secret.
fn review(settings: &Settings, role: Role) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if role.serves() {
        rows.push(("Hub", format!("listens on {}", settings.bind)));
    } else {
        rows.push(("Hub", settings.hub.clone()));
    }
    rows.push(("Secret", "set".to_owned()));
    if role.sends() {
        rows.push(("Device", settings.name.clone()));
        rows.push(("Tools", settings.clients.clone()));
        rows.push(("Tokscale", settings.scanner.display().to_string()));
        rows.push(("Updates", format!("every {} seconds", settings.interval)));
    }
    rows.push(("Language", settings.language.tag().to_owned()));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::DEFAULT_BIND;
    use std::cell::RefCell;

    struct Script {
        answers: Vec<&'static str>,
        shown: String,
    }

    impl Script {
        fn next(&mut self, question: &str) -> io::Result<String> {
            self.shown += question;
            self.shown.push('\n');
            if self.answers.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(self.answers.remove(0).to_owned())
        }
    }

    impl Ask for Script {
        fn say(&mut self, text: &str) {
            self.shown += text;
            self.shown.push('\n');
        }

        fn line(&mut self, question: &str) -> io::Result<String> {
            self.next(question)
        }

        fn secret(&mut self, question: &str) -> io::Result<String> {
            self.next(question)
        }
    }

    fn answer(
        folder: &Path,
        answers: &[&'static str],
        check: &dyn Fn(&str, &str) -> Result<(), &'static str>,
    ) -> (io::Result<bool>, String) {
        let mut script = Script {
            answers: answers.to_vec(),
            shown: String::new(),
        };
        let computer = Computer {
            name: Some("generated-pc".into()),
            scanner: "tokscale".into(),
            address: Some(Ipv4Addr::new(100, 64, 0, 7)),
            sent_elsewhere: true,
            check,
        };
        let result = run(&mut script, folder, &computer);
        if result.is_ok() {
            assert!(script.answers.is_empty(), "{:?}", script.answers);
        }
        (result, script.shown)
    }

    #[test]
    fn a_secret_is_asked_again_for_another_hub_and_never_shown() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("agent");
        let tried = RefCell::new(Vec::new());
        let check = |hub: &str, secret: &str| {
            tried.borrow_mut().push((hub.to_owned(), secret.to_owned()));
            Ok(())
        };
        let first = [
            "1",
            "http://192.168.1.5:17324",
            "generated-first",
            "",
            "codex",
            "",
            "60",
            "ja",
            "",
        ];
        let (saved, shown) = answer(&folder, &first, &check);
        assert!(saved.unwrap());
        assert!(shown.contains("It is counted once"));
        assert!(shown.contains("HTTP shows the secret"));
        assert!(shown.contains("Nothing starts by itself"));
        let settings = Settings::open(&folder).unwrap();
        assert_eq!(settings.role, Some(Role::Agent));
        assert_eq!(settings.name, "generated-pc");
        assert_eq!(
            (settings.clients.as_str(), settings.interval),
            ("codex", 60)
        );
        assert_eq!(settings.language, Language::Japanese);

        // The same address keeps the secret, however it is written.
        let same = ["", "http://192.168.1.5:17324/", "", "", "", "", "", "", ""];
        let (saved, again) = answer(&folder, &same, &check);
        assert!(saved.unwrap());
        assert!(again.contains("Enter keeps the saved one"));
        // Another one needs its own.
        let other = [
            "",
            "https://hub.example",
            "",
            "generated-second",
            "",
            "",
            "",
            "",
            "",
            "",
        ];
        let (saved, moved) = answer(&folder, &other, &check);
        assert!(saved.unwrap());
        assert!(!moved.contains("keeps the saved one"));
        let sent: Vec<_> = tried.take().into_iter().map(|(_, secret)| secret).collect();
        assert_eq!(
            sent,
            ["generated-first", "generated-first", "generated-second"]
        );
        for shown in [shown, again, moved] {
            assert!(!shown.contains("generated-first") && !shown.contains("generated-second"));
        }
    }

    #[test]
    fn a_hub_is_closed_to_others_unless_an_address_and_a_secret_open_it() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("agent");
        let never = |_: &str, _: &str| -> Result<(), &'static str> { panic!("no Hub to check") };
        let both = ["3", "", "", "", "", "", "", "", "", "", ""];
        assert!(answer(&folder, &both, &never).0.unwrap());
        let settings = Settings::open(&folder).unwrap();
        assert_eq!(settings.role, Some(Role::Both));
        assert_eq!(settings.bind, DEFAULT_BIND);
        assert!(!settings.session_titles);
        let own = settings.own_secret.unwrap().open().unwrap();
        assert_eq!(own.len(), 64);

        // Other devices have to know the secret, so nothing is made up for them.
        let folder = root.path().join("open");
        let open = [
            "2",
            "2",
            "0.0.0.0",
            "8.8.8.8",
            "",
            "70000",
            "18000",
            "",
            "a b",
            "generated-own",
            "y",
            "",
            "",
        ];
        let (saved, shown) = answer(&folder, &open, &never);
        assert!(saved.unwrap());
        assert!(!shown.contains("generated-own"));
        let settings = Settings::open(&folder).unwrap();
        assert_eq!(settings.bind, "100.64.0.7:18000");
        assert!(settings.session_titles);
        assert_eq!(
            settings.own_secret.unwrap().open().unwrap(),
            "generated-own"
        );
    }

    #[test]
    fn leaving_early_or_declining_saves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("agent");
        let refuse = |_: &str, _: &str| Err("The Hub rejected the secret.");
        let answers = [
            "1",
            "",
            "generated-one",
            "n",
            "",
            "",
            "generated-two",
            "y",
            "",
            "",
            "",
            "",
            "",
            "n",
        ];
        for length in 0..answers.len() {
            let (result, _) = answer(&folder, &answers[..length], &refuse);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
        let (saved, shown) = answer(&folder, &answers, &refuse);
        assert!(!saved.unwrap());
        assert!(shown.contains("The Hub rejected the secret."));
        assert!(!folder.exists());
    }
}
