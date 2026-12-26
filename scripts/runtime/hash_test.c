/* Checks the map hashing in src/runtime.rs.
 *
 *   hash_test key        print this run's random keys
 *   hash_test known      print hashes made with the key 00 01 .. 0f
 *   hash_test vectors    print hashes made with fixed keys, so a second
 *                        implementation can check them
 *   hash_test attack     check that keys built to clash end up spread out
 */
#include "kraken_rt.h"
#include "map.h"

#define ATTACK_KEYS 2500u
#define TABLE_SIZE 4096u
/* Keys that land at random need far fewer steps than this at this fill level.
 * Keys that all clash need about 312, because a group has 8 slots. */
#define MAX_STEPS 24u
/* As full as a table can get. */
#define FULL (TABLE_SIZE / 8u * 7u)

static void fail(const char* what) {
    fprintf(stderr, "FAILED: %s\n", what);
    exit(1);
}

/* How many groups of slots a new key reads in the table of a map: for all keys together, and at most for one. */
typedef struct Steps {
    size_t all, worst;
} Steps;

static Steps steps(const size_t* starts, size_t n) {
    static uint8_t marks[TABLE_SIZE];
    memset(marks, KR_MAP_EMPTY, sizeof(marks));
    size_t mask = kr_map_mask(TABLE_SIZE);
    Steps s = {0, 0};
    for (size_t i = 0; i < n; i++) {
        size_t at = starts[i] & mask, mine = 1;
        while (kr_map_open(kr_map_group(marks, at)) == 0) at = (at + 8u * mine++) & mask;
        marks[at + kr_map_first(kr_map_open(kr_map_group(marks, at)))] = 0;
        s.all += mine;
        if (mine > s.worst) s.worst = mine;
    }
    return s;
}

static size_t start_of(uint64_t hash) { return kr_map_start(hash, kr_map_mask(TABLE_SIZE)); }

static uint64_t old_fnv(const uint8_t* p, size_t n, uint64_t h) {
    for (size_t i = 0; i < n; i++) h = (h ^ p[i]) * 1099511628211ULL;
    return h;
}

static uint64_t old_int_hash(uint64_t x) {
    x ^= x >> 33;
    x *= 0xff51afd7ed558ccdULL;
    x ^= x >> 33;
    x *= 0xc4ceb9fe1a85ec53ULL;
    x ^= x >> 33;
    return x;
}

static uint64_t inverse(uint64_t a) {
    uint64_t x = a;
    for (int i = 0; i < 6; i++) x *= 2u - a * x;
    return x;
}

/* Finds the key that the old integer hash turned into `h`. */
static uint64_t undo_old_int_hash(uint64_t h) {
    h ^= h >> 33;
    h *= inverse(0xc4ceb9fe1a85ec53ULL);
    h ^= h >> 33;
    h *= inverse(0xff51afd7ed558ccdULL);
    h ^= h >> 33;
    return h;
}

static void report(const char* name, const size_t* before, const size_t* now) {
    size_t old_worst = steps(before, ATTACK_KEYS).worst, worst = steps(now, ATTACK_KEYS).worst;
    printf("%-44s old hash %4zu steps, now %3zu\n", name, old_worst, worst);
    if (old_worst < ATTACK_KEYS / 8u) fail("the attack keys do not clash under the old hash");
    if (worst > MAX_STEPS) fail("the attack keys still clash");
}

/* Keys with the same distance between all of them, in a table that is as full as it gets. They must be spread as well
 * as with SipHash. */
static void even_keys(void) {
    static size_t starts[FULL];
    uint64_t gap = kr_hash_keys.sip[0] | 1u;
    size_t worst = 0, most = 0;
    for (unsigned round = 0; round < 512u; round++) {
        /* Every power of two, then small numbers, then any numbers. */
        uint64_t distance = round < 64u ? 1ULL << round : round < 256u ? round - 62u : (gap = old_int_hash(gap));
        size_t n = round < 52u || round >= 64u ? FULL : (size_t)1 << (64u - round);
        if (n > FULL) n = FULL;
        for (size_t i = 0; i < n; i++) starts[i] = start_of(kr_hash_u64(i * distance, TABLE_SIZE));
        Steps s = steps(starts, n);
        if (s.worst > worst) worst = s.worst;
        if (s.all > most) most = s.all;
    }
    size_t sip_worst = 0, sip_most = 0;
    for (uint64_t round = 0; round < 512u; round++) {
        uint64_t key[2] = {round, 0};
        for (size_t i = 0; i < FULL; i++) {
            key[1] = i;
            starts[i] = start_of(kr_hash_key_bytes((const uint8_t*)key, sizeof(key), TABLE_SIZE));
        }
        Steps s = steps(starts, FULL);
        if (s.worst > sip_worst) sip_worst = s.worst;
        if (s.all > sip_most) sip_most = s.all;
    }
    printf("even gaps, a full table: %.2f steps for a key and %zu at most, with SipHash %.2f and %zu\n",
           (double)most / FULL, worst, (double)sip_most / FULL, sip_worst);
    if (most > sip_most * 5u / 4u || worst > sip_worst * 3u) fail("keys with even gaps are not spread well");
}

static void attack(void) {
    static size_t before[ATTACK_KEYS], now[ATTACK_KEYS];

    for (size_t i = 0; i < ATTACK_KEYS; i++) {
        uint64_t key = undo_old_int_hash((uint64_t)i << 32);
        before[i] = old_int_hash(key);
        now[i] = start_of(kr_hash_u64(key, TABLE_SIZE));
    }
    report("integers built to clash", before, now);

    /* Try every ending on each start, so most of the work is three hash steps. */
    static const char letters[] = "abcdefghijklmnopqrstuvwxyz012345";
    size_t found = 0;
    for (unsigned start = 0; found < ATTACK_KEYS; start++) {
        char key[24];
        size_t len = (size_t)snprintf(key, sizeof(key), "key%u-", start);
        uint64_t h0 = old_fnv((const uint8_t*)key, len, 14695981039346656037ULL);
        for (unsigned end = 0; end < 32768u && found < ATTACK_KEYS; end++) {
            uint8_t tail[3] = {
                (uint8_t)letters[end >> 10],
                (uint8_t)letters[(end >> 5) & 31u],
                (uint8_t)letters[end & 31u],
            };
            uint64_t h = old_fnv(tail, sizeof(tail), h0);
            if ((h & (TABLE_SIZE - 1u)) != 0) continue;
            memcpy(key + len, tail, sizeof(tail));
            before[found] = h;
            now[found++] = start_of(kr_hash_key_bytes((const uint8_t*)key, len + sizeof(tail), TABLE_SIZE));
        }
    }
    report("strings built to clash", before, now);

    /* Two 128-byte blocks that FNV-1a cannot tell apart in its low bits,
     * whatever value it starts from. Twelve in a row make 4096 clashing keys. */
    uint8_t block[2][128];
    for (size_t i = 0; i < 128u; i++) {
        unsigned ones = 0;
        for (size_t b = i; b != 0; b >>= 1) ones += (unsigned)(b & 1u);
        block[0][i] = (ones & 1u) ? 'b' : 'a';
        block[1][i] = (ones & 1u) ? 'a' : 'b';
    }
    for (size_t i = 0; i < ATTACK_KEYS; i++) {
        uint8_t key[12 * 128];
        for (size_t j = 0; j < 12u; j++) memcpy(key + j * 128u, block[(i >> j) & 1u], 128u);
        before[i] = old_fnv(key, sizeof(key), kr_hash_keys.sip[0]);
        now[i] = start_of(kr_hash_key_bytes(key, sizeof(key), TABLE_SIZE));
    }
    report("strings that clash for any FNV-1a seed", before, now);

    even_keys();
}

static void vectors(void) {
    KrHashKeys fixed = {
        .int_mul = (kr_u128)0x9e3779b97f4a7c15ULL << 64 | 0xf39cc0605cedc835ULL,
        .int_add = 0x8000000000000001ULL,
        .int_mix = 0xd1342543de82ef95ULL,
    };
    kr_hash_keys = fixed;
    uint8_t buf[80];
    for (size_t i = 0; i < sizeof(buf); i++) buf[i] = (uint8_t)(i * 37u + 200u);
    for (size_t len = 0; len <= 64u; len++) {
        /* A fresh copy of the exact size lets ASan catch a read past the end. */
        uint8_t* exact = (uint8_t*)malloc(len + 1u);
        if (!exact) fail("malloc");
        memcpy(exact + 1, buf, len);
        printf("%016" PRIx64 "\n", kr_hash_bytes(exact + 1, len));
        free(exact);
    }
    for (size_t cap = 0; cap <= 4096u; cap += 4096u) {
        printf("%016" PRIx64 "\n", kr_hash_u64(0, cap));
        printf("%016" PRIx64 "\n", kr_hash_u64(0x0123456789abcdefULL, cap));
        printf("%016" PRIx64 "\n", kr_hash_u64((uint64_t)(int64_t)-1, cap));
    }
    printf("%016" PRIx64 "\n",
           kr_hash_u128((kr_u128)0x0123456789abcdefULL << 64 | 0xfedcba9876543210ULL, 0));

    uint64_t bytes = kr_hash_bytes(buf, 9), wide = kr_hash_u128(7, 8), small = kr_hash_u64(7, 8);
    if (kr_hash_key_bytes(buf, 9, 8) == bytes || kr_hash_u128(7, 16) == wide || kr_hash_u64(7, 16) == small) {
        fail("the size of the table is not used");
    }
    for (int i = 0; i < 3; i++) {
        kr_hash_keys = fixed;
        kr_hash_keys.sip[i & 1] = 1;
        if (kr_hash_bytes(buf, 9) == bytes || kr_hash_u128(7, 8) == wide) fail("part of the key is not used");
        kr_hash_keys = fixed;
        if (i == 0) kr_hash_keys.int_mul += (kr_u128)1 << 64;
        else if (i == 1) kr_hash_keys.int_add += 1;
        else kr_hash_keys.int_mix += 2;
        if (kr_hash_u64(7, 8) == small) fail("part of the integer key is not used");
    }
}

static void known(void) {
    uint8_t bytes[64];
    for (size_t i = 0; i < sizeof(bytes); i++) bytes[i] = (uint8_t)i;
    kr_hash_keys.sip[0] = 0x0706050403020100ULL;
    kr_hash_keys.sip[1] = 0x0f0e0d0c0b0a0908ULL;
    static const size_t lens[] = {0, 1, 7, 8, 15, 63};
    for (size_t i = 0; i < sizeof(lens) / sizeof(lens[0]); i++) {
        uint64_t hash = kr_hash_bytes(bytes, lens[i]);
        printf("%zu %016" PRIx64 "\n", lens[i], hash);
        /* The size of a table is mixed into the first half of the key. */
        kr_hash_keys.sip[0] ^= 4096u;
        if (kr_hash_key_bytes(bytes, lens[i], 4096u) != hash) fail("the size of the table is used in another way");
        kr_hash_keys.sip[0] ^= 4096u;
    }
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "key") == 0) {
        const uint8_t* raw = (const uint8_t*)&kr_hash_keys;
        for (size_t i = 0; i < sizeof(kr_hash_keys); i++) printf("%02x", raw[i]);
        printf("\n");
    } else if (strcmp(mode, "known") == 0) {
        known();
    } else if (strcmp(mode, "vectors") == 0) {
        vectors();
    } else if (strcmp(mode, "attack") == 0) {
        attack();
    } else {
        fprintf(stderr, "usage: hash_test key|known|vectors|attack\n");
        return 2;
    }
    return 0;
}
