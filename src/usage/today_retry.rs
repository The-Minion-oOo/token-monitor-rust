//! Keeps the last verified contribution of tools that time out in Today.

use super::*;

type FileStamp = Option<(SystemTime, u64)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Pricing {
    revision: u64,
    catalogs: [FileStamp; 3],
    custom: FileStamp,
}

impl Pricing {
    pub(super) fn read(config: &Config, revision: u64) -> Self {
        let custom = config.cache.join("custom-pricing.json").metadata().ok();
        Self {
            revision,
            catalogs: prices::revision(&config.cache),
            custom: custom.and_then(|file| Some((file.modified().ok()?, file.len()))),
        }
    }
}

struct Baseline {
    key: String,
    pricing: Pricing,
    snapshot: Snapshot,
    models: Option<Box<ModelReport>>,
}

#[derive(Default)]
pub(super) struct Retry(Option<Baseline>);

impl Retry {
    pub(super) fn remember(&mut self, key: Option<&str>, pricing: Pricing, today: &TodayScan) {
        self.0 = key.map(|key| Baseline {
            key: key.to_owned(),
            pricing,
            snapshot: today.snapshot.clone(),
            models: today.models.clone(),
        });
    }

    pub(super) fn remember_manual(
        &mut self,
        key: Option<&str>,
        pricing: Pricing,
        today: &TodayScan,
    ) {
        // A single tool read cannot establish pricing for the rest of the snapshot.
        if self.baseline(key, pricing, today.snapshot.day).is_some() {
            self.remember(key, pricing, today);
        }
    }

    fn baseline(&self, key: Option<&str>, pricing: Pricing, day: NaiveDate) -> Option<&Baseline> {
        self.0.as_ref().filter(|base| {
            key == Some(base.key.as_str()) && pricing == base.pricing && day == base.snapshot.day
        })
    }

    pub(super) fn scan(
        &self,
        config: &Config,
        calendar: &Calendar,
        key: Option<&str>,
        pricing: Pricing,
        stopping: &AtomicBool,
    ) -> Result<TodayScan, &'static str> {
        let clients = scanner_clients(config, config.cursor_ready());
        let tools: BTreeSet<_> = clients
            .split(',')
            .filter_map(|client| {
                SCANNER_ALIASES
                    .iter()
                    .find_map(|&(id, tool)| (id == client).then_some(tool))
                    .or_else(|| {
                        Tool::ALL
                            .into_iter()
                            .find(|tool| tool.scanner_id() == client)
                    })
            })
            .collect();
        self.replace(key, pricing, calendar.day, &tools, |tool| {
            if stopping.load(Ordering::Relaxed) || Calendar::read().as_ref().ok() != Some(calendar)
            {
                return Err(STOPPED);
            }
            scan_tool_today(config, calendar, tool, stopping, false)
        })
    }

    fn replace(
        &self,
        key: Option<&str>,
        pricing: Pricing,
        day: NaiveDate,
        tools: &BTreeSet<Tool>,
        mut scan: impl FnMut(Tool) -> Result<TodayScan, &'static str>,
    ) -> Result<TodayScan, &'static str> {
        let base = self
            .baseline(key, pricing, day)
            .filter(|_| tools.len() > 1)
            .ok_or(SCAN_TIMED_OUT)?;
        let mut result = TodayScan {
            snapshot: base.snapshot.clone(),
            models: base.models.clone(),
            partial: false,
            counters: ModelCounters::new(),
        };
        let mut succeeded = false;
        for &tool in tools {
            match scan(tool) {
                Ok(today) => {
                    result.replace_tool(tool, today)?;
                    succeeded = true;
                }
                Err(SCAN_TIMED_OUT) => result.partial = true,
                Err(message) => return Err(message),
            }
        }
        if !succeeded {
            return Err(SCAN_TIMED_OUT);
        }
        result.finish_partitions()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOOLS: [Tool; 3] = [Tool::Claude, Tool::Codex, Tool::Proma];

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 28).unwrap()
    }

    fn report(usage: &[(Tool, u64)]) -> TodayScan {
        let entries: Vec<_> = usage
            .iter()
            .map(|(tool, input)| {
                serde_json::json!({
                    "client": tool.scanner_id(), "sessionId": tool.id(), "model": "fixture",
                    "input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0,
                    "cost": input * 2
                })
            })
            .collect();
        let json = serde_json::json!({ "groupBy": SESSION_GROUP, "entries": entries });
        read_today(serde_json::from_value(json).unwrap(), day(), false).unwrap()
    }

    fn baseline() -> Retry {
        let mut retry = Retry::default();
        let initial = report(&[(Tool::Claude, 10), (Tool::Codex, 20), (Tool::Proma, 5)]);
        retry.remember(Some("scope"), Pricing::default(), &initial);
        retry
    }

    #[test]
    fn isolated_today_replaces_counts_sessions_and_cost_then_recovers() {
        let mut retry = baseline();
        let verified_today = *retry.0.as_ref().unwrap().models.clone().unwrap();
        let mut lifetime_today = verified_today.clone();
        let mut recent = RecentModelReports {
            today: verified_today,
            month: *report(&[(Tool::Claude, 80), (Tool::Codex, 20), (Tool::Proma, 5)])
                .models
                .unwrap(),
            overview: Default::default(),
            ranges: Vec::new(),
            graph_matched: true,
        };
        let mut lifetime = *report(&[(Tool::Claude, 200), (Tool::Codex, 20), (Tool::Proma, 5)])
            .models
            .unwrap();
        for (codex, claude, expected) in [(37, None, 47), (40, None, 50), (45, Some(18), 63)] {
            let today = retry
                .replace(
                    Some("scope"),
                    Pricing::default(),
                    day(),
                    &TOOLS.into(),
                    |tool| match tool {
                        Tool::Claude => claude
                            .map(|count| report(&[(tool, count)]))
                            .ok_or(SCAN_TIMED_OUT),
                        Tool::Codex => Ok(report(&[(tool, codex)])),
                        _ => Ok(report(&[])),
                    },
                )
                .unwrap();
            assert_eq!(today.snapshot.total, expected);
            assert_eq!(today.snapshot.sessions.len(), 2);
            assert!(!today.snapshot.tools.contains_key(&Tool::Proma));
            let models = today.models.as_ref().unwrap();
            assert_eq!(
                models.tools[&Tool::Codex].cost_usd,
                f64::from(codex as u32) * 2.0
            );
            assert_eq!(
                models.tools[&Tool::Claude].tokens.input,
                claude.unwrap_or(10)
            );
            assert!(!models.models.contains_key(&Tool::Proma));
            assert_eq!(today.partial, claude.is_none());
            assert_eq!(recent.follow(models), Some(true));
            assert_eq!(
                follow_lifetime(&mut lifetime, &mut lifetime_today, None, models),
                Some(true)
            );
            let total = |models: &ModelReport| {
                models
                    .tools
                    .values()
                    .map(|row| row.tokens.total())
                    .sum::<u64>()
            };
            assert_eq!(total(&recent.month), expected + 70);
            assert_eq!(total(&lifetime), expected + 190);
            retry.remember(Some("scope"), Pricing::default(), &today);
        }
    }

    #[test]
    fn isolated_today_requires_a_matching_live_baseline() {
        let mut cold = Retry::default();
        let mut warm = baseline();
        let unchanged = Pricing::default();
        let edited = Pricing {
            revision: 1,
            ..unchanged
        };
        let catalog = Pricing {
            catalogs: [Some((SystemTime::UNIX_EPOCH, 16)), None, None],
            ..unchanged
        };
        let manual = report(&[(Tool::Codex, 37)]);
        cold.remember_manual(Some("scope"), unchanged, &manual);
        warm.remember_manual(Some("scope"), catalog, &manual);
        assert_eq!(warm.0.as_ref().unwrap().snapshot.total, 35);
        for (retry, key, pricing, day, tools) in [
            (&cold, Some("scope"), unchanged, day(), TOOLS.into()),
            (&warm, Some("other"), unchanged, day(), TOOLS.into()),
            (&warm, None, unchanged, day(), TOOLS.into()),
            (&warm, Some("scope"), edited, day(), TOOLS.into()),
            (&warm, Some("scope"), catalog, day(), TOOLS.into()),
            (
                &warm,
                Some("scope"),
                unchanged,
                day().succ_opt().unwrap(),
                TOOLS.into(),
            ),
            (
                &warm,
                Some("scope"),
                unchanged,
                day(),
                [Tool::Claude].into(),
            ),
        ] {
            assert_eq!(
                retry
                    .replace(key, pricing, day, &tools, |_| panic!("must not scan"))
                    .err(),
                Some(SCAN_TIMED_OUT)
            );
        }
    }

    #[test]
    fn isolated_today_rejects_all_timeouts_cancellation_and_malformed_reports() {
        let retry = baseline();
        for error in [SCAN_TIMED_OUT, STOPPED, UNREADABLE_OUTPUT] {
            assert_eq!(
                retry
                    .replace(
                        Some("scope"),
                        Pricing::default(),
                        day(),
                        &TOOLS.into(),
                        |_| Err(error)
                    )
                    .err(),
                Some(error)
            );
        }
        assert!(
            retry
                .replace(
                    Some("scope"),
                    Pricing::default(),
                    day(),
                    &TOOLS.into(),
                    |_| { Ok(report(&[(Tool::Amp, 1)])) }
                )
                .is_err()
        );
        assert_eq!(retry.0.as_ref().unwrap().snapshot.total, 35);
    }
}
