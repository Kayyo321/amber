/*
 * Amber's SQLite shim: one connection per thread and a small table of prepared statements, behind
 * functions that take only numbers and (pointer, length) pairs, as Rattle passes a slice.
 *
 * Contract of every function, which crates/daemon/src/sqlite.rt repeats:
 *   - A slice argument points to that many readable bytes (or writable, for `out`), and the function
 *     reads or writes only those bytes and keeps no pointer to them after it returns.
 *   - An invalid statement handle gives -SQLITE_MISUSE except for column getters,
 *     which return their NULL sentinel. Integer getters return 0 for a missing value.
 *   - Status errors are negative SQLite result codes. No function aborts or longjmps.
 *   - Calls on separate threads use disjoint handles and connections.
 */
#include <sqlite3.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define MAX_STATEMENTS 64

static _Thread_local sqlite3 *db;
static _Thread_local sqlite3_stmt *statements[MAX_STATEMENTS];

static int fail(int code) { return code > 0 ? -code : -SQLITE_ERROR; }

static sqlite3_stmt *live(int handle) {
    if (handle < 0 || handle >= MAX_STATEMENTS) {
        return NULL;
    }
    return statements[handle];
}

static int is_string(const char *text, size_t len) {
    return len > 0 && text[len - 1] == '\0' && memchr(text, '\0', len) == text + len - 1;
}

/* Opens a NUL-terminated path read-only unless writable requests read/write and creation. */
int amber_db_open(const char *path, size_t path_len, int writable) {
    if (db != NULL || !is_string(path, path_len)) {
        return -SQLITE_MISUSE;
    }
    int flags = writable ? SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE : SQLITE_OPEN_READONLY;
    int code = sqlite3_open_v2(path, &db, flags | SQLITE_OPEN_NOMUTEX | SQLITE_OPEN_NOFOLLOW, NULL);
    if (code != SQLITE_OK) {
        sqlite3_close(db);
        db = NULL;
        return fail(code);
    }
    sqlite3_extended_result_codes(db, 0);
    return 0;
}

/* Finalizes every statement and closes the connection. */
int amber_db_close(void) {
    for (int i = 0; i < MAX_STATEMENTS; i++) {
        if (statements[i] != NULL) {
            sqlite3_finalize(statements[i]);
            statements[i] = NULL;
        }
    }
    int code = sqlite3_close(db);
    db = NULL;
    return code == SQLITE_OK ? 0 : fail(code);
}

/* Runs SQL with no results, which may be several statements. `sql` is exactly `sql_len` bytes. */
int amber_db_exec(const char *sql, size_t sql_len) {
    if (db == NULL || sql_len > 1000000) {
        return -SQLITE_MISUSE;
    }
    const char *at = sql;
    const char *end = sql + sql_len;
    while (at < end) {
        sqlite3_stmt *statement = NULL;
        const char *next = NULL;
        int code = sqlite3_prepare_v2(db, at, (int)(end - at), &statement, &next);
        if (code != SQLITE_OK) {
            return fail(code);
        }
        if (statement == NULL) {
            break;
        }
        do {
            code = sqlite3_step(statement);
        } while (code == SQLITE_ROW);
        sqlite3_finalize(statement);
        if (code != SQLITE_DONE) {
            return fail(code);
        }
        at = next;
    }
    return 0;
}

/* Prepares one statement and returns its handle. */
int amber_db_prepare(const char *sql, size_t sql_len) {
    if (db == NULL || sql_len > 1000000) {
        return -SQLITE_MISUSE;
    }
    for (int i = 0; i < MAX_STATEMENTS; i++) {
        if (statements[i] == NULL) {
            int code = sqlite3_prepare_v2(db, sql, (int)sql_len, &statements[i], NULL);
            if (code != SQLITE_OK || statements[i] == NULL) {
                sqlite3_finalize(statements[i]);
                statements[i] = NULL;
                return fail(code == SQLITE_OK ? SQLITE_MISUSE : code);
            }
            return i;
        }
    }
    return -SQLITE_FULL;
}

/* Parameters count from 1, as in SQLite. */
int amber_db_bind_int(int handle, int index, int64_t value) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL) return -SQLITE_MISUSE;
    int code = sqlite3_bind_int64(statement, index, value);
    return code == SQLITE_OK ? 0 : fail(code);
}

/* SQLite copies the bytes before this returns. */
int amber_db_bind_blob(int handle, int index, const uint8_t *value, size_t value_len) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL || value_len > INT32_MAX) return -SQLITE_MISUSE;
    int code = sqlite3_bind_blob(statement, index, value_len == 0 ? "" : (const void *)value, (int)value_len, SQLITE_TRANSIENT);
    return code == SQLITE_OK ? 0 : fail(code);
}

int amber_db_bind_null(int handle, int index) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL) return -SQLITE_MISUSE;
    int code = sqlite3_bind_null(statement, index);
    return code == SQLITE_OK ? 0 : fail(code);
}

/* 1 if a row is ready, 0 when done, or an error. After done or an error, the statement is reset. */
int amber_db_step(int handle) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL) return -SQLITE_MISUSE;
    int code = sqlite3_step(statement);
    if (code == SQLITE_ROW) return 1;
    sqlite3_reset(statement);
    sqlite3_clear_bindings(statement);
    return code == SQLITE_DONE ? 0 : fail(code);
}

/* Columns count from 0. A NULL reads as 0. */
int64_t amber_db_column_int(int handle, int column) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL || column < 0 || column >= sqlite3_data_count(statement)) return 0;
    return sqlite3_column_int64(statement, column);
}

/* The column's size in bytes, or -1 if it is NULL. */
int64_t amber_db_column_size(int handle, int column) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL || column < 0 || column >= sqlite3_data_count(statement) || sqlite3_column_type(statement, column) == SQLITE_NULL) return -1;
    return sqlite3_column_bytes(statement, column);
}

/* Copies up to `out_len` bytes of a BLOB or TEXT column and returns its whole size, or -1 if NULL. */
int64_t amber_db_column_blob(int handle, int column, uint8_t *out, size_t out_len) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL || column < 0 || column >= sqlite3_data_count(statement) || sqlite3_column_type(statement, column) == SQLITE_NULL) return -1;
    const void *bytes = sqlite3_column_blob(statement, column);
    int size = sqlite3_column_bytes(statement, column);
    size_t copied = (size_t)size < out_len ? (size_t)size : out_len;
    if (copied > 0 && bytes != NULL) memcpy(out, bytes, copied);
    return size;
}

int amber_db_finalize(int handle) {
    sqlite3_stmt *statement = live(handle);
    if (statement == NULL) return -SQLITE_MISUSE;
    statements[handle] = NULL;
    int code = sqlite3_finalize(statement);
    return code == SQLITE_OK ? 0 : fail(code);
}

/* Last inserted row id or number changed on this connection, or zero if closed. */
int64_t amber_db_last_id(void) { return db == NULL ? 0 : sqlite3_last_insert_rowid(db); }

int64_t amber_db_changes(void) { return db == NULL ? 0 : sqlite3_changes64(db); }
