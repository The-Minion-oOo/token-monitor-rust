use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{self, NonNull};

const READ_ONLY: c_int = 0x01;
const ROW: c_int = 100;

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
}

struct Database(NonNull<c_void>);

impl Drop for Database {
    fn drop(&mut self) {
        // The statement guard releases the last statement before the DB.
        unsafe { sqlite3_close(self.0.as_ptr()) };
    }
}

struct Statement(NonNull<c_void>);

impl Drop for Statement {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.0.as_ptr()) };
    }
}

impl Statement {
    fn text(&self, index: c_int) -> Option<&str> {
        // The column is valid until the next step, which only happens after
        // the caller has used the borrowed text.
        let text = unsafe { sqlite3_column_text(self.0.as_ptr(), index) };
        if text.is_null() {
            None
        } else {
            unsafe { CStr::from_ptr(text) }.to_str().ok()
        }
    }
}

pub(super) fn titles(
    path: &Path,
    ids: &[String],
    cancelled: impl Fn() -> bool,
    mut observe: impl FnMut(&str, &str),
) {
    let Some(filename) = path.to_str().and_then(|path| CString::new(path).ok()) else {
        return;
    };
    let mut db = ptr::null_mut();
    // Open only a known local database, with no create or write flag.
    let opened = unsafe { sqlite3_open_v2(filename.as_ptr(), &mut db, READ_ONLY, ptr::null()) };
    let Some(db) = NonNull::new(db).map(Database) else {
        return;
    };
    if opened != 0 {
        return;
    }
    let statement = [
        c"SELECT name, title FROM threads WHERE id = ?1",
        c"SELECT name, NULL FROM threads WHERE id = ?1",
        c"SELECT NULL, title FROM threads WHERE id = ?1",
    ]
    .into_iter()
    .find_map(|sql| {
        let mut result = ptr::null_mut();
        let prepared = unsafe {
            sqlite3_prepare_v2(
                db.0.as_ptr(),
                sql.as_ptr(),
                -1,
                &mut result,
                ptr::null_mut(),
            )
        };
        NonNull::new(result)
            .map(Statement)
            .filter(|_| prepared == 0)
    });
    let Some(statement) = statement else { return };
    let stmt = statement.0.as_ptr();
    for id in ids.iter().take_while(|_| !cancelled()) {
        let Ok(len) = c_int::try_from(id.len()) else {
            continue;
        };
        // The input remains borrowed through step, reset, and clear_bindings.
        if unsafe { sqlite3_bind_text(stmt, 1, id.as_ptr().cast(), len, None) } == 0
            && unsafe { sqlite3_step(stmt) } == ROW
            && let Some(title) = [statement.text(0), statement.text(1)]
                .into_iter()
                .flatten()
                .find(|title| !title.trim().is_empty())
        {
            observe(id, title);
        }
        unsafe {
            sqlite3_reset(stmt);
            sqlite3_clear_bindings(stmt);
        }
    }
}
