#pragma once
#include <stdlib.h>

typedef struct { float x, y; } vec2;
typedef struct { double x, y, w, h; } rect;
typedef struct { long long a, b, c; } three;
typedef struct { unsigned char all[100]; int last; } large;
typedef struct { unsigned char a, b, c; } color;
typedef struct { vec2 at; color of; } dot;
struct empty_bits { float x; unsigned : 32; };
struct __attribute__((aligned(16))) wide { int a, b; };
struct fixed { const int a; volatile int b; };
struct answer { _Bool yes; };
struct hidden { float x; int secret; };
struct many { const char *name; int secret[20]; };
typedef union { float f; double d; } number;
typedef struct { int kind; number value; } tagged;
struct only { int a; };
typedef struct pair { int a, b; } pair;
typedef pair *handle;

static vec2 add(vec2 a, vec2 b) { return (vec2){a.x + b.x, a.y + b.y}; }
static rect grow(rect r, double by) { return (rect){r.x - by, r.y - by, r.w + 2 * by, r.h + 2 * by}; }
static three turn(three t) { return (three){t.c, t.a, t.b}; }
static large fill(large l, int by) {
    for (int i = 0; i < 100; i++) l.all[i] += by;
    l.last += by;
    return l;
}
static color mix(int part, color a, color b) { return part ? (color){a.a, b.b, a.c} : b; }
static dot move(dot d, vec2 by) { return (dot){add(d.at, by), d.of}; }
static struct empty_bits half(struct empty_bits v) { return (struct empty_bits){v.x / 2}; }
static struct wide flip(struct wide v) { return (struct wide){v.b, v.a}; }
static struct fixed next(struct fixed v) { return (struct fixed){v.a + 1, v.b + 1}; }
static struct answer other(struct answer v) { return (struct answer){!v.yes}; }
static struct answer odd_answer(void) {
    struct answer v;
    *(unsigned char *)&v = 200;
    return v;
}
static struct hidden hide(float x) { return (struct hidden){x, 7}; }
static int secret(struct hidden h) { return h.secret; }
static struct many name_it(const char *name) {
    struct many v = {name};
    for (int i = 0; i < 20; i++) v.secret[i] = i;
    return v;
}
static int last(struct many v) { return v.name ? v.secret[19] : -1; }
static number twice(number n) { return (number){.d = n.d * 2}; }
static tagged tag(tagged t, double by) { return (tagged){t.kind + 1, {.d = t.value.d + by}}; }
// The first values fill the registers, so that some structs are in memory.
static double everything(int a, int b, int c, int d, int e, int f, int g, vec2 h, vec2 i, vec2 j, vec2 k, color l, rect m,
                  struct hidden n, three o, int p) {
    return a + b + c + d + e + f + g + h.x + i.y + j.x + k.y + l.a + l.b + l.c + m.x + m.h + n.x + n.secret + o.a + o.c + p;
}
static int two(large a, int n) { return a.last * 100 + n; }
static int both(int n, large a) { return a.last * 100 + n; }
static int change_and_read(large *a, large b) { a->last += 100; return a->last * 1000 + b.last; }
static int own(large a, large b) { a.last++; return a.last * 1000 + b.last; }
static void odd(struct answer *a) { *(unsigned char *)a = 7; }
static int byte(struct answer a) { return *(unsigned char *)&a; }
// Four vectors are in registers, although this is large.
typedef float four __attribute__((vector_size(16)));
typedef struct { four rows[4]; } matrix;
static matrix make(float x) {
    matrix m;
    for (int i = 0; i < 16; i++) m.rows[i / 4][i % 4] = x * i;
    return m;
}
static float sum(matrix m, float by) {
    float all = 0;
    for (int i = 0; i < 16; i++) all += m.rows[i / 4][i % 4] * by;
    return all;
}
#define LENGTH(v) ((v).x * (v).x + (v).y * (v).y)

static pair *point(pair *p) { return p; }
static pair swap(const pair *p, pair q) { return (pair){p->a, q.b}; }
static int count(vec2 a, pair b) { return a.x + b.b; }
static handle open_it(void) { return 0; }
static long double wide_number(void) { return 1; }
static void take(struct only o, int n) { (void)o, (void)n; }
static void call(void (*f)(pair)) { f((pair){1, 2}); }
