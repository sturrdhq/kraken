#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    float x, y;
} point;

struct rect {
    point at;
    float w, h;
};

typedef struct node node;
struct node {
    node *next;
    const char *name;
    void *data;
    int value;
};

enum mood { CALM, LOUD };
enum side { LEFT = -1, RIGHT = 1 };

typedef struct {
    bool on;
    uint64_t big;
    bool off;
    enum mood mood;
    enum side side;
    int8_t small;
    char letters[8];
    float grid[2][3];
    point corners[2];
    const char *names[2];
    size_t when;
    struct rect inside;
    long type;
} mixed;

// Places that the fields alone wouldn't have.
typedef struct {
    char first;
    int : 0;
    char second;
    int : 0;
} spread;

typedef struct {
    _Alignas(16) char in;
    short fn;
} wide;

// A part without a name, and a type that starts at other places than its numbers have to.
typedef int slow __attribute__((aligned(8)));
typedef struct {
    struct { int a; char b; };
    char c;
    slow d;
} parts;

typedef struct lamp {
    int id;
    bool on;
} lamp;

/* The bytes after `on` are whatever `junk` is, and `on` is not 1. */
static inline void switch_on(lamp *l, int id, int junk) {
    memset(l, junk, sizeof *l);
    l->id = id;
    memset(&l->on, 7, 1);
}

static inline void fill(mixed *m) {
    memset(m, 0, sizeof *m);
    m->on = true, m->big = UINT64_MAX, m->mood = LOUD, m->side = LEFT, m->small = -5, m->when = 99, m->type = -9;
    strcpy(m->letters, "kraken");
    for (int i = 0; i < 6; i++) m->grid[i / 3][i % 3] = (float)i;
    m->corners[1].x = 7, m->names[0] = "first", m->inside.w = 3, m->inside.h = 4;
}

// C can write any number where a `bool` is.
static inline void odd(mixed *m, int on, int off) {
    memset(&m->on, on, 1);
    memset(&m->off, off, 1);
}

static inline int raw(const mixed *m) {
    return *(const uint8_t *)&m->on * 1000 + *(const uint8_t *)&m->off;
}

static inline double area(const struct rect *r) {
    return (double)r->w * r->h;
}

static inline double areas(const struct rect *all, size_t count) {
    double sum = 0;
    for (size_t i = 0; i < count; i++) sum += area(all + i);
    return sum;
}

static inline void grow(struct rect *r, float by) {
    r->w += by, r->h += by;
}

static inline node *first_node(void) {
    static node first = {.name = "one", .value = 1};
    return &first;
}

static inline void link_node(node *n) {
    n->next = first_node(), n->name = "set", n->value = 5;
}

static inline int spread_sum(const spread *s) {
    return s->first * 100 + s->second;
}

static inline int wide_sum(const wide *w) {
    return (size_t)w % 16 == 0 ? w->in * 100 + w->fn : -1;
}

static inline int parts_sum(const parts *p) {
    return p->a * 1000 + p->b * 100 + p->c * 10 + p->d;
}
