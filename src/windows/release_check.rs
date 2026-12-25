use crate::desktop_locale::{Language, fill, language, phrase};
use crate::desktop_look::bold;
use crate::desktop_look::rows::{card_with, fold_row, menu_with, note, row_end, text_width};
use crate::outbound::Policy;
use crate::profile_json;
use eframe::egui::{Context, Ui, ViewportId};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, LINK, RETRY_AFTER};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::{env, thread, time::Duration};

mod notes;

const INSTALLED: &str = env!("CARGO_PKG_VERSION");
const FEED: &str = "https://api.github.com/repos/The-Minion-oOo/token-monitor-rust/releases";
const RELEASES: &str = "https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag";
const PAGE_SIZE: u8 = 30;
const PAGES: u8 = 8;
const PAGE_LIMIT: usize = 4 * 1024 * 1024;
/// Without notes for the app, this much of the page is shown.
const PREVIEW_CHARS: usize = 1_200;
const BODY_CHARS: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Channel {
    Stable,
    Preview,
}

impl Channel {
    fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Preview => "Preview",
        }
    }

    fn for_version(version: &str) -> Self {
        if Version::parse(version).is_ok_and(|version| !version.pre.is_empty()) {
            Self::Preview
        } else {
            Self::Stable
        }
    }
}

#[derive(Deserialize)]
struct Entry {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
}

#[derive(Debug)]
struct Release {
    version: Version,
    tag: String,
    notes: String,
    /// What the notes say to the user, once somebody opened them.
    read: Option<(Language, Vec<notes::Group>)>,
}

impl Release {
    fn read_notes(&mut self, language: Language) {
        if self.read.as_ref().is_none_or(|(read, _)| *read != language) {
            self.read = Some((language, notes::read(&self.notes, language)));
        }
    }
}

fn prefer(latest: &mut Option<Release>, releases: Vec<Entry>, channel: Channel) {
    for entry in releases {
        let tag = entry.tag_name;
        let Ok(version) = Version::parse(tag.strip_prefix('v').unwrap_or(&tag)) else {
            continue;
        };
        if entry.draft
            || (channel == Channel::Stable && (entry.prerelease || !version.pre.is_empty()))
            || latest
                .as_ref()
                .is_some_and(|latest| version.cmp_precedence(&latest.version) != Ordering::Greater)
        {
            continue;
        }
        let notes = entry
            .body
            .unwrap_or_default()
            .trim()
            .chars()
            .take(BODY_CHARS)
            .collect();
        *latest = Some(Release {
            version,
            tag,
            notes,
            read: None,
        });
    }
}

#[derive(Clone)]
struct Feed {
    url: String,
    local_fixture: bool,
}

impl Feed {
    fn open(benchmark: bool) -> Self {
        if benchmark
            && let Ok(port) = env::var("TOKEN_MONITOR_BENCHMARK_RELEASE_PORT")
            && let Ok(port) = port.parse::<u16>()
            && port != 0
        {
            return Self::fixture(port);
        }
        Self {
            url: FEED.to_owned(),
            local_fixture: false,
        }
    }

    fn fixture(port: u16) -> Self {
        Self {
            url: format!("http://127.0.0.1:{port}/releases"),
            local_fixture: true,
        }
    }

    fn check(&self, channel: Channel) -> Result<Option<Release>, CheckError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| CheckError::Network)?;
        // Like the desktop reference, this follows only the system proxy.
        let client = Policy::default()
            .client()
            .timeout(TIMEOUT)
            .connect_timeout(Duration::from_secs(4))
            .https_only(!self.local_fixture)
            .user_agent(concat!("TokenMonitorRust/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| CheckError::Network)?;
        runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, self.lookup(&client, channel))
                .await
                .map_err(|_| CheckError::Network)?
        })
    }

    async fn lookup(
        &self,
        client: &reqwest::Client,
        channel: Channel,
    ) -> Result<Option<Release>, CheckError> {
        let mut latest = None;
        for page in 1..=PAGES {
            let mut response = client
                .get(format!("{}?per_page={PAGE_SIZE}&page={page}", self.url))
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .map_err(|_| CheckError::Network)?;
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS
                || (status == StatusCode::FORBIDDEN
                    && (response.headers().contains_key(RETRY_AFTER)
                        || response
                            .headers()
                            .get("x-ratelimit-remaining")
                            .is_some_and(|value| value == "0")))
            {
                return Err(CheckError::RateLimited);
            }
            if status != StatusCode::OK {
                return Err(CheckError::Service);
            }
            let next = response.headers().get_all(LINK).iter().any(|value| {
                value
                    .to_str()
                    .is_ok_and(|links| links.contains("rel=\"next\""))
            });
            if response
                .content_length()
                .is_some_and(|bytes| bytes > PAGE_LIMIT as u64)
            {
                return Err(CheckError::Response);
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| CheckError::Network)? {
                if chunk.len() > PAGE_LIMIT - body.len() {
                    return Err(CheckError::Response);
                }
                body.extend_from_slice(&chunk);
            }
            let releases = serde_json::from_slice(&body).map_err(|_| CheckError::Response)?;
            prefer(&mut latest, releases, channel);
            if !next {
                return Ok(latest);
            }
        }
        Err(CheckError::Response)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CheckError {
    Network,
    RateLimited,
    Service,
    Response,
}

impl CheckError {
    fn label(self) -> &'static str {
        match self {
            Self::Network => "Could not reach GitHub. Check your connection and try again.",
            Self::RateLimited => "GitHub is limiting requests. Try again later.",
            Self::Service => "GitHub could not complete the check. Try again later.",
            Self::Response => "Could not read the release list. Try again later.",
        }
    }
}

type Report = Result<Option<Release>, CheckError>;

pub(super) struct Settings {
    path: PathBuf,
    channel: Channel,
    feed: Feed,
    pending: Option<Receiver<Report>>,
    report: Option<Report>,
    save_failed: bool,
}

impl Settings {
    pub(super) fn open(root: &Path, benchmark: bool) -> Self {
        let path = root.join("release-channel.json");
        let channel = profile_json::read_limited(&path, 128)
            .unwrap_or_else(|_| Channel::for_version(INSTALLED));
        Self {
            path,
            channel,
            feed: Feed::open(benchmark),
            pending: None,
            report: None,
            save_failed: false,
        }
    }

    fn select(&mut self, channel: Channel) {
        if channel == self.channel {
            return;
        }
        self.save_failed = profile_json::write(&self.path, &channel).is_err();
        if !self.save_failed {
            self.channel = channel;
            self.report = None;
        }
    }

    fn check(&mut self, ctx: &Context) {
        let (send, receive) = mpsc::channel();
        let channel = self.channel;
        let feed = self.feed.clone();
        let wake = ctx.clone();
        self.report = None;
        match thread::Builder::new()
            .name("release-check".into())
            .spawn(move || {
                let _ = send.send(feed.check(channel));
                wake.request_repaint_of(ViewportId::ROOT);
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(_) => self.report = Some(Err(CheckError::Service)),
        }
    }

    pub(super) fn poll(&mut self) {
        if let Some(response) = &self.pending {
            self.report = Some(match response.try_recv() {
                Ok(report) => report,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(CheckError::Service),
            });
            self.pending = None;
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        card_with(ui, "App updates", "GitHub releases", |ui| self.card_ui(ui));
    }

    fn card_ui(&mut self, ui: &mut Ui) {
        let pending = self.pending.is_some();
        ui.add_enabled_ui(!pending, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(bold(ui, concat!("v", env!("CARGO_PKG_VERSION"))));
                let check = phrase(ui, "Check for updates");
                row_end(ui, text_width(ui, check) + 20.0, |ui| {
                    if ui.button(check).clicked() {
                        self.check(ui.ctx());
                    }
                });
            });
            let mut channel = self.channel;
            menu_with(ui, "Release channel", channel.label(), |ui| {
                for option in [Channel::Stable, Channel::Preview] {
                    ui.selectable_value(&mut channel, option, phrase(ui, option.label()));
                }
            });
            self.select(channel);
        });
        if self.save_failed {
            note(
                ui,
                "Could not save the release channel. Choose it again to retry.",
            );
        }
        if pending {
            note(ui, "Checking for updates…");
            return;
        }
        match &mut self.report {
            None => {}
            Some(Err(error)) => note(ui, error.label()),
            Some(Ok(None)) => note(ui, "No published releases in this channel."),
            Some(Ok(Some(latest))) => {
                let newer = Version::parse(INSTALLED)
                    .is_ok_and(|installed| latest.version.cmp_precedence(&installed).is_gt());
                let message = if newer {
                    "Update available · {tag}"
                } else {
                    "Up to date · Latest {tag}"
                };
                note(ui, fill(ui, message, &[("tag", &latest.tag)]));
                if !latest.notes.is_empty() {
                    fold_row(ui, "Release notes preview", "", None, |ui| {
                        latest.read_notes(language(ui));
                        notes_ui(ui, latest);
                    });
                }
                ui.hyperlink_to(
                    phrase(ui, "View release notes"),
                    format!("{RELEASES}/{}", latest.tag),
                );
            }
        }
    }
}

fn notes_ui(ui: &mut Ui, release: &Release) {
    let groups = release.read.iter().flat_map(|(_, groups)| groups);
    if groups.clone().next().is_none() {
        let page = release.notes.chars();
        note(ui, page.take(PREVIEW_CHARS).collect::<String>());
    }
    for group in groups {
        ui.label(bold(ui, group.title.as_str()));
        for item in &group.items {
            note(ui, format!("• {item}"));
        }
        ui.add_space(4.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn entry(tag: &str, prerelease: bool, draft: bool) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "prerelease": prerelease,
            "draft": draft,
            "body": "Generated release notes"
        })
    }

    fn serve(
        replies: Vec<(&'static str, &'static str, String)>,
    ) -> (Feed, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let feed = Feed::fixture(listener.local_addr().unwrap().port());
        let requests = thread::spawn(move || {
            replies
                .into_iter()
                .map(|(status, headers, body)| {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut reader = BufReader::new(&mut stream);
                    let mut start = String::new();
                    reader.read_line(&mut start).unwrap();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                            break;
                        }
                    }
                    write!(
                        stream,
                        "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                    start
                })
                .collect()
        });
        (feed, requests)
    }

    #[test]
    fn the_notes_of_a_release_are_read_once_for_each_language() {
        let body = |title: &str| {
            let page = |language| {
                format!(
                    "<!-- app-update-notes:{language}:start -->\n### {title} {language}\n- One\n\
                     <!-- app-update-notes:{language}:end -->\n"
                )
            };
            page("en") + &page("es")
        };
        let mut release = Release {
            version: Version::new(1, 0, 0),
            tag: "v1.0.0".into(),
            notes: body("First"),
            read: None,
        };
        let mut title = |language, change: Option<&str>| {
            if let Some(title) = change {
                release.notes = body(title);
            }
            release.read_notes(language);
            release.read.as_ref().unwrap().1[0].title.clone()
        };
        assert_eq!(title(Language::English, None), "First en");
        // The text of a release never changes, so this shows that nothing reads it again.
        assert_eq!(title(Language::English, Some("Second")), "First en");
        assert_eq!(title(Language::Spanish, None), "Second es");
    }

    #[test]
    fn selects_across_pages_and_filters_the_stable_channel() {
        for channel in [Channel::Stable, Channel::Preview] {
            let first = serde_json::json!([
                entry("v0.2.0", false, false),
                entry("v0.3.0-preview.9", true, false),
                entry("v0.9.0", false, true),
                entry("v0.8.0-rc.1", false, true)
            ]);
            let second = serde_json::json!([
                entry("v0.3.0-preview.10", true, false),
                entry("v0.2.1", false, false),
                entry("v0.2.5-dev", false, false),
                entry("v0.2.9", true, true),
                entry("not-a-release", false, false)
            ]);
            let (feed, requests) = serve(vec![
                (
                    "200 OK",
                    "Link: <http://ignored.invalid/page>; rel=\"next\"\r\n",
                    first.to_string(),
                ),
                ("200 OK", "", second.to_string()),
            ]);
            let release = feed.check(channel).unwrap().unwrap();
            let expected = if channel == Channel::Stable {
                "v0.2.1"
            } else {
                "v0.3.0-preview.10"
            };
            assert_eq!(release.tag, expected);
            assert_eq!(release.notes, "Generated release notes");
            let requests = requests.join().unwrap();
            assert!(requests[0].contains("page=1 "));
            assert!(requests[1].contains("page=2 "));
        }
    }

    #[test]
    fn distinguishes_offline_throttled_invalid_and_empty_feeds() {
        let endpoint = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let offline = Feed::fixture(endpoint.local_addr().unwrap().port());
        drop(endpoint);
        assert_eq!(
            offline.check(Channel::Stable).unwrap_err(),
            CheckError::Network
        );

        for (status, headers, body, expected) in [
            (
                "403 Forbidden",
                "X-RateLimit-Remaining: 0\r\n",
                "{}",
                CheckError::RateLimited,
            ),
            ("404 Not Found", "", "{}", CheckError::Service),
            ("200 OK", "", "{}", CheckError::Response),
        ] {
            let (feed, requests) = serve(vec![(status, headers, body.into())]);
            assert_eq!(feed.check(Channel::Stable).unwrap_err(), expected);
            requests.join().unwrap();
        }
        let (feed, requests) = serve(vec![("200 OK", "", "[]".into())]);
        assert!(feed.check(Channel::Stable).unwrap().is_none());
        requests.join().unwrap();
    }

    #[test]
    fn saves_channel_and_retains_previous_choice_on_write_error() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path(), false);
        assert_eq!(settings.channel, Channel::for_version(INSTALLED));
        settings.select(Channel::Stable);
        assert_eq!(Settings::open(root.path(), false).channel, Channel::Stable);
        settings.path = root.path().to_owned();
        settings.select(Channel::Preview);
        assert!(settings.save_failed);
        assert_eq!(settings.channel, Channel::Stable);
        assert_eq!(Settings::open(root.path(), false).channel, Channel::Stable);
    }
}
