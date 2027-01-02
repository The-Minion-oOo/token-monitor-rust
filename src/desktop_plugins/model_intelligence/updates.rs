//! Newer scores from the address of the plugin, and the earlier publications.
//!
//! A thread reads the files of the plugin when its page opens. It ends with the page. When the
//! user allowed it, the thread also asks for newer scores, at most once an hour. The answer is
//! only kept when it is a complete list that is not older than the one shown.

use super::{Metric, SCORES_LIMIT, Scores, Status};
use crate::outbound;
use crate::profile_json;
use chrono::{DateTime, TimeDelta, Utc};
use eframe::egui::{Context, ViewportId};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;
use tokio::sync::{Notify, watch};

/// The only address the plugin uses. The switch for the updates names it.
pub(crate) const ADDRESS: &str =
    "https://raw.githubusercontent.com/Javis603/token-monitor/model-data/v1.json";
const INTERVAL: TimeDelta = TimeDelta::hours(1);
/// After a check that failed.
const RETRY: TimeDelta = TimeDelta::minutes(15);
/// Between two checks that the reader asks for.
const SPACING: TimeDelta = TimeDelta::seconds(30);
const TIMEOUT: Duration = Duration::from_secs(15);
/// The days before the current publication.
const HISTORY: usize = 89;
const HISTORY_LIMIT: u64 = 16 * 1024 * 1024;
/// An answer grows a little when it is saved, for example from `5` to `5.0`.
const KEPT_LIMIT: u64 = 2 * SCORES_LIMIT;

const LOCK: &str = "model-intelligence.lock";

/// The scores that come with the app. Javis publishes them with the plugin.
const PACKAGED: &str = include_str!("snapshot.mjs");

/// The files of the plugin.
#[derive(Clone)]
pub(super) struct Files {
    profile: PathBuf,
    pub(super) packaged: Cow<'static, str>,
}

/// The last publication that was read, and when the address was asked.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Kept {
    scores: Option<Scores>,
    /// Milliseconds since 1970.
    checked_at: i64,
    attempted_at: i64,
    failed: bool,
}

#[derive(Default, Deserialize)]
struct History {
    publications: Vec<Scores>,
}

impl Files {
    pub(super) fn new(profile: &Path) -> Self {
        Self {
            profile: profile.to_owned(),
            packaged: PACKAGED.into(),
        }
    }

    fn kept(&self) -> PathBuf {
        self.profile.join("model-intelligence.json")
    }

    fn history(&self) -> PathBuf {
        self.profile.join("model-intelligence-history.json")
    }

    /// Waits a moment for a page that just closed or another window.
    fn lock(&self) -> io::Result<profile_json::DirectoryLock> {
        let mut tries = 40;
        loop {
            match profile_json::lock_directory(&self.profile, LOCK) {
                Err(_) if tries > 0 => thread::sleep(Duration::from_millis(25)),
                result => return result,
            }
            tries -= 1;
        }
    }

    pub(super) fn forget(&self) -> io::Result<()> {
        let lock = self.lock()?;
        // Earlier versions kept the scores of the package here.
        let package = self.profile.join("model-intelligence-package.json");
        let files = [package, self.kept(), self.history()];
        for file in files.into_iter().chain(self.set_aside()?) {
            remove(&file)?;
        }
        drop(lock);
        remove(&self.profile.join(LOCK))
    }

    /// The damaged files that [`State::attempt`] put beside the new one.
    fn set_aside(&self) -> io::Result<Vec<PathBuf>> {
        let next = profile_json::unreadable(&self.kept())?;
        let names = (1..).map(|number| {
            let name = format!("unreadable-{number}.json");
            self.kept().with_extension(name)
        });
        Ok(names.take_while(|name| *name != next).collect())
    }

    /// The last publication. Only a missing file is an empty one. `InvalidData` is damage. After
    /// any other error the file must stay as it is.
    fn read_kept(&self) -> io::Result<Kept> {
        let kept = match profile_json::read_limited::<Kept>(&self.kept(), KEPT_LIMIT) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Kept::default()),
            kept => kept?,
        };
        let readable = |scores: &Scores| scores.valid() && scores.published().is_some();
        if !kept.scores.as_ref().is_none_or(readable) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(kept)
    }

    /// The earlier publications. An unreadable file is an error, so that it is never replaced.
    fn read_history(&self) -> io::Result<Vec<Arc<Scores>>> {
        let history = profile_json::read_limited::<History>(&self.history(), HISTORY_LIMIT);
        let history = match history {
            Err(error) if error.kind() == io::ErrorKind::NotFound => History::default(),
            history => history?,
        };
        let mut publications = history.publications;
        publications.retain(|scores| scores.valid() && scores.published().is_some());
        publications.sort_by_key(|scores| scores.generated_at);
        Ok(publications.into_iter().map(Arc::new).collect())
    }
}

fn remove(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Everything the page needs from the files.
struct State {
    files: Files,
    package: Arc<Scores>,
    kept: Kept,
    history: io::Result<Vec<Arc<Scores>>>,
    check: Arc<Notify>,
}

impl State {
    fn load(files: Files) -> Option<Self> {
        Some(Self {
            package: Arc::new(Scores::packaged(&files.packaged)?),
            // The next attempt reads it again.
            kept: files.read_kept().unwrap_or_default(),
            history: files.read_history(),
            check: Arc::default(),
            files,
        })
    }

    /// The scores of the app replace an older publication. That one becomes history.
    fn current(&self) -> &Scores {
        let kept = self.kept.scores.as_ref();
        kept.filter(|kept| !kept.older_than(&self.package))
            .unwrap_or(&self.package)
    }

    fn status(&self, online: bool, checking: bool) -> Status {
        let scores = Arc::new(self.current().clone());
        let mut history = self.history.as_deref().unwrap_or_default().to_vec();
        if let Some(kept) = &self.kept.scores {
            history.retain(|earlier| earlier.day() < kept.day());
            if *scores != *kept {
                history.push(Arc::new(kept.clone()));
            }
        }
        let checked = DateTime::from_timestamp_millis(self.kept.checked_at);
        Status {
            scores,
            history,
            checked: checked.filter(|_| self.kept.checked_at > 0),
            checking,
            failed: online && self.kept.failed,
            online,
            check: Arc::clone(&self.check),
        }
    }

    /// How long to wait before the address may be asked again.
    fn wait(&self, now: DateTime<Utc>) -> TimeDelta {
        self.wait_for(now, false)
    }

    /// `asked` is whether the reader wants a check now.
    fn wait_for(&self, now: DateTime<Utc>, asked: bool) -> TimeDelta {
        let last = DateTime::from_timestamp_millis(self.kept.attempted_at).unwrap_or_default();
        // A time in the future was saved before the clock of this computer went back. `attempt`
        // starts the hour again.
        if last > now {
            return TimeDelta::zero();
        }
        let interval = if asked {
            SPACING
        } else if self.kept.failed {
            RETRY
        } else {
            INTERVAL
        };
        (last + interval - now).max(TimeDelta::zero())
    }

    /// Notes the attempt before anything is sent. Nothing may be sent when this fails.
    fn attempt(&mut self, now: DateTime<Utc>, asked: bool) -> io::Result<bool> {
        let _lock = self.files.lock()?;
        // Another window may have asked in the meantime.
        self.kept = match self.files.read_kept() {
            // It never gets better, and the checks would stop for good.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                profile_json::set_aside(&self.files.kept())?;
                Kept::default()
            }
            kept => kept?,
        };
        let history = self.files.read_history();
        // A damaged history doesn't stop the checks. One that can't be opened now would miss a day.
        if let Err(error) = &history
            && error.kind() != io::ErrorKind::InvalidData
        {
            return Err(error.kind().into());
        }
        self.history = history;
        if self.wait_for(now, asked) > TimeDelta::zero() {
            return Ok(false);
        }
        // Nothing tells how long ago a time in the future was.
        let clock_went_back = self.kept.attempted_at > now.timestamp_millis();
        self.kept.attempted_at = now.timestamp_millis();
        profile_json::write_limited(&self.files.kept(), &self.kept, KEPT_LIMIT)?;
        Ok(!clock_went_back)
    }

    /// Keeps a good answer. Anything else only leaves a note that the check failed.
    fn finish(&mut self, body: Option<Vec<u8>>, now: DateTime<Utc>, open: impl Fn() -> bool) {
        // The plugin may be gone, with its files and their lock.
        if !open() {
            return;
        }
        let Ok(_lock) = self.files.lock() else {
            self.kept.failed = true;
            return;
        };
        if !open() {
            return;
        }
        let scores = body.and_then(|body| accept(&body, self.current(), &self.package, now));
        let mut kept = self.kept.clone();
        kept.failed = scores.is_none();
        let mut archived = Ok(());
        if let Some(scores) = scores {
            archived = self.archive(&scores);
            kept.scores = Some(scores);
            kept.checked_at = now.timestamp_millis();
        }
        // Without its place in the history the old publication stays the current one.
        let write = || profile_json::write_limited(&self.files.kept(), &kept, KEPT_LIMIT);
        if archived.is_ok() && write().is_ok() {
            self.kept = kept;
        } else {
            self.kept.failed = true;
        }
    }

    /// Moves the kept publication to the history when `next` is from a later day.
    fn archive(&mut self, next: &Scores) -> io::Result<()> {
        let Some(kept) = &self.kept.scores else {
            return Ok(());
        };
        // An unreadable history is left alone. The new scores can still be shown.
        let Ok(history) = &mut self.history else {
            return Ok(());
        };
        if kept.day() >= next.day() {
            return Ok(());
        }
        let mut publications = history.clone();
        publications.retain(|earlier| earlier.day() < kept.day());
        publications.push(Arc::new(kept.clone()));
        // The newest ones stay, as many as the file has room for.
        let mut size = r#"{"publications":[]}"#.len();
        let mut fits = 0;
        for scores in publications.iter().rev().take(HISTORY) {
            size += serde_json::to_vec(&**scores)?.len() + 1;
            if size as u64 > HISTORY_LIMIT {
                break;
            }
            fits += 1;
        }
        publications.drain(..publications.len() - fits);
        #[derive(Serialize)]
        struct Saved<'a> {
            publications: Vec<&'a Scores>,
        }
        let saved = Saved {
            publications: publications.iter().map(|scores| &**scores).collect(),
        };
        profile_json::write_limited(&self.files.history(), &saved, HISTORY_LIMIT)?;
        *history = publications;
        Ok(())
    }
}

/// An answer that is complete and not older than `current`. The package says how many models a
/// complete list has.
fn accept(body: &[u8], current: &Scores, package: &Scores, now: DateTime<Utc>) -> Option<Scores> {
    let scores: Scores = serde_json::from_slice(body).ok()?;
    let published = scores.published()?;
    (scores.valid()
        && published <= now + TimeDelta::days(1)
        && scores.generated_at >= current.generated_at
        && !scores.older_than(current)
        && Metric::ALL
            .iter()
            .all(|metric| 2 * scores.count(*metric) >= package.count(*metric)))
    .then_some(scores)
}

/// Reads the address, or nothing after an error, a redirect or an answer that is too large. The
/// request has no user agent and nothing else about this computer.
async fn download(address: &str) -> Option<Vec<u8>> {
    // The proxy setting is read for each check because it can change.
    let client = outbound::current().client().timeout(TIMEOUT);
    let client = client.https_only(address == ADDRESS).build().ok()?;
    let mut response = client.get(address).send().await.ok()?;
    let size = response.content_length().unwrap_or_default();
    if response.status() != reqwest::StatusCode::OK || size > SCORES_LIMIT {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > SCORES_LIMIT as usize - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

/// The thread of an open page. It ends when this is dropped.
pub(super) struct Worker {
    _open: watch::Sender<()>,
    /// `None` stands for scores that can't be read.
    pub(super) statuses: Receiver<Option<Status>>,
}

impl Worker {
    /// Without an address the files are read once and nothing is sent.
    pub(super) fn start(files: Files, address: Option<String>, ctx: Context) -> io::Result<Self> {
        let (open, closed) = watch::channel(());
        let (sender, statuses) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        thread::Builder::new()
            .name("model-scores".into())
            .spawn(move || {
                let publish = |status| publish(&sender, &ctx, status);
                let Some(state) = State::load(files) else {
                    publish(None);
                    return;
                };
                if publish(Some(state.status(address.is_some(), false)))
                    && let Some(address) = address
                {
                    runtime.block_on(run(state, &address, closed, publish));
                }
            })?;
        Ok(Self {
            _open: open,
            statuses,
        })
    }
}

fn publish(sender: &Sender<Option<Status>>, ctx: &Context, status: Option<Status>) -> bool {
    let sent = sender.send(status).is_ok();
    if sent {
        ctx.request_repaint_of(ViewportId::ROOT);
    }
    sent
}

/// Asks once an hour until the page closes.
async fn run(
    mut state: State,
    address: &str,
    mut closed: watch::Receiver<()>,
    publish: impl Fn(Option<Status>) -> bool,
) {
    let mut wait = state.wait(Utc::now());
    let check = Arc::clone(&state.check);
    loop {
        // The sender is dropped with the page and never sends anything.
        let asked = tokio::select! {
            biased;
            _ = closed.changed() => return,
            () = check.notified() => true,
            () = tokio::time::sleep(wait.to_std().unwrap_or_default()) => false,
        };
        match state.attempt(Utc::now(), asked) {
            Ok(true) => {}
            Ok(false) => {
                wait = state.wait(Utc::now());
                publish(Some(state.status(true, false)));
                continue;
            }
            Err(_) => {
                state.kept.failed = true;
                wait = RETRY;
                publish(Some(state.status(true, false)));
                continue;
            }
        }
        publish(Some(state.status(true, true)));
        let body = tokio::select! {
            biased;
            _ = closed.changed() => return,
            body = download(address) => body,
        };
        state.finish(body, Utc::now(), || closed.has_changed().is_ok());
        wait = state.wait(Utc::now()).max(TimeDelta::minutes(1));
        if !publish(Some(state.status(true, false))) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_plugins::model_intelligence::tests::{scores, source};
    use chrono::NaiveDate;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn at(day: &str) -> DateTime<Utc> {
        format!("{day}T12:00:00Z").parse().unwrap()
    }

    /// A generated publication of a day.
    fn publication(day: &str) -> Scores {
        let mut scores = scores(day);
        scores.generated_at = at(day).timestamp_millis();
        scores
    }

    fn body(scores: &Scores) -> Option<Vec<u8>> {
        Some(serde_json::to_vec(scores).unwrap())
    }

    fn installed(package: &str) -> (tempfile::TempDir, Files) {
        let profile = tempfile::tempdir().unwrap();
        let mut files = Files::new(profile.path());
        files.packaged = source(package).into();
        (profile, files)
    }

    fn days(state: &State) -> Vec<String> {
        let status = state.status(true, false);
        let history = status.history.iter().chain([&status.scores]);
        history.map(|scores| scores.day().to_string()).collect()
    }

    #[test]
    fn the_address_is_asked_once_an_hour_by_all_windows_together() {
        let (_profile, files) = installed("2026-12-01");
        let now = at("2026-12-10");
        let mut state = State::load(files.clone()).unwrap();
        let mut other = State::load(files.clone()).unwrap();
        assert!(state.attempt(now, false).unwrap());
        assert!(!state.attempt(now, false).unwrap() && !other.attempt(now, false).unwrap());
        assert_eq!(other.wait(now), TimeDelta::hours(1));
        // The reader can ask for it earlier.
        assert_eq!(other.wait_for(now, true), SPACING);
        // An answer that never came and a new start count as well.
        let mut later = State::load(files).unwrap();
        assert!(!later.attempt(now + TimeDelta::minutes(59), false).unwrap());
        assert!(later.attempt(now + TimeDelta::minutes(60), false).unwrap());
        // A clock that went back neither allows a second request nor stops the checks for long.
        let back = now - TimeDelta::days(30);
        assert!(!state.attempt(back, false).unwrap());
        assert_eq!(state.wait(back), TimeDelta::hours(1));
        assert!(!other.attempt(back + TimeDelta::minutes(59), false).unwrap());
        assert!(other.attempt(back + TimeDelta::minutes(60), false).unwrap());
    }

    #[test]
    fn nothing_is_asked_when_the_attempt_cannot_be_noted() {
        let (_profile, files) = installed("2026-12-01");
        let mut state = State::load(files.clone()).unwrap();
        std::fs::create_dir(files.kept()).unwrap();
        assert!(state.attempt(at("2026-12-10"), false).is_err());
    }

    #[test]
    fn files_that_cannot_be_read_now_are_never_replaced() {
        let (_profile, files) = installed("2026-12-01");
        let mut state = State::load(files.clone()).unwrap();
        for day in ["2026-12-04", "2026-12-05"] {
            assert!(state.attempt(at(day), false).unwrap());
            state.finish(body(&publication(day)), at(day), || true);
        }
        for file in [files.kept(), files.history()] {
            let before = std::fs::read(&file).unwrap();
            // Another program holds the file for a moment.
            let held = crate::platform::testing::shut(&file);
            let mut state = State::load(files.clone()).unwrap();
            assert!(state.attempt(at("2026-12-06"), false).is_err());
            drop(held);
            assert_eq!(std::fs::read(&file).unwrap(), before);
        }
        let mut later = State::load(files.clone()).unwrap();
        assert_eq!(days(&later), ["2026-12-04", "2026-12-05"]);
        assert!(later.attempt(at("2026-12-06"), false).unwrap());
    }

    #[test]
    fn a_damaged_file_is_kept_aside_and_the_checks_go_on() {
        let (profile, files) = installed("2026-12-01");
        let aside = |number| {
            let name = format!("model-intelligence.unreadable-{number}.json");
            profile.path().join(name)
        };
        let damaged = [
            &b"{broken"[..],
            br#"{"scores":{"schema":1},"attemptedAt":1}"#,
        ];
        for (number, damaged) in (1..).zip(damaged) {
            std::fs::write(files.kept(), damaged).unwrap();
            let mut state = State::load(files.clone()).unwrap();
            let now = at("2026-12-08");
            assert!(state.attempt(now, false).unwrap());
            assert_eq!(std::fs::read(aside(number)).unwrap(), damaged);
            // The hour counts again from this attempt.
            assert!(!state.attempt(now, false).unwrap());
            let next = publication("2026-12-08");
            state.finish(body(&next), now, || true);
            assert!(!state.kept.failed);
            let later = State::load(files.clone()).unwrap();
            assert_eq!(*later.status(true, false).scores, next);
        }
        assert!(aside(1).exists() && aside(2).exists());
        files.forget().unwrap();
        assert_eq!(std::fs::read_dir(profile.path()).unwrap().count(), 0);
    }

    #[test]
    fn publications_become_history_once_a_day() {
        let (_profile, files) = installed("2026-12-01");
        let mut state = State::load(files.clone()).unwrap();
        for (day, hour) in [("2026-12-02", 0), ("2026-12-03", 0), ("2026-12-03", 2)] {
            let mut next = publication(day);
            next.generated_at += hour * 3_600_000;
            state.finish(body(&next), at(day) + TimeDelta::days(1), || true);
            assert!(!state.kept.failed);
            assert_eq!(*state.status(true, false).scores, next);
        }
        assert_eq!(days(&state), ["2026-12-02", "2026-12-03"]);
        let checked = state.status(true, false).checked;
        assert_eq!(checked, Some(at("2026-12-04")));

        let mut state = State::load(files.clone()).unwrap();
        assert_eq!(days(&state), ["2026-12-02", "2026-12-03"]);
        let first: NaiveDate = "2026-12-04".parse().unwrap();
        for day in first.iter_days().take(120) {
            let day = day.to_string();
            state.finish(body(&publication(&day)), at(&day), || true);
        }
        let kept = days(&State::load(files).unwrap());
        assert_eq!(kept.len(), HISTORY + 1);
        assert_eq!(kept.last().unwrap(), "2027-04-02");
    }

    #[test]
    fn the_largest_answers_and_a_full_history_can_be_read_again() {
        let (_profile, files) = installed("2026-12-01");
        let mut state = State::load(files.clone()).unwrap();
        let first: NaiveDate = "2026-12-04".parse().unwrap();
        // Many short models, so that spaces and names of fields weigh the most.
        let mut large = scores("2026-12-04");
        let model = large.models[0].clone();
        for index in 0.. {
            let mut model = model.clone();
            model.id = format!("a/{index}");
            large.models.push(model);
            if index % 500 == 0
                && serde_json::to_vec(&large).unwrap().len() > SCORES_LIMIT as usize - 150_000
            {
                break;
            }
        }
        for day in first.iter_days().take(25) {
            let day = day.to_string();
            let mut next = large.clone();
            next.price_date = day.parse().unwrap();
            next.generated_at = at(&day).timestamp_millis();
            let body = body(&next).unwrap();
            assert!(body.len() < SCORES_LIMIT as usize);
            state.finish(Some(body), at(&day), || true);
            assert!(!state.kept.failed, "{day}");
        }
        let shown = days(&state);
        assert!((15..25).contains(&shown.len()), "{shown:?}");
        assert_eq!(shown.last().unwrap(), "2026-12-28");
        assert_eq!(days(&State::load(files.clone()).unwrap()), shown);
        assert!(std::fs::metadata(files.history()).unwrap().len() <= 16 * 1024 * 1024);
    }

    #[test]
    fn a_failed_or_odd_answer_changes_nothing_that_was_saved() {
        let (_profile, files) = installed("2026-12-01");
        let mut state = State::load(files.clone()).unwrap();
        for day in ["2026-12-04", "2026-12-05"] {
            state.finish(body(&publication(day)), at(day), || true);
        }
        let shown = days(&state);
        let history = std::fs::read(files.history()).unwrap();
        let good = publication("2026-12-06");
        let odd = |change: fn(&mut Scores)| {
            let mut scores = good.clone();
            change(&mut scores);
            body(&scores)
        };
        let answers = [
            None,
            Some(b"<html></html>".to_vec()),
            Some(b"{}".to_vec()),
            odd(|scores| scores.generated_at = 0),
            odd(|scores| scores.generated_at -= 3 * 86_400_000),
            odd(|scores| scores.generated_at += 30 * 86_400_000),
            odd(|scores| scores.price_date = "2026-12-04".parse().unwrap()),
            odd(|scores| scores.schema = 2),
            odd(|scores| scores.models[0].input = 0.0),
            odd(|scores| scores.models.truncate(2)),
            odd(|scores| scores.models.clear()),
        ];
        for answer in answers {
            state.finish(answer, at("2026-12-06"), || true);
            assert!(state.kept.failed);
            assert!(state.status(true, false).failed);
            // With the updates off the last failure doesn't matter.
            assert!(!state.status(false, false).failed);
            assert_eq!(days(&state), shown);
            let saved = State::load(files.clone()).unwrap();
            assert_eq!(days(&saved), shown);
            assert_eq!(std::fs::read(files.history()).unwrap(), history);
        }
        state.finish(body(&good), at("2026-12-06"), || true);
        assert!(!state.status(true, false).failed);
        assert_eq!(days(&state).last().unwrap(), "2026-12-06");
    }

    #[test]
    fn a_newer_app_keeps_the_earlier_publications() {
        let (_profile, mut files) = installed("2026-12-01");
        let mut state = State::load(files.clone()).unwrap();
        for day in ["2026-12-04", "2026-12-05"] {
            state.finish(body(&publication(day)), at(day), || true);
        }
        files.packaged = source("2026-12-20").into();
        let mut state = State::load(files.clone()).unwrap();
        assert!(state.status(true, false).scores.published().is_none());
        assert_eq!(days(&state), ["2026-12-04", "2026-12-05", "2026-12-20"]);
        // Older scores than those of the app are not taken.
        state.finish(body(&publication("2026-12-19")), at("2026-12-19"), || true);
        assert!(state.kept.failed);
        state.finish(body(&publication("2026-12-21")), at("2026-12-21"), || true);
        assert_eq!(days(&state), ["2026-12-04", "2026-12-05", "2026-12-21"]);
    }

    #[test]
    fn an_unreadable_history_is_left_alone() {
        let (_profile, files) = installed("2026-12-01");
        std::fs::write(files.history(), "damaged").unwrap();
        let mut state = State::load(files.clone()).unwrap();
        for day in ["2026-12-04", "2026-12-05"] {
            state.finish(body(&publication(day)), at(day), || true);
        }
        assert_eq!(days(&state), ["2026-12-05"]);
        assert_eq!(std::fs::read(files.history()).unwrap(), b"damaged");
    }

    #[test]
    fn a_page_that_closed_saves_nothing_and_the_data_can_be_deleted() {
        let (profile, files) = installed("2026-12-01");
        let mut state = State::load(files.clone()).unwrap();
        state.finish(body(&publication("2026-12-04")), at("2026-12-04"), || false);
        assert!(!files.kept().exists());
        for day in ["2026-12-04", "2026-12-05"] {
            state.finish(body(&publication(day)), at(day), || true);
        }
        assert!(files.kept().exists() && files.history().exists());
        // An earlier version saved the scores of the package.
        std::fs::write(profile.path().join("model-intelligence-package.json"), "{}").unwrap();
        files.forget().unwrap();
        // An answer that comes after that brings no file back either.
        state.finish(body(&publication("2026-12-06")), at("2026-12-06"), || false);
        assert_eq!(std::fs::read_dir(profile.path()).unwrap().count(), 0);
    }

    /// Answers one request on this computer and hands back what was asked.
    fn serve(answer: Vec<u8>) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1.json", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let length = socket.read(&mut request).unwrap();
            let _ = socket.write_all(&answer);
            String::from_utf8(request[..length].to_vec()).unwrap()
        });
        (address, server)
    }

    fn answer(status: &str, body: &[u8]) -> Vec<u8> {
        let head = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
        [head.as_bytes(), body].concat()
    }

    #[test]
    fn an_open_page_gets_newer_scores_and_the_request_says_nothing_about_the_user() {
        let (_profile, files) = installed("2026-12-01");
        let mut next = scores("2026-12-02");
        next.generated_at = Utc::now().timestamp_millis();
        let (address, server) = serve(answer("200 OK", &body(&next).unwrap()));
        let worker = Worker::start(files.clone(), Some(address), Context::default()).unwrap();
        let statuses: Vec<_> = (0..3)
            .map(|_| worker.statuses.recv_timeout(TIMEOUT).unwrap().unwrap())
            .collect();
        assert_eq!(
            statuses
                .iter()
                .map(|status| status.checking)
                .collect::<Vec<_>>(),
            [false, true, false]
        );
        assert!(statuses[2].checked.is_some() && !statuses[2].failed);
        assert_eq!(*statuses[2].scores, next);
        let request = server.join().unwrap().to_lowercase();
        let mut lines: Vec<_> = request.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(lines.remove(0), "get /v1.json http/1.1");
        lines.sort_unstable();
        assert!(lines.len() == 2 && lines[0] == "accept: */*", "{lines:?}");
        assert!(lines[1].starts_with("host: 127.0.0.1:"));
        // The page is still open, but the next check is an hour away.
        assert!(worker.statuses.try_recv().is_err());
        assert!(State::load(files).unwrap().wait(Utc::now()) > TimeDelta::minutes(59));
    }

    #[test]
    fn without_permission_the_page_only_reads_its_files() {
        let (_profile, files) = installed("2026-12-01");
        let worker = Worker::start(files.clone(), None, Context::default()).unwrap();
        let status = worker.statuses.recv_timeout(TIMEOUT).unwrap().unwrap();
        assert!(!status.online && !status.checking && status.checked.is_none());
        // The thread is gone and left no trace of an attempt.
        assert!(worker.statuses.recv_timeout(TIMEOUT).is_err());
        assert!(!files.kept().exists());
    }

    #[tokio::test]
    async fn redirects_errors_and_large_answers_are_refused() {
        let (elsewhere, _unused) = serve(answer("200 OK", b"{}"));
        let redirect = format!("302 Found\r\nLocation: {elsewhere}");
        let large = vec![b' '; SCORES_LIMIT as usize + 1];
        let declared = format!("200 OK\r\nContent-Length: {}", large.len());
        for refused in [
            answer(&redirect, b""),
            answer("404 Not Found", b"{}"),
            answer("200 OK", &large),
            answer(&declared, b""),
        ] {
            let (address, _server) = serve(refused);
            assert!(download(&address).await.is_none());
        }
        let (address, _server) = serve(answer("200 OK", b"{}"));
        assert_eq!(download(&address).await.unwrap(), b"{}");
    }
}
