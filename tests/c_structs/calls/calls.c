#include "calls.h"

big make(int64_t a) { return (big){a, a + 1, a + 2}; }
int64_t sum(big b) { return b.a + b.b + b.c; }
big step(big b) { b.a++; b.c += b.a; return b; }
// C may change its own copy.
int64_t spoil(big b) { int64_t all = sum(b); b.a = b.b = b.c = -1; __asm__ volatile("" : : "r"(&b) : "memory"); return all; }
int64_t spoil_both(big a, big b) { int64_t all = sum(a) * 100 + sum(b); a.a = b.a = -1; __asm__ volatile("" : : "r"(&a), "r"(&b) : "memory"); return all; }
point turn(point p, float by) { return (point){p.y * by, p.x}; }
quad scale(quad q, double by) { return (quad){q.x * by, q.y * by, q.z * by, q.w * by}; }
flags flip(flags f) { return (flags){!f.on, -f.n}; }
large grow(large l) { for (int i = 0; i < 40; i++) l.all[i] += i; return l; }
int64_t with_numbers(int8_t a, uint8_t b, int16_t c, uint16_t d, int e, unsigned f, bool g, big h) { return a + b + c + d + e + f + g + h.a; }
int64_t with_text(const char *text, big b, int64_t *out) { *out = b.b; return text[0] + b.a; }
void nothing(big b) { (void)b; }
static big last;
big kept(void) { last.a++; return last; }
// Writes a part of the result before it reads `p`.
big mix(const big *p, big b) { big all = {b.a + 1, 0, 0}; __asm__ volatile("" : : "r"(&all) : "memory"); all.b = p->a; all.c = p->a + p->c; return all; }
big blend(big a, big b) {
    big all = {a.a + b.c, a.b, a.c + b.a};
    a = b = (big){-1, -1, -1};
    __asm__ volatile("" : : "r"(&a), "r"(&b) : "memory");
    return all;
}
camera shift(camera c, float by) {
    for (int i = 0; i < 6; i++) c.all[i] += by * i;
    return c;
}

int64_t labelled(big b) { return b.a + 10; }
extern inline int64_t inlined(big b);
int64_t (both_ways)(big b) { return b.a + 13; }
int64_t many(big b, ...) { return b.a + 14; }
bool is_one(big b) { return b.a == 1; }
int64_t with_color(big b, color c) { return b.a + c; }
int64_t take_partly(partly p) { return p.a * 100 + p.hidden * 10 + p.b; }
partly give_partly(int64_t a) { return (partly){a, 7, a + 1}; }
int64_t take_any(any a) { return a.n; }
int64_t take_wide(wide w) { return w.b; }
double take_precise(precise p) { return p.x; }
int64_t weak_one(big b) { return b.a + 17; }
int64_t used_early(big b) { return b.a + 18; }
int64_t kr_panic(big b) { return b.a + 19; }
int64_t widened(big b, int64_t n, unsigned m) { return b.a * 10000 + n * 1000 + m; }
int64_t other_way(big b, int64_t n) { return b.a * 100 + n; }
