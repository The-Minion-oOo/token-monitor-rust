use crate::desktop_locale::{Language, fill, language, phrase};
use crate::desktop_look::rows::{
    BUTTON_ROW, card_with, divider, fold_row, menu_with, note, of_height, pill, row_end, rule,
    switch_row, text_width,
};
use crate::desktop_look::{Look, bold, bold_font, bordered, font, icons, outlined};
use crate::outbound::Policy;
use crate::profile_json;
use chrono::{DateTime, Utc};
use eframe::egui::{
    self, Color32, Context, Rect, Response, Role, Sense, Stroke, Ui, Vec2, ViewportId, WidgetInfo,
    pos2,
};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, LINK, RETRY_AFTER};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use std::{env, thread};

mod notes;

const INSTALLED: &str = env!("CARGO_PKG_VERSION");
const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const FEED: &str = "https://api.github.com/repos/The-Minion-oOo/token-monitor-rust/releases";
const RELEASES: &str = "https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag";
const PAGE_SIZE: u8 = 30;
const PAGES: u8 = 8;
const PAGE_LIMIT: usize = 4 * 1024 * 1024;
/// Without notes for the app, this much of the page is shown.
const PREVIEW_CHARS: usize = 1_200;
const BODY_CHARS: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);
/// How many of the skipped releases show their notes.
const SHOWN: usize = 20;
/// The blue of the button, in every theme.
const NEWS: Color32 = Color32::from_rgb(115, 189, 245);
const FIRST_CHECK: Duration = Duration::from_secs(15);
const NEXT_CHECK: Duration = Duration::from_secs(2 * 60 * 60);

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

/// Adds the releases of a page that belong to the channel.
fn collect(found: &mut Vec<Release>, page: Vec<Entry>, channel: Channel) {
    for entry in page {
        let tag = entry.tag_name;
        let Ok(version) = Version::parse(tag.strip_prefix('v').unwrap_or(&tag)) else {
            continue;
        };
        let preview = entry.prerelease || !version.pre.is_empty();
        if entry.draft || (channel == Channel::Stable && preview) {
            continue;
        }
        let notes = entry.body.unwrap_or_default();
        let notes = notes.trim().chars().take(BODY_CHARS).collect();
        found.push(Release {
            version,
            tag,
            notes,
            read: None,
        });
    }
}

/// The newest release, and before it every other one that is newer than `installed`.
fn since(mut found: Vec<Release>, installed: &Version) -> Vec<Release> {
    found.sort_by(|a, b| b.version.cmp_precedence(&a.version));
    found.dedup_by(|a, b| a.version == b.version);
    let newer = |release: &&Release| release.version.cmp_precedence(installed).is_gt();
    let newer = found.iter().take_while(newer).count();
    // One more than are shown, to know whether there are others.
    found.truncate(newer.clamp(1, SHOWN + 1));
    found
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

    fn check(&self, channel: Channel) -> Report {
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

    async fn lookup(&self, client: &reqwest::Client, channel: Channel) -> Report {
        let mut found = Vec::new();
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
            collect(&mut found, releases, channel);
            if !next {
                return Ok(since(found, &installed()));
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

/// The releases to show, the newest first.
type Report = Result<Vec<Release>, CheckError>;

fn installed() -> Version {
    Version::parse(INSTALLED).expect("Cargo version")
}

/// The choices about looking for releases. Nothing asks GitHub until they allow it.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Choices {
    automatic: bool,
    /// The release whose notice was closed.
    dismissed: Option<String>,
}

pub(super) struct Settings {
    path: PathBuf,
    channel: Channel,
    feed: Feed,
    pending: Option<Receiver<Report>>,
    /// What the last check that worked found, and when.
    found: Option<(Vec<Release>, DateTime<Utc>)>,
    failed: Option<CheckError>,
    save_failed: bool,
    choices_path: PathBuf,
    choices: Choices,
    next: Option<Instant>,
    /// The newest release whose notes were opened for the reader once.
    presented: Option<Version>,
}

impl Settings {
    pub(super) fn open(root: &Path, benchmark: bool) -> Self {
        let path = root.join("release-channel.json");
        let choices_path = root.join("update-checks.json");
        let channel = profile_json::read_limited(&path, 128)
            .unwrap_or_else(|_| Channel::for_version(INSTALLED));
        let choices: Choices = profile_json::read_limited(&choices_path, 1024).unwrap_or_default();
        let next = choices.automatic.then(|| Instant::now() + FIRST_CHECK);
        Self {
            path,
            channel,
            feed: Feed::open(benchmark),
            pending: None,
            found: None,
            failed: None,
            save_failed: false,
            choices,
            choices_path,
            next,
            presented: None,
        }
    }

    fn select(&mut self, channel: Channel) {
        if channel == self.channel {
            return;
        }
        self.save_failed = profile_json::write(&self.path, &channel).is_err();
        if !self.save_failed {
            self.channel = channel;
            self.found = None;
            self.failed = None;
            self.next = self.next.map(|_| Instant::now());
        }
    }

    fn keep(&mut self, choices: Choices) -> bool {
        self.save_failed = profile_json::write(&self.choices_path, &choices).is_err();
        if !self.save_failed {
            self.choices = choices;
        }
        !self.save_failed
    }

    pub(super) fn automatic(&self) -> bool {
        self.choices.automatic
    }

    /// Returns whether the choice is saved. Turning it on checks right away.
    pub(super) fn set_automatic(&mut self, automatic: bool) -> bool {
        let saved = self.keep(Choices {
            automatic,
            ..self.choices.clone()
        });
        // Suspend the timer even if a busy or unwritable profile could not save an opt-out.
        if saved || !automatic {
            self.next = (saved && automatic).then(Instant::now);
        }
        saved
    }

    fn check(&mut self, ctx: &Context) {
        let (send, receive) = mpsc::channel();
        let channel = self.channel;
        let feed = self.feed.clone();
        let wake = ctx.clone();
        self.next = self.next.map(|_| Instant::now() + NEXT_CHECK);
        match thread::Builder::new()
            .name("release-check".into())
            .spawn(move || {
                let _ = send.send(feed.check(channel));
                wake.request_repaint_of(ViewportId::ROOT);
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(_) => self.failed = Some(CheckError::Service),
        }
    }

    /// Takes the answer of a check, and starts the next one when it is time for it.
    pub(super) fn poll(&mut self, ctx: &Context) {
        if let Some(response) = &self.pending {
            let report = match response.try_recv() {
                Ok(report) => report,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(CheckError::Service),
            };
            self.pending = None;
            self.failed = None;
            match report {
                Ok(found) => self.found = Some((found, Utc::now())),
                Err(error) => self.failed = Some(error),
            }
        }
        if let Some(next) = self.next {
            match next.checked_duration_since(Instant::now()) {
                Some(wait) if !wait.is_zero() => {
                    ctx.request_repaint_after_for(wait, ViewportId::ROOT);
                }
                _ => self.check(ctx),
            }
        }
    }

    /// The releases that are newer than this one.
    fn newer(&self) -> &[Release] {
        let found = self.found.as_ref().map_or(&[][..], |(found, _)| found);
        let newer = |release: &Release| release.version.cmp_precedence(&installed()).is_gt();
        match found.first() {
            Some(newest) if newer(newest) => found,
            _ => &[],
        }
    }

    /// The newer release that has a button in the footer.
    pub(super) fn noticed(&self) -> Option<&String> {
        let tag = &self.newer().first()?.tag;
        (self.choices.dismissed.as_ref() != Some(tag)).then_some(tag)
    }

    /// The button in the footer for a newer release, until its notice is closed.
    pub(super) fn notice(&mut self, ui: &mut Ui) {
        let Some(tag) = self.noticed().cloned() else {
            return;
        };
        let label = fill(ui, "{tag} is available", &[("tag", &tag)]);
        let button = notice_button(ui, &label);
        let mut dismissed = false;
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&button));
        if !open {
            button
                .clone()
                .on_hover_ui(|ui| dismissed |= self.card(ui, &label));
        }
        egui::Popup::menu(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| dismissed |= self.card(ui, &label));
        if dismissed {
            egui::Popup::close_id(ui.ctx(), egui::Popup::default_response_id(&button));
            self.keep(Choices {
                dismissed: Some(tag),
                ..self.choices.clone()
            });
        }
    }

    /// The notes of the releases since this one. Returns whether the notice was closed.
    fn card(&mut self, ui: &mut Ui, title: &str) -> bool {
        let width = (ui.ctx().content_rect().width() - 24.0).min(320.0) - 24.0;
        ui.set_width(width.max(160.0));
        let mut dismissed = false;
        let muted = Look::of(ui).muted;
        let text = egui::RichText::new(phrase(ui, "Dismiss this version"));
        let text = text.font(font(ui, 9.5)).color(muted);
        let text = egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        ui.horizontal(|ui| {
            let room = ui.available_width() - text.size().x - 10.0;
            ui.vertical(|ui| {
                ui.set_width(room.max(0.0));
                ui.add(egui::Label::new(bold(ui, title)).wrap());
            });
            row_end(ui, text.size().x, |ui| {
                ui.spacing_mut().button_padding.x = 0.0;
                dismissed = ui.add(egui::Button::new(text).frame(false)).clicked();
            });
        });
        note(ui, fill(ui, "You have {tag}", &[("tag", &VERSION)]));
        let height = (ui.ctx().content_rect().height() - 140.0).clamp(60.0, 380.0);
        // The card can be higher than it was when it opened.
        let area = egui::ScrollArea::vertical();
        let area = area.max_height(height).min_scrolled_height(height);
        area.show(ui, |ui| self.notes(ui));
        dismissed
    }

    fn notes(&mut self, ui: &mut Ui) {
        let language = language(ui);
        let Some((found, _)) = &mut self.found else {
            return;
        };
        let several = found.len() > 1;
        for (index, release) in found.iter_mut().take(SHOWN).enumerate() {
            if index > 0 {
                rule(ui);
            }
            let page = format!("{RELEASES}/{}", release.tag);
            if several {
                release_link(ui, &release.tag, &page);
            }
            release.read_notes(language);
            notes_ui(ui, release);
            if !several {
                ui.hyperlink_to(phrase(ui, "View full release"), page);
            }
        }
        if found.len() > SHOWN {
            rule(ui);
            let older = phrase(ui, "Older releases on GitHub");
            ui.hyperlink_to(older, RELEASES.trim_end_matches("/tag"));
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        card_with(ui, "App updates", "GitHub releases", |ui| self.card_ui(ui));
    }

    fn card_ui(&mut self, ui: &mut Ui) {
        let pending = self.pending.is_some();
        let newest = self.newer().first();
        let newest = newest.map(|release| (release.version.clone(), release.tag.clone()));
        let look = Look::of(ui);
        let (text, color) = match (&newest, &self.found) {
            (Some((_, tag)), _) => (fill(ui, "{tag} is available", &[("tag", tag)]), look.accent),
            (None, Some((found, _))) if !found.is_empty() => {
                (phrase(ui, "Up to date").to_owned(), look.muted)
            }
            (None, Some(_)) => (String::new(), look.muted),
            (None, None) => (phrase(ui, "Not checked").to_owned(), look.muted),
        };
        let check = phrase(
            ui,
            if pending {
                "Checking for updates…"
            } else {
                "Check for updates"
            },
        );
        let button = text_width(ui, check) + 20.0;
        // Without the button beside it, the version needs a line of text only.
        let whole = text_width(ui, VERSION) + text_width(ui, &text) + button + 40.0;
        let height = if whole > ui.available_width() {
            18.0
        } else {
            BUTTON_ROW
        };
        let version = |ui: &mut Ui| {
            ui.label(bold(ui, VERSION));
            if !text.is_empty() {
                pill(ui, &text, color, color);
            }
            row_end(ui, button, |ui| {
                ui.spacing_mut().interact_size.y = BUTTON_ROW;
                if ui.add_enabled(!pending, egui::Button::new(check)).clicked() {
                    self.check(ui.ctx());
                }
            });
        };
        divider(ui);
        of_height(ui, height, |ui| ui.horizontal_wrapped(version));
        if let Some((found, at)) = &self.found {
            if found.is_empty() {
                note(ui, "No published releases in this channel.");
            }
            let age = language(ui).age(*at, Utc::now());
            note(ui, fill(ui, "Last checked {age}", &[("age", &age)]));
        }
        if let Some(error) = self.failed {
            note(ui, error.label());
        }
        let mut automatic = self.choices.automatic;
        if switch_row(ui, "Check for updates automatically", &mut automatic) {
            self.set_automatic(automatic);
        }
        note(
            ui,
            "Asks GitHub for new releases every two hours. Nothing is downloaded.",
        );
        let mut channel = self.channel;
        ui.add_enabled_ui(!pending, |ui| {
            menu_with(ui, "Release channel", channel.label(), |ui| {
                for option in [Channel::Stable, Channel::Preview] {
                    ui.selectable_value(&mut channel, option, phrase(ui, option.label()));
                }
            });
        });
        self.select(channel);
        if self.save_failed {
            note(ui, "Could not save the update settings. Try again.");
        }
        if let Some((version, tag)) = newest {
            // The notes of a release that was just found open once by themselves.
            let present = self.presented.as_ref() != Some(&version);
            let title = if self.newer().len() > 1 {
                fill(ui, "Changes since {tag}", &[("tag", &VERSION)])
            } else {
                fill(ui, "What’s new in {tag}", &[("tag", &tag)])
            };
            fold_row(ui, &title, "", present.then_some(true), |ui| self.notes(ui));
            self.presented = Some(version);
        }
    }
}

/// The footer button: a download arrow with a dot, as in the desktop app.
fn notice_button(ui: &mut Ui, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(super::chrome::FOOTER_CONTROL, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let look = Look::of(ui);
    let lit = response.hovered() || outlined(&response);
    let (fill, line) = if lit { (0.17, 0.52) } else { (0.1, 0.34) };
    let line = Stroke::new(1.0, look.tint(NEWS, line));
    bordered(ui.painter(), rect, 7, look.tint(NEWS, fill), line);
    let icon = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
    icons::paint(ui.painter(), icons::IMPORT, icon, NEWS);
    let dot = pos2(rect.right() - 10.5, rect.top() + 8.5);
    ui.painter().circle_filled(dot, 2.5, NEWS);
    response
}

fn notes_ui(ui: &mut Ui, release: &Release) {
    let groups = release.read.iter().flat_map(|(_, groups)| groups);
    if groups.clone().next().is_none() {
        let page = release.notes.chars();
        note(ui, page.take(PREVIEW_CHARS).collect::<String>());
    }
    let look = Look::of(ui);
    for group in groups {
        let title = egui::RichText::new(&group.title).font(bold_font(ui, 9.5));
        ui.add_space(2.0);
        ui.label(title.color(look.muted));
        for item in &group.items {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(4.0);
                let bullet = egui::RichText::new("•").font(font(ui, 10.0));
                ui.add_sized([13.0, 14.5], egui::Label::new(bullet.color(look.muted)));
                ui.vertical(|ui| ui.label(item_text(ui, item)));
            });
        }
        ui.add_space(2.0);
    }
}

/// Notes begin with their topic and a colon, which stands out. A colon deep in a sentence
/// isn't one.
fn item_text(ui: &Ui, item: &str) -> egui::text::LayoutJob {
    let look = Look::of(ui);
    let topic = item.find([':', '：']).filter(|at| {
        let before = &item[..*at];
        (1..=40).contains(&before.chars().count()) && !before.contains(['.', '!', '?', '。'])
    });
    let after = topic.map_or(0, |at| {
        at + item[at..].chars().next().map_or(0, char::len_utf8)
    });
    let (topic, rest) = item.split_at(after);
    let format = |font, color| egui::TextFormat {
        line_height: Some(14.5),
        ..egui::TextFormat::simple(font, color)
    };
    let mut text = egui::text::LayoutJob::default();
    text.append(topic, 0.0, format(bold_font(ui, 10.0), look.text));
    text.append(rest, 0.0, format(font(ui, 10.0), look.readable()));
    text
}

/// The version of a release, which opens its page.
fn release_link(ui: &mut Ui, tag: &str, page: &str) {
    let look = Look::of(ui);
    let text = egui::RichText::new(tag).font(bold_font(ui, 10.5));
    let label = egui::Label::new(text.color(look.text)).sense(Sense::click());
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let label = ui.add(label);
        let (sign, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        icons::paint(ui.painter(), icons::EXTERNAL_LINK, sign, look.text);
        label
    });
    let link = row.inner.on_hover_cursor(egui::CursorIcon::PointingHand);
    link.widget_info(|| WidgetInfo::labeled(Role::Link, true, tag));
    if link.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(page));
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
            let found = feed.check(channel).unwrap();
            let release = &found[0];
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
        assert!(feed.check(Channel::Stable).unwrap().is_empty());
        requests.join().unwrap();
    }

    fn release(tag: &str) -> Release {
        Release {
            version: Version::parse(&tag[1..]).unwrap(),
            tag: tag.into(),
            notes: "Generated release notes".into(),
            read: None,
        }
    }

    #[test]
    fn every_skipped_release_is_kept_and_otherwise_only_the_newest() {
        let found = || ["v0.2.0", "v0.4.0", "v0.3.0", "v0.1.0"].map(release).into();
        let tags = |installed: &str| -> Vec<String> {
            let installed = Version::parse(installed).unwrap();
            let shown = since(found(), &installed).into_iter();
            shown.map(|release| release.tag).collect()
        };
        assert_eq!(tags("0.1.5"), ["v0.4.0", "v0.3.0", "v0.2.0"]);
        assert_eq!(tags("0.4.0"), ["v0.4.0"]);
        assert_eq!(tags("0.5.0"), ["v0.4.0"]);
        assert!(since(Vec::new(), &Version::new(1, 0, 0)).is_empty());
    }

    #[test]
    fn nothing_is_asked_until_automatic_checks_are_on_and_a_notice_stays_closed() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let open = || Settings::open(root.path(), false);
        let mut settings = open();
        settings.poll(&ctx);
        assert!(!settings.automatic() && settings.next.is_none() && settings.pending.is_none());

        let (feed, requests) = serve(vec![(
            "200 OK",
            "",
            serde_json::json!([entry("v999.0.0", true, false)]).to_string(),
        )]);
        settings.feed = feed;
        settings.channel = Channel::Preview;
        assert!(settings.set_automatic(true) && open().automatic());
        settings.poll(&ctx);
        requests.join().unwrap();
        while settings.found.is_none() {
            assert_eq!(settings.failed, None);
            settings.poll(&ctx);
        }
        assert_eq!(settings.newer().len(), 1);
        assert!(settings.pending.is_none());
        let shown = |settings: &mut Settings, click: &[&str]| {
            crate::desktop_look::rows::clicked_all(click, |ui| {
                let before = ui.cursor();
                settings.notice(ui);
                ui.cursor() != before
            })
        };
        assert!(shown(&mut settings, &[]));
        shown(
            &mut settings,
            &["v999.0.0 is available", "Dismiss this version"],
        );
        assert!(!shown(&mut settings, &[]));
        assert_eq!(open().choices.dismissed.as_deref(), Some("v999.0.0"));
        settings.found.as_mut().unwrap().0[0] = release("v999.1.0");
        assert!(shown(&mut settings, &[]));
    }

    #[test]
    fn older_profiles_and_failed_opt_outs_leave_the_timer_suspended() {
        let root = tempfile::tempdir().unwrap();
        profile_json::write(&root.path().join("release-channel.json"), &Channel::Preview).unwrap();
        let open = || Settings::open(root.path(), true);
        let ctx = Context::default();
        for mut settings in [open(), {
            std::fs::write(root.path().join("update-checks.json"), "{").unwrap();
            open()
        }] {
            assert_eq!(settings.channel, Channel::Preview);
            settings.poll(&ctx);
            assert!(!settings.automatic() && settings.next.is_none() && settings.pending.is_none());
        }

        let mut settings = open();
        assert!(settings.set_automatic(true) && open().automatic());
        let saved_path = settings.choices_path.clone();
        settings.choices_path = root.path().join("blocked");
        std::fs::create_dir(&settings.choices_path).unwrap();
        assert!(!settings.set_automatic(false));
        settings.poll(&ctx);
        assert!(settings.save_failed && settings.next.is_none() && settings.pending.is_none());

        settings.choices_path = saved_path;
        assert!(settings.set_automatic(false));
        assert!(!open().automatic());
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

    #[test]
    fn a_note_begins_with_its_topic() {
        let ctx = Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let topic = |item: &str| {
                let text = item_text(ui, item);
                assert_eq!(text.text, item);
                text.sections[0].byte_range.end.0
            };
            assert_eq!(topic("Edge Dock: Shows the cache."), 10);
            assert_eq!(topic("The calendar keeps its place."), 0);
            assert_eq!(topic("One sentence. Then: more."), 0);
            assert_eq!(topic("搜尋：更快"), "搜尋：".len());
        });
        output.textures_delta.clear();
    }
}
