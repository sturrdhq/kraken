#include <stdint.h>
typedef struct { int32_t a, b; } pair;
static pair *kept;
static int64_t *number;
static pair *keep(pair *p) { return kept = p; }
static int64_t *keep_number(int64_t *p) { return number = p; }
static int32_t see(void) { return kept->a; }
static void add(int32_t n) { kept->a += n; }
static int64_t see_number(void) { return *number; }
static void set_number(int64_t n) { *number = n; }
