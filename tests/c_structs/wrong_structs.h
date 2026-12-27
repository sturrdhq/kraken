#include <stddef.h>
#include <stdint.h>

typedef struct {
    float x, y;
} point;

enum mode { SLOW, FAST };

typedef struct {
    unsigned int count;
    const char *name;
    char *own;
    enum { BELOW = -1 } sign;
    enum mode mode;
    float grid[4][2];
    char letters[3];
    point at;
    point *many;
    void (*call)(int);
    long double wide;
    union { int a; float b; } either;
} all;

typedef struct { int a; int hidden; char last; } more;
typedef struct { int hidden; int a; } before;
typedef struct { uint8_t a, b; int c; } gap;
typedef struct { unsigned a : 3; int b; } bits;
typedef struct __attribute__((packed)) { char a; int b; } packed;
typedef union { int a; float b; } either;
typedef struct { int kind; union { int a; float b; }; } nameless;
typedef struct { int n; char data[]; } open;
typedef struct { _Alignas(32) int n; } far;
typedef struct { _Atomic int n; } atom;
typedef struct hidden hidden;
