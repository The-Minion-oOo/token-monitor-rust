//! The scores and prices of the Model Intelligence plugin, and how they are ranked.

mod updates;
mod usage;

use chrono::{DateTime, NaiveDate, Utc};
use eframe::egui::Context;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::sync::Arc;
pub(crate) use updates::ADDRESS;
use updates::{Files, Worker};
pub(crate) use usage::Profile;

/// Three input tokens for each output token.
const INPUT_SHARE: f64 = 75.0;
const HIGHEST_RATE: f64 = 1e9;
/// The largest list of scores that is read.
const SCORES_LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Metric {
    #[default]
    Intelligence,
    Engineering,
    Design,
}

impl Metric {
    pub(crate) const ALL: [Self; 3] = [Self::Intelligence, Self::Engineering, Self::Design];

    /// How far below a model's score a cheaper alternative may be.
    pub(crate) fn tolerance(self) -> f64 {
        if self == Self::Design { 30.0 } else { 3.0 }
    }

    fn highest(self) -> f64 {
        if self == Self::Design {
            10_000.0
        } else {
            100.0
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Model {
    pub id: String,
    pub name: String,
    pub slug: String,
    /// USD for a million tokens.
    pub input: f64,
    pub output: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    intelligence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    engineering: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ui: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write: Option<f64>,
}

impl Model {
    pub(crate) fn score(&self, metric: Metric) -> Option<f64> {
        match metric {
            Metric::Intelligence => self.intelligence,
            Metric::Engineering => self.engineering,
            Metric::Design => self.ui,
        }
    }

    pub(crate) fn vendor(&self) -> &str {
        self.id.split('/').next().unwrap_or_default()
    }

    /// The price of a million tokens of the usual mix.
    pub(crate) fn price(&self) -> f64 {
        let price = (self.input * INPUT_SHARE + self.output * (100.0 - INPUT_SHARE)) / 100.0;
        format!("{price:.11e}").parse().unwrap_or(price)
    }

    fn valid(&self) -> bool {
        let text = |value: &String| {
            !value.trim().is_empty()
                && value.encode_utf16().count() <= 256
                && !value.chars().any(char::is_control)
        };
        let rate = |rate: &f64| (0.0..=HIGHEST_RATE).contains(rate);
        let scores = || Metric::ALL.map(|metric| (metric, self.score(metric)));
        [&self.id, &self.name, &self.slug].into_iter().all(text)
            && self.ui_variant.as_ref().is_none_or(text)
            && [self.input, self.output]
                .iter()
                .all(|price| rate(price) && *price > 0.0)
            && [self.cache_read, self.cache_write]
                .iter()
                .flatten()
                .all(rate)
            && scores().iter().any(|(_, score)| score.is_some())
            && scores().iter().all(|(metric, score)| {
                score.is_none_or(|score| (0.0..=metric.highest()).contains(&score))
            })
    }
}

fn day<'de, D: Deserializer<'de>>(deserializer: D) -> Result<NaiveDate, D::Error> {
    let text = String::deserialize(deserializer)?;
    text.parse::<NaiveDate>()
        .ok()
        .filter(|day| day.to_string() == text)
        .ok_or_else(|| serde::de::Error::custom("not a date"))
}

/// The scores and prices of one publication.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Scores {
    schema: u8,
    /// Milliseconds since 1970, or 0 for the scores in the package.
    generated_at: i64,
    #[serde(deserialize_with = "day")]
    aa_date: NaiveDate,
    #[serde(deserialize_with = "day")]
    ui_date: NaiveDate,
    #[serde(deserialize_with = "day")]
    pub price_date: NaiveDate,
    pub models: Vec<Model>,
}

impl Scores {
    /// Reads the scores in the package from the text of its `snapshot.mjs`.
    pub(crate) fn packaged(source: &str) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Dates {
            #[serde(deserialize_with = "day")]
            aa_date: NaiveDate,
            #[serde(deserialize_with = "day")]
            ui_date: NaiveDate,
            #[serde(deserialize_with = "day")]
            price_date: NaiveDate,
        }
        let value = |name: &str| {
            let rest = source.split_once(&format!("export const {name} = "))?.1;
            serde_json::Deserializer::from_str(rest)
                .into_iter::<serde_json::Value>()
                .next()?
                .ok()
        };
        let dates: Dates = serde_json::from_value(value("dates")?).ok()?;
        let scores = Self {
            schema: 1,
            generated_at: 0,
            aa_date: dates.aa_date,
            ui_date: dates.ui_date,
            price_date: dates.price_date,
            models: serde_json::from_value(value("models")?).ok()?,
        };
        scores.valid().then_some(scores)
    }

    pub(crate) fn valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        self.schema == 1
            && self.generated_at >= 0
            && DateTime::from_timestamp_millis(self.generated_at).is_some()
            && self
                .models
                .iter()
                .all(|model| model.valid() && ids.insert(&model.id))
            && Metric::ALL.iter().all(|&metric| self.count(metric) > 0)
    }

    /// When the scores were published online. Missing for the scores of a package.
    pub(crate) fn published(&self) -> Option<DateTime<Utc>> {
        let time = DateTime::from_timestamp_millis(self.generated_at);
        time.filter(|_| self.generated_at > 0)
    }

    /// The day of the publication, or that of the prices in a package.
    pub(crate) fn day(&self) -> NaiveDate {
        let published = self.published();
        published.map_or(self.price_date, |at| at.date_naive())
    }

    /// Whether one of its dates is before that of `other`.
    fn older_than(&self, other: &Self) -> bool {
        self.aa_date < other.aa_date
            || self.ui_date < other.ui_date
            || self.price_date < other.price_date
    }

    fn count(&self, metric: Metric) -> usize {
        let scores = self.models.iter().filter_map(|model| model.score(metric));
        scores.count()
    }

    pub(crate) fn date(&self, metric: Metric) -> NaiveDate {
        if metric == Metric::Design {
            self.ui_date
        } else {
            self.aa_date
        }
    }
}

/// A model that has a score for the chosen metric.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ranked<'a> {
    pub model: &'a Model,
    /// Where the model is in the scores.
    pub index: usize,
    pub score: f64,
    pub price: f64,
    /// Models with the same score share a position.
    pub position: usize,
    /// Every model with a better score costs more.
    pub efficient: bool,
}

/// The models with a score, the best first.
pub(crate) fn rank(models: &[Model], metric: Metric) -> Vec<Ranked<'_>> {
    let mut rows: Vec<_> = models
        .iter()
        .enumerate()
        .filter_map(|(index, model)| {
            Some(Ranked {
                model,
                index,
                score: model.score(metric)?,
                price: model.price(),
                position: 0,
                efficient: false,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.price.total_cmp(&b.price))
            .then_with(|| a.model.id.cmp(&b.model.id))
    });
    let (mut cheapest, mut position, mut previous) = (f64::INFINITY, 0, None);
    for (index, row) in rows.iter_mut().enumerate() {
        if previous != Some(row.score) {
            position = index + 1;
        }
        previous = Some(row.score);
        row.position = position;
        row.efficient = row.price < cheapest;
        cheapest = cheapest.min(row.price);
    }
    rows
}

/// Models A and B. `selected` and `comparison` are the ones that were chosen.
///
/// The first choice is the next cheaper model on the frontier beside the best one, or a cheaper
/// match when model A is below the frontier.
pub(crate) fn pair(
    rows: &[Ranked<'_>],
    selected: Option<&str>,
    comparison: Option<&str>,
) -> (Option<usize>, Option<usize>) {
    let named = |id: Option<&str>| {
        rows.iter()
            .position(|row| Some(row.model.id.as_str()) == id)
    };
    let Some(best) = rows.first() else {
        return (None, None);
    };
    let cheaper = |row: &Ranked<'_>| row.efficient && row.price < best.price;
    let active = named(selected)
        .or_else(|| rows.iter().position(cheaper))
        .unwrap_or(0);
    let chosen = &rows[active];
    let better =
        |row: &Ranked<'_>| row.efficient && row.score >= chosen.score && row.price < chosen.price;
    let reference = named(comparison)
        .filter(|index| *index != active)
        .or_else(|| rows.iter().rposition(better))
        .or_else(|| (0..rows.len()).find(|index| *index != active));
    (Some(active), reference)
}

/// The place of every score among the listed models, and the last place.
pub(crate) struct Places(Vec<f64>);

impl Places {
    pub(crate) fn new(rows: &[Ranked<'_>], metric: Metric) -> Self {
        let mut scores: Vec<_> = rows
            .iter()
            .filter_map(|row| row.model.score(metric))
            .collect();
        scores.sort_by(|a, b| b.total_cmp(a));
        Self(scores)
    }

    pub(crate) fn of(&self, score: f64) -> usize {
        self.0.partition_point(|other| *other > score) + 1
    }

    /// From 0 for the last place to 1 for the first.
    pub(crate) fn strength(&self, score: f64) -> f32 {
        let last = self.0.last().map_or(1, |&lowest| self.of(lowest));
        if last < 2 {
            return 0.0;
        }
        (last - self.of(score)) as f32 / (last - 1) as f32
    }
}

/// Cheaper models in the same score range. Each one is the best for its cost.
pub(crate) fn alternatives<'a>(
    rows: &[Ranked<'a>],
    base: &Ranked<'_>,
    tolerance: f64,
    cost: impl Fn(&Ranked<'_>) -> f64,
) -> Vec<Ranked<'a>> {
    let limit = cost(base);
    let mut found: Vec<_> = rows
        .iter()
        .filter(|row| row.score >= base.score - tolerance && cost(row) < limit)
        .copied()
        .collect();
    found.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(cost(a).total_cmp(&cost(b)))
    });
    let mut cheapest = f64::INFINITY;
    found.retain(|row| {
        let cost = cost(row);
        let keep = cost < cheapest;
        if keep {
            cheapest = cost;
        }
        keep
    });
    found
}

/// What the page shows.
pub(crate) struct Status {
    pub scores: Arc<Scores>,
    /// Earlier publications, the oldest first.
    pub history: Vec<Arc<Scores>>,
    /// The last time the published scores were read.
    pub checked: Option<DateTime<Utc>>,
    pub checking: bool,
    /// The last check did not work.
    pub failed: bool,
    /// The user allowed the checks.
    pub online: bool,
}

/// The scores of an open page.
#[derive(Clone)]
pub(crate) enum Reading {
    Ready(Arc<Status>),
    /// The scores of the package are missing or damaged.
    Unreadable,
}

/// Hands the scores to the page while it is open.
pub(super) struct Monitor {
    files: Files,
    open: Option<Open>,
}

struct Open {
    online: bool,
    worker: Option<Worker>,
    reading: Option<Reading>,
}

impl Monitor {
    pub(super) fn new(profile: &Path) -> Self {
        Self {
            files: Files::new(profile),
            open: None,
        }
    }

    /// Saves the scores of a package before it is installed.
    pub(super) fn install(&mut self, source: Option<&str>) -> io::Result<()> {
        let scores = source.and_then(Scores::packaged);
        let scores = scores.ok_or(io::ErrorKind::InvalidData)?;
        self.close();
        self.files.install(&scores)
    }

    pub(super) fn uninstall(&mut self, keep_data: bool) -> io::Result<()> {
        self.close();
        self.files.uninstall(keep_data)
    }

    /// What the open page shows, once its files were read. Newer scores are only looked for when
    /// the user allowed it, which is `online`.
    pub(super) fn open(&mut self, online: bool, ctx: &Context) -> Option<Reading> {
        if self.open.as_ref().is_none_or(|open| open.online != online) {
            let address = online.then(|| ADDRESS.to_owned());
            let worker = Worker::start(self.files.clone(), address, ctx.clone()).ok();
            self.open = Some(Open {
                online,
                reading: worker.is_none().then_some(Reading::Unreadable),
                worker,
            });
        }
        let open = self.open.as_mut()?;
        if let Some(worker) = &open.worker {
            for status in worker.statuses.try_iter() {
                let ready = status.map(|status| Reading::Ready(Arc::new(status)));
                open.reading = Some(ready.unwrap_or(Reading::Unreadable));
            }
        }
        open.reading.clone()
    }

    /// Ends the thread and leaves nothing in memory once the page is closed.
    pub(super) fn close(&mut self) {
        self.open = None;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn models() -> Vec<Model> {
        let models = json!([
            {"id": "openai/gpt-6.2", "name": "GPT-6.2", "slug": "openai/gpt-6.2-20261101", "input": 5, "output": 20, "intelligence": 60, "engineering": 70, "ui": 1300, "uiVariant": "GPT-6.2 High", "cacheRead": 0.5},
            {"id": "openai/gpt-6.2-mini", "name": "GPT-6.2 mini", "slug": "openai/gpt-6.2-mini-20261101", "input": 0.4, "output": 1.6, "intelligence": 48, "engineering": 52},
            {"id": "anthropic/claude-opus-7", "name": "Claude Opus 7", "slug": "anthropic/claude-opus-7-20261015", "input": 6, "output": 30, "intelligence": 60, "engineering": 74, "ui": 1390, "uiVariant": "Claude Opus 7", "cacheRead": 0.6, "cacheWrite": 7.5},
            {"id": "anthropic/claude-haiku-7", "name": "Claude Haiku 7", "slug": "anthropic/claude-haiku-7-20261015", "input": 0.8, "output": 4, "intelligence": 45, "engineering": 50, "ui": 1210, "uiVariant": "Claude Haiku 7", "cacheRead": 0.08, "cacheWrite": 1},
            {"id": "google/gemini-4-pro", "name": "Gemini 4 Pro", "slug": "google/gemini-4-pro", "input": 2, "output": 12, "intelligence": 57.5, "engineering": 61, "ui": 1290, "uiVariant": "Gemini 4 Pro"},
            {"id": "example/open-1", "name": "Open 1", "slug": "example/open-1", "input": 0.1, "output": 0.3, "intelligence": 30, "engineering": 41},
            {"id": "example/design-1", "name": "Design 1", "slug": "example/design-1", "input": 0.7, "output": 0.7, "ui": 1295, "uiVariant": "Design 1"},
        ]);
        serde_json::from_value(models).unwrap()
    }

    /// The text of a `snapshot.mjs` with the generated models.
    pub(crate) fn source(date: &str) -> String {
        let models = serde_json::to_string(&models()).unwrap();
        format!(
            "// Generated.\nexport const dates = {{\"aaDate\":\"{date}\",\"uiDate\":\"{date}\",\"priceDate\":\"{date}\"}};\nexport const models = {models};\n"
        )
    }

    pub(crate) fn scores(date: &str) -> Scores {
        Scores::packaged(&source(date)).unwrap()
    }

    fn ids<'a>(rows: &[Ranked<'a>]) -> Vec<&'a str> {
        rows.iter()
            .map(|row| row.model.id.rsplit('/').next().unwrap())
            .collect()
    }

    #[test]
    fn the_scores_of_a_package_are_read_without_running_it() {
        let scores = Scores::packaged(&source("2026-12-10")).unwrap();
        assert_eq!((scores.models.len(), scores.generated_at), (7, 0));
        assert_eq!(scores.date(Metric::Design).to_string(), "2026-12-10");
        for broken in [
            source("2026-12-40"),
            source("2026-1-10"),
            source("2026-12-10").replace("export const models", "const models"),
            source("2026-12-10").replace("\"input\":5.0", "\"input\":-5.0"),
            source("2026-12-10").replace("\"ui\":1300.0", "\"ui\":99999.0"),
            source("2026-12-10").replace("openai/gpt-6.2-mini\"", "openai/gpt-6.2\""),
            source("2026-12-10").replace("GPT-6.2 mini", "\\u0007"),
        ] {
            assert!(Scores::packaged(&broken).is_none(), "{broken}");
        }
    }

    #[test]
    fn models_rank_by_score_and_the_frontier_only_has_better_value() {
        let models = models();
        let rows = rank(&models, Metric::Intelligence);
        assert_eq!(
            ids(&rows),
            [
                "gpt-6.2",
                "claude-opus-7",
                "gemini-4-pro",
                "gpt-6.2-mini",
                "claude-haiku-7",
                "open-1"
            ]
        );
        let positions: Vec<_> = rows.iter().map(|row| row.position).collect();
        assert_eq!(positions, [1, 1, 3, 4, 5, 6]);
        let frontier: Vec<_> = rows.iter().map(|row| row.efficient).collect();
        assert_eq!(frontier, [true, false, true, true, false, true]);
        // 0.7 for both rates is 0.7, not 0.7000000000000001.
        assert_eq!(rank(&models, Metric::Design)[4].price, 1.6);
        assert_eq!(models[6].price(), 0.7);

        let places = Places::new(&rows, Metric::Design);
        assert_eq!(
            [1390.0, 1300.0, 1210.0].map(|score| places.of(score)),
            [1, 2, 4]
        );
        assert_eq!(
            [1390.0, 1210.0].map(|score| places.strength(score)),
            [1.0, 0.0]
        );
        let places = Places::new(&rows, Metric::Intelligence);
        assert_eq!([60.0, 57.5].map(|score| places.of(score)), [1, 3]);
    }

    #[test]
    fn the_first_pair_is_the_best_value_and_choices_stay() {
        let models = models();
        let rows = rank(&models, Metric::Intelligence);
        let names = |selected, comparison| {
            let (active, reference) = pair(&rows, selected, comparison);
            let name = |row: Option<usize>| row.map(|row| rows[row].model.name.as_str());
            [name(active), name(reference)]
        };
        let [opus, haiku] = ["anthropic/claude-opus-7", "anthropic/claude-haiku-7"];
        assert_eq!(names(None, None), [Some("Gemini 4 Pro"), Some("GPT-6.2")]);
        assert_eq!(names(Some(haiku), None)[1], Some("GPT-6.2 mini"));
        assert_eq!(names(Some(opus), None)[1], Some("GPT-6.2"));
        assert_eq!(names(Some(opus), Some(haiku))[1], Some("Claude Haiku 7"));
        // The same model twice, or one without a score, is no choice.
        assert_eq!(names(Some(opus), Some(opus))[1], Some("GPT-6.2"));
        assert_eq!(
            names(Some("example/design-1"), None)[0],
            Some("Gemini 4 Pro")
        );
        assert_eq!(pair(&rows[..1], None, None), (Some(0), None));
        assert_eq!(pair(&[], None, None), (None, None));
    }

    /// Waits for the thread of an open page.
    pub(crate) fn wait_for<T>(mut read: impl FnMut() -> Option<T>) -> T {
        for _ in 0..1_000 {
            if let Some(value) = read() {
                return value;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the thread of the page did not answer")
    }

    #[test]
    fn the_scores_of_a_package_are_kept_for_the_page_only_while_it_is_open() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut monitor = Monitor::new(directory.path());
        let read = |monitor: &mut Monitor| wait_for(|| monitor.open(false, &ctx));
        assert!(matches!(read(&mut monitor), Reading::Unreadable));
        assert!(monitor.install(None).is_err());
        assert!(monitor.install(Some("export const models = []")).is_err());
        monitor.install(Some(&source("2026-12-10"))).unwrap();
        let Reading::Ready(status) = read(&mut monitor) else {
            panic!("the scores can't be read")
        };
        assert_eq!(*status.scores, scores("2026-12-10"));
        let Reading::Ready(same) = read(&mut monitor) else {
            panic!("the scores can't be read")
        };
        assert!(Arc::ptr_eq(&status, &same));
        drop(same);
        monitor.close();
        assert_eq!(Arc::strong_count(&status), 1);
    }

    #[test]
    fn alternatives_cost_less_in_the_same_score_range() {
        let models = models();
        let rows = rank(&models, Metric::Engineering);
        let found = |base: usize, tolerance| {
            ids(&alternatives(&rows, &rows[base], tolerance, |row| {
                row.price
            }))
        };
        assert_eq!(found(0, Metric::Engineering.tolerance()), [""; 0]);
        assert_eq!(found(0, 13.0), ["gpt-6.2", "gemini-4-pro"]);
        assert_eq!(found(4, 9.0), ["gpt-6.2-mini", "open-1"]);
    }
}
