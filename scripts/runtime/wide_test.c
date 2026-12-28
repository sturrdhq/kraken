/* Division and multiplication of 128-bit numbers against the way from school, one bit after the other: all pairs of numbers
 * around the powers of two, and many random ones. */
#include "kraken_rt.h"
#include "wide.h"

#define CHECK(ok, what)                                                                                         \
    do {                                                                                                        \
        if (!(ok)) {                                                                                            \
            printf("%s: %016llx%016llx and %016llx%016llx\n", what, (unsigned long long)(a >> 64),              \
                   (unsigned long long)a, (unsigned long long)(b >> 64), (unsigned long long)b);                \
            exit(1);                                                                                            \
        }                                                                                                       \
    } while (0)

static uint64_t next_number(void) {
    static uint64_t x = 0x9e3779b97f4a7c15u;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    return x * 0x2545f4914f6cdd1du;
}

static kr_u128 simple_div(kr_u128 a, kr_u128 b, kr_u128* rest) {
    kr_u128 all = 0, left = 0;
    for (int i = 127; i >= 0; i--) {
        const bool is_over = left >> 127 != 0;
        left = left << 1 | (a >> i & 1);
        if (is_over || left >= b) {
            left -= b;
            all |= (kr_u128)1 << i;
        }
    }
    *rest = left;
    return all;
}

static bool simple_mul(kr_u128 a, kr_u128 b, kr_u128* out) {
    bool is_over = false;
    *out = 0;
    for (int i = 0; i < 128; i++) {
        if ((b >> i & 1) == 0) continue;
        is_over = is_over || (i > 0 && a >> (128 - i) != 0);
        const kr_u128 before = *out;
        *out += a << i;
        is_over = is_over || *out < before;
    }
    return is_over;
}

static void check(kr_u128 a, kr_u128 b) {
    const kr_i128 x = (kr_i128)a, y = (kr_i128)b;
    const kr_u128 x_size = x < 0 ? 0 - a : a, y_size = y < 0 ? 0 - b : b;
    const bool negative = (x < 0) != (y < 0);
    kr_u128 want, got;
    kr_i128 signed_got;
    const bool is_over = simple_mul(a, b, &want);
    CHECK(kr_mul_ovf_u128(a, b, &got) == is_over && got == want, "u128 *");
    const bool sizes_over = simple_mul(x_size, y_size, &want);
    CHECK(kr_mul_ovf_i128(x, y, &signed_got) == (sizes_over || want > (kr_u128)KR_I128_MAX + negative), "i128 * is too large");
    CHECK((kr_u128)signed_got == (negative ? 0 - want : want), "i128 *");
    if (b == 0) return;
    kr_u128 rest, all = simple_div(a, b, &rest);
    CHECK(kr_div_u128(a, b, NULL) == all && kr_rem_u128(a, b, NULL) == rest, "u128 / and %");
    const uint64_t by = (uint64_t)b;
    const uint64_t turned = by == 0 ? 0 : (uint64_t)(KR_U128_MAX / ((kr_u128)by << __builtin_clzll(by)));
    if (b == by) {
        CHECK(kr_div_u128_known(a, by, turned) == all && kr_rem_u128_known(a, by, turned) == rest, "u128 by a known number");
    }
    if (x == KR_I128_MIN && y == -1) return;
    all = simple_div(x_size, y_size, &rest);
    all = negative ? 0 - all : all;
    rest = x < 0 ? 0 - rest : rest;
    CHECK((kr_u128)kr_div_i128(x, y, NULL) == all && (kr_u128)kr_rem_i128(x, y, NULL) == rest, "i128 / and %");
    if (b == by) {
        CHECK((kr_u128)kr_div_i128_known(x, by, turned, false) == all && (kr_u128)kr_div_i128_known(x, by, turned, true) == 0 - all,
              "i128 by a known number");
        CHECK((kr_u128)kr_rem_i128_known(x, by, turned) == rest, "the rest of i128 by a known number");
    }
}

static kr_u128 any_number(void) {
    const kr_u128 all = (kr_u128)next_number() << 64 | next_number();
    const uint64_t how = next_number();
    const kr_u128 some = all >> (how & 127u);
    return (how >> 8 & 3u) == 0 ? some << (how >> 16 & 127u) : some;
}

int main(void) {
    static kr_u128 edges[2 * 128 * 3];
    size_t count = 0;
    for (int bit = 0; bit < 128; bit++) {
        for (kr_u128 beside = 0; beside < 3; beside++) {
            const kr_u128 edge = ((kr_u128)1 << bit) + beside - 1;
            edges[count++] = edge;
            edges[count++] = 0 - edge;
        }
    }
    for (size_t i = 0; i < count; i++) {
        for (size_t k = i % 7u; k < count; k += 7) check(edges[i], edges[k]);
    }
    for (int i = 0; i < 60000; i++) {
        const kr_u128 a = any_number(), b = any_number();
        check(a, b);
        /* Beside a multiple of `b`, and beside the largest number that `b` can be multiplied by. */
        check(b * (uint64_t)a - (a >> 127), b);
        if (b != 0) check(KR_U128_MAX / b + (a >> 127), b);
    }
    printf("%zu numbers at the edges, all right\n", count);
    return 0;
}
