use super::ordinary;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
use libsqlite3_sys as _;

const READ_ONLY: c_int = 0x01;
const URI: c_int = 0x40;
/// Everything else in a path would mean something in an address.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b':')
    .remove(b'.')
    .remove(b'-')
    .remove(b'_');
const ROW: c_int = 100;
const DONE: c_int = 101;
const INTEGER: c_int = 1;
const BLOB: c_int = 4;
const COLUMN_LIMIT: c_int = 4 * 1024 * 1024;
/// The largest value that SQLite makes of another app's database.
const VALUE_LIMIT: c_int = 16 * 1024 * 1024;
const TOO_BIG: c_int = 18;

// Windows and macOS come with SQLite. For Linux it is part of the app.
#[cfg_attr(windows, link(name = "winsqlite3"))]
#[cfg_attr(target_os = "macos", link(name = "sqlite3"))]
unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        db: *mut *mut c_void,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_errcode(db: *mut c_void) -> c_int;
    fn sqlite3_limit(db: *mut c_void, id: c_int, limit: c_int) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        len: c_int,
        statement: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(statement: *mut c_void) -> c_int;
    fn sqlite3_reset(statement: *mut c_void) -> c_int;
    fn sqlite3_clear_bindings(statement: *mut c_void) -> c_int;
    fn sqlite3_bind_text(
        statement: *mut c_void,
        index: c_int,
        value: *const c_char,
        len: c_int,
        destructor: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> c_int;
    fn sqlite3_finalize(statement: *mut c_void) -> c_int;
    fn sqlite3_column_text(statement: *mut c_void, index: c_int) -> *const c_char;
    fn sqlite3_column_bytes(statement: *mut c_void, index: c_int) -> c_int;
    fn sqlite3_column_blob(statement: *mut c_void, index: c_int) -> *const c_void;
    fn sqlite3_column_int64(statement: *mut c_void, index: c_int) -> i64;
    fn sqlite3_column_type(statement: *mut c_void, index: c_int) -> c_int;
    fn sqlite3_progress_handler(
        db: *mut c_void,
        instructions: c_int,
        callback: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
        context: *mut c_void,
    );
    fn sqlite3_set_authorizer(
        db: *mut c_void,
        callback: Option<Authorizer>,
        context: *mut c_void,
    ) -> c_int;
}

type Authorizer = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
) -> c_int;

/// SQLite asks this about every table and column while it prepares a query.
unsafe extern "C" fn only_these_tables(
    tables: *mut c_void,
    action: c_int,
    table: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
) -> c_int {
    const READ: c_int = 20;
    const SELECT: c_int = 21;
    const FUNCTION: c_int = 31;
    // The list outlives the database, and SQLite names the table with a read.
    let listed = || unsafe {
        let tables = &*tables.cast::<&[&str]>();
        !table.is_null()
            && tables
                .iter()
                .any(|name| name.as_bytes() == CStr::from_ptr(table).to_bytes())
    };
    i32::from(!(matches!(action, SELECT | FUNCTION) || (action == READ && listed())))
}

/// A file that SQLite keeps next to a database.
pub(super) fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}

/// Whether the journal beside a database is only kept for the next change. SQLite empties it then
/// or clears its header, unless it deletes it.
fn is_idle(journal: &Path) -> bool {
    let read = |file: fs::File| {
        let mut header = Vec::new();
        file.take(28).read_to_end(&mut header).map(|_| header)
    };
    match fs::File::open(journal).and_then(read) {
        Ok(header) => header.iter().all(|&byte| byte == 0),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// Reads another app's database, but only these tables. The app never has to wait for it: with a
/// write-ahead log SQLite only marks what is being read, which can delay when the log is emptied,
/// and without one the file is read without a lock.
/// `None` while the app is writing, after `stop`, or if anything can't be read.
pub(super) fn read_store<T>(
    path: &Path,
    tables: &[&str],
    stop: impl Fn() -> bool,
    read: impl FnOnce(&Database) -> Option<T>,
) -> Option<T> {
    let stamp = || {
        let meta = fs::symlink_metadata(path).ok()?;
        (meta.is_file() && ordinary(&meta)).then(|| (meta.modified().ok(), meta.len()))
    };
    let before = stamp()?;
    let is_logged = || fs::metadata(beside(path, "-wal")).is_ok_and(|log| log.len() > 0);
    let logged = is_logged();
    let idle = || is_idle(&beside(path, "-journal"));
    if !logged && !idle() {
        return None;
    }
    let db = if logged {
        Database::open(path)
    } else {
        Database::open_unlocked(path)
    }?;
    // The size of a value, before SQLite takes the memory for it.
    unsafe { sqlite3_limit(db.0.as_ptr(), 0, VALUE_LIMIT) };
    let context = ptr::from_ref(&tables).cast_mut().cast();
    if unsafe { sqlite3_set_authorizer(db.0.as_ptr(), Some(only_these_tables), context) } != 0 {
        return None;
    }
    let found = db.with_progress(&stop, || read(&db))?;
    // Without a lock, what was read is only sure if nothing was written meanwhile.
    (logged || (stamp() == Some(before) && !is_logged() && idle())).then_some(found)
}

pub(super) struct Database(NonNull<c_void>);

impl Database {
    pub(super) fn open(path: &Path) -> Option<Self> {
        // A provider may be running while we read its local history.
        Self::open_as(path.to_str()?, READ_ONLY)
    }

    /// Takes no lock and leaves no file behind, but doesn't notice when the file changes.
    fn open_unlocked(path: &Path) -> Option<Self> {
        let path = path.to_str()?;
        let path = if cfg!(windows) {
            path.replace('\\', "/")
        } else {
            path.to_owned()
        };
        let root = if path.starts_with('/') { "" } else { "/" };
        let path = utf8_percent_encode(&path, PATH);
        Self::open_as(&format!("file://{root}{path}?immutable=1"), READ_ONLY | URI)
    }

    fn open_as(name: &str, flags: c_int) -> Option<Self> {
        let name = CString::new(name).ok()?;
        let mut db = ptr::null_mut();
        let opened = unsafe { sqlite3_open_v2(name.as_ptr(), &mut db, flags, ptr::null()) };
        NonNull::new(db).map(Self).filter(|_| opened == 0)
    }

    /// Whether the last query met a value over the limit.
    pub(super) fn found_too_much(&self) -> bool {
        unsafe { sqlite3_errcode(self.0.as_ptr()) & 0xff == TOO_BIG }
    }

    /// The name of a column, or `NULL` for an older table that doesn't have it.
    pub(super) fn column<'a>(&self, table: &str, column: &'a str) -> &'a str {
        let sql = CString::new(format!("SELECT {column} FROM {table}")).ok();
        let known = sql.is_some_and(|sql| self.prepare(&sql).is_some());
        if known { column } else { "NULL" }
    }

    pub(super) fn prepare(&self, sql: &CStr) -> Option<Statement<'_>> {
        let mut result = ptr::null_mut();
        let prepared = unsafe {
            sqlite3_prepare_v2(
                self.0.as_ptr(),
                sql.as_ptr(),
                -1,
                &mut result,
                ptr::null_mut(),
            )
        };
        NonNull::new(result)
            .map(|raw| Statement {
                raw,
                _database: self,
            })
            .filter(|_| prepared == 0)
    }

    pub(super) fn begin(&self) -> bool {
        self.prepare(c"BEGIN")
            .is_some_and(|stmt| unsafe { sqlite3_step(stmt.raw.as_ptr()) == DONE })
    }

    pub(super) fn with_progress<F: Fn() -> bool, T>(&self, stop: &F, run: impl FnOnce() -> T) -> T {
        unsafe extern "C" fn check<F: Fn() -> bool>(context: *mut c_void) -> c_int {
            // The callback is cleared before the borrowed test leaves scope.
            i32::from(unsafe { &*context.cast::<F>() }())
        }
        struct Handler<'db>(&'db Database);
        impl Drop for Handler<'_> {
            fn drop(&mut self) {
                unsafe { sqlite3_progress_handler(self.0.0.as_ptr(), 0, None, ptr::null_mut()) };
            }
        }
        let _handler = Handler(self);
        unsafe {
            sqlite3_progress_handler(
                self.0.as_ptr(),
                1000,
                Some(check::<F>),
                ptr::from_ref(stop).cast_mut().cast(),
            )
        };
        run()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        // The statement guard releases the last statement before the DB.
        unsafe { sqlite3_close(self.0.as_ptr()) };
    }
}

pub(super) struct Statement<'db> {
    raw: NonNull<c_void>,
    _database: &'db Database,
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.raw.as_ptr()) };
    }
}

impl Statement<'_> {
    pub(super) fn text(&self, index: c_int) -> Option<&str> {
        // The column is valid until the next step, which only happens after
        // the caller has used the borrowed text.
        let text = unsafe { sqlite3_column_text(self.raw.as_ptr(), index) };
        if text.is_null() {
            return None;
        }
        let len = unsafe { sqlite3_column_bytes(self.raw.as_ptr(), index) };
        if !(0..=COLUMN_LIMIT).contains(&len) {
            return None;
        }
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(text.cast(), len as usize) }).ok()
    }

    pub(super) fn integer(&self, index: c_int) -> Option<i64> {
        let raw = self.raw.as_ptr();
        (unsafe { sqlite3_column_type(raw, index) } == INTEGER)
            .then(|| unsafe { sqlite3_column_int64(raw, index) })
    }

    pub(super) fn blob(&self, index: c_int) -> Option<&[u8]> {
        let raw = self.raw.as_ptr();
        if unsafe { sqlite3_column_type(raw, index) } != BLOB {
            return None;
        }
        // Valid until the next step, like the text of a column. An empty value has no address.
        let bytes = unsafe { sqlite3_column_blob(raw, index) };
        let len = usize::try_from(unsafe { sqlite3_column_bytes(raw, index) }).ok()?;
        if bytes.is_null() {
            return (len == 0).then_some(&[]);
        }
        Some(unsafe { std::slice::from_raw_parts(bytes.cast(), len) })
    }

    /// The bytes a column holds.
    pub(super) fn size(&self, index: c_int) -> u64 {
        self.blob(index).map_or(0, |bytes| bytes.len() as u64)
    }

    /// Goes through the rows of a query without a key, like `scan`.
    pub(super) fn rows(&mut self, mut row: impl FnMut(&Self) -> bool) -> bool {
        let stmt = self.raw.as_ptr();
        let complete = loop {
            match unsafe { sqlite3_step(stmt) } {
                DONE => break true,
                ROW if row(self) => continue,
                _ => break false,
            }
        };
        unsafe { sqlite3_reset(stmt) };
        complete
    }

    /// Returns true after reaching the end of the result. The row callback can stop early.
    pub(super) fn scan(&mut self, key: &str, mut row: impl FnMut(&Self) -> bool) -> bool {
        let Ok(len) = c_int::try_from(key.len()) else {
            return false;
        };
        let stmt = self.raw.as_ptr();
        // The text remains borrowed until both the scan and clear_bindings finish.
        let complete = if unsafe { sqlite3_bind_text(stmt, 1, key.as_ptr().cast(), len, None) } == 0
        {
            self.rows(&mut row)
        } else {
            false
        };
        unsafe {
            sqlite3_reset(stmt);
            sqlite3_clear_bindings(stmt);
        }
        complete
    }
}

/// A Claude Code session that OpenCode ran, which both tools saved.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct ClaudeSession {
    pub claude: String,
    pub opencode: String,
}

#[cfg_attr(not(windows), allow(dead_code))]
/// Lists the Claude Code sessions in an OpenCode database by the scanner's rule, and
/// whether the whole database was read.
pub(crate) fn claude_sessions(
    path: &Path,
    cancelled: impl Fn() -> bool,
) -> (BTreeSet<ClaudeSession>, bool) {
    let mut sessions = BTreeSet::new();
    let Some(db) = Database::open(path) else {
        return (sessions, false);
    };
    let complete = db.with_progress(&cancelled, || {
        let mut found = false;
        let listed = db
            .prepare(c"SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")
            .is_some_and(|mut tables| {
                tables.scan("session_message", |_| {
                    found = true;
                    true
                })
            });
        if !found {
            // Older databases don't have this table.
            return listed;
        }
        let Some(mut statement) = db.prepare(
            c"SELECT data, session_id FROM session_message WHERE type = ?1 AND data LIKE '%\"native\"%sessionID%'",
        ) else {
            return false;
        };
        let mut readable = true;
        statement.scan("assistant", |row| {
            readable &= add_claude_sessions(row, &mut sessions);
            true
        }) && readable
    });
    (sessions, complete)
}

/// The same for a few OpenCode sessions, reading only their own messages. Every OpenCode
/// version indexes them, and a database without that index is skipped.
pub(crate) fn claude_sessions_of(
    path: &Path,
    opencode: &BTreeSet<&str>,
    cancelled: impl Fn() -> bool,
) -> (BTreeSet<ClaudeSession>, bool) {
    let mut sessions = BTreeSet::new();
    let Some(db) = Database::open(path) else {
        return (sessions, false);
    };
    let complete = db.with_progress(&cancelled, || {
        let mut indexed = false;
        let listed = db
            .prepare(
                c"SELECT 1 FROM pragma_index_list('session_message') AS list, pragma_index_info(list.name) AS part WHERE part.seqno = 0 AND part.name = ?1",
            )
            .is_some_and(|mut indexes| {
                indexes.scan("session_id", |_| {
                    indexed = true;
                    true
                })
            });
        if !indexed {
            return listed;
        }
        let Some(mut statement) = db.prepare(
            c"SELECT data, session_id FROM session_message WHERE session_id = ?1 AND type = 'assistant' AND data LIKE '%\"native\"%sessionID%'",
        ) else {
            return false;
        };
        opencode.iter().all(|id| {
            let mut readable = true;
            statement.scan(id, |row| {
                readable &= add_claude_sessions(row, &mut sessions);
                true
            }) && readable
        })
    });
    (sessions, complete)
}

/// The sign-ins OpenCode 2.x selected for these services, as it saved them. `None` for a
/// file that isn't its 2.x database.
pub(crate) fn opencode_credentials<const N: usize>(
    path: &Path,
    services: [&str; N],
) -> Option<[Option<Zeroizing<String>>; N]> {
    let db = Database::open(path)?;
    let mut found = false;
    db.prepare(c"SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?
        .scan("credential", |_| {
            found = true;
            false
        });
    // OpenCode can also choose an imported sign-in that isn't marked active yet.
    let query = c"SELECT value FROM credential WHERE integration_id = ?1 AND (active = 1 OR active IS NULL) ORDER BY active DESC, time_created DESC, id DESC LIMIT 1";
    found.then(|| {
        services.map(|service| {
            let mut value = None;
            db.prepare(query)?.scan(service, |row| {
                value = row.text(0).map(|text| Zeroizing::new(text.to_owned()));
                false
            });
            value
        })
    })
}

/// When each answer of one provider in an OpenCode database was made, in milliseconds, and what
/// it cost. `None` for a file that can't be read to its end.
pub(crate) fn opencode_costs(
    path: &Path,
    provider: &str,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<(i64, f64)>> {
    let db = Database::open(path)?;
    let mut costs = Vec::new();
    let query = c"SELECT data, time_created FROM message WHERE data LIKE '%\"' || ?1 || '\"%'";
    let complete = db.with_progress(&cancelled, || {
        db.prepare(query).is_some_and(|mut messages| {
            messages.scan(provider, |row| {
                let data = row.text(0).and_then(|data| serde_json::from_str(data).ok());
                let data: Value = data.unwrap_or_default();
                if data["providerID"] == provider
                    && data["role"] == "assistant"
                    && let Some(cost) = data["cost"].as_f64().filter(|cost| *cost >= 0.0)
                    && let Some(at) = data["time"]["created"].as_i64().or(row.integer(1))
                    && at > 0
                {
                    costs.push((at, cost));
                }
                true
            })
        })
    });
    complete.then_some(costs)
}

/// One value that an editor made from VS Code keeps in its state database.
pub(crate) fn editor_state(path: &Path, key: &str) -> Option<Zeroizing<String>> {
    let mut value = None;
    let db = Database::open(path)?;
    db.prepare(c"SELECT value FROM ItemTable WHERE key = ?1")?
        .scan(key, |row| {
            value = row.text(0).map(|text| Zeroizing::new(text.to_owned()));
            false
        });
    value
}

pub(crate) enum Unread {
    /// Another program was writing.
    Locked,
    Failed,
}

/// The tasks that ChatGPT's app started on this computer, from its saved state. It leaves no such
/// row for a task that was started elsewhere and only opened here.
pub(crate) fn tasks_started_here(path: &Path) -> Result<BTreeSet<String>, Unread> {
    const KEY: &str = "thread-client-id-v1:";
    let db = Database::open(path).ok_or(Unread::Failed)?;
    let mut tasks = BTreeSet::new();
    let query = db.prepare(c"SELECT key, value FROM settings WHERE key LIKE ?1 || '%'");
    let complete = query.is_some_and(|mut rows| {
        rows.scan(KEY, |row| {
            let key = row.text(0).and_then(|key| key.strip_prefix(KEY));
            let key = key.map(|key| percent_encoding::percent_decode_str(key).decode_utf8_lossy());
            let task = key.as_ref().and_then(|key| key.strip_prefix("local:"));
            let client = row
                .text(1)
                .and_then(|value| serde_json::from_str(value).ok());
            if let (Some(task), Some(Value::String(client))) = (task, client)
                && client.starts_with("client-new-thread:")
            {
                tasks.insert(task.to_owned());
            }
            true
        })
    });
    if complete {
        return Ok(tasks);
    }
    // SQLITE_BUSY and SQLITE_LOCKED, also with the details in the higher bits.
    Err(match unsafe { sqlite3_errcode(db.0.as_ptr()) } & 0xff {
        5 | 6 => Unread::Locked,
        _ => Unread::Failed,
    })
}

fn add_claude_sessions(row: &Statement, sessions: &mut BTreeSet<ClaudeSession>) -> bool {
    let (Some(data), Some(opencode)) = (row.text(0), row.text(1)) else {
        return false;
    };
    if let Ok(data) = serde_json::from_str::<Value>(data)
        && counts_as_usage(&data)
    {
        native_sessions(&data, &mut |claude| {
            sessions.insert(ClaudeSession {
                claude: claude.to_owned(),
                opencode: opencode.to_owned(),
            });
        });
    }
    true
}

/// The scanner skips an OpenCode message without one of these.
fn counts_as_usage(message: &Value) -> bool {
    let tokens = &message["tokens"];
    let counts = [
        &tokens["input"],
        &tokens["output"],
        &tokens["cache"]["read"],
        &tokens["cache"]["write"],
    ];
    counts.iter().all(|count| count.is_i64())
        && message["time"]["created"].is_number()
        && (message["modelID"].is_string() || message["model"]["id"].is_string())
        && message["role"]
            .as_str()
            .is_none_or(|role| role == "assistant")
}

fn native_sessions(value: &Value, found: &mut impl FnMut(&str)) {
    if let Some(id) = value["native"]["sessionID"].as_str()
        && !id.is_empty()
    {
        found(id);
    }
    match value {
        Value::Object(fields) => fields
            .values()
            .for_each(|field| native_sessions(field, found)),
        Value::Array(items) => items.iter().for_each(|item| native_sessions(item, found)),
        _ => (),
    }
}

/// One row of Codex's `threads` table. Older versions lack some of the columns.
pub(super) struct ThreadRow<'a> {
    pub(super) name: Option<&'a str>,
    pub(super) title: Option<&'a str>,
    pub(super) thread_source: Option<&'a str>,
    pub(super) source: Option<&'a str>,
    pub(super) model: Option<&'a str>,
    pub(super) effort: Option<&'a str>,
}

pub(super) fn threads(
    path: &Path,
    ids: &[String],
    cancelled: impl Fn() -> bool,
    mut observe: impl FnMut(&str, ThreadRow<'_>),
) {
    let Some(db) = Database::open(path) else {
        return;
    };
    let columns = [
        "name",
        "title",
        "thread_source",
        "source",
        "model",
        "reasoning_effort",
    ]
    .map(|column| db.column("threads", column))
    .join(", ");
    let sql = CString::new(format!("SELECT {columns} FROM threads WHERE id = ?1")).ok();
    let Some(mut statement) = sql.and_then(|sql| db.prepare(&sql)) else {
        return;
    };
    for id in ids.iter().take_while(|_| !cancelled()) {
        statement.scan(id, |row| {
            let text = |column| row.text(column).map(str::trim);
            observe(
                id,
                ThreadRow {
                    name: text(0),
                    title: text(1),
                    thread_source: text(2),
                    source: text(3),
                    model: text(4),
                    effort: text(5),
                },
            );
            false
        });
    }
}

#[cfg(test)]
pub(crate) use fixture::{Sqlite, write_fixture};

#[cfg(test)]
mod fixture {
    use super::*;

    unsafe extern "C" {
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            row: Option<
                unsafe extern "C" fn(
                    *mut c_void,
                    c_int,
                    *mut *mut c_char,
                    *mut *mut c_char,
                ) -> c_int,
            >,
            context: *mut c_void,
            error: *mut *mut c_char,
        ) -> c_int;
    }

    pub(crate) fn write_fixture(path: &Path, statements: &[&str]) {
        // Read, write and create.
        let db = Sqlite::open(path, 2 | 4);
        for sql in statements {
            db.run(sql);
        }
    }

    /// A database that a test writes to.
    pub(crate) struct Sqlite(*mut c_void);

    impl Sqlite {
        pub(crate) fn open(path: &Path, flags: c_int) -> Self {
            let path = CString::new(path.to_str().unwrap()).unwrap();
            let mut db = ptr::null_mut();
            let opened = unsafe { sqlite3_open_v2(path.as_ptr(), &mut db, flags, ptr::null()) };
            assert_eq!(opened, 0);
            Self(db)
        }

        /// Opens a copy as the scanner does, which leaves its WAL alone.
        pub(crate) fn read(path: &Path) -> Self {
            Self::open(path, 1)
        }

        /// Keeps every row in the WAL until a checkpoint is asked for.
        pub(crate) fn wal(path: &Path) -> Self {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            // Read, write and create.
            let db = Self::open(path, 2 | 4);
            db.run("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0");
            db
        }

        /// Runs `sql` and returns the first column.
        pub(crate) fn run(&self, sql: &str) -> Vec<String> {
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

        pub(crate) fn rows(&self) -> Vec<String> {
            assert_eq!(self.run("PRAGMA integrity_check"), ["ok"]);
            self.run("SELECT id FROM t ORDER BY id")
        }
    }

    impl Drop for Sqlite {
        fn drop(&mut self) {
            unsafe { sqlite3_close(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_only_gives_the_tables_that_were_asked_for() {
        let root = tempfile::tempdir().unwrap();
        // Characters that mean something in an address.
        let path = root.path().join("a #1%20&ä");
        fs::create_dir(&path).unwrap();
        let path = path.join("state.vscdb");
        write_fixture(
            &path,
            &[
                "CREATE TABLE ItemTable (key TEXT, value TEXT)",
                "INSERT INTO ItemTable VALUES ('cursorAuth/accessToken', 'secret')",
                "CREATE TABLE composerHeaders (composerId TEXT, value TEXT)",
                "INSERT INTO composerHeaders VALUES ('a', 'Title')",
            ],
        );
        let refused = [
            c"SELECT value FROM ItemTable",
            c"SELECT 1 FROM ItemTable",
            c"SELECT h.value FROM composerHeaders h JOIN ItemTable i ON i.key = h.composerId",
            c"SELECT (SELECT value FROM ItemTable) FROM composerHeaders",
            c"SELECT name FROM sqlite_master",
            c"PRAGMA table_info(ItemTable)",
            c"DELETE FROM composerHeaders",
            c"ATTACH 'other' AS other",
        ];
        let read = |db: &Database| {
            for sql in refused {
                assert!(db.prepare(sql).is_none(), "{sql:?}");
            }
            assert_eq!(db.column("ItemTable", "value"), "NULL");
            let mut found = None;
            let mut query =
                db.prepare(c"SELECT value FROM composerHeaders WHERE composerId = ?1")?;
            query.scan("a", |row| {
                found = row.text(0).map(str::to_owned);
                true
            });
            found
        };
        let look = || read_store(&path, &["composerHeaders"], || false, read);
        assert_eq!(look().as_deref(), Some("Title"));
        // The same while the app keeps a write-ahead log.
        let app = Sqlite::wal(&path);
        app.run("UPDATE composerHeaders SET value = 'New title'");
        assert_eq!(look().as_deref(), Some("New title"));
    }

    #[test]
    fn a_journal_that_is_kept_for_later_is_not_a_change() {
        for mode in ["TRUNCATE", "PERSIST"] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("state.vscdb");
            let app = Sqlite::open(&path, 2 | 4);
            app.run(&format!("PRAGMA journal_mode={mode}"));
            app.run("CREATE TABLE t (id TEXT)");
            app.run("INSERT INTO t VALUES ('a')");
            assert!(beside(&path, "-journal").exists());
            let look = || read_store(&path, &["t"], || false, |_| Some(()));
            assert_eq!(look(), Some(()), "{mode}");
            app.run("BEGIN IMMEDIATE");
            app.run("INSERT INTO t VALUES ('b')");
            assert_eq!(look(), None, "{mode}");
            app.run("COMMIT");
            assert_eq!(look(), Some(()), "{mode}");
        }
    }

    #[test]
    fn a_huge_value_is_refused_before_it_is_read() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.vscdb");
        let mut sizes = Vec::new();
        for size in [8_000_000, 17_000_000] {
            let insert = format!("INSERT INTO t VALUES (zeroblob({size}))");
            write_fixture(
                &path,
                &[
                    "CREATE TABLE IF NOT EXISTS t (value)",
                    "DELETE FROM t",
                    &insert,
                ],
            );
            read_store(
                &path,
                &["t"],
                || false,
                |db| {
                    let mut rows = db.prepare(c"SELECT value FROM t")?;
                    let complete = rows.rows(|row| {
                        sizes.push(row.size(0));
                        true
                    });
                    assert_eq!(complete, !db.found_too_much());
                    Some(())
                },
            )
            .unwrap();
        }
        assert_eq!(sizes, [8_000_000]);
    }

    #[test]
    fn a_store_can_be_written_while_it_is_read() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.vscdb");
        write_fixture(
            &path,
            &["CREATE TABLE t (id TEXT)", "INSERT INTO t VALUES ('a')"],
        );
        let app = Sqlite::open(&path, 2);
        let found = read_store(
            &path,
            &["t"],
            || false,
            |db| {
                let mut rows = db.prepare(c"SELECT id FROM t")?;
                rows.rows(|_| {
                    // This fails if the app has to wait.
                    app.run("INSERT INTO t VALUES (zeroblob(100000))");
                    true
                });
                Some(())
            },
        );
        // What was read can be a mix of old and new, so it doesn't count.
        assert_eq!(found, None);
        assert_eq!(read_store(&path, &["t"], || false, |_| Some(())), Some(()));
        let stopped = read_store(
            &path,
            &["t"],
            || true,
            |db| {
                let mut long = db.prepare(c"SELECT count(*) FROM t a, t b, t c, t d, t e, t f, t g, t h, t i, t j, t k, t l")?;
                long.rows(|_| true).then_some(())
            },
        );
        assert_eq!(stopped, None);
    }
}
