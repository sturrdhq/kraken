/* Tests src/runtime/calls.c: the list of functions that led to a crash. The table is written by hand here, as
 * src/calls.rs describes it. Built with the address checker, it also tries 200,000 damaged tables. */
#include "calls.c"

#include <stdio.h>
#include <stdlib.h>

static uint8_t bytes[4096];
static uint32_t size;

static uint32_t put(uint32_t n) {
    uint32_t at = size;
    for (; n >= 0x80u; n >>= 7u) bytes[size++] = (uint8_t)(n | 0x80u);
    bytes[size++] = (uint8_t)n;
    return at;
}

static uint32_t put_text(const char* text) {
    uint32_t at = size;
    memcpy(bytes + size, text, strlen(text) + 1u);
    size += (uint32_t)strlen(text) + 1u;
    return at;
}

/* A place is written as the distance back to it. */
static uint32_t put_back(uint32_t from, uint32_t to) { return put(to > 0 ? from - to : 0); }

static uint32_t put_name(uint32_t file, const char* name) {
    uint32_t at = put_back(size, file);
    (void)put_text(name);
    return at;
}

static uint32_t put_call(uint32_t name, uint32_t line, uint32_t col, uint32_t next) {
    uint32_t at = put_back(size, name);
    (void)put(line), (void)put(col), (void)put_back(at, next);
    return at;
}

static void put_u32(uint32_t at, uint32_t n) { memcpy(bytes + at, &n, sizeof(n)); }

/* The start of the pieces of a function with 100 bytes. `first` is where its first call ends, or -1 if this isn't
 * optimized code. */
static uint32_t pieces, last_call;
static uint32_t put_function(uint32_t name, int first) {
    pieces = last_call = put(100u / KR_CALLS_STEP);
    (void)put_back(pieces, name);
    (void)put(first < 0 ? 0 : (uint32_t)first / KR_CALLS_STEP + 1u);
    return pieces;
}

static void put_piece(uint32_t more, uint32_t call) {
    (void)put(more / KR_CALLS_STEP);
    (void)put(call == 0 ? 0 : call >= last_call ? (call - last_call) * 2u + 1u : (last_call - call) * 2u);
    if (call > 0) last_call = call;
}

/* Four functions of 100 bytes each, from 1000 bytes after the table on, with 20 bytes between them. */
#define FIRST 1000u
#define NEXT 120u
static void build(void) {
    memcpy(bytes, "krcalls1", 8);
    put_u32(8, 4);
    size = KR_CALLS_HEAD + 4u * 8u;
    uint32_t file = put_text("a.kr");
    uint32_t main_name = put_name(file, "main"), left = put_name(file, "left");
    uint32_t down = put_name(file, "down"), both = put_name(file, "both");
    uint32_t in_main = put_call(main_name, 300, 5, 0);
    uint32_t in_both = put_call(0, 0, 0, put_call(both, 0, 0, 0));
    uint32_t in_left = put_call(left, 7, 1, put_call(both, 20, 2, 0));
    uint32_t in_down = put_call(down, 4, 12, 0);

    /* `main` is in optimized code. It has a call that isn't here and ends at byte 8, one that ends at byte 20, and
     * one at byte 52 with nothing known. */
    uint32_t functions[4] = {put_function(main_name, 8)};
    put_piece(20, in_main), put_piece(32, 0), (void)put(0);
    /* `both` has one call that clang has made out of several, and ordinary ones. */
    functions[1] = put_function(both, 40);
    put_piece(40, in_both), put_piece(12, in_left), put_piece(8, in_main), put_piece(8, in_main);
    put_piece(4, in_left), (void)put(0);
    /* `down` is in other code: each part up to a byte belongs to a place. */
    functions[2] = put_function(down, -1);
    put_piece(60, in_down), put_piece(40, 0), (void)put(0);
    /* A function that isn't from Kraken. */
    functions[3] = put_function(0, 0);
    (void)put(0);

    for (uint32_t i = 0; i < 4; i++) {
        put_u32(KR_CALLS_HEAD + i * 8u, FIRST + i * NEXT);
        put_u32(KR_CALLS_HEAD + i * 8u + 4u, functions[i]);
    }
}

static char out[1 << 16];
static FILE* written;

static const char* shown(void) {
    rewind(written);
    size_t n = fread(out, 1, sizeof(out) - 1u, written);
    out[n] = 0;
    rewind(written);
    if (ftruncate(STDERR_FILENO, 0) != 0) abort();
    return out;
}

static void begin_full(KrCallList* l, const uint8_t* table, uint32_t length, bool has_place, bool is_full) {
    memset(l, 0xaa, sizeof(*l));
    l->table = table;
    l->size = length;
    l->has_place = has_place;
    l->is_full = is_full;
    l->now.times = 0;
    l->shown = l->waiting = l->used = 0;
}

static void begin(KrCallList* l, const uint8_t* table, uint32_t length, bool has_place) {
    begin_full(l, table, length, has_place, false);
}

static uint32_t below(uint32_t limit) {
    static uint64_t state = 42;
    state = state * 6364136223846793005u + 1442695040888963407u;
    return (uint32_t)(state >> 33) % limit;
}

static int failed;

static void expect(const char* what, const char* wanted) {
    const char* got = shown();
    if (strcmp(got, wanted) == 0) return;
    printf("%s, wanted:\n%sgot:\n%s", what, wanted, got);
    failed = 1;
}

#define AT(function, byte) ((uintptr_t)bytes + FIRST + (function) * NEXT + (byte))

int main(int argc, char** argv) {
    int rounds = argc > 1 ? atoi(argv[1]) : 200000;
    written = tmpfile();
    if (!written || dup2(fileno(written), STDERR_FILENO) < 0) return 2;
    build();
    KrCallList l;

    begin(&l, bytes, size, false);
    if (kr_calls_at(&l, AT(1, 52), true) != KR_HAS_CALLED) failed = printf("not after a call\n");
    kr_calls_at(&l, AT(0, 20), true);
    kr_calls_finish(&l);
    expect("a chain",
           "  --> a.kr:7:1\n     in left\n     called by both at a.kr:20:2\n     called by main at a.kr:300:5\n");

    /* A call of which nothing is known, a byte beside a call, code after the last call, and other code. */
    begin(&l, bytes, size, false);
    kr_calls_at(&l, AT(0, 52), true);
    kr_calls_finish(&l);
    expect("nothing known", "");
    begin(&l, bytes, size, false);
    if (kr_calls_at(&l, AT(0, 4), false) != 4u) failed = printf("wrong distance\n");
    kr_calls_finish(&l);
    expect("the stack is full", "     in main\n");
    begin(&l, bytes, size, false);
    if (kr_calls_at(&l, AT(0, 0), false) != 0) failed = printf("not the start\n");
    kr_calls_finish(&l);
    expect("the stack is full at the start", "     in main\n");
    begin(&l, bytes, size, false);
    if (kr_calls_at(&l, AT(0, 8), false) != KR_HAS_CALLED) failed = printf("main has called something\n");
    if (kr_calls_at(&l, AT(3, 96), false) != 96u) failed = printf("it calls nothing\n");
    kr_calls_finish(&l);
    expect("the stack is full after a call", "     in main\n");
    begin(&l, bytes, size, false);
    kr_calls_at(&l, AT(1, 60), true);
    kr_calls_at(&l, AT(1, 68), true);
    kr_calls_finish(&l);
    expect("a call before and the same call",
           "  --> a.kr:300:5\n     in main\n     called by main at a.kr:300:5\n");
    begin(&l, bytes, size, false);
    kr_calls_at(&l, AT(1, 72), true);
    kr_calls_finish(&l);
    expect("a call right after another one", "  --> a.kr:7:1\n     in left\n     called by both at a.kr:20:2\n");
    /* A call that the table doesn't know. Clang can have put other functions around it, so lines can be missing. */
    begin(&l, bytes, size, false);
    kr_calls_at(&l, AT(2, 30), true);
    kr_calls_at(&l, AT(0, 30), true);
    kr_calls_at(&l, AT(3, 5), true);
    kr_calls_finish(&l);
    expect("calls that aren't known",
           "  --> a.kr:4:12\n     in down\n     ...\n     called by main\n     ...\n");
    /* If the stack is full, the first one is where that was, and not after a call. */
    begin_full(&l, bytes, size, false, true);
    kr_calls_at(&l, AT(0, 30), true);
    kr_calls_at(&l, AT(1, 30), true);
    kr_calls_finish(&l);
    expect("a full stack in something like memcpy", "     in main\n     ...\n     called by both\n");
    begin(&l, bytes, size, false);
    kr_calls_at(&l, AT(0, 0), true); /* one byte before the first function */
    if (kr_calls_at(&l, AT(0, 110), true) != KR_UNKNOWN) failed = printf("code between two functions\n");
    kr_calls_at(&l, AT(4, 1), true);
    kr_calls_at(&l, 0, true);
    kr_calls_at(&l, UINTPTR_MAX, true);
    kr_calls_finish(&l);
    expect("other code", "");

    /* The message has the place already, and a call that clang has made out of several. */
    begin(&l, bytes, size, true);
    kr_calls_at(&l, AT(1, 52), true);
    kr_calls_at(&l, AT(1, 40), true);
    kr_calls_at(&l, AT(0, 20), true);
    kr_calls_finish(&l);
    expect("a gap", "     in left\n     called by both at a.kr:20:2\n     ...\n     called by both\n"
                    "     called by main at a.kr:300:5\n");
    begin(&l, bytes, size, false);
    kr_calls_at(&l, AT(1, 40), true);
    kr_calls_finish(&l);
    expect("a gap at the start", "     ...\n     in both\n");

    /* The same call many times, and more calls than are shown. */
    begin(&l, bytes, size, false);
    for (int i = 0; i < 1000; i++) kr_calls_at(&l, AT(2, 30), true);
    kr_calls_at(&l, AT(0, 20), true);
    kr_calls_finish(&l);
    expect("the same", "  --> a.kr:4:12\n     in down\n     called by down at a.kr:4:12 (999 times)\n"
                       "     called by main at a.kr:300:5\n");
    begin(&l, bytes, size, false);
    for (int i = 0; i < 49; i++) kr_calls_at(&l, AT(i % 2 * 2, 20), true);
    kr_calls_at(&l, AT(1, 52), true);
    kr_calls_finish(&l);
    const char* got = shown();
    size_t lines = 0;
    for (const char* c = got; *c; c++) lines += *c == '\n';
    const char* end = "at a.kr:300:5\n     called by left at a.kr:7:1\n     called by both at a.kr:20:2\n";
    size_t length = strlen(got), last = strlen(end);
    if (lines != 2u * KR_CALLS_SHOWN + 2u || !strstr(got, "\n     ... 19 more\n") || length < last ||
        strcmp(got + length - last, end) != 0) {
        failed = printf("%zu lines:\n%s", lines, got);
    }

    /* A damaged table, in memory that ends with it. */
    size_t longest = 0;
    for (int round = 0; round < rounds; round++) {
        uint32_t some = below(8) == 0 ? KR_CALLS_HEAD + below(size - KR_CALLS_HEAD) : size;
        uint8_t* table = malloc(some);
        if (!table) return 2;
        memcpy(table, bytes, some);
        for (uint32_t left = below(6); left > 0; left--) {
            uint32_t at = below(some);
            table[at] = (uint8_t)below(256);
        }
        begin_full(&l, table, some, below(2) > 0, below(2) > 0);
        for (uint32_t left = below(12); left > 0; left--) {
            uintptr_t pc = (uintptr_t)table + FIRST + below(500);
            kr_calls_at(&l, pc, below(4) > 0);
        }
        kr_calls_finish(&l);
        off_t shown_end = lseek(STDERR_FILENO, 0, SEEK_CUR);
        if ((size_t)shown_end > longest) longest = (size_t)shown_end;
        if (lseek(STDERR_FILENO, 0, SEEK_SET) != 0) return 2;
        free(table);
    }
    if (longest > (1u << 20)) failed = printf("%zu bytes for a damaged table\n", longest);
    if (!failed) printf("ok\n");
    return failed;
}
