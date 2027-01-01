use super::*;
use crate::history::Store;
use crate::transcripts::ClaudeSession;
use crate::transcripts::Sqlite;
use crate::usage::{
    Calendar, Collector, Config, graph_command, run_report, run_scanner, scan_lifetime, scan_today,
    scan_with_sources, scanner_clients,
};
use serde_json::{Value, json};
use snapshots::Limits;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{c_int, c_void};
use std::os::windows::fs::OpenOptionsExt;
use std::ptr;

#[test]
fn wsl_inventory_handles_both_output_encodings_and_rejects_unusable_mounts() {
    let sample = "\u{feff}Ubuntu 24.04\r\nDebian\r\ndebian\r\ndocker-desktop\r\n..\\something\r\nname,extra\r\n";
    let expected = ["Debian", "Ubuntu 24.04"];
    let parse = |bytes: &[u8]| parse_distros(bytes).ok_or(());
    assert_eq!(parse(sample.as_bytes()).unwrap(), expected);
    let wide: Vec<_> = sample.encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(parse(&wide).unwrap(), expected);
    assert!(parse(&[0xff, 0xfe, 0]).is_err());
    assert!(parse(b"").unwrap().is_empty());
}

#[test]
fn a_failed_listing_is_not_an_empty_one() {
    let list = |script: &str| {
        let mut command = Command::new(std::env::var_os("ComSpec").unwrap());
        command.args(["/d", "/c", script]);
        list_distros(command)
    };
    assert_eq!(list("echo Debian").unwrap(), ["Debian"]);
    assert!(list("exit 0").unwrap().is_empty());
    assert!(list("echo Debian& exit 1").is_err());
    assert!(list_distros(Command::new("no-such-program.exe")).is_err());

    let fixture = Fixture::new();
    fixture.write(".local/share/kilo/kilo.db", &database(b"rows"));
    fixture.write(".codex/sessions/one.jsonl", b"{}\n");
    let sources = &fixture.config.wsl_sources;
    let good = fixture.read();
    let (id, folder) = {
        let copy = &good.copies[0].snapshot;
        (copy.id, copy.path().to_owned())
    };
    drop(good);
    let skipped = |roots: Roots| {
        assert_eq!((roots.in_place.len(), roots.copies.len()), (0, 0));
        assert_eq!(
            sources.notice().unwrap(),
            "WSL didn't answer, so totals may be low."
        );
        assert!(folder.is_dir());
    };
    let fail = || *sources.fixture.lock().unwrap() = Some(Err(NoAnswer));
    fail();
    skipped(fixture.refresh());
    // The same goes for a failure while a home is read.
    fixture.run(&["Sample"]);
    let calls = Cell::new(0);
    sources.invalidate();
    skipped(sources.read(&fixture.config.cache, &|| {
        calls.set(calls.get() + 1);
        if calls.get() == 5 {
            fail();
        }
        false
    }));
    fixture.run(&["Sample"]);
    let back = fixture.read();
    assert_eq!((back.in_place.len(), back.copies[0].snapshot.id), (1, id));
    assert_eq!(sources.notice(), None);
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

    let hosted = home.join(".grok/agent-host/sessions");
    fs::remove_dir(home.join(".grok/sessions")).unwrap();
    assert!(file_roots(home).is_empty());
    fs::create_dir_all(&hosted).unwrap();
    assert_eq!(file_roots(home), [roots[0].clone()]);
    fs::create_dir(home.join(".grok/sessions")).unwrap();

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
        *self.config.wsl_sources.fixture.lock().unwrap() = Some(Ok(mounts.collect()));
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
        let guard = Guard::new(&cancelled, &|| Ok(true), Instant::now());
        home.refresh(&self.config.cache, limits, &guard).is_ok()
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
    assert_eq!(copy.clients(&fixture.config), "opencode");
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
    assert_eq!(home.left_out, ["Kilo"]);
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
    assert_eq!(home.left_out, [Tool::Zcode.name()]);

    // OpenCode's database counts without its older message files.
    for index in 0..20 {
        fixture.write(
            &format!(".local/share/opencode/storage/message/s/{index}.json"),
            b"{}",
        );
    }
    let opencode = ".local/share/opencode/opencode.db";
    fixture.write(opencode, &database(b"rows"));
    let (tools, home) = copy(Limits {
        bytes: 1_000_000,
        entries: 10,
    });
    assert_eq!(tools, [Tool::Kilo, Tool::OpenCode, Tool::Unsloth]);
    let copied = home.current.as_ref().unwrap().path();
    assert!(copied.join(opencode).is_file());
    assert!(!copied.join(".local/share/opencode/storage").exists());
    assert_eq!(
        home.left_out,
        ["OpenCode message files", Tool::Zcode.name()]
    );
}

#[test]
fn claude_code_is_not_named_when_only_claude_desktop_is_too_large() {
    let fixture = Fixture::new();
    fixture.write(".claude/projects/p/one.jsonl", b"{}\n");
    fixture.write(
        ".config/Claude/local-agent-mode-sessions/a/.claude/projects/p/two.jsonl",
        &[b' '; 5000],
    );
    let mut home = Home::new(fixture.home());
    let limits = Limits {
        bytes: 1000,
        entries: 1000,
    };
    assert!(fixture.copy(&mut home, &limits, &|| ()));
    assert_eq!(home.left_out, ["Claude Desktop"]);
    assert!(!home.copies(Tool::Claude));
}

#[test]
fn usage_without_a_copy_is_named() {
    let path = ".local/share/kilo/kilo.db";
    let named = |fixture: &Fixture| {
        assert_eq!(
            fixture.config.wsl_sources.notice().unwrap(),
            "Could not copy every file from WSL, so totals may be low: Kilo."
        );
    };
    let clear = |fixture: &Fixture| assert_eq!(fixture.config.wsl_sources.notice(), None);

    // A transaction is open the first time.
    let fixture = Fixture::new();
    fixture.write(path, &database(b"rows"));
    let hot = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
    let journal = fixture.write(".local/share/kilo/kilo.db-journal", &hot);
    fixture.write(".zcode/cli/db/db.sqlite", &database(b"rows"));
    fixture.read();
    named(&fixture);
    fixture.refresh();
    named(&fixture);
    fs::remove_file(journal).unwrap();
    assert!(copied(&fixture.refresh(), path).is_some());
    clear(&fixture);

    // A file that can't be read once keeps the good copy, even when another one changes.
    let source = fixture.write(path, &database(b"newer rows"));
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(source)
        .unwrap();
    fixture.write(".zcode/cli/db/db.sqlite", &database(b"other rows"));
    let roots = fixture.refresh();
    assert_eq!(copied(&roots, path).unwrap(), database(b"rows"));
    clear(&fixture);
    drop(locked);
    let roots = fixture.refresh();
    assert_eq!(copied(&roots, path).unwrap(), database(b"newer rows"));

    // The staging folder can't be created.
    let fixture = Fixture::new();
    fixture.write(path, &database(b"rows"));
    fs::create_dir_all(&fixture.config.cache).unwrap();
    fs::write(fixture.config.cache.join(STAGING), b"").unwrap();
    assert_eq!(fixture.read().copies.len(), 0);
    named(&fixture);

    // SQLite couldn't open the copy at the end of a long path.
    let mut fixture = Fixture::new();
    let length = |cache: &Path| cache.as_os_str().len() + "/wsl-staging/h00000000/".len();
    while length(&fixture.config.cache) + path.len() + "-journal".len() < 260 {
        fixture.config.cache.push("folder");
    }
    fixture.write(path, &database(b"rows"));
    fixture.read();
    named(&fixture);
}

#[test]
fn a_file_that_changes_during_its_copy_is_copied_again() {
    let fixture = Fixture::new();
    // Larger than one read, so the copy is still open when the file changes.
    let text = |letter: u8, size: usize| vec![letter; 600_000 + size];
    let path = ".cline/data/sessions/one.json";
    let log = ".copilot/otel/one.jsonl";
    let mut home = Home::new(fixture.home());
    let holds = |home: &Home, path: &str| {
        let bytes = fs::read(home.current.as_ref()?.path().join(path)).ok()?;
        Some((bytes[0], *bytes.last()?, bytes.len()))
    };
    // Whether a copy that starts with this letter was begun.
    let begun = |path: &str, letter: u8| {
        let staging = fixture.config.cache.join(STAGING);
        let folders = staging.read_dir().into_iter().flatten().flatten();
        let mut files = folders.filter_map(|folder| fs::File::open(folder.path().join(path)).ok());
        files.any(|file| {
            std::io::Read::bytes(file)
                .next()
                .is_some_and(|byte| byte.unwrap() == letter)
        })
    };
    fixture.write(path, &text(b'a', 0));
    fixture.write(log, &text(b'a', 0));
    let change = || {
        if begun(path, b'a') {
            fixture.write(path, &text(b'b', 1));
        }
    };
    assert!(fixture.copy(&mut home, &LIMITS, &change));
    assert_eq!(holds(&home, path), Some((b'b', b'b', 600_001)));

    // A file that never settles keeps its last good copy.
    fixture.write(path, &text(b'c', 5));
    let size = Cell::new(5);
    let change = || {
        if begun(path, b'c') {
            size.set(size.get() + 1);
            fixture.write(path, &text(b'c', size.get()));
        }
    };
    assert!(fixture.copy(&mut home, &LIMITS, &change));
    assert!(size.get() > 7);
    assert_eq!(holds(&home, path), Some((b'b', b'b', 600_001)));
    assert!(home.unread.is_empty());

    // Lines added to a log don't matter, and the next pass reads them.
    fixture.write(log, &text(b'd', 5));
    let grow = || {
        if begun(log, b'd') {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(fixture.home().join(log))
                .unwrap();
            std::io::Write::write_all(&mut file, b"d").unwrap();
        }
    };
    assert!(fixture.copy(&mut home, &LIMITS, &grow));
    assert_eq!(holds(&home, log), Some((b'd', b'd', 600_005)));
}

#[test]
fn a_copy_whose_original_goes_away_is_not_left_behind() {
    let fixture = Fixture::new();
    let path = ".cline/data/sessions/one.json";
    fixture.write(".zcode/cli/db/db.sqlite", &database(b"rows"));
    let staging = fixture.config.cache.join(STAGING);
    let copies = || -> Vec<_> {
        let folders = staging.read_dir().into_iter().flatten().flatten();
        folders
            .map(|folder| folder.path().join(path))
            .filter(|copy| copy.exists())
            .collect()
    };
    // Something else can also have the copy open, such as a virus scanner.
    for held in [false, true] {
        let mut home = Home::new(fixture.home());
        let source = fixture.write(path, b"{}");
        let open = std::cell::RefCell::new(None);
        let delete = || {
            if let [copy] = &copies()[..]
                && source.exists()
            {
                fs::remove_file(&source).unwrap();
                let file = fs::OpenOptions::new().read(true).share_mode(3).open(copy);
                open.replace(held.then(|| file.unwrap()));
            }
        };
        assert!(fixture.copy(&mut home, &LIMITS, &delete));
        assert!(!source.exists());
        let current = home.current.as_ref().unwrap();
        assert!(!current.path().join(path).exists());
        drop(open);

        // The same folder can copy the file later.
        fixture.write(path, b"{\"new\":1}");
        assert!(fixture.copy(&mut home, &LIMITS, &|| ()));
        assert!(home.unread.is_empty());
        let copy = home.current.as_ref().unwrap().path().join(path);
        assert_eq!(fs::read(copy).unwrap(), b"{\"new\":1}");
    }
}

#[test]
fn a_folder_that_cannot_be_listed_keeps_its_last_good_copies() {
    let fixture = Fixture::new();
    let database = database(b"rows");
    let kept = [
        (
            Tool::Hermes,
            ".hermes/profiles/work/state.db",
            ".hermes/profiles",
        ),
        (
            Tool::OpenClaw,
            ".openclaw/agents/one/sessions/a.jsonl",
            ".openclaw/agents/one",
        ),
        (
            Tool::Amp,
            ".config/tokscale/amp-cache/threads/one.json",
            ".config/tokscale/amp-cache/threads",
        ),
        (Tool::Kilo, ".local/share/kilo/kilo.db", ".."),
    ];
    let target = |path: &str| {
        let amp = "AppData/Roaming/tokscale/amp-cache";
        path.replace(".config/tokscale/amp-cache", amp)
    };
    for (_, path, _) in kept {
        fixture.write(path, &database);
    }
    fixture.write(".zcode/cli/db/db.sqlite", &database);
    fixture.read();
    for (tool, path, folder) in kept {
        // A folder that something opened for itself can't be listed.
        let folder = fixture.home().join(folder);
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(0x0200_0000)
            .open(&folder)
            .unwrap();
        assert!(fs::read_dir(&folder).is_err());
        fixture.write(".zcode/cli/db/db.sqlite", &database);
        let roots = fixture.refresh();
        assert_eq!(copied(&roots, &target(path)).unwrap(), database, "{path}");
        // The home itself can still be read when the folder above it can't.
        let named = (folder != fixture.home().join("..")).then(|| {
            let tool = tool.name();
            format!("Could not copy every file from WSL, so totals may be low: {tool}.")
        });
        assert_eq!(fixture.config.wsl_sources.notice(), named);
        drop(locked);
        fixture.refresh();
        assert_eq!(fixture.config.wsl_sources.notice(), None);
    }
    // A folder that is gone takes its files with it.
    fs::remove_dir_all(fixture.home().join(".openclaw")).unwrap();
    let roots = fixture.refresh();
    assert!(copied(&roots, kept[1].1).is_none() && copied(&roots, kept[0].1).is_some());
}

#[test]
fn a_database_near_the_path_limit_still_opens() {
    let fixture = Fixture::new();
    let path = ".local/share/kilo/kilo.db";
    let source = Sqlite::wal(&fixture.home().join(path));
    source.run("CREATE TABLE t (id INTEGER PRIMARY KEY); INSERT INTO t VALUES (1)");
    let mut cache = fixture.config.cache.clone();
    let rest = "/wsl-staging/h00000000/".len() + path.len() + "-journal".len();
    let room = 259 - rest - cache.as_os_str().len() - 1;
    cache.push("x".repeat(room));
    let mut home = Home::new(fixture.home());
    let guard = Guard::new(&|| false, &|| Ok(true), Instant::now());
    home.refresh(&cache, &LIMITS, &guard).unwrap();
    let copy = home.current.as_ref().unwrap().path().join(path);
    assert_eq!(copy.as_os_str().len(), 251);
    assert_eq!(Sqlite::read(&copy).rows(), ["1"]);
}

#[test]
fn a_name_that_windows_cannot_hold_is_reported() {
    let fixture = Fixture::new();
    fixture.write(".zcode/projects/p/one.jsonl", b"{}\n");
    let folder = fixture.home().join(".zcode/projects");
    let odd = PathBuf::from(format!(r"\\?\{}\odd.", folder.display()).replace('/', r"\"));
    fs::create_dir(&odd).unwrap();
    let roots = fixture.read();
    assert!(copied(&roots, ".zcode/projects/p/one.jsonl").is_some());
    let notice = fixture.config.wsl_sources.notice().unwrap();
    assert!(notice.ends_with(&format!(": {}.", Tool::Zcode.name())));
    fs::remove_dir(odd).unwrap();
}

fn junction(link: &Path, target: &Path) {
    // `mklink` takes a forward slash for an option.
    let native = |path: &Path| path.components().collect::<PathBuf>();
    let made = Command::new(std::env::var_os("ComSpec").unwrap())
        .args(["/d", "/c", "mklink", "/J"])
        .args([native(link), native(target)])
        .output()
        .unwrap();
    assert!(made.status.success() && link.is_dir());
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn DeviceIoControl(
        file: *mut c_void,
        code: u32,
        input: *const c_void,
        input_size: u32,
        output: *mut c_void,
        output_size: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> c_int;
}

/// Makes `path` look like a Linux named pipe, which would block its reader.
fn named_pipe(path: &Path) {
    use std::os::windows::io::AsRawHandle;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00a4;
    const LX_FIFO: u32 = 0x8000_0024;
    let file = fs::File::create(path).unwrap();
    let data = [LX_FIFO, 0];
    let mut returned = 0;
    let set = unsafe {
        DeviceIoControl(
            file.as_raw_handle().cast(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            8,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    };
    assert_ne!(set, 0, "{}", std::io::Error::last_os_error());
}

#[test]
fn links_are_not_followed() {
    let fixture = Fixture::new();
    let outside = fixture.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.jsonl"), b"{}\n").unwrap();
    fixture.write(".zcode/projects/p/one.jsonl", b"{}\n");
    let link = fixture.home().join(".zcode/projects/link");
    junction(&link, &outside);
    let pipe = fixture.home().join(".zcode/projects/p/pipe.jsonl");
    named_pipe(&pipe);
    assert!(fs::symlink_metadata(&pipe).unwrap().is_file());
    let roots = fixture.read();
    assert!(copied(&roots, ".zcode/projects/p/one.jsonl").is_some());
    assert!(copied(&roots, ".zcode/projects/link/secret.jsonl").is_none());
    let copy = roots.copies[0].snapshot.path();
    assert_eq!(
        copy.join(".zcode/projects/p").read_dir().unwrap().count(),
        1
    );
    assert_eq!(fixture.config.wsl_sources.notice(), None);
    fs::remove_dir(link).unwrap();

    // Copies never go through a link either.
    let fixture = Fixture::new();
    fixture.write(".zcode/projects/p/one.jsonl", b"{}\n");
    let outside = fixture.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir_all(&fixture.config.cache).unwrap();
    let staging = fixture.config.cache.join(STAGING);
    junction(&staging, &outside);
    assert_eq!(fixture.read().copies.len(), 0);
    assert_eq!(outside.read_dir().unwrap().count(), 0);
    fs::remove_dir(staging).unwrap();
}

#[test]
fn leftovers_below_a_relocated_profile_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    let copy = real.join("cache/wsl-staging/h00000000");
    fs::create_dir_all(&copy).unwrap();
    fs::write(copy.join(".token-monitor-copy"), b"").unwrap();
    fs::write(copy.join("kilo.db"), b"rows").unwrap();
    let link = root.path().join("link");
    junction(&link, &real);
    clean_leftovers(&link.join("cache"));
    assert!(!copy.exists());
    fs::remove_dir(link).unwrap();
}

#[test]
fn many_databases_are_checked_one_by_one_but_wsl_is_asked_rarely() {
    const COUNT: usize = 300;
    let fixture = Fixture::new();
    for index in 0..COUNT {
        fixture.write(
            &format!(".gemini/antigravity/conversations/{index}.db"),
            &database(b"rows"),
        );
    }
    let sources = &fixture.config.wsl_sources;
    let listings = || {
        sources
            .listings
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    };
    listings();
    let start = Instant::now();
    fixture.read();
    // One listing, one check of the home and one before the scan, then one each second.
    let first = listings();
    assert!(first <= 3 + start.elapsed().as_secs() as usize);
    let start = Instant::now();
    fixture.refresh();
    let unchanged = listings();
    assert!(unchanged <= 3 + start.elapsed().as_secs() as usize);

    // With a check before each file, every step must stop with the distribution.
    let run = |home: &mut Home, stop: usize| {
        let calls = Cell::new(0);
        let running = || {
            calls.set(calls.get() + 1);
            Ok(calls.get() != stop)
        };
        let mut guard = Guard::new(&|| false, &running, Instant::now());
        guard.interval = Duration::ZERO;
        let result = home.refresh(&fixture.config.cache, &LIMITS, &guard);
        (result, calls.get())
    };
    let mut home = Home::new(fixture.home());
    let (result, first) = run(&mut home, 0);
    assert!(result.is_ok());
    let (_, unchanged) = run(&mut home, 0);
    // Each database is listed, measured and read, and a new one is copied after two checks.
    assert!(unchanged >= 3 * COUNT, "{unchanged}");
    assert!(first >= unchanged + 2 * COUNT, "{first} {unchanged}");
    for stop in (1..first).step_by(COUNT / 3) {
        let mut home = Home::new(fixture.home());
        assert_eq!(run(&mut home, stop), (Err(Halted::Stopped), stop));
        assert!(home.current.is_none());
    }
    let cancelled = Cell::new(0);
    let cancel = || {
        cancelled.set(cancelled.get() + 1);
        cancelled.get() == 2 * COUNT
    };
    let guard = Guard::new(&cancel, &|| Ok(true), Instant::now());
    let mut home = Home::new(fixture.home());
    let result = home.refresh(&fixture.config.cache, &LIMITS, &guard);
    assert_eq!(result, Err(Halted::Cancelled));
    assert_eq!(cancelled.get(), 2 * COUNT);
}

#[test]
fn a_reused_copy_keeps_its_wal() {
    let fixture = Fixture::new();
    let path = ".local/share/kilo/kilo.db";
    let source = Sqlite::wal(&fixture.home().join(path));
    source.run("CREATE TABLE t (id INTEGER PRIMARY KEY); INSERT INTO t VALUES (7)");
    let other = ".local/share/zed/threads/threads.db";
    fixture.write(other, &database(b"one"));
    let first = fixture.read();
    fixture.write(other, &database(b"two"));
    let second = fixture.refresh();
    let (first, second) = (&first.copies[0].snapshot, &second.copies[0].snapshot);
    assert_ne!(first.path(), second.path());
    assert_eq!(Sqlite::read(&second.path().join(path)).rows(), ["7"]);
}

const CLAUDE_MESSAGE: &str = r#"INSERT INTO session_message VALUES
    ('m', 'o', 'assistant', '{"modelID":"m","time":{"created":1},
    "tokens":{"input":9,"output":0,"cache":{"read":0,"write":0}},
    "content":[{"native":{"sessionID":"one"}}]}')"#;

fn opencode(fixture: &Fixture) -> Sqlite {
    opencode_database(&fixture.home().join(".local/share/opencode/opencode.db"))
}

fn opencode_database(path: &Path) -> Sqlite {
    let source = Sqlite::wal(path);
    source.run(
        "CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, data TEXT);
         CREATE INDEX session_message_session_type_seq_idx ON session_message (session_id, type)",
    );
    source
}

#[test]
fn sessions_that_opencode_ran_through_claude_code_count_once() {
    let fixture = Fixture::new();
    let source = opencode(&fixture);
    fixture.write(".claude/projects/p/one.jsonl", &[b' '; 3000]);
    let projects = (Tool::Claude, fixture.home().join(".claude/projects"));

    // Nothing is claimed, so Claude Code's logs are read in place. The scanner ignores a
    // message without a model.
    source.run(&CLAUDE_MESSAGE.replace("modelID", "other"));
    let roots = fixture.read();
    assert_eq!(roots.in_place, std::slice::from_ref(&projects));
    assert_eq!(
        roots.copies[0].snapshot.clients(&fixture.config),
        "opencode"
    );
    assert!(fixture.config.wsl_sources.claims().is_empty());

    source.run(CLAUDE_MESSAGE);
    // The scanner drops the repeats when it reads both in one scan.
    let roots = fixture.refresh();
    assert_eq!(roots.in_place, []);
    assert_eq!(roots.titles, [projects]);
    assert_eq!(
        roots.copies[0].snapshot.clients(&fixture.config),
        "opencode,claude"
    );
    let mut claude_only = fixture.config.clone();
    claude_only.untracked.insert(Tool::OpenCode);
    assert_eq!(roots.copies[0].snapshot.clients(&claude_only), "claude");
    let claims = fixture.config.wsl_sources.claims();
    assert_eq!(claims.len(), 1);
    assert!(claims[0].by_opencode);
    assert_eq!(
        (&*claims[0].session.claude, &*claims[0].session.opencode),
        ("one", "o")
    );

    // Without room for both, only Claude Code's own logs are read.
    let mut home = Home::new(fixture.home());
    let database = fixture.home().join(".local/share/opencode/opencode.db");
    let wal = fs::metadata(database.with_extension("db-wal")).unwrap();
    let limits = Limits {
        bytes: fs::metadata(&database).unwrap().len() + wal.len() + 100,
        entries: 1000,
    };
    assert!(fixture.copy(&mut home, &limits, &|| ()));
    assert!(home.current.is_none());
    assert_eq!(home.left_out, ["OpenCode"]);
    assert_eq!(home.claude_sessions().count(), 1);
}

#[test]
fn an_active_opencode_database_is_copied_once_for_each_refresh() {
    let fixture = Fixture::new();
    let source = opencode(&fixture);
    source.run(CLAUDE_MESSAGE);
    fixture.write(".claude/projects/p/one.jsonl", b"{}\n");
    let mut home = Home::new(fixture.home());
    let next = Cell::new(0);
    // Every step adds a session, so a second copy would hold more than the answer.
    assert!(fixture.copy(&mut home, &LIMITS, &|| {
        next.set(next.get() + 1);
        source.run(&CLAUDE_MESSAGE.replace("one", &format!("s{}", next.get())));
    }));
    let copy = home.current.as_ref().unwrap();
    assert!(copy.tools.contains(&Tool::Claude));
    let copied = Sqlite::read(&copy.path().join(".local/share/opencode/opencode.db"));
    let rows = copied.run("SELECT count(*) FROM session_message");
    assert_eq!(rows, [home.claude_sessions().count().to_string()]);
}

#[test]
fn saved_history_counts_a_session_once_when_the_other_tool_takes_it_over() {
    let mut fixture = Fixture::new();
    let source = opencode(&fixture);
    fixture.write(".claude/projects/p/one.jsonl", b"{}\n");
    let calendar = Calendar::read().unwrap();
    let mut store = Store::new(&fixture.config.state_root(), "fixture", &calendar.zone);
    let yesterday = calendar.day.pred_opt().unwrap();
    // Each pass saves today and yesterday, as the collector does.
    let mut scan = |fixture: &Fixture| {
        fixture.config.wsl_sources.invalidate();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(&fixture.config, &calendar, &stop, false, false).unwrap();
        store.claim(fixture.config.wsl_sources.claims());
        store.record(&today.snapshot).unwrap();
        let mut earlier = today.snapshot;
        earlier.day = yesterday;
        store.record(&earlier).unwrap();
        // Read the files again, not what this store remembers.
        let mut saved = Store::new(&fixture.config.state_root(), "fixture", &calendar.zone);
        let days = saved.history(calendar.day).days;
        assert_eq!(days.len(), 2);
        days.iter()
            .map(|day| day.tokens.iter().sum::<u64>())
            .collect::<Vec<_>>()
    };
    let other = row("claude", "own", 5);
    let claude = report(&[row("claude", "one", 100), other.clone()]);
    fixture.scanner(&claude, &report(&[]));
    assert_eq!(scan(&fixture), [105, 105]);

    // The next copy shows that OpenCode ran it, with a newer total.
    source.run(CLAUDE_MESSAGE);
    let taken = report(&[row("opencode", "o", 120), other.clone()]);
    fixture.scanner(&report(&[]), &taken);
    assert_eq!(scan(&fixture), [125, 125]);
    assert_eq!(scan(&fixture), [125, 125]);

    // OpenCode's database is gone, so Claude Code's own logs count again.
    drop(source);
    let folder = fixture.home().join(".local/share/opencode");
    fs::remove_dir_all(folder).unwrap();
    fixture.scanner(&claude, &report(&[]));
    assert_eq!(scan(&fixture), [105, 105]);
}

#[test]
fn the_collector_corrects_saved_history() {
    let mut fixture = Fixture::new();
    let source = opencode(&fixture);
    fixture.write(".claude/projects/p/one.jsonl", b"{}\n");
    let calendar = Calendar::read().unwrap();
    let claude = report(&[row("claude", "one", 100)]);
    fixture.scanner(&claude, &report(&[]));
    let collector = Collector::start(fixture.config.clone(), false, || ());
    let wait = |expected: u64| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let key = fixture.config.source_key();
            let mut store = Store::new(&fixture.config.state_root(), &key, &calendar.zone);
            let days = store.history(calendar.day).days;
            let total: u64 = days.iter().flat_map(|day| day.tokens.iter()).sum();
            if total == expected {
                return;
            }
            assert!(Instant::now() < end, "{total} instead of {expected}");
            thread::sleep(Duration::from_millis(50));
        }
    };
    wait(100);
    source.run(CLAUDE_MESSAGE);
    let folder = fixture.root.path();
    fs::write(folder.join("main.json"), report(&[]).to_string()).unwrap();
    fixture.copied_report(&report(&[row("opencode", "o", 120)]).to_string());
    collector.refresh();
    wait(120);
}

/// Records days as the collector does and reads them back from their files.
struct Saved {
    root: tempfile::TempDir,
    zone: String,
    today: chrono::NaiveDate,
}

impl Saved {
    fn new() -> Self {
        let calendar = Calendar::read().unwrap();
        Self {
            root: tempfile::tempdir().unwrap(),
            zone: calendar.zone,
            today: calendar.day,
        }
    }

    fn store(&self) -> Store {
        Store::new(self.root.path(), "fixture", &self.zone)
    }

    fn snapshot(&self, age: u64, rows: &[Value]) -> crate::usage::Snapshot {
        let day = self.today - chrono::Days::new(age);
        let bytes = report(rows).to_string();
        crate::usage::read_usage(serde_json::from_str(&bytes).unwrap(), day, None, None).unwrap()
    }

    fn totals(&self) -> Vec<u64> {
        let days = self.store().history(self.today).days;
        days.iter().map(|day| day.tokens.iter().sum()).collect()
    }
}

fn claim(by_opencode: bool) -> Vec<Claim> {
    vec![Claim {
        session: ClaudeSession {
            claude: "one".into(),
            opencode: "o".into(),
        },
        by_opencode,
    }]
}

#[test]
fn a_session_continued_in_the_other_tool_keeps_its_earlier_days() {
    for (first, second, by_opencode) in [
        (("claude", "one"), ("opencode", "o"), true),
        (("opencode", "o"), ("claude", "one"), false),
    ] {
        let saved = Saved::new();
        let (first, second) = (
            |tokens| row(first.0, first.1, tokens),
            |tokens| row(second.0, second.1, tokens),
        );
        let mut store = saved.store();
        for age in [2, 1, 0] {
            store.record(&saved.snapshot(age, &[first(100)])).unwrap();
        }
        // Only the last two days have usage in the other tool, and one of them has no tokens.
        store.claim(claim(by_opencode));
        store.record(&saved.snapshot(2, &[])).unwrap();
        store.record(&saved.snapshot(1, &[second(0)])).unwrap();
        store.record(&saved.snapshot(0, &[second(120)])).unwrap();
        assert_eq!(saved.totals(), [100, 100, 120]);
    }
}

#[test]
fn an_empty_scan_drops_a_claimed_session_only_beside_its_saved_replacement() {
    for by_opencode in [true, false] {
        let saved = Saved::new();
        let (claude, opencode) = (row("claude", "one", 100), row("opencode", "o", 120));
        let mut store = saved.store();
        // Usage without a session must survive too.
        let mut alone = saved.snapshot(2, std::slice::from_ref(&claude));
        alone.tools.get_mut(&Tool::Claude).unwrap().input += 7;
        store.record(&alone).unwrap();
        let alone = saved.snapshot(1, std::slice::from_ref(&opencode));
        store.record(&alone).unwrap();
        store
            .record(&saved.snapshot(0, &[claude, opencode]))
            .unwrap();
        assert_eq!(saved.totals(), [107, 120, 220]);
        store.claim(claim(by_opencode));
        for age in [2, 1, 0] {
            store.settle(&saved.snapshot(age, &[])).unwrap();
        }
        let left = if by_opencode { 120 } else { 100 };
        assert_eq!(saved.totals(), [107, 120, left]);
    }
}

#[test]
fn a_claim_keeps_every_row_the_scan_still_counts() {
    let saved = Saved::new();
    let both = [row("opencode", "o", 7), row("claude", "one", 3)];
    let mut store = saved.store();
    for by_opencode in [true, false] {
        store.claim(claim(by_opencode));
        store.record(&saved.snapshot(0, &both)).unwrap();
        assert_eq!(saved.totals(), [10]);
    }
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
        let today = scan_today(&fixture.config, &calendar, &stop, false, false).unwrap();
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
fn kept_usage_stands_for_a_stopped_distribution_and_never_counts_twice() {
    let mut fixture = Fixture::new();
    fixture.write(".local/share/kilo/kilo.db", &database(b"rows"));
    let calendar = Calendar::read().unwrap();
    // One answer for every kind of report that is asked for.
    let answer = |client: &str, session: &str, tokens| {
        let mut answer = report(&[row(client, session, tokens)]);
        let rows = answer.clone();
        let mut graph = row(client, session, tokens);
        graph["modelId"] = "gpt-5.4".into();
        graph["tokens"] = json!({"input": tokens, "output": 0, "cacheRead": 0, "cacheWrite": 0,
            "reasoning": 0});
        graph["messages"] = 1.into();
        answer["schemaVersion"] = 1.into();
        answer["windows"] = json!({"d0": rows, "all": rows, "today": rows, "month": rows});
        answer["contributions"] = json!([{"date": calendar.day, "clients": [graph]}]);
        answer
    };
    fixture.scanner(&answer("codex", "host", 350), &answer("kilo", "linux", 280));
    let scan = |fixture: &Fixture| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(&fixture.config, &calendar, &stop, false, false).unwrap();
        let life = scan_lifetime(&fixture.config, &calendar, || false).unwrap();
        let all: u128 = life.models.tool_totals().iter().sum();
        (today.snapshot.total, all as u64)
    };
    fixture.config.kept.open(&fixture.config);
    let kept = &fixture.config.kept;
    kept.update(&fixture.config, &calendar.zone, || false, || false, None)
        .unwrap();
    assert_eq!(scan(&fixture), (630, 630));
    fixture.run(&[]);
    assert_eq!(scan(&fixture), (630, 630));
    // The app can also start while the distribution is stopped or gone.
    fixture.config.kept = Default::default();
    fixture.config.kept.open(&fixture.config);
    assert_eq!(scan(&fixture), (630, 630));
    fixture.run(&["Sample"]);
    assert_eq!(scan(&fixture), (630, 630));
    // A home that can't be read counts with what was saved of it too.
    fixture.write(".local/share/kilo/kilo.db", &database(b"more rows"));
    fixture.copied_report("failed");
    fixture.config.kept = Default::default();
    fixture.config.kept.open(&fixture.config);
    fixture.config.wsl_sources = Default::default();
    fixture.run(&["Sample"]);
    assert_eq!(scan(&fixture), (630, 630));
    // When it was used in the meantime, only the new count is left.
    fixture.copied_report(&answer("kilo", "linux", 300).to_string());
    fixture.config.wsl_sources.invalidate();
    assert_eq!(scan(&fixture), (650, 650));
}

#[test]
fn a_slow_home_does_not_hold_up_windows_or_other_homes() {
    let mut fixture = Fixture::new();
    fixture.write(".codex/sessions/a.jsonl", b"{}");
    let other = fixture.mount("Other").join("root/.codex/sessions");
    fs::create_dir_all(&other).unwrap();
    fixture.run(&["Sample", "Other"]);
    let folder = fixture.root.path().to_owned();
    let write = |name: &str, session: &str, tokens| {
        let report = report(&[row("codex", session, tokens)]).to_string();
        fs::write(folder.join(name), report).unwrap();
    };
    write("main.json", "windows", 350);
    write("person.json", "slow", 280);
    write("root.json", "fast", 5);
    // Whatever reads the slow home hangs until this file is there.
    fixture.config.scanner = folder.join("scanner.cmd");
    let script = [
        "@echo off",
        "echo %*>>\"%~dp0calls.txt\"",
        "set report=main",
        "echo %* | %SystemRoot%\\System32\\findstr.exe /c:\"--home\" >nul && set report=root",
        "echo %* | %SystemRoot%\\System32\\findstr.exe /c:\"person\" >nul && set report=person",
        "set slow=",
        "echo %TOKSCALE_EXTRA_DIRS% | %SystemRoot%\\System32\\findstr.exe /c:\"person\" >nul && set slow=1",
        "if %report%==person set slow=1",
        "if exist \"%~dp0fast\" set slow=",
        "if defined slow %SystemRoot%\\System32\\ping.exe -n 60 127.0.0.1 >nul",
        "type \"%~dp0%report%.json\"",
    ];
    fs::write(&fixture.config.scanner, script.join("\r\n")).unwrap();
    let calls = || {
        fs::read_to_string(folder.join("calls.txt"))
            .unwrap()
            .lines()
            .count()
    };
    let calendar = Calendar::read().unwrap();
    let scan = |cold_start| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(&fixture.config, &calendar, &stop, false, cold_start).unwrap();
        today.snapshot.total
    };
    let sources = &fixture.config.wsl_sources;
    *sources.time_limit.lock().unwrap() = Some(Duration::from_secs(6));
    assert_eq!(scan(true), 355);
    assert_eq!(calls(), 4);
    assert_eq!(
        sources.notice().unwrap(),
        "Could not read some WSL usage, so totals may be low."
    );
    // Its logs are read once for each pass, and a home that failed waits for the next one.
    assert_eq!((scan(false), calls()), (355, 5));
    *sources.time_limit.lock().unwrap() = None;
    fs::write(folder.join("fast"), b"").unwrap();
    sources.invalidate();
    assert_eq!((scan(false), calls()), (635, 8));
    assert_eq!(sources.notice(), None);
    assert_eq!((scan(false), calls()), (635, 9));
    // Other distributions are tried together with Windows again.
    write("main.json", "windows", 630);
    fixture.run(&["Sample"]);
    assert_eq!((scan(false), calls()), (630, 10));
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
        let today = scan_today(&fixture.config, &calendar, &stop, false, false).unwrap();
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

    // One failed request must not leave the message after another one worked.
    fixture.write(path, &database(b"more rows"));
    fixture.config.wsl_sources.invalidate();
    fixture.copied_report("failed");
    let range = |fixture: &Fixture, first: &str| {
        let dates = ["--since", first];
        run_report(
            &fixture.config,
            &calendar.zone,
            "client,model",
            dates,
            || false,
        )
        .unwrap();
    };
    range(&fixture, "2026-01-01");
    assert!(notice(&fixture).is_some());
    fixture.copied_report(&copied(40).to_string());
    for home in &fixture.config.wsl_sources.lock().homes {
        home.reports.end_wait();
    }
    range(&fixture, "2026-02-01");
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
fn a_bad_row_never_takes_the_good_one_of_the_other_report_with_it() {
    let mut fixture = Fixture::new();
    fixture.write(".local/share/kilo/kilo.db", &database(b"rows"));
    let bad = |client: &str, session: &str| {
        let mut row = row(client, session, 5);
        row["cost"] = json!(-9);
        row
    };
    fixture.scanner(
        &report(&[row("codex", "host", 100), bad("kilo", "linux")]),
        &report(&[row("kilo", "linux", 40), bad("codex", "host")]),
    );
    let stop = std::sync::atomic::AtomicBool::new(false);
    let calendar = Calendar::read().unwrap();
    let today = scan_today(&fixture.config, &calendar, &stop, false, false).unwrap();
    assert_eq!(today.snapshot.total, 140);
    let named = [Some(Tool::Codex), Some(Tool::Kilo)].into();
    assert_eq!(fixture.config.left_out.tools(), named);
}

#[test]
fn copied_sessions_and_workspaces_are_added_even_when_the_main_report_leaves_them_out() {
    let workspace = |key: &str, path: &str| json!({"workspaceKey": key, "path": path});
    let copied = json!({
        "sessions": [{"client": "opencode", "sessionId": "linux"}],
        "workspaces": [workspace("shared", "/home/me/other"), workspace("app", "/home/me/app")],
    });
    let mut main = json!({"entries": []});
    merge::merge(&mut main, copied.clone());
    assert_eq!(main["sessions"], copied["sessions"]);
    assert_eq!(main["workspaces"], copied["workspaces"]);

    // The main report's own folder wins.
    let host = workspace("shared", "C:/work/shared");
    let mut main = json!({"entries": [], "workspaces": [host]});
    merge::merge(&mut main, copied);
    assert_eq!(
        main["workspaces"],
        json!([host, workspace("app", "/home/me/app")])
    );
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
    let listed: Vec<_> = found
        .distributions
        .iter()
        .map(|distribution| (distribution.name.as_str(), distribution.running))
        .collect();
    assert_eq!(listed, [("Sample", true), ("Stopped", false)]);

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

#[test]
fn a_failed_detection_leaves_the_collector_alone() {
    let mut fixture = Fixture::new();
    fixture.write(".local/share/kilo/kilo.db", &database(b"rows"));
    let copied = report(&[row("kilo", "linux", 40)]);
    fixture.scanner(&report(&[row("codex", "host", 100)]), &copied);
    fixture.read();
    fixture.copied_report("failed");
    let names = vec!["Sample".to_owned()];
    detection::describe(&fixture.config, names, &|| false).unwrap();
    assert_eq!(fixture.config.wsl_sources.notice(), None);
    // The collector doesn't have to wait either.
    fixture.copied_report(&copied.to_string());
    let calendar = Calendar::read().unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let today = scan_today(&fixture.config, &calendar, &stop, false, false).unwrap();
    assert_eq!(today.snapshot.total, 140);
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

#[test]
fn a_session_claimed_on_this_computer_is_looked_up_once() {
    use crate::usage::opencode_claims::OpenCodeClaims;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("opencode.db");
    let source = opencode_database(&path);
    source.run(CLAUDE_MESSAGE);
    source.run(
        &CLAUDE_MESSAGE
            .replace("'o'", "'other'")
            .replace("one", "two"),
    );
    let claude = [row("claude", "one", 100), row("claude", "two", 30)];
    let opencode = [row("opencode", "o", 120)];
    let record = |claims: OpenCodeClaims, between: &dyn Fn()| {
        let saved = Saved::new();
        let mut store = saved.store();
        store.opencode = claims;
        for age in [2, 1, 0] {
            store.record(&saved.snapshot(age, &claude)).unwrap();
        }
        store.record(&saved.snapshot(2, &[])).unwrap();
        store.record(&saved.snapshot(1, &opencode)).unwrap();
        between();
        store.record(&saved.snapshot(0, &opencode)).unwrap();
        saved.totals()
    };
    let claims = |list: &str| OpenCodeClaims::fixture(path.clone(), list);
    // The scanner has not left out "one", so its row went missing for another reason.
    assert_eq!(record(claims("two"), &|| ()), [130, 250, 250]);
    // "two" ran in another OpenCode session, which has no usage on these days.
    assert_eq!(record(claims("one two"), &|| ()), [130, 150, 150]);
    // Its distribution stopped after the scan, and is asked again once it runs.
    let mut stopped = claims("one");
    let without = RunningDistributions::without(folder.path());
    assert!(stopped.find_in(&["one"], &["o"], &without).is_empty());
    assert_eq!(stopped.find(&["one"], &["o"]).len(), 1);
    // The second day uses the first answer.
    let empty = || {
        source.run("DELETE FROM session_message");
    };
    assert_eq!(record(claims("one two"), &empty), [130, 150, 150]);
    // Without an index, a lookup would read the whole database.
    source.run(CLAUDE_MESSAGE);
    source.run("DROP INDEX session_message_session_type_seq_idx");
    assert_eq!(record(claims("one two"), &|| ()), [130, 250, 250]);
}

fn isolated(name: &str) -> PathBuf {
    let path = |name: &str| PathBuf::from(std::env::var_os(name).expect(name));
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
    path(name)
}

/// A Windows home, where the scanner reads both tools in place.
#[test]
#[ignore = "needs the pinned scanner and an empty environment"]
fn a_windows_session_counts_once_after_opencode_claims_it() {
    let mut fixture = Fixture::new();
    fixture.config.scan_wsl = false;
    fixture.config.scanner = isolated("TOKEN_MONITOR_TEST_SCANNER");
    // The scanner can't save its list of claimed sessions at the end of a long path.
    fixture.config.cache = isolated("TOKSCALE_CONFIG_DIR").join("c");
    let write = |path: PathBuf, text: String| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    fs::create_dir_all(&fixture.config.cache).unwrap();
    let now = chrono::Utc::now();
    let reply = |session: &str, tokens: u64| {
        json!({"type": "assistant", "sessionId": session, "timestamp": now.to_rfc3339(),
            "requestId": session, "message": {"id": session, "role": "assistant",
            "model": "claude-sonnet-4-5", "usage": {"input_tokens": tokens, "output_tokens": 0}}})
        .to_string()
    };
    for (session, tokens) in [("one", 100), ("own", 5)] {
        let path = format!("projects/work/{session}.jsonl");
        write(
            fixture.config.claude_home.join(path),
            reply(session, tokens),
        );
    }
    let data = isolated("XDG_DATA_HOME");
    let source = opencode_database(&data.join("opencode/opencode.db"));
    let saved = Saved::new();
    let calendar = Calendar::read().unwrap();
    let mut store = saved.store();
    let mut scan = || {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(&fixture.config, &calendar, &stop, false, false).unwrap();
        crate::usage::claim_sessions(&fixture.config, &mut store);
        store.record(&today.snapshot).unwrap();
        (today.snapshot.total, saved.totals())
    };
    assert_eq!(scan(), (105, vec![105]));
    source.run(
        &CLAUDE_MESSAGE
            .replace(
                "\"created\":1",
                &format!("\"created\":{}", now.timestamp_millis()),
            )
            .replace("\"input\":9", "\"input\":120"),
    );
    assert_eq!(scan(), (125, vec![125]));
}

/// What a Hub gets tells the same about each day as the history of this computer.
#[test]
#[ignore = "needs the pinned scanner and an empty environment"]
fn the_shared_days_are_the_history_with_prices_and_projects() {
    use crate::usage::{
        ProjectReader, ProjectRoots, TitleCache, agent_sources, scan_history, scan_shared_history,
    };
    let mut fixture = Fixture::new();
    fixture.config.scan_wsl = false;
    fixture.config.scanner = isolated("TOKEN_MONITOR_TEST_SCANNER");
    fixture.config.cache = isolated("TOKSCALE_CONFIG_DIR").join("c");
    fs::create_dir_all(&fixture.config.cache).unwrap();
    let folder = fixture.root.path().join("private-parent/Shop");
    fs::create_dir_all(&folder).unwrap();
    let calendar = Calendar::read().unwrap();
    let now = chrono::Utc::now();
    let logs = fixture.config.claude_home.join("projects/work");
    fs::create_dir_all(&logs).unwrap();
    for (session, days) in [("one", &[0, 1, 40][..]), ("two", &[2])] {
        let rows = days.iter().map(|&back| {
            let id = format!("{session}-{back}");
            json!({"type": "assistant", "sessionId": session, "cwd": folder, "requestId": id,
                "timestamp": (now - chrono::TimeDelta::days(back)).to_rfc3339(),
                "message": {"id": id, "role": "assistant", "model": "claude-sonnet-4-5",
                "usage": {"input_tokens": 100, "output_tokens": 10 + back}}})
            .to_string()
        });
        let rows = rows.collect::<Vec<_>>().join("\n");
        fs::write(logs.join(format!("{session}.jsonl")), rows).unwrap();
    }
    let config = &fixture.config;
    let first = calendar.day - chrono::Days::new(30);
    let earlier = vec![calendar.day - chrono::Days::new(40)];
    let plain = scan_history(config, &calendar, earlier.clone(), first, None, || false).unwrap();
    let mut titles = TitleCache::default();
    let mut roots = ProjectRoots::new(config);
    let reader = ProjectReader {
        agents: &agent_sources::AgentRoots::default(),
        titles: &mut titles,
        roots: &mut roots,
    };
    let shared = scan_shared_history(config, &calendar, earlier, first, Some(reader), || false);
    let shared = shared.unwrap();
    assert_eq!(plain.len(), 31);
    let usage = |days: &[crate::usage::Snapshot]| {
        let days = days.iter().map(|day| {
            let sessions = day.sessions.iter();
            let sessions: Vec<_> = sessions.map(|row| (row.id.clone(), row.total())).collect();
            (day.day, day.total, sessions)
        });
        days.collect::<Vec<_>>()
    };
    assert_eq!(usage(&plain), usage(&shared.days));
    assert_eq!((shared.today.day, shared.today.total), (calendar.day, 110));
    assert_eq!(shared.today.sessions[0].projects.first().unwrap(), "Shop");
    let projects = shared.projects.unwrap();
    assert_eq!(projects.rows["shop"].tokens, 110 + 111 + 150 + 112);
    assert!(!projects.value().to_string().contains("private-parent"));
}

/// A task of ChatGPT that the app recorded, and later the log that Codex keeps of it itself.
#[test]
#[ignore = "needs the pinned scanner and an empty environment"]
fn a_recorded_task_counts_until_codex_logs_it() {
    use crate::usage::codex_work::tests::{TASK, record};
    let mut fixture = Fixture::new();
    let config = &mut fixture.config;
    config.scan_wsl = false;
    config.scanner = isolated("TOKEN_MONITOR_TEST_SCANNER");
    config.cache = isolated("TOKSCALE_CONFIG_DIR").join("c");
    fs::create_dir_all(&config.cache).unwrap();
    let now = chrono::Utc::now();
    let session = record(config, now);
    let saved = Saved::new();
    let calendar = Calendar::read().unwrap();
    let mut store = saved.store();
    let mut scan = |config: &Config| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(config, &calendar, &stop, false, false)
            .unwrap()
            .snapshot;
        crate::usage::claim_sessions(config, &mut store);
        store.record(&today).unwrap();
        let days = store.history(saved.today).days;
        let saved: u64 = days.iter().flat_map(|day| &day.tokens).sum();
        (today, saved)
    };
    let (today, totals) = scan(config);
    assert_eq!((today.total, totals), (34, 34));
    let row = &today.sessions[0];
    assert_eq!((row.tool, &row.id), (Tool::Codex, &session));
    let tokens = &row.models["gpt-generated"];
    assert_eq!((tokens.cache_read, tokens.total()), (10, 34));
    config.codex_work.show = false;
    let (today, totals) = scan(config);
    assert_eq!((today.total, totals), (0, 0));
    config.codex_work.show = true;
    let rows = fs::read_to_string(crate::usage::codex_work::logs(config).join(session + ".jsonl"));
    let day = config.codex_home.join("sessions/2026/12/01");
    fs::create_dir_all(&day).unwrap();
    let own = rows
        .unwrap()
        .replace("\"output_tokens\":10", "\"output_tokens\":50");
    fs::write(
        day.join(format!("rollout-2026-12-01T10-00-00-{TASK}.jsonl")),
        own,
    )
    .unwrap();
    let (today, totals) = scan(config);
    assert_eq!((today.total, totals), (74, 74));
    assert_eq!(today.sessions.len(), 1);
}

/// Tokscale 4.27.1 dates and pairs some sessions differently from 4.24.0.
#[test]
#[ignore = "needs both scanners and an empty environment"]
fn an_archive_of_the_earlier_scanner_counts_each_session_once() {
    let mut fixture = Fixture::new();
    let config = &mut fixture.config;
    config.scan_wsl = false;
    config.cache = isolated("TOKSCALE_CONFIG_DIR").join("c");
    config.amp_exports = config.cache.join("amp-cache/threads");
    fs::create_dir_all(&config.cache).unwrap();
    let calendar = Calendar::read().unwrap();
    let noon = |age: u64| {
        let noon = (calendar.day - chrono::Days::new(age)).and_hms_opt(12, 0, 0);
        let noon = noon.unwrap().and_local_timezone(chrono::Local);
        noon.unwrap().to_utc().to_rfc3339()
    };
    let now = chrono::Utc::now().to_rfc3339();

    let data = isolated("XDG_DATA_HOME");
    let threads = Sqlite::wal(&data.join("zed/threads/threads.db"));
    threads.run(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, summary TEXT, updated_at TEXT, data_type TEXT,
        data BLOB, parent_id TEXT, folder_paths TEXT, folder_paths_order TEXT, created_at TEXT)",
    );
    let zed = |id: &str, provider: &str, created: Option<&str>, updated: &str, tokens: u64| {
        let thread = json!({"version": "0.3.0", "title": id, "messages": [], "imported": false,
            "updated_at": updated, "model": {"provider": provider, "model": "gpt-5.4"},
            "request_token_usage": {"r": {"input_tokens": tokens, "output_tokens": 0}},
            "cumulative_token_usage": {"input_tokens": tokens, "output_tokens": 0}});
        let created = created.map_or("NULL".into(), |time| format!("'{time}'"));
        threads.run(&format!(
            "INSERT OR REPLACE INTO threads VALUES ('{id}', '{id}', '{updated}', 'json',
            CAST('{thread}' AS BLOB), NULL, NULL, NULL, {created})"
        ));
    };
    zed("plain", "zed.dev", Some(&noon(3)), &noon(1), 1_000);
    zed("undated", "zed.dev", None, &noon(2), 150);
    zed("plan", "openai-subscribed", Some(&noon(3)), &noon(1), 100);

    // Amp's own file has no dates for its replies and is newer than the export.
    let amp = |folder: PathBuf, dated: bool, age: u64| {
        let replies = [(3, 100), (1, 40)].map(|(age, tokens)| {
            let mut usage = json!({"model": "claude-sonnet-4-0", "inputTokens": tokens,
                "outputTokens": 5, "cacheReadInputTokens": 0, "cacheCreationInputTokens": 0});
            if dated {
                usage["timestamp"] = noon(age).into();
            }
            json!({"role": "assistant", "messageId": age, "content": [], "usage": usage})
        });
        let created = chrono::DateTime::parse_from_rfc3339(&noon(3)).unwrap();
        let thread = json!({"id": "T-1", "created": created.timestamp_millis(),
            "messages": replies});
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("T-1.json");
        fs::write(&path, thread.to_string()).unwrap();
        let file = fs::File::options().write(true).open(path).unwrap();
        let changed = std::time::SystemTime::now() - Duration::from_secs(age);
        file.set_modified(changed).unwrap();
    };
    amp(config.amp_exports.clone(), true, 600);
    amp(data.join("amp/threads"), false, 60);

    let saved = Saved::new();
    let store = || {
        saved.store().with_sources(crate::history::Sources {
            amp: Some("exports".into()),
            ..Default::default()
        })
    };
    let scan = |config: &Config, store: &mut Store| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let today = scan_today(config, &calendar, &stop, false, false).unwrap();
        store.record(&today.snapshot).unwrap();
        let report = crate::usage::scan_activity(config, &calendar, store, None, || false).unwrap();
        assert_eq!(report.warning, None);
        let days = store.history(calendar.day).days;
        [Tool::Zed, Tool::Amp].map(|tool| {
            let recent = &days[days.len() - 4..];
            [0, 1, 2, 3].map(|day| recent[day].tokens[tool.index()])
        })
    };
    config.scanner = isolated("TOKEN_MONITOR_TEST_EARLIER_SCANNER");
    let earlier = scan(config, &mut store());
    // Both copies of the Amp thread counted.
    assert_eq!(earlier, [[1_100, 150, 0, 0], [255, 0, 45, 0]]);
    // The app that used that scanner didn't mark the days.
    let mut unmarked = 0;
    for (path, (_, bytes)) in tree(saved.root.path()) {
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let older = text.replace(r#","amp_counted_once":true"#, "");
        unmarked += usize::from(older != text);
        fs::write(path, older).unwrap();
    }
    assert_eq!(unmarked, 2);

    config.scanner = isolated("TOKEN_MONITOR_TEST_SCANNER");
    let mut updated = store();
    let first = scan(config, &mut updated);
    assert_eq!(first, [[1_100, 150, 0, 0], [150, 0, 0, 0]]);
    // The next use of a thread without a creation date moves all of it to today. The plan's
    // thread keeps its first day, and only the growth counts today.
    zed("undated", "zed.dev", None, &now, 170);
    zed("plan", "openai-subscribed", Some(&noon(3)), &now, 140);
    let grown = [[1_100, 0, 0, 210], [150, 0, 0, 0]];
    assert_eq!(scan(config, &mut updated), grown);
    assert_eq!(scan(config, &mut store()), grown);

    // Without its cache the scanner only knows the first day again.
    let cache = isolated("TOKSCALE_CONFIG_DIR").join("d");
    fs::create_dir_all(&cache).unwrap();
    fs::rename(config.cache.join("amp-cache"), cache.join("amp-cache")).unwrap();
    config.cache = cache;
    config.amp_exports = config.cache.join("amp-cache/threads");
    let forgotten = [[1_140, 0, 0, 170], [150, 0, 0, 0]];
    assert_eq!(scan(config, &mut store()), forgotten);
    // Deleted threads keep their history.
    threads.run("DELETE FROM threads");
    fs::remove_dir_all(data.join("amp")).unwrap();
    fs::remove_dir_all(&config.amp_exports).unwrap();
    assert_eq!(scan(config, &mut store()), forgotten);
}

/// `benchmarks/windows_wsl_sources.py` generates the home and supplies the scanner.
#[test]
#[ignore = "needs the pinned scanner and a generated home"]
fn copied_homes_match_the_pinned_scanner() {
    let scanner = isolated("TOKEN_MONITOR_TEST_SCANNER");
    let mount = isolated("TOKEN_MONITOR_TEST_WSL_MOUNT");
    let home = mount.join("home/sample");
    let mut fixture = Fixture::new();
    fixture.config.scanner = scanner;
    for folder in [&fixture.config.home, &fixture.config.cache] {
        fs::create_dir_all(folder).unwrap();
    }
    *fixture.config.wsl_sources.fixture.lock().unwrap() = Some(Ok(vec![Mount {
        name: "Fixture".into(),
        path: mount.clone(),
    }]));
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
            .args(["--client", &scanner_clients(&fixture.config, false)])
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
    let graph = || graph_command(&fixture.config, &calendar.zone);
    let ours = scan_with_sources(&fixture.config, graph(), || false).unwrap();
    let ours: Value = serde_json::from_slice(&ours).unwrap();
    assert_eq!(days(&ours), days(&reference(graph())));

    let mut totals = BTreeMap::<String, i64>::new();
    for ((client, ..), counts) in rows(&all) {
        *totals.entry(client).or_default() += counts[..5].iter().sum::<i64>();
    }
    let expected = [
        ("amp", 570),
        ("antigravity-cli", 17_341),
        ("antigravity-extension", 12_660),
        ("augment", 1_257),
        ("claude", 90),
        ("cline", 196),
        ("codebuddy", 137),
        ("copilot", 416),
        ("devin-cli", 86),
        ("devin-desktop", 68),
        ("goose", 1_700),
        ("grok", 68_168),
        ("hermes", 2_370),
        ("kilo", 158),
        ("kilocode", 128),
        ("kiro", 104),
        ("micode", 87),
        ("micode-desktop", 30),
        ("openclaw", 40),
        ("opencode", 401),
        ("raven", 175),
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

#[test]
fn copied_database_titles_require_live_wsl_and_skip_ambiguous_sessions() {
    let fixture = Fixture::new();
    let source = opencode(&fixture);
    source.run("CREATE TABLE session_v2 (id TEXT, title TEXT); INSERT INTO session_v2 VALUES ('one', 'First generated title')");
    fixture.read();

    let title = |config: &Config| {
        let catalog = crate::transcripts::TitleCache::default().scan_home(
            config,
            [(Tool::OpenCode, "one".to_owned())].into_iter(),
            &RunningDistributions::default(),
            || false,
        );
        catalog.sources[&(Tool::OpenCode, "one".into())]
            .title
            .clone()
    };
    assert_eq!(
        title(&fixture.config).as_deref(),
        Some("First generated title")
    );
    let mut disabled = fixture.config.clone();
    disabled.scan_wsl = false;
    assert_eq!(title(&disabled), None);
    fixture
        .config
        .hide_titles
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(title(&fixture.config), None);
    fixture
        .config
        .hide_titles
        .store(false, std::sync::atomic::Ordering::Relaxed);

    fixture.run(&[]);
    // The copied database still exists in the cache. It cannot supply a new title while stopped.
    assert_eq!(title(&fixture.config), None);

    let second = opencode_database(
        &fixture
            .mount("Other")
            .join("home/person/.local/share/opencode/opencode.db"),
    );
    second.run("CREATE TABLE session_v2 (id TEXT, title TEXT); INSERT INTO session_v2 VALUES ('one', 'Second generated title')");
    fixture.run(&["Sample", "Other"]);
    fixture.refresh();
    assert_eq!(title(&fixture.config), None);
    fixture.run(&["Other"]);
    assert_eq!(
        title(&fixture.config).as_deref(),
        Some("Second generated title")
    );
}

#[test]
fn home_can_look_for_titles_while_the_homes_are_read() {
    let fixture = Fixture::new();
    let source = opencode(&fixture);
    source.run("CREATE TABLE session_v2 (id TEXT, title TEXT); INSERT INTO session_v2 VALUES ('one', 'First generated title')");
    fixture.read();
    fixture.config.wsl_sources.invalidate();

    let config = fixture.config.clone();
    let (send, looked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let title = || {
            let catalog = crate::transcripts::TitleCache::default().scan_home(
                &config,
                [(Tool::OpenCode, "one".to_owned())].into_iter(),
                &RunningDistributions::default(),
                || false,
            );
            catalog.sources[&(Tool::OpenCode, "one".into())]
                .title
                .clone()
        };
        let found = std::cell::OnceCell::new();
        // A read asks whether to go on, and the worker looks after Home at that time.
        config.wsl_sources.read(&config.cache, &|| {
            found.get_or_init(title);
            false
        });
        send.send(found.into_inner()).unwrap();
    });
    let found = looked.recv_timeout(Duration::from_secs(20));
    let found = found.expect("the read waits for itself");
    assert_eq!(found.flatten().as_deref(), Some("First generated title"));
}
