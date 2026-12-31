//! Reads only the tools that wrote something, so that the others don't hold up their usage.

use super::today_retry::Pricing;
use super::*;

/// With more at once, one scan of everything is as quick.
const MOST: usize = 3;

/// The folders of each tool, to tell whose log changed.
pub(super) struct Sources(Vec<(Tool, PathBuf)>);

impl Sources {
    pub(super) fn new(config: &Config) -> Self {
        Self(source_paths::tool_watch_roots(config))
    }
}

/// The tools that wrote since the last scan, or all of them when that isn't clear.
#[derive(Default)]
pub(super) struct Changed {
    tools: BTreeSet<Tool>,
    unclear: bool,
    pub(super) last: Option<Instant>,
}

impl Changed {
    pub(super) fn note(&mut self, sources: &Sources, paths: &[PathBuf]) {
        self.last = Some(Instant::now());
        self.unclear |= paths.is_empty();
        for path in paths {
            let mut known = false;
            for (tool, root) in &sources.0 {
                if source_paths::relevant_change(root, path) {
                    known = true;
                    self.tools.insert(*tool);
                }
            }
            self.unclear |= !known;
        }
        self.unclear |= self.tools.len() > MOST;
    }

    pub(super) fn tools(self) -> Option<BTreeSet<Tool>> {
        (!self.unclear && !self.tools.is_empty()).then_some(self.tools)
    }

    /// Takes tools back that still have to be read.
    pub(super) fn keep(&mut self, tools: BTreeSet<Tool>) {
        self.tools.extend(tools);
    }
}

/// The last report of today with every tool.
pub(super) struct Last {
    key: Option<String>,
    pricing: Pricing,
    day: NaiveDate,
    report: Report,
    /// When a tool was last read alone.
    read: BTreeMap<Tool, Instant>,
}

impl Last {
    pub(super) fn new(
        key: Option<&str>,
        pricing: Pricing,
        day: NaiveDate,
        report: Report,
    ) -> Option<Self> {
        (!report.partial()).then(|| Self {
            key: key.map(str::to_owned),
            pricing,
            day,
            report,
            read: BTreeMap::new(),
        })
    }

    pub(super) fn fits(&self, key: Option<&str>, pricing: Pricing, day: NaiveDate) -> bool {
        self.key.as_deref() == key && self.pricing == pricing && self.day == day
    }

    /// The tool that waits the longest. Each one is read alone, so that a quick one doesn't wait
    /// for a slow one.
    pub(super) fn next(&self, tools: &BTreeSet<Tool>) -> Option<Tool> {
        let waits = |tool: &&Tool| self.read.get(tool).copied();
        tools.iter().min_by_key(waits).copied()
    }

    /// Reads this tool again and puts its usage in place of what it had.
    pub(super) fn scan(
        &mut self,
        config: &Config,
        calendar: &Calendar,
        tool: Tool,
        live_rate: bool,
        stopped: impl Fn() -> bool,
    ) -> Result<TodayScan, &'static str> {
        let mut scope = config.clone();
        let others = Tool::ALL.into_iter().filter(|&other| other != tool);
        scope.untracked.extend(others);
        let clients = scanner_clients(&scope, scope.cursor_ready());
        if clients.is_empty() {
            return Err(UNREADABLE_OUTPUT);
        }
        let day = calendar.day.to_string();
        let arguments = ["--since", &day, "--until", &day];
        let mut command = report_command(&scope, &calendar.zone, SESSION_GROUP, arguments);
        let processors = thread::available_parallelism().map_or(1, usize::from);
        limit_threads(&mut command, processors, false, |name| {
            std::env::var_os(name)
        });
        let mut fresh: Report = read_live(&scope, command, REPORT_LIMIT, read_json, &stopped)?
            .map_err(|_| UNREADABLE_OUTPUT)?;
        if fresh.partial() || !agent_report_in_scope(&fresh.outline(), &clients) {
            return Err(UNREADABLE_OUTPUT);
        }
        kept::complete_today_tool(config, calendar, tool, &mut fresh, &stopped)?;
        self.replace(tool, fresh);
        self.read.insert(tool, Instant::now());
        read_today(self.report.clone(), calendar.day, live_rate)
    }

    fn replace(&mut self, tool: Tool, fresh: Report) {
        let report = &mut self.report;
        report
            .entries
            .replace(fresh.entries, |row| row.client.tool != tool);
        report
            .sessions
            .replace(fresh.sessions, |row| row.client.tool != tool);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(usage: &[(Tool, u64)]) -> Report {
        let row = |(tool, input): &(Tool, u64)| {
            serde_json::json!({
                "client": tool.scanner_id(), "sessionId": tool.id(), "model": "fixture",
                "input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0,
                "cost": input * 2
            })
        };
        let time = |(tool, input): &(Tool, u64)| {
            serde_json::json!({
                "client": tool.scanner_id(), "sessionId": tool.id(),
                "firstActiveMs": 1, "lastActiveMs": input
            })
        };
        serde_json::from_value(serde_json::json!({
            "groupBy": SESSION_GROUP,
            "entries": usage.iter().map(row).collect::<Vec<_>>(),
            "sessions": usage.iter().map(time).collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    #[test]
    fn one_tool_is_replaced_and_a_new_one_is_added() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let first = report(&[(Tool::Claude, 10), (Tool::Gemini, 5)]);
        let mut last = Last::new(Some("scope"), Pricing::default(), day, first).unwrap();
        assert!(last.fits(Some("scope"), Pricing::default(), day));
        assert!(!last.fits(Some("other"), Pricing::default(), day));
        assert!(!last.fits(Some("scope"), Pricing::default(), day.succ_opt().unwrap()));
        for (tool, input, expected) in [
            (Tool::Codex, 20, 35),
            (Tool::Codex, 21, 36),
            (Tool::Claude, 11, 37),
        ] {
            last.replace(tool, report(&[(tool, input)]));
            // The same as from a scan of everything.
            let today = read_today(last.report.clone(), day, true).unwrap();
            assert_eq!(today.snapshot.total, expected);
            assert_eq!(today.snapshot.tools[&tool].input, input);
            assert_eq!(
                today.models.unwrap().tools[&tool].cost_usd,
                (input * 2) as f64
            );
        }
        let mut whole = read_today(
            report(&[(Tool::Claude, 11), (Tool::Codex, 21), (Tool::Gemini, 5)]),
            day,
            true,
        )
        .unwrap();
        let mut parts = read_today(last.report.clone(), day, true).unwrap();
        for scan in [&mut whole, &mut parts] {
            scan.snapshot.sessions.sort_by_key(|session| session.tool);
        }
        assert_eq!(
            format!("{:?}", whole.snapshot),
            format!("{:?}", parts.snapshot)
        );
        let both = [Tool::Claude, Tool::Codex].into();
        last.read.insert(Tool::Claude, Instant::now());
        assert_eq!(last.next(&both), Some(Tool::Codex));
        last.read.insert(Tool::Codex, Instant::now() + DEBOUNCE);
        assert_eq!(last.next(&both), Some(Tool::Claude));
        last.replace(Tool::Codex, report(&[]));
        let today = read_today(last.report.clone(), day, false).unwrap();
        assert_eq!(today.snapshot.total, 16);
        assert!(!today.snapshot.tools.contains_key(&Tool::Codex));
    }

    #[test]
    fn a_change_that_is_not_clear_needs_every_tool() {
        let root = std::env::temp_dir();
        let sources = Sources(
            [
                Tool::Claude,
                Tool::Codex,
                Tool::Gemini,
                Tool::Cline,
                Tool::Qwen,
            ]
            .map(|tool| (tool, root.join(tool.id())))
            .into(),
        );
        let changed = |paths: &[PathBuf]| {
            let mut changed = Changed::default();
            changed.note(&sources, paths);
            changed.tools()
        };
        let log = |tool: Tool| root.join(tool.id()).join("log.jsonl");
        assert_eq!(changed(&[log(Tool::Codex)]), Some([Tool::Codex].into()));
        let two = changed(&[log(Tool::Codex), log(Tool::Claude)]);
        assert_eq!(two, Some([Tool::Claude, Tool::Codex].into()));
        assert_eq!(changed(&[]), None);
        assert_eq!(
            changed(&[log(Tool::Codex), root.join("elsewhere/log")]),
            None
        );
        // The folder above all of them.
        assert_eq!(changed(std::slice::from_ref(&root)), None);
        assert_eq!(Changed::default().tools(), None);
    }
}
