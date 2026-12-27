// A C library that calls the functions it gets, in every way that real ones do.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef void (*plain)(void);
typedef struct room room;
enum mood { CALM, LOUD };

void call_now(plain f);
void call_often(plain f, int times);

// Values: small ones, more than fit in registers, and pointers.
int8_t small(int8_t (*f)(int8_t, uint16_t, bool, float));
double many(double (*f)(int32_t, int64_t, float, double, int32_t, int64_t, float, double, uint32_t, int64_t, uint8_t, int16_t));
long sizes(long (*f)(size_t count, long a, unsigned long long b));
int moods(int (*f)(enum mood now, unsigned flags));
bool texts(bool (*f)(const char *name, void *data));
room *rooms(room *(*f)(room *one, room *none));
int room_number(const room *one);
int changes(void (*f)(int *place));
int two(void (*f)(int *a, const int *b), bool same);
int nothing(int (*f)(const int *place));

// Places where C doesn't say that it wants a function.
int takes_any(void *any);
int takes_flag(bool flag);
int takes_rest(int count, ...);
int takes_old();
#define takes_macro(any) ((any) != 0)

// Finds a function by its address, as libraries do that can forget one.
void keep(plain f);
bool forget(plain f);
int call_kept(void);

// Whether C is still on the same thread after the call.
bool stays_on_thread(plain f);
// Calls it on so many threads that Kraken didn't start.
void on_threads(plain f, int count);
