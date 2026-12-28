#include <stdint.h>
typedef struct { int32_t a; int64_t b; } pair;
typedef struct { int64_t all[5]; } list;
static pair tadd(pair a, pair b) { return (pair){a.a + b.a, a.b + b.b}; }
static int32_t first(list l) { return l.all[0]; }
static list of(int32_t n) { return (list){{n}}; }
static int64_t total(double t, int32_t s) { return (int64_t)t + s; }
