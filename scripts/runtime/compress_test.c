/* Checks src/runtime/compress.h. Each mode needs an empty folder to work in.
 *
 *   compress_test there_and_back   every format, every level, many sizes
 *   compress_test most             the most that may come out, and several parts
 *   compress_test broken           data that is cut, changed or random
 *   compress_test others           data from and for other programs
 *   compress_test tasks            many tasks and threads at the same time
 */
#define KR_TASKS 1
#include "kraken_rt.h"
#include "text.h"
#include "sys.h"
#include "clock.h"
#include "sync.h"
#include "compress.h"

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

/* Bytes in the code as a Kraken text. */
#define S(text) kr_strview_lit(text, sizeof(text) - 1u)

#define FORMATS 3
static const KrPacked formats[FORMATS] = {KR_PACKED_GZIP, KR_PACKED_ZLIB, KR_PACKED_DEFLATE};

static bool same(KrStrView a, KrStrView b) {
    return a.len == b.len && (a.len == 0 || memcmp(a.ptr, b.ptr, a.len) == 0);
}

static uint64_t next_random(uint64_t* state) {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    return *state;
}

/* ---- What to pack ---- */

enum { ZEROS, RANDOM, WORDS, FAR, KINDS };

static KrStr sample(int kind, size_t len) {
    static const char* const words[] = {"the ", "kraken ", "<div class=\"", "\">", "sea", "\n", "0", "1.5, "};
    KrStr s = {NULL, 0, 0};
    uint64_t state = 88172645463325252u + (uint64_t)kind;
    while (s.len < len) {
        uint64_t r = next_random(&state);
        KrStrView add = {(const uint8_t*)&r, sizeof(r)};
        if (kind == ZEROS) add = S("\0\0\0\0\0\0\0\0");
        if (kind == WORDS) add = kr_strview_lit(words[r % 8], strlen(words[r % 8]));
        /* The same bytes again, almost as far back as the format can look. */
        uint8_t back[8];
        if (kind == FAR && s.len > 32760) {
            memcpy(back, s.ptr + s.len - 32760, 8);
            add.ptr = back;
        }
        kr_text_add(&s, add);
    }
    s.len = len;
    return s;
}

/* A copy without a spare byte after it, so that a checker sees when somebody reads too far. */
static KrStrView exact(KrStrView s) {
    uint8_t* copy = (uint8_t*)malloc(s.len > 0 ? s.len : 1);
    CHECK(copy != NULL, "memory");
    if (s.len > 0) memcpy(copy, s.ptr, s.len);
    return (KrStrView){copy, s.len};
}

static KrStr pack(KrPacked as, int level, KrStrView data) {
    KrStr to = {NULL, 0, 0};
    CHECK(kr_pack(as, level, data, &to) == 0, "pack");
    return to;
}

/* Unpacks to the end of another text, and compares. After an error the text has to be as before. */
static void unpacks(KrPacked as, KrStrView packed, size_t most, int wanted_err, KrStrView wanted, int line) {
    for (int round = 0; round < 3; round++) {
        KrStr to = {NULL, 0, 0};
        if (round > 0) kr_text_add(&to, S("before"));
        if (round > 1) kr_text_reserve(&to, wanted.len + 1000);
        size_t before = to.len;
        int err = kr_unpack(as, packed, most, &to);
        KrStrView got = {to.ptr + before, to.len - before};
        if (to.ptr == NULL) got.ptr = NULL;
        bool ok = err == wanted_err && same(got, err == 0 ? wanted : S(""));
        if (!ok || (before > 0 && !same((KrStrView){to.ptr, before}, S("before")))) {
            fprintf(stderr, "FAILED: format %d, round %d: %d and %zu bytes (line %d)\n", (int)as, round, err,
                    got.len, line);
            exit(1);
        }
        kr_str_drop(&to);
    }
}

#define UNPACKS(as, packed, most, wanted) unpacks(as, packed, most, 0, wanted, __LINE__)
#define REFUSES(as, packed, most, err) unpacks(as, packed, most, err, S(""), __LINE__)

/* ---- There and back ---- */

static void there_and_back(void) {
    static const size_t sizes[] = {0, 1, 2, 3, 50, 1000, 32768, 70000, 300000};
    for (int kind = 0; kind < KINDS; kind++) {
        for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++) {
            size_t len = sizes[i];
            KrStr s = sample(kind, len);
            KrStrView data = exact(kr_str_as_view(&s));
            for (int level = 0; level <= 12; level++) {
                for (int f = 0; f < FORMATS; f++) {
                    if (len > 1000 && level % FORMATS != f) continue;
                    KrStr to = {NULL, 0, 0};
                    kr_text_add(&to, S("before"));
                    CHECK(kr_pack(formats[f], level, data, &to) == 0, "pack");
                    CHECK(same((KrStrView){to.ptr, 6}, S("before")), "the text before it");
                    KrStrView packed = exact((KrStrView){to.ptr + 6, to.len - 6});
                    if (kind != RANDOM && len >= 1000 && level > 0 && (kind != FAR || len > 70000)) {
                        CHECK(packed.len < len * 4 / 5, "it becomes smaller");
                    }
                    CHECK(packed.len <= len + len / 1000 + 64, "it never becomes much larger");
                    UNPACKS(formats[f], packed, len, data);
                    UNPACKS(formats[f], packed, SIZE_MAX, data);
                    if (len > 0) REFUSES(formats[f], packed, len - 1, KR_ERR_TOO_LARGE);
                    free((void*)(uintptr_t)packed.ptr);
                    kr_str_drop(&to);
                }
            }
            free((void*)(uintptr_t)data.ptr);
            kr_str_drop(&s);
        }
    }

    /* Levels that do not exist. */
    static const int wrong[] = {-1, 13, 100, INT_MIN, INT_MAX};
    for (size_t i = 0; i < sizeof(wrong) / sizeof(wrong[0]); i++) {
        for (int f = 0; f < FORMATS; f++) {
            KrStr to = {NULL, 0, 0};
            CHECK(kr_pack(formats[f], wrong[i], S("text"), &to) == EINVAL, "no such level");
            CHECK(to.ptr == NULL && to.len == 0, "nothing was added");
        }
    }

    KrStr text = kr_pack_err_text(KR_ERR_PACKED_BROKEN);
    CHECK(same(kr_str_as_view(&text), S("The packed data is damaged")), "the text of the error");
    kr_str_drop(&text);
    text = kr_pack_err_text(KR_ERR_TOO_LARGE);
    CHECK(same(kr_str_as_view(&text), S("Larger than allowed")), "the text of another error");
    kr_str_drop(&text);
    CHECK(kr_pack_err_kind(KR_ERR_TOO_LARGE) == KR_KIND_TOO_LARGE, "its kind");
    CHECK(kr_pack_err_kind(KR_ERR_PACKED_BROKEN) == KR_KIND_OTHER, "no special kind");
}

/* ---- The most that may come out ---- */

static void most(void) {
    for (int f = 0; f < FORMATS; f++) {
        /* Nothing at all is not packed data. Packed nothing is. */
        REFUSES(formats[f], S(""), 0, KR_ERR_PACKED_BROKEN);
        REFUSES(formats[f], ((KrStrView){NULL, 0}), 0, KR_ERR_PACKED_BROKEN);
        REFUSES(formats[f], ((KrStrView){NULL, 0}), SIZE_MAX, KR_ERR_PACKED_BROKEN);
        KrStr none = pack(formats[f], 6, (KrStrView){NULL, 0});
        UNPACKS(formats[f], kr_str_as_view(&none), 0, S(""));
        UNPACKS(formats[f], kr_str_as_view(&none), SIZE_MAX, S(""));
        KrStr one = pack(formats[f], 6, S("x"));
        REFUSES(formats[f], kr_str_as_view(&one), 0, KR_ERR_TOO_LARGE);
        UNPACKS(formats[f], kr_str_as_view(&one), 1, S("x"));

        /* 30 MB from 30 KB: it stops early, and does not take more memory than allowed. */
        KrStr zeros = sample(ZEROS, 30000000);
        KrStr small = pack(formats[f], 9, kr_str_as_view(&zeros));
        CHECK(small.len < 40000, "zeros become very small");
        KrStr to = {NULL, 0, 0};
        CHECK(kr_unpack(formats[f], kr_str_as_view(&small), 100000, &to) == KR_ERR_TOO_LARGE, "too much");
        CHECK(to.len == 0 && to.cap <= 100000, "only as much memory as allowed");
        CHECK(kr_unpack(formats[f], kr_str_as_view(&small), 30000000, &to) == 0, "just enough");
        CHECK(same(kr_str_as_view(&to), kr_str_as_view(&zeros)), "all zeros");
        kr_str_drop(&to);
        kr_str_drop(&small);
        kr_str_drop(&zeros);
        kr_str_drop(&one);
        kr_str_drop(&none);
    }

    /* Several parts. Each of them is small enough, but all of them count. */
    KrStr parts = pack(KR_PACKED_GZIP, 6, S("hello"));
    size_t first = parts.len;
    CHECK(kr_pack(KR_PACKED_GZIP, 1, S(""), &parts) == 0, "an empty part");
    CHECK(kr_pack(KR_PACKED_GZIP, 9, S(" world"), &parts) == 0, "a third part");
    size_t third = parts.len;
    CHECK(kr_pack(KR_PACKED_GZIP, 9, S(""), &parts) == 0, "an empty part at the end");
    KrStrView all = exact(kr_str_as_view(&parts));
    UNPACKS(KR_PACKED_GZIP, all, 11, S("hello world"));
    UNPACKS(KR_PACKED_GZIP, all, 12, S("hello world"));
    UNPACKS(KR_PACKED_GZIP, all, SIZE_MAX, S("hello world"));
    UNPACKS(KR_PACKED_GZIP, all, SIZE_MAX - 3, S("hello world"));
    for (size_t n = 0; n < 11; n++) REFUSES(KR_PACKED_GZIP, all, n, KR_ERR_TOO_LARGE);
    UNPACKS(KR_PACKED_GZIP, ((KrStrView){all.ptr, first}), 5, S("hello"));
    UNPACKS(KR_PACKED_GZIP, ((KrStrView){all.ptr, third}), 11, S("hello world"));

    /* Anything else after the end. */
    static const char* const after[] = {"\0", "x", "\x1f", "\x1f\x8b", "\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"};
    static const size_t after_len[] = {1, 1, 1, 2, 20};
    for (int f = 0; f < FORMATS; f++) {
        for (int i = 0; i < 5; i++) {
            KrStr s = pack(formats[f], 6, S("hello"));
            kr_text_add(&s, kr_strview_lit(after[i], after_len[i]));
            REFUSES(formats[f], kr_str_as_view(&s), 1000, KR_ERR_PACKED_BROKEN);
            kr_str_drop(&s);
        }
        if (formats[f] == KR_PACKED_GZIP) continue;
        KrStr s = pack(formats[f], 6, S("hello"));
        CHECK(kr_pack(formats[f], 6, S("hello"), &s) == 0, "once more");
        REFUSES(formats[f], kr_str_as_view(&s), 1000, KR_ERR_PACKED_BROKEN);
        kr_str_drop(&s);
    }

    /* 4 GB, says the end. That is a lie, and must not cost that much memory. */
    KrStr lie = pack(KR_PACKED_GZIP, 6, S("hello"));
    memset(lie.ptr + lie.len - 4, 0xff, 4);
    KrStr to = {NULL, 0, 0};
    CHECK(kr_unpack(KR_PACKED_GZIP, kr_str_as_view(&lie), SIZE_MAX, &to) == KR_ERR_PACKED_BROKEN, "a lie");
    CHECK(to.len == 0 && to.cap <= lie.len * 1032, "not 4 GB");
    kr_str_drop(&to);
    kr_str_drop(&lie);
    kr_str_drop(&parts);

    /* 20,000 small parts take about as long as one large part. */
    KrStr many = {NULL, 0, 0};
    KrStr part = pack(KR_PACKED_GZIP, 6, S("0123456789"));
    for (int i = 0; i < 20000; i++) kr_text_add(&many, kr_str_as_view(&part));
    CHECK(kr_unpack(KR_PACKED_GZIP, kr_str_as_view(&many), 200000, &to) == 0, "many parts");
    CHECK(to.len == 200000 && memcmp(to.ptr + 199990, "0123456789", 10) == 0, "all of them");
    to.len = 3;
    CHECK(kr_unpack(KR_PACKED_GZIP, kr_str_as_view(&many), 199999, &to) == KR_ERR_TOO_LARGE, "1 byte less");
    CHECK(same(kr_str_as_view(&to), S("012")), "as before");
    kr_str_drop(&to);
    kr_str_drop(&part);
    kr_str_drop(&many);
    free((void*)(uintptr_t)all.ptr);
}

/* ---- Damaged data ---- */

static void broken(void) {
    uint64_t state = 1234567;
    KrStr s = sample(WORDS, 3000);
    KrStrView data = kr_str_as_view(&s);
    for (int f = 0; f < FORMATS; f++) {
        bool checked = formats[f] != KR_PACKED_DEFLATE;
        KrStr packed = pack(formats[f], 6, data);
        for (size_t len = 0; len < packed.len; len++) {
            KrStrView cut = exact((KrStrView){packed.ptr, len});
            KrStr to = {NULL, 0, 0};
            int err = kr_unpack(formats[f], cut, data.len, &to);
            CHECK(err == KR_ERR_PACKED_BROKEN || err == KR_ERR_TOO_LARGE, "a part is missing");
            CHECK(to.len == 0, "nothing was added");
            kr_str_drop(&to);
            free((void*)(uintptr_t)cut.ptr);
        }
        for (size_t at = 0; at < packed.len; at++) {
            for (int round = 0; round < 3; round++) {
                KrStrView view = exact(kr_str_as_view(&packed));
                uint8_t* bytes = (uint8_t*)(uintptr_t)view.ptr;
                bytes[at] ^= (uint8_t)(round == 0 ? 1u : 1u + next_random(&state) % 255u);
                KrStr to = {NULL, 0, 0};
                int err = kr_unpack(formats[f], view, data.len + 100, &to);
                CHECK(to.len <= data.len + 100, "never more than allowed");
                CHECK(err == 0 || to.len == 0, "nothing was added");
                /* With gzip, nobody checks the time, a hint, and the name of the system. */
                bool free_byte = formats[f] == KR_PACKED_GZIP && at >= 4 && at < 10;
                if (free_byte) CHECK(err == 0, "this byte does not matter");
                if (checked && err == 0) CHECK(same(kr_str_as_view(&to), data), "a mistake that nobody saw");
                if (checked && at >= 10) CHECK(err != 0, "the check sees it");
                kr_str_drop(&to);
                free(bytes);
            }
        }
        kr_str_drop(&packed);

        for (int i = 0; i < 3000; i++) {
            uint8_t bytes[64];
            for (size_t k = 0; k < sizeof(bytes); k++) bytes[k] = (uint8_t)(next_random(&state) >> 20);
            if (i % 2 == 0) memcpy(bytes, "\x1f\x8b\x08", 3);
            KrStrView view = exact((KrStrView){bytes, next_random(&state) % (sizeof(bytes) + 1)});
            KrStr to = {NULL, 0, 0};
            int err = kr_unpack(formats[f], view, 5000, &to);
            CHECK(err == 0 ? to.len <= 5000 : to.len == 0, "random bytes");
            CHECK(err == 0 || err == KR_ERR_PACKED_BROKEN || err == KR_ERR_TOO_LARGE, "one of these errors");
            kr_str_drop(&to);
            free((void*)(uintptr_t)view.ptr);
        }
    }
    kr_str_drop(&s);
}

/* ---- Other programs ---- */

static KrStr read_file(const char* path) {
    KrStr s = {NULL, 0, 0};
    FILE* f = fopen(path, "rb");
    CHECK(f != NULL, "open a file");
    for (;;) {
        kr_text_reserve(&s, 65536);
        size_t n = fread(s.ptr + s.len, 1, 65536, f);
        if (n == 0) break;
        s.len += n;
    }
    fclose(f);
    return s;
}

static void write_file(const char* path, KrStrView s) {
    FILE* f = fopen(path, "wb");
    CHECK(f != NULL && fwrite(s.ptr, 1, s.len, f) == s.len && fclose(f) == 0, "write a file");
}

static void others(void) {
    /* The packed bytes are from Python's zlib. The first one has every extra field that gzip knows. */
    UNPACKS(KR_PACKED_GZIP,
            S("\x1f\x8b\x08\x1f\x01\x02\x03\x04\x00\x03\x05\x00"
              "extra"
              "name.txt\0"
              "a comment\0"
              "HC"
              "\xcb\x48\xcd\xc9\xc9\x07\x00\x86\xa6\x10\x36\x05\x00\x00\x00"),
            5, S("hello"));
    UNPACKS(KR_PACKED_ZLIB, S("\x78\x9c\xcb\x48\xcd\xc9\xc9\x07\x00\x06\x2c\x02\x15"), 5, S("hello"));
    UNPACKS(KR_PACKED_DEFLATE, S("\xcb\x48\xcd\xc9\xc9\x07\x00"), 5, S("hello"));
    /* A wrong format. */
    REFUSES(KR_PACKED_GZIP, S("\x78\x9c\xcb\x48\xcd\xc9\xc9\x07\x00\x06\x2c\x02\x15"), 5, KR_ERR_PACKED_BROKEN);
    REFUSES(KR_PACKED_ZLIB, S("\xcb\x48\xcd\xc9\xc9\x07\x00"), 5, KR_ERR_PACKED_BROKEN);

    for (int kind = 0; kind < KINDS; kind++) {
        KrStr s = sample(kind, 200000);
        KrStrView data = kr_str_as_view(&s);
        KrStr parts = {NULL, 0, 0};
        CHECK(kr_pack(KR_PACKED_GZIP, 6, (KrStrView){s.ptr, 150000}, &parts) == 0, "a part");
        CHECK(kr_pack(KR_PACKED_GZIP, 1, (KrStrView){s.ptr + 150000, 50000}, &parts) == 0, "another part");
        write_file("ours.gz", kr_str_as_view(&parts));
        write_file("plain", data);
        CHECK(system("gzip -t ours.gz && gzip -dc ours.gz | cmp - plain") == 0, "gzip reads ours");
        CHECK(system("gzip -c plain > theirs.gz && gzip -9c plain >> theirs.gz") == 0, "gzip");
        KrStr theirs = read_file("theirs.gz");
        KrStr to = {NULL, 0, 0};
        CHECK(kr_unpack(KR_PACKED_GZIP, kr_str_as_view(&theirs), 400000, &to) == 0, "we read theirs");
        CHECK(to.len == 400000 && same((KrStrView){to.ptr, 200000}, data), "the first part");
        CHECK(same((KrStrView){to.ptr + 200000, 200000}, data), "the second part");
        kr_str_drop(&to);
        kr_str_drop(&theirs);
        kr_str_drop(&parts);

        /* The other two formats have the same bytes inside. */
        KrStr gzip = pack(KR_PACKED_GZIP, 6, data);
        KrStr zlib = pack(KR_PACKED_ZLIB, 6, data);
        KrStr deflate = pack(KR_PACKED_DEFLATE, 6, data);
        CHECK(same((KrStrView){gzip.ptr + 10, gzip.len - 18}, kr_str_as_view(&deflate)), "deflate in gzip");
        CHECK(same((KrStrView){zlib.ptr + 2, zlib.len - 6}, kr_str_as_view(&deflate)), "deflate in zlib");
        uint32_t a = 1;
        uint32_t b = 0;
        for (size_t i = 0; i < data.len; i++) {
            a = (a + data.ptr[i]) % 65521u;
            b = (b + a) % 65521u;
        }
        const uint8_t sum[4] = {(uint8_t)(b >> 8), (uint8_t)b, (uint8_t)(a >> 8), (uint8_t)a};
        CHECK(memcmp(zlib.ptr + zlib.len - 4, sum, 4) == 0, "the check at the end of zlib");
        CHECK(zlib.ptr[0] == 0x78 && (zlib.ptr[0] * 256 + zlib.ptr[1]) % 31 == 0, "the start of zlib");
        kr_str_drop(&gzip);
        kr_str_drop(&zlib);
        kr_str_drop(&deflate);
        kr_str_drop(&s);
    }
}

/* ---- Many at the same time ---- */

#define JOBS 200
static atomic_int jobs_done;

typedef struct Job {
    int number;
} Job;

static void job(void* args) {
    int n = ((Job*)args)->number;
    static const int levels[] = {1, 6, 6, 6, 9, 12};
    for (int i = 0; i < 5; i++) {
        KrStr s = sample((n + i) % KINDS, (size_t)(n * 97 + i * 1000));
        KrPacked as = formats[(n + i) % FORMATS];
        KrStr packed = pack(as, levels[(n * 7 + i) % 6], kr_str_as_view(&s));
        KrStr to = {NULL, 0, 0};
        CHECK(kr_unpack(as, kr_str_as_view(&packed), s.len, &to) == 0, "unpack in a task");
        CHECK(same(kr_str_as_view(&to), kr_str_as_view(&s)), "the same in a task");
        kr_str_drop(&to);
        kr_str_drop(&packed);
        kr_str_drop(&s);
    }
    atomic_fetch_add(&jobs_done, 1);
}

/* The levels of the ones that stay for later, such as 906. 99 is none. */
static int kept(void) {
    int levels = 0;
    for (size_t i = 0; i < KR_PACKERS_KEPT; i++) {
        struct libdeflate_compressor* c = kr_packers[i];
        levels = levels * 100 + (c != NULL ? (int)libdeflate_get_compression_level(c) : 99);
    }
    return levels;
}

static void packs_at(int level) {
    KrStr s = pack(KR_PACKED_GZIP, level, S("hello"));
    UNPACKS(KR_PACKED_GZIP, kr_str_as_view(&s), 5, S("hello"));
    kr_str_drop(&s);
}

static void tasks(void) {
    /* The first call finds out what the processor can do. Here many come first at the same time. */
    CHECK(kept() == 9999, "none at the start");
    for (int i = 0; i < JOBS; i++) {
        Job j = {i};
        if (i % 20 == 0) kr_spawn_os(job, &j, sizeof(j));
        else kr_spawn(job, &j, sizeof(j));
    }
    CHECK(kr_tasks_wait(100000), "every task ends");
    CHECK(atomic_load(&jobs_done) == JOBS, "every task ran");

    packs_at(1);
    packs_at(9);
    CHECK(kept() == 901, "the newest one is first");
    struct libdeflate_compressor* c = kr_packers[0];
    packs_at(9);
    CHECK(kept() == 901 && kr_packers[0] == c, "it is used again");
    packs_at(1);
    CHECK(kept() == 109 && kr_packers[1] == c, "the second one too");
    packs_at(6);
    CHECK(kept() == 601, "the oldest one goes");
    for (int level = 10; level <= 12; level++) packs_at(level);
    CHECK(kept() == 601, "the large ones do not stay");
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "there_and_back") == 0) {
        there_and_back();
    } else if (strcmp(mode, "most") == 0) {
        most();
    } else if (strcmp(mode, "broken") == 0) {
        broken();
    } else if (strcmp(mode, "others") == 0) {
        others();
    } else if (strcmp(mode, "tasks") == 0) {
        tasks();
    } else {
        fprintf(stderr, "unknown mode\n");
        return 2;
    }
    return 0;
}
