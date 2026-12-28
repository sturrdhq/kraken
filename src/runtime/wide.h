/* ---- Division and multiplication of 128-bit numbers ----
 *
 * clang calls a function of its library for every division of them, also if it knows the divisor. Here, it takes two
 * multiplications to divide by a number of 64 bits: `by` moves up until its highest bit is set, and `turned` is
 * 2^128 / by - 2^64. Moeller and Granlund, "Improved Division by Invariant Integers", 2011.
 *
 * x86-64 has an instruction that divides 128 bits by 64. For large results, it is slower than this: a program that works
 * with remainders of a number just below 2^64 takes 4.8 microseconds for a step on an AMD and 5.9 on an Intel, and 7.3 and
 * 10.7 with it. */

/* Divides `high` and `low`, two halves of a number, with `high < by`. (Algorithm 4) */
KR_UNUSED static inline uint64_t kr_wide_turned(uint64_t high, uint64_t low, uint64_t by, uint64_t turned, uint64_t* rest) {
    const kr_u128 guess = (kr_u128)turned * high + (((kr_u128)high << 64) | low);
    uint64_t all = (uint64_t)(guess >> 64) + 1, left = low - all * by;
    if (left > (uint64_t)guess) {
        all--;
        left += by;
    }
    if (KR_UNLIKELY(left >= by)) {
        all++;
        left -= by;
    }
    *rest = left;
    return all;
}

/* Divides by a number that the compiler knows. It works out `turned`. */
KR_UNUSED static inline kr_u128 kr_wide_known(kr_u128 a, uint64_t by, uint64_t turned, kr_u128* rest) {
    const int up = __builtin_clzll(by);
    uint64_t high = (uint64_t)(a >> 64), low = (uint64_t)a, first = 0, left;
    /* Often there is nothing in the upper half. For a very large `by`, a sum of two numbers below it has something there half of
     * the time, and the processor can't foresee that. */
    if (up > 0 && high == 0) {
        *rest = low % by;
        return low / by;
    }
    /* The rest of a division is below `by`, and so is the upper half of the product of two of them. */
    if (high >= by) {
        first = high / by;
        high %= by;
    }
    high = high << up | (low >> 1 >> (63 - up));
    low <<= up;
    by <<= up;
#if defined(__x86_64__)
    /* The instruction is faster if its result has at most 32 bits, as in `a * small % by`. For a very large `by`, the question
     * alone costs more than that. */
    if (up > 0 && high < by >> 32) {
        uint64_t second;
        __asm__("divq %4" : "=a"(second), "=d"(left) : "a"(low), "d"(high), "r"(by) : "cc");
        *rest = left >> up;
        return (kr_u128)first << 64 | second;
    }
#endif
    const uint64_t second = kr_wide_turned(high, low, by, turned, &left);
    *rest = left >> up;
    return (kr_u128)first << 64 | second;
}

#if defined(__x86_64__)
/* For a `by` that only the running program knows, nothing was faster than the function of the library. */
KR_UNUSED static inline kr_u128 kr_div_sizes(kr_u128 a, kr_u128 b) { return a / b; }
KR_UNUSED static inline kr_u128 kr_rem_sizes(kr_u128 a, kr_u128 b) { return a % b; }
#else
/* The same for a `by` that only the running program knows. Its highest bit is set. */
KR_UNUSED static inline uint64_t kr_wide_step(uint64_t high, uint64_t low, uint64_t by, uint64_t* rest) {
    /* `turned` with a division of small numbers and a few multiplications. Each line has about twice as many right bits
     * as the one before. (Algorithm 2, which has a table instead of the division) */
    const uint64_t odd = by & 1u, half = (by >> 1) + odd, top = (by >> 24) + 1;
    const uint64_t a = 0x7fd00u / (uint32_t)(by >> 55);
    const uint64_t b = (a << 11) - (a * a * top >> 40) - 1;
    const uint64_t c = (b << 13) + (b * (((uint64_t)1 << 60) - b * top) >> 47);
    const uint64_t wrong = ((c >> 1) & (0 - odd)) - c * half;
    const uint64_t d = (uint64_t)(((kr_u128)c * wrong) >> 65) + (c << 31);
    const uint64_t turned = d - (uint64_t)(((kr_u128)d * by + by) >> 64) - by;
    return kr_wide_turned(high, low, by, turned, rest);
}

/* The upper 64 bits of a number after it has moved up by `up` bits, at most 63. */
KR_UNUSED static inline uint64_t kr_wide_top(kr_u128 a, int up) {
    return (uint64_t)(a >> 64) << up | ((uint64_t)a >> 1 >> (63 - up));
}

KR_UNUSED static inline kr_u128 kr_wide_any(kr_u128 a, kr_u128 b, kr_u128* rest) {
    uint64_t high = (uint64_t)(a >> 64), low = (uint64_t)a, left;
    const uint64_t b_high = (uint64_t)(b >> 64), by = (uint64_t)b;
    if (b_high == 0) {
        uint64_t first = 0;
        if (high >= by) {
            first = high / by;
            high %= by;
        }
        const int up = __builtin_clzll(by);
        const uint64_t second = kr_wide_step(kr_wide_top((kr_u128)high << 64 | low, up), low << up, by << up, &left);
        *rest = left >> up;
        return (kr_u128)first << 64 | second;
    }
    const int up = __builtin_clzll(b_high);
    uint64_t all = 0, part;
    /* If the result has at most 32 bits, dividing the upper 64 bits of `a` by the same part of `b` gives it, or one more.
     * Otherwise, dividing them by the upper 32 bits of `b` and one more gives its upper bits first, a little too small: what
     * is left of `a` is less than `6 << more` times `b`. (Rust's compiler-builtins, `impl_trifecta`) */
    int by_up;
    for (;;) {
        if (a < b) {
            *rest = a;
            return all;
        }
        by_up = __builtin_clzll((uint64_t)(a >> 64));
        const int more = up - by_up - 32;
        if (more < 0) break;
        part = kr_wide_top(a, by_up) / ((kr_wide_top(b, up) >> 32) + 1) << more;
        all += part;
        a -= part * b;
        if (more <= 28) {
            by_up = up - more - 3;
            break;
        }
    }
    part = kr_wide_top(a, by_up) / kr_wide_top(b, by_up);
    /* With one too many, the rest falls below 0, which is a very large number here. */
    a -= part * b;
    const bool is_over = a >= b;
    *rest = is_over ? a + b : a;
    return all + part - is_over;
}

/* Two functions, because a result in registers is faster than one behind a pointer. */
KR_UNUSED __attribute__((noinline)) static kr_u128 kr_wide_div(kr_u128 a, kr_u128 b) {
    kr_u128 rest;
    return kr_wide_any(a, b, &rest);
}

KR_UNUSED __attribute__((noinline)) static kr_u128 kr_wide_rem(kr_u128 a, kr_u128 b) {
    kr_u128 rest;
    kr_wide_any(a, b, &rest);
    return rest;
}

/* Most numbers fit into 64 bits. */
KR_UNUSED static inline kr_u128 kr_div_sizes(kr_u128 a, kr_u128 b) {
    if ((a | b) >> 64 == 0) return (uint64_t)a / (uint64_t)b;
    return kr_wide_div(a, b);
}

KR_UNUSED static inline kr_u128 kr_rem_sizes(kr_u128 a, kr_u128 b) {
    if ((a | b) >> 64 == 0) return (uint64_t)a % (uint64_t)b;
    return kr_wide_rem(a, b);
}
#endif

KR_UNUSED static inline kr_u128 kr_div_u128(kr_u128 a, kr_u128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    return kr_div_sizes(a, b);
}

KR_UNUSED static inline kr_u128 kr_rem_u128(kr_u128 a, kr_u128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    return kr_rem_sizes(a, b);
}

KR_UNUSED static inline kr_u128 kr_div_u128_known(kr_u128 a, uint64_t by, uint64_t turned) {
    kr_u128 rest;
    return kr_wide_known(a, by, turned, &rest);
}

KR_UNUSED static inline kr_u128 kr_rem_u128_known(kr_u128 a, uint64_t by, uint64_t turned) {
    kr_u128 rest;
    kr_wide_known(a, by, turned, &rest);
    return rest;
}

/* `a` or `-a`. The empty `__asm__` keeps the jump: in most programs, the processor can foresee the sign, and nothing has to
 * wait for it then. */
KR_UNUSED static inline kr_u128 kr_wide_negated(kr_u128 a, bool negative) {
    if (negative) {
        __asm__("");
        a = 0 - a;
    }
    return a;
}

KR_UNUSED static inline kr_i128 kr_div_i128(kr_i128 a, kr_i128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == KR_I128_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    const kr_u128 all = kr_div_sizes(kr_wide_negated((kr_u128)a, a < 0), kr_wide_negated((kr_u128)b, b < 0));
    return (kr_i128)kr_wide_negated(all, (a < 0) != (b < 0));
}

KR_UNUSED static inline kr_i128 kr_rem_i128(kr_i128 a, kr_i128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == KR_I128_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    const kr_u128 rest = kr_rem_sizes(kr_wide_negated((kr_u128)a, a < 0), kr_wide_negated((kr_u128)b, b < 0));
    return (kr_i128)kr_wide_negated(rest, a < 0);
}

/* `by` is the divisor without its sign. */
KR_UNUSED static inline kr_i128 kr_div_i128_known(kr_i128 a, uint64_t by, uint64_t turned, bool negative) {
    const kr_u128 all = kr_div_u128_known(kr_wide_negated((kr_u128)a, a < 0), by, turned);
    return (kr_i128)kr_wide_negated(all, (a < 0) != negative);
}

KR_UNUSED static inline kr_i128 kr_rem_i128_known(kr_i128 a, uint64_t by, uint64_t turned) {
    const kr_u128 rest = kr_rem_u128_known(kr_wide_negated((kr_u128)a, a < 0), by, turned);
    return (kr_i128)kr_wide_negated(rest, a < 0);
}

KR_UNUSED static inline bool kr_mul_ovf_u128(kr_u128 a, kr_u128 b, kr_u128* out) { return __builtin_mul_overflow(a, b, out); }

/* clang would call a function for the builtin with signs, and not every system has it. This one calls no other function: it
 * is also the check in `--debug`, where each call takes time. */
KR_UNUSED static inline bool kr_mul_ovf_i128(kr_i128 a, kr_i128 b, kr_i128* out) {
    if ((kr_i128)(int64_t)a == a && (kr_i128)(int64_t)b == b) {
        *out = (kr_i128)(int64_t)a * (int64_t)b;
        return false;
    }
    const bool negative = (a < 0) != (b < 0);
    const kr_u128 a_size = a < 0 ? 0 - (kr_u128)a : (kr_u128)a, b_size = b < 0 ? 0 - (kr_u128)b : (kr_u128)b;
    kr_u128 all;
    const bool is_over = __builtin_mul_overflow(a_size, b_size, &all);
    *out = (kr_i128)(negative ? 0 - all : all);
    return is_over || all > (kr_u128)KR_I128_MAX + negative;
}
