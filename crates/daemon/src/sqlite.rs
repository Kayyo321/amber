//! The SQLite shim from `//crates/native:sqlite`, and a small typed layer over it. The shim keeps one
//! connection per process. Its functions' contracts are written in `crates/native/sqlite_shim.c`.

unsafe extern "C" {
    fn amber_db_open(path: &[u8]) -> i32;
    fn amber_db_close() -> i32;
    fn amber_db_exec(sql: &[u8]) -> i32;
    fn amber_db_prepare(sql: &[u8]) -> i32;
    fn amber_db_bind_int(handle: i32, index: i32, value: i64) -> i32;
    fn amber_db_bind_blob(handle: i32, index: i32, value: &[u8]) -> i32;
    fn amber_db_bind_null(handle: i32, index: i32) -> i32;
    fn amber_db_step(handle: i32) -> i32;
    fn amber_db_column_int(handle: i32, column: i32) -> i64;
    fn amber_db_column_size(handle: i32, column: i32) -> i64;
    fn amber_db_column_blob(handle: i32, column: i32, out: &mut [u8]) -> i64;
    fn amber_db_finalize(handle: i32) -> i32;
    fn amber_db_last_id() -> i64;
    fn amber_db_changes() -> i64;
}

/// A value to bind or read. Amber stores names and digests as BLOB and numbers as INTEGER, never TEXT,
/// so no name has to be UTF-8.
#[derive(Clone)]
pub enum Value {
    Int(i64),
    Blob(Vec<u8>),
    Null,
}

impl Value {
    pub fn int(&self) -> i64 {
        match self {
            Value::Int(value) => *value,
            _ => 0,
        }
    }

    pub fn blob(&self) -> Option<&[u8]> {
        match self {
            Value::Blob(bytes) => Some(bytes),
            _ => None,
        }
    }
}

/// SQLite's result code for an error.
#[derive(Clone, Copy, Debug)]
pub struct DbError(pub i32);

pub type DbResult<T> = Result<T, DbError>;

fn check(code: i32) -> DbResult<()> {
    if code < 0 { Err(DbError(0 - code)) } else { Ok(()) }
}

/// The process's one connection.
pub struct Db {
    _private: (),
}

impl Db {
    pub fn open(path: &[u8]) -> DbResult<Db> {
        let mut string = path.to_vec();
        string.push(0);
        check(unsafe { amber_db_open(&string) })?;
        Ok(Db { _private: () })
    }

    pub fn exec(&self, sql: &str) -> DbResult<()> {
        check(unsafe { amber_db_exec(sql.as_bytes()) })
    }

    /// Runs one statement with these parameters and returns every row. Each of the `columns` columns
    /// takes two values in a row, its bytes and its number: read them with `blob_at` and `int_at`.
    pub fn query(&self, sql: &str, params: &[Value], columns: usize) -> DbResult<Vec<Vec<Value>>> {
        let handle = unsafe { amber_db_prepare(sql.as_bytes()) };
        check(handle)?;
        let result = self.run(handle, params, columns);
        unsafe { amber_db_finalize(handle) };
        result
    }

    fn run(&self, handle: i32, params: &[Value], columns: usize) -> DbResult<Vec<Vec<Value>>> {
        for (i, param) in params.iter().enumerate() {
            let index = i as i32 + 1;
            check(match param {
                Value::Int(value) => unsafe { amber_db_bind_int(handle, index, *value) },
                Value::Blob(bytes) => unsafe { amber_db_bind_blob(handle, index, bytes) },
                Value::Null => unsafe { amber_db_bind_null(handle, index) },
            })?;
        }
        let mut rows = Vec::new();
        loop {
            let code = unsafe { amber_db_step(handle) };
            check(code)?;
            if code == 0 {
                return Ok(rows);
            }
            let mut row = Vec::new();
            for column in 0..columns {
                let column = column as i32;
                let size = unsafe { amber_db_column_size(handle, column) };
                if size < 0 {
                    row.push(Value::Null);
                    row.push(Value::Null);
                    continue;
                }
                // An INTEGER column reads as its decimal text through the blob call, so ask both and
                // let the caller pick by the column it named.
                let mut bytes = vec![0u8; size as usize];
                unsafe { amber_db_column_blob(handle, column, &mut bytes) };
                let int = unsafe { amber_db_column_int(handle, column) };
                row.push(Value::Blob(bytes));
                row.push(Value::Int(int));
            }
            rows.push(row);
        }
    }

    /// Runs one statement that returns no rows, and returns how many rows it changed.
    pub fn execute(&self, sql: &str, params: &[Value]) -> DbResult<i64> {
        self.query(sql, params, 0)?;
        Ok(unsafe { amber_db_changes() })
    }

    pub fn last_id(&self) -> i64 {
        unsafe { amber_db_last_id() }
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        unsafe { amber_db_close() };
    }
}

/// A row's column `i` as a BLOB, from what `query` returns: each column takes two values.
pub fn blob_at(row: &[Value], i: usize) -> Option<Vec<u8>> {
    match &row[2 * i] {
        Value::Blob(bytes) => Some(bytes.clone()),
        _ => None,
    }
}

/// A row's column `i` as an INTEGER. NULL reads as 0.
pub fn int_at(row: &[Value], i: usize) -> i64 {
    match &row[2 * i] {
        Value::Null => 0,
        _ => row[2 * i + 1].int(),
    }
}

/// Whether a row's column `i` is NULL.
pub fn is_null_at(row: &[Value], i: usize) -> bool {
    matches!(row[2 * i], Value::Null)
}
