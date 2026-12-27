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

static uint32_t put_name(uint32_t file, const char* name) {
    uint32_t at = put(file);
    (void)put_text(name);
    return at;
}

static uint32_t put_call(uint32_t name, uint32_t line, uint32_t col, uint32_t next) {
    uint32_t at = put(name);
    (void)put(line), (void)put(col), (void)put(next);
    return at;
}

static void put_u32(uint32_t at, uint32_t n) { memcpy(bytes + at, &n, sizeof(n)); }

/* Four functions of 100 bytes each, from 1000 bytes after the table on, and the places of two checks after them. */
#define FIRST 1000u
static void build(void) {
    memcpy(bytes, "krcalls1", 8);
    put_u32(8, 4);
    put_u32(12, 2);
    size = KR_CALLS_HEAD + 6u * 8u;
    uint32_t file = put_text("a.kr");
    uint32_t main_name = put_name(file, "main"), left = put_name(file, "left"), right = put_name(file, "right");
    uint32_t down = put_name(file, "down"), both = put_name(file, "both");
    uint32_t in_main = put_call(main_name, 300, 5, 0);
    uint32_t in_both = put_call(both, 0, 0, 0);
    uint32_t in_left = put_call(left, 7, 1, put_call(both, 20, 2, 0));
    uint32_t unclear = put_call(right, 0, 0, put_call(0, 0, 0, in_both));
    uint32_t in_down = put_call(down, 4, 12, 0);

    /* `main` is in optimized code: a call ends at byte 20, and one at byte 50 with nothing known. */
    uint32_t main_pieces = put(100);
    (void)put(main_name), (void)put(1);
    (void)put(20), (void)put(in_main * 2u), (void)put(30), (void)put(0), (void)put(0);
    /* `both` has one call of the function that ends the program, for `left` and `right`, and an ordinary one. */
    uint32_t both_pieces = put(100);
    (void)put(both), (void)put(1);
    (void)put(40), (void)put(in_both * 2u + 1u), (void)put(2), (void)put(in_left), (void)put(unclear);
    (void)put(10), (void)put(in_left * 2u), (void)put(0);
    /* `down` is in other code: each part up to a byte belongs to a place. */
    uint32_t down_pieces = put(100);
    (void)put(down), (void)put(0);
    (void)put(60), (void)put(in_down * 2u), (void)put(40), (void)put(0), (void)put(0);
    /* A function that isn't from Kraken. */
    uint32_t other_pieces = put(100);
    (void)put(0), (void)put(1), (void)put(0);

    uint32_t functions[] = {main_pieces, both_pieces, down_pieces, other_pieces};
    for (uint32_t i = 0; i < 4; i++) {
        put_u32(KR_CALLS_HEAD + i * 8u, FIRST + i * 100u);
        put_u32(KR_CALLS_HEAD + i * 8u + 4u, functions[i]);
    }
    /* The places of the checks of `left` and `right`. */
    put_u32(KR_CALLS_HEAD + 32u, 5000), put_u32(KR_CALLS_HEAD + 36u, left);
    put_u32(KR_CALLS_HEAD + 40u, 5100), put_u32(KR_CALLS_HEAD + 44u, right);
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

static void begin(KrCallList* l, const uint8_t* table, uint32_t length, uint32_t check) {
    memset(l, 0xaa, sizeof(*l));
    l->table = table;
    l->size = length;
    l->at = check > 0 ? table + check : NULL;
    l->now.times = 0;
    l->shown = l->waiting = l->used = 0;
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

#define AT(function, byte) ((uintptr_t)bytes + FIRST + (function) * 100u + (byte))

int main(int argc, char** argv) {
    int rounds = argc > 1 ? atoi(argv[1]) : 200000;
    written = tmpfile();
    if (!written || dup2(fileno(written), STDERR_FILENO) < 0) return 2;
    build();
    KrCallList l;

    begin(&l, bytes, size, 0);
    if (kr_calls_at(&l, AT(1, 50), true) != KR_HAS_CALLED) failed = printf("not after a call\n");
    kr_calls_at(&l, AT(0, 20), true);
    kr_calls_finish(&l);
    expect("a chain", "  --> a.kr:7:1\n     in left\n     called by both at a.kr:20:2\n     called by main at a.kr:300:5\n");

    /* A call of which nothing is known, a byte beside a call, code after the last call, and code that isn't there. */
    begin(&l, bytes, size, 0);
    kr_calls_at(&l, AT(0, 50), true);
    kr_calls_finish(&l);
    expect("nothing known", "");
    begin(&l, bytes, size, 0);
    if (kr_calls_at(&l, AT(0, 5), false) != 5u) failed = printf("wrong distance\n");
    kr_calls_finish(&l);
    expect("the stack is full", "     in main\n");
    begin(&l, bytes, size, 0);
    kr_calls_at(&l, AT(3, 5), true);
    kr_calls_at(&l, AT(0, 0), true); /* one byte before the first function */
    kr_calls_at(&l, AT(4, 1), true);
    kr_calls_at(&l, 0, true);
    kr_calls_at(&l, UINTPTR_MAX, true);
    kr_calls_finish(&l);
    expect("other code", "");

    /* One call for two functions. The check says which one it was. */
    begin(&l, bytes, size, 5040);
    kr_calls_at(&l, AT(1, 40), true);
    kr_calls_finish(&l);
    expect("left", "     in left\n     called by both at a.kr:20:2\n");
    begin(&l, bytes, size, 5140);
    kr_calls_at(&l, AT(1, 40), true);
    kr_calls_finish(&l);
    expect("right", "     in right\n     ...\n     called by both\n");
    begin(&l, bytes, size, 0);
    kr_calls_at(&l, AT(1, 40), true);
    kr_calls_finish(&l);
    expect("no check", "     in both\n");

    /* The same call many times, and more calls than are shown. */
    begin(&l, bytes, size, 0);
    for (int i = 0; i < 1000; i++) kr_calls_at(&l, AT(2, 30), true);
    kr_calls_at(&l, AT(0, 20), true);
    kr_calls_finish(&l);
    expect("the same", "  --> a.kr:4:12\n     in down\n     called by down at a.kr:4:12 (999 times)\n"
                       "     called by main at a.kr:300:5\n");
    begin(&l, bytes, size, 0);
    for (int i = 0; i < 50; i++) kr_calls_at(&l, AT(i % 2 * 2, 20), true);
    kr_calls_finish(&l);
    const char* got = shown();
    size_t lines = 0;
    for (const char* c = got; *c; c++) lines += *c == '\n';
    if (lines != 2u * KR_CALLS_SHOWN + 2u || !strstr(got, "\n     ... 18 more\n")) {
        failed = printf("%zu lines:\n%s", lines, got);
    }

    /* A damaged table, in memory that ends with it. */
    size_t longest = 0;
    for (int round = 0; round < rounds; round++) {
        uint32_t length = below(8) == 0 ? KR_CALLS_HEAD + below(size - KR_CALLS_HEAD) : size;
        uint8_t* table = malloc(length);
        if (!table) return 2;
        memcpy(table, bytes, length);
        for (uint32_t left = below(6); left > 0; left--) {
            uint32_t at = below(length);
            table[at] = (uint8_t)below(256);
        }
        begin(&l, table, length, below(2) ? 5000u + below(200) : 0);
        for (uint32_t left = below(12); left > 0; left--) {
            uintptr_t pc = (uintptr_t)table + FIRST + below(420);
            kr_calls_at(&l, pc, below(4) > 0);
        }
        kr_calls_finish(&l);
        off_t end = lseek(STDERR_FILENO, 0, SEEK_CUR);
        if ((size_t)end > longest) longest = (size_t)end;
        if (lseek(STDERR_FILENO, 0, SEEK_SET) != 0) return 2;
        free(table);
    }
    if (longest > (1u << 20)) failed = printf("%zu bytes for a damaged table\n", longest);
    if (!failed) printf("ok\n");
    return failed;
}
