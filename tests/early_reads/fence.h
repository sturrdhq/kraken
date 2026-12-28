/* Every block of memory gets pages of its own, and `free` locks them for good. So a program that reads a freed block crashes, also if only
 * clang wanted to read it. The address checker can't see that: with it, clang never reads something before it is needed. */
#define _GNU_SOURCE 1
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
static size_t fence_room(size_t n) { size_t page = (size_t)sysconf(_SC_PAGESIZE); return (n + 16 + page - 1) / page * page; }
__attribute__((unused, noinline)) static void* fence_malloc(size_t n) {
    char* p = mmap(NULL, fence_room(n), PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (p == MAP_FAILED) return NULL;
    memcpy(p, &n, sizeof(n));
    return p + 16;
}
__attribute__((unused, noinline)) static void fence_free(void* p) {
    if (p == NULL) return;
    size_t n;
    memcpy(&n, (char*)p - 16, sizeof(n));
    mprotect((char*)p - 16, fence_room(n), PROT_NONE);
}
__attribute__((unused, noinline)) static void* fence_calloc(size_t n, size_t size) { return fence_malloc(n * size); }
__attribute__((unused, noinline)) static void* fence_realloc(void* p, size_t n) {
    size_t before = 0;
    if (p != NULL) memcpy(&before, (char*)p - 16, sizeof(before));
    void* q = fence_malloc(n);
    if (p != NULL && q != NULL) memcpy(q, p, before < n ? before : n);
    if (q != NULL) fence_free(p);
    return q;
}
#define malloc fence_malloc
#define calloc fence_calloc
#define realloc fence_realloc
#define free fence_free
