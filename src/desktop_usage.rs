use crate::collection::DEFAULT_TREND_MINUTES;
use crate::desktop_locale::{self, Text};
use crate::desktop_look::marks;
use crate::desktop_look::marks::{Mark, mark};
use crate::desktop_ui::{token_total, usage_row};
use crate::scanner_report::{ModelReport, Tool, shared_model_label};
use crate::usage::{
    self, Config, LifetimeReport, ModelWatch, RecentModelReports, Update, follow_lifetime,
};
use eframe::egui::{self, Context, Ui};
use std::cmp::Reverse;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const TITLE: &str = "Token Monitor Rust";
pub(crate) const PERIODS: [&str; 3] = ["Today", "This Month", "All Time"];

pub(crate) struct LaunchArgs {
    pub(crate) scanner: Option<PathBuf>,
    pub(crate) profile: Option<PathBuf>,
    pub(crate) benchmark: bool,
}

impl LaunchArgs {
    pub(crate) fn parse() -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid desktop option.");
        let mut args = std::env::args_os().skip(1);
        let mut scanner = None;
        let mut profile = None;
        let mut benchmark = false;
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .filter(|path| !path.is_empty() && !path.as_encoded_bytes().starts_with(b"-"))
                    .map(PathBuf::from)
                    .ok_or_else(invalid)
            };
            match arg.to_str() {
                Some("--scanner") => scanner = Some(value()?),
                Some("--profile") => profile = Some(value()?),
                Some("--benchmark") => benchmark = true,
                _ => return Err(invalid()),
            }
        }
        Ok(Self {
            scanner,
            profile,
            benchmark,
        })
    }
}

pub(crate) fn viewport() -> egui::ViewportBuilder {
    // On macOS the Dock shows the icon of the app bundle.
    let icon = if cfg!(target_os = "macos") {
        egui::IconData::default()
    } else {
        egui::IconData {
            rgba: marks::app_icon(48, false),
            width: 48,
            height: 48,
        }
    };
    egui::ViewportBuilder::default()
        .with_inner_size([420.0, 610.0])
        .with_min_inner_size([300.0, 380.0])
        .with_icon(icon)
}

pub(crate) type Reports = [ModelReport; 3];

/// The shared collector, with its reports as the three periods that the apps show.
pub(crate) struct Collector {
    usage: usage::Collector,
    latest: Latest,
}

/// What changed since the last look.
pub(crate) struct News {
    pub(crate) reports: Option<Reports>,
    pub(crate) error: Option<&'static str>,
}

impl Collector {
    pub(crate) fn new(ctx: Context, scanner: PathBuf, profile: &Path) -> io::Result<Self> {
        let config = config(scanner, profile)?;
        std::fs::create_dir_all(&config.cache)?;
        Ok(Self {
            usage: usage::Collector::start(config, false, move || ctx.request_repaint()),
            latest: Latest::default(),
        })
    }

    pub(crate) fn refresh(&self) {
        self.usage.refresh();
    }

    /// Takes in what the collector found. The reports are left out while they are the same.
    pub(crate) fn poll(&mut self, shown: Option<&Reports>) -> Option<News> {
        let mut found = false;
        for update in self.usage.updates.try_iter() {
            let missing = self.latest.apply(update);
            found |= missing.is_some();
            if let Some(missing) = missing.filter(|watch| !matches!(watch, ModelWatch::Off)) {
                self.usage.request_models(missing);
            }
        }
        found.then(|| News {
            reports: self.latest.reports().filter(|new| shown != Some(new)),
            error: self.latest.errors.into_iter().flatten().next(),
        })
    }
}

/// The last reports of each kind. This Month and All Time follow Today until they are read again.
#[derive(Default)]
struct Latest {
    live: Option<Box<ModelReport>>,
    recent: Option<RecentModelReports>,
    lifetime: Option<LifetimeReport>,
    /// Why Today, the recent days or All Time couldn't be read.
    errors: [Option<&'static str>; 3],
}

impl Latest {
    /// Returns which reports have to be read again, or nothing if the update isn't about them.
    fn apply(&mut self, update: Update) -> Option<ModelWatch> {
        match update {
            Update::Data { models, .. } => {
                self.live = models.map(|(_, models)| models);
                self.errors[0] = None;
                let (recent, lifetime) = (self.recent_follows(), self.lifetime_follows());
                for (index, follows) in [(1, recent), (2, lifetime)] {
                    // The last reading and the new Today make up for a failed scan.
                    self.errors[index] = self.errors[index].filter(|_| follows.is_none());
                }
                return Some(
                    ModelWatch::Off
                        .with_recent(recent != Some(true))
                        .with_lifetime(lifetime != Some(true)),
                );
            }
            Update::Error(message, _) => self.errors[0] = Some(message),
            Update::RecentModels(_, result) => {
                self.errors[1] = result.as_ref().err().copied();
                if let Ok(scan) = result {
                    // A scan that new usage interrupted has less to show than the last one.
                    let kept = self.recent.as_ref().is_some_and(|now| now.outprices(&scan));
                    if !kept || self.recent_follows().is_none() {
                        self.recent = Some(scan);
                    }
                    self.recent_follows();
                }
            }
            Update::Lifetime(_, result) => {
                self.errors[2] = result.as_ref().err().copied();
                if let Ok(scan) = result {
                    if scan.today.is_some() || self.lifetime_follows().is_none() {
                        self.lifetime = Some(scan);
                    }
                    self.lifetime_follows();
                }
            }
            // A new day or time zone starts over.
            Update::Reset => *self = Self::default(),
            _ => return None,
        }
        Some(ModelWatch::Off)
    }

    fn recent_follows(&mut self) -> Option<bool> {
        self.recent.as_mut()?.follow(self.live.as_deref()?)
    }

    fn lifetime_follows(&mut self) -> Option<bool> {
        let lifetime = self.lifetime.as_mut()?;
        let today = lifetime.today.as_mut()?;
        follow_lifetime(&mut lifetime.models, today, None, self.live.as_deref()?)
    }

    fn reports(&self) -> Option<Reports> {
        let (recent, all) = (self.recent.as_ref()?, &self.lifetime.as_ref()?.models);
        (recent.today.day == all.day)
            .then(|| [&recent.today, &recent.month, all].map(ModelReport::clone))
    }
}

/// The folders that this user's environment names, with the files of the app in `profile`.
fn config(scanner: PathBuf, profile: &Path) -> io::Result<Config> {
    let path = |name| {
        let value = std::env::var_os(name).filter(|value| !value.is_empty());
        value.map(crate::platform::absolute).transpose()
    };
    let home = std::env::home_dir()
        .filter(|home| home.is_absolute())
        .ok_or_else(|| io::Error::other("The home folder is unavailable."))?;
    let folder = |name, usual| Ok::<_, io::Error>(path(name)?.unwrap_or_else(|| home.join(usual)));
    let tokscale = path("TOKSCALE_CONFIG_DIR")?;
    let cursor = tokscale
        .clone()
        .unwrap_or_else(|| home.join(".config/tokscale"));
    let exports = tokscale.unwrap_or_else(|| Config::default_tokscale_config(&home));
    Ok(Config {
        #[cfg(windows)]
        agent_archive: None,
        scanner: program(scanner),
        cache: crate::usage::tokscale_inputs::isolated_cache(
            crate::platform::absolute(profile)?.join("tokscale"),
            &exports,
        )?,
        codex_home: folder("CODEX_HOME", ".codex")?,
        claude_home: folder("CLAUDE_CONFIG_DIR", ".claude")?,
        scanner_home: home.clone(),
        home,
        cursor_cache: cursor.join("cursor-cache"),
        cursor_error: None,
        antigravity_cache: exports.join("antigravity-cache/sessions"),
        antigravity_cache_ready: false,
        amp_exports: exports.join("amp-cache/threads"),
        tokscale_inputs: std::sync::Arc::new(crate::usage::tokscale_inputs::Inputs::new(exports)),
        amp_mirror: Default::default(),
        untracked: [Tool::CatPaw].into(),
        codex_work: Default::default(),
        codex_work_walk: Default::default(),
        whole_reports: Default::default(),
        kept: Default::default(),
        left_out: Default::default(),
        scan_wsl: false,
        wsl_sources: Default::default(),
        extra_roots: Default::default(),
        hide_titles: Default::default(),
        calm_sessions: Default::default(),
        cadence: Default::default(),
        auto_prices: false,
        trend_interval: Duration::from_secs(DEFAULT_TREND_MINUTES * 60),
        preserve_deleted: true,
    })
}

/// The file of a program that is named without its folder. The saved reports depend on it.
fn program(name: PathBuf) -> PathBuf {
    let paths = std::env::var_os("PATH").filter(|_| name.components().count() == 1);
    let found = paths.and_then(|paths| {
        let mut files = std::env::split_paths(&paths).map(|folder| folder.join(&name));
        files.find(|file| file.is_file())
    });
    found.unwrap_or(name)
}

pub(crate) fn usage_view(
    ui: &mut Ui,
    period: &mut usize,
    reports: Option<&Reports>,
    error: Option<&str>,
    dashboard: bool,
) {
    ui.horizontal_wrapped(|ui| {
        for (index, label) in [Text::Today, Text::ThisMonth, Text::AllTime]
            .into_iter()
            .enumerate()
        {
            ui.selectable_value(period, index, desktop_locale::text(ui, label));
        }
    });
    ui.separator();
    if let Some(error) = error {
        ui.label(error);
        if reports.is_some() {
            ui.label("Showing the last successful collection.");
        }
    }
    if let Some(report) = reports.map(|reports| &reports[*period]) {
        egui::ScrollArea::vertical()
            .show(ui, |ui| show_report(ui, dashboard, *period == 0, report));
    } else if error.is_none() {
        ui.spinner();
        ui.label(desktop_locale::text(ui, Text::CollectingUsage));
    }
}

fn show_report(ui: &mut Ui, dashboard: bool, today: bool, report: &ModelReport) {
    let language = desktop_locale::language(ui);
    let total = report.total_tokens();
    let (cost, unpriced) = report.pricing_totals();
    let (text, secondary) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    if today {
        ui.small(language.date(report.day));
    }
    token_total(ui, total, text, secondary);
    if crate::scanner_report::known_cost(cost, total, unpriced) {
        let amount = format!("${}", language.money(cost, 2));
        let text = if unpriced == 0 {
            amount
        } else {
            let unknown = language.fill(
                "{count} unpriced tokens",
                &[("count", &language.count(unpriced))],
            );
            format!("{amount} + {unknown}")
        };
        ui.label(text);
    } else {
        ui.label(language.text(Text::CostUnavailable));
    }
    ui.separator();
    let mut tools: Vec<_> = report
        .tools
        .iter()
        .map(|(&tool, usage)| (tool, usage.tokens.total()))
        .filter(|&(_, tokens)| tokens > 0)
        .collect();
    tools.sort_by_key(|&(_, tokens)| Reverse(tokens));
    for (tool, count) in tools {
        ui.horizontal(|ui| {
            mark(ui, Mark::Tool(tool), 10.0);
            usage_row(ui, tool.name(), count);
        });
        if dashboard && let Some(models) = report.models.get(&tool) {
            ui.indent(tool.id(), |ui| {
                for (model, usage) in models {
                    usage_row(ui, shared_model_label(model), usage.tokens.total());
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::{isolated, scanner};
    use chrono::{Local, NaiveDate};
    use serde_json::{Value, json};
    use std::fs;
    use std::time::Instant;

    fn rows(counts: &[(Tool, u64)], model: &str) -> Vec<Value> {
        let row = |&(tool, tokens): &(Tool, u64)| {
            let tokens = json!({"input": tokens, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                "reasoning": 0});
            let mut row = json!({"client": tool.scanner_id(), "sessionId": "generated",
                model: "sample", "messageCount": 1, "cost": 0.5, "tokens": tokens,
                "costProvenance": {"kind": "estimated"}});
            let counts = tokens.as_object().unwrap().clone();
            row.as_object_mut().unwrap().extend(counts);
            row
        };
        counts.iter().map(row).collect()
    }

    /// What the scanner finds when these are the counts of today and of an earlier year.
    fn write_reports(root: &Path, today: &[(Tool, u64)], earlier: &[(Tool, u64)]) {
        let report = |group: &str, counts: &[(Tool, u64)]| json!({"groupBy": group, "entries": rows(counts, "model")});
        let recent = report("client,session,model", today);
        let day = |day: NaiveDate, counts| json!({"date": day, "clients": rows(counts, "modelId")});
        let first = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let mut all = report("client,session,model", today);
        let entries = all["entries"].as_array_mut().unwrap();
        entries.extend(rows(earlier, "model"));
        for (kind, report) in [
            ("today", report("client,session,model", today)),
            (
                "recent",
                json!({"schemaVersion": 1, "windows": {"today": recent, "month": recent}}),
            ),
            ("all", all),
            (
                "graph",
                json!({"contributions": [day(first, earlier), day(Local::now().date_naive(), today)]}),
            ),
        ] {
            fs::write(root.join(format!("{kind}.json")), report.to_string()).unwrap();
        }
    }

    fn totals(reports: &Reports) -> [u128; 3] {
        [0, 1, 2].map(|period| reports[period].tool_totals().into_iter().sum())
    }

    #[test]
    fn an_earlier_profile_keeps_its_files_and_counts_every_tool() {
        let name = "desktop_usage::tests::an_earlier_profile_keeps_its_files_and_counts_every_tool";
        isolated(name, |root| {
            let command_file = [
                "@echo off",
                "set kind=all",
                r#"if "%~8"=="--window" set kind=recent"#,
                r#"if "%~8"=="--since" set kind=today"#,
                r#"if "%~1"=="graph" set kind=graph"#,
                r#"type "%~dp0%kind%.json""#,
            ];
            let script = r#"kind=all
[ "$8" = --window ] && kind=recent
[ "$8" = --since ] && kind=today
[ "$1" = graph ] && kind=graph
exec cat "${0%/*}/$kind.json""#;
            let scanner = scanner(root, &command_file.join("\r\n"), script);

            // What the app kept before it read more than Codex and Claude Code.
            let profile = root.join("profile");
            let saved = [
                "settings.json",
                "appearance.json",
                "desktop-language.json",
                "provider-status.json",
                "icloud-device.json",
                "icloud-received.json",
                "widget-fixture/widget-usage.json",
                "tokscale/cache/pricing-litellm.json",
            ];
            for name in saved {
                let path = profile.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, format!(r#"{{"saved": "{name}"}}"#)).unwrap();
            }

            let earlier = [(Tool::Codex, 100), (Tool::Claude, 200)];
            write_reports(root, &[(Tool::Codex, 10), (Tool::Gemini, 5)], &earlier);
            let mut collector = Collector::new(Context::default(), scanner, &profile).unwrap();
            let mut shown = None;
            let mut wait = |collector: &mut Collector, expected| {
                let end = Instant::now() + Duration::from_secs(60);
                let mut error = None;
                loop {
                    if let Some(news) = collector.poll(shown.as_ref()) {
                        shown = news.reports.or(shown.take());
                        error = news.error;
                        let totals = shown.as_ref().map(totals);
                        if totals == Some(expected) && error.is_none() {
                            break;
                        }
                    }
                    assert!(
                        Instant::now() < end,
                        "{error:?} {:?}",
                        shown.as_ref().map(totals)
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            wait(&mut collector, [15, 15, 315]);
            write_reports(root, &[(Tool::Codex, 10), (Tool::Gemini, 25)], &earlier);
            collector.refresh();
            wait(&mut collector, [35, 35, 335]);
            drop(collector);

            for name in saved {
                let kept = fs::read_to_string(profile.join(name)).unwrap();
                assert_eq!(kept, format!(r#"{{"saved": "{name}"}}"#));
            }
        });
    }
}
