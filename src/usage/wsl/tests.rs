use super::*;
use crate::history::Store;
use crate::usage::{
    Calendar, Config, graph_command, run_report, run_scanner, scan_today, scan_with_sources,
    scanner_clients,
};
use serde_json::{Value, json};
use snapshots::Limits;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::windows::fs::OpenOptionsExt;
use std::ptr;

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
        "home-0-marked/.token-monitor-copy".to_owned(),
    ]
    .map(write);
    // Another collector is using this copy.
    let used = write("home-00000000000000ff-0/.local/share/kilo/kilo.db".to_owned());
    let marker = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(staging.join("home-00000000000000ff-0/.token-monitor-copy"))
        .unwrap();
    // Something still has a file of this copy open, so it can't be removed yet.
    let half = staging.join("home-00000000000000ee-0");
    let open = write("home-00000000000000ee-0/kilo.db".to_owned());
    fs::write(half.join(".token-monitor-copy"), b"").unwrap();
    let open = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(open)
        .unwrap();
    clean_leftovers(cache.path());
    assert!(half.join(".token-monitor-copy").is_file());
    assert!(used.is_file());
    drop((open, marker));
    clean_leftovers(cache.path());
    assert!(!half.exists() && !used.exists());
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
    let file_roots = |home: &Path| file_roots(home, FILE_ROOTS).collect::<Vec<_>>();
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
        self.copied_report(&copied.to_string());
        self.config.scanner = folder.join("scanner.cmd");
        let script = "@echo %*>>\"%~dp0calls.txt\"\r\n@echo %* | %SystemRoot%\\System32\\findstr.exe /c:\"--home\" >nul && (type \"%~dp0copied.json\") || (type \"%~dp0main.json\")\r\n@exit /b 0\r\n";
        fs::write(&self.config.scanner, script).unwrap();
    }

    fn copied_report(&self, text: &str) {
        fs::write(self.root.path().join("copied.json"), text).unwrap();
    }

    /// How often the scanner has read a copied home.
    fn copied_scans(&self) -> usize {
        let calls = fs::read_to_string(self.root.path().join("calls.txt")).unwrap_or_default();
        calls.lines().filter(|call| call.contains("--home")).count()
    }

    /// Copies the home on its own, with other limits or a hook that runs between files.
    fn copy(&self, home: &mut Home, limits: &Limits, hook: &dyn Fn()) -> bool {
        let cancelled = || {
            hook();
            false
        };
        let guard = Guard::new(&cancelled, &|| true);
        home.refresh(&self.config.cache, limits, &guard).is_ok()
    }
}

#[link(name = "winsqlite3")]
unsafe extern "C" {
    fn sqlite3_open_v2(
        path: *const c_char,
        db: *mut *mut c_void,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
    fn sqlite3_exec(
        db: *mut c_void,
        sql: *const c_char,
        row: Option<
            unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int,
        >,
        context: *mut c_void,
        error: *mut *mut c_char,
    ) -> c_int;
}

struct Sqlite(*mut c_void);

impl Sqlite {
    fn open(path: &Path, flags: c_int) -> Self {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let mut db = ptr::null_mut();
        let opened = unsafe { sqlite3_open_v2(path.as_ptr(), &mut db, flags, ptr::null()) };
        assert_eq!(opened, 0);
        Self(db)
    }

    /// Opens a copy as the scanner does, which leaves its WAL alone.
    fn read(path: &Path) -> Self {
        Self::open(path, 1)
    }

    /// Keeps every row in the WAL until a checkpoint is asked for.
    fn wal(path: &Path) -> Self {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Read, write and create.
        let db = Self::open(path, 2 | 4);
        db.run("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0");
        db
    }

    /// Runs `sql` and returns the first column.
    fn run(&self, sql: &str) -> Vec<String> {
        unsafe extern "C" fn row(
            rows: *mut c_void,
            _: c_int,
            values: *mut *mut c_char,
            _: *mut *mut c_char,
        ) -> c_int {
            // SQLite passes the vector below and at least one text column.
            let text = unsafe { CStr::from_ptr(*values) };
            let rows = unsafe { &mut *rows.cast::<Vec<String>>() };
            rows.push(text.to_str().unwrap().to_owned());
            0
        }
        let sql = CString::new(sql).unwrap();
        let mut rows = Vec::<String>::new();
        let context = ptr::from_mut(&mut rows).cast();
        let result =
            unsafe { sqlite3_exec(self.0, sql.as_ptr(), Some(row), context, ptr::null_mut()) };
        assert_eq!(result, 0, "{sql:?}");
        rows
    }

    fn rows(&self) -> Vec<String> {
        assert_eq!(self.run("PRAGMA integrity_check"), ["ok"]);
        self.run("SELECT id FROM t ORDER BY id")
    }
}

impl Drop for Sqlite {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.0) };
    }
}

fn database(text: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 100];
    bytes[..16].copy_from_slice(b"SQLite format 3\0");
    bytes.extend(text);
    bytes
}

fn copied(roots: &Roots, path: &str) -> Option<Vec<u8>> {
    fs::read(roots.copies.first()?.snapshot.path().join(path)).ok()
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
    let copy = &roots.copies[0].snapshot;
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
    assert_eq!(roots.titles, [(Tool::OpenCode, messages)]);
    assert_eq!(roots.scan_paths().count(), 0);
    assert_eq!(fs::read(&source).unwrap(), database(b"first"));
    assert_eq!(source.parent().unwrap().read_dir().unwrap().count(), 5);
}

#[test]
fn copies_change_only_after_the_source_does() {
    let fixture = Fixture::new();
    let path = ".local/share/kilo/kilo.db";
    let id = |roots: &Roots| roots.copies[0].snapshot.id;
    let folder = |roots: &Roots| roots.copies[0].snapshot.path().to_owned();
    fixture.write(path, &database(b"first"));
    let other = fixture.write(".unsloth/studio/studio.db", &database(b"other"));
    let first = fixture.read();
    assert_eq!(id(&first), id(&fixture.refresh()));
    fixture.write(path, &database(b"second"));
    // Copies wait for their interval unless someone refreshes.
    assert_eq!(id(&first), id(&fixture.read()));
    let second = fixture.refresh();
    assert_eq!(copied(&second, path).unwrap(), database(b"second"));
    assert_eq!(
        copied(&second, ".unsloth/studio/studio.db").unwrap(),
        database(b"other")
    );
    // A scan that already started keeps the copy it was given.
    assert_eq!(copied(&first, path).unwrap(), database(b"first"));
    // Later copies go back to the first folder, where the scanner knows the files.
    let old = folder(&first);
    drop(first);
    fs::remove_file(other).unwrap();
    fixture.write(path, &database(b"third one"));
    let third = fixture.refresh();
    assert_eq!(folder(&third), old);
    assert_eq!(copied(&third, path).unwrap(), database(b"third one"));
    assert!(copied(&third, ".unsloth/studio/studio.db").is_none());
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
    fixture.write(".local/share/kilo/kilo.db", &database(b"one"));
    fixture.read();
    fixture.write(path, &database(b"partly written"));
    fixture.write(journal, &hot);
    fixture.write(".local/share/kilo/kilo.db", &database(b"two"));
    let busy = fixture.refresh();
    assert_eq!(copied(&busy, path).unwrap(), database(b"good"));
    let other = copied(&busy, ".local/share/kilo/kilo.db").unwrap();
    assert_eq!(other, database(b"two"));
    // The next try waits for the usual interval.
    assert!(fixture.config.wsl_sources.lock().copied_at.is_some());
    fs::remove_file(fixture.home().join(journal)).unwrap();
    assert_eq!(copied(&fixture.read(), path).unwrap(), database(b"good"));
    assert_eq!(
        copied(&fixture.refresh(), path).unwrap(),
        database(b"partly written")
    );
}

#[test]
fn unusable_databases_are_skipped() {
    let fixture = Fixture::new();
    fixture.write(".local/share/zed/threads/threads.db", b"");
    fixture.write(".local/share/kilo/kilo.db", &[7; 4096]);
    let denied = fixture.write(".unsloth/studio/studio.db", &database(b"rows"));
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(denied)
        .unwrap();
    let good = ".zcode/cli/db/db.sqlite";
    fixture.write(good, &database(b"rows"));
    let first = fixture.read();
    assert!(copied(&first, good).is_some());
    for path in [
        ".local/share/zed/threads/threads.db",
        ".local/share/kilo/kilo.db",
        ".unsloth/studio/studio.db",
    ] {
        assert!(copied(&first, path).is_none(), "{path}");
    }
    let id = first.copies[0].snapshot.id;
    assert_eq!(id, fixture.refresh().copies[0].snapshot.id);
    drop(locked);
    let ready = fixture.refresh();
    assert!(copied(&ready, ".unsloth/studio/studio.db").is_some());
}

#[test]
fn sqlite_reads_a_copy_made_while_rows_are_written() {
    let fixture = Fixture::new();
    let path = ".local/share/kilo/kilo.db";
    let source = Sqlite::wal(&fixture.home().join(path));
    source.run("CREATE TABLE t (id INTEGER PRIMARY KEY, text TEXT); INSERT INTO t VALUES (1, 'a')");
    let add = || {
        source.run("INSERT INTO t (text) VALUES (hex(randomblob(3000)))");
    };
    let mut home = Home::new(fixture.home());
    let rows = |home: &Home| {
        let copy = home.current.as_ref().unwrap();
        Sqlite::read(&copy.path().join(path)).rows()
    };
    // The WAL grows during the copy, which the app accepts at the first attempt.
    assert!(fixture.copy(&mut home, &LIMITS, &add));
    let first = rows(&home);
    let all = source.rows();
    assert!(first.len() < all.len());
    assert!(!first.is_empty() && all.starts_with(&first));

    // A quiet copy then has every row.
    assert!(fixture.copy(&mut home, &LIMITS, &|| ()));
    let quiet = rows(&home);
    assert_eq!(quiet, source.rows());

    // A checkpoint in each attempt rewrites the database, so the last copy stays.
    let id = home.current.as_ref().unwrap().id;
    assert!(fixture.copy(&mut home, &LIMITS, &|| {
        add();
        source.run("PRAGMA wal_checkpoint(TRUNCATE)");
    }));
    assert_eq!(home.current.as_ref().unwrap().id, id);
    assert_eq!(rows(&home), quiet);
    assert!(fixture.copy(&mut home, &LIMITS, &|| ()));
    assert_eq!(rows(&home), source.rows());
}

#[test]
fn a_tool_over_the_limit_is_left_out_and_named() {
    let fixture = Fixture::new();
    fixture.write(".local/share/kilo/kilo.db", &database(&[1; 5000]));
    for index in 0..20 {
        fixture.write(&format!(".zcode/projects/p/{index}.jsonl"), b"{}\n");
    }
    fixture.write(".unsloth/studio/studio.db", &database(b"rows"));
    let copy = |limits: Limits| {
        let mut home = Home::new(fixture.home());
        assert!(fixture.copy(&mut home, &limits, &|| ()));
        let mut tools = home.current.as_ref().unwrap().tools.clone();
        tools.sort_unstable_by_key(|tool| tool.name());
        (tools, home)
    };
    let (tools, home) = copy(Limits {
        bytes: 1000,
        entries: 1000,
    });
    assert_eq!(tools, [Tool::Unsloth, Tool::Zcode]);
    assert_eq!(home.left_out, [Tool::Kilo]);
    let sources = &fixture.config.wsl_sources;
    assert_eq!(sources.notice(), None);
    sources.lock().homes.push(home);
    assert_eq!(
        sources.notice().unwrap(),
        "Too large to copy from WSL, so not counted: Kilo."
    );
    // One tool with many files doesn't use up the entries of another.
    let (tools, home) = copy(Limits {
        bytes: 1_000_000,
        entries: 10,
    });
    assert_eq!(tools, [Tool::Kilo, Tool::Unsloth]);
    assert_eq!(home.left_out, [Tool::Zcode]);
}

#[test]
fn sessions_that_opencode_ran_through_claude_code_count_once() {
    let fixture = Fixture::new();
    let database = fixture.home().join(".local/share/opencode/opencode.db");
    let source = Sqlite::wal(&database);
    source.run("CREATE TABLE session_message (id TEXT, type TEXT, data TEXT)");
    fixture.write(".claude/projects/p/one.jsonl", &[b' '; 3000]);
    let projects = (Tool::Claude, fixture.home().join(".claude/projects"));

    // Nothing is claimed, so Claude Code's logs are read in place.
    let roots = fixture.read();
    assert_eq!(roots.in_place, std::slice::from_ref(&projects));
    assert_eq!(roots.copies[0].snapshot.clients(), "opencode");

    source.run(
        r#"INSERT INTO session_message VALUES ('m', 'assistant', '{"native":{"sessionID":"one"}}')"#,
    );
    // The scanner drops the repeats when it reads both in one scan.
    let roots = fixture.refresh();
    assert_eq!(roots.in_place, []);
    assert_eq!(roots.titles, [projects]);
    assert_eq!(roots.copies[0].snapshot.clients(), "opencode,claude");

    // Without room for both, only Claude Code's own logs are read.
    let mut home = Home::new(fixture.home());
    let wal = fs::metadata(database.with_extension("db-wal")).unwrap();
    let limits = Limits {
        bytes: fs::metadata(&database).unwrap().len() + wal.len() + 100,
        entries: 1000,
    };
    assert!(fixture.copy(&mut home, &limits, &|| ()));
    assert!(home.current.is_none());
    assert_eq!(home.left_out, [Tool::OpenCode]);
}

#[test]
fn stops_with_a_distribution_that_stops() {
    let fixture = Fixture::new();
    fixture.write(".local/share/kilo/kilo.db", &database(b"rows"));
    fixture.write(".codex/sessions/one.jsonl", b"{}\n");
    fixture.write(".zcode/cli/db/db.sqlite", &database(b"rows"));
    let sources = &fixture.config.wsl_sources;
    let checks = Cell::new(0);
    // The distribution stops after each possible check in turn.
    for stop in 1.. {
        fixture.run(&["Sample"]);
        sources.invalidate();
        checks.set(0);
        let cancelled = || {
            checks.set(checks.get() + 1);
            if checks.get() == stop {
                fixture.run(&[]);
            }
            false
        };
        let roots = sources.read(&fixture.config.cache, &cancelled);
        if checks.get() < stop {
            assert_eq!((roots.in_place.len(), roots.copies.len()), (1, 1));
            break;
        }
        if checks.get() > stop + 1 {
            // Only the steps for this computer may follow.
            assert_eq!((roots.in_place.len(), roots.copies.len()), (0, 0), "{stop}");
        }
    }
    assert!(checks.get() > 20);
}

#[test]
fn openclaw_is_never_scanned_in_place() {
    let fixture = Fixture::new();
    let session = ".openclaw/agents/main/sessions/one.jsonl";
    fixture.write(session, b"{}\n");
    let agents = (Tool::OpenClaw, fixture.home().join(".openclaw/agents"));
    let check = |roots: &Roots| {
        assert_eq!(roots.scan_paths().count(), 0);
        assert_eq!(roots.titles, std::slice::from_ref(&agents));
        assert!(copied(roots, session).is_some());
    };
    check(&fixture.read());
    let store = ".openclaw/agents/main/agent/openclaw-agent.sqlite";
    fixture.write(store, b"unreadable");
    check(&fixture.refresh());
    fixture.write(store, &database(b"rows"));
    let roots = fixture.refresh();
    check(&roots);
    assert!(copied(&roots, store).is_some());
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
    // An older export must not replace a live database that can't be read now.
    let fixture = Fixture::new();
    fixture.write(export, &database(b"export"));
    fixture.write(".hermes/state.db", b"damaged");
    assert_eq!(fixture.read().copies.len(), 0);
}

#[test]
fn hermes_copies_only_its_databases_and_call_logs() {
    let fixture = Fixture::new();
    let wanted = [
        ".hermes/state.db",
        ".hermes/logs/agent.log.1",
        ".hermes/profiles/work/state.db",
        ".hermes/profiles/work/logs/agent.log",
    ];
    let others = [
        ".hermes/cache/state.db",
        ".hermes/sessions/one.json",
        ".hermes/profiles/work/skills/deep/state.db",
    ];
    for path in wanted.iter().chain(&others) {
        fixture.write(path, &database(b"rows"));
    }
    let roots = fixture.read();
    assert!(wanted.iter().all(|path| copied(&roots, path).is_some()));
    assert!(others.iter().all(|path| copied(&roots, path).is_none()));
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
    let copy = fixture.read().copies[0].snapshot.path().to_owned();

    fixture.run(&[]);
    assert_eq!(scan(&fixture), (100, 140));
    assert!(!copy.exists());

    // It comes back at the next scan, without a manual refresh.
    fixture.run(&["Sample"]);
    assert_eq!(scan(&fixture), (140, 140));
}

#[test]
fn a_copied_home_is_scanned_again_only_after_a_change() {
    let mut fixture = Fixture::new();
    let path = ".local/share/kilo/kilo.db";
    fixture.write(path, &database(b"rows"));
    let copied = |tokens| report(&[row("kilo", "linux", tokens)]);
    fixture.scanner(&report(&[row("codex", "host", 100)]), &copied(40));
    let calendar = Calendar::read().unwrap();
    let scan = |fixture: &Fixture| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(&fixture.config, &calendar, &stop, false).unwrap();
        (today.snapshot.total, fixture.copied_scans())
    };
    let notice = |fixture: &Fixture| fixture.config.wsl_sources.notice();
    assert_eq!(scan(&fixture), (140, 1));
    fixture.config.wsl_sources.invalidate();
    assert_eq!(scan(&fixture), (140, 1));

    // New prices or rows need a new report.
    fs::create_dir_all(&fixture.config.cache).unwrap();
    fs::write(fixture.config.cache.join("custom-pricing.json"), b"{}").unwrap();
    assert_eq!(scan(&fixture), (140, 2));
    fixture.write(path, &database(b"more rows"));
    fixture.copied_report(&copied(50).to_string());
    fixture.config.wsl_sources.invalidate();
    assert_eq!(scan(&fixture), (150, 3));

    // A failed scan keeps today's last report, and a slow one isn't repeated at once.
    fixture.write(path, &database(b"even more rows"));
    fixture.copied_report("failed");
    fixture.config.wsl_sources.invalidate();
    assert_eq!(scan(&fixture), (150, 4));
    assert_eq!(scan(&fixture), (150, 4));
    assert_eq!(notice(&fixture), None);
    fixture.copied_report(&copied(60).to_string());
    fixture.config.wsl_sources.invalidate();
    assert_eq!(scan(&fixture), (160, 5));

    // Without an earlier report the total is low, so the app says so.
    let mut fixture = Fixture::new();
    fixture.write(path, &database(b"rows"));
    fixture.scanner(&report(&[row("codex", "host", 100)]), &copied(40));
    fixture.copied_report("failed");
    assert_eq!(scan(&fixture), (100, 1));
    assert_eq!(
        notice(&fixture).unwrap(),
        "Could not read some WSL usage, so totals may be low."
    );
    fixture.copied_report(&copied(40).to_string());
    fixture.config.wsl_sources.invalidate();
    assert_eq!(scan(&fixture), (140, 2));
    assert_eq!(notice(&fixture), None);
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
    merge::merge(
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
    // The panel uses the collector's copies and never makes its own.
    let early = describe(&fixture.config, names(), &|| false);
    assert_eq!(early.unwrap_err(), "WSL usage hasn't been read yet.");
    fixture.read();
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
    fixture.write(".local/share/kilo/kilo.db", &database(b"more rows"));
    fixture.refresh();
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
#[ignore = "needs the pinned scanner and a generated home"]
fn copied_homes_match_the_pinned_scanner() {
    let path = |name: &str| PathBuf::from(std::env::var_os(name).expect(name));
    let scanner = path("TOKEN_MONITOR_TEST_SCANNER");
    let mount = path("TOKEN_MONITOR_TEST_WSL_MOUNT");
    // The scanner reads app-data folders too, and those must not be this computer's.
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "TOKSCALE_CONFIG_DIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
    ] {
        assert_eq!(
            path(name).parent(),
            mount.parent(),
            "{name} is not isolated"
        );
    }
    let home = mount.join("home/sample");
    let mut fixture = Fixture::new();
    fixture.config.scanner = scanner;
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
