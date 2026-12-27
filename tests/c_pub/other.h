/* Another library that has two of the same names. */
typedef struct { double x, y, z; } Point;
#define MOST_POINTS 50
static inline double pen_draw(const Point *p) { return p->x + p->y + p->z; }
