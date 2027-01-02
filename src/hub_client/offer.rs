use super::sender::{Arrived, MAX_UPLOAD_BYTES, SessionPages, TitleOffer, Upload};
use crate::history::{SessionDay, SessionDayError, SharedDays};
use crate::hub::fixed_ranges::outbound::{
    BuildError, Choices, SessionUploads, TurnStates, add_to_totals,
};
use crate::transcripts::SharedTitles;
use axum::body::Bytes;
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;

/// The sessions of the days before today.
pub(crate) type PriorDays = Result<Arc<SharedDays>, SessionDayError>;

/// A usage summary to send. Its session pages are built away from the window's thread.
pub(crate) struct Offer {
    device: Arc<str>,
    summary: Value,
    bytes: Bytes,
    expires: DateTime<Utc>,
    sessions: Sessions,
    built: AtomicBool,
    arrived: Arrived,
}

pub(crate) enum Sessions {
    Disabled,
    Preparing,
    TooLarge,
    Ready(Box<SessionSource>),
}

/// The sessions of the last days. The large parts are shared with the window.
pub(crate) struct SessionSource {
    pub today: SessionDay,
    pub days: Arc<SharedDays>,
    pub connection: uuid::Uuid,
    /// Which of the sessions run or wait. This only goes along with the details.
    pub states: Arc<TurnStates>,
    pub titles: Option<Titles>,
    /// Whether times, models and costs go along.
    pub details: bool,
    /// Whether the names of the projects go along.
    pub projects: bool,
}

/// The titles that go along with the sessions.
pub(crate) struct Titles {
    /// Who shares them, for the Hub to tell two apps with one device ID apart.
    pub owner: Arc<str>,
    /// Takes the sharing over from an earlier owner, which only the app that runs the Hub does.
    pub claims: bool,
    pub names: Arc<SharedTitles>,
}

impl Offer {
    pub(crate) fn new(
        device: &str,
        summary: Value,
        observed: DateTime<Utc>,
        interval: Duration,
        sessions: Sessions,
    ) -> Option<Self> {
        let day_end = summary["periodWindows"]["today"]["endsAt"]
            .as_str()?
            .parse::<DateTime<Utc>>()
            .ok()?;
        let expiration = TimeDelta::from_std(interval * 3).ok()?;
        let bytes: Bytes = serde_json::to_vec(&summary).ok()?.into();
        (bytes.len() <= MAX_UPLOAD_BYTES).then_some(Self {
            device: device.into(),
            expires: day_end.min(observed.checked_add_signed(expiration)?),
            summary,
            bytes,
            sessions,
            built: AtomicBool::new(false),
            arrived: Arrived::default(),
        })
    }

    pub(super) fn is_built(&self) -> bool {
        self.built.load(Ordering::Relaxed)
    }

    pub(super) fn has_arrived(&self) -> bool {
        self.arrived.get()
    }

    /// What the person chose to share. Pages built for another choice are never sent.
    fn choices(&self) -> ([bool; 3], Option<Arc<str>>) {
        let (owner, details) = match &self.sessions {
            Sessions::Ready(source) => {
                let titles = source.titles.as_ref();
                (titles.map(|titles| titles.owner.clone()), source.details)
            }
            _ => (None, false),
        };
        let shares = !matches!(self.sessions, Sessions::Disabled);
        let projects = self.summary["projectsEnabled"] == true;
        ([shares, details, projects], owner)
    }

    fn build(&self) -> Upload {
        let (mut session_pages, mut titles) = match &self.sessions {
            Sessions::Disabled => (SessionPages::Disabled, None),
            Sessions::Preparing => (SessionPages::Preparing, None),
            Sessions::TooLarge => (SessionPages::TooLarge, None),
            Sessions::Ready(source) => source.pages(&self.device, &self.summary["updatedAt"]),
        };
        const PERIODS: [&str; 2] = ["today", "month"];
        let mut summary = self.summary.clone();
        let mut bytes = self.bytes.clone();
        let mut inline = [None; 2];
        if let Sessions::Ready(source) = &self.sessions {
            inline = source.add_to_totals(&self.device, &mut summary);
            for (period, omitted) in PERIODS.iter().zip(inline) {
                if let Some(omitted) = omitted.filter(|omitted| *omitted > 0) {
                    summary["sessionDetailsOmitted"][period] = omitted.into();
                }
            }
            if titles.is_some() {
                // The Hub can keep the titles that it has until the next pages are there.
                summary["sessionTitlesShared"] = true.into();
            }
            match serde_json::to_vec(&summary) {
                Ok(more) if more.len() <= MAX_UPLOAD_BYTES => bytes = more.into(),
                _ => {
                    summary = self.summary.clone();
                    inline = [None; 2];
                }
            }
        }
        let mut daily_bytes = None;
        let mut without_live = None;
        if let SessionPages::Ready(ranges) = &mut session_pages
            && ranges.daily.is_some()
        {
            if titles.is_some() {
                // A reader of Javis's app prefers these sessions to the titled ones of the pages.
                let mut plain = summary.clone();
                if crate::hub_wire::leave_out_sessions(&mut plain) {
                    without_live = Some(plain);
                }
            }
            for ((period, all), inline) in PERIODS.iter().zip(ranges.omitted).zip(inline) {
                // The titles are only in the pages, so then a reader still has to look there.
                let count = inline.filter(|_| titles.is_none()).unwrap_or(all as u64);
                for summary in [Some(&mut summary), without_live.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    if count > 0 && summary["periods"][period].is_object() {
                        summary["sessionDetailsOmitted"][period] = count.into();
                    }
                }
            }
            if summary.get("sessionDetailsOmitted").is_some() {
                daily_bytes = serde_json::to_vec(&summary)
                    .ok()
                    .filter(|bytes| bytes.len() <= MAX_UPLOAD_BYTES)
                    .map(Bytes::from);
                if daily_bytes.is_none() {
                    ranges.daily = None;
                    if let Some(offer) = &mut titles {
                        offer.plans.daily = None;
                    }
                    titles = titles.filter(|offer| offer.plans.named.is_some());
                    if ranges.named.is_none() {
                        session_pages = SessionPages::TooLarge;
                    }
                }
            }
        }
        Upload {
            device: self.device.clone(),
            bytes,
            daily_without_live: without_live
                .filter(|_| daily_bytes.is_some())
                .and_then(|summary| Some(serde_json::to_vec(&summary).ok()?.into())),
            daily_bytes,
            expires: self.expires,
            session_pages,
            titles,
            arrived: self.arrived.clone(),
        }
    }
}

impl SessionSource {
    fn add_to_totals(&self, device: &str, summary: &mut Value) -> [Option<u64>; 2] {
        let choices = Choices {
            titles: None,
            details: self.details,
            projects: self.projects,
        };
        let (today, prior) = (&self.today, &self.days.prior);
        add_to_totals(summary, device, today, prior, &self.states, choices)
    }

    fn pages(&self, device: &str, observed_at: &Value) -> (SessionPages, Option<TitleOffer>) {
        let prepare = |titles| {
            SessionUploads::prepare(
                device,
                observed_at.as_str().ok_or(BuildError::Unavailable)?,
                &self.today,
                &self.days.prior,
                self.connection,
                Choices {
                    titles,
                    details: self.details,
                    projects: self.projects,
                },
            )
        };
        match prepare(None) {
            Ok(plain) => {
                let titles = self
                    .titles
                    .as_ref()
                    .filter(|titles| !titles.names.is_empty())
                    .and_then(|titles| {
                        Some(TitleOffer {
                            owner: titles.owner.clone(),
                            claims: titles.claims,
                            plans: prepare(Some(&titles.names)).ok()?,
                        })
                    });
                (SessionPages::Ready(plain), titles)
            }
            Err(BuildError::Unavailable) => (SessionPages::Preparing, None),
            Err(BuildError::TooLarge) => (SessionPages::TooLarge, None),
        }
    }
}

/// Turns the newest offer into an upload on a blocking thread, one at a time.
pub(super) async fn build(
    mut offers: watch::Receiver<Option<Arc<Offer>>>,
    uploads: watch::Sender<Option<Arc<Upload>>>,
) {
    let publish = |upload: Option<Arc<Upload>>| {
        uploads.send_if_modified(|last| {
            let changed = *last != upload;
            *last = upload;
            changed
        });
    };
    let mut published = None;
    loop {
        let offer = offers.borrow_and_update().clone();
        if let Some(offer) = offer {
            // An offer in between can be missed, so the last upload is checked as well.
            if published.take_if(|last| *last != offer.choices()).is_some() {
                publish(None);
            }
            let source = offer.clone();
            let mut building = tokio::task::spawn_blocking(move || source.build());
            let mut withdrawn = false;
            let mut newer = false;
            let upload = loop {
                tokio::select! {
                    biased;
                    change = offers.changed(), if !withdrawn => {
                        if change.is_err() {
                            return;
                        }
                        newer = true;
                        let latest = offers.borrow_and_update();
                        withdrawn = latest.as_ref().is_none_or(|next| next.choices() != offer.choices());
                        if withdrawn {
                            publish(None);
                        }
                    }
                    built = &mut building => break built.ok(),
                }
            };
            if !withdrawn {
                published = upload.is_some().then(|| offer.choices());
                publish(upload.map(Arc::new));
            }
            offer.built.store(true, Ordering::Relaxed);
            if newer {
                continue;
            }
        } else {
            publish(None);
        }
        if offers.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{DailyTotal, SessionCount};
    use crate::usage::{Tool, core_counts};
    use chrono::{Days, NaiveDate};
    use serde_json::json;

    /// One day with `count` Codex sessions of 10 tokens.
    fn day(date: NaiveDate, count: u64) -> SessionDay {
        SessionDay {
            totals: DailyTotal::new(date, core_counts(count * 10, 0)),
            sessions: (0..count)
                .map(|index| {
                    let mut identity = [0; 32];
                    identity[..8].copy_from_slice(&index.to_le_bytes());
                    SessionCount {
                        tool: Tool::Codex,
                        identity,
                        title_key: Some(identity),
                        tokens: 10,
                        facts: Default::default(),
                    }
                })
                .collect(),
        }
    }

    fn offer(sessions: Sessions) -> Offer {
        let now = Utc::now();
        let summary = json!({
            "updatedAt": now,
            "periods": {"today": {"totalTokens": 30}},
            "periodWindows": {"today": {"endsAt": now + TimeDelta::hours(1)}},
        });
        Offer::new(
            "generated",
            summary,
            now,
            Duration::from_secs(300),
            sessions,
        )
        .unwrap()
    }

    fn sessions(count: u64) -> Sessions {
        let date = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        let prior = (1..=30).rev().map(|back| day(date - Days::new(back), 1));
        Sessions::Ready(Box::new(SessionSource {
            today: day(date, count),
            days: Arc::new(SharedDays {
                prior: prior.collect(),
                ..SharedDays::default()
            }),
            details: false,
            projects: false,
            states: Arc::default(),
            connection: uuid::Uuid::nil(),
            titles: Some(Titles {
                owner: "generated-owner".into(),
                claims: false,
                names: Arc::new([([0; 32], "Generated title".to_owned())].into()),
            }),
        }))
    }

    #[tokio::test]
    async fn an_offer_becomes_a_summary_with_plain_pages_titled_pages_and_counts() {
        let (send, offers) = watch::channel(Some(Arc::new(offer(sessions(3)))));
        let (uploads, mut ready) = watch::channel(None);
        assert!(!send.borrow().as_ref().unwrap().is_built());
        let worker = tokio::spawn(build(offers, uploads));
        let upload = ready
            .wait_for(Option::is_some)
            .await
            .unwrap()
            .clone()
            .unwrap();
        let SessionPages::Ready(plain) = &upload.session_pages else {
            panic!("the pages are missing");
        };
        let titled = &upload.titles.as_ref().unwrap().plans;
        let has_title = |plan: &SessionUploads| {
            let bodies = &plan.daily.as_ref().unwrap().bodies;
            bodies
                .iter()
                .any(|body| String::from_utf8_lossy(body).contains("Generated title"))
        };
        assert!(!has_title(plain) && has_title(titled));
        let read = |bytes: &Bytes| serde_json::from_slice::<Value>(bytes).unwrap();
        assert!(read(&upload.bytes).get("sessionDetailsOmitted").is_none());
        // Javis's Hub doesn't add titles to live sessions, so it only gets those in the pages.
        for (body, live) in [
            (upload.daily_bytes.as_ref(), true),
            (upload.daily_without_live.as_ref(), false),
        ] {
            let body = read(body.unwrap());
            assert_eq!(body["sessionTitlesShared"], true);
            assert_eq!(body["sessionDetailsOmitted"]["today"], 3);
            assert_eq!(body["periods"]["today"].get("sessions").is_some(), live);
            assert!(!body.to_string().contains("Generated title"));
        }
        // This summary has no Month, so only Today can count sessions.
        assert_eq!(
            read(upload.daily_bytes.as_ref().unwrap())["sessionDetailsOmitted"],
            json!({"today": 3})
        );
        drop(send);
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn pages_built_for_a_withdrawn_choice_are_never_sent() {
        // Enough sessions that the build is still running when the choice changes.
        for next in [None, Some(offer(Sessions::Disabled))] {
            let shares = next.is_some();
            let (send, offers) = watch::channel(Some(Arc::new(offer(sessions(4000)))));
            let (uploads, mut ready) = watch::channel(None);
            let worker = tokio::spawn(build(offers, uploads));
            tokio::task::yield_now().await;
            let first = send.borrow().clone().unwrap();
            assert!(!first.is_built());
            send.send_replace(next.map(Arc::new));
            while !first.is_built() {
                assert!(ready.borrow().is_none());
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            if shares {
                let upload = ready.wait_for(Option::is_some).await.unwrap().clone();
                assert!(upload.unwrap().session_pages == SessionPages::Disabled);
            }
            drop(send);
            worker.await.unwrap();
            assert_eq!(ready.borrow().is_some(), shares);
        }
    }

    #[tokio::test]
    async fn an_upload_ends_before_the_next_choice_is_built() {
        let (send, offers) = watch::channel(Some(Arc::new(offer(sessions(3)))));
        let (uploads, mut ready) = watch::channel(None);
        let worker = tokio::spawn(build(offers, uploads));
        ready.wait_for(Option::is_some).await.unwrap();
        ready.borrow_and_update();
        // The channel keeps only the newest offer, so the worker never sees the withdrawal.
        let Sessions::Ready(mut untitled) = sessions(4000) else {
            unreachable!();
        };
        untitled.titles = None;
        let next = Arc::new(offer(Sessions::Ready(untitled)));
        send.send_replace(None);
        send.send_replace(Some(next.clone()));
        ready.changed().await.unwrap();
        assert!(ready.borrow_and_update().is_none() && !next.is_built());
        ready.changed().await.unwrap();
        assert!(ready.borrow().as_ref().unwrap().titles.is_none());

        // The same choices keep the last upload until the new one is ready.
        let Sessions::Ready(mut newer) = sessions(5) else {
            unreachable!();
        };
        newer.titles = None;
        ready.borrow_and_update();
        send.send_replace(Some(Arc::new(offer(Sessions::Ready(newer)))));
        ready.changed().await.unwrap();
        assert!(ready.borrow().is_some());
        drop(send);
        worker.await.unwrap();
    }
}
