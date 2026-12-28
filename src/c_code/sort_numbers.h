/* `sort` for numbers and `char`. radix_sort.rs fills in these parts, the first ones for keys of 32, 64 and 128 bits, with KEY_K and
 * the ending _K, and the others for each type, with ITEM_X, KEY_X and the ending _X. (Lists of 256 or more numbers of 1 or 2
 * bytes are counted, in radix_sort.rs.)
 *
 * Each number becomes a key: an unsigned number with the same order. Equal keys are the same number, so nobody sees which of
 * them comes first, and one sort fits every type. Only 0.0 and -0.0 are equal and have different keys: -0.0 comes first then,
 * but a list that is in order already stays as it is. So a program can't count on their order, as in Rust.
 *
 * Up to 16 keys go through a sorting network. That compares the same places every time, so nothing depends on a guess of the
 * processor. Missing keys are filled up with the largest one. Up to 32 are two networks and a merge, and above that it is the
 * quicksort of Rust's unstable sort. From 256 on, a radix sort takes over where it is faster. */
#define KR_ORDER_K(a, b) { KEY_K x = a, y = b; a = y < x ? y : x; b = y < x ? x : y; }
#define KR_NET_4_K(a, b, c, d) \
    KR_ORDER_K(a, c) KR_ORDER_K(b, d) KR_ORDER_K(a, b) KR_ORDER_K(c, d) KR_ORDER_K(b, c)
#define KR_NET_8_K(a, b, c, d, e, f, g, h) \
    KR_ORDER_K(a, c) KR_ORDER_K(b, d) KR_ORDER_K(e, g) KR_ORDER_K(f, h) KR_ORDER_K(a, e) KR_ORDER_K(b, f) KR_ORDER_K(c, g) \
    KR_ORDER_K(d, h) KR_ORDER_K(a, b) KR_ORDER_K(c, d) KR_ORDER_K(e, f) KR_ORDER_K(g, h) KR_ORDER_K(c, e) KR_ORDER_K(d, f) \
    KR_ORDER_K(b, e) KR_ORDER_K(d, g) KR_ORDER_K(b, c) KR_ORDER_K(d, e) KR_ORDER_K(f, g)
KR_UNUSED static void kr_net_4_K(KEY_K* v) {
    KEY_K a = v[0], b = v[1], c = v[2], d = v[3];
    KR_NET_4_K(a, b, c, d)
    v[0] = a; v[1] = b; v[2] = c; v[3] = d;
}
KR_UNUSED static void kr_net_8_K(KEY_K* v) {
    KEY_K a = v[0], b = v[1], c = v[2], d = v[3], e = v[4], f = v[5], g = v[6], h = v[7];
    KR_NET_8_K(a, b, c, d, e, f, g, h)
    v[0] = a; v[1] = b; v[2] = c; v[3] = d; v[4] = e; v[5] = f; v[6] = g; v[7] = h;
}
KR_UNUSED static void kr_net_12_K(KEY_K* v) {
    KEY_K a = v[0], b = v[1], c = v[2], d = v[3], e = v[4], f = v[5], g = v[6], h = v[7], i = v[8], j = v[9], k = v[10], l = v[11];
    KR_ORDER_K(a, i) KR_ORDER_K(b, h) KR_ORDER_K(c, g) KR_ORDER_K(d, l) KR_ORDER_K(e, k) KR_ORDER_K(f, j) KR_ORDER_K(a, b)
    KR_ORDER_K(c, f) KR_ORDER_K(d, e) KR_ORDER_K(g, j) KR_ORDER_K(h, i) KR_ORDER_K(k, l) KR_ORDER_K(a, c) KR_ORDER_K(b, g)
    KR_ORDER_K(f, k) KR_ORDER_K(j, l) KR_ORDER_K(a, d) KR_ORDER_K(b, c) KR_ORDER_K(e, g) KR_ORDER_K(f, h) KR_ORDER_K(i, l)
    KR_ORDER_K(j, k) KR_ORDER_K(b, e) KR_ORDER_K(d, f) KR_ORDER_K(g, i) KR_ORDER_K(h, k) KR_ORDER_K(b, d) KR_ORDER_K(c, f)
    KR_ORDER_K(g, j) KR_ORDER_K(i, k) KR_ORDER_K(c, d) KR_ORDER_K(e, f) KR_ORDER_K(g, h) KR_ORDER_K(i, j) KR_ORDER_K(e, g)
    KR_ORDER_K(f, h) KR_ORDER_K(d, e) KR_ORDER_K(f, g) KR_ORDER_K(h, i)
    v[0] = a; v[1] = b; v[2] = c; v[3] = d; v[4] = e; v[5] = f; v[6] = g; v[7] = h; v[8] = i; v[9] = j; v[10] = k; v[11] = l;
}
KR_UNUSED static void kr_net_16_K(KEY_K* v) {
    KEY_K a = v[0], b = v[1], c = v[2], d = v[3], e = v[4], f = v[5], g = v[6], h = v[7], i = v[8], j = v[9], k = v[10], l = v[11],
          m = v[12], n = v[13], o = v[14], p = v[15];
    KR_ORDER_K(a, n) KR_ORDER_K(b, m) KR_ORDER_K(c, p) KR_ORDER_K(d, o) KR_ORDER_K(e, i) KR_ORDER_K(f, g) KR_ORDER_K(h, l)
    KR_ORDER_K(j, k) KR_ORDER_K(a, f) KR_ORDER_K(b, h) KR_ORDER_K(c, j) KR_ORDER_K(d, e) KR_ORDER_K(g, n) KR_ORDER_K(i, o)
    KR_ORDER_K(k, p) KR_ORDER_K(l, m) KR_ORDER_K(a, b) KR_ORDER_K(c, d) KR_ORDER_K(e, f) KR_ORDER_K(g, i) KR_ORDER_K(h, j)
    KR_ORDER_K(k, l) KR_ORDER_K(m, n) KR_ORDER_K(o, p) KR_ORDER_K(a, c) KR_ORDER_K(b, d) KR_ORDER_K(e, k) KR_ORDER_K(f, l)
    KR_ORDER_K(g, h) KR_ORDER_K(i, j) KR_ORDER_K(m, o) KR_ORDER_K(n, p) KR_ORDER_K(b, c) KR_ORDER_K(d, m) KR_ORDER_K(e, g)
    KR_ORDER_K(f, h) KR_ORDER_K(i, k) KR_ORDER_K(j, l) KR_ORDER_K(n, o) KR_ORDER_K(b, e) KR_ORDER_K(c, g) KR_ORDER_K(f, i)
    KR_ORDER_K(h, k) KR_ORDER_K(j, n) KR_ORDER_K(l, o) KR_ORDER_K(c, e) KR_ORDER_K(d, g) KR_ORDER_K(j, m) KR_ORDER_K(l, n)
    KR_ORDER_K(d, f) KR_ORDER_K(g, i) KR_ORDER_K(h, j) KR_ORDER_K(k, m) KR_ORDER_K(d, e) KR_ORDER_K(f, g) KR_ORDER_K(h, i)
    KR_ORDER_K(j, k) KR_ORDER_K(l, m) KR_ORDER_K(g, h) KR_ORDER_K(i, j)
    v[0] = a; v[1] = b; v[2] = c; v[3] = d; v[4] = e; v[5] = f; v[6] = g; v[7] = h; v[8] = i; v[9] = j; v[10] = k; v[11] = l;
    v[12] = m; v[13] = n; v[14] = o; v[15] = p;
}
/* Up to 16 keys. `v` has room for 16. */
KR_INLINE void kr_net_K(KEY_K* v, size_t n) {
    size_t room = n <= 4 ? 4 : (n + 3) / 4 * 4;
    for (size_t i = n; i < room; i++) v[i] = ~(KEY_K)0;
    if (room == 4) kr_net_4_K(v);
    else if (room == 8) kr_net_8_K(v);
    else if (room == 12) kr_net_12_K(v);
    else kr_net_16_K(v);
}
/* Up to 32 keys. */
KR_UNUSED static void kr_sort_small_K(KEY_K* v, size_t n) {
    if (n < 2) return;
    KEY_K many[16];
    /* The networks for 8 and 12 need fewer steps than two for the halves. The other part is never the smaller one. */
    size_t few = n <= 16 ? 0 : n <= 24 ? 8 : n <= 28 ? 12 : n / 2;
    memcpy(many, v + few, (n - few) * sizeof(KEY_K));
    kr_net_K(many, n - few);
    if (few == 0) {
        memcpy(v, many, n * sizeof(KEY_K));
        return;
    }
    /* `less` begins with the smallest key and ends with the largest, so the merge doesn't have to ask whether it is empty. */
    KEY_K less[18];
    memcpy(less + 1, v, few * sizeof(KEY_K));
    kr_net_K(less + 1, few);
    less[0] = 0;
    less[few + 1] = ~(KEY_K)0;
    /* The merge goes from both ends at once. */
    const KEY_K *a = less + 1, *b = many, *a_last = less + few, *b_last = many + (n - few) - 1;
    for (size_t i = 0; i < n / 2; i++) {
        bool takes_b = *b <= *a;
        v[i] = takes_b ? *b : *a;
        b += takes_b;
        a += !takes_b;
        bool takes_a = *b_last < *a_last;
        v[n - 1 - i] = takes_a ? *a_last : *b_last;
        a_last -= takes_a;
        b_last -= !takes_a;
    }
    if (n % 2 != 0) v[n / 2] = *b <= *a ? *b : *a;
}
/* For a part that is split badly again and again. */
KR_UNUSED KR_NOINLINE static void kr_sort_heap_K(KEY_K* v, size_t n) {
    for (size_t i = n + n / 2; i-- > 0;) {
        size_t at = 0, end = i;
        if (i >= n) {
            at = i - n;
            end = n;
        } else {
            KR_ORDER_K(v[0], v[i])
        }
        for (size_t kid; (kid = 2 * at + 1) < end; at = kid) {
            if (kid + 1 < end && v[kid] < v[kid + 1]) kid++;
            if (v[kid] <= v[at]) break;
            KR_ORDER_K(v[kid], v[at])
        }
    }
}
/* Moves one key. On x86-64, a key of 128 bits has to move as a whole. If it is written as the two halves that were compared, the
 * next one who reads it waits about 1.5 ns until both have arrived in memory. So clang must not see that it has them already. */
KR_INLINE void kr_move_K(KEY_K* to, const KEY_K* from) {
#if defined(__x86_64__)
    if (sizeof(KEY_K) == 16) __asm__("" : "+r"(from));
#endif
    memcpy(to, from, sizeof(KEY_K));
}
/* Moves the keys that come before `pivot` to the front, or with `and_equal` also those that are equal to it, and says how many.
 * The first key waits outside, so there is a gap. Each key goes behind those on the left, and the one from there into the gap. */
KR_INLINE size_t kr_split_K(KEY_K* v, size_t n, KEY_K pivot, bool and_equal) {
    KEY_K first = v[0], *gap = v;
    size_t left = 0;
    #pragma clang loop unroll_count(2)
    for (size_t i = 1; i < n; i++) {
        KEY_K key = v[i];
        kr_move_K(gap, v + left);
        kr_move_K(v + left, v + i);
        gap = v + i;
        left += and_equal ? key <= pivot : key < pivot;
    }
    *gap = v[left];
    v[left] = first;
    return left + (and_equal ? first <= pivot : first < pivot);
}
KR_INLINE size_t kr_median_K(const KEY_K* v, size_t a, size_t b, size_t c) {
    bool b_a = v[a] < v[b], c_a = v[a] < v[c];
    if (b_a != c_a) return a;
    return (v[b] < v[c]) != b_a ? c : b;
}
KR_UNUSED static size_t kr_median_of_many_K(const KEY_K* v, size_t a, size_t b, size_t c, size_t n) {
    if (n >= 8) {
        size_t part = n / 8;
        a = kr_median_of_many_K(v, a, a + part * 4, a + part * 7, part);
        b = kr_median_of_many_K(v, b, b + part * 4, b + part * 7, part);
        c = kr_median_of_many_K(v, c, c + part * 4, c + part * 7, part);
    }
    return kr_median_K(v, a, b, c);
}
/* With `is_after`, there is a key before `v`, and it isn't larger than any of these. */
KR_UNUSED static void kr_quick_K(KEY_K* v, size_t n, int limit, bool is_after) {
    while (n > 32) {
        if (limit-- == 0) {
            kr_sort_heap_K(v, n);
            return;
        }
        size_t part = n / 8, at = n < 64 ? kr_median_K(v, 0, part * 4, part * 7) : kr_median_of_many_K(v, 0, part * 4, part * 7, part);
        KEY_K pivot = v[at];
        v[at] = v[0];
        /* If the smallest possible key is the pivot, those that are equal to it are done after this. */
        bool and_equal = is_after && v[-1] == pivot;
        size_t left = and_equal ? kr_split_K(v + 1, n - 1, pivot, true) : kr_split_K(v + 1, n - 1, pivot, false);
        v[0] = v[left];
        v[left] = pivot;
        if (!and_equal) kr_quick_K(v, left, limit, is_after);
        is_after = true;
        v += left + 1;
        n -= left + 1;
    }
    kr_sort_small_K(v, n);
}
KR_UNUSED static void kr_sort_keys_K(KEY_K* v, size_t n) { kr_quick_K(v, n, 2 * (63 - __builtin_clzll((unsigned long long)n | 1)), false); }
/* ==== For keys of 32 and of 64 bits: long lists ==== */
/* Radix sort: it goes through the keys digit by digit and never compares two of them. It needs at most 512 KB more, however long
 * the list is. */
KR_INLINE unsigned kr_bits_K(KEY_K key) { return 64 - (unsigned)__builtin_clzll((unsigned long long)key | 1); }
/* The digits of all keys are counted at once. `digits` is a constant at each call, so the inner loop is unrolled. */
KR_INLINE void kr_count_K(const KEY_K* v, size_t n, unsigned digits, unsigned width, uint32_t* counts) {
    KEY_K mask = ((KEY_K)1 << width) - 1;
    for (size_t i = 0; i < n; i++) {
        KEY_K key = v[i];
        for (unsigned d = 0; d < digits; d++) counts[((size_t)d << width) + (size_t)(key >> d * width & mask)]++;
    }
}
/* Up to 65,536 keys below 1 << bits, digit by digit from the lowest one on. `other` has room for as many keys. */
KR_UNUSED static void kr_by_digits_K(KEY_K* v, KEY_K* other, size_t n, unsigned bits) {
    /* Large digits need fewer passes, but there have to be enough keys for so many counters. */
    unsigned most = n < 4096 ? 8 : bits <= 36 ? 12 : 11, digits = (bits + most - 1) / most;
    unsigned width = (bits + digits - 1) / digits;
    uint32_t counts[6 << 11]; /* or 3 << 12, or 8 << 8 */
    memset(counts, 0, ((size_t)digits << width) * sizeof(uint32_t));
    switch (digits) {
        case 1: kr_count_K(v, n, 1, width, counts); break;
        case 2: kr_count_K(v, n, 2, width, counts); break;
        case 3: kr_count_K(v, n, 3, width, counts); break;
        case 4: kr_count_K(v, n, 4, width, counts); break;
        case 5: kr_count_K(v, n, 5, width, counts); break;
        case 6: kr_count_K(v, n, 6, width, counts); break;
        case 7: kr_count_K(v, n, 7, width, counts); break;
        default: kr_count_K(v, n, 8, width, counts);
    }
    KEY_K mask = ((KEY_K)1 << width) - 1, *from = v, *to = other;
    for (unsigned d = 0; d < digits; d++) {
        uint32_t *next = counts + ((size_t)d << width), sum = 0;
        unsigned shift = d * width;
        if (next[from[0] >> shift & mask] == n) continue;
        for (size_t i = 0; i <= mask; i++) {
            uint32_t count = next[i];
            next[i] = sum;
            sum += count;
        }
        #pragma clang loop unroll_count(4)
        for (size_t i = 0; i < n; i++) {
            KEY_K key = from[i];
            to[next[key >> shift & mask]++] = key;
        }
        KEY_K* x = from;
        from = to;
        to = x;
    }
    if (from != v) memcpy(v, from, n * sizeof(KEY_K));
}
/* Splits more than 65,536 keys by the 8 bits from `shift` on, in place. `counts` says how many have come into each group.
 * Every group collects 64 keys in `other` before they go back into the list as a block, and then the blocks change places. This
 * is IPS2Ra by Axtmann, Witt, Ferizovic and Sanders. */
KR_UNUSED static void kr_by_groups_K(KEY_K* v, KEY_K* other, size_t n, unsigned shift, size_t counts[256]) {
    enum { BLOCK = 64 };
    uint32_t waiting[256] = {0};
    size_t blocks[256] = {0}, full = 0;
    for (size_t i = 0; i < n; i++) {
        KEY_K key = v[i];
        size_t group = key >> shift & 255, at = waiting[group];
        other[group * BLOCK + at] = key;
        if (KR_UNLIKELY(at == BLOCK - 1)) {
            memcpy(v + full * BLOCK, other + group * BLOCK, BLOCK * sizeof(KEY_K));
            full++;
            blocks[group]++;
            at = (size_t)-1;
        }
        waiting[group] = (uint32_t)(at + 1);
    }
    /* The blocks of a group go to the first block borders from its start on. */
    size_t first[256], next[256], end[256], start = 0;
    for (size_t g = 0; g < 256; g++) {
        counts[g] = blocks[g] * BLOCK + waiting[g];
        first[g] = next[g] = start / BLOCK;
        start += counts[g];
        end[g] = start / BLOCK < full ? start / BLOCK : full;
        if (end[g] < next[g]) end[g] = next[g];
    }
    for (size_t g = 0; g < 256; g++) {
        while (next[g] < end[g]) {
            if ((v[next[g] * BLOCK] >> shift & 255) == g) {
                next[g]++;
                continue;
            }
            size_t from = --end[g], to = v[from * BLOCK] >> shift & 255;
            /* This block goes to its group, the one from there to its own, and so on, until one gets to a free place. The next place
             * is fetched while a block moves, or each move would wait for the memory. */
            KEY_K blocks_in_hand[2][BLOCK];
            unsigned hand = 0;
            memcpy(blocks_in_hand[0], v + from * BLOCK, BLOCK * sizeof(KEY_K));
            for (;;) {
                KEY_K* place = v + next[to] * BLOCK;
                bool is_free = next[to]++ >= end[to];
                if (!is_free) {
                    to = place[0] >> shift & 255;
                    __builtin_prefetch(v + next[to] * BLOCK, 1);
                    memcpy(blocks_in_hand[hand ^ 1], place, BLOCK * sizeof(KEY_K));
                }
                memcpy(place, blocks_in_hand[hand], BLOCK * sizeof(KEY_K));
                hand ^= 1;
                if (is_free) break;
            }
        }
    }
    /* From the last group on: what lies before its start goes behind its blocks, and the keys that still wait too. */
    size_t stop = n;
    for (size_t g = 256; g-- > 0;) {
        start = stop - counts[g];
        size_t from = first[g] * BLOCK, to = (first[g] + blocks[g]) * BLOCK;
        if (blocks[g] > 0) memcpy(v + to, v + from, (start - from) * sizeof(KEY_K));
        memcpy(v + stop - waiting[g], other + g * BLOCK, waiting[g] * sizeof(KEY_K));
        stop = start;
    }
}
/* For at most 12 bits: the keys are counted and written anew. */
KR_UNUSED static void kr_by_counting_K(KEY_K* v, size_t n, unsigned bits) {
    size_t counts[1 << 12];
    KEY_K mask = ((KEY_K)1 << bits) - 1, others = v[0] & ~mask;
    memset(counts, 0, sizeof(size_t) << bits);
    for (size_t i = 0; i < n; i++) counts[v[i] & mask]++;
    for (KEY_K key = 0; key <= mask; key++) {
        for (size_t left = counts[key]; left > 0; left--) *v++ = others | key;
    }
}
/* `differ` has every bit that isn't the same in all of these. */
KR_UNUSED static void kr_radix_K(KEY_K* v, KEY_K* other, size_t n, KEY_K differ) {
    unsigned bits = kr_bits_K(differ);
    if (n < 600 && (n <= 32 || bits > 32)) {
        kr_sort_keys_K(v, n);
        return;
    }
    if (n <= 65536) {
        kr_by_digits_K(v, other, n, bits);
        return;
    }
    unsigned shift = bits > 8 ? bits - 8 : 0;
    size_t counts[256];
    kr_by_groups_K(v, other, n, shift, counts);
    if (shift == 0) return;
    for (size_t g = 0; g < 256; v += counts[g++]) kr_radix_K(v, other, counts[g], differ & (((KEY_K)1 << shift) - 1));
}
/* True if the quicksort is faster than the radix sort. The first one splits a list with 1,000 different keys about ten times,
 * however long it is, and the other one needs a pass for each digit that isn't the same in all keys. `differ` has their bits.
 * The table says how many keys of a sample have to be equal to another one, for 4 to 8 digits of 8 bits and for lists below 4,096,
 * up to 65,536 and above. It comes from 48 kinds of lists. On average, it costs 0.5 % more time than the faster way on x86-64,
 * and 2 % on ARM (a server and a Mac), where the quicksort is better more often. */
KR_UNUSED static bool kr_repeats_K(const KEY_K* v, size_t n, KEY_K differ) {
#if defined(__aarch64__)
    static const uint8_t enough[3][5] = {{3, 3, 0, 0, 0}, {50, 50, 16, 8, 2}, {8, 4, 4, 4, 1}};
#else
    static const uint8_t enough[3][5] = {{28, 6, 2, 2, 1}, {120, 116, 100, 64, 43}, {95, 54, 14, 4, 1}};
#endif
    unsigned digits = 0;
    for (unsigned d = 0; d < sizeof(KEY_K); d++) digits += (differ >> d * 8 & 255) != 0;
    if (digits <= 3) return false;
    if (digits == 8 && n < 1600) return true;
    KEY_K sample[128];
    size_t many = n < 4096 ? 32 : 128, equal = 0;
    for (size_t i = 0; i < many; i++) sample[i] = v[n / many * i];
    kr_sort_keys_K(sample, many);
    for (size_t i = 1; i < many; i++) equal += sample[i] == sample[i - 1];
    return equal >= enough[n < 4096 ? 0 : n <= 65536 ? 1 : 2][digits - 4];
}
/* How far every `step`th key is from the others at most. `low` becomes the smallest one. */
KR_INLINE KEY_K kr_range_K(const KEY_K* v, size_t n, size_t step, KEY_K* low) {
    KEY_K high = *low = v[0];
    for (size_t i = 0; i < n; i += step) {
        KEY_K key = v[i];
        *low = key < *low ? key : *low;
        high = key > high ? key : high;
    }
    return high - *low;
}
/* 256 keys or more. `differ` has every bit that isn't the same in all of them.
 *
 * Why the list is sorted in the end, whatever a sample says: a sample only chooses the way, and each way sorts all lists.
 * - The quicksort needs to know nothing about the keys.
 * - Counting needs all keys to be the same above `bits`, and the radix sort needs all bits below its first digit to be in `differ`
 *   if they aren't the same everywhere. Both come from all keys, `differ` in `kr_sort_X` and `low` with `fewer` in here. */
KR_UNUSED static void kr_sort_long_K(KEY_K* v, size_t n, KEY_K differ) {
    /* Numbers around 0 are close together, but -1 and 1 differ in every bit. The smallest one is taken away from all if that saves
     * a digit or more. Looking at all of them takes 0.9 ns for each, so 32 are asked first. */
    KEY_K low;
    unsigned bits = kr_bits_K(differ);
    bool is_close = kr_bits_K(kr_range_K(v, n, n / 32, &low)) + 8 <= bits;
    unsigned fewer = is_close ? kr_bits_K(kr_range_K(v, n, 1, &low)) : bits;
    is_close = fewer + 8 <= bits;
    if (is_close) {
        bits = fewer;
        differ = ((KEY_K)1 << bits) - 1;
        for (size_t i = 0; i < n; i++) v[i] -= low;
    }
    if (bits <= 12 && n >= (size_t)1 << bits) {
        kr_by_counting_K(v, n, bits);
    } else if ((n < 600 && bits > 32) || kr_repeats_K(v, n, differ)) {
        kr_sort_keys_K(v, n);
    } else {
        size_t room = (n < 65536 ? n : 65536) * sizeof(KEY_K);
        KEY_K* other = kr_xmalloc(room);
        kr_radix_K(v, other, n, differ);
        kr_free(other, room);
    }
    if (is_close) for (size_t i = 0; i < n; i++) v[i] += low;
}
/* ==== For each type ==== */
/* True if the list was in order, from either side, or if only the last one or two of a short one weren't in their place. */
KR_INLINE bool kr_in_order_X(ITEM_X* v, size_t n) {
    size_t run = 1;
    if (v[n / 2] < v[0]) {
        while (run + 3 < n && (v[run] <= v[run - 1]) & (v[run + 1] <= v[run]) & (v[run + 2] <= v[run + 1]) & (v[run + 3] <= v[run + 2])) run += 4;
        while (run < n && v[run] <= v[run - 1]) run++;
        if (run < n) return false;
        for (size_t i = 0; i < n / 2; i++) {
            ITEM_X x = v[i];
            v[i] = v[n - 1 - i];
            v[n - 1 - i] = x;
        }
        return true;
    }
    while (run + 3 < n && (v[run - 1] <= v[run]) & (v[run] <= v[run + 1]) & (v[run + 1] <= v[run + 2]) & (v[run + 2] <= v[run + 3])) run += 4;
    while (run < n && v[run - 1] <= v[run]) run++;
    if (n - run > (n <= 32 ? 2u : 0u)) return false;
    for (; run < n; run++) {
        ITEM_X x = v[run];
        size_t at = run;
        for (; at > 0 && x < v[at - 1]; at--) v[at] = v[at - 1];
        v[at] = x;
    }
    return true;
}
/* ==== For each type of up to 64 bits ==== */
/* `kr_key_of_X` and `kr_of_key_X` turn an item into its key of KEY_X and back. */
/* 2 to 8 items, straight from the list into registers. Through an array they take up to 3 ns more for each item. */
KR_INLINE void kr_sort_tiny_X(ITEM_X* v, size_t n) {
    #define KR_LOAD_X(i) (n > i ? kr_key_of_X(v[i]) : ~(KEY_X)0)
    KEY_X a = kr_key_of_X(v[0]), b = kr_key_of_X(v[1]), c = KR_LOAD_X(2), d = KR_LOAD_X(3);
    if (n == 2) {
        KR_ORDER_KEY_X(a, b)
    } else if (n <= 4) {
        KR_NET_4_KEY_X(a, b, c, d)
    } else {
        KEY_X e = kr_key_of_X(v[4]), f = KR_LOAD_X(5), g = KR_LOAD_X(6), h = KR_LOAD_X(7);
        KR_NET_8_KEY_X(a, b, c, d, e, f, g, h)
        v[4] = kr_of_key_X(e);
        if (n > 5) v[5] = kr_of_key_X(f);
        if (n > 6) v[6] = kr_of_key_X(g);
        if (n > 7) v[7] = kr_of_key_X(h);
    }
    v[0] = kr_of_key_X(a);
    v[1] = kr_of_key_X(b);
    if (n > 2) v[2] = kr_of_key_X(c);
    if (n > 3) v[3] = kr_of_key_X(d);
}
/* Fewer than 256 numbers, and none of them is a nan. */
KR_UNUSED static void kr_sort_short_X(ITEM_X* v, size_t n) {
    if (n <= 8) {
        if (n > 1) kr_sort_tiny_X(v, n);
        return;
    }
    if (kr_in_order_X(v, n)) return;
    KEY_X keys[256];
    for (size_t i = 0; i < n; i++) keys[i] = kr_key_of_X(v[i]);
    if (n <= 16) kr_net_KEY_X(keys, n);
    else kr_sort_keys_KEY_X(keys, n);
    for (size_t i = 0; i < n; i++) v[i] = kr_of_key_X(keys[i]);
}
/* ==== For each type of 4 or 8 bytes ==== */
KR_UNUSED static void kr_sort_X(ITEM_X* v, size_t n) {
    /* Every nan goes to the end. Only floats have one. */
    size_t end = 0;
    while (end < n && !kr_is_nan_X(v[end])) end++;
    for (size_t i = end; i < n; i++) {
        if (kr_is_nan_X(v[i])) continue;
        ITEM_X x = v[i];
        v[i] = v[end];
        v[end++] = x;
    }
    if (end < 256) {
        kr_sort_short_X(v, end);
        return;
    }
    if (kr_in_order_X(v, end)) return;
    /* The keys lie in the list itself. If all have the same bits from one on, nobody has to look at those. */
    KEY_X *keys = (KEY_X*)v, one = kr_key_of_X(v[0]), sign = kr_key_of_X(0), differ = 0;
    for (size_t i = 0; i < end; i++) differ |= kr_key_of_X(v[i]) ^ one;
    /* A number without a sign is its own key. If none is negative, the others are in the right order as they are, too. */
    bool as_they_are = sign == 0 || (one >= sign && differ < sign);
    if (!as_they_are) for (size_t i = 0; i < end; i++) keys[i] = kr_key_of_X(v[i]);
    kr_sort_long_KEY_X(keys, end, differ);
    if (!as_they_are) for (size_t i = 0; i < end; i++) v[i] = kr_of_key_X(keys[i]);
}
/* ==== For each type of 128 bits ==== */
/* The keys lie in the list itself. FLIP_X turns the sign bit around, so that the negative numbers come first. */
KR_UNUSED static void kr_sort_X(ITEM_X* v, size_t n) {
    if (n < 2 || kr_in_order_X(v, n)) return;
    kr_u128* keys = (kr_u128*)v;
    for (size_t i = 0; i < n; i++) keys[i] ^= FLIP_X;
    kr_sort_keys_128(keys, n);
    for (size_t i = 0; i < n; i++) keys[i] ^= FLIP_X;
}
