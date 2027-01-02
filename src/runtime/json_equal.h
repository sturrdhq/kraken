#ifndef KR_STD_JSON_EQUAL
#define KR_STD_JSON_EQUAL

/* ---- std/json: whether two values are the same ----
 *
 * The same answer as `equal_slowly` in `equal.kr`, and much faster if two objects have their names in another order. What is
 * rare goes there: a name that is there twice, values that are very deep, and a whole number beside one with a point.
 *
 * Only a program that compares two `Json` has this. The compiler writes `KR_JSON_SLOWLY(left, right)` before it, which calls
 * that function, and checks that its own structs have the layout of the two here.
 *
 * It waits for nothing, so a task never stops in the middle of it. It also puts nothing large on the stack, because a task keeps
 * the memory of its stack until it ends. Above 16 names, the memory comes from the heap, and goes back before the answer. */

typedef struct KrJsonMember KrJsonMember;

/* A `Json`. `may_alias`, because the compiler has its own struct for the same memory. */
typedef struct __attribute__((may_alias)) KrJsonValue {
    uint8_t kind;
    uint8_t flag;
    union {
        uint64_t bits;
        const uint8_t* text;
        const struct KrJsonValue* items;
        const KrJsonMember* members;
    } u;
    size_t len;
    size_t cap;
} KrJsonValue;

struct __attribute__((may_alias)) KrJsonMember {
    KrJsonValue value;
    const uint8_t* name;
    size_t len;
    size_t cap;
};

/* The kinds, in the order of `Json` in `json.kr`. */
enum { KR_JSON_NULL, KR_JSON_BOOL, KR_JSON_INT, KR_JSON_BIG, KR_JSON_NUM, KR_JSON_STR, KR_JSON_ARRAY, KR_JSON_OBJECT };

/* Arrays and objects in others are compared by a call, up to so many. Deeper ones go the slow way, which has a list for them, so
 * no value can use up the stack. */
#ifndef KR_JSON_DEPTH
#define KR_JSON_DEPTH 8u
#endif
/* Up to so many names fit in one register, with a byte for each. */
#define KR_JSON_FEW ((size_t)16)
/* Up to so many names have a small table, with the names as numbers beside it. 8 times one more still fits in 16 bits. */
#ifndef KR_JSON_SOME
#define KR_JSON_SOME ((size_t)8190)
#endif
/* The large table has 32 bits for each place, and the number of a name needs one less. */
#define KR_JSON_MANY ((size_t)1 << 30)

/* The test counts the arrays and objects that are compared. */
#ifndef KR_JSON_COUNT
#define KR_JSON_COUNT ((void)0)
#endif

/* Keeps all registers of the caller, so a loop is as fast as without the call. */
#define KR_JSON_RARE KR_UNUSED KR_NOINLINE __attribute__((preserve_most)) static
/* For what isn't in a loop over names. */
#define KR_JSON_SMALL KR_UNUSED KR_NOINLINE __attribute__((minsize)) static
/* Clang would write out four or more rounds of such a loop. That only makes the program larger. */
#define KR_JSON_ONE_BY_ONE _Pragma("clang loop unroll(disable) vectorize(disable)")

/* ---- Names ---- */

typedef uint8_t KrJsonSixteen __attribute__((vector_size(16)));
typedef struct {
    uint64_t x, y;
} KrJsonPart;

/* One bit for each byte of a comparison that is true. Shifted by `KR_JSON_SHIFT`, its number is the number of the byte. */
#if defined(__x86_64__)
#define KR_JSON_SHIFT 0u
typedef char KrJsonChars __attribute__((vector_size(16)));
KR_INLINE uint64_t kr_json_marks(KrJsonSixteen equal) { return (uint64_t)(unsigned)__builtin_ia32_pmovmskb128((KrJsonChars)equal); }
#else
#define KR_JSON_SHIFT 2u
typedef uint16_t KrJsonPairs __attribute__((vector_size(16)));
typedef uint8_t KrJsonBytes __attribute__((vector_size(8)));
KR_INLINE uint64_t kr_json_marks(KrJsonSixteen equal) {
    return (uint64_t)__builtin_convertvector((KrJsonPairs)equal >> 4, KrJsonBytes) & 0x8888888888888888u;
}
#endif

KR_INLINE uint64_t kr_json_8(const void* from) {
    uint64_t bytes;
    memcpy(&bytes, from, 8);
    return bytes;
}

KR_INLINE KrJsonSixteen kr_json_16(const void* from) {
    KrJsonSixteen bytes;
    memcpy(&bytes, from, 16);
    return bytes;
}

/* 16 bytes that count, and 16 that don't. From `16 - n` on, that is a mask for a text of `n` bytes. */
static const uint8_t kr_json_mask[32] = {[16] = 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255};

/* The same mask as two numbers, for a text of up to 16 bytes: the first ones, and from `KR_JSON_SECOND` on the second ones. Clang would
 * read both from `kr_json_mask` as one, and then it takes longer to get two numbers out of it. */
#define KR_JSON_BEHIND(n) ((n) >= 8 ? 0 : ~(uint64_t)0 << (8 * (n) % 64))
#define KR_JSON_BEHIND_4(n) KR_JSON_BEHIND(n), KR_JSON_BEHIND((n) + 1), KR_JSON_BEHIND((n) + 2), KR_JSON_BEHIND((n) + 3)
#define KR_JSON_ALL_4 ~(uint64_t)0, ~(uint64_t)0, ~(uint64_t)0, ~(uint64_t)0
#define KR_JSON_SECOND 17
static const uint64_t kr_json_behind[34] = {
    KR_JSON_BEHIND_4(0), KR_JSON_BEHIND_4(4), 0, 0, 0, 0, 0, 0, 0, 0, 0,
    KR_JSON_ALL_4, KR_JSON_ALL_4, KR_JSON_BEHIND_4(0), KR_JSON_BEHIND_4(4), 0,
};

/* Whether 16 bytes can be read from here, for a text that has 1 to 15.
 *
 * A page of memory starts at a multiple of 4096. So 16 bytes that start at a multiple of 16 are all in one page, and if the
 * first one can be read, so can the others. That doesn't depend on whose memory it is: it is also true for a text in the
 * program itself, for a part of another text, for memory of a C library, and for the last bytes before a page that isn't there.
 * The bytes behind the text are masked, so they never change an answer.
 *
 * Each text that Kraken stores starts at such an address. Any other is read byte by byte, and so is every text in a build that
 * checks each address. */
#if defined(KR_SANITIZER_ACTIVE) || defined(KR_CHECK_ALLOC_SIZE) || defined(KR_PLAIN_MALLOC)
#define KR_JSON_WHOLE(at) false
#else
#define KR_JSON_WHOLE(at) KR_LIKELY(((uintptr_t)(at) & 15u) == 0)
#endif

/* 8 bytes of a text from `at` on, read one by one and only as far as it goes. It returns a number and gets no pointer to one, or the
 * caller would keep the number in memory. */
KR_JSON_RARE uint64_t kr_json_8_exactly(const uint8_t* text, size_t n, size_t at) {
    uint64_t bytes = 0;
    KR_JSON_ONE_BY_ONE
    for (size_t i = 0; i < 8u; i++) bytes |= (uint64_t)(at + i < n ? text[at + i] : 255u) << (8u * i);
    return bytes;
}

/* The first 16 bytes as two numbers. If there are fewer, 255 fills them up. No text has a byte 255, so two numbers with such a byte
 * also say how long the text is. */
KR_INLINE KrJsonPart kr_json_part(const uint8_t* text, size_t n) {
    if (!KR_JSON_WHOLE(text) || KR_UNLIKELY(n == 0)) return (KrJsonPart){kr_json_8_exactly(text, n, 0), kr_json_8_exactly(text, n, 8)};
    size_t m = n < 16u ? n : 16u;
    return (KrJsonPart){kr_json_8(text) | kr_json_behind[m], kr_json_8(text + 8) | kr_json_behind[KR_JSON_SECOND + m]};
}

/* A name of 1 to 15 bytes is the two numbers of `kr_json_part`. */
#define KR_JSON_SHORT(n) KR_LIKELY((n) - 1u < 15u)

KR_JSON_RARE bool kr_json_same_bytes(const uint8_t* a, const uint8_t* b, size_t n) { return n == 0 || memcmp(a, b, n) == 0; }

/* Two texts. Up to 32 bytes, this is the same way for each length, because the processor can't guess the next one. */
KR_INLINE bool kr_json_same_text(const uint8_t* a, size_t a_len, const uint8_t* b, size_t b_len) {
    if (KR_UNLIKELY(a_len != b_len)) return false;
    size_t n = a_len;
    if (!KR_JSON_WHOLE((uintptr_t)a | (uintptr_t)b) || KR_UNLIKELY(n - 1u >= 64u)) return kr_json_same_bytes(a, b, n);
    size_t first = n < 16u ? n : 16u;
    size_t back = n - first;
    KrJsonSixteen same = (KrJsonSixteen)(kr_json_16(a) == kr_json_16(b)) & (KrJsonSixteen)(kr_json_16(a + back) == kr_json_16(b + back));
    same |= kr_json_16(kr_json_mask + 16 - first);
    if (KR_UNLIKELY(n > 32u)) {
        same &= (KrJsonSixteen)(kr_json_16(a + 16) == kr_json_16(b + 16)) & (KrJsonSixteen)(kr_json_16(a + n - 32) == kr_json_16(b + n - 32));
    }
    return kr_json_marks(~same) == 0;
}

KR_INLINE bool kr_json_same_name(const KrJsonMember* a, const KrJsonMember* b) { return kr_json_same_text(a->name, a->len, b->name, b->len); }

/* The place of the first member from `from` on that has this name, or `to`. Nearly all of them have another one, and most of those
 * another length or another start. */
KR_UNUSED KR_NOINLINE static size_t kr_json_place_of(const KrJsonMember* in, size_t from, size_t to, const KrJsonMember* one) {
    size_t n = one->len;
    bool is_short = KR_JSON_SHORT(n) && KR_JSON_WHOLE(one->name);
    uint64_t behind = is_short ? kr_json_behind[n] : 0;
    uint64_t start = is_short ? kr_json_8(one->name) | behind : 0;
    KR_JSON_ONE_BY_ONE
    for (; from < to; from++) {
        if (in[from].len != n) continue;
        if (is_short && KR_JSON_WHOLE(in[from].name) && KR_LIKELY((kr_json_8(in[from].name) | behind) != start)) continue;
        if (kr_json_same_name(&in[from], one)) break;
    }
    return from;
}

KR_INLINE uint64_t kr_json_mix(uint64_t x, uint64_t y) {
    kr_u128 both = (kr_u128)x * y;
    return (uint64_t)both ^ (uint64_t)(both >> 64);
}

/* What is between the first 16 bytes and the last 16. */
KR_JSON_RARE uint64_t kr_json_middle(const uint8_t* text, size_t n) {
    uint64_t hash = n;
    KR_JSON_ONE_BY_ONE
    for (size_t at = 16; at + 16u < n; at += 16) {
        hash = kr_json_mix(kr_json_8(text + at) ^ hash ^ kr_hash_keys.sip[0], kr_json_8(text + at + 8) ^ kr_hash_keys.sip[1]);
    }
    return hash;
}

/* Two factors that nobody knows, new in each run of the program, so nobody can choose names that have the same hash. With unlucky
 * ones, names that are alike still get hashes that are close to each other: of 100 names such as `name 17`, about one run in fifteen.
 * A hash that never does takes a seventh longer for all. So the table stops early, and the next try has such a hash. */
typedef struct {
    uint64_t one, two;
} KrJsonKeys;
#define KR_JSON_TRIES 4u

KR_INLINE KrJsonKeys kr_json_keys(unsigned tries) {
    return (KrJsonKeys){(kr_hash_keys.int_mix + kr_hash_keys.sip[0] * tries) | 1u, (kr_hash_keys.int_add + kr_hash_keys.sip[1] * tries) | 1u};
}

/* The last `bytes` bytes of a text with more than 16, otherwise that many zeros. Names often have about 16 bytes, so this must not
 * be a jump: the processor would guess wrong all the time. */
KR_INLINE const uint8_t* kr_json_end(const uint8_t* text, size_t n, size_t bytes) {
    return __builtin_unpredictable(n > 16u) ? text + n - bytes : kr_json_mask;
}

/* The hash of a name that can have any length: its first 16 bytes and its last 16. From the second try on, all of them, because
 * many names can be the same at both ends. Only the highest bits are good. */
KR_INLINE uint64_t kr_json_hash(const KrJsonMember* one, KrJsonKeys keys, bool is_whole) {
    const uint8_t* text = one->name;
    size_t n = one->len;
    KrJsonPart part = kr_json_part(text, n);
    const uint8_t* last = kr_json_end(text, n, 16);
    uint64_t x = part.x + kr_json_8(last + 8) * 9u;
    if (KR_UNLIKELY(is_whole) && n > 32u) x += kr_json_middle(text, n);
    return x * keys.one + (part.y + kr_json_8(last) * 5u) * keys.two;
}

KR_INLINE uint64_t kr_json_short_hash(const KrJsonMember* one, KrJsonKeys keys) {
    KrJsonPart part = kr_json_part(one->name, one->len);
    return part.x * keys.one + part.y * keys.two;
}

/* Whether a name is the one of `a`, which has 1 to 15 bytes. */
KR_INLINE bool kr_json_same_short(const KrJsonMember* b, const KrJsonMember* a) {
    if (KR_UNLIKELY(a->len != b->len)) return false;
    if (!KR_JSON_WHOLE((uintptr_t)a->name | (uintptr_t)b->name)) return kr_json_same_bytes(a->name, b->name, a->len);
    return kr_json_marks(~((KrJsonSixteen)(kr_json_16(a->name) == kr_json_16(b->name)) | kr_json_16(kr_json_mask + 16 - a->len))) == 0;
}

/* ---- Values ---- */

KR_UNUSED KR_NOINLINE static bool kr_json_inside(const KrJsonValue* left, const KrJsonValue* right, unsigned depth);

/* Two values that aren't both the same whole number or the same text. */
KR_JSON_RARE bool kr_json_same_rest(const KrJsonValue* a, const KrJsonValue* b, unsigned depth) {
    unsigned kind = a->kind;
    if (kind == b->kind) {
        if (kind == KR_JSON_NULL) return true;
        if (kind == KR_JSON_BOOL) return a->flag == b->flag;
        if (kind == KR_JSON_INT || kind == KR_JSON_STR) return false;
        if (kind >= KR_JSON_ARRAY) return kr_json_inside(a, b, depth);
    }
    return KR_JSON_SLOWLY(a, b);
}

static const uint8_t kr_json_where[5] = {0, 0, 8, 0, 8};
static const uint64_t kr_json_bits[5] = {255, 0xffff, ~(uint64_t)0, 0, ~(uint64_t)0};
static const uint64_t kr_json_nan[5] = {~(uint64_t)0, ~(uint64_t)0, ~(uint64_t)0, 0, (uint64_t)0xffe << 52};
KR_INLINE bool kr_json_same_value(const KrJsonValue* a, const KrJsonValue* b, unsigned depth) {
    unsigned kind = a->kind;
    if (KR_LIKELY(kind == b->kind)) {
        if (KR_LIKELY(kind == KR_JSON_INT)) return a->u.bits == b->u.bits;
        if (kind == KR_JSON_STR) return kr_json_same_text(a->u.text, a->len, b->u.text, b->len);
        /* Two floats with the same bits are equal, if they are numbers. The bits without the sign are twice as large as they
         * look here, and a NaN has more than infinity. */
        if ((0x13u >> kind & 1u) != 0) {
            uint64_t p = kr_json_8((const char*)a + kr_json_where[kind]), q = kr_json_8((const char*)b + kr_json_where[kind]);
            if (KR_LIKELY(((p ^ q) & kr_json_bits[kind]) == 0) && KR_LIKELY(p * 2u <= kr_json_nan[kind])) return true;
        }
    }
    return kr_json_same_rest(a, b, depth);
}

/* The value of `one`, which is in `left`, isn't the one of `other` in `right`, or there is no such name (NULL). That only makes the
 * objects different if the name doesn't come again. */
KR_JSON_SMALL bool kr_json_unlike(const KrJsonValue* left, const KrJsonValue* right, const KrJsonMember* one, const KrJsonMember* other) {
    const KrJsonMember* a = left->u.members;
    const KrJsonMember* b = right->u.members;
    size_t n = left->len;
    if (kr_json_place_of(b, other == NULL ? 0 : (size_t)(other - b) + 1u, n, one) == n &&
        (other == NULL || kr_json_place_of(a, (size_t)(one - a) + 1u, n, one) == n)) {
        return false;
    }
    return KR_JSON_SLOWLY(left, right);
}

/* ---- Up to 16 names in another order ----
 *
 * These make one small mark for each name in `right`, a piece of a hash, and compare all of them at once. So few names can't take
 * long, so this needs no secret, and not all of a name. */

#define KR_JSON_MIX 0x9e3779b97f4a7c15u
typedef uint16_t KrJsonEight __attribute__((vector_size(16)));
typedef uint64_t KrJsonTwo __attribute__((vector_size(16)));

KR_UNUSED KR_NOINLINE static bool kr_json_few_long(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t from, size_t to);

/* Compares the names from `from` to `to`. All others are the same. With `is_8`, there are at most 8 and a mark has 16 bits,
 * otherwise at most 16 and it has 8. With `is_long`, a name can have any length. */
KR_INLINE bool kr_json_few_in(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t from, size_t to, bool is_8, bool is_long) {
    const KrJsonMember* b = right->u.members + from;
    size_t n = to - from;
    KrJsonPart parts[is_long ? 1 : is_8 ? 8 : 16]; /* The names of `right`, if they are short. */
    union {
        uint16_t two[8];
        uint8_t one[16];
        KrJsonSixteen all;
    } marks;
    marks.all = (KrJsonSixteen){0};
/* Of a long name, the first 16 bytes count and the last 8. */
#define KR_JSON_SUM_OF(one, part) \
    ((part).x + (part).y * 2u + (is_long ? kr_json_8(kr_json_end((one)->name, (one)->len, 8)) * 9u : 0))
    size_t i = 0;
    for (const KrJsonMember *one = b, *end = b + n; one != end; one++, i++) {
        if (!is_long && !KR_JSON_SHORT(one->len)) return kr_json_few_long(left, right, depth, from, to);
        KrJsonPart part = kr_json_part(one->name, one->len);
        uint64_t sum = KR_JSON_SUM_OF(one, part) * KR_JSON_MIX;
        if (!is_long) parts[i] = part;
        if (is_8) marks.two[i] = (uint16_t)(sum >> 48); else marks.one[i] = (uint8_t)(sum >> 56);
    }
    /* A bit for each place that is free. If a name is there twice, the first one meets the first one and the last one the last
     * one, because each place is only used once. */
    const unsigned width = is_8 ? 2u << KR_JSON_SHIFT : 1u << KR_JSON_SHIFT; /* bits for each place */
    const uint64_t each = (is_8 ? KR_JSON_SHIFT == 0 ? 0x5555u : 0x0808080808080808u : KR_JSON_SHIFT == 0 ? 0xffffu : 0x8888888888888888u) &
                          (~(uint64_t)0 >> (64u - n * width));
    uint64_t room = each;
    for (const KrJsonMember *one = left->u.members + from, *end = one + n; one != end; one++) {
        if (!is_long && !KR_JSON_SHORT(one->len)) return kr_json_few_long(left, right, depth, from, to);
        KrJsonPart part = kr_json_part(one->name, one->len);
        uint64_t sum = KR_JSON_SUM_OF(one, part) * KR_JSON_MIX;
        uint64_t all;
        if (is_8) {
            KrJsonEight mark = (KrJsonEight)(KrJsonTwo){sum, 0};
            all = kr_json_marks((KrJsonSixteen)(__builtin_shufflevector(mark, mark, 3, 3, 3, 3, 3, 3, 3, 3) == (KrJsonEight)marks.all));
        } else {
            sum = (sum >> 56) * 0x0101010101010101u;
            all = kr_json_marks((KrJsonSixteen)((KrJsonSixteen)(KrJsonTwo){sum, sum} == marks.all));
        }
        uint64_t hits = all & room;
        size_t bit;
        const KrJsonMember* other;
        for (;; hits &= hits - 1u) {
            if (KR_UNLIKELY(hits == 0)) {
                if (n == left->len && (all & each) == 0) return false;
                return kr_json_unlike(left, right, one, NULL);
            }
            bit = (size_t)__builtin_ctzll(hits);
            /* On x86-64 the number of the bit is twice that of the place, so this needs no shift. */
            size_t place = is_8 && KR_JSON_SHIFT == 0 ? bit * 8u : bit / width * 16u;
            other = (const KrJsonMember*)(const void*)((const uint8_t*)b + place / 8u * (sizeof(KrJsonMember) / 2u));
            if (is_long) {
                if (KR_LIKELY(kr_json_same_name(one, other))) break;
            } else {
                const KrJsonPart* there = (const KrJsonPart*)(const void*)((const uint8_t*)parts + place);
                if (KR_LIKELY(there->x == part.x) && KR_LIKELY(there->y == part.y)) break;
            }
        }
        room &= ~((uint64_t)1 << bit);
        if (KR_UNLIKELY(!kr_json_same_value(&one->value, &other->value, depth))) return kr_json_unlike(left, right, one, other);
    }
    return true;
#undef KR_JSON_SUM_OF
}

static bool kr_json_few_long(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t from, size_t to) {
    return kr_json_few_in(left, right, depth, from, to, false, true);
}

KR_UNUSED KR_NOINLINE static bool kr_json_few_8(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t from) {
    return kr_json_few_in(left, right, depth, from, left->len, true, false);
}

KR_UNUSED KR_NOINLINE static bool kr_json_few_16(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t from, size_t to) {
    return kr_json_few_in(left, right, depth, from, to, false, false);
}

/* ---- More names ---- */

typedef enum {
    KR_JSON_DIFFERENT,
    KR_JSON_SAME,
    KR_JSON_TWICE,   /* A name is there twice. */
    KR_JSON_CROWDED, /* Too many names came to the same places. */
    KR_JSON_IS_LONG, /* A name has more than 15 bytes, or none. */
} KrJsonAnswer;

/* A second step for a hash. After it, the hashes of names that are alike are further from each other, and the lower bits are as good as
 * the higher ones. */
KR_INLINE uint64_t kr_json_spread(uint64_t hash) { return (hash ^ hash >> 32) * KR_JSON_MIX; }

#define KR_JSON_ANSWER(is_same) ((is_same) ? KR_JSON_SAME : KR_JSON_DIFFERENT)

/* What the functions below need. They compare the names from `from` to `to`, and all others are the same. */
typedef struct {
    const KrJsonValue *left, *right;
    size_t from, to;
    unsigned depth;
    unsigned tries; /* before this one */
    unsigned shift; /* A hash without its lowest `shift` bits is a place in the table. */
    void* table;    /* All zeros. */
    void* beside;
} KrJsonTable;

/* Up to `KR_JSON_SOME` names. Beside the table is what it knows of each name in `right`, so the members themselves are only read
 * for the values: the two numbers of a short name, or the hash of a long one. A place in the table has 8 times the number of a name,
 * counted from 1, because 0 is free. So that is the place of its hash in bytes, twice that is the place of its two numbers, and
 * seven times that is the place of its member. */
_Static_assert(sizeof(KrJsonMember) == 56 && sizeof(KrJsonPart) == 16, "7 and 2 times 8 bytes");

KR_INLINE KrJsonAnswer kr_json_some_in(const KrJsonTable* t, bool is_long) {
    const KrJsonMember* one = t->left->u.members + t->from;
    const KrJsonMember* b = t->right->u.members + t->from;
    size_t n = t->to - t->from;
    unsigned shift = t->shift;
    size_t end = ~(uint64_t)0 >> shift;
    size_t steps = n / 2u + 16u;
    bool is_whole = is_long && t->tries > 0;
    uint16_t* restrict table = (uint16_t*)t->table;
    uint8_t* restrict beside = (uint8_t*)t->beside;
    KrJsonKeys keys = kr_json_keys(t->tries);
#define KR_JSON_PART_AT(e) ((KrJsonPart*)(void*)(beside + (e) * 2u))
#define KR_JSON_HASH_AT(e) ((uint64_t*)(void*)(beside + (e)))
#define KR_JSON_MEMBER_AT(e) ((const KrJsonMember*)((uintptr_t)b - sizeof(KrJsonMember) + (e) * 7u))
#define KR_JSON_READ(one) \
    KrJsonPart part = is_long ? (KrJsonPart){kr_json_hash(one, keys, is_whole), 1} : kr_json_part((one)->name, (one)->len)
#define KR_JSON_FIRST_HASH_OF(part) (is_long ? (part).x : (part).x * keys.one + (part).y * keys.two)
/* One more step isn't enough: names that only differ in a few digits still get hashes with the same distance from each other. */
#define KR_JSON_HASH_OF(part) \
    (KR_UNLIKELY(t->tries > 0) ? kr_json_spread(kr_json_spread(KR_JSON_FIRST_HASH_OF(part))) : KR_JSON_FIRST_HASH_OF(part))
/* Whether the name at `e` is the one of `one`. A place that is free has the number 0, where no name is. */
#define KR_JSON_IS(one, part, e)                                                                                                        \
    (is_long ? KR_LIKELY(*KR_JSON_HASH_AT(e) == (part).x) && (e) != 0 && KR_LIKELY(kr_json_same_name(one, KR_JSON_MEMBER_AT(e))) \
             : KR_LIKELY(KR_JSON_PART_AT(e)->x == (part).x) && KR_LIKELY(KR_JSON_PART_AT(e)->y == (part).y))
/* It was found, so it isn't there any more. No name has 0 as its second number, and another hash isn't the same. */
#define KR_JSON_TAKE(one, e)                                                                                          \
    do {                                                                                                              \
        const KrJsonMember* other_ = KR_JSON_MEMBER_AT(e);                                                            \
        if (is_long) *KR_JSON_HASH_AT(e) = ~*KR_JSON_HASH_AT(e); else KR_JSON_PART_AT(e)->y = 0;                     \
        if (KR_UNLIKELY(!kr_json_same_value(&(one)->value, &other_->value, t->depth))) {                              \
            return KR_JSON_ANSWER(kr_json_unlike(t->left, t->right, one, other_));                                    \
        }                                                                                                             \
    } while (0)
    *KR_JSON_PART_AT(0) = (KrJsonPart){0, 0};
    size_t e = 8;
    for (const KrJsonMember *other = b, *stop = b + n; other != stop; other++, e += 8u) {
        if (!is_long && !KR_JSON_SHORT(other->len)) return KR_JSON_IS_LONG;
        KR_JSON_READ(other);
        if (is_long) *KR_JSON_HASH_AT(e) = part.x; else *KR_JSON_PART_AT(e) = part;
        size_t at = (size_t)(KR_JSON_HASH_OF(part) >> shift);
        for (size_t o; KR_UNLIKELY((o = table[at]) != 0); at = (at + 1u) & end) {
            if (KR_JSON_IS(other, part, o)) return KR_JSON_TWICE;
            if (KR_UNLIKELY(--steps == 0)) return KR_JSON_CROWDED;
        }
        table[at] = (uint16_t)e;
    }
    /* The names are often in the opposite order, or only a few have moved. Then the next one is beside the last one, and this goes
     * on without the table for as long as that is so. */
    size_t last = 0;
    size_t step = 0;
    size_t block = 3;
    for (const KrJsonMember* stop = one + n; one != stop;) {
        const KrJsonMember* to_here = (size_t)(stop - one) < block ? stop : one + block;
        size_t before = 0;
        block = 16;
        KR_JSON_ONE_BY_ONE
        for (; one != to_here; one++) {
            if (!is_long && !KR_JSON_SHORT(one->len)) return KR_JSON_IS_LONG;
            KR_JSON_READ(one);
            e = last + step;
            if (step == 0 || KR_UNLIKELY(e - 8u >= n * 8u) || !KR_JSON_IS(one, part, e)) {
                step = 0;
                size_t at = (size_t)(KR_JSON_HASH_OF(part) >> shift);
                while (e = table[at], !KR_JSON_IS(one, part, e)) {
                    if (KR_UNLIKELY(e == 0)) return KR_JSON_ANSWER(kr_json_unlike(t->left, t->right, one, NULL));
                    if (is_long && KR_UNLIKELY(--steps == 0)) return KR_JSON_CROWDED;
                    at = (at + 1u) & end;
                }
            }
            before = last;
            last = e;
            KR_JSON_TAKE(one, e);
        }
        step = last - before;
        if (step + 8u > 16u) step = 0;
    }
    return KR_JSON_SAME;
}

KR_UNUSED KR_NOINLINE static KrJsonAnswer kr_json_some_short(const KrJsonTable* t) { return kr_json_some_in(t, false); }
KR_UNUSED KR_NOINLINE static KrJsonAnswer kr_json_some_long(const KrJsonTable* t) { return kr_json_some_in(t, true); }

/* From `KR_JSON_SOME` + 1 names on, most of the time is waiting for memory. So it takes `KR_JSON_ROUND` names at a time, and asks for
 * what they need before it reads it. A place in the table has the number of a name in `right`, and 1 more, because 0 is free. The
 * bits that it doesn't need are from the hash. Four places are read at once, so that the processor has to guess less. */
#define KR_JSON_ROUND ((size_t)32)
typedef uint32_t KrJsonFour __attribute__((vector_size(16)));

typedef struct {
    uint64_t hash[KR_JSON_ROUND];
    uint32_t place[KR_JSON_ROUND];
    uint8_t found[]; /* For each name in `right` whether it was found. */
} KrJsonRound;

typedef struct {
    uint32_t* restrict table;
    size_t end;
    uint32_t low; /* The bits of a number. The next one is always set in a place that isn't free. */
    unsigned shift;
} KrJsonPlaces;

KR_INLINE size_t kr_json_start(const KrJsonPlaces* in, uint64_t hash) { return (size_t)(hash >> in->shift) & in->end; }
/* This table also needs the lower bits of a hash, so it always takes `kr_json_spread`. Otherwise, all names that have the same first
 * bytes would look the same there. */
KR_INLINE uint32_t kr_json_high(const KrJsonPlaces* in, uint64_t hash) { return ((uint32_t)(hash >> 16) & ~in->low) | (in->low + 1u); }
/* The four places at `at` that are `high`, without the bits of their numbers, and the ones that are free. */
KR_INLINE uint64_t kr_json_hits(const KrJsonPlaces* in, size_t at, uint32_t high, uint64_t* free_ones) {
    KrJsonFour four;
    memcpy(&four, &in->table[at], 16);
    uint32_t mask = ~in->low;
    *free_ones = kr_json_marks((KrJsonSixteen)(four == (KrJsonFour){0}));
    return kr_json_marks((KrJsonSixteen)((four & (KrJsonFour){mask, mask, mask, mask}) == (KrJsonFour){high, high, high, high}));
}
KR_INLINE size_t kr_json_first(uint64_t hits) { return (size_t)__builtin_ctzll(hits) >> (2u + KR_JSON_SHIFT); }

/* Where `one` is in `b`, or `SIZE_MAX`. `SIZE_MAX - 1` if there are no steps left. */
KR_JSON_SMALL size_t kr_json_look_for(const KrJsonPlaces* in, const KrJsonMember* b, const KrJsonMember* one, uint64_t hash, size_t* steps) {
    uint32_t high = kr_json_high(in, hash);
    for (size_t at = kr_json_start(in, hash);; at = at + 1u & (in->end + 3u)) {
        uint32_t it = in->table[at];
        if (it == 0) return SIZE_MAX;
        if (--*steps == 0) return SIZE_MAX - 1u;
        if ((it & ~in->low) == high && kr_json_same_name(&b[(it & in->low) - 1u], one)) return (it & in->low) - 1u;
    }
}

#define KR_JSON_MANY_HASH(one) kr_json_spread(is_long ? kr_json_hash(one, keys, is_whole) : kr_json_short_hash(one, keys))
KR_INLINE KrJsonAnswer kr_json_many_in(const KrJsonTable* t, bool is_long) {
    const KrJsonMember* a = t->left->u.members + t->from;
    const KrJsonMember* b = t->right->u.members + t->from;
    size_t n = t->to - t->from;
    size_t steps = n * 2u;
    bool is_whole = is_long && t->tries > 0;
    KrJsonKeys keys = kr_json_keys(t->tries);
    KrJsonRound* restrict r = (KrJsonRound*)t->beside;
    const KrJsonPlaces in = {
        (uint32_t*)t->table, (size_t)(~(uint64_t)0 >> t->shift) & ~(size_t)3, (uint32_t)(~(uint64_t)0 >> __builtin_clzll(n)), t->shift
    };
    for (size_t j = 0; j < n;) {
        size_t count = n - j < KR_JSON_ROUND ? n - j : KR_JSON_ROUND;
        KR_JSON_ONE_BY_ONE
        for (size_t k = 0; k < count; k++) {
            const KrJsonMember* one = &b[j + k];
            if (!is_long && !KR_JSON_SHORT(one->len)) return KR_JSON_IS_LONG;
            r->hash[k] = KR_JSON_MANY_HASH(one);
            __builtin_prefetch(&in.table[kr_json_start(&in, r->hash[k])], 1);
        }
        KR_JSON_ONE_BY_ONE
        for (size_t k = 0; k < count; k++, j++) {
            uint32_t high = kr_json_high(&in, r->hash[k]);
            for (size_t at = kr_json_start(&in, r->hash[k]);; at = at == in.end ? 0 : at + 4u) {
                uint64_t free_ones;
                uint64_t hits = kr_json_hits(&in, at, high, &free_ones);
                if (KR_UNLIKELY(hits != 0)) {
                    /* This has to be noticed here. Below, a name can be found without the table, and then the first one of two could
                     * be compared with the last one. */
                    size_t found = kr_json_look_for(&in, b, &b[j], r->hash[k], &steps);
                    if (found < n) return KR_JSON_TWICE;
                    if (found != SIZE_MAX) return KR_JSON_CROWDED;
                }
                if (KR_LIKELY(free_ones != 0)) {
                    in.table[at + kr_json_first(free_ones)] = high | (uint32_t)(j + 1u);
                    break;
                }
                if (KR_UNLIKELY(--steps == 0)) return KR_JSON_CROWDED;
            }
        }
    }
    /* As above: if the last name was beside the one before, the next ones probably are too. */
    size_t last = 0;
    size_t step = 0;
    unsigned twice = 0;
    for (size_t i = 0; i < n;) {
        size_t count = n - i < KR_JSON_ROUND ? n - i : KR_JSON_ROUND;
        /* The first round is short, because two objects that are different often are so at the start. */
        if (i == 0) count = 3;
        if (last + step * count >= n) step = 0;
        KR_JSON_ONE_BY_ONE
        for (size_t k = 0; k < count && step == 0; k++) {
            const KrJsonMember* one = &a[i + k];
            if (!is_long && !KR_JSON_SHORT(one->len)) return KR_JSON_IS_LONG;
            r->hash[k] = KR_JSON_MANY_HASH(one);
            __builtin_prefetch(&in.table[kr_json_start(&in, r->hash[k])]);
        }
        KR_JSON_ONE_BY_ONE
        for (size_t k = 0; k < count; k++) {
            size_t place = last + step * (k + 1u);
            if (step == 0) {
                uint32_t high = kr_json_high(&in, r->hash[k]);
                uint64_t free_ones;
                uint64_t hits = 0;
                for (size_t at = kr_json_start(&in, r->hash[k]); place = at, hits = kr_json_hits(&in, at, high, &free_ones), hits == 0;) {
                    if (KR_UNLIKELY(free_ones != 0)) return KR_JSON_ANSWER(kr_json_unlike(t->left, t->right, &a[i + k], NULL));
                    at = at == in.end ? 0 : at + 4u;
                    if (KR_UNLIKELY(--steps == 0)) return KR_JSON_CROWDED;
                }
                place = (in.table[place + kr_json_first(hits)] & in.low) - 1u;
            }
            r->place[k] = (uint32_t)place;
            __builtin_prefetch(&b[place].name);
            __builtin_prefetch(&b[place].value);
        }
        KR_JSON_ONE_BY_ONE
        for (size_t k = 0; k < count; k++) __builtin_prefetch(b[r->place[k]].name);
        bool is_guess = step != 0;
        KR_JSON_ONE_BY_ONE
        for (size_t k = 0; k < count; k++, i++) {
            size_t j = r->place[k];
            if (KR_UNLIKELY(!(is_long ? kr_json_same_name(&b[j], &a[i]) : kr_json_same_short(&b[j], &a[i])))) {
                /* It isn't beside the last one. A new round starts here, and looks it up. */
                if (is_guess) {
                    step = 0;
                    break;
                }
                /* Another name has the same bits. */
                j = kr_json_look_for(&in, b, &a[i], r->hash[k], &steps);
                if (j == SIZE_MAX) return KR_JSON_ANSWER(kr_json_unlike(t->left, t->right, &a[i], NULL));
                if (j >= n) return KR_JSON_CROWDED;
            }
            step = j - last;
            last = j;
            twice |= r->found[j];
            r->found[j] = 1;
            if (KR_UNLIKELY(!kr_json_same_value(&a[i].value, &b[j].value, t->depth))) {
                return KR_JSON_ANSWER(kr_json_unlike(t->left, t->right, &a[i], &b[j]));
            }
        }
        if (step + 1u > 2u) step = 0;
    }
    return twice == 0 ? KR_JSON_SAME : KR_JSON_TWICE;
}

KR_UNUSED KR_NOINLINE static KrJsonAnswer kr_json_many_long(const KrJsonTable* t) { return kr_json_many_in(t, true); }
KR_UNUSED KR_NOINLINE static KrJsonAnswer kr_json_many_short(const KrJsonTable* t) { return kr_json_many_in(t, false); }

/* ---- Two objects ---- */

/* More than 16 names, with a table. Together with what is beside it, that is at most 32 bytes for each name, and one name with its value
 * has at least 72 in each of the two objects. */
KR_JSON_SMALL bool kr_json_by_table(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t from, size_t to) {
    KrJsonTable t = {.left = left, .right = right, .from = from, .to = to, .depth = depth};
    size_t n = to - from;
    bool is_many = n > KR_JSON_SOME;
    if (KR_UNLIKELY(n > KR_JSON_MANY)) return KR_JSON_SLOWLY(left, right);
    bool is_long = !KR_JSON_SHORT(left->u.members[from].len);
    /* At least four places for each name in a small table, and two in a large one. */
    t.shift = (unsigned)__builtin_clzll(n * (is_many ? 2u : 4u) - 1u);
    size_t table = ((size_t)(~(uint64_t)0 >> t.shift) + 1u) * (is_many ? sizeof(uint32_t) : sizeof(uint16_t));
    KR_JSON_ONE_BY_ONE
    while (t.tries < KR_JSON_TRIES) {
        size_t beside = is_many ? sizeof(KrJsonRound) + n : (n + 1u) * (is_long ? sizeof(uint64_t) : sizeof(KrJsonPart));
        beside = (beside + 15u) & ~(size_t)15;
        /* Two small blocks take less time than one that the allocator has to cut. And with two large ones, glibc gives memory back to
         * the system each time. */
        bool is_one = is_many || n > 63u;
        size_t first = is_one ? beside + table : beside;
        t.beside = is_many ? kr_xcalloc(first, 1) : kr_xmalloc(first);
        t.table = is_one ? (uint8_t*)t.beside + beside : kr_xmalloc(table);
        if (!is_many) memset(t.table, 0, table);
        KrJsonAnswer answer = is_many ? is_long ? kr_json_many_long(&t) : kr_json_many_short(&t)
                                      : is_long ? kr_json_some_long(&t) : kr_json_some_short(&t);
        if (!is_one) kr_free(t.table, table);
        kr_free(t.beside, first);
        if (answer <= KR_JSON_SAME) return answer == KR_JSON_SAME;
        if (answer == KR_JSON_TWICE) break;
        if (answer == KR_JSON_IS_LONG) is_long = true; else t.tries++;
    }
    return KR_JSON_SLOWLY(left, right);
}

KR_UNUSED KR_NOINLINE static bool kr_json_walk(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t i);

/* The names from `i` on have another order. Before, all is the same. */
KR_JSON_SMALL bool kr_json_another_order(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t i) {
    const KrJsonMember* a = left->u.members;
    const KrJsonMember* b = right->u.members;
    size_t n = left->len;
    size_t to = n;
    /* Often, this name isn't there at all. Then a table would be too much work. */
    if (!kr_json_same_name(&a[i], &b[n - 1u]) && kr_json_place_of(b, i + 1u, n, &a[i]) == n) {
        return i == 0 || kr_json_place_of(b, 0, i, &a[i]) == i ? false : KR_JSON_SLOWLY(left, right);
    }
    /* The same names at the end need no table. */
    KR_JSON_ONE_BY_ONE
    while (to > i && kr_json_same_name(&a[to - 1u], &b[to - 1u])) to--;
    if (to < n && !kr_json_walk(left, right, depth, to)) return false;
    if (to - i > KR_JSON_FEW) return kr_json_by_table(left, right, depth, i, to);
    if (KR_JSON_SHORT(a[i].len)) return kr_json_few_16(left, right, depth, i, to);
    return kr_json_few_long(left, right, depth, i, to);
}
#define KR_JSON_ANOTHER_ORDER(i) \
    ((n) > 8u ? kr_json_another_order(left, right, depth, i) : kr_json_few_names(left, right, depth, i))

/* Up to 8 names. If the first one that is different has a length that no other one has, it isn't there, and nothing else has to be read.
 * That needs no jump for each name, because the processor would often guess it wrong. Never again from the first name on: with
 * objects in objects, that would be twice the work at each level. */
KR_UNUSED KR_NOINLINE static bool kr_json_few_names(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t from) {
    const KrJsonMember *b = right->u.members, *one = &left->u.members[from];
    size_t n = left->len, len = one->len;
    unsigned is_there = 0;
    KR_JSON_ONE_BY_ONE
    for (size_t i = from; i < n; i++) is_there |= b[i].len == len;
    if (KR_UNLIKELY(is_there == 0)) return from == 0 ? false : kr_json_unlike(left, right, one, NULL);
    return KR_JSON_SHORT(len) ? kr_json_few_8(left, right, depth, from) : kr_json_few_long(left, right, depth, from, n);
}

/* From `i` on, with all kinds of values and long names. */
static bool kr_json_walk(const KrJsonValue* left, const KrJsonValue* right, unsigned depth, size_t i) {
    const KrJsonMember* a = left->u.members;
    const KrJsonMember* b = right->u.members;
    size_t n = left->len;
    KR_JSON_ONE_BY_ONE
    for (; i < n; i++) {
        if (KR_UNLIKELY(!kr_json_same_name(&a[i], &b[i]))) return KR_JSON_ANOTHER_ORDER(i);
        if (KR_UNLIKELY(!kr_json_same_value(&a[i].value, &b[i].value, depth))) return kr_json_unlike(left, right, &a[i], &b[i]);
    }
    return true;
}

/* Most often, one walk side by side is enough, and the names and values are short. This one calls nothing until it is done, so it
 * needs no room on the stack. */
KR_UNUSED KR_NOINLINE static bool kr_json_objects(const KrJsonValue* left, const KrJsonValue* right, unsigned depth) {
    size_t n = left->len;
    /* They can still be equal, if a name is there twice. */
    if (KR_UNLIKELY(n != right->len)) return KR_JSON_SLOWLY(left, right);
    const KrJsonMember* a = left->u.members;
    const KrJsonMember* b = right->u.members;
    KR_JSON_ONE_BY_ONE
    for (size_t i = 0; i < n; i++, a++, b++) {
        size_t len = a->len;
        if (KR_UNLIKELY(len != b->len)) return KR_JSON_ANOTHER_ORDER(i);
        if (!KR_JSON_SHORT(len) || !KR_JSON_WHOLE((uintptr_t)a->name | (uintptr_t)b->name)) return kr_json_walk(left, right, depth, i);
        const uint8_t* mask = kr_json_mask + 16 - len;
        uint64_t first = kr_json_8(a->name) ^ kr_json_8(b->name);
        uint64_t second = kr_json_8(a->name + 8) ^ kr_json_8(b->name + 8);
        if (KR_UNLIKELY(((first & ~kr_json_8(mask)) | (second & ~kr_json_8(mask + 8))) != 0)) return KR_JSON_ANOTHER_ORDER(i);
        if (KR_UNLIKELY(a->value.kind != b->value.kind)) return kr_json_walk(left, right, depth, i);
        if (KR_LIKELY(a->value.kind == KR_JSON_INT)) {
            if (KR_UNLIKELY(a->value.u.bits != b->value.u.bits)) return kr_json_unlike(left, right, a, b);
        } else if (a->value.kind != KR_JSON_STR || KR_UNLIKELY(a->value.len != b->value.len) || a->value.len - 1u >= 32u ||
                   !KR_JSON_WHOLE((uintptr_t)a->value.u.text | (uintptr_t)b->value.u.text)) {
            return kr_json_walk(left, right, depth, i);
        } else if (KR_UNLIKELY(!kr_json_same_text(a->value.u.text, a->value.len, b->value.u.text, b->value.len))) {
            return kr_json_unlike(left, right, a, b);
        }
    }
    return true;
}

/* Two arrays or two objects. */
static bool kr_json_inside(const KrJsonValue* left, const KrJsonValue* right, unsigned depth) {
    if (KR_UNLIKELY(depth == 0)) return KR_JSON_SLOWLY(left, right);
    KR_JSON_COUNT;
    if (left->kind == KR_JSON_OBJECT) return kr_json_objects(left, right, depth - 1u);
    size_t n = left->len;
    if (n != right->len) return false;
    KR_JSON_ONE_BY_ONE
    for (size_t i = 0; i < n; i++) {
        if (!kr_json_same_value(&left->u.items[i], &right->u.items[i], depth - 1u)) return false;
    }
    return true;
}

/* The two lines of assembly have no instructions. After them, Clang knows nothing about what the two pointers point to, and so also
 * not where a name comes from. Otherwise it could see that a name is a literal of 5 bytes in this program, and take any value for
 * the bytes behind it, because C doesn't allow reading them. */
KR_UNUSED static bool kr_json_equal(const KrJsonValue* left, const KrJsonValue* right) {
    __asm__("" : "+r"(left));
    __asm__("" : "+r"(right));
    if (left->kind >= KR_JSON_ARRAY && left->kind == right->kind) return kr_json_inside(left, right, KR_JSON_DEPTH);
    return KR_JSON_SLOWLY(left, right);
}

#endif
