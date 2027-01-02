/* Decimal numbers to text and back. `kr_fmt_f64`, `kr_fmt_f32` and `kr_parse_float` start here.
 *
 * To text: the way of Raffaello Giulietti, "The Schubfach way to render doubles" (2021). To a number: the way of
 * Daniel Lemire, "Number Parsing at a Gigabyte per Second" (2021), and why it never fails with up to 19 digits:
 * Noble Mushtak and Daniel Lemire, "Fast Number Parsing Without Fallback" (2023). Both need the highest 128 bits
 * of a power of ten. A table of all 667 takes 10 KB. These two take 824 bytes, and multiplying one of each gives
 * every power exactly. scripts/runtime/float_powers.py makes them, and a test in std_tests.rs checks every power. */

/* The highest 64 bits of 10^0 to 10^27. That is all of their bits. */
KR_UNUSED static const uint64_t kr_small_powers[28] = {
    0x8000000000000000, 0xa000000000000000, 0xc800000000000000, 0xfa00000000000000,
    0x9c40000000000000, 0xc350000000000000, 0xf424000000000000, 0x9896800000000000,
    0xbebc200000000000, 0xee6b280000000000, 0x9502f90000000000, 0xba43b74000000000,
    0xe8d4a51000000000, 0x9184e72a00000000, 0xb5e620f480000000, 0xe35fa931a0000000,
    0x8e1bc9bf04000000, 0xb1a2bc2ec5000000, 0xde0b6b3a76400000, 0x8ac7230489e80000,
    0xad78ebc5ac620000, 0xd8d726b7177a8000, 0x878678326eac9000, 0xa968163f0a57b400,
    0xd3c21bcecceda100, 0x84595161401484a0, 0xa56fa5b99019a5c8, 0xcecb8f27f4200f3a,
};

/* The highest 192 bits of every 28th power of ten, highest part first. */
KR_UNUSED static const uint64_t kr_large_powers[25][3] = {
    {0xe1afa13afbd14d6d, 0x82189c09a3a1ec21, 0x7a43516213c7e04c}, /* 10^-364 */
    {0xe3e27a444d8d98b7, 0xfd1b1b2308169b25, 0x363b1f2c568dc3e2}, /* 10^-336 */
    {0xe61acf033d1a45df, 0x6fb92487298e33bd, 0xadd7728c20b99bd1}, /* 10^-308 */
    {0xe858ad248f5c22c9, 0xd1b3400f8f9cff68, 0xf910f9f648232f14}, /* 10^-280 */
    {0xea9c227723ee8bcb, 0x465e15a979c1cadc, 0x0a0ce827eac11f2d}, /* 10^-252 */
    {0xece53cec4a314ebd, 0xa4f8bf5635246428, 0x4609ac5c7899ca36}, /* 10^-224 */
    {0xef340a98172aace4, 0x86fb897116c87c34, 0x9c39c1da4c49278d}, /* 10^-196 */
    {0xf18899b1bc3f8ca1, 0xdc44e6c3cb279ac1, 0xf80f36174730ca34}, /* 10^-168 */
    {0xf3e2f893dec3f126, 0x5a89dba3c3efccfa, 0xd8ecb58659be9c90}, /* 10^-140 */
    {0xf64335bcf065d37d, 0x4d4617b5ff4a16d5, 0xaa09501d5954a559}, /* 10^-112 */
    {0xf8a95fcf88747d94, 0x75a44c6397ce912a, 0x33cca6c06b07b74d}, /* 10^-84 */
    {0xfb158592be068d2e, 0xeed6e2f0f0d56712, 0xac2e4f162cfad40a}, /* 10^-56 */
    {0xfd87b5f28300ca0d, 0x8bca9d6e188853fc, 0x76dcb60081ce0fa5}, /* 10^-28 */
    {0x8000000000000000, 0x0000000000000000, 0x0000000000000000}, /* 10^0 */
    {0x813f3978f8940984, 0x4000000000000000, 0x0000000000000000}, /* 10^28 */
    {0x82818f1281ed449f, 0xbff8f10e7a8921a4, 0x2000000000000000}, /* 10^56 */
    {0x83c7088e1aab65db, 0x792667c6da79e0fa, 0x0861d3ee22d1cc53}, /* 10^84 */
    {0x850fadc09923329e, 0x03e2cf6bc604ddb0, 0x74a7ef0198791097}, /* 10^112 */
    {0x865b86925b9bc5c2, 0x0b8a2392ba45a9b2, 0x5c6658d409fb8bf7}, /* 10^140 */
    {0x87aa9aff79042286, 0x90fb44d2f05d0842, 0xfb118fc9c217a1d2}, /* 10^168 */
    {0x88fcf317f22241e2, 0x441fece3bdf81f03, 0x12f274928400100d}, /* 10^196 */
    {0x8a5296ffe33cc92f, 0x82bd6b70d99aaa6f, 0xbc10c5c5cda97c8d}, /* 10^224 */
    {0x8bab8eefb6409c1a, 0x1ad089b6c2f7548e, 0x25c7b885ba466e37}, /* 10^252 */
    {0x8d07e33455637eb2, 0xdb0b487b6423e1e8, 0x7ec63730f500b406}, /* 10^280 */
    {0x8e679c2f5e44ff8f, 0x570f09eaa7ea7648, 0x5961db50c6d2b886}, /* 10^308 */
};

typedef struct KrPower {
    uint64_t high, low;
} KrPower;

/* The highest 128 bits of 10^power, rounded down. `power` is from -342 to 324. */
KR_UNUSED static inline KrPower kr_power_of_ten(int power) {
    unsigned at = (unsigned)(power + 13 * 28);
    const uint64_t* large = kr_large_powers[at / 28u];
    uint64_t small = kr_small_powers[at % 28u];
    kr_u128 rest = (kr_u128)large[1] * small + (uint64_t)(((kr_u128)large[2] * small) >> 64);
    kr_u128 all = (kr_u128)large[0] * small + (uint64_t)(rest >> 64);
    if (all >> 127 == 0) all = all << 1 | (uint64_t)rest >> 63;
    return (KrPower){(uint64_t)(all >> 64), (uint64_t)all};
}

/* The position of the highest bit of 10^power, which is the logarithm to the base 2, rounded down. */
KR_UNUSED static inline int kr_log2_of_ten(int power) {
    return (power * 1741647) >> 19;
}

/* ---- To text ---- */

/* The number is digits * 10^power. */
typedef struct KrDecimal {
    uint64_t digits;
    int power;
} KrDecimal;

/* number * power / 2^128, rounded down. If something was cut off, the lowest bit is 1. So a comparison with an
 * even number is still right. */
KR_UNUSED static inline uint64_t kr_scale(KrPower power, uint64_t number) {
    kr_u128 all = (kr_u128)power.high * number + (uint64_t)(((kr_u128)power.low * number) >> 64);
    return (uint64_t)(all >> 64) | ((uint64_t)all > 1u);
}

/* The shortest decimal number that is closer to m * 2^e than to any other float, and of these the closest one.
 * If two are equally close, it is the one with an even last digit. `below_is_closer` is for a power of two: the
 * float below it is only half as far away as the one above. */
KR_UNUSED KR_NOINLINE static KrDecimal kr_shortest_exact(uint64_t m, int e, bool below_is_closer) {
    /* 10^k is just below the distance between two floats. */
    int k = (int)(((int64_t)e * 1262611 - (below_is_closer ? 524031 : 0)) >> 22);
    int shift = e + kr_log2_of_ten(-k) + 1;
    /* Rounded up. For a power that is exact, this adds too little to change a result of `kr_scale`. */
    KrPower power = kr_power_of_ten(-k);
    power.low++;
    power.high += power.low == 0;
    /* Four times the number, and four times the ends of what still reads back as this float. The ends belong to
     * it if m is even, because reading rounds to an even m. */
    uint64_t odd = m & 1u;
    uint64_t value = kr_scale(power, (4u * m) << shift);
    uint64_t low = kr_scale(power, (4u * m - 2u + below_is_closer) << shift) + odd;
    uint64_t high = kr_scale(power, (4u * m + 2u) << shift) - odd;
    uint64_t digits = value / 4u;
    if (digits >= 10u) { /* one digit less */
        uint64_t less = digits / 10u;
        bool down = low <= 40u * less;
        bool up = 40u * less + 40u <= high;
        if (down != up) return (KrDecimal){less + up, k + 1};
    }
    bool down = low <= 4u * digits;
    bool up = 4u * digits + 4u <= high;
    if (down != up) return (KrDecimal){digits + up, k};
    uint64_t middle = 4u * digits + 2u;
    return (KrDecimal){digits + (value > middle || (value == middle && digits % 2u == 1u)), k};
}

/* The same for m from 2^23 to 2^53, if the float below isn't closer. In nearly all cases 64 bits are enough to see on
 * which side of an end a number is. If not, `kr_shortest_exact` looks at all of them. */
KR_UNUSED static inline KrDecimal kr_shortest(uint64_t m, int e) {
    int k = (int)(((int64_t)e * 1262611) >> 22);
    /* 10^-k, as in `kr_power_of_ten`, but the highest bit can be 0. */
    unsigned at = (unsigned)(13 * 28 - k);
    int small_power = (int)(at % 28u);
    const uint64_t* large = kr_large_powers[at / 28u];
    uint64_t small = kr_small_powers[small_power];
    kr_u128 rest = (kr_u128)large[1] * small + (uint64_t)(((kr_u128)large[2] * small) >> 64);
    kr_u128 power = (kr_u128)large[0] * small + (uint64_t)(rest >> 64);
    uint64_t high = (uint64_t)(power >> 64);
    int shift = e + 2 + kr_log2_of_ten(-k - small_power) + kr_log2_of_ten(small_power); /* from 1 to 5 */
    /* m * 2^e / 10^k: a whole number, and 64 bits after the point. */
    uint64_t number = m << shift;
    kr_u128 all = (kr_u128)high * number + (uint64_t)(((kr_u128)(uint64_t)power * number) >> 64);
    uint64_t digits = (uint64_t)(all >> 64);
    uint64_t fraction = (uint64_t)all;
    /* How far it is to the multiples of ten below and above, and to the ends, with 60 bits after the point. */
    uint64_t tens = digits / 10u * 10u;
    uint64_t below = (digits - tens) << 60 | fraction >> 4;
    uint64_t above = (UINT64_C(10) << 60) - below;
    uint64_t end = high >> (5 - shift);
    if (KR_UNLIKELY(below - end + 2u <= 4u || above - end + 2u <= 4u || fraction - (UINT64_C(1) << 63) + 2u <= 4u)) {
        return kr_shortest_exact(m, e, false);
    }
    digits += fraction >> 63;
    if (below < end) digits = tens;
    if (above < end) digits = tens + 10u;
    return (KrDecimal){digits, k};
}

/* Writes a number that isn't 0 and has at most 17 digits. From 0.00001 up to 10^`whole`, there is no `e`. Each copy has
 * a fixed size, and what is too much of it gets written over or isn't counted. */
KR_UNUSED static size_t kr_fmt_decimal(KrDecimal d, bool negative, int whole, uint8_t* out) {
    while (d.digits < UINT64_C(1000000000000000)) {
        d.digits *= 10u;
        d.power--;
    }
    /* Now it has 16 or 17 digits. */
    uint32_t upper = (uint32_t)(d.digits / 100000000u);
    uint32_t lower = (uint32_t)(d.digits % 100000000u);
    uint8_t first = (uint8_t)(upper / 100000000u);
    int has_first = first != 0;
    KrTwoLongs digits = kr_sixteen_digits(upper % 100000000u, lower);
    KrTwoLongs text = digits | UINT64_C(0x3030303030303030);
    int count = has_first; /* without the zeros at the end */
    if (digits[1] != 0) {
        count += 16 - __builtin_clzll(digits[1]) / 8;
    } else if (digits[0] != 0) {
        count += 8 - __builtin_clzll(digits[0]) / 8;
    }
    int exponent = d.power + 15 + has_first; /* of the first digit */

    uint8_t* at = out;
    *at = '-';
    at += negative;
    if (exponent >= -5 && (exponent < whole || exponent < count)) {
        if (exponent < 0) {
            memcpy(at, "0.000000", 8);
            at += 1 - exponent;
        }
        *at = (uint8_t)('0' + first);
        memcpy(at + has_first, &text, 16);
        int before = exponent + 1;
        if (exponent < 0 || count <= before) return (size_t)(at - out) + (size_t)(exponent < 0 ? count : before);
        at += before;
        memmove(at + 1, at, 16);
        *at = '.';
        return (size_t)(at - out) + (size_t)(count - before) + 1u;
    }
    at[1] = (uint8_t)('0' + first);
    memcpy(at + 1 + has_first, &text, 16);
    at[0] = at[1];
    at[1] = '.';
    at += count > 1 ? count + 1 : 1;
    *at++ = 'e';
    *at++ = exponent < 0 ? '-' : '+';
    unsigned size = (unsigned)(exponent < 0 ? -exponent : exponent);
    if (size >= 100u) *at++ = (uint8_t)('0' + size / 100u);
    *at++ = (uint8_t)('0' + size / 10u % 10u);
    *at++ = (uint8_t)('0' + size % 10u);
    return (size_t)(at - out);
}

/* inf, nan, and 0. */
KR_UNUSED static size_t kr_fmt_special(double v, uint8_t* out) {
    if (isnan(v)) return kr_fmt_text("nan", out);
    if (isinf(v)) return kr_fmt_text(v < 0 ? "-inf" : "inf", out);
    return kr_fmt_text(signbit(v) ? "-0" : "0", out);
}

/* The shortest text that reads back as the same number. */
KR_UNUSED static size_t kr_fmt_f64(double v, uint8_t* out) {
    if (KR_UNLIKELY(!isfinite(v) || v == 0)) return kr_fmt_special(v, out);
    uint64_t bits;
    memcpy(&bits, &v, sizeof(bits));
    bool negative = bits >> 63 != 0;
    double size = fabs(v);
    /* A whole number has all of its digits. */
    if (size < 1e16 && size == (double)(uint64_t)size) {
        out[0] = '-';
        return negative + kr_fmt_u64((uint64_t)size, out + negative);
    }
    uint64_t m = bits & ((UINT64_C(1) << 52) - 1u);
    int e = (int)(bits >> 52 & 0x7ffu);
    KrDecimal d;
    if (KR_LIKELY(m != 0 && e != 0)) {
        d = kr_shortest(m | UINT64_C(1) << 52, e - 1075);
    } else {
        d = kr_shortest_exact(e == 0 ? m : UINT64_C(1) << 52, e == 0 ? -1074 : e - 1075, e > 1);
    }
    return kr_fmt_decimal(d, negative, 16, out);
}

/* The digits of a float that is finite and not 0, without its sign. They are at most 9. */
KR_UNUSED static inline KrDecimal kr_shortest_f32(float v) {
    uint32_t bits;
    memcpy(&bits, &v, sizeof(bits));
    uint32_t m = bits & ((1u << 23) - 1u);
    int e = (int)(bits >> 23 & 0xffu);
    if (KR_LIKELY(m != 0 && e != 0)) return kr_shortest(m | 1u << 23, e - 150);
    return kr_shortest_exact(e == 0 ? m : 1u << 23, e == 0 ? -149 : e - 150, e > 1);
}

KR_UNUSED static size_t kr_fmt_f32(float v, uint8_t* out) {
    if (KR_UNLIKELY(!isfinite(v) || v == 0)) return kr_fmt_special((double)v, out);
    bool negative = signbit(v) != 0;
    float size = fabsf(v);
    if (size < 1e8f && size == (float)(uint32_t)size) {
        out[0] = '-';
        return negative + kr_fmt_u64((uint32_t)size, out + negative);
    }
    KrDecimal d = kr_shortest_f32(v);
    /* It has at most 9 digits, and `kr_fmt_decimal` wants 16 or 17. */
    return kr_fmt_decimal((KrDecimal){d.digits * 100000000u, d.power - 8}, negative, 8, out);
}
