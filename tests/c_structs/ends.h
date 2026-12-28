#include <stdint.h>
static int64_t *kept, seen;
static void keep(int64_t *p) { kept = p; }
static void note(void) { seen = seen * 10 + *kept; }
static void put(void) { *kept += 1; }
static int64_t take(void) { int64_t s = seen; seen = 0; return s; }
