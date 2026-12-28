#include <stdbool.h>
#include <stdint.h>
typedef struct { float x, y; } vec2;
typedef struct { int32_t a; int64_t b; } two;
typedef struct { int64_t all[5]; bool on; } big;
struct plain { int32_t n; };
static vec2 vadd(vec2 a, vec2 b) { return (vec2){a.x + b.x, a.y + b.y}; }
static big *where(void) { static big one = {{1, 2, 3, 4, 5}, true}; return &one; }
static two tadd(two a, two b) { return (two){a.a + b.a, a.b + b.b}; }
static big more(big a, int64_t n) { a.all[4] += n; a.on = !a.on; return a; }
static struct plain next(struct plain p) { p.n++; return p; }
