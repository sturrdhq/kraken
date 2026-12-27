// It doesn't include its header: this is how the functions look for a compiler that knows no `bool`.
#include <stddef.h>
#include <string.h>

static unsigned char place;
int answers(int n) { return n; }
void sets(unsigned char *one, int n) { if (one) *one = (unsigned char)n; }
void fills(unsigned char *items, size_t count, int n) { memset(items, n, count); }
int gives(int (*f)(int), int n) { return f(n); }
int shows(int (*f)(const unsigned char *), int n) { place = (unsigned char)n; return f(n < 0 ? NULL : &place); }
int lends(int (*f)(unsigned char *), int n) { place = (unsigned char)n; int r = f(&place); return r * 10 + place; }
int shares(int (*f)(void *, const unsigned char *), void *data, int n) { place = (unsigned char)n; return f(data, &place); }
