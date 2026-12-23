use super::*;
use crate::history::Store;
use crate::usage::{
    Calendar, Config, graph_command, run_report, run_scanner, scan_today, scan_with_sources,
    scanner_clients,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[test]
fn wsl_inventory_handles_both_output_encodings_and_rejects_unusable_mounts() {
    let sample = "\u{feff}Ubuntu 24.04\r\nDebian\r\ndebian\r\ndocker-desktop\r\n..\\something\r\nname,extra\r\n";
    let expected = ["Debian", "Ubuntu 24.04"];
    assert_eq!(parse_distros(sample.as_bytes()), expected);
    let wide: Vec<_> = sample.encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(parse_distros(&wide), expected);
    assert!(parse_distros(&[0xff, 0xfe, 0]).is_empty());
    assert!(parse_distros(b"").is_empty());
}

#[test]
fn leftover_staging_is_removed_without_touching_other_files() {
    let cache = tempfile::tempdir().unwrap();
    let staging = cache.path().join(STAGING);
    let session = "v2/sessions/0000/00/00/00000";
    let own = std::process::id();
    let write = |path: String| {
        let path = staging.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"fixture").unwrap();
        path
    };
    for path in [
        "0-0/0/state.db".to_owned(),
        "0-0/1/state.db-wal".to_owned(),
        format!("minimax-aB3dE6/{session}/messages.jsonl"),
        format!("minimax-0-aB3dE6/{session}/manifest.json"),
        "home-0-aB3dE6/.token-monitor-copy".to_owned(),
        "home-0-aB3dE6/.local/share/kilo/kilo.db".to_owned(),
    ] {
        write(path);
    }
    // An empty file marks a copied home.
    fs::write(staging.join("home-0-aB3dE6/.token-monitor-copy"), b"").unwrap();
    fs::create_dir(staging.join("0-1")).unwrap();
    let kept = [
        "0-2/0/notes.txt".to_owned(),
        "0-2/state.db".to_owned(),
        "0-2/keep/state.db".to_owned(),
        "backup/0/state.db".to_owned(),
        "state.db".to_owned(),
        format!("{own}-0/0/state.db"),
        format!("minimax-{own}-aB3dE6/{session}/manifest.json"),
        format!("minimax-0-fF3dE6/{session}/notes.txt"),
        format!("minimax-notes/{session}/manifest.json"),
        "home-0-unmarked/kilo.db".to_owned(),
        format!("home-{own}-aB3dE6/.token-monitor-copy"),
    ]
    .map(write);
    clean_leftovers(&staging);
    assert!(kept.iter().all(|path| path.is_file()));
    for gone in [
        "0-0",
        "0-1",
        "minimax-aB3dE6",
        "minimax-0-aB3dE6",
        "home-0-aB3dE6",
    ] {
        assert!(!staging.join(gone).exists(), "{gone}");
    }
}

#[test]
fn registers_unified_grok_without_a_legacy_directory() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    let logs = home.join(".grok/logs");
    let unified = logs.join("unified.jsonl");
    let sessions = home.join(".grok/sessions");
    fs::create_dir_all(&logs).unwrap();
    assert!(file_roots(home).is_empty());

    fs::write(&unified, b"{}\n").unwrap();
    let roots = file_roots(home);
    assert_eq!(roots, [(Tool::Grok, sessions.clone())]);
    assert!(cached_root_available(roots[0].0, &roots[0].1));

    fs::create_dir(&sessions).unwrap();
    assert_eq!(file_roots(home), [(Tool::Grok, sessions.clone())]);
    fs::remove_file(&unified).unwrap();
    assert_eq!(file_roots(home), [(Tool::Grok, sessions)]);

    // A usable legacy directory must not authorize an unexpected sibling.
    fs::create_dir(&unified).unwrap();
    assert!(file_roots(home).is_empty());
    assert!(!cached_root_available(roots[0].0, &roots[0].1));
}

#[test]
fn applies_the_child_entry_limit_before_filtering() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::write(root.join("00-unrelated"), b"").unwrap();
    let project = root.join("10-project");
    fs::create_dir(&project).unwrap();
    let mut entries = fs::read_dir(root)
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    entries.sort_by_key(DirEntry::file_name);
    let mut entries = entries.into_iter().map(Ok);
    assert!(child_directories(entries.by_ref(), 1).next().is_none());
    assert_eq!(child_directories(entries, 1).collect::<Vec<_>>(), [project]);
}

#[test]
fn identifies_wsl_paths_without_accessing_the_mount() {
    for path in [
        r"\\wsl$\Ubuntu\root\.codex\sessions",
        r"\\?\UNC\WSL.LOCALHOST\Ubuntu\root\.codex\sessions",
    ] {
        assert_eq!(distribution_name(Path::new(path)), Some("Ubuntu"));
    }
    assert_eq!(
        distribution_name(Path::new(r"\\server\home\session.jsonl")),
        None
    );
}

struct Fixture {
    root: tempfile::TempDir,
    config: Config,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        config.scan_wsl = true;
        let fixture = Self { root, config };
        fs::create_dir_all(fixture.home()).unwrap();
        fixture.run(&["Sample"]);
        fixture
    }

    fn mount(&self, name: &str) -> PathBuf {
        self.root.path().join("mounts").join(name)
    }

    fn home(&self) -> PathBuf {
        self.mount("Sample").join("home/person")
    }

    fn run(&self, names: &[&str]) {
        let mounts = names.iter().map(|&name| Mount {
            name: name.into(),
            path: self.mount(name),
        });
        *self.config.wsl_sources.fixture.lock().unwrap() = Some(mounts.collect());
    }

    fn write(&self, path: &str, bytes: &[u8]) -> PathBuf {
        let path = self.home().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn read(&self) -> Roots {
        self.config.wsl_sources.read(&self.config.cache, &|| false)
    }

    fn refresh(&self) -> Roots {
        self.config.wsl_sources.invalidate();
        self.read()
    }

    /// Stands in for the scanner, with separate reports for the main and copied homes.
    fn scanner(&mut self, main: &Value, copied: &Value) {
        let folder = self.root.path();
        fs::write(folder.join("main.json"), main.to_string()).unwrap();
        fs::write(folder.join("copied.json"), copied.to_string()).unwrap();
        self.config.scanner = folder.join("scanner.cmd");
        let script = "@echo %* | %SystemRoot%\\System32\\findstr.exe /c:\"--home\" >nul && (type \"%~dp0copied.json\") || (type \"%~dp0main.json\")\r\n@exit /b 0\r\n";
        fs::write(&self.config.scanner, script).unwrap();
    }
}

fn database(text: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 100];
    bytes[..16].copy_from_slice(b"SQLite format 3\0");
    bytes.extend(text);
    bytes
}

fn copied(roots: &Roots, path: &str) -> Option<Vec<u8>> {
    fs::read(roots.snapshots.first()?.path().join(path)).ok()
}

#[test]
fn copies_a_database_with_its_wal_and_leaves_the_original_alone() {
    let fixture = Fixture::new();
    let path = ".local/share/opencode/opencode.db";
    let wal = ".local/share/opencode/opencode.db-wal";
    let source = fixture.write(path, &database(b"first"));
    fixture.write(wal, b"committed rows");
    fixture.write(".local/share/opencode/opencode.db-shm", b"live index");
    fixture.write(".local/share/opencode/storage/message/s/one.json", b"{}");
    fixture.write(".local/share/opencode/auth.json", b"secret");
    let roots = fixture.read();
    assert_eq!(copied(&roots, path).unwrap(), database(b"first"));
    assert_eq!(copied(&roots, wal).unwrap(), b"committed rows");
    assert!(copied(&roots, ".local/share/opencode/storage/message/s/one.json").is_some());
    // SQLite builds its own index, and nothing else in the folder is copied.
    let index = copied(&roots, ".local/share/opencode/opencode.db-shm");
    assert_ne!(index.as_deref(), Some(&b"live index"[..]));
    assert!(copied(&roots, ".local/share/opencode/auth.json").is_none());
    let copy = &roots.snapshots[0];
    assert_eq!(copy.clients(), "opencode");
    assert_eq!(
        fs::metadata(copy.path().join(path))
            .unwrap()
            .modified()
            .unwrap(),
        fs::metadata(&source).unwrap().modified().unwrap()
    );
    // Its messages are read with the database, so the main scan skips them. Titles
    // still come from the original folder.
    let messages = fixture.home().join(".local/share/opencode/storage/message");
    assert_eq!(roots.roots, [(Tool::OpenCode, messages)]);
    assert_eq!(roots.scan_paths().count(), 0);
    assert_eq!(fs::read(&source).unwrap(), database(b"first"));
    assert_eq!(source.parent().unwrap().read_dir().unwrap().count(), 5);
}

#[test]
fn copies_change_only_after_the_source_does() {
    let fixture = Fixture::new();
    let path = ".local/share/kilo/kilo.db";
    fixture.write(path, &database(b"first"));
    fixture.write(".unsloth/studio/studio.db", &database(b"other"));
    let first = fixture.read();
    assert!(Arc::ptr_eq(
        &first.snapshots[0],
        &fixture.refresh().snapshots[0]
    ));
    fixture.write(path, &database(b"second"));
    // Copies wait for their interval unless someone refreshes.
    assert!(Arc::ptr_eq(
        &first.snapshots[0],
        &fixture.read().snapshots[0]
    ));
    let second = fixture.refresh();
    assert_eq!(copied(&second, path).unwrap(), database(b"second"));
    assert_eq!(
        copied(&second, ".unsloth/studio/studio.db").unwrap(),
        database(b"other")
    );
    // A scan that already started keeps the copy it was given.
    assert_eq!(copied(&first, path).unwrap(), database(b"first"));
    let old = first.snapshots[0].path().to_owned();
    drop(first);
    assert!(!old.exists());
}

#[test]
fn a_busy_database_keeps_its_last_good_copy() {
    let fixture = Fixture::new();
    let path = ".local/share/zed/threads/threads.db";
    let journal = ".local/share/zed/threads/threads.db-journal";
    let hot = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
    fixture.write(path, &database(b"good"));
    // SQLite can leave a cleared journal in place after a commit.
    fixture.write(journal, &[0; 8]);
    assert!(fixture.read().snapshots[0].complete());
    fixture.write(path, &database(b"partly written"));
    fixture.write(journal, &hot);
    let busy = fixture.refresh();
    assert!(!busy.snapshots[0].complete());
    assert_eq!(copied(&busy, path).unwrap(), database(b"good"));
    fs::remove_file(fixture.home().join(journal)).unwrap();
    let ready = fixture.refresh();
    assert!(ready.snapshots[0].complete());
    assert_eq!(copied(&ready, path).unwrap(), database(b"partly written"));
    // A file that isn't a database is never copied.
    fixture.write(path, b"not a database");
    assert_eq!(
        copied(&fixture.refresh(), path).unwrap(),
        database(b"partly written")
    );
}

#[test]
fn an_openclaw_database_is_never_scanned_in_place() {
    let fixture = Fixture::new();
    fixture.write(".openclaw/agents/main/sessions/one.jsonl", b"{}\n");
    let agents = fixture.home().join(".openclaw/agents");
    let paths = |roots: &Roots| roots.scan_paths().collect::<Vec<_>>();
    assert_eq!(paths(&fixture.read()), [(Tool::OpenClaw, agents)]);
    fixture.write(
        ".openclaw/agents/main/agent/openclaw-agent.sqlite",
        b"unreadable",
    );
    let roots = fixture.refresh();
    assert!(paths(&roots).is_empty());
    assert!(copied(&roots, ".openclaw/agents/main/sessions/one.jsonl").is_some());
}

#[test]
fn a_saved_hermes_export_is_used_only_without_the_live_database() {
    let fixture = Fixture::new();
    let export = ".local/share/token-monitor-rust/sqlite-export/hermes/state.db";
    fixture.write(export, &database(b"export"));
    assert_eq!(
        copied(&fixture.read(), ".hermes/state.db").unwrap(),
        database(b"export")
    );
    fixture.write(".hermes/state.db", &database(b"live"));
    assert_eq!(
        copied(&fixture.refresh(), ".hermes/state.db").unwrap(),
        database(b"live")
    );
}

#[test]
fn moves_the_amp_cache_to_where_the_windows_scanner_reads_it() {
    let fixture = Fixture::new();
    fixture.write(".config/tokscale/amp-cache/threads/T-one.json", b"{}");
    fixture.write(".local/share/amp/threads/T-two.json", b"{}");
    let roots = fixture.read();
    assert!(
        copied(
            &roots,
            "AppData/Roaming/tokscale/amp-cache/threads/T-one.json"
        )
        .is_some()
    );
    assert!(copied(&roots, ".local/share/amp/threads/T-two.json").is_some());
    assert_eq!(roots.scan_paths().count(), 0);
}

fn row(client: &str, session: &str, input: u64) -> Value {
    json!({"client": client, "sessionId": session, "model": "gpt-5.4", "workspaceKey": null,
        "input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0,
        "messageCount": 1, "cost": 0.5})
}

fn report(rows: &[Value]) -> Value {
    json!({"groupBy": "client,session,model", "entries": rows, "sessions": []})
}

#[test]
fn a_stopped_distribution_leaves_live_usage_but_not_history() {
    let mut fixture = Fixture::new();
    fixture.write(".local/share/kilo/kilo.db", &database(b"rows"));
    fixture.scanner(
        &report(&[row("codex", "host", 100)]),
        &report(&[row("kilo", "linux", 40)]),
    );
    let calendar = Calendar::read().unwrap();
    let mut store = Store::new(&fixture.config.state_root(), "fixture", &calendar.zone);
    let mut scan = |fixture: &Fixture| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(&fixture.config, &calendar, &stop, false).unwrap();
        let saved = store.record(&today.snapshot).unwrap().tokens;
        (today.snapshot.total, saved.iter().sum::<u64>())
    };
    assert_eq!(scan(&fixture), (140, 140));
    let copy = fixture.read().snapshots[0].path().to_owned();

    fixture.run(&[]);
    assert_eq!(scan(&fixture), (100, 140));
    assert!(!copy.exists());

    // It comes back at the next scan, without a manual refresh.
    fixture.run(&["Sample"]);
    assert_eq!(scan(&fixture), (140, 140));
}

#[test]
fn copied_reports_are_added_to_matching_rows_and_dates() {
    let day = |date: &str, client: &str| json!({"date": date, "activeTimeMs": 5, "clients": [{"client": client}]});
    let mut main = json!({
        "windows": {"today": report(&[row("codex", "same", 1), row("codex", "other", 2)])},
        "contributions": [day("2026-12-21", "codex")],
        "timeMetrics": {"totalActiveTimeMs": 5},
        "totalInput": 3, "totalCost": 0.25,
    });
    merge(
        &mut main,
        json!({
            "windows": {"today": report(&[row("codex", "same", 10), row("kilo", "same", 20)])},
            "contributions": [day("2026-12-20", "kilo"), day("2026-12-21", "kilo")],
            "timeMetrics": {"totalActiveTimeMs": 900},
            "totalInput": 30, "totalCost": 1.0,
        }),
    );
    let entries = main["windows"]["today"]["entries"].as_array().unwrap();
    let inputs: Vec<_> = entries
        .iter()
        .map(|row| row["input"].as_u64().unwrap())
        .collect();
    assert_eq!(inputs, [11, 2, 20]);
    assert_eq!(
        (&entries[0]["messageCount"], &entries[0]["cost"]),
        (&json!(2), &json!(1.0))
    );
    assert_eq!(
        (&main["totalInput"], &main["totalCost"]),
        (&json!(33), &json!(1.25))
    );
    assert_eq!(
        main["contributions"],
        json!([
            {"date": "2026-12-20", "clients": [{"client": "kilo"}]},
            {"date": "2026-12-21", "activeTimeMs": 5, "clients": [{"client": "codex"}, {"client": "kilo"}]},
        ])
    );
    // Active time is measured on this computer only, as in Javis.
    assert_eq!(main["timeMetrics"]["totalActiveTimeMs"], 5);
}

#[test]
fn detection_lists_distributions_and_the_tools_in_running_ones() {
    use detection::{DetectedTool, State, describe, detect};
    let mut fixture = Fixture::new();
    let names = || vec!["Sample".to_owned(), "Stopped".to_owned()];
    let look = |fixture: &Fixture| describe(&fixture.config, names(), &|| false).unwrap();
    let models = |rows: &[Value]| json!({"groupBy": "client,model", "entries": rows});
    // Opening this folder would start the distribution.
    fs::create_dir_all(fixture.mount("Stopped").join("root/.codex/sessions")).unwrap();
    fixture.write(".local/share/kilo/kilo.db", &database(b"rows"));
    fs::create_dir_all(fixture.home().join(".hermes")).unwrap();
    fs::create_dir_all(fixture.home().join(".claude/projects")).unwrap();

    fixture.scanner(&models(&[]), &models(&[]));
    let found = look(&fixture);
    assert_eq!(found.state.label(), "No data detected");
    let messages: Vec<_> = found
        .distributions
        .iter()
        .map(|distribution| (distribution.name.as_str(), distribution.message()))
        .collect();
    let stopped = Some("The WSL distribution is stopped.");
    assert_eq!(messages, [("Sample", None), ("Stopped", stopped)]);

    fixture.scanner(&models(&[]), &models(&[row("kilo", "", 40)]));
    let found = look(&fixture);
    assert_eq!(found.state, State::Active);
    let tool = |tool, has_data| DetectedTool { tool, has_data };
    let mut expected = [
        tool(Tool::Claude, false),
        tool(Tool::Hermes, false),
        tool(Tool::Kilo, true),
    ];
    expected.sort_by_key(|found| found.tool);
    assert_eq!(found.tools, expected);

    fixture.run(&[]);
    let found = look(&fixture);
    assert_eq!((found.state, found.tools.len()), (State::NotRunning, 0));
    assert_eq!(found.distributions.len(), 2);
    fixture.config.scan_wsl = false;
    assert_eq!(
        detect(&fixture.config, &|| false).unwrap().state,
        State::Disabled
    );
}

fn tree(folder: &Path) -> BTreeMap<PathBuf, (std::time::SystemTime, Vec<u8>)> {
    let mut files = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if !path.to_string_lossy().ends_with("-shm") {
                let modified = entry.metadata().unwrap().modified().unwrap();
                files.insert(path.clone(), (modified, fs::read(path).unwrap()));
            }
        }
    }
    files
}

/// `benchmarks/windows_wsl_sources.py` generates the home and supplies the scanner.
#[test]
fn copied_homes_match_the_pinned_scanner() {
    let (Some(scanner), Some(mount)) = (
        std::env::var_os("TOKEN_MONITOR_TEST_SCANNER"),
        std::env::var_os("TOKEN_MONITOR_TEST_WSL_MOUNT"),
    ) else {
        return;
    };
    let mount = PathBuf::from(mount);
    // The scanner reads app-data folders too, and those must not be this computer's.
    for name in ["USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
        let folder = PathBuf::from(std::env::var_os(name).unwrap());
        assert_eq!(folder.parent(), mount.parent(), "{name} is not isolated");
    }
    let home = mount.join("home/sample");
    let mut fixture = Fixture::new();
    fixture.config.scanner = scanner.into();
    for folder in [&fixture.config.home, &fixture.config.cache] {
        fs::create_dir_all(folder).unwrap();
    }
    *fixture.config.wsl_sources.fixture.lock().unwrap() = Some(vec![Mount {
        name: "Fixture".into(),
        path: mount.clone(),
    }]);
    let calendar = Calendar::read().unwrap();
    let today = calendar.day.to_string();
    let group = crate::usage::SESSION_WORKSPACE_GROUP;
    let dates = ["--since", &today, "--until", &today];
    let run = |arguments: &[&str]| -> Value {
        let bytes = run_report(&fixture.config, &calendar.zone, group, arguments, || false);
        serde_json::from_slice(&bytes.unwrap()).unwrap()
    };
    let before = tree(&mount);
    let (all, day) = (run(&[]), run(&dates));
    assert_eq!(
        tree(&mount).keys().collect::<Vec<_>>(),
        before.keys().collect::<Vec<_>>()
    );
    assert!(tree(&mount) == before, "the generated home changed");

    // Javis runs the scanner on the Linux home itself. That scan looks for Amp's cache
    // in a Windows folder, so the reference gets a copy there.
    let amp = home.join("AppData/Roaming/tokscale/amp-cache/threads");
    fs::create_dir_all(&amp).unwrap();
    let cached = home.join(".config/tokscale/amp-cache/threads/T-both.json");
    fs::copy(cached, amp.join("T-both.json")).unwrap();
    let reference = |mut command: Command| -> Value {
        command
            .args(["--client", scanner_clients(false, false, false)])
            .arg("--home")
            .arg(&home);
        let result = run_scanner(&fixture.config, command, &Roots::default(), || false);
        serde_json::from_slice(&result.unwrap()).unwrap()
    };
    let reference_report = |arguments: &[&str]| {
        let mut command = Command::new(&fixture.config.scanner);
        command
            .args(["--offline", "--bucket-timezone", &calendar.zone, "--json"])
            .args(["--group-by", group, "--no-spinner"])
            .args(arguments);
        reference(command)
    };
    let fields = ["input", "output", "cacheRead", "cacheWrite", "reasoning"];
    let rows = |report: &Value| {
        let mut rows = BTreeMap::<_, [i64; 6]>::new();
        for row in report["entries"].as_array().unwrap() {
            let text = |name: &str| row[name].as_str().unwrap_or_default().to_owned();
            let total = rows
                .entry((text("client"), text("sessionId"), text("model")))
                .or_default();
            for (total, field) in total.iter_mut().zip(fields) {
                *total += row[field].as_i64().unwrap();
            }
            total[5] += (row["cost"].as_f64().unwrap() * 1e6).round() as i64;
        }
        rows
    };
    assert_eq!(rows(&all), rows(&reference_report(&[])));
    assert_eq!(rows(&day), rows(&reference_report(&dates)));
    let window = format!("today:{today}:{today}");
    let windows = run(&["--window", &window]);
    assert_eq!(rows(&windows["windows"]["today"]), rows(&day));

    let days = |graph: &Value| {
        let mut days = BTreeMap::<_, i64>::new();
        for day in graph["contributions"].as_array().unwrap() {
            for row in day["clients"].as_array().unwrap() {
                let key = [&day["date"], &row["client"], &row["modelId"]].map(Value::to_string);
                let tokens = row["tokens"].as_object().unwrap().values();
                *days.entry(key).or_default() += tokens.map(|n| n.as_i64().unwrap()).sum::<i64>();
            }
        }
        days
    };
    let graph = || graph_command(&fixture.config, &calendar);
    let ours = scan_with_sources(&fixture.config, graph(), || false).unwrap();
    let ours: Value = serde_json::from_slice(&ours).unwrap();
    assert_eq!(days(&ours), days(&reference(graph())));

    let mut totals = BTreeMap::<String, i64>::new();
    for ((client, ..), counts) in rows(&all) {
        *totals.entry(client).or_default() += counts[..5].iter().sum::<i64>();
    }
    let expected = [
        ("amp", 570),
        ("antigravity-cli", 16_840),
        ("antigravity-extension", 6_330),
        ("claude", 90),
        ("cline", 196),
        ("codebuddy", 137),
        ("copilot", 416),
        ("devin-cli", 86),
        ("devin-desktop", 68),
        ("goose", 1_700),
        ("hermes", 2_370),
        ("kilo", 158),
        ("kilocode", 128),
        ("kiro", 104),
        ("micode", 87),
        ("micode-desktop", 30),
        ("openclaw", 40),
        ("opencode", 401),
        ("unsloth", 182),
        ("workbuddy", 68),
        ("zcode", 69),
        ("zed", 63),
    ];
    assert_eq!(
        totals,
        expected.map(|(id, sum)| (id.to_owned(), sum)).into()
    );

    let found = detection::describe(&fixture.config, vec!["Fixture".into()], &|| false).unwrap();
    assert_eq!(found.state, detection::State::Active);
    assert!(found.tools.iter().all(|found| found.has_data), "{found:?}");
    // The aliases for Antigravity, Devin, Kilo and MiMo belong to one tool each.
    assert_eq!(found.tools.len(), expected.len() - 4);
}
