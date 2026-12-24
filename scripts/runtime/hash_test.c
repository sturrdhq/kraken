/* Checks the map hashing in src/runtime.rs.
 *
 *   hash_test key        print this run's random keys
 *   hash_test known      print hashes made with the key 00 01 .. 0f
 *   hash_test vectors    print hashes made with fixed keys, so a second
 *                        implementation can check them
 *   hash_test attack     check that keys built to clash end up spread out
 */
#include "kraken_rt.h"

#define ATTACK_KEYS 2500u
#define TABLE_SIZE 4096u
/* Keys that land at random need far fewer steps than this at this fill level.
 * Keys that all clash need about 2500. */
#define MAX_STEPS 400u

static void fail(const char* what) {
    fprintf(stderr, "FAILED: %s\n", what);
    exit(1);
}

/* The most steps any one key takes to find a free slot. */
static size_t worst_steps(const uint64_t* hashes, size_t n) {
    static bool used[TABLE_SIZE];
    memset(used, 0, sizeof(used));
    size_t worst = 0;
    for (size_t i = 0; i < n; i++) {
        size_t idx = (size_t)hashes[i] & (TABLE_SIZE - 1u);
        size_t steps = 1;
        while (used[idx]) {
            idx = (idx + 1u) & (TABLE_SIZE - 1u);
            steps++;
        }
        used[idx] = true;
        if (steps > worst) worst = steps;
    }
    return worst;
}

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

static void report(const char* name, size_t before, size_t now) {
    printf("%-44s old hash %4zu steps, now %3zu\n", name, before, now);
    if (before < ATTACK_KEYS) fail("the attack keys do not clash under the old hash");
    if (now > MAX_STEPS) fail("the attack keys still clash");
}

static void attack(void) {
    static uint64_t before[ATTACK_KEYS], now[ATTACK_KEYS];

    for (size_t i = 0; i < ATTACK_KEYS; i++) {
        uint64_t key = undo_old_int_hash((uint64_t)i << 32);
        before[i] = old_int_hash(key);
        now[i] = kr_hash_u64(key);
    }
    report("integers built to clash", worst_steps(before, ATTACK_KEYS), worst_steps(now, ATTACK_KEYS));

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
            now[found++] = kr_hash_bytes((const uint8_t*)key, len + sizeof(tail));
        }
    }
    report("strings built to clash", worst_steps(before, ATTACK_KEYS), worst_steps(now, ATTACK_KEYS));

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
        now[i] = kr_hash_bytes(key, sizeof(key));
    }
    report("strings that clash for any FNV-1a seed", worst_steps(before, ATTACK_KEYS), worst_steps(now, ATTACK_KEYS));
}

static void vectors(void) {
    KrHashKeys fixed = {
        {0, 0},
        (kr_u128)0x9e3779b97f4a7c15ULL << 64 | 0xf39cc0605cedc835ULL,
        (kr_u128)0x8000000000000000ULL << 64 | 0xffffffffffffffffULL,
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
    printf("%016" PRIx64 "\n", kr_hash_u64(0));
    printf("%016" PRIx64 "\n", kr_hash_u64(0x0123456789abcdefULL));
    printf("%016" PRIx64 "\n", kr_hash_u64((uint64_t)(int64_t)-1));
    printf("%016" PRIx64 "\n",
           kr_hash_u128((kr_u128)0x0123456789abcdefULL << 64 | 0xfedcba9876543210ULL));

    uint64_t bytes = kr_hash_bytes(buf, 9), wide = kr_hash_u128(7), small = kr_hash_u64(7);
    for (int i = 0; i < 2; i++) {
        kr_hash_keys = fixed;
        kr_hash_keys.sip[i] = 1;
        if (kr_hash_bytes(buf, 9) == bytes || kr_hash_u128(7) == wide) fail("part of the key is not used");
        kr_hash_keys = fixed;
        if (i == 0) kr_hash_keys.int_mul += (kr_u128)1 << 64;
        else kr_hash_keys.int_add += (kr_u128)1 << 64;
        if (kr_hash_u64(7) == small) fail("part of the integer key is not used");
    }
}

static void known(void) {
    uint8_t bytes[64];
    for (size_t i = 0; i < sizeof(bytes); i++) bytes[i] = (uint8_t)i;
    kr_hash_keys.sip[0] = 0x0706050403020100ULL;
    kr_hash_keys.sip[1] = 0x0f0e0d0c0b0a0908ULL;
    static const size_t lens[] = {0, 1, 7, 8, 15, 63};
    for (size_t i = 0; i < sizeof(lens) / sizeof(lens[0]); i++) {
        printf("%zu %016" PRIx64 "\n", lens[i], kr_hash_bytes(bytes, lens[i]));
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
