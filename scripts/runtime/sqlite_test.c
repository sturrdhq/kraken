/* Checks src/runtime/sqlite.h. Each mode needs an empty folder to work in.
 *
 *   sqlite_test open           files that can and cannot be opened
 *   sqlite_test statements     reading SQL, rows, and dropping in any order
 *   sqlite_test values         parameters and columns
 *   sqlite_test transactions   transactions, and waiting for other connections
 *   sqlite_test search         search in text
 *   sqlite_test tasks          many tasks at the same time
 *   sqlite_test crash          a program that is killed while it writes
 *   sqlite_test gives_up       waiting for longer than SQLite does by itself
 *   sqlite_test turns          with KR_TASKS: more tasks that want to write than threads
 */
#include "kraken_rt.h"
#include "text.h"
#include "sys.h"
#include "clock.h"
#if defined(KR_TASKS)
#include "sync.h"
#endif
#include "sqlite.h"
#include <signal.h>
#include <sys/mman.h>
#include <sys/wait.h>

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

/* A text in the code as a Kraken text. */
#define S(text) kr_strview_lit(text, sizeof(text) - 1u)

static KrStrView view(const char* text) { return kr_strview_lit(text, strlen(text)); }

static bool same(KrStrView a, KrStrView b) {
    return a.len == b.len && (a.len == 0 || memcmp(a.ptr, b.ptr, a.len) == 0);
}

/* It has to work, and then `why` is empty. */
#define OK(call)                                                                         \
    do {                                                                                 \
        KrStr why = {(uint8_t*)&why, 1, 1}; /* the function has to replace this */       \
        int got = (call);                                                                \
        if (got != 0 || why.ptr != NULL) {                                               \
            fprintf(stderr, "FAILED: %s: %d %.*s (line %d)\n", #call, got, (int)why.len, \
                    (const char*)why.ptr, __LINE__);                                     \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

/* It has to fail with this kind of error and this message. */
#define FAILS(call, wanted_kind, message)                                                \
    do {                                                                                 \
        KrStr why = {(uint8_t*)&why, 1, 1};                                              \
        int got = (call);                                                                \
        if (got == 0 || kr_db_err_kind(got) != (wanted_kind) ||                          \
            !same(kr_str_as_view(&why), S(message))) {                                   \
            fprintf(stderr, "FAILED: %s: %d, kind %d, %.*s (line %d)\n", #call, got,     \
                    (int)kr_db_err_kind(got), (int)why.len, (const char*)why.ptr,        \
                    __LINE__);                                                           \
            exit(1);                                                                     \
        }                                                                                \
        kr_str_drop(&why);                                                               \
    } while (0)

/* On a very busy computer with a slow disk, waiting for a minute was too short. */
#define OPEN_MS 300000

static KrDb open_db(const char* path) {
    KrDb db;
    KrStr why;
    int64_t start = kr_time_timer_ns();
    int err = kr_db_open(view(path), OPEN_MS, &db, &why);
    if (err != 0) {
        fprintf(stderr, "FAILED: open %s after %lld ms: %d %.*s\n", path,
                (long long)((kr_time_timer_ns() - start) / 1000000), err, (int)why.len, (const char*)why.ptr);
        exit(1);
    }
    return db;
}

static KrStmt prepare(KrDb db, const char* sql) {
    KrStmt s;
    OK(kr_db_prepare(db, view(sql), &s, &why));
    return s;
}

static bool step(KrStmt s) {
    bool row;
    OK(kr_stmt_step(s, &row, &why));
    return row;
}

/* The number in the only column of the only row. */
static int64_t number(KrDb db, const char* sql) {
    KrStmt s = prepare(db, sql);
    int64_t n;
    CHECK(step(s) && kr_stmt_int(s, 0, &n) == 0 && !step(s), sql);
    kr_stmt_drop(&s);
    return n;
}

static void text_is(KrDb db, const char* sql, const char* wanted) {
    KrStmt s = prepare(db, sql);
    KrStrView v;
    CHECK(step(s) && kr_stmt_text(s, 0, &v) == 0 && same(v, view(wanted)), sql);
    kr_stmt_drop(&s);
}

static bool exists(const char* path) { return access(path, F_OK) == 0; }

/* ---- Files ---- */

static void write_file(const char* path, KrStrView data) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    CHECK(fd >= 0 && kr_sys_write_all(fd, data) == 0 && close(fd) == 0, "writing a file");
}

static void opening(void) {
    KrDb db = open_db("a.db");
    text_is(db, "PRAGMA journal_mode", "wal");
    CHECK(number(db, "PRAGMA synchronous") == 1, "synchronous");
    CHECK(number(db, "PRAGMA foreign_keys") == 1, "foreign keys");
    CHECK(number(db, "PRAGMA trusted_schema") == 0, "trusted schema");
    CHECK(number(db, "PRAGMA busy_timeout") == OPEN_MS, "waiting time");
    OK(kr_db_exec(db, S("CREATE TABLE t(a); INSERT INTO t VALUES (7)"), &why));
    kr_db_drop(&db);
    CHECK(db.open == NULL && !exists("a.db-wal"), "a dropped connection");
    kr_db_drop(&db);

    /* What was written is still there. Any waiting time is fine, also none. */
    const int64_t waits[] = {0, -1, INT64_MIN, INT64_MAX, (int64_t)INT_MAX + 1};
    for (size_t i = 0; i < sizeof(waits) / sizeof(waits[0]); i++) {
        OK(kr_db_open(S("a.db"), waits[i], &db, &why));
        CHECK(number(db, "SELECT a FROM t") == 7, "the row");
        CHECK(number(db, "PRAGMA busy_timeout") == (i == 0 ? 0 : INT_MAX), "waiting time");
        kr_db_drop(&db);
    }

    /* Every database in memory is a new one. */
    KrDb first = open_db(":memory:"), second = open_db(":memory:");
    OK(kr_db_exec(first, S("CREATE TABLE only_here(a)"), &why));
    CHECK(number(second, "SELECT count(*) FROM sqlite_schema") == 0, "memory");
    kr_db_drop(&first);
    kr_db_drop(&second);

    /* This is a name like any other. */
    db = open_db("file:b.db?mode=memory");
    OK(kr_db_exec(db, S("CREATE TABLE t(a)"), &why));
    CHECK(exists("file:b.db?mode=memory"), "a name that looks like a URI");
    kr_db_drop(&db);

    FAILS(kr_db_open(S(""), 0, &db, &why), KR_KIND_NOT_FOUND, "No such file or directory");
    FAILS(kr_db_open(S("a\0b"), 0, &db, &why), KR_KIND_BAD_NAME, "The text contains a zero byte");
    FAILS(kr_db_open(S("none/a.db"), 0, &db, &why), KR_KIND_NOT_FOUND, "No such file or directory");
    FAILS(kr_db_open(S("a.db/b.db"), 0, &db, &why), KR_KIND_NOT_A_FOLDER, "Not a directory");
    CHECK(mkdir("folder", 0755) == 0, "mkdir");
    FAILS(kr_db_open(S("folder"), 0, &db, &why), KR_KIND_IS_A_FOLDER, "Is a directory");
    FAILS(kr_db_open(S("folder/"), 0, &db, &why), KR_KIND_IS_A_FOLDER, "Is a directory");
    write_file("text.db", S("This is a text file, and it is long enough to have a header. "
                            "SQLite looks at the first hundred bytes of a file to see what it is."));
    FAILS(kr_db_open(S("text.db"), 0, &db, &why), KR_KIND_OTHER, "file is not a database");
    CHECK(db.open == NULL && kr_db_open(S("text.db"), 0, &db, NULL) != 0, "without a message");

    /* Reading only. */
    FAILS(kr_db_open_readonly(S("new.db"), 0, &db, &why), KR_KIND_NOT_FOUND,
          "No such file or directory");
    CHECK(!exists("new.db"), "reading made a file");
    OK(kr_db_open_readonly(S("a.db"), 0, &db, &why));
    CHECK(number(db, "SELECT a FROM t") == 7, "reading only");
    FAILS(kr_db_exec(db, S("DELETE FROM t"), &why), KR_KIND_DENIED,
          "attempt to write a readonly database");
    kr_db_drop(&db);

    if (geteuid() == 0) return; /* root may do everything */
    CHECK(chmod("a.db", 0444) == 0, "chmod");
    FAILS(kr_db_open(S("a.db"), 0, &db, &why), KR_KIND_DENIED, "Permission denied");
    CHECK(chmod("a.db", 0) == 0, "chmod");
    FAILS(kr_db_open(S("a.db"), 0, &db, &why), KR_KIND_DENIED, "Permission denied");
    FAILS(kr_db_open_readonly(S("a.db"), 0, &db, &why), KR_KIND_DENIED, "Permission denied");

    /* In a folder where it cannot write, WAL does not work. */
    db = open_db("folder/wal.db");
    OK(kr_db_exec(db, S("CREATE TABLE t(a); INSERT INTO t VALUES (8)"), &why));
    kr_db_drop(&db);
    db = open_db("folder/plain.db");
    OK(kr_db_exec(db, S("CREATE TABLE t(a); INSERT INTO t VALUES (9); PRAGMA journal_mode=DELETE"),
                  &why));
    kr_db_drop(&db);
    CHECK(chmod("folder", 0555) == 0, "chmod");
    FAILS(kr_db_open(S("folder/new.db"), 0, &db, &why), KR_KIND_DENIED, "Permission denied");
    FAILS(kr_db_open_readonly(S("folder/wal.db"), 0, &db, &why), KR_KIND_DENIED, "Permission denied");
    OK(kr_db_open_readonly(S("folder/plain.db"), 0, &db, &why));
    CHECK(number(db, "SELECT a FROM t") == 9, "a file saved without WAL");
    kr_db_drop(&db);
    CHECK(chmod("folder", 0755) == 0, "chmod");
}

/* ---- Statements ---- */

static void statements(void) {
    KrDb db = open_db(":memory:");
    KrStmt s;
    bool row;

    /* Exactly one, with anything around it that does nothing. */
    const char* one[] = {
        "SELECT 1", "SELECT 1;", " ;; SELECT 1 ;\n\t;", "SELECT 1; -- done", "SELECT 1; -- done\n;",
        "SELECT 1; /* done */ ;", "SELECT 1; /* open", "/* first */ SELECT 1", "-- first\nSELECT 1",
        "SELECT 1 /* ; */", "SELECT 1; /**/", "SELECT 1; /* * / ; -- */ -- */",
    };
    for (size_t i = 0; i < sizeof(one) / sizeof(one[0]); i++) CHECK(number(db, one[i]) == 1, one[i]);
    const char* not_one[] = {
        "", " ", ";", "-- nothing", "/* nothing */", "/* open", "SELECT 1; SELECT 2", "SELECT 1; nonsense",
        "SELECT 1; /* a */ x", "SELECT 1; -", "SELECT 1;; /", "SELECT 1; */", "SELECT 1; /**/ SELECT 2",
        "SELECT 1; /***/ x", "\xEF\xBB\xBF",
    };
    for (size_t i = 0; i < sizeof(not_one) / sizeof(not_one[0]); i++) {
        FAILS(kr_db_prepare(db, view(not_one[i]), &s, &why), KR_KIND_OTHER,
              "This needs exactly one SQL statement");
        CHECK(s.open == NULL, not_one[i]);
    }
    CHECK(kr_db_prepare(db, (KrStrView){NULL, 0}, &s, NULL) == KR_ERR_DB_STATEMENT, "an empty text");
    /* Looking at what comes after the statement may not run it. */
    CHECK(kr_db_prepare(db, S("SELECT 1; PRAGMA foreign_keys=OFF"), &s, NULL) != 0, "two statements");
    CHECK(number(db, "PRAGMA foreign_keys") == 1, "it ran the second statement");
    /* The text does not have to end in a zero byte. */
    OK(kr_db_prepare(db, (KrStrView){(const uint8_t*)"SELECT 12", 8}, &s, &why));
    int64_t n;
    CHECK(step(s) && kr_stmt_int(s, 0, &n) == 0 && n == 1, "a part of a text");
    kr_stmt_drop(&s);
    kr_stmt_drop(&s);
    /* Nothing may read past its end. Here the memory ends there too. */
    const char* ends[] = {"SELECT 1", "SELECT 1; /* *", "SELECT 1; --", "SELECT 1; /*"};
    for (size_t i = 0; i < sizeof(ends) / sizeof(ends[0]); i++) {
        KrStr exact = kr_str_from_view(view(ends[i]));
        OK(kr_db_prepare(db, kr_str_as_view(&exact), &s, &why));
        kr_stmt_drop(&s);
        kr_str_drop(&exact);
    }

    FAILS(kr_db_prepare(db, S("SELECT 1\0"), &s, &why), KR_KIND_BAD_NAME, "The text contains a zero byte");
    FAILS(kr_db_exec(db, S("SELECT 1\0"), &why), KR_KIND_BAD_NAME, "The text contains a zero byte");
    FAILS(kr_db_prepare(db, S("SELEC 1"), &s, &why), KR_KIND_OTHER, "near \"SELEC\": syntax error");
    FAILS(kr_db_prepare(db, S("SELECT \"a\""), &s, &why), KR_KIND_OTHER,
          "no such column: \"a\" - should this be a string literal in single-quotes?");
    FAILS(kr_db_exec(db, S("SELECT 1; SELECT x"), &why), KR_KIND_OTHER, "no such column: x");
    FAILS(kr_db_exec(db, S("SELECT '\xFF' FROM \"\xFF\""), &why), KR_KIND_OTHER, "SQL logic error");
    CHECK(kr_db_exec(db, S("SELECT x"), NULL) != 0, "without a message");
    OK(kr_db_exec(db, S(""), &why));

    OK(kr_db_exec(db, S("CREATE TABLE t(id INTEGER PRIMARY KEY, a TEXT UNIQUE);"
                        "INSERT INTO t(a) VALUES ('x'), ('y'), ('z')"), &why));
    CHECK(kr_db_changes(db) == 3 && kr_db_last_id(db) == 3, "changes and the last id");

    /* The end of the rows stays the end, until a reset. */
    s = prepare(db, "SELECT id, a AS name FROM t WHERE id > ?1 ORDER BY id");
    CHECK(kr_stmt_bind_int(s, 1, 1) == 0 && kr_stmt_columns(s) == 2, "columns");
    CHECK(kr_stmt_int(s, 0, &n) == KR_ERR_DB_NO_ROW, "a value before the first row");
    for (int round = 0; round < 2; round++) {
        CHECK(step(s) && kr_stmt_int(s, 0, &n) == 0 && n == 2, "row 2");
        CHECK(step(s) && kr_stmt_int(s, 0, &n) == 0 && n == 3, "row 3");
        for (int i = 0; i < 3; i++) {
            CHECK(!step(s) && kr_stmt_int(s, 0, &n) == KR_ERR_DB_NO_ROW && n == 0, "after the end");
        }
        /* A new value goes back to the start, and so does a reset. */
        if (round == 0) CHECK(kr_stmt_bind_int(s, 1, 1) == 0, "a new value");
    }
    kr_stmt_reset(s);
    CHECK(!step(s), "a reset also clears the parameters");
    KrStr name;
    CHECK(kr_stmt_name(s, 1, &name) == 0 && same(kr_str_as_view(&name), S("name")), "a name");
    kr_str_drop(&name);
    CHECK(kr_stmt_name(s, 2, &name) == KR_ERR_DB_INDEX && kr_stmt_name(s, -1, &name) == KR_ERR_DB_INDEX,
          "no such column");
    kr_stmt_drop(&s);

    /* A table that gets another column. */
    s = prepare(db, "SELECT * FROM t");
    CHECK(kr_stmt_columns(s) == 2, "two columns");
    OK(kr_db_exec(db, S("ALTER TABLE t ADD COLUMN c DEFAULT 5"), &why));
    CHECK(step(s) && kr_stmt_int(s, 2, &n) == 0 && n == 5 && kr_stmt_columns(s) == 3, "three columns");
    kr_stmt_drop(&s);

    /* An error in the middle also goes back to the start. */
    s = prepare(db, "SELECT CASE id WHEN 2 THEN abs(-9223372036854775807 - 1) ELSE id END FROM t ORDER BY id");
    for (int i = 0; i < 2; i++) {
        CHECK(step(s) && kr_stmt_int(s, 0, &n) == 0 && n == 1, "the first row");
        FAILS(kr_stmt_step(s, &row, &why), KR_KIND_OTHER, "integer overflow");
        CHECK(!row && kr_stmt_int(s, 0, &n) == KR_ERR_DB_NO_ROW, "a value after an error");
    }
    kr_stmt_drop(&s);

    /* After an error it can try again, with the same parameters. */
    s = prepare(db, "INSERT INTO t(a) VALUES (?1)");
    CHECK(kr_stmt_bind_text(s, 1, S("x")) == 0 && kr_stmt_columns(s) == 0, "insert");
    for (int i = 0; i < 2; i++) {
        FAILS(kr_stmt_step(s, &row, &why), KR_KIND_EXISTS, "UNIQUE constraint failed: t.a");
        CHECK(!row, "a row after an error");
    }
    OK(kr_db_exec(db, S("DELETE FROM t WHERE a = 'x'"), &why));
    CHECK(!step(s) && kr_db_changes(db) == 1 && !step(s), "the second try");
    CHECK(number(db, "SELECT count(*) FROM t WHERE a = 'x'") == 1, "it ran once");
    CHECK(kr_stmt_step(s, &row, NULL) == 0, "without a message");
    kr_stmt_drop(&s);
    FAILS(kr_db_exec(db, S("INSERT INTO t(id) VALUES (2)"), &why), KR_KIND_EXISTS,
          "UNIQUE constraint failed: t.id");
    OK(kr_db_exec(db, S("CREATE TABLE child(t INTEGER NOT NULL REFERENCES t(id))"), &why));
    FAILS(kr_db_exec(db, S("INSERT INTO child VALUES (99)"), &why), KR_KIND_OTHER,
          "FOREIGN KEY constraint failed");
    FAILS(kr_db_exec(db, S("INSERT INTO child VALUES (NULL)"), &why), KR_KIND_OTHER,
          "NOT NULL constraint failed: child.t");

    /* Statements still work after their connection was dropped, also their errors. */
    s = prepare(db, "SELECT a FROM t WHERE id = 2");
    KrStmt wrong = prepare(db, "INSERT INTO t(a) VALUES ('y')");
    kr_db_drop(&db);
    KrStrView v;
    CHECK(step(s) && kr_stmt_text(s, 0, &v) == 0 && same(v, S("y")), "a row after the drop");
    FAILS(kr_stmt_step(wrong, &row, &why), KR_KIND_EXISTS, "UNIQUE constraint failed: t.a");
    kr_stmt_drop(&s);
    FAILS(kr_stmt_step(wrong, &row, &why), KR_KIND_EXISTS, "UNIQUE constraint failed: t.a");
    kr_stmt_drop(&wrong);

    /* Every error has a text, also ones that nobody knows. */
    for (int err = -6000; err < 200; err++) {
        KrStr text = kr_db_err_text(err);
        CHECK(text.len > 0 && kr_utf8_valid(kr_str_as_view(&text)), "the text of an error");
        kr_str_drop(&text);
        kr_db_err_kind(err);
    }
    CHECK(kr_db_err_kind(KR_ERR_DB(18)) == KR_KIND_TOO_LARGE && kr_db_err_kind(KR_ERR_DB(13)) == KR_KIND_NO_SPACE &&
              kr_db_err_kind(KR_ERR_DB(261)) == KR_KIND_TIMED_OUT && kr_db_err_kind(ENOENT) == KR_KIND_NOT_FOUND,
          "kinds");
}

/* ---- Values ---- */

static void values(void) {
    KrDb db = open_db(":memory:");
    KrStmt s = prepare(db, "SELECT ?1, typeof(?1)");
    KrDbType type;
    KrStrView v;
    int64_t n;
    double f;

    /* Nothing is changed into another type. */
#define HOLDS(bind, wanted, sql_type)                                                    \
    CHECK((bind) == 0 && step(s) && kr_stmt_type(s, 0, &type) == 0 && type == (wanted) && \
              kr_stmt_text(s, 1, &v) == 0 && same(v, S(sql_type)),                       \
          #bind);                                                                        \
    CHECK((kr_stmt_int(s, 0, &n) == 0) == (type == KR_DB_INT), "as int");                \
    CHECK((kr_stmt_text(s, 0, &v) == 0) == (type == KR_DB_TEXT), "as text");             \
    CHECK((kr_stmt_blob(s, 0, &v) == 0) == (type == KR_DB_BLOB), "as blob")

    HOLDS(kr_stmt_bind_null(s, 1), KR_DB_NULL, "null");
    CHECK(kr_stmt_int(s, 0, &n) == KR_ERR_DB_TYPE && kr_stmt_float(s, 0, &f) == KR_ERR_DB_TYPE, "NULL");
    HOLDS(kr_stmt_bind_text(s, 1, S("12")), KR_DB_TEXT, "text");
    CHECK(kr_stmt_float(s, 0, &f) == KR_ERR_DB_TYPE, "a text as float");
    HOLDS(kr_stmt_bind_blob(s, 1, S("12")), KR_DB_BLOB, "blob");
    CHECK(kr_stmt_float(s, 0, &f) == KR_ERR_DB_TYPE, "a blob as float");

    const int64_t most = (int64_t)1 << 53;
    const int64_t ints[] = {0, 1, -1, INT64_MAX, INT64_MIN, most, -most, most + 1, -most - 1};
    for (size_t i = 0; i < sizeof(ints) / sizeof(ints[0]); i++) {
        HOLDS(kr_stmt_bind_int(s, 1, ints[i]), KR_DB_INT, "integer");
        CHECK(kr_stmt_int(s, 0, &n) == 0 && n == ints[i], "the same int");
        bool fits = ints[i] >= -most && ints[i] <= most;
        CHECK(kr_stmt_float(s, 0, &f) == (fits ? 0 : KR_ERR_DB_TYPE), "an int as float");
        CHECK(fits ? (int64_t)f == ints[i] : f == 0, "the same number");
    }
    const double floats[] = {0.0, -0.0, 0.1, 5e-324, 1.7976931348623157e308, INFINITY, -INFINITY, 3.0};
    for (size_t i = 0; i < sizeof(floats) / sizeof(floats[0]); i++) {
        HOLDS(kr_stmt_bind_float(s, 1, floats[i]), KR_DB_FLOAT, "real");
        CHECK(kr_stmt_float(s, 0, &f) == 0 && memcmp(&f, &floats[i], sizeof(f)) == 0, "the same float");
    }
    CHECK(kr_stmt_bind_float(s, 1, NAN) == KR_ERR_DB_NAN, "NaN");

    /* Empty is not NULL, also if the pointer is. */
    const KrStrView empties[] = {{NULL, 0}, S("")};
    for (size_t i = 0; i < 2; i++) {
        HOLDS(kr_stmt_bind_text(s, 1, empties[i]), KR_DB_TEXT, "text");
        CHECK(kr_stmt_text(s, 0, &v) == 0 && v.len == 0 && v.ptr != NULL, "an empty text");
        HOLDS(kr_stmt_bind_blob(s, 1, empties[i]), KR_DB_BLOB, "blob");
        CHECK(kr_stmt_blob(s, 0, &v) == 0 && v.len == 0 && v.ptr != NULL, "an empty blob");
    }
    HOLDS(kr_stmt_bind_blob(s, 1, S("a\0\xFF")), KR_DB_BLOB, "blob");
    CHECK(kr_stmt_blob(s, 0, &v) == 0 && same(v, S("a\0\xFF")), "a blob with any bytes");
    CHECK(kr_stmt_bind_text(s, 1, S("a\0b")) == KR_ERR_ZERO_BYTE, "a text with a zero byte");
    CHECK(kr_stmt_blob(s, 0, &v) == 0, "a refused value changes nothing");

    /* SQLite has its own copy. */
    char buf[] = "caf\xC3\xA9";
    CHECK(kr_stmt_bind_text(s, 1, view(buf)) == 0, "bind");
    memset(buf, 'x', sizeof(buf) - 1u);
    CHECK(step(s) && kr_stmt_text(s, 0, &v) == 0 && same(v, S("caf\xC3\xA9")), "a copy");

    /* Too large for SQLite. The bytes are never written, so this takes no real memory. */
    size_t huge = (size_t)1000000001;
    uint8_t* bytes = (uint8_t*)calloc(huge, 1);
    CHECK(bytes != NULL, "calloc");
    int err = kr_stmt_bind_blob(s, 1, (KrStrView){bytes, huge});
    CHECK(kr_db_err_kind(err) == KR_KIND_TOO_LARGE, "a huge blob");
    CHECK(kr_db_exec(db, (KrStrView){bytes, huge}, NULL) == KR_ERR_TOO_LARGE, "huge SQL");
    free(bytes);

    /* Numbers outside the range, also ones that are fine after a cast to int. */
    const int64_t outside[] = {0, 2, -1, INT64_MIN, INT64_MAX, ((int64_t)1 << 32) + 1};
    for (size_t i = 0; i < sizeof(outside) / sizeof(outside[0]); i++) {
        int64_t at = outside[i];
        CHECK(kr_stmt_bind_null(s, at) == KR_ERR_DB_INDEX && kr_stmt_bind_int(s, at, 1) == KR_ERR_DB_INDEX &&
                  kr_stmt_bind_float(s, at, 1) == KR_ERR_DB_INDEX &&
                  kr_stmt_bind_text(s, at, S("a")) == KR_ERR_DB_INDEX &&
                  kr_stmt_bind_blob(s, at, S("a")) == KR_ERR_DB_INDEX,
              "no such parameter");
        if (at == 0) continue;
        CHECK(kr_stmt_bind_int(s, 1, 1) == 0 && step(s), "a row");
        CHECK(kr_stmt_int(s, at, &n) == KR_ERR_DB_INDEX && kr_stmt_float(s, at, &f) == KR_ERR_DB_INDEX &&
                  kr_stmt_text(s, at, &v) == KR_ERR_DB_INDEX && kr_stmt_blob(s, at, &v) == KR_ERR_DB_INDEX &&
                  kr_stmt_type(s, at, &type) == KR_ERR_DB_INDEX,
              "no such column");
    }
    kr_stmt_drop(&s);

    /* Somebody else can have put this into the file. */
    s = prepare(db, "SELECT CAST(x'FF' AS TEXT), CAST(x'610062' AS TEXT)");
    CHECK(step(s) && kr_stmt_text(s, 0, &v) == KR_ERR_NOT_TEXT && v.len == 0, "not text");
    CHECK(kr_stmt_text(s, 1, &v) == 0 && same(v, S("a\0b")), "a zero byte from outside");
    kr_stmt_drop(&s);

    /* Parameters with names. */
    s = prepare(db, "SELECT :a, :b, :a, ?7");
    CHECK(kr_stmt_params(s) == 7 && kr_stmt_param(s, S(":a")) == 1 && kr_stmt_param(s, S(":b")) == 2,
          "names");
    CHECK(kr_stmt_param(s, S("a")) == 0 && kr_stmt_param(s, S("")) == 0 && kr_stmt_param(s, S(":a\0")) == 0,
          "no such name");
    CHECK(kr_stmt_bind_int(s, 1, 5) == 0 && step(s) && kr_stmt_int(s, 2, &n) == 0 && n == 5, "twice");
    CHECK(kr_stmt_type(s, 1, &type) == 0 && type == KR_DB_NULL, "without a value");
    /* A new value for one of them keeps the others. */
    CHECK(kr_stmt_bind_int(s, 7, 6) == 0 && step(s) && kr_stmt_int(s, 0, &n) == 0 && n == 5, "the others");
    kr_stmt_drop(&s);
    kr_db_drop(&db);
}

/* ---- Transactions ---- */

static void* commit_later(void* arg) {
    kr_time_sleep_ms(50);
    OK(kr_db_commit(*(KrDb*)arg, &why));
    return NULL;
}

static void transactions(void) {
    KrDb a = open_db("t.db"), b, c;
    OK(kr_db_exec(a, S("CREATE TABLE t(n UNIQUE)"), &why));
    CHECK(!kr_db_in_transaction(a), "no transaction");
    OK(kr_db_begin(a, true, &why));
    CHECK(kr_db_in_transaction(a), "a transaction");
    FAILS(kr_db_begin(a, true, &why), KR_KIND_OTHER, "cannot start a transaction within a transaction");
    OK(kr_db_exec(a, S("INSERT INTO t VALUES (1)"), &why));

    /* The others do not see it yet, and cannot write. */
    OK(kr_db_open(S("t.db"), 0, &b, &why));
    CHECK(number(b, "SELECT count(*) FROM t") == 0, "not committed");
    int64_t start = kr_time_timer_ns();
    FAILS(kr_db_begin(b, true, &why), KR_KIND_TIMED_OUT, "database is locked");
    FAILS(kr_db_exec(b, S("INSERT INTO t VALUES (2)"), &why), KR_KIND_TIMED_OUT, "database is locked");
    OK(kr_db_open(S("t.db"), 80, &c, &why));
    int64_t before = kr_time_timer_ns();
    FAILS(kr_db_begin(c, true, &why), KR_KIND_TIMED_OUT, "database is locked");
    CHECK(kr_time_timer_ns() - before >= 70000000 && before >= start, "it did not wait");
    kr_db_drop(&c);
    OK(kr_db_rollback(a, &why));
    OK(kr_db_rollback(a, &why)); /* nothing to undo */
    CHECK(!kr_db_in_transaction(a) && number(a, "SELECT count(*) FROM t") == 0, "undone");
    FAILS(kr_db_commit(a, &why), KR_KIND_OTHER, "cannot commit - no transaction is active");

    /* Waiting for as long as it takes. */
    OK(kr_db_begin(a, true, &why));
    OK(kr_db_exec(a, S("INSERT INTO t VALUES (1)"), &why));
    OK(kr_db_open(S("t.db"), -1, &c, &why));
    pthread_t t;
    CHECK(pthread_create(&t, NULL, commit_later, &a) == 0, "thread");
    OK(kr_db_begin(c, true, &why));
    CHECK(number(c, "SELECT count(*) FROM t") == 1, "committed");
    OK(kr_db_commit(c, &why));
    pthread_join(t, NULL);

    /* The same without a transaction of its own. */
    OK(kr_db_begin(a, true, &why));
    CHECK(pthread_create(&t, NULL, commit_later, &a) == 0, "thread");
    OK(kr_db_exec(c, S("UPDATE t SET n = n"), &why));
    pthread_join(t, NULL);

    /* A read that turns into a write fails if somebody else wrote. The comment at
     * kr_db_begin promises that this does not wait. */
    OK(kr_db_begin(c, false, &why));
    CHECK(number(c, "SELECT count(*) FROM t") == 1, "read");
    OK(kr_db_exec(a, S("INSERT INTO t VALUES (2)"), &why));
    CHECK(number(c, "SELECT count(*) FROM t") == 1, "it sees one moment");
    FAILS(kr_db_exec(c, S("INSERT INTO t VALUES (3)"), &why), KR_KIND_TIMED_OUT, "database is locked");
    OK(kr_db_rollback(c, &why));

    /* An error in the middle keeps the transaction. */
    OK(kr_db_begin(c, true, &why));
    OK(kr_db_exec(c, S("INSERT INTO t VALUES (3)"), &why));
    FAILS(kr_db_exec(c, S("INSERT INTO t VALUES (4), (1)"), &why), KR_KIND_EXISTS,
          "UNIQUE constraint failed: t.n");
    CHECK(kr_db_in_transaction(c), "still open");
    OK(kr_db_commit(c, &why));
    CHECK(number(a, "SELECT count(*) FROM t") == 3, "only the good ones");

    /* A full disk. */
    OK(kr_db_exec(c, S("PRAGMA max_page_count=1"), &why));
    FAILS(kr_db_exec(c, S("INSERT INTO t VALUES (zeroblob(100000))"), &why), KR_KIND_NO_SPACE,
          "database or disk is full");

    /* What is not committed is gone after a drop. */
    OK(kr_db_begin(a, true, &why));
    OK(kr_db_exec(a, S("DELETE FROM t"), &why));
    kr_db_drop(&a);
    CHECK(number(b, "SELECT count(*) FROM t") == 3, "dropped");

    /* A statement in the middle of its rows still sees the old ones, until a reset. */
    KrStmt s = prepare(b, "SELECT n FROM t");
    CHECK(step(s), "the first row");
    OK(kr_db_exec(c, S("PRAGMA max_page_count=1000; DELETE FROM t"), &why));
    CHECK(number(b, "SELECT count(*) FROM t") == 3 && step(s), "the old rows");
    kr_stmt_reset(s);
    CHECK(number(b, "SELECT count(*) FROM t") == 0 && !step(s), "the new rows");
    kr_stmt_drop(&s);
    kr_db_drop(&b);
    kr_db_drop(&c);
}

/* ---- Search ---- */

static uint64_t random_state = 1;
static size_t below(size_t n) {
    random_state = random_state * 6364136223846793005u + 1442695040888963407u;
    return (size_t)((random_state >> 33) % n);
}

static void words(const char* typed, const char* wanted) {
    KrStr got = kr_db_search_words(view(typed));
    if (!same(kr_str_as_view(&got), view(wanted))) {
        fprintf(stderr, "FAILED: '%s' became '%.*s'\n", typed, (int)got.len, (const char*)got.ptr);
        exit(1);
    }
    kr_str_drop(&got);
}

/* How many rows a search finds. */
static int64_t found(KrDb db, KrStrView typed) {
    KrStmt s = prepare(db, "SELECT count(*) FROM docs WHERE docs MATCH ?1");
    KrStr query = kr_db_search_words(typed);
    int64_t n;
    CHECK(query.len > 0 && kr_stmt_bind_text(s, 1, kr_str_as_view(&query)) == 0, "a search");
    CHECK(step(s) && kr_stmt_int(s, 0, &n) == 0, "the number of rows");
    kr_str_drop(&query);
    kr_stmt_drop(&s);
    return n;
}

static void search(void) {
    words("", "");
    words(" \t\n ", "");
    words("+++ - \" *", "");
    words("hello", "\"hello\"");
    words("  two\twords ", "\"two\" \"words\"");
    words("a AND b OR NOT NEAR", "\"a\" \"AND\" \"b\" \"OR\" \"NOT\" \"NEAR\"");
    words("say \"hi\"", "\"say\" \"\"\"hi\"\"\"");
    words("c++ f'x' a* (b) col:x ^y", "\"c++\" \"f'x'\" \"a*\" \"(b)\" \"col:x\" \"^y\"");
    words("caf\xC3\xA9 \xE6\x97\xA5\xE6\x9C\xAC", "\"caf\xC3\xA9\" \"\xE6\x97\xA5\xE6\x9C\xAC\"");
    words("bad \xFF bytes", "");
    KrStr got = kr_db_search_words(S("a\0b\x7F" "c"));
    CHECK(same(kr_str_as_view(&got), S("\"a\" \"b\" \"c\"")), "control characters");
    kr_str_drop(&got);
    got = kr_db_search_words((KrStrView){NULL, 0});
    CHECK(got.ptr == NULL, "an empty text");

    /* Words that are too long, and too many of them. */
    char large[4000];
    memset(large, 'x', sizeof(large));
    large[129] = ' ';
    large[258] = ' ';
    got = kr_db_search_words(kr_strview_lit(large, 258));
    CHECK(got.len == 130, "words of 129 and 128 bytes");
    kr_str_drop(&got);
    for (size_t i = 0; i < sizeof(large); i++) large[i] = i % 2 == 0 ? 'x' : ' ';
    got = kr_db_search_words(kr_strview_lit(large, sizeof(large)));
    CHECK(got.len == 32 * 4 - 1, "many words");
    kr_str_drop(&got);

    KrDb db = open_db("docs.db");
    OK(kr_db_exec(db, S("CREATE VIRTUAL TABLE docs USING fts5(title, body, tokenize='porter unicode61');"
                        "INSERT INTO docs VALUES ('Loops', 'Use for to go over a list.'),"
                        "('Lists', 'A list grows when you push. Lists own their values.'),"
                        "('C code', 'Kraken makes C, not c++. Caf\xC3\xA9 NOT NEAR.')"), &why));
    CHECK(found(db, S("list")) == 2 && found(db, S("LISTS push")) == 1, "words");
    CHECK(found(db, S("c++")) == 1 && found(db, S("cafe not")) == 1, "special words");
    CHECK(found(db, S("list nothing")) == 0 && found(db, S("\xE2\x80\x94")) == 0, "no rows");
    /* The best one is first, with the words marked. */
    text_is(db, "SELECT title FROM docs WHERE docs MATCH '\"list\"' ORDER BY rank", "Lists");
    text_is(db, "SELECT snippet(docs, 1, '[', ']', '...', 5) FROM docs WHERE docs MATCH '\"push\"'",
            "...when you [push]. Lists own...");

    /* Whatever somebody types, it is never an error, and finds a row with that text. */
    const char* parts[] = {"a",  "b1", "AND", "OR", "NOT", "NEAR", "NEAR(", ")",  "(",  "\"", "\"\"", "'",
                           "*",  "+",  "-",   ":",  "{",   "}",    "^",     ",",  " ",  " ",  " ",    " ",
                           "\\", "--", "/*",  ";",  "?1",  "\n",   "title", "é",  "日本", "—",  "\x01"};
    KrStmt change = prepare(db, "UPDATE docs SET body = ?1 WHERE rowid = 1");
    OK(kr_db_begin(db, true, &why));
    for (int round = 0; round < 3000; round++) {
        KrStr typed = {NULL, 0, 0};
        kr_text_add(&typed, S("Zq "));
        for (size_t left = below(12); left > 0; left--) {
            kr_text_add(&typed, view(parts[below(sizeof(parts) / sizeof(parts[0]))]));
        }
        CHECK(kr_stmt_bind_text(change, 1, kr_str_as_view(&typed)) == 0 && !step(change), "change");
        if (found(db, kr_str_as_view(&typed)) != 1) {
            fprintf(stderr, "FAILED: did not find '%.*s'\n", (int)typed.len, (const char*)typed.ptr);
            exit(1);
        }
        kr_str_drop(&typed);
    }
    OK(kr_db_commit(db, &why));
    kr_stmt_drop(&change);

    /* SQL cannot reach the inner tables. */
    FAILS(kr_db_exec(db, S("DELETE FROM docs_data"), &why), KR_KIND_OTHER,
          "table docs_data may not be modified");
    OK(kr_db_exec(db, S("INSERT INTO docs(docs) VALUES ('optimize')"), &why));
    OK(kr_db_exec(db, S("INSERT INTO docs(docs) VALUES ('integrity-check')"), &why));
    kr_db_drop(&db);
}

/* ---- Tasks ---- */

#define THREADS 8

static atomic_int turn;

static void on_threads(void* (*run)(void*), void* arg) {
    pthread_t threads[THREADS];
    atomic_store(&turn, 0);
    for (int i = 0; i < THREADS; i++) CHECK(pthread_create(&threads[i], NULL, run, arg) == 0, "thread");
    for (int i = 0; i < THREADS; i++) pthread_join(threads[i], NULL);
}

/* Waits until all threads are here, so that they really start together. */
static int together(void) {
    int me = atomic_fetch_add(&turn, 1);
    while (atomic_load(&turn) < THREADS) kr_time_sleep_ms(0), sched_yield();
    return me;
}

static void* open_new(void* path) {
    together();
    KrDb db = open_db((const char*)path);
    OK(kr_db_exec(db, S("CREATE TABLE IF NOT EXISTS t(a); INSERT INTO t VALUES (1)"), &why));
    kr_db_drop(&db);
    return NULL;
}

/* Four move money between accounts, and four look at the total. */
static void* bank(void* arg) {
    (void)arg;
    KrDb db = open_db("bank.db");
    bool writes = together() % 2 == 0;
    KrStmt take = prepare(db, "UPDATE account SET money = money - ?1 WHERE id = ?2");
    KrStmt total = prepare(db, "SELECT sum(money), count(*) FROM account");
    for (int64_t i = 0; i < 100; i++) {
        OK(kr_db_begin(db, writes, &why));
        if (writes) {
            CHECK(kr_stmt_bind_int(take, 1, i) == 0 && kr_stmt_bind_int(take, 2, i % 10) == 0 && !step(take), "take");
            CHECK(kr_stmt_bind_int(take, 1, -i) == 0 && kr_stmt_bind_int(take, 2, i % 7) == 0 && !step(take), "give");
        }
        int64_t sum, count;
        CHECK(step(total) && kr_stmt_int(total, 0, &sum) == 0 && kr_stmt_int(total, 1, &count) == 0, "total");
        CHECK(sum == 1000 && count == 10, "the total changed");
        kr_stmt_reset(total);
        if (writes && i % 5 == 0) OK(kr_db_rollback(db, &why));
        else OK(kr_db_commit(db, &why));
    }
    kr_stmt_drop(&take);
    kr_stmt_drop(&total);
    kr_db_drop(&db);
    return NULL;
}

/* All of them use one connection. */
static void* one_connection(void* arg) {
    KrDb db = *(KrDb*)arg;
    int64_t me = together();
    bool a = me % 2 == 0;
    if (me == 0) {
        /* This one only looks, while the others work. It stays with one number for a
         * millisecond, or ThreadSanitizer does not notice a missing lock. */
        int64_t last = 0;
        while (last < (THREADS - 1) * 100) {
            int64_t ms = kr_time_timer_ns() / 1000000;
            if (ms % 3 == 0) {
                CHECK(kr_db_changes(db) <= 1, "changes");
            } else if (ms % 3 == 1) {
                CHECK(!kr_db_in_transaction(db), "a transaction");
            } else {
                int64_t id = kr_db_last_id(db);
                CHECK(id >= last, "the last id");
                last = id;
            }
        }
        return NULL;
    }
    KrStmt add = prepare(db, "INSERT INTO t(n) VALUES (?1)");
    KrStmt wrong = prepare(db, a ? "INSERT INTO u(a) VALUES (1)" : "INSERT INTO u(b) VALUES (1)");
    KrStmt look = prepare(db, "SELECT count(*) FROM t WHERE n >= ?1 AND n < ?1 + 1000");
    for (int64_t i = 0; i < 100; i++) {
        CHECK(kr_stmt_bind_int(add, 1, me * 1000 + i) == 0 && !step(add), "add");
        /* The message is about this task's own mistake. */
        bool row;
        if (a) FAILS(kr_stmt_step(wrong, &row, &why), KR_KIND_EXISTS, "UNIQUE constraint failed: u.a");
        else FAILS(kr_stmt_step(wrong, &row, &why), KR_KIND_EXISTS, "UNIQUE constraint failed: u.b");
        int64_t n;
        CHECK(kr_stmt_bind_int(look, 1, me * 1000) == 0 && step(look) && kr_stmt_int(look, 0, &n) == 0, "look");
        CHECK(n == i + 1, "its own rows");
    }
    kr_stmt_drop(&add);
    kr_stmt_drop(&wrong);
    kr_stmt_drop(&look);
    return NULL;
}

/* Each task drops an owner, and nobody knows who is last. */
typedef struct Owners {
    KrDb db;
    KrStmt stmt[THREADS];
} Owners;

static void* drop_one(void* arg) {
    Owners* o = (Owners*)arg;
    int me = together();
    if (me == 0) kr_db_drop(&o->db);
    CHECK(step(o->stmt[me]), "a row");
    kr_stmt_drop(&o->stmt[me]);
    return NULL;
}

static void tasks(void) {
    for (int i = 0; i < 10; i++) {
        char path[32];
        snprintf(path, sizeof(path), "new%d.db", i);
        on_threads(open_new, path);
        KrDb db = open_db(path);
        CHECK(number(db, "SELECT count(*) FROM t") == THREADS, "rows from every thread");
        kr_db_drop(&db);
    }

    KrDb db = open_db("bank.db");
    OK(kr_db_exec(db, S("CREATE TABLE account(id INTEGER PRIMARY KEY, money INTEGER);"
                        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 9)"
                        "INSERT INTO account SELECT i, 100 FROM n"), &why));
    on_threads(bank, NULL);
    text_is(db, "PRAGMA integrity_check", "ok");
    kr_db_drop(&db);

    db = open_db("one.db");
    OK(kr_db_exec(db, S("CREATE TABLE t(n UNIQUE); CREATE TABLE u(a UNIQUE, b UNIQUE);"
                        "INSERT INTO u VALUES (1, 1)"), &why));
    on_threads(one_connection, &db);
    CHECK(number(db, "SELECT count(*) FROM t") == (THREADS - 1) * 100, "all rows");
    text_is(db, "PRAGMA integrity_check", "ok");
    kr_db_drop(&db);

    for (int i = 0; i < 50; i++) {
        Owners o = {open_db(":memory:"), {{NULL}}};
        for (int k = 0; k < THREADS; k++) o.stmt[k] = prepare(o.db, "SELECT 1");
        on_threads(drop_one, &o);
    }
}

/* ---- A program that ends in the middle ---- */

static void crash(void) {
    KrDb db = open_db("crash.db");
    OK(kr_db_exec(db, S("CREATE TABLE t(n)"), &why));
    kr_db_drop(&db);
    int64_t wanted = 0;
    for (int round = 0; round < 5; round++) {
        int ends[2];
        CHECK(kr_sys_pipe(ends) == 0, "pipe");
        pid_t child = fork();
        CHECK(child >= 0, "fork");
        if (child == 0) {
            db = open_db("crash.db");
            for (;;) {
                OK(kr_db_begin(db, true, &why));
                for (int i = 0; i < 10; i++) OK(kr_db_exec(db, S("INSERT INTO t VALUES (randomblob(500))"), &why));
                OK(kr_db_commit(db, &why));
                if (kr_sys_write(ends[1], "x", 1) != 1) _exit(1);
            }
        }
        close(ends[1]);
        char byte;
        for (int i = 0; i < 20; i++) CHECK(kr_sys_read(ends[0], &byte, 1) == 1, "the other program");
        CHECK(kill(child, SIGKILL) == 0 && waitpid(child, NULL, 0) == child, "kill");
        /* These are also done. */
        int64_t done = 20;
        while (kr_sys_read(ends[0], &byte, 1) == 1) done++;
        close(ends[0]);

        db = open_db("crash.db");
        int64_t rows = number(db, "SELECT count(*) FROM t");
        CHECK(rows % 10 == 0 && rows >= wanted + done * 10 && rows <= wanted + done * 10 + 10, "rows");
        text_is(db, "PRAGMA integrity_check", "ok");
        kr_db_drop(&db);
        wanted = rows;
    }
}

/* ---- When SQLite gives up ----
 *
 * If one connection writes, and the start of the file next to the database is damaged, nobody can
 * start to read or write. SQLite tries that for about 10 seconds. */

static atomic_int could_start;

static void* starts_later(void* arg) {
    KrDb* db = (KrDb*)arg;
    if (db->open == NULL) OK(kr_db_open(S("up.db"), -1, db, &why));
    OK(kr_db_begin(*db, true, &why));
    OK(kr_db_exec(*db, S("UPDATE t SET n = n + 1"), &why));
    OK(kr_db_commit(*db, &why));
    atomic_fetch_add(&could_start, 1);
    return NULL;
}

/* Its limit passes while SQLite still tries. */
static void* starts_too_late(void* arg) {
    KrDb* db = (KrDb*)arg;
    FAILS(kr_db_begin(*db, true, &why), KR_KIND_TIMED_OUT, "locking protocol");
    CHECK(!kr_db_in_transaction(*db), "it has not started");
    return NULL;
}

#if defined(KR_TASKS)
static void starts_in_task(void* args) { starts_later(*(void**)args); }
#endif

static void gives_up(void) {
    KrDb writer = open_db("up.db");
    OK(kr_db_exec(writer, S("CREATE TABLE t(n); INSERT INTO t VALUES (0)"), &why));
    KrDb db[4] = {{NULL}, {NULL}, {NULL}, {NULL}}; /* the first one opens it later */
    for (int i = 1; i < 4; i++) OK(kr_db_open(S("up.db"), i == 3 ? 200 : -1, &db[i], &why));
    OK(kr_db_begin(writer, true, &why));
    int fd = open("up.db-shm", O_RDWR);
    uint8_t* start = (uint8_t*)mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK(fd >= 0 && start != MAP_FAILED, "the file next to the database");
    start[0] ^= 1;

    pthread_t t[4];
    int n = 3;
    CHECK(pthread_create(&t[0], NULL, starts_later, &db[0]) == 0, "thread");
    CHECK(pthread_create(&t[1], NULL, starts_later, &db[1]) == 0, "thread");
    CHECK(pthread_create(&t[2], NULL, starts_too_late, &db[3]) == 0, "thread");
#if defined(KR_TASKS)
    void* arg = &db[2];
    kr_spawn(starts_in_task, &arg, sizeof(arg));
#else
    CHECK(pthread_create(&t[n++], NULL, starts_later, &db[2]) == 0, "thread");
#endif
    pthread_join(t[2], NULL);
    kr_time_sleep_ms(3000); /* now SQLite has given up in the others too, and they try again */
    CHECK(atomic_load(&could_start) == 0, "nobody can start yet");
    start[0] ^= 1;
    OK(kr_db_commit(writer, &why));
    for (int i = 0; i < n; i++) {
        if (i != 2) pthread_join(t[i], NULL);
    }
#if defined(KR_TASKS)
    kr_tasks_wait(-1);
#endif
    CHECK(number(writer, "SELECT n FROM t") == 3, "all of them have started after that");
    munmap(start, 4096);
    close(fd);
    for (int i = 0; i < 4; i++) kr_db_drop(&db[i]);
    kr_db_drop(&writer);
}

#if defined(KR_TASKS)
static atomic_int written;

static void writes_once(void* args) {
    KrDb db;
    memcpy(&db, args, sizeof(db));
    OK(kr_db_begin(db, true, &why));
    int64_t before, after;
    KrStmt n = prepare(db, "SELECT n FROM turns");
    CHECK(step(n) && kr_stmt_int(n, 0, &before) == 0, "before");
    kr_stmt_reset(n);
    kr_task_sleep_ms(1); /* now it needs a thread again to finish */
    CHECK(step(n) && kr_stmt_int(n, 0, &after) == 0 && before == after, "nobody else writes");
    kr_stmt_drop(&n);
    OK(kr_db_exec(db, S("UPDATE turns SET n = n + 1"), &why));
    OK(kr_db_commit(db, &why));
    kr_db_drop(&db);
    atomic_fetch_add(&written, 1);
}

static atomic_bool has_failed;

static void fails_to_write(void* args) {
    KrDb db;
    memcpy(&db, args, sizeof(db));
    int64_t start = kr_time_timer_ns();
    FAILS(kr_db_begin(db, true, &why), KR_KIND_TIMED_OUT, "database is locked");
    int64_t ms = (kr_time_timer_ns() - start) / 1000000;
    CHECK(ms >= 60 && ms < 20000, "the limit");
    CHECK(!kr_db_in_transaction(db), "it has not started");
    kr_db_drop(&db);
    atomic_store(&has_failed, true);
}

/* If each of them kept its thread while it waits, none would be left for the one whose
 * turn it is. */
static void turns(void) {
    const int n = (int)KR_THREADS_MOST + 20;
    /* As on a Mac where nobody has changed it. The first database raises it. */
    struct rlimit files;
    CHECK(getrlimit(RLIMIT_NOFILE, &files) == 0, "limit");
    files.rlim_cur = 256;
    CHECK(setrlimit(RLIMIT_NOFILE, &files) == 0, "limit");
    KrDb db = open_db("turns.db");
    OK(kr_db_exec(db, S("CREATE TABLE turns(n); INSERT INTO turns VALUES (0)"), &why));
    OK(kr_db_begin(db, true, &why)); /* nobody can start before all of them are there */
    for (int i = 0; i < n; i++) {
        KrDb own;
        OK(kr_db_open(S("turns.db"), -1, &own, &why));
        kr_spawn(writes_once, &own, sizeof(own));
    }
    KrDb quick;
    OK(kr_db_open(S("turns.db"), 60, &quick, &why));
    kr_spawn(fails_to_write, &quick, sizeof(quick));
    kr_time_sleep_ms(200);
    /* On a busy computer that task can start late, and the others must not go on before its
     * limit. */
    int64_t start = kr_time_timer_ns();
    while (!atomic_load(&has_failed)) {
        CHECK(kr_time_timer_ns() - start < 60000000000, "its limit ends");
        kr_time_sleep_ms(1);
    }
    OK(kr_db_commit(db, &why));
    for (int before = -1; !kr_tasks_wait(60000);) {
        CHECK(atomic_load(&written) > before, "somebody always gets a turn");
        before = atomic_load(&written);
    }
    char want[16];
    snprintf(want, sizeof(want), "%d", n);
    text_is(db, "SELECT CAST(n AS TEXT) FROM turns", want);
    kr_db_drop(&db);
}
#endif

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "open") == 0) {
        opening();
    } else if (strcmp(mode, "statements") == 0) {
        statements();
    } else if (strcmp(mode, "values") == 0) {
        values();
    } else if (strcmp(mode, "transactions") == 0) {
        transactions();
    } else if (strcmp(mode, "search") == 0) {
        search();
    } else if (strcmp(mode, "tasks") == 0) {
        tasks();
    } else if (strcmp(mode, "crash") == 0) {
        crash();
    } else if (strcmp(mode, "gives_up") == 0) {
        gives_up();
#if defined(KR_TASKS)
    } else if (strcmp(mode, "turns") == 0) {
        turns();
#endif
    } else {
        fprintf(stderr, "unknown mode\n");
        return 2;
    }
    return 0;
}
