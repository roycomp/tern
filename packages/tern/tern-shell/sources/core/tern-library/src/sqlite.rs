// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The binding module of `tern-library`: the part of SQLite's C API the library's store uses,
//! behind safe types. It is the only module of the crate with `unsafe`
//! (docs/tern-shell/architecture.md, "Rules"). The prototypes and constants are those of the
//! image's `sqlite3.h` (3.54; the build machine's 3.53 has the same), declared here, so no
//! header is needed to build.
//!
//! - [`Connection`]: one database file, opened read-write and created if missing, in
//!   SQLite's serialized threading mode (`SQLITE_OPEN_FULLMUTEX`), never through a symbolic
//!   link (`SQLITE_OPEN_NOFOLLOW`), with extended result codes. Closed with `sqlite3_close_v2`
//!   when it and the last of its statements are dropped.
//! - [`Statement`]: one prepared statement (`sqlite3_prepare_v3`, `SQLITE_PREPARE_PERSISTENT`:
//!   kept and reused). [`Statement::execute`] and [`Statement::query`] bind, step to the end
//!   and reset, so no statement holds a read transaction between calls; rows are read inside
//!   the call, through [`Row`].
//! - Transactions: [`Connection::begin`] (`BEGIN IMMEDIATE`), [`Connection::commit`],
//!   [`Connection::rollback`], each a statement prepared once.
//! - Errors are values, [`Error`]: SQLite's extended result code and its message.
//!
//! Linking: see the crate's build script. Without SQLite on the build machine, `cfg(tern_sqlite)`
//! is unset and the stand-ins in `ffi` take the C functions' place: opening fails with
//! `SQLITE_CANTOPEN` ("SQLite isn't linked"), so no other function is reached; [`available`]
//! says which it is.
//!
//! The write guard (`tern-core/tests/no_writes.rs`) counts `sqlite3_open_v2` and the read-write
//! and create flags here, and [`Connection::open_writable`] where it is called (the store, which
//! refuses a path under the shares).

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::Arc;

/// `SQLITE_OK` and the result codes the store tells apart (sqlite3.h).
pub const SQLITE_OK: c_int = 0;
pub const SQLITE_ERROR: c_int = 1;
pub const SQLITE_BUSY: c_int = 5;
pub const SQLITE_NOMEM: c_int = 7;
pub const SQLITE_IOERR: c_int = 10;
pub const SQLITE_CORRUPT: c_int = 11;
pub const SQLITE_CANTOPEN: c_int = 14;
pub const SQLITE_TOOBIG: c_int = 18;
pub const SQLITE_CONSTRAINT: c_int = 19;
pub const SQLITE_MISUSE: c_int = 21;
pub const SQLITE_RANGE: c_int = 25;
pub const SQLITE_NOTADB: c_int = 26;
/// The extended code of a read the card refused (`SQLITE_IOERR | 1 << 8`).
pub const SQLITE_IOERR_READ: c_int = 266;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;

const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
const SQLITE_OPEN_FULLMUTEX: c_int = 0x0001_0000;
const SQLITE_OPEN_NOFOLLOW: c_int = 0x0100_0000;
const SQLITE_OPEN_EXRESCODE: c_int = 0x0200_0000;

const SQLITE_NULL: c_int = 5;
const SQLITE_PREPARE_PERSISTENT: c_uint = 0x01;
/// `SQLITE_TRANSIENT`, `((sqlite3_destructor_type)-1)`: SQLite copies the bound bytes before
/// the bind returns. Declared as `isize` in the prototypes below: a pointer-sized integer, passed
/// as the destructor pointer is on aarch64 and x86_64 (an integer register).
const SQLITE_TRANSIENT: isize = -1;

/// Opaque `sqlite3` and `sqlite3_stmt`.
#[repr(C)]
struct RawDb {
    _private: [u8; 0],
}

#[repr(C)]
struct RawStmt {
    _private: [u8; 0],
}

/// Opaque `sqlite3_mutex`.
#[repr(C)]
struct RawMutex {
    _private: [u8; 0],
}

#[cfg(tern_sqlite)]
mod ffi {
    use super::{RawDb, RawMutex, RawStmt};
    use std::ffi::{c_char, c_int, c_uint, c_void};

    // Prototypes from sqlite3.h (3.54). The destructor arguments are `isize` (see
    // SQLITE_TRANSIENT); exec's callback is never given (`None`).
    unsafe extern "C" {
        pub safe fn sqlite3_libversion_number() -> c_int;
        pub safe fn sqlite3_threadsafe() -> c_int;
        pub fn sqlite3_open_v2(
            filename: *const c_char,
            db: *mut *mut RawDb,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        pub fn sqlite3_close_v2(db: *mut RawDb) -> c_int;
        pub fn sqlite3_extended_errcode(db: *mut RawDb) -> c_int;
        pub fn sqlite3_errmsg(db: *mut RawDb) -> *const c_char;
        pub fn sqlite3_errstr(code: c_int) -> *const c_char;
        pub fn sqlite3_busy_timeout(db: *mut RawDb, ms: c_int) -> c_int;
        pub fn sqlite3_exec(
            db: *mut RawDb,
            sql: *const c_char,
            callback: Option<
                unsafe extern "C" fn(
                    *mut c_void,
                    c_int,
                    *mut *mut c_char,
                    *mut *mut c_char,
                ) -> c_int,
            >,
            arg: *mut c_void,
            errmsg: *mut *mut c_char,
        ) -> c_int;
        pub fn sqlite3_free(p: *mut c_void);
        pub fn sqlite3_prepare_v3(
            db: *mut RawDb,
            sql: *const c_char,
            bytes: c_int,
            flags: c_uint,
            stmt: *mut *mut RawStmt,
            tail: *mut *const c_char,
        ) -> c_int;
        pub fn sqlite3_finalize(stmt: *mut RawStmt) -> c_int;
        pub fn sqlite3_reset(stmt: *mut RawStmt) -> c_int;
        pub fn sqlite3_clear_bindings(stmt: *mut RawStmt) -> c_int;
        pub fn sqlite3_bind_parameter_count(stmt: *mut RawStmt) -> c_int;
        pub fn sqlite3_bind_null(stmt: *mut RawStmt, i: c_int) -> c_int;
        pub fn sqlite3_bind_int64(stmt: *mut RawStmt, i: c_int, v: i64) -> c_int;
        pub fn sqlite3_bind_text(
            stmt: *mut RawStmt,
            i: c_int,
            text: *const c_char,
            n: c_int,
            destructor: isize,
        ) -> c_int;
        pub fn sqlite3_bind_blob(
            stmt: *mut RawStmt,
            i: c_int,
            blob: *const c_void,
            n: c_int,
            destructor: isize,
        ) -> c_int;
        pub fn sqlite3_step(stmt: *mut RawStmt) -> c_int;
        pub fn sqlite3_column_count(stmt: *mut RawStmt) -> c_int;
        pub fn sqlite3_column_type(stmt: *mut RawStmt, i: c_int) -> c_int;
        pub fn sqlite3_column_int64(stmt: *mut RawStmt, i: c_int) -> i64;
        pub fn sqlite3_column_text(stmt: *mut RawStmt, i: c_int) -> *const u8;
        pub fn sqlite3_column_blob(stmt: *mut RawStmt, i: c_int) -> *const c_void;
        pub fn sqlite3_column_bytes(stmt: *mut RawStmt, i: c_int) -> c_int;
        pub fn sqlite3_changes64(db: *mut RawDb) -> i64;
        pub fn sqlite3_total_changes64(db: *mut RawDb) -> i64;
        pub fn sqlite3_last_insert_rowid(db: *mut RawDb) -> i64;
        pub fn sqlite3_get_autocommit(db: *mut RawDb) -> c_int;
        pub fn sqlite3_db_mutex(db: *mut RawDb) -> *mut RawMutex;
        pub fn sqlite3_mutex_enter(m: *mut RawMutex);
        pub fn sqlite3_mutex_leave(m: *mut RawMutex);
    }

    /// Whether the functions above are SQLite's.
    pub const LINKED: bool = true;
}

/// Stand-ins for a build machine without SQLite (`cfg(tern_sqlite)` unset): opening fails,
/// so nothing else is ever called; the rest answer as SQLite would on a misuse.
#[cfg(not(tern_sqlite))]
#[allow(clippy::missing_safety_doc)]
mod ffi {
    use super::{RawDb, RawMutex, RawStmt, SQLITE_CANTOPEN, SQLITE_MISUSE};
    use std::ffi::{c_char, c_int, c_uint, c_void};

    pub const LINKED: bool = false;
    static NOT_LINKED: &[u8] = b"SQLite isn't linked into this build\0";

    pub fn sqlite3_libversion_number() -> c_int {
        0
    }
    pub fn sqlite3_threadsafe() -> c_int {
        0
    }
    pub unsafe fn sqlite3_open_v2(
        _: *const c_char,
        _: *mut *mut RawDb,
        _: c_int,
        _: *const c_char,
    ) -> c_int {
        SQLITE_CANTOPEN
    }
    pub unsafe fn sqlite3_close_v2(_: *mut RawDb) -> c_int {
        0
    }
    pub unsafe fn sqlite3_extended_errcode(_: *mut RawDb) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_errmsg(_: *mut RawDb) -> *const c_char {
        NOT_LINKED.as_ptr().cast()
    }
    pub unsafe fn sqlite3_errstr(_: c_int) -> *const c_char {
        NOT_LINKED.as_ptr().cast()
    }
    pub unsafe fn sqlite3_busy_timeout(_: *mut RawDb, _: c_int) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_exec(
        _: *mut RawDb,
        _: *const c_char,
        _: Option<
            unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int,
        >,
        _: *mut c_void,
        _: *mut *mut c_char,
    ) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_free(_: *mut c_void) {}
    pub unsafe fn sqlite3_prepare_v3(
        _: *mut RawDb,
        _: *const c_char,
        _: c_int,
        _: c_uint,
        _: *mut *mut RawStmt,
        _: *mut *const c_char,
    ) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_finalize(_: *mut RawStmt) -> c_int {
        0
    }
    pub unsafe fn sqlite3_reset(_: *mut RawStmt) -> c_int {
        0
    }
    pub unsafe fn sqlite3_clear_bindings(_: *mut RawStmt) -> c_int {
        0
    }
    pub unsafe fn sqlite3_bind_parameter_count(_: *mut RawStmt) -> c_int {
        0
    }
    pub unsafe fn sqlite3_bind_null(_: *mut RawStmt, _: c_int) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_bind_int64(_: *mut RawStmt, _: c_int, _: i64) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_bind_text(
        _: *mut RawStmt,
        _: c_int,
        _: *const c_char,
        _: c_int,
        _: isize,
    ) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_bind_blob(
        _: *mut RawStmt,
        _: c_int,
        _: *const c_void,
        _: c_int,
        _: isize,
    ) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_step(_: *mut RawStmt) -> c_int {
        SQLITE_MISUSE
    }
    pub unsafe fn sqlite3_column_count(_: *mut RawStmt) -> c_int {
        0
    }
    pub unsafe fn sqlite3_column_type(_: *mut RawStmt, _: c_int) -> c_int {
        super::SQLITE_NULL
    }
    pub unsafe fn sqlite3_column_int64(_: *mut RawStmt, _: c_int) -> i64 {
        0
    }
    pub unsafe fn sqlite3_column_text(_: *mut RawStmt, _: c_int) -> *const u8 {
        std::ptr::null()
    }
    pub unsafe fn sqlite3_column_blob(_: *mut RawStmt, _: c_int) -> *const c_void {
        std::ptr::null()
    }
    pub unsafe fn sqlite3_column_bytes(_: *mut RawStmt, _: c_int) -> c_int {
        0
    }
    pub unsafe fn sqlite3_changes64(_: *mut RawDb) -> i64 {
        0
    }
    pub unsafe fn sqlite3_total_changes64(_: *mut RawDb) -> i64 {
        0
    }
    pub unsafe fn sqlite3_last_insert_rowid(_: *mut RawDb) -> i64 {
        0
    }
    pub unsafe fn sqlite3_get_autocommit(_: *mut RawDb) -> c_int {
        1
    }
    pub unsafe fn sqlite3_db_mutex(_: *mut RawDb) -> *mut RawMutex {
        std::ptr::null_mut()
    }
    pub unsafe fn sqlite3_mutex_enter(_: *mut RawMutex) {}
    pub unsafe fn sqlite3_mutex_leave(_: *mut RawMutex) {}
}

/// Whether SQLite is linked into this build (on the Pi, always).
pub fn available() -> bool {
    ffi::LINKED
}

/// The linked SQLite's version as a number (3054001 for 3.54.1); 0 without one.
pub fn version_number() -> i32 {
    ffi::sqlite3_libversion_number()
}

/// A failure, as SQLite reported it: its extended result code (the primary code is the low
/// byte, [`Error::primary`]) and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: i32,
    pub message: String,
}

impl Error {
    /// The primary result code (`SQLITE_BUSY`, `SQLITE_CONSTRAINT`, …).
    pub fn primary(&self) -> i32 {
        self.code & 0xff
    }

    /// Whether what was read is damaged: not SQLite's format any more, a value of a size none
    /// can have (SQLite may ask for the memory first, and says there is none), or a part of the
    /// file the card doesn't give back.
    pub fn damage(&self) -> bool {
        matches!(
            self.primary(),
            SQLITE_CORRUPT | SQLITE_NOTADB | SQLITE_TOOBIG | SQLITE_NOMEM
        ) || self.code == SQLITE_IOERR_READ
    }

    fn misuse(message: &str) -> Error {
        Error {
            code: SQLITE_MISUSE,
            message: message.to_string(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (SQLite {})", self.message, self.code)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// A C string SQLite owns, copied (lossily) into a `String`; empty for a null pointer.
fn copy_c_str(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: `p` is a NUL-terminated string from SQLite: errmsg's (valid until the next call
    // on the connection, made by this thread in this module only after the copy), errstr's
    // (static), or exec's error message (valid until sqlite3_free, called after the copy).
    // It is copied here at once.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// The open `sqlite3*`: closed when the last owner (the connection or one of its statements)
/// goes.
struct Handle(NonNull<RawDb>);

// SAFETY: the connection is opened with SQLITE_OPEN_FULLMUTEX after checking that the library
// is threadsafe (`sqlite3_threadsafe() != 0`), so SQLite serializes every call on it with its
// own mutex: the handle may be used, and closed, from any thread. What a call leaves behind
// for the next (the error message, the change count) is read under the connection's own
// mutex, held across the call and the read ([`Handle::lock`]), as sqlite3.h advises for the
// serialized mode.
unsafe impl Send for Handle {}
// SAFETY: as above; the serialized mode makes concurrent calls on the handle safe.
unsafe impl Sync for Handle {}

/// The connection's mutex, held: no other thread's call on the connection runs in between.
struct Locked<'h> {
    mutex: *mut RawMutex,
    _handle: &'h Handle,
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: entered by Handle::lock on this thread, left once here (the connection's
        // mutex: never null, `open_writable` refuses a connection without one).
        unsafe { ffi::sqlite3_mutex_leave(self.mutex) };
    }
}

impl Handle {
    fn raw(&self) -> *mut RawDb {
        self.0.as_ptr()
    }

    /// Whether the connection has its own mutex: SQLite's serialized mode is in force on it.
    fn serialized(&self) -> bool {
        // SAFETY: the handle is open; db_mutex only reads the connection's mutex pointer.
        !unsafe { ffi::sqlite3_db_mutex(self.raw()) }.is_null()
    }

    /// Enters the connection's mutex (recursive in the serialized mode, so SQLite's own
    /// calls made while it is held take it again freely) until the guard goes.
    fn lock(&self) -> Locked<'_> {
        // SAFETY: the handle is open; db_mutex returns its mutex, never null for a
        // connection `open_writable` accepted (it refuses one without).
        let mutex = unsafe { ffi::sqlite3_db_mutex(self.raw()) };
        // SAFETY: `mutex` is the connection's own, alive as long as the handle, which the
        // guard borrows.
        unsafe { ffi::sqlite3_mutex_enter(mutex) };
        Locked {
            mutex,
            _handle: self,
        }
    }

    /// The last error on this connection, for the result code `rc` a call returned. Called
    /// with the connection's mutex held since that call ([`Handle::lock`]).
    fn error(&self, rc: c_int) -> Error {
        // SAFETY: the handle is open (closed only on drop); errcode and errmsg read the
        // connection's last error, left by the caller's call: the caller holds the
        // connection's mutex, so no other thread's call has replaced or freed it.
        let (code, msg) = unsafe {
            (
                ffi::sqlite3_extended_errcode(self.raw()),
                ffi::sqlite3_errmsg(self.raw()),
            )
        };
        let message = copy_c_str(msg);
        // a code from another call in between would mislead: trust `rc` when they differ
        let code = if code & 0xff == rc & 0xff { code } else { rc };
        Error { code, message }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the last owner is going, so no statement is left (each holds the handle
        // until it is finalized); close_v2 would otherwise only defer the close.
        unsafe {
            ffi::sqlite3_close_v2(self.raw());
        }
    }
}

/// A database connection. `Send`, not `Sync`. Its statements hold its handle, so they may
/// outlive it; each run of one holds the connection's mutex.
pub struct Connection {
    db: Arc<Handle>,
    begin: RefCell<Option<Statement>>,
    commit: RefCell<Option<Statement>>,
    rollback: RefCell<Option<Statement>>,
}

/// A value bound to a statement's parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Null,
    Int(i64),
    Text(&'a str),
    Blob(&'a [u8]),
}

impl From<i64> for Value<'_> {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}

impl<'a> From<&'a str> for Value<'a> {
    fn from(v: &'a str) -> Self {
        Value::Text(v)
    }
}

impl<'a> From<&'a [u8]> for Value<'a> {
    fn from(v: &'a [u8]) -> Self {
        Value::Blob(v)
    }
}

impl<'a, T: Into<Value<'a>>> From<Option<T>> for Value<'a> {
    fn from(v: Option<T>) -> Self {
        v.map_or(Value::Null, Into::into)
    }
}

impl Connection {
    /// Opens the database file `path` for reading and writing, creating it if missing; never
    /// through a symbolic link. Refuses a SQLite built without thread safety. The caller
    /// decides where (the store refuses the shares).
    pub fn open_writable(path: &Path) -> Result<Connection> {
        if !available() {
            return Err(Error {
                code: SQLITE_CANTOPEN,
                message: "SQLite isn't linked into this build".to_string(),
            });
        }
        if ffi::sqlite3_threadsafe() == 0 {
            return Err(Error::misuse("SQLite was built without thread safety"));
        }
        let name = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Error::misuse("a database path with a NUL byte"))?;
        let mut raw: *mut RawDb = ptr::null_mut();
        let flags = SQLITE_OPEN_READWRITE
            | SQLITE_OPEN_CREATE
            | SQLITE_OPEN_FULLMUTEX
            | SQLITE_OPEN_NOFOLLOW
            | SQLITE_OPEN_EXRESCODE;
        // SAFETY: `name` is a NUL-terminated string alive for the call; `raw` is a valid
        // out-pointer; a null VFS name means the default one.
        let rc = unsafe { ffi::sqlite3_open_v2(name.as_ptr(), &mut raw, flags, ptr::null()) };
        let Some(nn) = NonNull::new(raw) else {
            // SAFETY: errstr takes any code and returns a static string.
            let msg = unsafe { ffi::sqlite3_errstr(rc) };
            return Err(Error {
                code: rc,
                message: copy_c_str(msg),
            });
        };
        // from here the handle is owned: dropped (closed) on every way out
        let db = Handle(nn);
        if rc != SQLITE_OK {
            return Err(db.error(rc));
        }
        // the serialized mode, which `Send` and `Sync` for the handle rest on: a process that
        // configured SQLite single- or multi-threaded at start makes FULLMUTEX ineffective,
        // and the connection then has no mutex
        if !db.serialized() {
            return Err(Error::misuse(
                "SQLite isn't in the serialized mode (the connection has no mutex)",
            ));
        }
        Ok(Connection {
            db: Arc::new(db),
            begin: RefCell::new(None),
            commit: RefCell::new(None),
            rollback: RefCell::new(None),
        })
    }

    /// How long a statement waits on another connection's lock before `SQLITE_BUSY`.
    pub fn set_busy_timeout(&self, ms: i32) -> Result<()> {
        let _lock = self.db.lock();
        // SAFETY: the handle is open; busy_timeout only sets a value on it.
        let rc = unsafe { ffi::sqlite3_busy_timeout(self.db.raw(), ms) };
        self.check(rc)
    }

    fn check(&self, rc: c_int) -> Result<()> {
        if rc == SQLITE_OK {
            Ok(())
        } else {
            Err(self.db.error(rc))
        }
    }

    /// Runs `sql`, one or more statements with no parameters and no rows wanted (the
    /// schema, pragmas). Fixed text of the crate's own only.
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        let text = CString::new(sql).map_err(|_| Error::misuse("SQL with a NUL byte"))?;
        let _lock = self.db.lock();
        let mut errmsg: *mut c_char = ptr::null_mut();
        // SAFETY: the handle is open, `text` NUL-terminated and alive for the call, no
        // callback; `errmsg` is a valid out-pointer, set to a string SQLite allocated (or
        // left null), which is copied and given back with sqlite3_free below.
        let rc = unsafe {
            ffi::sqlite3_exec(
                self.db.raw(),
                text.as_ptr(),
                None,
                ptr::null_mut(),
                &mut errmsg,
            )
        };
        let message = copy_c_str(errmsg);
        if !errmsg.is_null() {
            // SAFETY: `errmsg` came from SQLite's allocator and is freed once, here.
            unsafe { ffi::sqlite3_free(errmsg.cast::<c_void>()) };
        }
        if rc == SQLITE_OK {
            Ok(())
        } else {
            let mut e = self.db.error(rc);
            if !message.is_empty() {
                e.message = message;
            }
            Err(e)
        }
    }

    /// Prepares one statement, to be kept and run many times. Text after the first
    /// statement (other than blanks and a final `;`) is refused.
    pub fn prepare(&self, sql: &str) -> Result<Statement> {
        let len = c_int::try_from(sql.len()).map_err(|_| Error::misuse("SQL too long"))?;
        let _lock = self.db.lock();
        let mut raw: *mut RawStmt = ptr::null_mut();
        let mut tail: *const c_char = ptr::null();
        // SAFETY: the handle is open; `sql` is valid for `len` bytes (no NUL needed when the
        // length is given) and alive for the call; `raw` and `tail` are valid out-pointers.
        let rc = unsafe {
            ffi::sqlite3_prepare_v3(
                self.db.raw(),
                sql.as_ptr().cast::<c_char>(),
                len,
                SQLITE_PREPARE_PERSISTENT,
                &mut raw,
                &mut tail,
            )
        };
        if rc != SQLITE_OK {
            // SAFETY: on failure *raw is null or a statement to finalize; finalize(NULL) is
            // a no-op.
            unsafe { ffi::sqlite3_finalize(raw) };
            return Err(self.db.error(rc));
        }
        let Some(nn) = NonNull::new(raw) else {
            return Err(Error::misuse("no statement in the SQL"));
        };
        let stmt = Statement {
            raw: nn,
            db: Arc::clone(&self.db),
        };
        // the rest of the text after the statement: `tail` points into `sql`
        let used = (tail as usize).saturating_sub(sql.as_ptr() as usize);
        let rest = sql.get(used.min(sql.len())..).unwrap_or("");
        if !rest
            .trim_matches(|c: char| c.is_whitespace() || c == ';')
            .is_empty()
        {
            return Err(Error::misuse("more than one statement in the SQL"));
        }
        Ok(stmt)
    }

    fn run_kept(&self, slot: &RefCell<Option<Statement>>, sql: &str) -> Result<()> {
        let mut slot = slot
            .try_borrow_mut()
            .map_err(|_| Error::misuse("a transaction statement in use"))?;
        if slot.is_none() {
            *slot = Some(self.prepare(sql)?);
        }
        match slot.as_mut() {
            Some(stmt) => stmt.execute(&[]).map(|_| ()),
            None => Err(Error::misuse("no transaction statement")),
        }
    }

    /// `BEGIN IMMEDIATE`: a write transaction, its lock taken now (waiting up to the busy
    /// timeout), so a later write in it can't fail on a lock.
    pub fn begin(&self) -> Result<()> {
        self.run_kept(&self.begin, "BEGIN IMMEDIATE")
    }

    pub fn commit(&self) -> Result<()> {
        self.run_kept(&self.commit, "COMMIT")
    }

    pub fn rollback(&self) -> Result<()> {
        self.run_kept(&self.rollback, "ROLLBACK")
    }

    /// Whether a transaction is open.
    pub fn in_transaction(&self) -> bool {
        // SAFETY: the handle is open; get_autocommit only reads its state.
        unsafe { ffi::sqlite3_get_autocommit(self.db.raw()) == 0 }
    }

    /// Rows changed by the connection since it was opened (`sqlite3_total_changes64`).
    pub fn total_changes(&self) -> i64 {
        let _lock = self.db.lock();
        // SAFETY: the handle is open; total_changes64 only reads a counter.
        unsafe { ffi::sqlite3_total_changes64(self.db.raw()) }
    }

    /// The rowid of the last row inserted on this connection.
    pub fn last_insert_rowid(&self) -> i64 {
        let _lock = self.db.lock();
        // SAFETY: the handle is open; last_insert_rowid only reads a value.
        unsafe { ffi::sqlite3_last_insert_rowid(self.db.raw()) }
    }
}

/// A prepared statement; finalized on drop. It keeps its connection's handle alive.
pub struct Statement {
    raw: NonNull<RawStmt>,
    db: Arc<Handle>,
}

// SAFETY: in the serialized mode (see Handle) a statement may be used from any thread; the
// methods that run it take `&mut self`, so one thread runs it at a time. Not Sync.
unsafe impl Send for Statement {}

impl Drop for Statement {
    fn drop(&mut self) {
        // SAFETY: the statement is valid until here and finalized once; its handle is still
        // open (this struct holds it, and drops it only after this).
        unsafe {
            ffi::sqlite3_finalize(self.raw.as_ptr());
        }
    }
}

/// The current row of a running statement, read inside [`Statement::query`].
pub struct Row<'s> {
    stmt: &'s Statement,
    columns: c_int,
}

impl Row<'_> {
    fn index(&self, i: usize) -> Result<c_int> {
        match c_int::try_from(i) {
            Ok(i) if i < self.columns => Ok(i),
            _ => Err(Error {
                code: SQLITE_RANGE,
                message: format!("no column {i}"),
            }),
        }
    }

    fn is_null(&self, i: c_int) -> bool {
        // SAFETY: the statement is on a row (Row exists only between a SQLITE_ROW step and
        // the next step) and `i` is a column index checked against the column count.
        unsafe { ffi::sqlite3_column_type(self.stmt.raw.as_ptr(), i) == SQLITE_NULL }
    }

    /// The column as an integer; NULL is 0.
    pub fn int(&self, i: usize) -> Result<i64> {
        let i = self.index(i)?;
        // SAFETY: as in is_null.
        Ok(unsafe { ffi::sqlite3_column_int64(self.stmt.raw.as_ptr(), i) })
    }

    /// The column as an integer, `None` for NULL.
    pub fn opt_int(&self, i: usize) -> Result<Option<i64>> {
        let c = self.index(i)?;
        if self.is_null(c) {
            Ok(None)
        } else {
            self.int(i).map(Some)
        }
    }

    /// The column's bytes as SQLite gives them for a BLOB; NULL is empty.
    pub fn blob(&self, i: usize) -> Result<Vec<u8>> {
        let i = self.index(i)?;
        let p = self.stmt.raw.as_ptr();
        // SAFETY: as in is_null. column_blob first, then column_bytes (SQLite's documented
        // order); the pointer is valid for `n` bytes until the next step, reset or column
        // conversion on this statement, and the bytes are copied at once.
        unsafe {
            let data = ffi::sqlite3_column_blob(p, i);
            let n = ffi::sqlite3_column_bytes(p, i);
            match usize::try_from(n) {
                Ok(n) if n > 0 && !data.is_null() => {
                    Ok(std::slice::from_raw_parts(data.cast::<u8>(), n).to_vec())
                }
                _ => Ok(Vec::new()),
            }
        }
    }

    /// The column as text (what isn't UTF-8 replaced), `None` for NULL.
    pub fn opt_text(&self, i: usize) -> Result<Option<String>> {
        let c = self.index(i)?;
        if self.is_null(c) {
            return Ok(None);
        }
        let p = self.stmt.raw.as_ptr();
        // SAFETY: as in blob, with column_text then column_bytes (the text's length in
        // bytes, without the terminator).
        let bytes = unsafe {
            let data = ffi::sqlite3_column_text(p, c);
            let n = ffi::sqlite3_column_bytes(p, c);
            match usize::try_from(n) {
                Ok(n) if n > 0 && !data.is_null() => std::slice::from_raw_parts(data, n).to_vec(),
                _ => Vec::new(),
            }
        };
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// The column as text; NULL is empty.
    pub fn text(&self, i: usize) -> Result<String> {
        Ok(self.opt_text(i)?.unwrap_or_default())
    }
}

impl Statement {
    fn error(&self, rc: c_int) -> Error {
        self.db.error(rc)
    }

    /// Resets the statement and clears its bindings; its last run's error, if any, was
    /// already reported by step.
    fn reset(&mut self) {
        // SAFETY: the statement is valid; reset and clear_bindings take any state.
        unsafe {
            ffi::sqlite3_reset(self.raw.as_ptr());
            ffi::sqlite3_clear_bindings(self.raw.as_ptr());
        }
    }

    fn bind(&mut self, params: &[Value<'_>]) -> Result<()> {
        let p = self.raw.as_ptr();
        // SAFETY: the statement is valid; parameter_count only reads it.
        let expected = unsafe { ffi::sqlite3_bind_parameter_count(p) };
        if usize::try_from(expected).ok() != Some(params.len()) {
            return Err(Error {
                code: SQLITE_RANGE,
                message: format!("{} parameter(s) given, {expected} wanted", params.len()),
            });
        }
        for (n, v) in params.iter().enumerate() {
            let i = c_int::try_from(n + 1).map_err(|_| Error::misuse("too many parameters"))?;
            let too_big = || Error {
                code: SQLITE_TOOBIG,
                message: "a value too large to bind".to_string(),
            };
            // SAFETY: the statement is valid and reset (not running); `i` is in 1..=count;
            // text and blob pointers are valid for their length during the call, and
            // SQLITE_TRANSIENT makes SQLite copy them before returning.
            let rc = unsafe {
                match *v {
                    Value::Null => ffi::sqlite3_bind_null(p, i),
                    Value::Int(x) => ffi::sqlite3_bind_int64(p, i, x),
                    Value::Text(s) => {
                        let n = c_int::try_from(s.len()).map_err(|_| too_big())?;
                        ffi::sqlite3_bind_text(
                            p,
                            i,
                            s.as_ptr().cast::<c_char>(),
                            n,
                            SQLITE_TRANSIENT,
                        )
                    }
                    Value::Blob(b) => {
                        let n = c_int::try_from(b.len()).map_err(|_| too_big())?;
                        ffi::sqlite3_bind_blob(
                            p,
                            i,
                            b.as_ptr().cast::<c_void>(),
                            n,
                            SQLITE_TRANSIENT,
                        )
                    }
                }
            };
            if rc != SQLITE_OK {
                return Err(self.error(rc));
            }
        }
        Ok(())
    }

    fn step(&mut self) -> Result<bool> {
        // SAFETY: the statement is valid and bound; step runs it one row on.
        let rc = unsafe { ffi::sqlite3_step(self.raw.as_ptr()) };
        match rc {
            SQLITE_ROW => Ok(true),
            SQLITE_DONE => Ok(false),
            _ => Err(self.error(rc)),
        }
    }

    /// Runs the statement to its end with `params`; the rows it changed. Rows it returns
    /// are skipped.
    pub fn execute(&mut self, params: &[Value<'_>]) -> Result<usize> {
        let db = Arc::clone(&self.db);
        let _lock = db.lock();
        self.reset();
        let run = self.bind(params).and_then(|()| {
            while self.step()? {}
            // SAFETY: the handle is open; changes64 only reads a counter.
            let n = unsafe { ffi::sqlite3_changes64(self.db.raw()) };
            Ok(usize::try_from(n).unwrap_or(0))
        });
        self.reset();
        run
    }

    /// Runs the statement with `params` and maps every row with `f`.
    pub fn query<T>(
        &mut self,
        params: &[Value<'_>],
        mut f: impl FnMut(&Row<'_>) -> Result<T>,
    ) -> Result<Vec<T>> {
        let db = Arc::clone(&self.db);
        let _lock = db.lock();
        self.reset();
        let run = self.bind(params).and_then(|()| {
            // SAFETY: the statement is valid; column_count only reads it.
            let columns = unsafe { ffi::sqlite3_column_count(self.raw.as_ptr()) };
            let mut out = Vec::new();
            while self.step()? {
                out.push(f(&Row {
                    stmt: self,
                    columns,
                })?);
            }
            Ok(out)
        });
        self.reset();
        run
    }

    /// The first row mapped with `f`, if there is one.
    pub fn query_one<T>(
        &mut self,
        params: &[Value<'_>],
        mut f: impl FnMut(&Row<'_>) -> Result<T>,
    ) -> Result<Option<T>> {
        let db = Arc::clone(&self.db);
        let _lock = db.lock();
        self.reset();
        let run = self.bind(params).and_then(|()| {
            // SAFETY: as in query.
            let columns = unsafe { ffi::sqlite3_column_count(self.raw.as_ptr()) };
            if self.step()? {
                f(&Row {
                    stmt: self,
                    columns,
                })
                .map(Some)
            } else {
                Ok(None)
            }
        });
        self.reset();
        run
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Scratch;

    fn skip() -> bool {
        crate::testutil::no_sqlite()
    }

    #[test]
    fn opens_binds_steps_and_reads_columns() {
        if skip() {
            return;
        }
        assert!(version_number() >= 3_037_000, "{}", version_number());
        let s = Scratch::new("binding");
        let c = Connection::open_writable(&s.0).expect("open");
        c.execute_batch("CREATE TABLE t (i INTEGER, s TEXT, b BLOB, n INTEGER) STRICT;")
            .expect("schema");
        let mut ins = c
            .prepare("INSERT INTO t (i, s, b, n) VALUES (?, ?, ?, ?)")
            .expect("prepare");
        let name = [0x66, 0x6f, 0xff, 0x2e];
        assert_eq!(
            ins.execute(&[
                Value::Int(-7),
                Value::Text("Pâté"),
                Value::Blob(&name),
                Value::Null
            ]),
            Ok(1)
        );
        assert_eq!(c.last_insert_rowid(), 1);
        assert_eq!(
            ins.execute(&[
                Value::Int(i64::MAX),
                Value::Text(""),
                Value::Blob(&[]),
                Value::Int(3)
            ]),
            Ok(1)
        );
        let mut q = c
            .prepare("SELECT i, s, b, n FROM t ORDER BY rowid")
            .expect("prepare");
        let rows = q
            .query(&[], |r| {
                Ok((r.int(0)?, r.opt_text(1)?, r.blob(2)?, r.opt_int(3)?))
            })
            .expect("query");
        assert_eq!(
            rows,
            [
                (-7, Some("Pâté".to_string()), name.to_vec(), None),
                (i64::MAX, Some(String::new()), Vec::new(), Some(3))
            ]
        );
        let one = q.query_one(&[], |r| r.int(0)).expect("one");
        assert_eq!(one, Some(-7));
        let none = c
            .prepare("SELECT i FROM t WHERE i = ?")
            .expect("prepare")
            .query_one(&[Value::Int(5)], |r| r.int(0))
            .expect("none");
        assert_eq!(none, None);
        // a column out of range is an error, not a crash
        let e = q.query(&[], |r| r.int(9)).expect_err("range");
        assert_eq!(e.primary(), SQLITE_RANGE);
        // the statement is still usable after an error
        assert_eq!(q.query(&[], |r| r.int(0)).expect("again").len(), 2);
    }

    #[test]
    fn errors_are_values() {
        if skip() {
            return;
        }
        let s = Scratch::new("errors");
        let c = Connection::open_writable(&s.0).expect("open");
        let e = c.prepare("SELEKT 1").err().expect("syntax");
        assert_eq!(e.primary(), SQLITE_ERROR);
        assert!(e.message.contains("syntax"), "{e}");
        let e = c.prepare("SELECT 1; SELECT 2").err().expect("two");
        assert_eq!(e.primary(), SQLITE_MISUSE);
        assert!(c.prepare("SELECT 1;  ").is_ok());
        c.execute_batch("CREATE TABLE u (k INTEGER PRIMARY KEY, v TEXT NOT NULL) STRICT;")
            .expect("schema");
        let mut ins = c.prepare("INSERT INTO u VALUES (?, ?)").expect("prepare");
        assert_eq!(ins.execute(&[Value::Int(1), Value::Text("a")]), Ok(1));
        let e = ins
            .execute(&[Value::Int(1), Value::Text("b")])
            .expect_err("dup");
        assert_eq!(e.primary(), SQLITE_CONSTRAINT);
        let e = ins.execute(&[Value::Int(2)]).expect_err("count");
        assert_eq!(e.primary(), SQLITE_RANGE);
        // a STRICT table refuses a value of the wrong type
        c.execute_batch("CREATE TABLE w (n INTEGER) STRICT;")
            .expect("schema");
        let e = c
            .prepare("INSERT INTO w VALUES (?)")
            .expect("prepare")
            .execute(&[Value::Text("three")])
            .expect_err("strict");
        assert_eq!(e.primary(), SQLITE_CONSTRAINT);
        let e = c
            .execute_batch("INSERT INTO nowhere VALUES (1)")
            .expect_err("table");
        assert!(e.message.contains("nowhere"), "{e}");
        assert!(Connection::open_writable(Path::new("/proc/nope/x.sqlite")).is_err());
        assert!(Connection::open_writable(Path::new("a\0b")).is_err());
    }

    #[test]
    fn transactions_commit_and_roll_back() {
        if skip() {
            return;
        }
        let s = Scratch::new("tx");
        let c = Connection::open_writable(&s.0).expect("open");
        c.execute_batch("CREATE TABLE t (i INTEGER) STRICT;")
            .expect("schema");
        let mut ins = c.prepare("INSERT INTO t VALUES (?)").expect("prepare");
        let mut count = c.prepare("SELECT count(*) FROM t").expect("prepare");
        c.begin().expect("begin");
        assert!(c.in_transaction());
        ins.execute(&[Value::Int(1)]).expect("insert");
        c.rollback().expect("rollback");
        assert!(!c.in_transaction());
        assert_eq!(count.query_one(&[], |r| r.int(0)), Ok(Some(0)));
        c.begin().expect("begin");
        ins.execute(&[Value::Int(1)]).expect("insert");
        ins.execute(&[Value::Int(2)]).expect("insert");
        c.commit().expect("commit");
        assert_eq!(count.query_one(&[], |r| r.int(0)), Ok(Some(2)));
        let before = c.total_changes();
        c.begin().expect("begin");
        c.commit().expect("commit");
        assert_eq!(c.total_changes(), before);
        assert!(c.commit().is_err(), "no transaction to commit");
    }

    #[test]
    fn the_connection_moves_between_threads() {
        if skip() {
            return;
        }
        let s = Scratch::new("send");
        let c = Connection::open_writable(&s.0).expect("open");
        c.execute_batch("CREATE TABLE t (i INTEGER) STRICT; INSERT INTO t VALUES (4);")
            .expect("schema");
        // what `Send` rests on: the connection has its own mutex (open_writable refuses one
        // without: SQLite configured single- or multi-threaded in the process)
        assert!(c.db.serialized());
        let mut q = c.prepare("SELECT i FROM t").expect("prepare");
        let got = std::thread::spawn(move || {
            let v = q.query_one(&[], |r| r.int(0));
            drop(q);
            drop(c);
            v
        })
        .join()
        .expect("thread");
        assert_eq!(got, Ok(Some(4)));
    }

    #[test]
    fn without_sqlite_opening_fails_cleanly() {
        if available() {
            return;
        }
        let e = Connection::open_writable(Path::new("/tmp/x.sqlite"))
            .err()
            .expect("refused");
        assert_eq!(e.code, SQLITE_CANTOPEN);
    }
}
