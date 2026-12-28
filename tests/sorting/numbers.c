/* The sort of sort_numbers.h against `qsort`, for every type: random lists of every length, few different values, in order,
 * nearly in order, and the largest and smallest numbers. tests/radix_sort.rs puts it behind the C code of a program that sorts
 * a list of each type, so it checks exactly what a program gets. */
static uint64_t seed = 7;
static uint64_t next(void) {
    seed = seed * 6364136223846793005u + 1442695040888963407u;
    return seed >> 20 ^ seed << 40;
}
static kr_u128 wide(void) { return (kr_u128)next() << 64 | next(); }
/* For a list of the kind `how`. */
static kr_u128 bits(int how, size_t i, size_t n) {
    switch (how) {
        case 0: return wide();
        case 1: return next() % 16;
        case 2: return i;
        case 3: return n - i;
        case 4: return i + 2 < n ? i + 9 : next() % (n + 9);
        case 5: return (kr_u128)0 - 5 + next() % 16;
        case 6: return next() % 2 ? wide() : (kr_u128)1 << 127;
        /* Small ones and a few huge ones, every size, and blocks of the same. */
        case 7: return next() % 100 ? next() % 1000 : wide();
        case 8: return wide() >> next() % 128;
        case 9: return i / 1000 % 7 * 1000003;
        case 10: return (kr_u128)0 - 500000 + next() % 1000000;
        case 11: return (n - i) / 3;
        /* Only the last digit differs, and the others aren't 0. */
        case 12: return 1000003 * 256 + next() % 200;
        /* The 32 keys that the sort looks at first differ in the highest bit and hide that others differ too. */
        case 13: return n < 32 || i % (n / 32) ? wide() : i / (n / 32) % 2 ? ((kr_u128)1 << 127) + (1ull << 63) + (1u << 31) + 3 : 3;
        default: return 7;
    }
}

/* Every length up to 300, a few up to MOST, and one that the radix sort has to split. Every second list has a number of its own
 * right before it and after it. Both have to stay, and the sort must not take them for a part of the list. The others are alone
 * in their memory, where the address checker sees a step too far. */
#define CHECK(NAME, T, FROM_BITS, SORT, MOST) \
    static int cmp_##NAME(const void* a, const void* b) { T x = *(const T*)a, y = *(const T*)b; return (y < x) - (x < y); } \
    static void check_##NAME(void) { \
        for (size_t n = 0; n <= MOST; n += n < 300 ? 1 : n < 6000 ? 1097 : 94000) for (int how = 0; how < 15; how++) for (int again = 0; again < (n < 40 ? 6 : 1); again++) { \
            size_t beside = n > 0 && (n + (size_t)again) % 2; \
            T* all = malloc((n + 2 * beside) * sizeof(T) + 1); T* v = all + beside; T* w = malloc((n + 1) * sizeof(T)); T before = 0, after = 0; \
            for (size_t i = 0; i < n; i++) { kr_u128 b = bits(how, i, n); v[i] = FROM_BITS; } \
            if (beside) { v[-1] = before = v[next() % n]; v[n] = after = v[next() % n]; } \
            memcpy(w, v, n * sizeof(T)); \
            qsort(w, n, sizeof(T), cmp_##NAME); \
            SORT; \
            for (size_t i = 0; i < n; i++) if (v[i] != w[i]) { printf("wrong: " #NAME ", %zu items, kind %d, at %zu\n", n, how, i); exit(1); } \
            if (beside && (v[-1] != before || v[n] != after)) { printf("wrong: " #NAME ", %zu items, kind %d, beside the list\n", n, how); exit(1); } \
            free(all); free(w); \
        } \
    }
#define SHORT(NAME, T) CHECK(NAME, T, (T)b, kr_sort_short_##NAME(v, n), 255)
#define ALL(NAME, T, FROM_BITS) CHECK(NAME, T, FROM_BITS, kr_sort_##NAME(v, n), 102000)
SHORT(i8, int8_t)
SHORT(u8, uint8_t)
SHORT(i16, int16_t)
SHORT(u16, uint16_t)
ALL(i32, int32_t, (int32_t)b)
ALL(u32, uint32_t, (uint32_t)b)
ALL(i64, int64_t, (int64_t)b)
ALL(u64, uint64_t, (uint64_t)b)
ALL(isize, ptrdiff_t, (ptrdiff_t)b)
ALL(usize, size_t, (size_t)b)
ALL(char, uint32_t, (uint32_t)b % 0x110000)
ALL(i128, kr_i128, (kr_i128)b)
ALL(u128, kr_u128, b)
static double double_of(kr_u128 b) {
    if (b % 11 == 0) return b % 2 ? INFINITY : -INFINITY;
    if (b % 7 == 0) return b % 2 ? 0.0 : -0.0;
    return b % 5 == 0 ? DBL_MIN / 4 * (double)(int8_t)b : (double)(int64_t)b / 10;
}
ALL(f64, double, double_of(b))
ALL(f32, float, (float)double_of(b))
/* All below 0, where the bits of floats are in the wrong order, and all above. */
CHECK(f64_below, double, -1.5 - (double)(b % 100000), kr_sort_f64(v, n), 6000)
CHECK(f64_above, double, 1.5 + (double)(b % 100000), kr_sort_f64(v, n), 6000)
CHECK(i64_below, int64_t, -1 - (int64_t)(b >> 65), kr_sort_i64(v, n), 6000)
/* Ways that a list seldom takes. */
CHECK(quick, uint64_t, (uint64_t)b, kr_sort_keys_64((kr_key64*)v, n), 102000)
CHECK(heap, uint64_t, (uint64_t)b, kr_sort_heap_64((kr_key64*)v, n), 6000)
CHECK(heap_32, uint32_t, (uint32_t)b, kr_sort_heap_32((kr_key32*)v, n), 6000)
CHECK(heap_128, kr_u128, b, kr_sort_heap_128(v, n), 6000)
static uint64_t other[65536];
CHECK(radix, uint64_t, (uint64_t)b, if (n > 0) kr_radix_64((kr_key64*)v, (kr_key64*)other, n, ~(kr_key64)0), 102000)

/* The nans go to the end, and all of them and all others are still there. */
static void check_nans(void) {
    for (size_t n = 0; n < 1200; n += 7) for (unsigned often = 1; often < 5; often++) {
        double* v = malloc((n + 1) * sizeof(double));
        double sum = 0;
        size_t nans = 0;
        for (size_t i = 0; i < n; i++) {
            v[i] = next() % often == 0 ? NAN : (double)(next() % 1000) - 500;
            if (isnan(v[i])) nans++;
            else sum += v[i] * v[i] + v[i];
        }
        kr_sort_f64(v, n);
        for (size_t i = 0; i < n; i++) {
            if (isnan(v[i]) != (i >= n - nans) || (i > 0 && v[i] < v[i - 1])) { printf("wrong: nans, %zu items, at %zu\n", n, i); exit(1); }
            if (!isnan(v[i])) sum -= v[i] * v[i] + v[i];
        }
        if (sum != 0) { printf("wrong: nans, %zu items, others are lost\n", n); exit(1); }
        free(v);
    }
}
int main(void) {
    check_i8(); check_u8(); check_i16(); check_u16(); check_i32(); check_u32(); check_i64(); check_u64(); check_isize(); check_usize();
    check_char(); check_i128(); check_u128(); check_f32(); check_f64(); check_quick(); check_heap(); check_heap_32(); check_heap_128();
    check_radix(); check_f64_below(); check_f64_above(); check_i64_below(); check_nans();
    puts("right");
}
