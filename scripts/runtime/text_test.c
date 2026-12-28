/* Checks src/runtime/text.h and src/runtime/bytes.h, and how values become text.
 *
 *   text_test cases    read cases from the input and write each answer; the Rust
 *                      test makes the cases and knows the right answers
 *   text_test threads  many threads use every function at the same time
 *   text_test huge X   sizes that do not fit must end in a panic (X: hex, base64, add)
 *   text_test sha256   the processor's instructions give the same hashes as the plain way
 *   text_test utf8     the check for UTF-8 finds the same place as a simple one
 *   text_test next     the next of a few bytes is the same one as with a simple loop
 *   text_test add      a piece of each length is copied whole, and nothing outside of it is read or written
 *   text_test bytes    hex and base64 of each length give the same as a simple way, up to the edge of the memory
 *   text_test room     a text made of a list keeps only little room for more
 *   text_test locale   numbers must not depend on the system's language settings
 *   text_test speed    how fast each function is (not part of the tests)
 *
 * A case is one letter and three texts. A text is a 4-byte length and its bytes.
 */
#include "kraken_rt.h"
#include "text.h"
#include "bytes.h"
#include <locale.h>
#include <pthread.h>
#include <sys/mman.h>
#include <time.h>

#define CHECK(ok, what)                                                        \
    do {                                                                       \
        if (!(ok)) {                                                           \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);         \
            exit(1);                                                           \
        }                                                                      \
    } while (0)

/* Writes the text as it is, without an end of the line. */
static void write_str(KrStr s) {
    if (s.len > 0) fwrite(s.ptr, 1, s.len, stdout);
}

static KrStrView view(const KrStr* s) { return kr_str_as_view(s); }

static KrStrView lit(const char* s) { return kr_strview_lit(s, strlen(s)); }

static void add_u64(KrStr* out, uint64_t v) {
    uint8_t b[8];
    for (size_t i = 0; i < 8; i++) b[i] = (uint8_t)(v >> (i * 8u));
    kr_text_add(out, (KrStrView){b, 8});
}

static void add_all(KrStr* out, KrStr s) {
    kr_text_add(out, view(&s));
    kr_str_drop(&s);
}

/* Writes one value as text. The first letter of its type picks the function. */
static void add_value(KrStr* out, char type, const uint8_t* bytes) {
    uint8_t text[KR_FMT_MOST + 1u];
    size_t n = 0;
    text[KR_FMT_MOST] = 0xEEu;
#define VALUE(letter, c_type, name)                                            \
    case letter: {                                                             \
        c_type v;                                                              \
        memcpy(&v, bytes, sizeof(v));                                          \
        n = kr_fmt_##name(v, text);                                            \
        break;                                                                 \
    }
    switch (type) {
        VALUE('i', int64_t, i64)
        VALUE('u', uint64_t, u64)
        VALUE('I', kr_i128, i128)
        VALUE('U', kr_u128, u128)
        VALUE('f', float, f32)
        VALUE('d', double, f64)
        VALUE('c', uint32_t, char)
        VALUE('b', bool, bool)
    default: CHECK(false, "unknown type");
    }
    CHECK(n <= KR_FMT_MOST && text[KR_FMT_MOST] == 0xEEu, "KR_FMT_MOST is too small");
    kr_text_add(out, (KrStrView){text, n});
}

/* Adds the answer for one case to `out`. */
static void answer(char what, const KrStrView in[3], KrStr* out) {
    KrStrView a = in[0];
    KrStrView b = in[1];
    KrStrView c = in[2];
    KrStr made;
    switch (what) {
    case 'u':
        add_u64(out, kr_utf8_valid(a) ? 1u : 0u);
        break;
    case 'f': { /* every place, also where matches overlap */
        size_t at = 0;
        while ((at = kr_text_find(a, b, at)) != KR_NOT_FOUND) {
            add_u64(out, at);
            at++;
        }
        CHECK(kr_text_contains(a, b) == (kr_text_find(a, b, 0) != KR_NOT_FOUND), "contains");
        break;
    }
    case 'w':
        add_u64(out, (kr_text_starts_with(a, b) ? 1u : 0u) + (kr_text_ends_with(a, b) ? 2u : 0u));
        break;
    case 's': {
        KrSplit parts = kr_text_split(a, b);
        KrStrView part;
        KrStrView same;
        size_t at = 0;
        while (kr_split_next(&parts, &part)) {
            add_u64(out, part.len);
            kr_text_add(out, part);
            CHECK(kr_split_part(a, b, &at, &same) && same.ptr == part.ptr && same.len == part.len, "split_part");
        }
        CHECK(!kr_split_part(a, b, &at, &same), "split_part goes on after the end");
        CHECK(!kr_split_next(&parts, &part), "split goes on after the end");
        break;
    }
    case 'r': add_all(out, kr_text_replace(a, b, c)); break;
    case 'l': add_all(out, kr_text_to_lower(a)); break;
    case 'U': add_all(out, kr_text_to_upper(a)); break;
    case 'i': {
        int64_t v = 0;
        add_u64(out, (uint64_t)kr_parse_int(a, &v));
        add_u64(out, (uint64_t)v);
        break;
    }
    case 'd': {
        double v = 0;
        uint64_t bits;
        add_u64(out, (uint64_t)kr_parse_float(a, &v));
        memcpy(&bits, &v, sizeof(bits));
        add_u64(out, bits);
        break;
    }
    case 'c':
        for (size_t i = 0; i + 4 <= a.len; i += 4) {
            kr_text_add_char(out, (uint32_t)kr_load_le32(a.ptr + i));
        }
        break;
    case 'p': add_value(out, (char)a.ptr[0], b.ptr); break;
    case 'h':
        add_all(out, kr_hex_encode(a));
        break;
    case 'H':
        add_u64(out, kr_hex_decode(a, &made));
        add_all(out, made);
        break;
    case 'b':
    case 'v':
        add_all(out, kr_base64_encode(a, what == 'v'));
        break;
    case 'B':
    case 'V':
        add_u64(out, kr_base64_decode(a, what == 'V', &made));
        add_all(out, made);
        break;
    case 'S': { /* in one go, and in pieces of every size up to b.len */
        uint8_t hash[32];
        uint8_t other[32];
        kr_sha256(a, hash);
        for (size_t step = 1; step <= b.len; step++) {
            uint32_t state[8];
            uint64_t len = 0;
            uint8_t rest[64];
            memcpy(state, kr_sha256_first, sizeof(state));
            for (size_t i = 0; i < a.len; i += step) {
                size_t n = a.len - i < step ? a.len - i : step;
                kr_sha256_add(state, &len, rest, (KrStrView){a.ptr + i, n});
            }
            kr_sha256_finish(state, len, rest, other);
            CHECK(memcmp(hash, other, 32) == 0, "hashing in pieces");
            kr_sha256_finish(state, len, rest, other);
            CHECK(memcmp(hash, other, 32) == 0, "the end changes nothing");
        }
        kr_text_add(out, (KrStrView){hash, 32});
        break;
    }
    default: CHECK(false, "unknown case");
    }
}

/* ---- cases ---- */

/* A block of exactly this size, so a sanitizer sees a read past the end. */
static KrStrView read_text(void) {
    uint8_t n[4];
    CHECK(fread(n, 1, 4, stdin) == 4, "input ends too early");
    size_t len = (size_t)kr_load_le32(n);
    if (len == 0) return (KrStrView){NULL, 0};
    uint8_t* p = (uint8_t*)malloc(len);
    CHECK(p != NULL && fread(p, 1, len, stdin) == len, "input ends too early");
    return (KrStrView){p, len};
}

static void cases(void) {
    int what;
    while ((what = getchar()) != EOF) {
        KrStrView in[3];
        for (size_t i = 0; i < 3; i++) in[i] = read_text();
        KrStr out = {NULL, 0, 0};
        answer((char)what, in, &out);
        uint8_t n[4];
        for (size_t i = 0; i < 4; i++) n[i] = (uint8_t)(out.len >> (i * 8u));
        fwrite(n, 1, 4, stdout);
        write_str(out);
        kr_str_drop(&out);
        for (size_t i = 0; i < 3; i++) free((void*)in[i].ptr);
    }
}

/* ---- threads ---- */

static const char* const SAMPLES[][3] = {
    {"u", "caf\xc3\xa9 au lait", ""},   {"f", "abababab", "aba"},
    {"w", "/docs/intro", "/docs"},      {"s", "a=1&b=2&c", "&"},
    {"r", "one two one", "one"},        {"l", "Content-Type", ""},
    {"U", "Content-Type", ""},          {"i", "-9223372036854775808", ""},
    {"d", "2.2250738585072011e-308", ""}, {"h", "Kraken", ""},
    {"H", "4b72616b656e", ""},          {"b", "Kraken!", ""},
    {"B", "S3Jha2VuIQ==", ""},          {"V", "S3Jha2VuIQ", ""},
    {"S", "abc", "12"},
};
#define SAMPLE_COUNT (sizeof(SAMPLES) / sizeof(SAMPLES[0]))

static KrStr all_samples(void) {
    KrStr out = {NULL, 0, 0};
    for (size_t i = 0; i < SAMPLE_COUNT; i++) {
        KrStrView in[3] = {lit(SAMPLES[i][1]), lit(SAMPLES[i][2]), lit("three")};
        answer(SAMPLES[i][0][0], in, &out);
    }
    return out;
}

static void* use_all(void* arg) {
    for (int i = 0; i < 300; i++) {
        KrStr got = all_samples();
        CHECK(kr_str_eq(got, *(const KrStr*)arg), "another answer on another thread");
        kr_str_drop(&got);
    }
    return NULL;
}

static void threads(void) {
    pthread_t t[8];
    KrStr right = all_samples();
    for (size_t i = 0; i < 8; i++) CHECK(pthread_create(&t[i], NULL, use_all, &right) == 0, "start");
    for (size_t i = 0; i < 8; i++) pthread_join(t[i], NULL);
    kr_str_drop(&right);
}

/* ---- huge ---- */

static void huge(const char* what) {
    uint8_t byte = 'x';
    KrStrView text = {&byte, SIZE_MAX / 2u + 1u};
    if (strcmp(what, "hex") == 0) kr_hex_encode(text);
    if (strcmp(what, "base64") == 0) kr_base64_encode((KrStrView){&byte, SIZE_MAX}, false);
    if (strcmp(what, "add") == 0) {
        KrStr b = {&byte, 1, 1};
        kr_text_add(&b, (KrStrView){&byte, SIZE_MAX});
    }
    CHECK(false, "a size that does not fit was accepted");
}

/* ---- locale ---- */

static void locale(void) {
    static const char* const NAMES[] = {"de_DE.UTF-8", "de_DE", "fr_FR.UTF-8", "ru_RU.UTF-8"};
    for (size_t i = 0; i < sizeof(NAMES) / sizeof(NAMES[0]); i++) {
        if (setlocale(LC_ALL, NAMES[i]) == NULL || strtod("1.5", NULL) == 1.5) continue;
        double v = 0;
        CHECK(kr_parse_float(lit("1.5"), &v) == KR_PARSE_OK && v == 1.5, "1.5");
        CHECK(kr_parse_float(lit("1,5"), &v) == KR_PARSE_BAD, "1,5");
        CHECK(kr_parse_float(lit("-12.25e-1"), &v) == KR_PARSE_OK && v == -1.225, "-12.25e-1");
        printf("checked with %s\n", NAMES[i]);
        return;
    }
    printf("no locale with a decimal comma here\n");
}

/* ---- speed ---- */

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

static void speed_of(const char* name, char what, KrStrView a, KrStrView b, KrStrView c) {
    KrStrView in[3] = {a, b, c};
    double best = 1e9;
    for (int i = 0; i < 5; i++) {
        KrStr out = {NULL, 0, 0};
        double start = now();
        answer(what, in, &out);
        double took = now() - start;
        if (took < best) best = took;
        kr_str_drop(&out);
    }
    printf("%-34s %8.2f ms %8.0f MB/s\n", name, best * 1e3, (double)a.len / best / 1e6);
}

static void speed(void) {
    const char* line = "The quick brown fox jumps over the lazy dog, and reads /docs/intro.\n";
    const char* accents = "Voil\xc3\xa0 un caf\xc3\xa9 tr\xc3\xa8s \xc3\xa9l\xc3\xa9gant \xf0\x9f\xa6\x91\n";
    size_t size = 16u << 20;
    KrStr text = {NULL, 0, 0};
    KrStr mixed = {NULL, 0, 0};
    KrStr same = {NULL, 0, 0};
    while (text.len < size) kr_text_add(&text, lit(line));
    while (mixed.len < size) kr_text_add(&mixed, lit(accents));
    while (same.len < size) kr_text_add(&same, lit("aaaaaaaa"));
    KrStr worst = {NULL, 0, 0};
    kr_text_add(&worst, (KrStrView){same.ptr, size / 4u});
    kr_text_add(&worst, lit("b"));
    kr_text_add(&worst, (KrStrView){same.ptr, size / 4u});
    KrStrView none = {NULL, 0};
    KrStr hex = kr_hex_encode(view(&text));
    KrStr base64 = kr_base64_encode(view(&text), false);
    speed_of("utf8, English", 'u', view(&text), none, none);
    speed_of("utf8, French", 'u', view(&mixed), none, none);
    speed_of("find, not there", 'f', view(&text), lit("the lazy cat"), none);
    speed_of("find, 4 MB of a, b, 4 MB of a", 'f', view(&same), view(&worst), none);
    speed_of("split into lines", 's', view(&text), lit("\n"), none);
    speed_of("replace fox", 'r', view(&text), lit("fox"), lit("squid"));
    speed_of("to_lower", 'l', view(&text), none, none);
    speed_of("hex", 'h', view(&text), none, none);
    speed_of("hex, back", 'H', view(&hex), none, none);
    speed_of("base64", 'b', view(&text), none, none);
    speed_of("base64, back", 'B', view(&base64), none, none);
    speed_of("sha256", 'S', view(&text), none, none);
    memset(same.ptr, '7', same.len);
    speed_of("parse_int, 16 MB of digits", 'i', view(&same), none, none);
    speed_of("parse_float, 16 MB of digits", 'd', view(&same), none, none);
    double start = now();
    double v = 0;
    double sum = 0;
    for (int i = 0; i < 1000000; i++) {
        kr_parse_float(lit("3.14159265"), &v);
        sum += v;
    }
    printf("%-34s %8.0f ns each (%g)\n", "parse_float 3.14159265", (now() - start) * 1e3, sum);
}

static uint32_t next_number(void) {
    static uint32_t x = 1;
    x = x * 1664525u + 1013904223u;
    return x ^ x >> 13;
}

static void sha256(void) {
#if defined(KR_SHA256_FAST)
    bool can = kr_sha256_look();
    printf("SHA-256 instructions: %s\n", can ? "yes" : "this processor has none");
#if defined(__x86_64__)
    if (!__builtin_cpu_supports("sse4.1")) return; /* it cannot even load the state */
#endif
    static uint8_t data[40 * 64 + 9];
    for (size_t i = 0; i < sizeof(data); i++) data[i] = (uint8_t)next_number();
    for (size_t i = 0; i < 20000; i++) {
        uint32_t want[8];
        uint32_t got[8];
        for (size_t k = 0; k < 8; k++) want[k] = got[k] = next_number();
        /* Without them, it can still load and store the state. */
        size_t blocks = can ? i % 41u : 0;
        data[i % sizeof(data)] = (uint8_t)next_number();
        kr_sha256_blocks_plain(want, data + i % 9u, blocks);
        kr_sha256_blocks_fast(got, data + i % 9u, blocks);
        CHECK(memcmp(want, got, sizeof(want)) == 0, "both ways give the same state");
    }
    if (!can) return;
    for (size_t i = 0; i < 3000; i++) {
        /* The states after the key, and then the hash of the round before and the sum until now, in both ways. */
        uint32_t keys[2][8], want[2][8], got[2][8];
        for (size_t k = 0; k < 16; k++) {
            keys[k / 8u][k % 8u] = next_number();
            want[k / 8u][k % 8u] = got[k / 8u][k % 8u] = next_number();
        }
        kr_pbkdf2_plain(keys[0], keys[1], want[0], want[1], i % 20u);
        kr_pbkdf2_fast(keys[0], keys[1], got[0], got[1], i % 20u);
        CHECK(memcmp(want, got, sizeof(want)) == 0, "both ways give the same rounds of PBKDF2");
    }
#else
    printf("SHA-256 instructions: not for this kind of processor\n");
#endif
}

/* The offset of the first byte that isn't part of valid UTF-8, or `len`. This works out each character and looks whether
 * its number can be written like that. */
static size_t simple_utf8(const uint8_t* p, size_t len) {
    size_t i = 0;
    while (i < len) {
        size_t size = p[i] < 0x80u ? 1 : (p[i] & 0xE0u) == 0xC0u ? 2 : (p[i] & 0xF0u) == 0xE0u ? 3 : (p[i] & 0xF8u) == 0xF0u ? 4 : 0;
        if (size == 0 || size > len - i) return i;
        uint32_t c = size == 1 ? p[i] : p[i] & (0x7Fu >> size);
        for (size_t k = 1; k < size; k++) {
            if ((p[i + k] & 0xC0u) != 0x80u) return i;
            c = c << 6 | (p[i + k] & 0x3Fu);
        }
        static const uint32_t least[] = {0, 0, 0x80, 0x800, 0x10000};
        if (c < least[size] || c > 0x10FFFFu || (c >= 0xD800u && c <= 0xDFFFu)) return i;
        i += size;
    }
    return len;
}

static void same_answer(const uint8_t* p, size_t len) {
    size_t want = simple_utf8(p, len);
    CHECK(kr_utf8_simple(p, 0, len) == (want == len), "the way for old processors");
    CHECK(kr_utf8_name_is_valid(p, len) == (want == len), "the way for names");
    if (kr_utf8_is_valid(p, len) != (want == len)) {
        if (want == len) fprintf(stderr, "FAILED: %zu bytes that are right:", len);
        else fprintf(stderr, "FAILED: %zu bytes, and nobody notices that the one at %zu is wrong:", len, want);
        for (size_t i = want < 20 ? 0 : want - 20; i < len && i < want + 20; i++) fprintf(stderr, " %02X", p[i]);
        fprintf(stderr, "\n");
        exit(1);
    }
}

/* One page with a page before it and one behind it that nobody can read, so a look over the edge stops the test. */
static uint8_t* page_with_edges(size_t page) {
    uint8_t* memory = (uint8_t*)mmap(NULL, 3 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    CHECK(memory != MAP_FAILED, "memory for the texts");
    CHECK(mprotect(memory, page, PROT_NONE) == 0 && mprotect(memory + 2 * page, page, PROT_NONE) == 0, "pages that nobody can read");
    return memory + page;
}

static void utf8(void) {
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    uint8_t* start = page_with_edges(page);
    uint8_t* end = start + page;
    static const char* const parts[] = {"a", "\u00FC", "\u4E2D", "\U0001F600", "a\U0001F600", "ab\u00FCcd ", "\u0436\u0438 ",
                                        "\u07FF\u0800\uD7FF\uE000\uFFFF\U00010000\U0010FFFF\x7F"};
    static const uint8_t odd[] = {0x00, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF,
                                  0xE0, 0xE1, 0xEC, 0xED, 0xEE, 0xEF, 0xF0, 0xF1, 0xF3, 0xF4, 0xF5, 0xFF};
    /* Each length, also in the middle of a character, and one wrong byte at each place. */
    for (size_t part = 0; part < sizeof(parts) / sizeof(*parts); part++) {
        size_t size = strlen(parts[part]);
        /* Only ASCII after a place, which can be in the middle of a character. */
        for (size_t cut = 0; cut <= 300; cut++) {
            uint8_t* p = end - 300;
            for (size_t i = 0; i < 300; i++) p[i] = i < cut ? (uint8_t)parts[part][i % size] : 'x';
            same_answer(p, 300);
        }
        for (size_t len = 0; len <= 210; len++) {
            for (size_t ascii = 0; ascii < 2; ascii++) {
                uint8_t* p = end - len;
                size_t before = ascii == 0 || len < 70 ? 0 : 70;
                for (size_t i = 0; i < len; i++) p[i] = i < before ? 'x' : (uint8_t)parts[part][(i - before) % size];
                same_answer(p, len);
                if (len % 7u != 0 && len > 40) continue;
                for (size_t i = 0; i < len; i++) {
                    uint8_t old = p[i];
                    for (size_t k = 0; k < sizeof(odd); k++) {
                        p[i] = odd[k];
                        same_answer(p, len);
                    }
                    p[i] = old;
                }
                memmove(start, p, len);
                same_answer(start, len);
            }
        }
    }
    /* Each pair of first bytes, with others behind it, in a text of each length up to 64 and across the edges of the blocks in a
     * long one. */
    static const size_t places[] = {1, 28, 29, 30, 31, 77, 78, 79};
    for (uint32_t pair = 0; pair < 65536u; pair++) {
        for (uint32_t rest = 0; rest < 9; rest++) {
            static const uint8_t others[] = {0x41, 0x80, 0xBF};
            const uint8_t four[4] = {(uint8_t)(pair >> 8), (uint8_t)pair, others[rest / 3], others[rest % 3]};
            size_t len = 4 + (pair * 9u + rest) % 61u;
            uint8_t* p = end - len;
            memset(p, 'x', len);
            memcpy(p + (pair * 5u + rest) % (len - 3u), four, 4);
            same_answer(p, len);
            p = end - 100;
            memset(p, 'x', 100);
            memcpy(p, "\u00FC\u00FC", 4);
            size_t at = places[(pair * 9u + rest) % 8u] + 4;
            memcpy(p + at, four, 4);
            same_answer(p, 100);
        }
    }
    munmap(start - page, 3 * page);
}

/* ---- hex and base64 ---- */

typedef struct Writing {
    const char* name;
    const char* letters; /* the letter for each value */
    unsigned bits;       /* so many bits has a letter */
} Writing;

static const Writing WRITINGS[] = {
    {"hex", "0123456789abcdef", 4},
    {"base64", "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/", 6},
    {"base64 for links", "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_", 6},
};

/* One bit after the other, without = signs. Returns the number of letters. */
static size_t simple_write(const Writing* w, const uint8_t* in, size_t len, uint8_t* out) {
    size_t n = 0;
    for (size_t bit = 0; bit < len * 8; bit += w->bits) {
        size_t value = 0;
        for (size_t i = bit; i < bit + w->bits; i++) value = value << 1 | (i < len * 8 ? in[i / 8] >> (7u - i % 8) & 1u : 0u);
        out[n++] = (uint8_t)w->letters[value];
    }
    return n;
}

static bool simple_read(const Writing* w, const uint8_t* in, size_t letters, uint8_t* out) {
    size_t bits = 0;
    size_t len = letters * w->bits / 8;
    bool right = true;
    memset(out, 0, len);
    for (size_t i = 0; i < letters; i++) {
        int c = w->bits == 4 && in[i] >= 'A' && in[i] <= 'Z' ? in[i] + 32 : in[i];
        const char* at = c == 0 ? NULL : strchr(w->letters, c);
        if (at == NULL) return false;
        for (unsigned bit = w->bits; bit-- > 0; bits++) {
            unsigned one = (unsigned)(at - w->letters) >> bit & 1u;
            if (bits < len * 8) out[bits / 8] = (uint8_t)(out[bits / 8] | one << (7u - bits % 8));
            else if (one != 0) right = false;
        }
    }
    return right;
}

/* The ways with and without SIMD. They write up to the edge of the memory. */
static void write_both(const Writing* w, const uint8_t* in, size_t len, uint8_t* end) {
    uint8_t want[600];
    size_t n = simple_write(w, in, len, want);
    bool url = w == &WRITINGS[2];
    size_t room = w->bits == 4 ? n : (len + 2) / 3 * 4; /* the = signs come later */
    uint8_t* to = end - room;
    for (int fast = 0; fast < 2; fast++) {
        memset(to, 0, room);
#if defined(KR_UTF8_FAST)
        if (fast == 1) {
            if (!kr_utf8_can()) return;
            if (w->bits == 4) kr_hex_encode_fast(in, len, to);
            else kr_base64_encode_fast(in, len, to, url);
        }
#else
        if (fast == 1) return;
#endif
        if (fast == 0 && w->bits == 4) kr_hex_encode_plain(in, len, to);
        if (fast == 0 && w->bits == 6) kr_base64_encode_plain(in, len, to, url);
        if (memcmp(to, want, n) == 0) continue;
        fprintf(stderr, "FAILED: writing %zu bytes as %s, %s\n", len, w->name, fast == 1 ? "with SIMD" : "without SIMD");
        exit(1);
    }
}

static void read_both(const Writing* w, const uint8_t* in, size_t letters, uint8_t* end) {
    uint8_t want[600];
    bool right = simple_read(w, in, letters, want);
    bool url = w == &WRITINGS[2];
    size_t len = letters * w->bits / 8;
    uint8_t* to = end - len;
    for (int fast = 0; fast < 2; fast++) {
        bool found = false;
        memset(to, 0, len);
#if defined(KR_UTF8_FAST)
        if (fast == 1) {
            if (!kr_utf8_can()) return;
            found = w->bits == 4 ? kr_hex_decode_fast(in, len, to) : kr_base64_decode_fast(in, letters, to, url);
        }
#else
        if (fast == 1) return;
#endif
        if (fast == 0) found = w->bits == 4 ? kr_hex_decode_plain(in, len, to) : kr_base64_decode_plain(in, letters, to, url);
        if (found == right && (!right || memcmp(to, want, len) == 0)) continue;
        fprintf(stderr, "FAILED: reading %zu letters of %s, %s, right: %d, and it says %d:", letters, w->name,
                fast == 1 ? "with SIMD" : "without SIMD", right, found);
        for (size_t i = 0; i < letters; i++) fprintf(stderr, " %02X", in[i]);
        fprintf(stderr, "\n");
        exit(1);
    }
}

static void bytes(void) {
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    uint8_t* in = page_with_edges(page);
    uint8_t* out_end = page_with_edges(page) + page;
    uint32_t random = 1;
    for (size_t kind = 0; kind < sizeof(WRITINGS) / sizeof(*WRITINGS); kind++) {
        const Writing* w = &WRITINGS[kind];
        for (size_t len = 1; len <= 210; len++) {
            for (size_t at_end = 0; at_end < 2; at_end++) {
                uint8_t* p = at_end == 1 ? in + page - len : in;
                for (int round = 0; round < 10; round++) {
                    for (size_t i = 0; i < len; i++) p[i] = (uint8_t)((random = random * 1664525u + 1013904223u) >> 24);
                    write_both(w, p, len, out_end);
                }
            }
            /* A right text, and then other bytes at each place. */
            uint8_t text[600];
            size_t letters = simple_write(w, in + page - len, len, text);
            for (size_t at_end = 0; at_end < 2; at_end++) {
                uint8_t* p = at_end == 1 ? in + page - letters : in;
                memcpy(p, text, letters);
                read_both(w, p, letters, out_end);
                if (letters > 48 && len % 11u != 0) continue;
                for (size_t i = 0; i < letters; i++) {
                    unsigned step = letters <= 32 ? 1u : 13u;
                    for (unsigned byte = (unsigned)(i % step); byte < 256; byte += step) {
                        p[i] = (uint8_t)byte;
                        read_both(w, p, letters, out_end);
                    }
                    p[i] = text[i];
                }
            }
        }
    }
    munmap(in - page, 3 * page);
    munmap(out_end - 2 * page, 3 * page);
}

/* How much room a text has after it took over a list with `len` bytes and room for `cap`. */
static size_t room_after(size_t len, size_t cap) {
    KrStr s = {(uint8_t*)kr_xmalloc(cap), len, cap};
    for (size_t i = 0; i < len; i++) s.ptr[i] = (uint8_t)('a' + i % 26u);
    s = kr_str_fit(s);
    CHECK(s.len == len && s.cap >= len, "the text is as long as before");
    for (size_t i = 0; i < len; i++) CHECK(s.ptr[i] == 'a' + i % 26u, "the text is the same");
    size_t cap_now = s.cap;
    kr_text_add(&s, lit(" and more"));
    CHECK(s.len == len + 9 && memcmp(s.ptr + len, " and more", 9) == 0, "the text can grow");
    kr_str_drop(&s);
    return cap_now;
}

static void room(void) {
    CHECK(room_after(20, 1000) == 20, "a short text keeps nothing of a large block");
    CHECK(room_after(400, 1000) == 400, "more room than text goes away");
    CHECK(room_after(500, 1000) == 1000, "as much room as text can stay");
    CHECK(room_after(600, 1024) == 1024, "a list that grew by itself stays as it is");
    CHECK(room_after(300, 512) == 300, "a small block gets smaller");
    CHECK(room_after(3073, 4096) == 4096, "less than 1 KB can stay");
    CHECK(room_after(3072, 4096) == 3072, "1 KB goes away");
    CHECK(room_after(0, 1000) == 0, "nothing keeps nothing");
    for (size_t len = 1; len < 5000; len += len < 40 ? 1 : 97) {
        for (size_t more = 0; more < 5000; more += more < 40 ? 1 : 89) {
            size_t left = room_after(len, len + more) - len;
            CHECK(left == 0 || (left == more && left < 1024 && left <= len), "only little room stays");
        }
    }
}

static size_t simple_next(const uint8_t* p, size_t start, size_t len, const bool* wanted) {
    while (start < len && !wanted[p[start]]) start++;
    return start;
}

static void next(void) {
    /* As in `utf8`: a look before or behind the text stops the test. */
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    uint8_t* memory = (uint8_t*)mmap(NULL, 3 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    CHECK(memory != MAP_FAILED, "memory for the texts");
    CHECK(mprotect(memory, page, PROT_NONE) == 0 && mprotect(memory + 2 * page, page, PROT_NONE) == 0, "pages that nobody can read");
    static const char* const sets[] = {"&<>\"'", ",\"\n\r", "{", "\x7F", "\x01\x12#4EVgx\tz+<-~/"};
    for (size_t set = 0; set < 2 * sizeof(sets) / sizeof(*sets); set++) {
        const char* bytes = sets[set / 2];
        bool wanted[256] = {false};
        uint8_t table[16] = {255};
        if (set % 2 == 1) wanted[0] = true, table[0] = 0;
        for (size_t i = 0; bytes[i] != 0; i++) {
            uint8_t b = (uint8_t)bytes[i];
            CHECK((b & 15u) != 0 && table[b & 15u] == 0, "no two with the same lower half");
            wanted[b] = true;
            table[b & 15u] = b;
        }
        uint8_t plain[256]; /* all the others, also those that differ from a wanted one in one bit */
        size_t others = 0;
        for (size_t b = 0; b < 256; b++) {
            if (!wanted[b]) plain[others++] = (uint8_t)b;
        }
        for (size_t len = 0; len <= 210; len++) {
            for (size_t side = 0; side < 2; side++) { /* at the start and at the end of what can be read */
                uint8_t* p = side == 0 ? memory + page : memory + 2 * page - len;
                for (size_t i = 0; i < len; i++) p[i] = plain[(i * 7u + len) % others];
                for (size_t at = 0; at <= len; at++) {
                    uint8_t old = at < len ? p[at] : 0;
                    if (at < len) p[at] = (uint8_t)bytes[at % strlen(bytes)];
                    if (at < len && set % 2 == 1 && at % 3u == 0) p[at] = 0;
                    KrStrView s = {p, len};
                    for (size_t start = 0; start <= len; start += start < 70 || start + 20 > len ? 1 : 13) {
                        size_t want = simple_next(p, start, len, wanted);
                        CHECK(kr_text_next_of(s, start, table) == want, "the first one from there on");
                        CHECK(kr_text_next_of_simple(s, start, table) == want, "the way for old processors");
                    }
                    if (at < len) p[at] = old;
                }
            }
        }
        /* Many of them, so that one stands before the start and others behind the first. */
        for (size_t len = 1; len <= 210; len++) {
            uint8_t* p = memory + 2 * page - len;
            for (size_t i = 0; i < len; i++) p[i] = (i * i + len) % 5u == 0 ? (uint8_t)bytes[i % strlen(bytes)] : plain[(i * 11u) % others];
            KrStrView s = {p, len};
            for (size_t start = 0; start <= len; start++) {
                CHECK(kr_text_next_of(s, start, table) == simple_next(p, start, len, wanted), "the first one of many");
            }
        }
    }
    munmap(memory, 3 * page);
}

/* What `kr_text_add_html` has to give, one byte at a time. */
static size_t simple_html(uint8_t* out, const uint8_t* p, size_t len) {
    size_t n = 0;
    for (size_t i = 0; i < len; i++) {
        const char* now = p[i] == '&' ? "&amp;" : p[i] == '<' ? "&lt;" : p[i] == '>' ? "&gt;" : p[i] == '"' ? "&quot;" : p[i] == '\'' ? "&#39;" : p[i] == 0 ? "\xEF\xBF\xBD" : NULL;
        if (now == NULL) {
            out[n++] = p[i];
        } else {
            memcpy(out + n, now, strlen(now));
            n += strlen(now);
        }
    }
    return n;
}

static void html_by(const uint8_t* p, size_t len, size_t before, size_t room, bool old) {
    static uint8_t want[6 * 4000 + 32];
    KrStr b = {NULL, 0, 0};
    if (before + room > 0) kr_text_reserve(&b, before + room);
    for (size_t i = 0; i < before; i++) b.ptr[i] = want[i] = (uint8_t)('a' + i % 26u);
    b.len = before;
    size_t n = before + simple_html(want + before, p, len);
    if (old) kr_text_change_simple(&b, (KrStrView){p, len}, kr_text_not_in_html, kr_text_in_html);
    else kr_text_add_html(&b, (KrStrView){p, len});
    CHECK(b.len == n && b.len <= b.cap, "as long as it has to be");
    CHECK(n == 0 || memcmp(b.ptr, want, n) == 0, "the text for HTML, behind what was there");
    kr_str_drop(&b);
}

static void doubled(const uint8_t* p, size_t len) {
    static uint8_t want[2 * 4000];
    size_t n = 0;
    for (size_t i = 0; i < len; i++) {
        want[n++] = p[i];
        if (p[i] == '"') want[n++] = '"';
    }
    KrStr b = {NULL, 0, 0};
    kr_text_add_doubled(&b, (KrStrView){p, len});
    CHECK(b.len == n && (n == 0 || memcmp(b.ptr, want, n) == 0), "each quote twice, and nothing else");
    kr_str_drop(&b);
}

static void html_of(const uint8_t* p, size_t len, size_t before, size_t room) {
    html_by(p, len, before, room, false);
    html_by(p, len, before, room, true); /* the way for old processors */
    doubled(p, len);
}

static void html(void) {
    /* As in `next`: a look before or behind the text stops the test. The address checker finds what is written behind the room. */
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    uint8_t* memory = (uint8_t*)mmap(NULL, 3 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    CHECK(memory != MAP_FAILED, "memory for the texts");
    CHECK(mprotect(memory, page, PROT_NONE) == 0 && mprotect(memory + 2 * page, page, PROT_NONE) == 0, "pages that nobody can read");
    static const uint8_t bytes[6] = {'&', '<', '>', '"', '\'', 0};
    for (size_t len = 0; len <= 210; len++) {
        for (size_t side = 0; side < 2; side++) {
            uint8_t* p = side == 0 ? memory + page : memory + 2 * page - len;
            /* One at each place, and one that directly follows it. All other bytes come up too, but none of the six. */
            for (size_t at = 0; at <= len; at++) {
                for (size_t i = 0; i < len; i++) {
                    p[i] = (uint8_t)(i * 7u + len + at);
                    if (memchr(bytes, p[i], 6) != NULL) p[i] = 'x';
                }
                if (at < len) p[at] = bytes[at % 6u];
                if (at + 1u < len && at % 2u == 0) p[at + 1u] = bytes[(at / 2u) % 6u];
                html_of(p, len, at % 3u * 9u, at % 40u);
            }
            /* From none to all of them. */
            for (uint32_t often = 0; often <= 16; often++) {
                for (size_t i = 0; i < len; i++) p[i] = next_number() % 16u < often ? bytes[next_number() % 6u] : (uint8_t)('g' + i % 20u);
                html_of(p, len, often, len);
            }
        }
    }
    /* Long ones, with a quiet part between two that have many. */
    for (size_t i = 0; i < 3000; i++) {
        size_t len = 300u + next_number() % 400u;
        size_t from = next_number() % len;
        size_t to = from + next_number() % 300u;
        uint8_t* p = memory + 2 * page - len;
        for (size_t k = 0; k < len; k++) p[k] = (k < from || k >= to) && next_number() % 3u == 0 ? bytes[next_number() % 6u] : (uint8_t)('g' + k % 20u);
        html_of(p, len, i % 7u, i % 900u);
    }
    /* One or two of the longest ones in every 64 bytes. With two, a long text gets longer than the room at the start. */
    for (size_t len = 700; len <= 4000; len += 97) {
        uint8_t* p = memory + 2 * page - len;
        for (size_t often = 1; often <= 2; often++) {
            for (size_t k = 0; k < len; k++) p[k] = k % (64u / often) == len % 32u ? '"' : (uint8_t)('g' + k % 20u);
            html_of(p, len, 0, 0);
        }
    }
    munmap(memory, 3 * page);
}

static void add(void) {
    /* The piece ends or starts where the memory ends that the program can read, and so does the place for it. */
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    uint8_t* memory = (uint8_t*)mmap(NULL, 5 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    CHECK(memory != MAP_FAILED, "memory for the texts");
    for (size_t i = 0; i < 5; i += 2) CHECK(mprotect(memory + i * page, page, PROT_NONE) == 0, "pages that nobody can read");
    for (size_t len = 0; len <= 100; len++) {
        for (int side = 0; side < 4; side++) {
            uint8_t* from = side % 2 == 0 ? memory + page : memory + 2 * page - len;
            uint8_t* to = side < 2 ? memory + 3 * page : memory + 4 * page - len;
            for (size_t i = 0; i < len; i++) from[i] = (uint8_t)(i * 37u + len);
            memset(memory + 3 * page, 0xAA, page);
            CHECK(kr_text_write(to, (KrStrView){from, len}) == to + len, "the place after it");
            CHECK(memcmp(to, from, len) == 0, "each byte");
            for (uint8_t* p = memory + 3 * page; p < memory + 4 * page; p++) CHECK((p >= to && p < to + len) || *p == 0xAA, "nothing else");
        }
    }
    munmap(memory, 5 * page);
    /* One after the other, so that the room grows at every length. */
    char want[4096];
    for (size_t first = 0; first <= 40; first++) {
        KrStr all = {NULL, 0, 0};
        size_t n = 0;
        kr_text_add(&all, (KrStrView){NULL, 0});
        CHECK(all.ptr == NULL && all.cap == 0, "nothing needs no memory");
        for (size_t i = 0; i < 60; i++) {
            char piece[40];
            size_t len = (first + i * 7u) % 41u;
            for (size_t k = 0; k < len; k++) want[n + k] = piece[k] = (char)('a' + (i + k) % 26u);
            kr_text_add(&all, (KrStrView){(const uint8_t*)piece, len});
            kr_text_add(&all, (KrStrView){NULL, 0});
            n += len;
            CHECK(all.len == n && all.len <= all.cap && (n == 0 || memcmp(all.ptr, want, n) == 0), "all of them");
        }
        kr_str_drop(&all);
    }
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "cases") == 0) cases();
    else if (strcmp(mode, "threads") == 0) threads();
    else if (strcmp(mode, "huge") == 0 && argc > 2) huge(argv[2]);
    else if (strcmp(mode, "sha256") == 0) sha256();
    else if (strcmp(mode, "utf8") == 0) utf8();
    else if (strcmp(mode, "next") == 0) next();
    else if (strcmp(mode, "html") == 0) html();
    else if (strcmp(mode, "add") == 0) add();
    else if (strcmp(mode, "bytes") == 0) bytes();
    else if (strcmp(mode, "room") == 0) room();
    else if (strcmp(mode, "locale") == 0) locale();
    else if (strcmp(mode, "speed") == 0) speed();
    else {
        fprintf(stderr, "usage: text_test cases|threads|huge hex|huge base64|huge add|sha256|utf8|bytes|next|html|add|room|locale|speed\n");
        return 2;
    }
    return 0;
}
