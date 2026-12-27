#include <stdint.h>
typedef struct { int32_t a, b; } pair;
static pair *kept;
static pair *keep(pair *p) { return kept = p; }
static int32_t see(void) { return kept->a; }
static void add(int32_t n) { kept->a += n; }
static int64_t *same(int64_t *p) { return p; }
static int64_t get(const int64_t *p) { return *p; }
static void set(int64_t *p, int64_t n) { *p = n; }
