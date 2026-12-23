use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{self, NonNull};

const READ_ONLY: c_int = 0x01;
const ROW: c_int = 100;
const DONE: c_int = 101;
const COLUMN_LIMIT: c_int = 4 * 1024 * 1024;

#[link(name = "winsqlite3")]
unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        db: *mut *mut c_void,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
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
    fn sqlite3_progress_handler(
        db: *mut c_void,
        instructions: c_int,
        callback: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
        context: *mut c_void,
    );
}

pub(super) struct Database(NonNull<c_void>);

impl Database {
    pub(super) fn open(path: &Path) -> Option<Self> {
        let filename = CString::new(path.to_str()?).ok()?;
        let mut db = ptr::null_mut();
        // A provider may be running while we read its local history.
        let opened = unsafe { sqlite3_open_v2(filename.as_ptr(), &mut db, READ_ONLY, ptr::null()) };
        NonNull::new(db).map(Self).filter(|_| opened == 0)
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

    /// Returns true after reaching the end of the result. The row callback can stop early.
    pub(super) fn scan(&mut self, key: &str, mut row: impl FnMut(&Self) -> bool) -> bool {
        let Ok(len) = c_int::try_from(key.len()) else {
            return false;
        };
        let stmt = self.raw.as_ptr();
        // The text remains borrowed until both the scan and clear_bindings finish.
        let complete = if unsafe { sqlite3_bind_text(stmt, 1, key.as_ptr().cast(), len, None) } == 0
        {
            loop {
                match unsafe { sqlite3_step(stmt) } {
                    DONE => break true,
                    ROW if row(self) => continue,
                    _ => break false,
                }
            }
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

/// Whether OpenCode ran Claude Code sessions, which Claude Code also saves itself. An
/// unfinished check counts as yes, since that can't count a session twice.
pub(crate) fn claims_claude_sessions(path: &Path, cancelled: impl Fn() -> bool) -> bool {
    let Some(db) = Database::open(path) else {
        return false;
    };
    db.with_progress(&cancelled, || {
        let Some(mut statement) = db.prepare(
            c"SELECT 1 FROM session_message WHERE type = ?1 AND data LIKE '%\"native\"%sessionID%' LIMIT 1",
        ) else {
            return false;
        };
        !statement.scan("assistant", |_| false)
    })
}

pub(super) fn titles(
    path: &Path,
    ids: &[String],
    cancelled: impl Fn() -> bool,
    mut observe: impl FnMut(&str, &str),
) {
    let Some(db) = Database::open(path) else {
        return;
    };
    let statement = [
        c"SELECT name, title FROM threads WHERE id = ?1",
        c"SELECT name, NULL FROM threads WHERE id = ?1",
        c"SELECT NULL, title FROM threads WHERE id = ?1",
    ]
    .into_iter()
    .find_map(|sql| db.prepare(sql));
    let Some(mut statement) = statement else {
        return;
    };
    for id in ids.iter().take_while(|_| !cancelled()) {
        statement.scan(id, |row| {
            if let Some(title) = [row.text(0), row.text(1)]
                .into_iter()
                .flatten()
                .find(|title| !title.trim().is_empty())
            {
                observe(id, title);
            }
            false
        });
    }
}
