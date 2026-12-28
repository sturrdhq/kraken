/* Sorts random lists of texts in three ways, and compares each with `qsort`: `kr_sort_texts_X`, the quicksort alone with a limit
 * that is used up at once, and the heapsort alone. In a program, a list hardly ever needs the heapsort. */
#define _DEFAULT_SOURCE /* for MAP_ANON and getpagesize on Linux */
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#define KR_UNUSED __attribute__((unused))
#define KR_NOINLINE __attribute__((noinline))
#define KR_INLINE static inline __attribute__((always_inline))
#define KR_LIKELY(x) __builtin_expect(!!(x), 1)
#define kr_memcmp memcmp
typedef unsigned __int128 kr_u128;

typedef struct {
    uint8_t* ptr;
    size_t len;
    size_t cap; /* here: which one it is, so that nothing gets lost */
} KrStr;
typedef KrStr ITEM_X;
#include "sort_texts.h"

static uint64_t kr_state = 88172645463325252u;
static size_t below(size_t n) {
    kr_state ^= kr_state << 13;
    kr_state ^= kr_state >> 7;
    kr_state ^= kr_state << 17;
    return (size_t)(kr_state % n);
}

static int by_text(const void* a, const void* b) {
    const KrStr *x = a, *y = b;
    size_t both = x->len < y->len ? x->len : y->len;
    int r = both != 0 ? memcmp(x->ptr, y->ptr, both) : 0;
    return r != 0 ? r : (x->len > y->len) - (x->len < y->len);
}

/* Memory for a text, and what to give back for it. Most have a block of exactly their length, so the address checker sees each
 * byte that is read too far. The others lie at the start or at the end of a page between two that nobody may read. The sort
 * reads whole words around a short text, and there a word of the wrong page ends the program. */
enum { PAGES = 256 };
static uint8_t* pages;
static size_t page_size, pages_used;
static uint8_t* memory_for(size_t len) {
    if (len == 0) return NULL;
    if (pages_used == PAGES || below(3) != 0) return malloc(len);
    uint8_t* page = pages + (2 * pages_used++ + 1) * page_size;
    return below(2) == 0 ? page : page + page_size - len;
}
static void give_back(uint8_t* p) {
    if (p < pages || p >= pages + (2 * PAGES + 1) * page_size) free(p);
}
static void make_pages(void) {
    page_size = (size_t)getpagesize();
    pages = mmap(NULL, (2 * PAGES + 1) * page_size, PROT_NONE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (pages == MAP_FAILED) abort();
    for (size_t i = 0; i < PAGES; i++) {
        if (mprotect(pages + (2 * i + 1) * page_size, page_size, PROT_READ | PROT_WRITE) != 0) abort();
    }
}

static KrStr some_text(size_t least, size_t most, size_t same, size_t letters, size_t number) {
    size_t len = least + below(most);
    uint8_t* p = memory_for(len);
    for (size_t i = 0; i < len; i++) p[i] = i < same ? 'x' : (uint8_t)(below(letters) * (letters == 4 ? 85 : 1));
    return (KrStr){p, len, number};
}

static KrStr copy_of(const KrStr* t, size_t number) {
    uint8_t* p = memory_for(t->len);
    if (t->len != 0) memcpy(p, t->ptr, t->len);
    return (KrStr){p, t->len, number};
}

static void sort_in_one_way(KrStr* v, size_t n, size_t way) {
    if (way == 0) kr_heap_sort_X(v, n, 0, KR_LOOSE_X);
    else if (way == 1) kr_quick_X(v, n, (int)below(3), false, false, 0, KR_LOOSE_X);
    else kr_sort_texts_X(v, n);
}

static void reverse(KrStr* v, size_t n) {
    for (size_t i = 0; i < n / 2; i++) kr_swap_X(v + i, v + n - 1 - i);
}

static bool is_right(size_t n, size_t way) {
    size_t same = below(3) == 0 ? below(70) : 0, most = 1 + below(below(3) == 0 ? 90 : below(2) == 0 ? 20 : 9), letters = 1 + below(4);
    /* Short texts are read in another way if none is empty and all begin at an address that can be divided by 8. So half of the
     * lists have no text in a page of its own. */
    size_t least = same + below(2);
    pages_used = below(2) == 0 ? 0 : PAGES;
    size_t order = below(5), few = below(4) == 0 ? 1 + below(30) : n;
    KrStr *v = calloc(n + 1, sizeof(KrStr)), *right = calloc(n + 1, sizeof(KrStr));
    for (size_t i = 0; i < n; i++) v[i] = i < few ? some_text(least, most, same, letters, i) : copy_of(v + below(few), i);
    if (order < 3) qsort(v, n, sizeof(KrStr), by_text);
    if (order == 1) reverse(v, n);
    if (order == 2 && n > 0) kr_swap_X(v + n - 1, v + n / 3);
    memcpy(right, v, n * sizeof(KrStr));
    qsort(right, n, sizeof(KrStr), by_text);
    sort_in_one_way(v, n, way);
    bool ok = true;
    bool* seen = calloc(n + 1, sizeof(bool));
    for (size_t i = 0; i < n; i++) {
        ok = ok && by_text(v + i, right + i) == 0 && !seen[v[i].cap];
        seen[v[i].cap] = true;
    }
    for (size_t i = 0; i < n; i++) give_back(v[i].ptr);
    free(seen);
    free(right);
    free(v);
    return ok;
}

int main(void) {
    make_pages();
    for (size_t round = 0; round < 6000; round++) {
        size_t n = below(round % 50 == 0 ? 6000 : round % 5 == 0 ? 400 : 40), way = round % 4;
        if (is_right(n, way)) continue;
        printf("wrong: round %zu, %zu texts, way %zu\n", round, n, way);
        return 1;
    }
    printf("right\n");
    return 0;
}
