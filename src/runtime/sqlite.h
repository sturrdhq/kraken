/* ============================================================================
 * std/sqlite: databases
 *
 * Needs KRAKEN_RUNTIME_H, text.h, sys.h and clock.h before it, and also sync.h if the
 * program has tasks. The program has to be linked with SQLite (see sqlite.rs).
 *
 * Errors
 * - A function that can fail returns an `int` like the ones in sys.h. Ask
 *   `kr_db_err_kind` and `kr_db_err_text` about it, which also know the others.
 * - `why` gets what SQLite says about it, such as "UNIQUE constraint failed:
 *   users.email". It is always set: to the empty text first, and to a message if the
 *   function fails. So the caller drops it once, in both cases. It may be NULL.
 *
 * Counting
 * - Parameters count from 1, like ?1 in SQL. Columns count from 0, like a list.
 *   Any other number is an error.
 *
 * Tasks
 * - Several tasks can use one connection at the same time, each with its own
 *   statements. One statement is only for one task at a time.
 * - A connection has one transaction, one `kr_db_changes` and one `kr_db_last_id`
 *   for everybody who uses it. Tasks that write should each open their own.
 * - A task that waits in `kr_db_begin` for its turn to write gives its thread to other
 *   tasks. Everything else keeps the thread, also a single INSERT that has to wait.
 *
 * Files
 * - The program may not open the file of an open database in another way, such as
 *   with std/fs. When it closes that again, the system also takes away the locks of
 *   SQLite, and two writers can damage the file.
 * ============================================================================ */
#ifndef KR_STD_SQLITE
#define KR_STD_SQLITE

#if defined(KR_TASKS) && !defined(KR_STD_TASKS)
#error "in a program with tasks, sync.h has to come before sqlite.h"
#endif

#include <limits.h>
#include <math.h>
#include <pthread.h>
#include <stdatomic.h>

/* ---- From sqlite3.h ----
 *
 * Only what this file uses. A test compares it with the real one. */

typedef struct sqlite3 sqlite3;
typedef struct sqlite3_stmt sqlite3_stmt;
typedef struct sqlite3_mutex sqlite3_mutex;

int sqlite3_initialize(void);
int sqlite3_open_v2(const char*, sqlite3**, int, const char*);
int sqlite3_close(sqlite3*);
int sqlite3_db_config(sqlite3*, int, ...);
int sqlite3_db_readonly(sqlite3*, const char*);
int sqlite3_busy_timeout(sqlite3*, int);
int sqlite3_exec(sqlite3*, const char*, int (*)(void*, int, char**, char**), void*, char**);
int sqlite3_get_autocommit(sqlite3*);
long long int sqlite3_changes64(sqlite3*);
long long int sqlite3_last_insert_rowid(sqlite3*);
const char* sqlite3_errmsg(sqlite3*);
const char* sqlite3_errstr(int);
sqlite3_mutex* sqlite3_db_mutex(sqlite3*);
void sqlite3_mutex_enter(sqlite3_mutex*);
void sqlite3_mutex_leave(sqlite3_mutex*);

int sqlite3_prepare_v3(sqlite3*, const char*, int, unsigned int, sqlite3_stmt**, const char**);
int sqlite3_step(sqlite3_stmt*);
int sqlite3_reset(sqlite3_stmt*);
int sqlite3_clear_bindings(sqlite3_stmt*);
int sqlite3_finalize(sqlite3_stmt*);

int sqlite3_bind_parameter_count(sqlite3_stmt*);
int sqlite3_bind_parameter_index(sqlite3_stmt*, const char*);
int sqlite3_bind_null(sqlite3_stmt*, int);
int sqlite3_bind_int64(sqlite3_stmt*, int, long long int);
int sqlite3_bind_double(sqlite3_stmt*, int, double);
int sqlite3_bind_text64(sqlite3_stmt*, int, const char*, unsigned long long int, void (*)(void*),
                        unsigned char);
int sqlite3_bind_blob64(sqlite3_stmt*, int, const void*, unsigned long long int, void (*)(void*));

int sqlite3_column_count(sqlite3_stmt*);
int sqlite3_data_count(sqlite3_stmt*);
const char* sqlite3_column_name(sqlite3_stmt*, int);
int sqlite3_column_type(sqlite3_stmt*, int);
long long int sqlite3_column_int64(sqlite3_stmt*, int);
double sqlite3_column_double(sqlite3_stmt*, int);
const unsigned char* sqlite3_column_text(sqlite3_stmt*, int);
const void* sqlite3_column_blob(sqlite3_stmt*, int);
int sqlite3_column_bytes(sqlite3_stmt*, int);

enum {
    KR_SQLITE_OK = 0,
    KR_SQLITE_PERM = 3,
    KR_SQLITE_BUSY = 5,
    KR_SQLITE_LOCKED = 6,
    KR_SQLITE_NOMEM = 7,
    KR_SQLITE_READONLY = 8,
    KR_SQLITE_FULL = 13,
    KR_SQLITE_CANTOPEN = 14,
    KR_SQLITE_PROTOCOL = 15,
    KR_SQLITE_TOOBIG = 18,
    KR_SQLITE_AUTH = 23,
    KR_SQLITE_ROW = 100,
    KR_SQLITE_DONE = 101,
    KR_SQLITE_CONSTRAINT_PRIMARYKEY = 1555,
    KR_SQLITE_CONSTRAINT_UNIQUE = 2067,
    KR_SQLITE_CONSTRAINT_ROWID = 2579,
    KR_SQLITE_IOERR_NOMEM = 3082,

    KR_SQLITE_OPEN_READONLY = 0x1,
    KR_SQLITE_OPEN_READWRITE = 0x2,
    KR_SQLITE_OPEN_CREATE = 0x4,
    KR_SQLITE_OPEN_FULLMUTEX = 0x10000,
    KR_SQLITE_OPEN_EXRESCODE = 0x2000000,

    KR_SQLITE_DBCONFIG_DEFENSIVE = 1010,
    KR_SQLITE_UTF8 = 1,
};

/* SQLite makes its own copy of the value. */
#define KR_SQLITE_COPY ((void (*)(void*))(intptr_t)-1)

/* ---- End of sqlite3.h ---- */

/* ---- Errors ---- */

#define KR_ERR_DB_STATEMENT (-901) /* the SQL is not exactly one statement */
#define KR_ERR_DB_INDEX (-902)     /* there is no parameter or column with this number */
#define KR_ERR_DB_TYPE (-903)      /* the column holds a value of another type */
#define KR_ERR_DB_NO_ROW (-904)    /* the statement is not at a row */
#define KR_ERR_DB_NAN (-905)       /* SQLite would store NaN as NULL */
#define KR_ERR_DB(code) (-1000 - (code)) /* a code from SQLite, also an "extended" one */

/* Somebody else is in the way. Trying again later can help.
 *
 * For KR_SQLITE_PROTOCOL ("locking protocol"), SQLite has tried to start for about 10 seconds. That
 * can happen on a very busy computer. SQLite then gives up, whatever the waiting time is. */
KR_UNUSED static bool kr_db_is_busy(int code) {
    return (code & 255) == KR_SQLITE_BUSY || (code & 255) == KR_SQLITE_PROTOCOL;
}

KR_UNUSED static KrErrKind kr_db_err_kind(int err) {
    if (err > KR_ERR_DB(0)) return kr_err_kind(err);
    int code = -(err + 1000);
    switch (code) {
    case KR_SQLITE_CONSTRAINT_PRIMARYKEY:
    case KR_SQLITE_CONSTRAINT_ROWID:
    case KR_SQLITE_CONSTRAINT_UNIQUE: return KR_KIND_EXISTS;
    default: break;
    }
    switch (code & 255) {
    case KR_SQLITE_BUSY:
    case KR_SQLITE_PROTOCOL:
    case KR_SQLITE_LOCKED: return KR_KIND_TIMED_OUT;
    case KR_SQLITE_PERM:
    case KR_SQLITE_READONLY:
    case KR_SQLITE_AUTH: return KR_KIND_DENIED;
    case KR_SQLITE_FULL: return KR_KIND_NO_SPACE;
    case KR_SQLITE_TOOBIG: return KR_KIND_TOO_LARGE;
    default: return KR_KIND_OTHER;
    }
}

KR_UNUSED static KrStr kr_db_err_text(int err) {
    const char* text;
    switch (err) {
    case KR_ERR_DB_STATEMENT: text = "This needs exactly one SQL statement"; break;
    case KR_ERR_DB_INDEX: text = "There is no parameter or column with this number"; break;
    case KR_ERR_DB_TYPE: text = "The column holds a value of another type"; break;
    case KR_ERR_DB_NO_ROW: text = "The statement is not at a row"; break;
    case KR_ERR_DB_NAN: text = "A database cannot store NaN"; break;
    case KR_ERR_ZERO_BYTE: text = "The text contains a zero byte"; break;
    default:
        if (err > KR_ERR_DB(0)) return kr_err_text(err);
        text = sqlite3_errstr(-(err + 1000));
    }
    return kr_str_from_view(kr_strview_lit(text, strlen(text)));
}

KR_UNUSED static void kr_db_why_start(KrStr* why) {
    if (why != NULL) *why = (KrStr){NULL, 0, 0};
}

/* For errors that SQLite did not find itself. */
KR_UNUSED static int kr_db_refuse(int err, KrStr* why) {
    if (why != NULL) *why = kr_db_err_text(err);
    return err;
}

/* A code from SQLite as an error. Without memory a program cannot go on. */
KR_UNUSED static int kr_db_err(int code) {
    if (code == KR_SQLITE_OK) return 0;
    if ((code & 255) == KR_SQLITE_NOMEM || code == KR_SQLITE_IOERR_NOMEM) kr_panic("out of memory");
    return KR_ERR_DB(code);
}

/* ---- Connections ---- */

/* The connection and each of its statements are owners, and the last one closes it.
 * So they can be dropped in any order. (SQLite can do this itself, but then a
 * statement no longer finds its error messages.) */
typedef struct KrDbOpen {
    sqlite3* h;
    int64_t wait_ms; /* how long to wait while others write */
    atomic_size_t owners;
} KrDbOpen;

typedef struct KrDb {
    KrDbOpen* open;
} KrDb;

KR_UNUSED static void kr_db_release(KrDbOpen* open) {
    /* The last owner has to see everything the others did before they let go. */
    if (atomic_fetch_sub_explicit(&open->owners, 1u, memory_order_acq_rel) != 1u) return;
    if (sqlite3_close(open->h) != KR_SQLITE_OK) kr_panic("closed a database that is still in use");
    kr_free(open, sizeof(KrDbOpen));
}

/* A transaction that is still open is undone when the connection closes. */
KR_UNUSED static void kr_db_drop(KrDb* db) {
    if (db->open != NULL) kr_db_release(db->open);
    db->open = NULL;
}

/* Keep the lock from the call until after `kr_db_fail`, so that the message is about
 * this call and not about one from another task. A task can lock it more than once. */
KR_UNUSED static void kr_db_lock(sqlite3* h) { sqlite3_mutex_enter(sqlite3_db_mutex(h)); }
KR_UNUSED static void kr_db_unlock(sqlite3* h) { sqlite3_mutex_leave(sqlite3_db_mutex(h)); }

KR_UNUSED static int kr_db_fail(sqlite3* h, int code, KrStr* why) {
    int err = kr_db_err(code);
    if (why == NULL) return err;
    const char* said = sqlite3_errmsg(h);
    KrStrView text = kr_strview_lit(said, strlen(said));
    *why = kr_utf8_valid(text) ? kr_str_from_view(text) : kr_db_err_text(err);
    return err;
}

KR_UNUSED static int kr_db_run(sqlite3* h, const char* sql, KrStr* why) {
    kr_db_lock(h);
    int code = sqlite3_exec(h, sql, NULL, NULL, NULL);
    int err = code == KR_SQLITE_OK ? 0 : kr_db_fail(h, code, why);
    kr_db_unlock(h);
    return err;
}

static pthread_once_t kr_db_once = PTHREAD_ONCE_INIT;

/* SQLite also does this by itself, but not in a way that ThreadSanitizer accepts. */
KR_UNUSED static void kr_db_start(void) {
    if (sqlite3_initialize() != KR_SQLITE_OK) kr_panic("could not start SQLite");
}

/* SQLite only says that it could not open or write the file, so this looks for the
 * reason. Returns 0 if it finds none. It may not open the file: see "Files" above. */
KR_UNUSED static int kr_db_no_open(const char* name, bool read_only) {
    struct stat st;
    if (stat(name, &st) == 0) {
        if (S_ISDIR(st.st_mode)) return EISDIR;
        if (access(name, read_only ? R_OK : R_OK | W_OK) != 0) return errno;
    } else if (errno != ENOENT || read_only) {
        return errno;
    }
    /* SQLite makes more files next to this one. */
    const char* end = strrchr(name, '/');
    KrStr folder;
    if (end == NULL) folder = kr_str_from_view(kr_strview_lit("./", 3));
    else {
        folder = kr_str_from_view(kr_strview_lit(name, (size_t)(end - name) + 2u));
        folder.ptr[folder.len - 1u] = 0;
    }
    const char* in = (const char*)folder.ptr;
    int err = stat(in, &st) != 0 || access(in, W_OK | X_OK) != 0 ? errno : 0;
    kr_str_drop(&folder);
    return err;
}

KR_UNUSED static int kr_db_set_wait(sqlite3* h, int64_t ms) {
    return sqlite3_busy_timeout(h, ms < 0 || ms > INT_MAX ? INT_MAX : (int)ms);
}

/* In a task, only the task waits, and others use its thread. */
KR_UNUSED static void kr_db_pause(int64_t ms) {
#if defined(KR_TASKS)
    kr_task_sleep_ms(ms);
#else
    kr_time_sleep_ms(ms);
#endif
}

KR_UNUSED static int kr_db_set_up(sqlite3* h, int64_t wait_ms, bool read_only) {
    /* SQL cannot damage the file, for example through the inner tables of a search. */
    int code = sqlite3_db_config(h, KR_SQLITE_DBCONFIG_DEFENSIVE, 1, (int*)NULL);
    if (code != KR_SQLITE_OK) return code;
    /* The first real look at the file. Switching to WAL can fail at once if others open
     * the file as well, also with a waiting time, so this does the waiting itself. */
    const char* first = read_only ? "PRAGMA schema_version" : "PRAGMA journal_mode=WAL";
    int64_t limit = kr_time_limit(wait_ms);
    for (;;) {
        code = sqlite3_exec(h, first, NULL, NULL, NULL);
        if (!kr_db_is_busy(code) || kr_time_left(limit) == 0) break;
        kr_db_pause(1);
    }
    if (code != KR_SQLITE_OK) return code;
    code = kr_db_set_wait(h, wait_ms);
    if (code != KR_SQLITE_OK) return code;
    return sqlite3_exec(h, "PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON", NULL, NULL, NULL);
}

KR_UNUSED static int kr_db_open_as(KrStrView path, int64_t wait_ms, bool read_only, KrDb* out,
                                   KrStr* why) {
    *out = (KrDb){NULL};
    kr_db_why_start(why);
    /* For SQLite, an empty name means a temporary file. */
    if (path.len == 0) return kr_db_refuse(ENOENT, why);
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return kr_db_refuse(err, why);
    const char* file = (const char*)name.ptr;
    if (pthread_once(&kr_db_once, kr_db_start) != 0) kr_panic("could not start SQLite");
    kr_sys_more_files(); /* each open database needs two or three */

    /* Without SQLITE_OPEN_URI, a name that starts with "file:" is only a name. */
    int flags = read_only ? KR_SQLITE_OPEN_READONLY : KR_SQLITE_OPEN_READWRITE | KR_SQLITE_OPEN_CREATE;
    flags |= KR_SQLITE_OPEN_FULLMUTEX | KR_SQLITE_OPEN_EXRESCODE;
    sqlite3* h = NULL;
    int code = sqlite3_open_v2(file, &h, flags, NULL);
    if (h == NULL) kr_panic("out of memory");
    /* SQLite opens a file that it cannot write for reading only, without an error. */
    bool cannot_write = code == KR_SQLITE_OK && !read_only && sqlite3_db_readonly(h, "main") == 1;
    if (code == KR_SQLITE_OK && !cannot_write) code = kr_db_set_up(h, wait_ms, read_only);
    if (cannot_write) code = KR_SQLITE_READONLY;
    if (code != KR_SQLITE_OK) {
        int group = code & 255;
        bool look = group == KR_SQLITE_CANTOPEN || group == KR_SQLITE_READONLY;
        int reason = look ? kr_db_no_open(file, read_only) : 0;
        if (reason == 0 && cannot_write) reason = EACCES;
        err = reason != 0 ? kr_db_refuse(reason, why) : kr_db_fail(h, code, why);
    }
    kr_str_drop(&name);
    if (err != 0) {
        sqlite3_close(h);
        return err;
    }
    out->open = (KrDbOpen*)kr_xmalloc(sizeof(KrDbOpen));
    out->open->h = h;
    out->open->wait_ms = wait_ms;
    atomic_init(&out->open->owners, 1u);
    return 0;
}

/* Opens a database file, and makes it if there is none. The name ":memory:" is a new
 * database in memory, only for this connection.
 *
 * `wait_ms` is how long to wait while another connection writes, here and in
 * everything that uses this connection: below 0 for no limit, and 0 to not wait.
 *
 * One connection can write while others read, also from other programs (WAL). After a
 * power cut, the last few transactions can be missing, but the file is not damaged.
 * This needs a disk in this computer, not one in the network. */
KR_UNUSED static int kr_db_open(KrStrView path, int64_t wait_ms, KrDb* out, KrStr* why) {
    return kr_db_open_as(path, wait_ms, false, out, why);
}

/* Opens a file that has to exist, and never changes it. In a folder where the program
 * cannot write, that only works if the file was saved without WAL: run "PRAGMA
 * journal_mode=DELETE" at the end when you make it. */
KR_UNUSED static int kr_db_open_readonly(KrStrView path, int64_t wait_ms, KrDb* out, KrStr* why) {
    return kr_db_open_as(path, wait_ms, true, out, why);
}

/* The same limit as in SQLite. */
#define KR_DB_SQL_MOST ((size_t)1000000000)

KR_UNUSED static int kr_db_check_sql(KrStrView sql) {
    if (sql.len > KR_DB_SQL_MOST) return KR_ERR_TOO_LARGE;
    return sql.len > 0 && memchr(sql.ptr, 0, sql.len) != NULL ? KR_ERR_ZERO_BYTE : 0;
}

/* Runs any number of statements, and ignores the rows they give. It is for SQL that
 * the program itself contains, such as the one that makes the tables. If a statement
 * fails, the ones before it have already run, unless they are in a transaction. */
KR_UNUSED static int kr_db_exec(KrDb db, KrStrView sql, KrStr* why) {
    kr_db_why_start(why);
    int err = kr_db_check_sql(sql);
    if (err != 0) return kr_db_refuse(err, why);
    KrStr copy;
    kr_sys_name(sql, &copy);
    err = kr_db_run(db.open->h, (const char*)copy.ptr, why);
    kr_str_drop(&copy);
    return err;
}

/* How many rows the last INSERT, UPDATE or DELETE changed. 0 if it failed. */
KR_UNUSED static int64_t kr_db_changes(KrDb db) { return sqlite3_changes64(db.open->h); }

/* The rowid of the last row that was added, or 0. */
KR_UNUSED static int64_t kr_db_last_id(KrDb db) { return sqlite3_last_insert_rowid(db.open->h); }

/* ---- Transactions ---- */

/* SQLite would keep the thread while it waits. If enough tasks do that, no thread is left for the
 * one that has to finish first. So here SQLite does not wait at all, and this tries again and
 * again. */
KR_UNUSED static int kr_db_begin_write(KrDb db, KrStr* why) {
    sqlite3* h = db.open->h;
    int64_t limit = kr_time_limit(db.open->wait_ms);
    for (int64_t pause = 1;; pause = pause < 16 ? pause * 2 : pause) {
        kr_db_lock(h);
        int code = kr_db_set_wait(h, 0);
        if (code == KR_SQLITE_OK) code = sqlite3_exec(h, "BEGIN IMMEDIATE", NULL, NULL, NULL);
        bool again = kr_db_is_busy(code) && kr_time_left(limit) > 0;
        int err = code == KR_SQLITE_OK || again ? 0 : kr_db_fail(h, code, why);
        kr_db_set_wait(h, db.open->wait_ms);
        kr_db_unlock(h);
        if (!again) return err;
        kr_db_pause(pause);
    }
}

/* Use `write` if the transaction changes anything. It then waits for its turn here.
 * Without it, a transaction that first reads and then writes fails, without waiting,
 * if somebody else wrote in between. */
KR_UNUSED static int kr_db_begin(KrDb db, bool write, KrStr* why) {
    kr_db_why_start(why);
    return write ? kr_db_begin_write(db, why) : kr_db_run(db.open->h, "BEGIN", why);
}

/* If this fails, the transaction may still be open: try again, or undo it. */
KR_UNUSED static int kr_db_commit(KrDb db, KrStr* why) {
    kr_db_why_start(why);
    return kr_db_run(db.open->h, "COMMIT", why);
}

KR_UNUSED static bool kr_db_in_transaction(KrDb db) { return sqlite3_get_autocommit(db.open->h) == 0; }

/* Undoes the transaction. After some errors, such as a full disk, SQLite has already
 * done that, so it is fine if there is none. */
KR_UNUSED static int kr_db_rollback(KrDb db, KrStr* why) {
    kr_db_why_start(why);
    sqlite3* h = db.open->h;
    kr_db_lock(h);
    int err = kr_db_in_transaction(db) ? kr_db_run(h, "ROLLBACK", why) : 0;
    kr_db_unlock(h);
    return err;
}

/* ---- Statements ---- */

typedef struct KrStmtOpen {
    KrDbOpen* db;
    sqlite3_stmt* h;
    bool started; /* it has to be reset before its parameters can change */
    bool row;     /* it is at a row */
    bool ended;   /* there are no more rows */
} KrStmtOpen;

typedef struct KrStmt {
    KrStmtOpen* open;
} KrStmt;

/* Whether there are only spaces, semicolons and comments. This does not ask SQLite,
 * because that already runs some PRAGMA statements when it only has to read them. */
KR_UNUSED static bool kr_db_is_blank(const uint8_t* s, size_t len) {
    size_t i = 0;
    while (i < len) {
        uint8_t next = i + 1 < len ? s[i + 1] : 0;
        if (s[i] == ' ' || s[i] == ';' || s[i] == '\t' || s[i] == '\n' || s[i] == '\f' || s[i] == '\r') {
            i++;
        } else if (s[i] == '-' && next == '-') {
            while (i < len && s[i] != '\n') i++;
        } else if (s[i] == '/' && next == '*') {
            i += 2;
            while (i < len && !(s[i] == '*' && i + 1 < len && s[i + 1] == '/')) i++;
            i = i < len ? i + 2 : len;
        } else {
            return false;
        }
    }
    return true;
}

/* Reads exactly one statement. Values never go into the SQL text itself: write ?1 or
 * :name there, and give the value to one of the functions below. */
KR_UNUSED static int kr_db_prepare(KrDb db, KrStrView sql, KrStmt* out, KrStr* why) {
    *out = (KrStmt){NULL};
    kr_db_why_start(why);
    int err = kr_db_check_sql(sql);
    if (err != 0) return kr_db_refuse(err, why);
    if (kr_db_is_blank(sql.ptr, sql.len)) return kr_db_refuse(KR_ERR_DB_STATEMENT, why);
    sqlite3* h = db.open->h;
    sqlite3_stmt* s = NULL;
    const char* rest = NULL;
    kr_db_lock(h);
    int code = sqlite3_prepare_v3(h, (const char*)sql.ptr, (int)sql.len, 0, &s, &rest);
    if (code != KR_SQLITE_OK) err = kr_db_fail(h, code, why);
    kr_db_unlock(h);
    if (err != 0) return err;
    size_t used = (size_t)((const uint8_t*)rest - sql.ptr);
    if (s == NULL || !kr_db_is_blank(sql.ptr + used, sql.len - used)) {
        sqlite3_finalize(s);
        return kr_db_refuse(KR_ERR_DB_STATEMENT, why);
    }
    atomic_fetch_add_explicit(&db.open->owners, 1u, memory_order_relaxed);
    out->open = (KrStmtOpen*)kr_xmalloc(sizeof(KrStmtOpen));
    *out->open = (KrStmtOpen){db.open, s, false, false, false};
    return 0;
}

KR_UNUSED static void kr_stmt_drop(KrStmt* s) {
    if (s->open == NULL) return;
    sqlite3_finalize(s->open->h);
    kr_db_release(s->open->db);
    kr_free(s->open, sizeof(KrStmtOpen));
    s->open = NULL;
}

KR_UNUSED static void kr_stmt_rewind(KrStmtOpen* s) {
    /* This returns the error of the last step again, which was already reported. */
    if (s->started) sqlite3_reset(s->h);
    s->started = s->row = s->ended = false;
}

/* Back to the start, and all parameters are NULL again. */
KR_UNUSED static void kr_stmt_reset(KrStmt s) {
    kr_stmt_rewind(s.open);
    sqlite3_clear_bindings(s.open->h);
}

/* Goes to the next row. `row` is false after the last one, and stays false until the
 * statement starts again. A statement without rows does all its work in the first
 * step. After an error it is back at the start and keeps its parameters.
 *
 * While it is at a row, it holds on to the database as it was at the first one. So
 * reset or drop it if you do not read all rows, or the file next to the database that
 * collects the changes keeps growing. */
KR_UNUSED static int kr_stmt_step(KrStmt stmt, bool* row, KrStr* why) {
    KrStmtOpen* s = stmt.open;
    *row = s->row = false;
    kr_db_why_start(why);
    if (s->ended) return 0;
    int err = 0;
    kr_db_lock(s->db->h);
    s->started = true;
    int code = sqlite3_step(s->h);
    if (code == KR_SQLITE_ROW) *row = s->row = true;
    else if (code == KR_SQLITE_DONE) s->ended = true;
    else {
        err = kr_db_fail(s->db->h, code, why);
        kr_stmt_rewind(s);
    }
    kr_db_unlock(s->db->h);
    return err;
}

/* ---- Parameters ----
 *
 * They count from 1. SQLite copies the value. A parameter without one is NULL. If the
 * statement has already started, a new value takes it back to the start. The other
 * parameters stay. */

/* The largest number of a parameter, or 0 if there are none. */
KR_UNUSED static int64_t kr_stmt_params(KrStmt s) { return sqlite3_bind_parameter_count(s.open->h); }

/* The number of a parameter with a name, written as in the SQL: ":name". 0 if there is
 * none. */
KR_UNUSED static int64_t kr_stmt_param(KrStmt s, KrStrView name) {
    KrStr copy;
    if (kr_sys_name(name, &copy) != 0) return 0;
    int at = sqlite3_bind_parameter_index(s.open->h, (const char*)copy.ptr);
    kr_str_drop(&copy);
    return at;
}

KR_UNUSED static int kr_stmt_set(KrStmt s, int64_t at) {
    if (at < 1 || at > kr_stmt_params(s)) return KR_ERR_DB_INDEX;
    kr_stmt_rewind(s.open);
    return 0;
}

KR_UNUSED static int kr_stmt_bind_null(KrStmt s, int64_t at) {
    int err = kr_stmt_set(s, at);
    return err != 0 ? err : kr_db_err(sqlite3_bind_null(s.open->h, (int)at));
}

KR_UNUSED static int kr_stmt_bind_int(KrStmt s, int64_t at, int64_t v) {
    int err = kr_stmt_set(s, at);
    return err != 0 ? err : kr_db_err(sqlite3_bind_int64(s.open->h, (int)at, v));
}

KR_UNUSED static int kr_stmt_bind_float(KrStmt s, int64_t at, double v) {
    if (isnan(v)) return KR_ERR_DB_NAN;
    int err = kr_stmt_set(s, at);
    return err != 0 ? err : kr_db_err(sqlite3_bind_double(s.open->h, (int)at, v));
}

/* For SQLite, a pointer that is NULL means the value NULL, but the pointer of an empty
 * Kraken text can be NULL too. So those become "". */

KR_UNUSED static int kr_stmt_bind_text(KrStmt s, int64_t at, KrStrView v) {
    /* Many functions in SQL stop at a zero byte. */
    if (v.len > 0 && memchr(v.ptr, 0, v.len) != NULL) return KR_ERR_ZERO_BYTE;
    int err = kr_stmt_set(s, at);
    if (err != 0) return err;
    const char* from = v.len > 0 ? (const char*)v.ptr : "";
    return kr_db_err(
        sqlite3_bind_text64(s.open->h, (int)at, from, v.len, KR_SQLITE_COPY, KR_SQLITE_UTF8));
}

/* For bytes, such as a `[u8]`. */
KR_UNUSED static int kr_stmt_bind_blob(KrStmt s, int64_t at, KrStrView v) {
    int err = kr_stmt_set(s, at);
    if (err != 0) return err;
    const void* from = v.len > 0 ? (const void*)v.ptr : "";
    return kr_db_err(sqlite3_bind_blob64(s.open->h, (int)at, from, v.len, KR_SQLITE_COPY));
}

/* ---- Columns ----
 *
 * They count from 0. SQLite would turn a value into whatever type is asked for, such as
 * "abc" into the number 0. These give an error if the value has another type. */

/* The same numbers as in SQLite. */
typedef enum KrDbType {
    KR_DB_INT = 1,
    KR_DB_FLOAT = 2,
    KR_DB_TEXT = 3,
    KR_DB_BLOB = 4,
    KR_DB_NULL = 5,
} KrDbType;

/* How many columns each row has, or 0 for a statement without rows. */
KR_UNUSED static int64_t kr_stmt_columns(KrStmt s) { return sqlite3_column_count(s.open->h); }

/* The name of a column, also before the first row. */
KR_UNUSED static int kr_stmt_name(KrStmt s, int64_t at, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    int err = KR_ERR_DB_INDEX;
    kr_db_lock(s.open->db->h);
    if (at >= 0 && at < kr_stmt_columns(s)) {
        const char* name = sqlite3_column_name(s.open->h, (int)at);
        if (name == NULL) kr_panic("out of memory");
        err = kr_sys_text(name, out);
    }
    kr_db_unlock(s.open->db->h);
    return err;
}

KR_UNUSED static int kr_stmt_type(KrStmt s, int64_t at, KrDbType* out) {
    *out = KR_DB_NULL;
    if (!s.open->row) return KR_ERR_DB_NO_ROW;
    /* Not `kr_stmt_columns`: a table can get more columns while the statement exists. */
    if (at < 0 || at >= sqlite3_data_count(s.open->h)) return KR_ERR_DB_INDEX;
    *out = (KrDbType)sqlite3_column_type(s.open->h, (int)at);
    return 0;
}

KR_UNUSED static int kr_stmt_expect(KrStmt s, int64_t at, KrDbType wanted) {
    KrDbType type;
    int err = kr_stmt_type(s, at, &type);
    if (err != 0) return err;
    return type == wanted ? 0 : KR_ERR_DB_TYPE;
}

KR_UNUSED static int kr_stmt_int(KrStmt s, int64_t at, int64_t* out) {
    *out = 0;
    int err = kr_stmt_expect(s, at, KR_DB_INT);
    if (err == 0) *out = sqlite3_column_int64(s.open->h, (int)at);
    return err;
}

/* Also takes a whole number, as long as every number up to there fits in a float. */
KR_UNUSED static int kr_stmt_float(KrStmt s, int64_t at, double* out) {
    const int64_t most = (int64_t)1 << 53;
    *out = 0;
    KrDbType type;
    int err = kr_stmt_type(s, at, &type);
    if (err != 0) return err;
    if (type == KR_DB_FLOAT) {
        *out = sqlite3_column_double(s.open->h, (int)at);
        return 0;
    }
    int64_t whole = type == KR_DB_INT ? sqlite3_column_int64(s.open->h, (int)at) : 0;
    if (type != KR_DB_INT || whole < -most || whole > most) return KR_ERR_DB_TYPE;
    *out = (double)whole;
    return 0;
}

/* These two give a view into the row. It is valid until the next step, reset or new
 * parameter, or until the statement is dropped. */

KR_UNUSED static int kr_stmt_text(KrStmt s, int64_t at, KrStrView* out) {
    *out = kr_strview_lit("", 0);
    int err = kr_stmt_expect(s, at, KR_DB_TEXT);
    if (err != 0) return err;
    const unsigned char* text = sqlite3_column_text(s.open->h, (int)at);
    if (text == NULL) kr_panic("out of memory");
    KrStrView v = {text, (size_t)sqlite3_column_bytes(s.open->h, (int)at)};
    /* Another program can have put anything into the file. */
    if (!kr_utf8_valid(v)) return KR_ERR_NOT_TEXT;
    *out = v;
    return 0;
}

KR_UNUSED static int kr_stmt_blob(KrStmt s, int64_t at, KrStrView* out) {
    *out = kr_strview_lit("", 0);
    int err = kr_stmt_expect(s, at, KR_DB_BLOB);
    if (err != 0) return err;
    const void* bytes = sqlite3_column_blob(s.open->h, (int)at);
    size_t len = (size_t)sqlite3_column_bytes(s.open->h, (int)at);
    /* The pointer of an empty value is NULL. */
    if (len == 0) return 0;
    if (bytes == NULL) kr_panic("out of memory");
    *out = (KrStrView){(const uint8_t*)bytes, len};
    return 0;
}

/* ---- Search ----
 *
 * The search in SQLite (FTS5) has its own language, in which c++, f-string and a single
 * quote are mistakes, and AND, OR, NOT and NEAR mean something. */

#define KR_DB_WORDS_MOST 32
#define KR_DB_WORD_LEN_MOST 128

/* Turns what a visitor typed into a search for rows with all of these words. Give the
 * result to MATCH as a parameter. If it is empty there is nothing to search for, and
 * MATCH would be an error, so show no results.
 *
 * It leaves out words without a letter or digit, words of more than 128 bytes, and
 * everything after 32 words. */
KR_UNUSED static KrStr kr_db_search_words(KrStrView typed) {
    KrStr out = {NULL, 0, 0};
    if (!kr_utf8_valid(typed)) return out;
    size_t words = 0;
    for (size_t i = 0; i < typed.len && words < KR_DB_WORDS_MOST;) {
        size_t start = i;
        bool counts = false;
        /* Spaces and control characters, also a zero byte, are between words. */
        while (i < typed.len && typed.ptr[i] > ' ' && typed.ptr[i] != 127) {
            uint8_t c = typed.ptr[i++];
            counts |= c >= 128 || (c >= '0' && c <= '9') || ((c | 32) >= 'a' && (c | 32) <= 'z');
        }
        if (counts && i - start <= KR_DB_WORD_LEN_MOST) {
            kr_text_add(&out, words == 0 ? kr_strview_lit("\"", 1) : kr_strview_lit(" \"", 2));
            for (size_t k = start; k < i; k++) {
                kr_text_add(&out, (KrStrView){typed.ptr + k, 1});
                if (typed.ptr[k] == '"') kr_text_add(&out, kr_strview_lit("\"", 1));
            }
            kr_text_add(&out, kr_strview_lit("\"", 1));
            words++;
        }
        if (i == start) i++;
    }
    return out;
}

#endif
