#include "store.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct store { char *name; int64_t *items; size_t n; struct entry entry; };

int store_open(const char *name, store **out) {
    *out = NULL;
    if (name[0] == 0) return 1;
    store *s = calloc(1, sizeof *s);
    s->name = strdup(name);
    *out = s;
    return 0;
}
void store_close(store *s) { printf("closed %s\n", s->name); fflush(stdout); free(s->name); free(s->items); free(s); }
const char *store_name(const store *s) { return s->name; }
void store_add(store *s, const int64_t *items, size_t n) {
    s->items = realloc(s->items, (s->n + n + 1) * sizeof *items);
    memcpy(s->items + s->n, items, n * sizeof *items);
    s->n += n;
}
int64_t store_total(const store *s) { int64_t t = 0; for (size_t i = 0; i < s->n; i++) t += s->items[i]; return t; }
size_t store_copy(const store *s, int64_t *out, size_t room) {
    size_t n = s->n < room ? s->n : room;
    if (n) memcpy(out, s->items, n * sizeof *out);
    return n;
}
const unsigned char *store_bytes(store *s, unsigned int *len) { *len = (unsigned)strlen(s->name); return (const unsigned char *)s->name; }
struct entry *store_entry(store *s, int number) { s->entry.number = number; return &s->entry; }
int entry_number(const struct entry *e) { return e->number; }
const char *store_find(store *s, const char *name) { return strcmp(s->name, name) == 0 ? s->name : NULL; }
enum color next_color(enum color c) { return c == BLUE ? RED : (enum color)(c + 1); }
way turn(way w) { return (way)-w; }
long sum_long(const long *items, unsigned int n) { long t = 0; for (unsigned i = 0; i < n; i++) t += items[i]; return t; }
double half(double x) { return x / 2; }
float halff(float x) { return x / 2; }
_Bool is_even(int n) { return n % 2 == 0; }
uint8_t (low_byte)(unsigned int n) { return (uint8_t)n; }
int fill(void *out, int c, size_t n) { memset(out, c, n); return (int)n; }
int make_text(void **out) { *out = strdup("made in C"); return 0; }
void free_text(void *p) { free(p); }
int print_all(const char *text, va_list values) { return vprintf(text, values); }
int by_value(struct entry e) { return e.number; }
void each(void (*f)(int)) { f(1); }
