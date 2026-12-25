//! The questions of `token-monitor-agent setup`.

use super::screen::cells;
use super::settings::{Role, Secret, Settings, path};
use super::texts::Text;
use super::words::Word;
use super::{parse_clients, term, valid_name};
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
    pub(super) check: &'a dyn Fn(&str, &str) -> Result<(), Text>,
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
    language: Language,
}

impl<A: Ask> Questions<'_, A> {
    fn text(&self, text: Text) -> &'static str {
        text.of(self.language)
    }

    fn say(&mut self, text: Text) {
        self.ask.say(text.of(self.language));
    }

    /// Asks until `read` accepts the answer. Enter alone takes the value in brackets.
    fn value<T>(
        &mut self,
        question: &str,
        current: &str,
        read: impl Fn(&str) -> Result<T, Text>,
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
                Err(problem) => self.say(problem),
            }
        }
    }

    fn choice(&mut self, title: Text, choices: &[Text], current: usize) -> io::Result<usize> {
        self.ask.say(&format!("\n{}", self.text(title)));
        for (index, choice) in choices.iter().enumerate() {
            self.ask
                .say(&format!("  {}  {}", index + 1, self.text(*choice)));
        }
        self.value(
            self.text(Text::Choice),
            &(current + 1).to_string(),
            |answer| {
                answer
                    .parse::<usize>()
                    .ok()
                    .filter(|choice| (1..=choices.len()).contains(choice))
                    .map(|choice| choice - 1)
                    .ok_or(Text::BadChoice)
            },
        )
    }

    fn yes(&mut self, question: Text, current: bool) -> io::Result<bool> {
        let hint = if current { "Y/n" } else { "y/N" };
        self.value(self.text(question), hint, |answer| match answer {
            "Y/n" => Ok(true),
            "y/N" => Ok(false),
            _ if answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes") => Ok(true),
            _ if answer.eq_ignore_ascii_case("n") || answer.eq_ignore_ascii_case("no") => Ok(false),
            _ => Err(Text::YesOrNo),
        })
    }

    /// Asks for a secret. Enter alone keeps a saved one, which is never shown.
    fn secret(&mut self, saved: Option<&Secret>, optional: bool) -> io::Result<Option<Secret>> {
        let question = self.text(match (saved, optional) {
            (Some(_), _) => Text::HiddenSecretOrKeep,
            (None, true) => Text::HiddenSecretOrCreate,
            (None, false) => Text::HiddenSecret,
        });
        loop {
            let answer = self.ask.secret(&format!("{question}: "))?;
            let answer = answer.trim();
            if answer.is_empty() && (saved.is_some() || optional) {
                return Ok(saved.cloned());
            }
            // Any address will do for a check of the secret alone.
            match Endpoint::new("http://127.0.0.1", answer) {
                Ok(_) => return Secret::new(answer).map(Some),
                Err(_) => self.say(Text::BadSecret),
            }
        }
    }
}

/// Asks for everything the role needs and saves it. Returns whether anything was saved.
pub(super) fn run(ask: &mut impl Ask, folder: &Path, computer: &Computer<'_>) -> io::Result<bool> {
    let (mut settings, more) = Settings::open_to_change(folder)?;
    let mut questions = Questions {
        ask,
        language: settings.shown_in(),
    };
    questions.say(Text::Intro);
    let tags = Language::CHOICES.map(Language::tag).join(", ");
    settings.language = questions.value(
        &Text::ChooseLanguage.with(questions.language, &tags),
        settings.language.tag(),
        |tag| Language::choice(tag).ok_or(Text::BadLanguage),
    )?;
    questions.language = settings.shown_in();
    let roles = [Role::Agent, Role::Hub, Role::Both];
    let current = roles.iter().position(|role| Some(*role) == settings.role);
    let role = roles[questions.choice(
        Text::WhatToDo,
        &[Text::RoleAgent, Text::RoleHub, Text::RoleBoth],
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

    questions.ask.say("");
    for line in table(&review(&settings, role, questions.language)) {
        questions.ask.say(&line);
    }
    if !questions.yes(Text::Save, true)? {
        questions.say(Text::NothingSaved);
        return Ok(false);
    }
    if more {
        let copy = Settings::keep_copy(folder)?.display().to_string();
        let kept = Text::CopyKept.with(questions.language, &copy);
        questions.ask.say(&kept);
    }
    settings.save(folder)?;
    let file = path(folder).display().to_string();
    let saved = Text::SavedIn.with(questions.language, &file);
    questions.ask.say(&saved);
    if !cfg!(windows) {
        questions.say(Text::PlainSecret);
    }
    questions.say(Text::NothingStarts);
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
        Text::WhoReaches,
        &[Text::OnlyThis, Text::OtherDevices],
        usize::from(open),
    )? == 1;
    let ip = if open {
        let current = saved
            .map(|bind| *bind.ip())
            .filter(|ip| !ip.is_loopback())
            .or(computer.address);
        let current = current.map_or_else(String::new, |ip| ip.to_string());
        questions.value(questions.text(Text::OwnAddress), &current, |answer| {
            answer
                .parse::<Ipv4Addr>()
                .ok()
                .filter(|ip| !ip.is_loopback() && crate::hub::allowed_bind(*ip))
                .ok_or(Text::BadOwnAddress)
        })?
    } else {
        Ipv4Addr::LOCALHOST
    };
    let port = saved.map_or(17324, |bind| bind.port());
    let port = questions.value(questions.text(Text::Port), &port.to_string(), |answer| {
        answer
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or(Text::BadPort)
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
    settings.session_titles = questions.yes(Text::ShareTitles, settings.session_titles)?;
    Ok(())
}

fn remote_hub<A: Ask>(
    questions: &mut Questions<'_, A>,
    settings: &mut Settings,
    computer: &Computer<'_>,
) -> io::Result<()> {
    loop {
        let hub = questions.value(questions.text(Text::HubAddress), &settings.hub, |answer| {
            Endpoint::address(answer)
                .map(|_| answer.to_owned())
                .map_err(|_| Text::BadHubAddress)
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
            questions.say(Text::HttpWarning);
        }
        settings.secret = questions.secret(saved, false)?;
        settings.hub = hub;
        let secret = settings.hub_secret(None)?;
        match (computer.check)(&settings.hub, &secret) {
            Ok(()) => questions.say(Text::HubAccepts),
            Err(problem) => {
                questions.say(problem);
                if !questions.yes(Text::KeepHub, false)? {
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
        questions.say(Text::AgentWaits);
    }
    let name = Some(settings.name.clone())
        .filter(|name| !name.is_empty())
        .or_else(|| computer.name.clone())
        .unwrap_or_else(|| "Token Monitor Agent".to_owned());
    settings.name = questions.value(questions.text(Text::OwnName), &name, |name| {
        valid_name(name).map_err(|_| Text::BadName)
    })?;
    settings.clients = questions.value(
        questions.text(Text::ToolsToRead),
        &settings.clients,
        |answer| {
            parse_clients(answer)
                .map(|_| answer.to_owned())
                .map_err(|_| Text::BadTools)
        },
    )?;
    let scanner = if settings.scanner.as_os_str().is_empty() {
        &computer.scanner
    } else {
        &settings.scanner
    };
    settings.scanner = questions.value(
        questions.text(Text::ScannerPath),
        &scanner.display().to_string(),
        |answer| {
            if answer.is_empty() {
                return Err(Text::BadScanner);
            }
            Ok(PathBuf::from(answer))
        },
    )?;
    settings.interval = questions.value(
        questions.text(Text::Seconds),
        &settings.interval.to_string(),
        |answer| {
            answer
                .parse()
                .ok()
                .filter(|seconds| (1..=1800).contains(seconds))
                .ok_or(Text::BadSeconds)
        },
    )?;
    Ok(())
}

/// The choices, without a secret.
fn review(settings: &Settings, role: Role, language: Language) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    let mut add = |name: Text, value| rows.push((name.of(language), value));
    let hub = if role.serves() {
        Word::ListeningOn.with(language, &settings.bind)
    } else {
        settings.hub.clone()
    };
    add(Text::HubAddress, hub);
    add(Text::Secret, Text::SecretSet.of(language).to_owned());
    if role.sends() {
        add(Text::Device, settings.name.clone());
        add(Text::Tools, settings.clients.clone());
        add(Text::ScannerPath, settings.scanner.display().to_string());
        let interval = settings.interval.to_string();
        add(Text::Updates, Text::EverySeconds.with(language, &interval));
    }
    add(Text::Language, settings.language.tag().to_owned());
    rows
}

/// The names in a column that is as wide as the longest one looks.
pub(super) fn table(rows: &[(&str, String)]) -> Vec<String> {
    let width = rows.iter().map(|(name, _)| cells(name)).max().unwrap_or(0);
    let line = |(name, value): &(&str, String)| {
        let gap = " ".repeat(width - cells(name) + 2);
        format!("{name}{gap}{value}")
    };
    rows.iter().map(line).collect()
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
        check: &dyn Fn(&str, &str) -> Result<(), Text>,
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
            "ja",
            "1",
            "http://192.168.1.5:17324",
            "generated-first",
            "",
            "codex",
            "",
            "60",
            "",
        ];
        let (saved, shown) = answer(&folder, &first, &check);
        assert!(saved.unwrap());
        // Everything after the first question is in the chosen language.
        assert!(shown.contains("集計は一度だけ"));
        assert!(shown.contains("HTTP では"));
        assert!(shown.contains("自動で始まるものはありません"));
        let settings = Settings::open(&folder).unwrap();
        assert_eq!(settings.role, Some(Role::Agent));
        assert_eq!(settings.name, "generated-pc");
        assert_eq!(
            (settings.clients.as_str(), settings.interval),
            ("codex", 60)
        );
        assert_eq!(settings.language, Language::Japanese);

        // The same address keeps the secret, however it is written.
        let same = [
            "en",
            "",
            "http://192.168.1.5:17324/",
            "",
            "",
            "",
            "",
            "",
            "",
        ];
        let (saved, again) = answer(&folder, &same, &check);
        assert!(saved.unwrap());
        assert!(again.contains("Enter keeps the saved one"));
        // Another one needs its own.
        let other = [
            "",
            "",
            "https://hub.example",
            "",
            "generated-second",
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
        let never = |_: &str, _: &str| -> Result<(), Text> { panic!("no Hub to check") };
        let both = ["en", "3", "", "", "", "", "", "", "", "", ""];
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
            "en",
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
        let refuse = |_: &str, _: &str| Err(Text::SecretRejected);
        let answers = [
            "en",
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
            "n",
        ];
        for length in 0..answers.len() {
            let (result, _) = answer(&folder, &answers[..length], &refuse);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
        let (saved, shown) = answer(&folder, &answers, &refuse);
        assert!(!saved.unwrap());
        assert!(shown.contains("the Hub rejected the secret"));
        assert!(!folder.exists());
    }

    #[test]
    fn a_damaged_file_or_one_from_a_newer_version_is_kept_beside_the_new_one() {
        let root = tempfile::tempdir().unwrap();
        let never = |_: &str, _: &str| -> Result<(), Text> { panic!("no Hub to check") };
        let newer = r#"{"role":"mirror","language":"fr","bind":"127.0.0.1:4711","ownSecret":null}"#;
        for (number, old) in ["{", newer].into_iter().enumerate() {
            std::fs::write(path(root.path()), old).unwrap();
            let start = ["en", "3", "", "", "generated-secret", "", "", "", "", ""];
            // Leaving early changes nothing.
            assert!(answer(root.path(), &start, &never).0.is_err());
            assert_eq!(std::fs::read_to_string(path(root.path())).unwrap(), old);

            let (saved, shown) = answer(root.path(), &[&start[..], &["y"]].concat(), &never);
            assert!(saved.unwrap(), "{shown}");
            let copy = root
                .path()
                .join(format!("agent.unreadable-{}.json", number + 1));
            assert!(shown.contains(&copy.display().to_string()), "{shown}");
            assert_eq!(std::fs::read_to_string(copy).unwrap(), old);
            let settings = Settings::open(root.path()).unwrap();
            assert_eq!(settings.role, Some(Role::Both));
            assert_eq!(settings.bind.ends_with(":4711"), old == newer);
        }
    }
}
