/* ============================================================================
 * Maps
 *
 * Needs KRAKEN_RUNTIME_H before it. Only programs with a map get it. The functions
 * that know the types of a key and a value are in codegen_c.rs.
 *
 * The table of a map has `cap` slots: 0, or a power of two. The entries
 * come first, and after them one byte for each slot, its mark:
 *   0xFF       empty
 *   0x80       removed: a search has to go on after it
 *   0 to 127   full, and this is the top of the hash of its key
 * Marks are read 8 at a time, so a slot belongs to a group of 8. The hash also says
 * in which group a search starts. It ends at the first group with an empty mark. From 8
 * slots on, at most 7 of 8 are full or removed, so there always is one. `left` says how
 * many empty slots can still be filled before the table has to grow.
 *
 * A table with 1, 2 or 4 slots has 8 marks too, and all its slots can be full. The upper
 * marks have no slot and are always "empty": every search ends there, and a loop passes
 * over them. A new entry takes the lowest slot that is free, so it only gets to an upper
 * mark if the table is full. Then `left` is 0, and the table grows. A slot is never
 * "removed" there, because the group always has an empty mark.
 *
 * Most maps in a tree have one entry, so a table with large entries starts with 1 slot. The
 * next one has 2, or 4 if a map with entries of this size has already got more than two. If
 * nearly all maps grow, new ones begin with 2 or 4 slots at once, see KR_MAP_COUNTED. Up to 8 slots,
 * all tables have the same salt and one group. So when such a table grows, every entry keeps its
 * slot and its mark, and no key is hashed again.
 *
 * The keys of two tables must not lie in the same order. If they do, a loop that puts the
 * entries of a large map into a small one fills one end of the small one first, and takes
 * quadratic time. And a stranger who sees the order of one map, for example in the answer
 * of a server, knows which keys are close to each other in the next one, and can send only
 * those. So each table has a number that goes into all its hashes, its salt. A table with
 * KR_MAP_SALTED slots or more has a secret one, in 8 bytes after the marks. For a smaller
 * one the salt is `cap / 16`, so small tables of the same size do share their order. It is 0
 * for all tables with up to 8 slots, which kr_map_widen needs, and 1, 2, 4 and so on for the
 * larger ones. As one shift it needs no register of its own in a loop that searches. The
 * worst that chosen keys can do there: to fill a table with 512 slots took 28 microseconds
 * and not 6.
 * ============================================================================ */
#ifndef KR_MAP
#define KR_MAP

#define KR_MAP_SALTED ((size_t)1024)
#define KR_MAP_EMPTY 0xFFu
#define KR_MAP_REMOVED 0x80u
#define KR_MAP_TOPS 0x8080808080808080ULL
#define KR_MAP_NOWHERE SIZE_MAX

/* How many entries fit before the table grows. */
KR_UNUSED static inline size_t kr_map_room(size_t cap) { return cap - cap / 8u; }

/* What each map looks like, for the functions that don't know the type of an entry. */
typedef struct KrMapAny {
    void* entries;
    size_t len;
    size_t cap;
    size_t left;
} KrMapAny;

/* Field by field, because `kr_map_write` also writes single fields: a processor can have to wait if it reads several at
 * once that were written one by one just before. */
KR_UNUSED static inline KrMapAny kr_map_read(const void* map) {
    KrMapAny m;
    memcpy(&m.entries, map, sizeof(m.entries));
    memcpy(&m.len, (const uint8_t*)map + offsetof(KrMapAny, len), sizeof(size_t));
    memcpy(&m.cap, (const uint8_t*)map + offsetof(KrMapAny, cap), sizeof(size_t));
    memcpy(&m.left, (const uint8_t*)map + offsetof(KrMapAny, left), sizeof(size_t));
    return m;
}

KR_UNUSED static inline void kr_map_write(void* map, size_t field, size_t n) { memcpy((uint8_t*)map + field, &n, sizeof(n)); }

/* Where an entry goes, and if there already is one with the same key. */
typedef struct KrMapPut {
    size_t slot;
    bool old;
} KrMapPut;

/* The size of what comes after the entries: the marks, and the salt of a large table. */
KR_UNUSED static inline size_t kr_map_marks(size_t cap) {
    return cap < 8u ? 8u : cap < KR_MAP_SALTED ? cap : cap + 8u;
}

KR_UNUSED static inline uint64_t kr_map_salt(const void* marks, size_t cap) {
    if (KR_LIKELY(cap < KR_MAP_SALTED)) return cap >> 4;
    uint64_t salt;
    memcpy(&salt, (const uint8_t*)marks + cap, 8u);
    return salt;
}

/* A new secret number each time. Nobody can guess it, because the secret of the program goes into it. The address is
 * another one in each C file, and each of them has its own count. */
KR_UNUSED KR_NOINLINE static uint64_t kr_map_new_salt(void) {
    static uint64_t count;
    uint64_t n = __atomic_add_fetch(&count, 1u, __ATOMIC_RELAXED);
    return kr_hash_u128((kr_u128)(uintptr_t)&count << 64 | n, 0);
}

KR_UNUSED static inline size_t kr_map_bytes(size_t cap, size_t entry) { return cap * entry + kr_map_marks(cap); }

/* What a program knows about its maps, for each size of an entry in units of 8 bytes. Larger entries share the last place.
 * Several tasks can read and write it at once, so that is always done with atomic operations. A write that gets lost only
 * makes the next tables a bit too small or too large. */
typedef struct KrMapSizes {
    unsigned char needed[33]; /* the most slots that a map needed: 0 for at most 1, then 2, and 4 for more */
    unsigned char first[33];  /* how many slots new maps begin with, or 0 for 1 slot, if no map has grown yet */
    /* The share of new maps that grow, where 65,536 is all of them. It changes more often than the rest. */
    _Alignas(128) uint16_t grew[33];
} KrMapSizes;

KR_UNUSED static KrMapSizes kr_map_sizes;

#define KR_MAP_KNOWN(what, entry) (&kr_map_sizes.what[(entry) < 256u ? (entry) >> 3 : 32u])
#define KR_MAP_GET(what, entry) __atomic_load_n(KR_MAP_KNOWN(what, entry), __ATOMIC_RELAXED)
#define KR_MAP_SET(what, entry, n) __atomic_store_n(KR_MAP_KNOWN(what, entry), n, __ATOMIC_RELAXED)

/* In a program where most maps have one entry, 1 slot needs a third of the memory of 4. In one where most have more, it is a
 * table that each map makes and gives back for nothing. So a program counts how many of its maps grow. If it is 3 of 4, new
 * ones begin with 2 or 4 slots, until it is less than 3 of 5.
 *
 * Counting costs time, so only about every 128th map is counted. It begins with 1 slot in any case, and its table has a sign: the
 * last mark, which has no slot, is KR_MAP_COUNTED. That is "empty" too. If the table grows, wherever that happens, the map is
 * counted as one that grew. A copy has no sign, because nobody counted its beginning. */
#define KR_MAP_COUNTED 0xFEu

/* What each thread counts. With the allocator of the runtime it is a part of that one's state, because finding the data of a
 * thread takes time on macOS. The parts of a large program don't see that state, and with `malloc` there is none. */
#if defined(KR_HAS_ALLOC_STATE)
typedef KrAllocState KrMapThread;
#define kr_map_thread() kr_tls_here()
#else
typedef struct KrMapThread {
    uint32_t map_wait; /* new maps left before one is counted */
    uint32_t map_random;
} KrMapThread;
static _Thread_local KrMapThread kr_map_counts;
#define kr_map_thread() (&kr_map_counts)
#endif

KR_UNUSED KR_NOINLINE static void kr_map_count(KrMapThread* st, size_t entry) {
    /* Not always the same number, because the maps of a program can take turns. */
    st->map_random = st->map_random * 1103515245u + 12345u;
    st->map_wait = 64u + (st->map_random >> 16 & 127u);
    unsigned grew = KR_MAP_GET(grew, entry);
    grew -= grew >> 7;
    KR_MAP_SET(grew, entry, (uint16_t)grew);
    if (grew < 39322u && KR_MAP_GET(first, entry) > 1u) KR_MAP_SET(first, entry, 1u);
}

KR_UNUSED KR_NOINLINE static void kr_map_count_grown(size_t entry) {
    unsigned grew = KR_MAP_GET(grew, entry) + 512u;
    KR_MAP_SET(grew, entry, (uint16_t)(grew < 65535u ? grew : 65535u));
    /* All threads read `first` for each new map, so it is only written if it changes. */
    unsigned char needed = KR_MAP_GET(needed, entry);
    if (grew >= 49152u && KR_MAP_GET(first, entry) != needed) KR_MAP_SET(first, entry, needed);
}

/* How many slots come after 1 or 2: 2, or 4 if a map with entries of this size has already needed more than 2. */
KR_UNUSED KR_NOINLINE static size_t kr_map_few(size_t cap, size_t entry) {
    size_t needed = KR_MAP_GET(needed, entry);
    if (needed == 0) {
        needed = 2u;
        KR_MAP_SET(needed, entry, 2u);
        KR_MAP_SET(first, entry, 1u);
    }
    if (cap == 2u && needed == 2u) {
        needed = 4u;
        KR_MAP_SET(needed, entry, 4u);
        if (KR_MAP_GET(first, entry) == 2u) KR_MAP_SET(first, entry, 4u);
    }
    return needed;
}

/* How many slots the next table gets, or 0 if `kr_map_begin` decides. If many slots are only removed and not full, the same
 * number is enough. */
KR_UNUSED static inline size_t kr_map_grown(size_t cap, size_t len, size_t entry) {
    if (cap < 4u) {
        /* With small entries, 4 slots need hardly more memory than 1. */
        if (entry < 16u) return 4u;
        return cap == 0 ? 0 : kr_map_few(cap, entry);
    }
    return len >= kr_map_room(cap) / 2u ? cap * 2u : cap;
}

/* How many slots a copy gets. Every entry keeps its slot. The original can have more slots than it needs, because most maps of
 * the program do. And 2 slots are only for programs without larger maps, as a third entry would need another table. */
KR_UNUSED static inline size_t kr_map_copy_cap(const uint8_t* marks, size_t cap, size_t len, size_t entry) {
    if (entry < 16u || cap >= 8u || cap == 1u) return cap;
    if (len == 1u && marks[0] < KR_MAP_REMOVED && KR_MAP_GET(first, entry) > 1u) return 1u;
    return cap == 2u && KR_MAP_GET(needed, entry) == 4u ? 4u : cap;
}

/* The last of the 8 marks of a table with less than 8 slots. */
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
#define KR_MAP_LAST 0xFFULL
#else
#define KR_MAP_LAST (0xFFULL << 56)
#endif

KR_UNUSED static inline void kr_map_copy_marks(uint8_t* to, const uint8_t* from, size_t cap) {
    if (cap >= 8u) {
        memcpy(to, from, kr_map_marks(cap));
        return;
    }
    uint64_t marks;
    memcpy(&marks, from, 8u);
    marks |= KR_MAP_LAST;
    memcpy(to, &marks, 8u);
}

/* The slots of the first table, if nothing else is known about the map. */
KR_UNUSED static inline size_t kr_map_first_slots(size_t entry) { return entry < 16u ? 4u : 1u; }

/* How many slots a map gets that needs room for `more` entries. */
KR_UNUSED KR_NOINLINE static size_t kr_map_cap_for(const KrMapAny* m, size_t entry, size_t more, const KrAt* at) {
    size_t most = SIZE_MAX / 8u / (entry + 1u);
    if (m->len <= most && more <= most - m->len) {
        size_t cap = m->cap == 0 ? 1u : m->cap;
        while (kr_map_room(cap) < m->len + more) cap *= 2u;
        /* There are enough slots, but too many are only removed. With as many slots again, a map that is nearly full
         * would move all its entries at each small call. */
        if (cap == m->cap && m->len >= kr_map_room(cap) / 2u) cap *= 2u;
        if (kr_can_have(kr_map_bytes(cap, entry))) return cap;
    }
    kr_panic_room(more, "entry", "entries", at);
}

/* A table with only empty slots. This and `kr_map_free` aren't copied into the code of each kind of map. */
KR_UNUSED KR_NOINLINE static void* kr_map_table(size_t cap, size_t entry) {
    uint8_t* entries = (uint8_t*)kr_xmalloc(kr_map_bytes(cap, entry));
    uint8_t* marks = entries + cap * entry;
    memset(marks, KR_MAP_EMPTY, kr_map_marks(cap));
    if (cap >= KR_MAP_SALTED) {
        uint64_t salt = kr_map_new_salt();
        memcpy(marks + cap, &salt, 8u);
    }
    return entries;
}

KR_UNUSED KR_NOINLINE static void kr_map_free(void* entries, size_t cap, size_t entry) {
    if (cap != 0) kr_free(entries, kr_map_bytes(cap, entry));
}

/* To get the first slot of a group from a number. The top 4 bits of `cap` are never set. Leaving them out here tells
 * the compiler that a slot is never KR_MAP_NOWHERE. */
KR_UNUSED static inline size_t kr_map_mask(size_t cap) { return (cap - 1u) & (SIZE_MAX / 16u - 7u); }

/* The first slot of the group where a search starts. The middle bits of a hash are good ones, the lowest are not. */
KR_UNUSED static inline size_t kr_map_start(uint64_t hash, size_t mask) { return (size_t)(hash >> 32 | hash << 32) & mask; }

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

KR_UNUSED KR_NOINLINE static size_t kr_map_place_more(const uint8_t* marks, size_t cap, uint64_t hash) {
    size_t mask = kr_map_mask(cap);
    size_t at = kr_map_start(hash, mask);
    for (size_t step = 8u;; step += 8u) {
        at = (at + step) & mask;
        uint64_t open = kr_map_open(kr_map_group(marks, at));
        if (open != 0) return at + kr_map_first(open);
    }
}

/* Finds a place for a key that isn't in the table. */
KR_UNUSED static inline size_t kr_map_place(const uint8_t* marks, size_t cap, uint64_t hash) {
    size_t at = kr_map_start(hash, kr_map_mask(cap));
    uint64_t open = kr_map_open(kr_map_group(marks, at));
    return KR_LIKELY(open != 0) ? at + kr_map_first(open) : kr_map_place_more(marks, cap, hash);
}

/* Writes the mark of a slot that is taken now. The next search reads all 8 marks of its group at once, and most processors wait
 * for a byte that was just written by itself, longest if the table is in new memory. So a table with one group gets all 8 marks
 * together. Only the processors of Apple are faster with the byte alone. */
KR_UNUSED static inline void kr_map_mark(uint8_t* marks, size_t cap, size_t slot, uint64_t hash) {
#if defined(__APPLE__) && defined(__aarch64__)
    bool together = false;
    (void)cap;
#else
    bool together = cap <= 8u;
#endif
    if (!together) {
        marks[slot] = (uint8_t)(hash >> 57);
        return;
    }
    size_t at = slot * 8u;
    uint64_t group = (kr_map_group(marks, 0) & ~(0xffULL << at)) | hash >> 57 << at;
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    group = __builtin_bswap64(group);
#endif
    memcpy(marks, &group, 8u);
}

/* Finds a place and marks it as full. If the table has to grow first, it gives KR_MAP_NOWHERE. */
KR_UNUSED static inline size_t kr_map_take(uint8_t* marks, size_t cap, uint64_t hash, size_t* left) {
    size_t slot = kr_map_place(marks, cap, hash);
    size_t empty = marks[slot] == KR_MAP_EMPTY;
    if (KR_UNLIKELY(*left < empty)) return KR_MAP_NOWHERE;
    *left -= empty;
    kr_map_mark(marks, cap, slot, hash);
    return slot;
}

/* `kr_map_place` for a new table that gets entry after entry. Up to 64 slots, `counts` has a byte for each group, which
 * says how many are in it. Reading marks that were written just before is slow, and small maps grow often. */
KR_UNUSED static inline size_t kr_map_place_next(const uint8_t* marks, size_t cap, uint64_t hash, uint64_t* counts) {
    /* So that the C compiler doesn't make two copies of the whole loop around this. */
    size_t slots = cap;
    __asm__("" : "+r"(slots));
    if (slots > 64u) return kr_map_place(marks, cap, hash);
    size_t at = kr_map_start(hash, kr_map_mask(cap));
    size_t n = (*counts >> at) & 15u;
    size_t slot = KR_LIKELY(n < 8u) ? at + n : kr_map_place_more(marks, cap, hash);
    *counts += 1ULL << (slot & 56u);
    return slot;
}

/* Moves an entry to another table. Most sizes are a few times 8, and a call of `memcpy` for each entry takes longer. */
KR_UNUSED static inline void kr_map_move(uint8_t* to, const uint8_t* from, size_t entry) {
    size_t at = 0;
    for (; at + 8u <= entry; at += 8u) {
        uint64_t part;
        memcpy(&part, from + at, 8u);
        /* So that the C compiler doesn't make a call of `memcpy` out of the loop. */
        __asm__("" : "+r"(part));
        memcpy(to + at, &part, 8u);
    }
    if ((entry & 4u) != 0) {
        memcpy(to + at, from + at, 4u);
        at += 4u;
    }
    if ((entry & 2u) != 0) {
        memcpy(to + at, from + at, 2u);
        at += 2u;
    }
    if ((entry & 1u) != 0) to[at] = from[at];
}

/* The first table of a map that gets its first entry. It has as many slots as the last maps needed. */
KR_UNUSED KR_NOINLINE static uint8_t* kr_map_begin(void* map, size_t entry) {
    size_t cap = KR_MAP_GET(first, entry);
    uint64_t marks = ~0ULL;
    KrMapThread* st = kr_map_thread();
    if (cap == 0) {
        cap = 1u;
    } else if (KR_UNLIKELY(st->map_wait-- == 0)) {
        kr_map_count(st, entry);
        marks ^= (uint64_t)(KR_MAP_EMPTY ^ KR_MAP_COUNTED) * (KR_MAP_LAST / 0xFFu);
        cap = 1u;
    }
    uint8_t* entries = (uint8_t*)kr_xmalloc_on(st, kr_map_bytes(cap, entry));
    memcpy(entries + cap * entry, &marks, 8u);
    kr_map_write(map, offsetof(KrMapAny, cap), cap);
    kr_map_write(map, offsetof(KrMapAny, len), 1u);
    kr_map_write(map, offsetof(KrMapAny, left), cap - 1u);
    memcpy(map, &entries, sizeof(entries));
    return entries + cap * entry;
}

/* A larger table for one with less than 8 slots, with up to 8 of them. Every entry keeps its slot. With `add`, `len`
 * already counts one more entry. The table was full then, or there was none, so the next slot is the new entry's. */
KR_UNUSED KR_NOINLINE static uint8_t* kr_map_widen(void* map, size_t entry, size_t cap, bool add) {
    KrMapAny m = kr_map_read(map);
    uint8_t* entries = (uint8_t*)kr_xmalloc(kr_map_bytes(cap, entry));
    uint64_t marks = ~0ULL;
    if (m.cap != 0) {
        memcpy(&marks, (const uint8_t*)m.entries + m.cap * entry, 8u);
        if (KR_UNLIKELY((marks & KR_MAP_LAST) != KR_MAP_LAST)) kr_map_count_grown(entry);
        marks |= KR_MAP_LAST;
        kr_map_move(entries, (const uint8_t*)m.entries, m.cap * entry);
        kr_map_free(m.entries, m.cap, entry);
    }
    memcpy(entries + cap * entry, &marks, 8u);
    kr_map_write(map, offsetof(KrMapAny, cap), cap);
    kr_map_write(map, offsetof(KrMapAny, len), m.len + add);
    kr_map_write(map, offsetof(KrMapAny, left), kr_map_room(cap) - m.len - add);
    memcpy(map, &entries, sizeof(entries));
    return entries + cap * entry;
}

/* Gives an empty map the table that it has after `count` entries, so that a map literal makes only one. */
KR_UNUSED KR_NOINLINE static void kr_map_make_room(void* map, size_t entry, size_t count) {
    size_t cap = kr_map_first_slots(entry);
    while (kr_map_room(cap) < count) cap *= 2u;
    void* entries = kr_map_table(cap, entry);
    memcpy(map, &entries, sizeof(entries));
    kr_map_write(map, offsetof(KrMapAny, cap), cap);
    kr_map_write(map, offsetof(KrMapAny, left), kr_map_room(cap));
}

/* The same, if the table that comes with the first entry is too small. Both sizes are known in the program. */
KR_UNUSED static inline void kr_map_with_room(void* map, size_t entry, size_t count) {
    if (count > kr_map_room(kr_map_first_slots(entry))) kr_map_make_room(map, entry, count);
}

/* The full slots of a group, as 8 bits, in the order in which this run goes through a group.
 *
 * New entries take the lowest free slot of a group, so a small map has its entries in the order in which they came.
 * Programs could then depend on that by accident, until the map grows. So each run of a program has another order:
 * bit `b` is for slot `b ^ loop_xor` of the group, and `loop_mul` puts the bits there. */
KR_UNUSED static inline uint64_t kr_map_full(const uint8_t* marks, size_t at) {
    return (((~kr_map_group(marks, at) & KR_MAP_TOPS) >> 7) * kr_hash_keys.loop_mul) >> 56;
}

/* Where a loop is. It starts with zeros. `full` has the entry and what comes after it in the group, and `end` is the
 * end of the group. They are apart, so that the processor can already read the next group. */
typedef struct KrMapLoop {
    size_t end;
    uint64_t full;
} KrMapLoop;

/* The next entry of a loop. */
KR_UNUSED static inline bool kr_map_go(const void* entries, size_t entry, size_t cap, KrMapLoop* loop) {
    /* Without the entry from the last time. At the start there is none, and then this gives 0 too. */
    uint64_t full = loop->full & (loop->full - 1u);
    while (full == 0) {
        if (loop->end >= cap) return false;
        full = kr_map_full((const uint8_t*)entries + cap * entry, loop->end);
        loop->end += 8u;
    }
    loop->full = full;
    return true;
}

/* The slot that `kr_map_go` found. */
KR_UNUSED static inline size_t kr_map_at(KrMapLoop loop) {
    return (loop.end - 8u + (size_t)__builtin_ctzll(loop.full)) ^ (size_t)kr_hash_keys.loop_xor;
}

/* For `next_key`, which gets `pos` from the program. So this has to be safe with every number, and with a map that
 * changed. The slot is `kr_map_key_at(pos)`. */
KR_UNUSED static inline bool kr_map_go_key(const void* entries, size_t entry, size_t cap, size_t* pos) {
    size_t from = *pos;
    for (size_t at = from & ~(size_t)7; at < cap; at += 8u) {
        uint64_t full = kr_map_full((const uint8_t*)entries + cap * entry, at);
        if (at < from) full &= ~0ULL << (from & 7u);
        if (full != 0) {
            *pos = at + (size_t)__builtin_ctzll(full) + 1u;
            return true;
        }
    }
    return false;
}

KR_UNUSED static inline size_t kr_map_key_at(size_t pos) { return (pos - 1u) ^ (size_t)kr_hash_keys.loop_xor; }

/* The first full slot from `i` on, or `cap`. For types that contain themselves, which stop in the middle of a map. */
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
