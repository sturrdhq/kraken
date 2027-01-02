/* Checks `json_equal.h` against a simple way to compare, with texts at every kind of place.
 *
 *   json_equal_test SEED ROUNDS
 *
 * The texts of Kraken are in blocks of its allocator. Here they are also in the program itself, in the middle of another text, at
 * odd addresses, and in the last bytes before a page that can't be read. Reading one byte too many there ends the program. */
#include "kraken_rt.h"

#include <sys/mman.h>
#include <unistd.h>

static bool equal_slowly(const void* left, const void* right);
static size_t slow_calls;
/* The arrays and objects that were compared, in both ways. */
static size_t looked_at;
#define KR_JSON_COUNT (looked_at++)
#define KR_JSON_SLOWLY(a, b) (slow_calls++, equal_slowly((a), (b)))
#include "json_equal.h"

static uint64_t seed;
static size_t below(size_t n) {
    seed = seed * 6364136223846793005u + 1442695040888963407u;
    return (size_t)((seed >> 33) % n);
}

static void fail(const char* what) {
    fprintf(stderr, "FAILED: %s\n", what);
    exit(1);
}

/* ---- The simple way ---- */

static bool same_bytes(const uint8_t* a, size_t a_len, const uint8_t* b, size_t b_len) {
    if (a_len != b_len) return false;
    for (size_t i = 0; i < a_len; i++) if (a[i] != b[i]) return false;
    return true;
}

static const KrJsonMember* last_of(const KrJsonValue* in, const KrJsonMember* name) {
    for (size_t i = in->len; i-- > 0;) {
        const KrJsonMember* one = &in->u.members[i];
        if (same_bytes(one->name, one->len, name->name, name->len)) return one;
    }
    return NULL;
}

static double number(uint64_t bits) {
    double value;
    memcpy(&value, &bits, 8);
    return value;
}

static bool equal_slowly(const void* left, const void* right) {
    const KrJsonValue* a = left;
    const KrJsonValue* b = right;
    if (a->kind != b->kind) return false;
    looked_at += a->kind >= KR_JSON_ARRAY;
    switch (a->kind) {
        case KR_JSON_NULL: return true;
        case KR_JSON_BOOL: return a->flag == b->flag;
        case KR_JSON_INT: return a->u.bits == b->u.bits;
        case KR_JSON_NUM: return number(a->u.bits) == number(b->u.bits);
        case KR_JSON_BIG:
        case KR_JSON_STR: return same_bytes(a->u.text, a->len, b->u.text, b->len);
        case KR_JSON_ARRAY:
            if (a->len != b->len) return false;
            for (size_t i = 0; i < a->len; i++) if (!equal_slowly(&a->u.items[i], &b->u.items[i])) return false;
            return true;
        default: break;
    }
    for (int k = 0; k < 2; k++) {
        const KrJsonValue* one = k == 0 ? a : b;
        const KrJsonValue* other = k == 0 ? b : a;
        for (size_t i = 0; i < one->len; i++) {
            const KrJsonMember* there = last_of(other, &one->u.members[i]);
            if (there == NULL) return false;
            if (k == 0 && !equal_slowly(&last_of(one, &one->u.members[i])->value, &there->value)) return false;
        }
    }
    return true;
}

/* ---- Texts ---- */

/* Each second page of `ends` can't be read. */
#define ENDS ((size_t)2048)
static uint8_t* ends;
static size_t used_ends, page;
static const char in_the_program[] = "0123456789abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz";

/* All memory of one round. */
static struct {
    void* at;
    size_t size;
} blocks[1 << 18];
static size_t used_blocks;

static void* kept(size_t bytes) {
    if (used_blocks == sizeof(blocks) / sizeof(blocks[0])) fail("too many blocks");
    void* at = kr_xmalloc(bytes);
    blocks[used_blocks].at = at;
    blocks[used_blocks++].size = bytes;
    return at;
}

/* Other factors for the hash. They come from the seed, so the same seed always does the same. */
static void next_factors(void) {
    uint64_t some[4] = {0};
    for (size_t i = 0; i < 12; i++) some[i / 3] = some[i / 3] << 22 | below((size_t)1 << 22);
    kr_hash_keys.int_mix = some[0] | 1u;
    kr_hash_keys.int_add = some[1];
    kr_hash_keys.sip[0] = some[2];
    kr_hash_keys.sip[1] = some[3];
}

static void next_round(void) {
    next_factors();
    while (used_blocks > 0) {
        used_blocks--;
        kr_free(blocks[used_blocks].at, blocks[used_blocks].size);
    }
    used_ends = 0;
}

/* The address behind the last byte that can be read. */
static uint8_t* next_end(void) { return ends + (used_ends++ * 2 + 1) * page; }

/* The same text at another kind of place. */
static const uint8_t* placed(const uint8_t* text, size_t n) {
    if (n == 0) return below(2) == 0 ? NULL : ends + page;
    size_t way = below(4);
    if (way == 0) {
        uint8_t* block = kept(n);
        memcpy(block, text, n);
        return block;
    }
    if (way == 1) {
        /* Inside of a longer text, and what is behind it is always something else. */
        size_t before = below(17);
        uint8_t* around = kept(before + n + 16);
        for (size_t i = 0; i < before + n + 16; i++) around[i] = (uint8_t)below(256);
        memcpy(around + before, text, n);
        return around + before;
    }
    if (way == 2 && n < 40) {
        /* A piece of a constant, if the text is one. */
        for (size_t i = 0; i + n < sizeof(in_the_program); i++) {
            if (memcmp(in_the_program + i, text, n) == 0) return (const uint8_t*)in_the_program + i;
        }
    }
    /* So that the last byte of the text is the last one that can be read. */
    uint8_t* here = used_ends < ENDS ? next_end() - n : kept(n);
    memcpy(here, text, n);
    return here;
}

typedef enum { SHORT, LONG, ANY, MIDDLE, PIECES } Names;

static size_t text_of(uint8_t* out, Names names, size_t i) {
    char number[24];
    size_t digits = (size_t)snprintf(number, sizeof(number), "%zu", i);
    size_t n = names == SHORT ? 8 : names == LONG ? 20 + i % 3 : names == MIDDLE ? 60 : 1 + i % 40;
    if (names == PIECES) {
        n = 1 + i % 20;
        memcpy(out, in_the_program + i % 50, n);
        return n;
    }
    if (n < digits) n = digits;
    memset(out, 'x', n);
    memcpy(names == MIDDLE ? out + 24 : out + n - digits, number, digits);
    return n;
}

static KrJsonMember named(Names names, size_t i) {
    uint8_t text[80];
    size_t n = text_of(text, names, i);
    return (KrJsonMember){.name = placed(text, n), .len = n, .cap = n};
}

/* ---- Values ---- */

static KrJsonValue some_value(unsigned depth);

static KrJsonValue some_object(size_t n, Names names, unsigned depth, bool twice) {
    KrJsonMember* members = kept(n * sizeof(KrJsonMember));
    for (size_t i = 0; i < n; i++) {
        members[i] = named(names, twice && below(8) == 0 ? below(n) : i);
        members[i].value = some_value(depth);
    }
    return (KrJsonValue){.kind = KR_JSON_OBJECT, .u.members = members, .len = n, .cap = n};
}

static KrJsonValue some_value(unsigned depth) {
    size_t kind = below(depth > 0 ? 9 : KR_JSON_ARRAY);
    uint8_t text[80];
    size_t n = 0;
    double value = (double)below(3) * 0.5;
    KrJsonValue made = {.kind = (uint8_t)kind, .flag = 0};
    switch (kind) {
        case KR_JSON_BOOL: made.flag = (uint8_t)below(2); return made;
        case KR_JSON_INT: made.u.bits = below(1000); return made;
        case KR_JSON_NUM:
            if (below(4) == 0) value = below(2) == 0 ? -0.0 : (double)NAN;
            memcpy(&made.u.bits, &value, 8);
            return made;
        case KR_JSON_BIG:
        case KR_JSON_STR:
            n = below(8) == 0 ? 0 : text_of(text, below(2) == 0 ? ANY : PIECES, below(100));
            made.u.text = placed(text, n);
            made.len = made.cap = n;
            return made;
        case KR_JSON_ARRAY: {
            n = below(4);
            KrJsonValue* items = kept(n * sizeof(KrJsonValue));
            for (size_t i = 0; i < n; i++) items[i] = some_value(depth - 1);
            return (KrJsonValue){.kind = KR_JSON_ARRAY, .u.items = items, .len = n, .cap = n};
        }
        case KR_JSON_NULL: return made;
        default: return some_object(below(20), below(2) == 0 ? SHORT : ANY, depth - 1, below(4) == 0);
    }
}

/* The same value, with all texts at other places, and the names of each object in another order if `turned`. */
static KrJsonValue copy_of(const KrJsonValue* from, bool turned) {
    KrJsonValue made = *from;
    if (from->kind == KR_JSON_STR || from->kind == KR_JSON_BIG) made.u.text = placed(from->u.text, from->len);
    if (from->kind == KR_JSON_ARRAY) {
        KrJsonValue* items = kept(from->len * sizeof(KrJsonValue));
        for (size_t i = 0; i < from->len; i++) items[i] = copy_of(&from->u.items[i], turned);
        made.u.items = items;
    }
    if (from->kind == KR_JSON_OBJECT) {
        size_t n = from->len;
        KrJsonMember* members = kept(n * sizeof(KrJsonMember));
        for (size_t i = 0; i < n; i++) {
            const KrJsonMember* one = &from->u.members[i];
            members[i] = (KrJsonMember){.value = copy_of(&one->value, turned), .name = placed(one->name, one->len), .len = one->len, .cap = one->len};
        }
        size_t way = turned ? 1 + below(4) : 0;
        size_t moves = way == 1 ? n : way == 2 ? 1 : 0;
        for (size_t k = 0; k < moves && n > 1; k++) {
            size_t i = way == 1 ? n - 1 - k : below(n);
            size_t j = below(way == 1 ? i + 1 : n);
            KrJsonMember other = members[i];
            members[i] = members[j];
            members[j] = other;
        }
        for (size_t i = 0; way >= 3 && i < n / 2; i++) {
            /* The opposite order, or one half of it. */
            size_t j = (way == 3 ? n : n / 2) - 1 - i;
            if (j <= i) break;
            KrJsonMember other = members[i];
            members[i] = members[j];
            members[j] = other;
        }
        made.u.members = members;
    }
    return made;
}

/* The same object, but one name is there twice, one right after the other. Often, the first one has another value. */
static KrJsonValue with_twice(const KrJsonValue* from, size_t i) {
    size_t n = from->len;
    KrJsonMember* members = kept((n + 1) * sizeof(KrJsonMember));
    memcpy(members, from->u.members, (i + 1) * sizeof(KrJsonMember));
    memcpy(members + i + 1, from->u.members + i, (n - i) * sizeof(KrJsonMember));
    if (below(2) == 0) members[i].value = some_value(1);
    return (KrJsonValue){.kind = KR_JSON_OBJECT, .u.members = members, .len = n + 1, .cap = n + 1};
}

/* The same object in the opposite order. So of a name that is there twice, the other one is the last now. */
static KrJsonValue opposite(const KrJsonValue* from) {
    KrJsonMember* members = kept(from->len * sizeof(KrJsonMember));
    for (size_t i = 0; i < from->len; i++) members[i] = from->u.members[from->len - 1 - i];
    KrJsonValue made = *from;
    made.u.members = members;
    return made;
}

/* `levels` objects in each other, each with `n` names, and the next one is the value at `place`. In `other`, the names from `from`
 * on have the opposite order. With `twice`, each object has a name twice, and another one of the two comes first in the other object.
 * The innermost value is `last` and `other_last`. */
static void deep_objects(KrJsonValue* one, KrJsonValue* other, size_t levels, size_t n, Names names, size_t place, size_t from, bool twice,
                         uint64_t last, uint64_t other_last) {
    *one = (KrJsonValue){.kind = KR_JSON_INT, .u.bits = last};
    *other = (KrJsonValue){.kind = KR_JSON_INT, .u.bits = other_last};
    for (size_t level = 0; level < levels; level++) {
        KrJsonMember* a = kept(n * sizeof(KrJsonMember));
        KrJsonMember* b = kept(n * sizeof(KrJsonMember));
        for (size_t i = 0; i < n; i++) {
            a[i] = named(names, i);
            a[i].value = i == place ? *one : (KrJsonValue){.kind = KR_JSON_INT, .u.bits = i};
        }
        if (twice) {
            /* The last name is there twice, and the first one of the two doesn't count. */
            a[n - 2] = a[n - 1];
            a[n - 2].value.u.bits++;
        }
        for (size_t i = 0; i < n; i++) {
            KrJsonMember* there = &b[i < from ? i : n - 1 - (i - from)];
            *there = a[i];
            if (i == place) there->value = *other;
        }
        if (twice && from < n - 1) {
            /* Here the other one is the last, so it has to have the value that counts. */
            uint64_t bits = b[from].value.u.bits;
            b[from].value.u.bits = b[from + 1].value.u.bits;
            b[from + 1].value.u.bits = bits;
        }
        *one = (KrJsonValue){.kind = KR_JSON_OBJECT, .u.members = a, .len = n, .cap = n};
        *other = (KrJsonValue){.kind = KR_JSON_OBJECT, .u.members = b, .len = n, .cap = n};
    }
}

static size_t compared, equal_ones;

static bool check(const KrJsonValue* a, const KrJsonValue* b) {
    bool is_equal = equal_slowly(a, b);
    if (kr_json_equal(a, b) != is_equal || kr_json_equal(b, a) != is_equal) fail("another answer than the simple way");
    compared++;
    equal_ones += is_equal;
    return is_equal;
}

int main(int count, char** args) {
    if (count != 3) fail("json_equal_test SEED ROUNDS");
    seed = strtoull(args[1], NULL, 10);
    size_t rounds = strtoull(args[2], NULL, 10);
    page = (size_t)sysconf(_SC_PAGESIZE);
    ends = mmap(NULL, page * 2 * ENDS, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (ends == MAP_FAILED) fail("no pages");
    for (size_t i = 0; i < ENDS; i++) {
        if (mprotect(ends + (i * 2 + 1) * page, page, PROT_NONE) != 0) fail("no page");
    }
    next_factors();

    /* Each length of a name and of a text at each place before the end of a page. */
    for (size_t n = 1; n <= 80; n++) {
        KrJsonMember one[2] = {{.len = n, .cap = n}, {.len = n, .cap = n}};
        KrJsonMember other[2];
        for (size_t k = 0; k < 2; k++) {
            uint8_t* at = next_end() - n;
            memset(at, 'a' + (int)k, n);
            one[k].name = at;
            one[k].value = (KrJsonValue){.kind = KR_JSON_STR, .u.text = at, .len = n, .cap = n};
            other[1 - k] = one[k];
        }
        KrJsonValue a = {.kind = KR_JSON_OBJECT, .u.members = one, .len = 2, .cap = 2};
        KrJsonValue b = {.kind = KR_JSON_OBJECT, .u.members = other, .len = 2, .cap = 2};
        if (!check(&a, &b) || !check(&a, &a)) fail("equal at the end of a page");
        other[0].value.len = n - 1;
        if (check(&a, &b)) fail("different at the end of a page");
        next_round();
    }

    /* One byte is different, at each place of a name or of a text, in so many names that each way has it. */
    static const size_t counts[] = {1, 2, 9, 17, 41};
    for (size_t k = 0; k < sizeof(counts) / sizeof(counts[0]) * 2; k++) {
        size_t many = counts[k / 2];
        for (size_t n = 1; n <= 80; n++) {
            /* With a table, only the lengths around each step of 16. */
            if (many > 9 && n % 16 > 1 && n % 16 < 15) continue;
            for (size_t at = 0; at < n; at++) {
                KrJsonMember* a = kept(many * sizeof(KrJsonMember));
                KrJsonMember* b = kept(many * sizeof(KrJsonMember));
                uint8_t* x = (uint8_t*)kept(n + 7) + below(2) * 7;
                uint8_t* y = (uint8_t*)kept(n + 7) + below(2) * 7;
                memset(x, 'a', n);
                memset(y, 'a', n);
                for (size_t i = 0; i < many; i++) {
                    a[i] = named(SHORT, i + 1000);
                    a[i].value = (KrJsonValue){.kind = KR_JSON_INT, .u.bits = i};
                    if (i == many / 3 && k % 2 == 0) {
                        a[i].name = x;
                        a[i].len = a[i].cap = n;
                    } else if (i == many / 3) {
                        a[i].value = (KrJsonValue){.kind = KR_JSON_STR, .u.text = x, .len = n, .cap = n};
                    }
                    KrJsonMember* other = &b[many - 1 - i];
                    *other = a[i];
                    if (i == many / 3 && k % 2 == 0) other->name = y; else if (i == many / 3) other->value.u.text = y;
                }
                KrJsonValue left = {.kind = KR_JSON_OBJECT, .u.members = a, .len = many, .cap = many};
                KrJsonValue right = {.kind = KR_JSON_OBJECT, .u.members = b, .len = many, .cap = many};
                if (!kr_json_equal(&left, &right) || !kr_json_equal(&right, &left)) fail("equal long texts");
                y[at] = 'b';
                if (kr_json_equal(&left, &right) || kr_json_equal(&right, &left)) fail("one byte is different");
                next_round();
            }
        }
    }

    /* Two kinds of values with the same bits, in the same order and in another one. */
    for (size_t k = 0; k < 20 * 8 * 8 * 2; k++) {
        size_t n = k / 128 + 1;
        uint8_t kind = k / 16 % 8, other_kind = k / 2 % 8;
        uint64_t bits = k % 2;
        /* A text and a list need a real pointer, so they only come with 0. */
        bool has_text = kind == KR_JSON_BIG || kind >= KR_JSON_STR || other_kind == KR_JSON_BIG || other_kind >= KR_JSON_STR;
        if (bits == 1 && has_text) continue;
        KrJsonMember* a = kept(n * sizeof(KrJsonMember));
        KrJsonMember* same = kept(n * sizeof(KrJsonMember));
        KrJsonMember* turned = kept(n * sizeof(KrJsonMember));
        for (size_t i = 0; i < n; i++) {
            a[i] = named(SHORT, i);
            a[i].value = (KrJsonValue){.kind = kind, .flag = (uint8_t)bits, .u.bits = bits};
            same[i] = a[i];
            same[i].value.kind = other_kind;
            turned[(i + n / 2) % n] = same[i];
        }
        KrJsonValue left = {.kind = KR_JSON_OBJECT, .u.members = a, .len = n, .cap = n};
        KrJsonValue right = {.kind = KR_JSON_OBJECT, .u.members = same, .len = n, .cap = n};
        check(&left, &right);
        right.u.members = turned;
        check(&left, &right);
        next_round();
    }

    /* A name without a letter, at each place. Its pointer is NULL, or what is there can't be read. */
    for (size_t n = 1; n <= 60; n++) {
        for (size_t k = 0; k < n * 4; k++) {
            size_t at = k / 4;
            KrJsonMember* a = kept(n * sizeof(KrJsonMember));
            KrJsonMember* b = kept(n * sizeof(KrJsonMember));
            for (size_t i = 0; i < n; i++) {
                a[i] = named(k % 2 == 0 ? SHORT : ANY, i);
                a[i].value = (KrJsonValue){.kind = KR_JSON_INT, .u.bits = i};
                if (i == at) a[i].len = a[i].cap = 0;
                if (i == at) a[i].name = k % 4 < 2 ? NULL : ends + page;
                b[n - 1 - i] = a[i];
                if (i == at) b[n - 1 - i].name = k % 4 < 2 ? ends + page : NULL;
            }
            KrJsonValue left = {.kind = KR_JSON_OBJECT, .u.members = a, .len = n, .cap = n};
            KrJsonValue right = {.kind = KR_JSON_OBJECT, .u.members = b, .len = n, .cap = n};
            if (!check(&left, &right)) fail("a name without a letter");
            b[n - 1 - at].value.u.bits = n;
            if (check(&left, &right)) fail("the value of a name without a letter");
            next_round();
        }
    }

    /* All sizes around a limit, without a name that is there twice. The other way has nothing to do there. */
    static const size_t sizes[] = {1, 2, 3, 7, 8, 9, 15, 16, 17, 18, 31, 32, 33, 40, 41, 63, 64, 65, 255, 256, 300, 301, 700};
    for (size_t k = 0; k < sizeof(sizes) / sizeof(sizes[0]) * 4; k++) {
        KrJsonValue a = some_object(sizes[k / 4], (Names)(k % 4), 0, false);
        for (size_t i = 0; i < a.len; i++) ((KrJsonMember*)a.u.members)[i].value = (KrJsonValue){.kind = KR_JSON_INT, .u.bits = i};
        KrJsonValue b = copy_of(&a, true);
        size_t before = slow_calls;
        if (!kr_json_equal(&a, &b) || !kr_json_equal(&b, &a)) fail("equal in another order");
        if (slow_calls != before) fail("the slow way, although no name is there twice");
        ((KrJsonMember*)b.u.members)[below(b.len)].value.u.bits = a.len;
        if (kr_json_equal(&a, &b) || kr_json_equal(&b, &a)) fail("one value is different");
        if (slow_calls != before) fail("the slow way for one different value");
        /* One name is there twice with the same value, and another one is missing. All that is there is also in the other object. */
        KrJsonValue missing = copy_of(&a, false);
        size_t gone = below(a.len);
        ((KrJsonMember*)missing.u.members)[gone] = missing.u.members[(gone + 1) % a.len];
        KrJsonValue all = copy_of(&a, true);
        if (check(&missing, &all) != (a.len == 1)) fail("a name is missing");
        KrJsonValue twice = with_twice(&a, below(a.len));
        KrJsonValue turned = opposite(&twice);
        check(&twice, &turned);
        next_round();
    }

    /* With some factors, the hashes of names that are alike are too close to each other. The next try has to be better. */
    static const size_t alike[][2] = {{32, 20000}, {256, 5000}};
    for (size_t k = 0; k < 2; k++) {
        KrJsonValue a = some_object(alike[k][0], LONG, 0, false);
        for (size_t i = 0; i < a.len; i++) ((KrJsonMember*)a.u.members)[i].value = (KrJsonValue){.kind = KR_JSON_INT, .u.bits = i};
        KrJsonValue b = copy_of(&a, false);
        for (size_t i = a.len; i-- > 1;) {
            size_t j = below(i + 1);
            KrJsonMember other = b.u.members[i];
            ((KrJsonMember*)b.u.members)[i] = b.u.members[j];
            ((KrJsonMember*)b.u.members)[j] = other;
        }
        size_t before = slow_calls;
        for (size_t i = 0; i < alike[k][1]; i++) {
            next_factors();
            if (!kr_json_equal(&a, &b)) fail("equal with other factors");
        }
        if (slow_calls != before) fail("the slow way, because the hashes are too close to each other");
        next_round();
    }

    /* Values in values, up to the limit and one more. Only the one more is compared the other way, so nothing uses up the stack. */
    for (size_t levels = KR_JSON_DEPTH; levels <= KR_JSON_DEPTH + 1; levels++) {
        for (size_t k = 0; k < 2; k++) {
            KrJsonValue deep = {.kind = KR_JSON_INT, .u.bits = 1};
            for (size_t i = 0; i < levels; i++) {
                KrJsonMember* around = kept(sizeof(KrJsonMember));
                *around = named(SHORT, 1);
                around->value = deep;
                deep = k == 0 ? (KrJsonValue){.kind = KR_JSON_OBJECT, .u.members = around, .len = 1, .cap = 1}
                              : (KrJsonValue){.kind = KR_JSON_ARRAY, .u.items = &around->value, .len = 1, .cap = 1};
            }
            KrJsonValue same = copy_of(&deep, false);
            size_t before = slow_calls;
            if (!kr_json_equal(&deep, &same)) fail("equal and deep");
            if ((slow_calls != before) != (levels > KR_JSON_DEPTH)) fail("the limit for values in values");
        }
    }

    /* The work only grows with the size, however deep the objects are. Comparing one again at each level would be 2, 4, 8 .. times the
     * work. So this counts the objects that are compared: each one once, if no name is there twice. */
    static const size_t wide[] = {1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 41, 70};
    for (size_t k = 0; k < sizeof(wide) / sizeof(wide[0]) * 64; k++) {
        size_t n = wide[k / 64];
        size_t levels = k % 64 + 1;
        /* With many names, only the levels around the limit. */
        if (n > 8 && levels != KR_JSON_DEPTH && levels != KR_JSON_DEPTH + 1 && levels != 20) continue;
        for (size_t way = 0; way < 3 * 2 * 2 * 2; way++) {
            /* The same order, all in the opposite one, and all but the first name. */
            size_t from = way % 3 == 0 ? n : way % 3 - 1;
            bool is_equal = way / 3 % 2 == 0;
            Names names = way / 6 % 2 == 0 ? SHORT : LONG;
            size_t place = way / 12 == 0 ? 0 : n / 2;
            KrJsonValue a, b;
            deep_objects(&a, &b, levels, n, names, place, from, false, 1, is_equal ? 1 : 2);
            looked_at = 0;
            if (kr_json_equal(&a, &b) != is_equal) fail("deep objects");
            if (looked_at > levels || (is_equal && looked_at < levels)) {
                fprintf(stderr, "%zu levels, %zu names, the next object at %zu, another order from %zu on: %zu objects\n", levels, n, place, from, looked_at);
                fail("an object was compared more than once");
            }
            check(&a, &b);
            next_round();
            /* With a name that is there twice, each of the first levels can be compared the slow way once. */
            if (n < 3 || place >= n - 2) continue;
            deep_objects(&a, &b, levels, n, names, place, from, true, 1, is_equal ? 1 : 2);
            looked_at = 0;
            if (kr_json_equal(&a, &b) != is_equal) fail("deep objects with a name twice");
            if (looked_at > levels * (KR_JSON_DEPTH + 1)) fail("an object was compared too often");
            check(&a, &b);
            next_round();
        }
    }

    for (size_t k = 0; k < rounds; k++) {
        next_round();
        size_t n = below(8) == 0 ? below(120) : below(24);
        KrJsonValue a = some_object(n, (Names)below(5), (unsigned)below(4), below(4) == 0);
        KrJsonValue same = copy_of(&a, false);
        KrJsonValue turned = copy_of(&a, true);
        check(&a, &same);
        check(&a, &turned);
        if (n == 0) continue;
        /* Two objects with the same length that both have a name twice, but not the same one. */
        KrJsonValue one = with_twice(&a, below(n));
        KrJsonValue other = with_twice(below(2) == 0 ? &same : &turned, below(n));
        check(&one, &other);
        /* One change, and often in a name or a value that is there twice. */
        KrJsonMember* members = (KrJsonMember*)turned.u.members;
        size_t i = below(n);
        size_t j = below(n);
        size_t change = below(3);
        if (change == 0) {
            members[i].name = members[j].name;
            members[i].len = members[j].len;
            /* Then only the name that is missing makes them different. */
            if (below(2) == 0) members[i].value = members[j].value;
        } else if (change == 1) {
            members[i].value = some_value(1);
        } else {
            turned.len--;
        }
        check(&a, &turned);
    }
    next_round();
    printf("%zu pairs, all right\n", compared);
    fprintf(stderr, "%zu of them equal, %zu times the slow way\n", equal_ones, slow_calls);
    return 0;
}
