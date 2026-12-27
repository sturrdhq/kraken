#ifndef SHAPES_H
#define SHAPES_H
#include <stdlib.h>
typedef struct pen pen;
struct pen { int width; int drawn; };
typedef struct { float x, y; } Point;
typedef struct { unsigned kind; int extra; Point at; } Click;
typedef union { unsigned kind; Click click; int numbers[16]; } Event;
enum { KIND_NONE, KIND_CLICK = 7, KIND_END };
#define MOST_POINTS 3
#define NAME "shapes"
static inline pen *pen_new(int width) { pen *p = malloc(sizeof *p); p->width = width; p->drawn = 0; return p; }
static inline void pen_free(pen *p) { free(p); }
static inline int pen_draw(pen *p, const Point *points, size_t n) { p->drawn += (int)n; return p->width * p->drawn + (int)points[n - 1].x; }
static inline _Bool next_event(Event *e) {
    static int left = 3;
    if (left == 0) return 0;
    left--;
    e->kind = left == 1 ? KIND_CLICK : left == 0 ? KIND_END : KIND_NONE;
    if (left == 1) { e->click.at.x = 1.5f; e->click.at.y = 2; }
    return 1;
}
static inline void each_point(int n, void (*f)(void *, Point *), void *data) {
    for (int i = 0; i < n; i++) { Point p = {(float)i, (float)i * 2}; f(data, &p); }
}
#endif
