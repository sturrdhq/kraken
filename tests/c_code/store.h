#ifndef STORE_H
#define STORE_H
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
/* A small library with all kinds of declarations. */
typedef struct store store;
struct entry { int number; };
enum color { RED, GREEN, BLUE };
typedef enum { DOWN = -1, SAME, UP } way;

int store_open(const char *name, store **out);
void store_close(store *s);
const char *store_name(const store *s);
void store_add(store *s, const int64_t *items, size_t n);
int64_t store_total(const store *s);
size_t store_copy(const store *s, int64_t *out, size_t room);
const unsigned char *store_bytes(store *s, unsigned int *len);
struct entry *store_entry(store *s, int number);
int entry_number(const struct entry *e);
const char *store_find(store *s, const char *name);
enum color next_color(enum color c);
way turn(way w);
long sum_long(const long *items, unsigned int n);
double half(double x);
float halff(float x);
_Bool is_even(int n);
uint8_t low_byte(unsigned int n);
int fill(void *out, int c, size_t n);
int make_text(void **out);
void free_text(void *p);
int by_value(struct entry e);
void each(void (*f)(int));
int gone(int x) __attribute__((unavailable("use half")));
int print_all(const char *text, va_list values);
/* Kraken calls the function and not this macro. */
#define low_byte(n) low_byte(n, 1)
#define TWICE(x) ((x) * 2)
static inline int in_header(int x) { char c = x; return c; }
#endif
