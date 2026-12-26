/* ============================================================================
 * Maps
 *
 * Needs KRAKEN_RUNTIME_H before it. Only programs with a map get it. The functions
 * that know the types of a key and a value are in codegen_c.rs.
 *
 * The table of a map has `cap` slots: 0, or a power of two from 8 on. The entries
 * come first, and after them one byte for each slot, its mark:
 *   0xFF       empty
 *   0x80       removed: a search has to go on after it
 *   0 to 127   full, and this is the top of the hash of its key
 * Marks are read 8 at a time, so a slot belongs to a group of 8. The hash also says
 * in which group a search starts. It ends at the first group with an empty slot. At
 * most 7 of 8 slots are full or removed, so there always is one. `left` says how many
 * empty slots can still be filled before the table has to grow.
 *
 * `cap` goes into each hash. All maps of a program have the same secret, so without
 * this, the order of a loop over one map would also be the order of the slots in every
 * other map. Then a loop that puts the entries of a large map into a small one would
 * fill one end of the small one first, and take quadratic time.
 * ============================================================================ */
#ifndef KR_MAP
#define KR_MAP

#define KR_MAP_FIRST_CAP ((size_t)8)
#define KR_MAP_EMPTY 0xFFu
#define KR_MAP_REMOVED 0x80u
#define KR_MAP_TOPS 0x8080808080808080ULL
#define KR_MAP_NOWHERE SIZE_MAX

/* How many entries fit before the table grows. */
KR_UNUSED static inline size_t kr_map_room(size_t cap) { return cap / 8u * 7u; }

KR_UNUSED static inline size_t kr_map_bytes(size_t cap, size_t entry) { return cap * entry + cap; }

/* The 8 marks from `at` on, with the first one in the lowest byte. */
KR_UNUSED static inline uint64_t kr_map_group(const uint8_t* marks, size_t at) {
    uint64_t group;
    memcpy(&group, marks + at, 8u);
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    group = __builtin_bswap64(group);
#endif
    return group;
}

/* The next functions answer with the top bit of a byte for each slot. This is the lowest of them. */
KR_UNUSED static inline size_t kr_map_first(uint64_t slots) { return (size_t)__builtin_ctzll(slots) >> 3; }

/* The slots that can have this key. A wrong one can be among them, but only ever a full one. */
KR_UNUSED static inline uint64_t kr_map_hits(uint64_t group, uint64_t hash) {
    uint64_t other = group ^ (hash >> 57) * 0x0101010101010101ULL;
    return (other - 0x0101010101010101ULL) & ~other & KR_MAP_TOPS;
}

KR_UNUSED static inline uint64_t kr_map_empty(uint64_t group) { return group & (group << 1) & KR_MAP_TOPS; }

/* Empty or removed. */
KR_UNUSED static inline uint64_t kr_map_open(uint64_t group) { return group & KR_MAP_TOPS; }

/* Finds a place for a key that isn't in the table. */
KR_UNUSED static inline size_t kr_map_place(const uint8_t* marks, size_t cap, uint64_t hash) {
    size_t mask = cap - 8u;
    size_t at = (size_t)hash & mask;
    for (size_t step = 8u;; step += 8u) {
        uint64_t open = kr_map_open(kr_map_group(marks, at));
        if (KR_LIKELY(open != 0)) return at + kr_map_first(open);
        at = (at + step) & mask;
    }
}

/* The first full slot from `i` on, or `cap`. */
KR_UNUSED static inline size_t kr_map_next(const void* entries, size_t entry, size_t cap, size_t i) {
    while (i < cap) {
        size_t at = i & ~(size_t)7;
        uint64_t full = ~kr_map_group((const uint8_t*)entries + cap * entry, at) & KR_MAP_TOPS;
        full &= ~0ULL << ((i & 7u) * 8u);
        if (full != 0) return at + kr_map_first(full);
        i = at + 8u;
    }
    return cap;
}

#endif
