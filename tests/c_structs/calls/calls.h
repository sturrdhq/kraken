#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct { int64_t a, b, c; } big;
typedef struct { float x, y; } point;
typedef struct { double x, y, z, w; } quad;
typedef struct { bool on; int8_t n; } flags;
typedef struct { int64_t a, hidden, b; } partly;
typedef union { int64_t n; double d; } any;
typedef struct { _Alignas(16) int64_t a; int64_t b, c; } wide;
typedef struct { long double x; } precise;
typedef struct { int64_t all[40]; } large;
typedef struct { float all[6]; } camera;
typedef struct { float first; camera two[2]; } film;
typedef enum { RED, BLUE } color;

// Each of these can be called by its name.
big make(int64_t a);
int64_t sum(big b);
big step(big b);
int64_t spoil(big b);
int64_t spoil_both(big a, big b);
point turn(point p, float by);
quad scale(quad q, double by);
flags flip(flags f);
large grow(large l);
int64_t with_numbers(int8_t a, uint8_t b, int16_t c, uint16_t d, int e, unsigned f, bool g, big h);
int64_t with_text(const char *text, big b, int64_t *out);
void nothing(big b);
big kept(void);
big mix(const big *p, big b);
big blend(big a, big b);
camera shift(camera c, float by);

// These only through the small function.
#ifdef __APPLE__
#define LABEL(name) "_" name
#else
#define LABEL(name) name
#endif
int64_t labelled(big b) __asm__(LABEL("other_name"));
static inline int64_t in_header(big b) { return b.a + 1; }
inline int64_t inlined(big b) { return b.a + 2; }
#define renamed sum
#define only_macro(b) sum(b)
int64_t both_ways(big b);
#define both_ways(b) ((both_ways)(b) + 1000)
int64_t many(big b, ...);
bool is_one(big b);
int64_t with_color(big b, color c);
int64_t take_partly(partly p);
partly give_partly(int64_t a);
int64_t take_any(any a);
int64_t take_wide(wide w);
double take_precise(precise p);
int64_t weak_one(big b) __attribute__((weak));
int64_t used_early(big b);
static inline int64_t uses_it(big b) { return used_early(b); }
int64_t kr_panic(big b);
// The program has an `i32` and a `u8` for these numbers.
int64_t widened(big b, int64_t n, unsigned m);
#ifdef __x86_64__
int64_t other_way(big b, int64_t n) __attribute__((ms_abi));
#else
int64_t other_way(big b, int64_t n) __attribute__((aarch64_vector_pcs));
#endif
