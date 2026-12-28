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
// It makes the function fit, whatever it is. And there is a function with nearly the same name.
static inline void call_with(void (*f)(int), int n) { f(n); }
static inline void casts2(void (*f)(int64_t), int n) { f(n); }
#define casts(f, n) call_with((void (*)(int))(f), n)
#define calls_twice(f, n) do { call_with(f, n); call_with(f, n); } while (0)

// Finds a function by its address, as libraries do that can forget one.
void keep(plain f);
bool forget(plain f);
int call_kept(void);
// Both also take NULL.
int asks(int (*f)(int n), int n);
room *opens(const float *volume, void (*fill)(void *user, room *where, int more), void *user);

// Whether C is still on the same thread after the call.
bool stays_on_thread(plain f);
// Calls it on so many threads that Kraken didn't start.
void on_threads(plain f, int count);

// A `void *` for the data of the function, which the function gets back: first, last, and as a pointer to something constant.
void clicks(void (*clicked)(void *data, int id), void *data);
int repeats(void *user, int times, int (*f)(int n, const void *user));
// Also takes NULL, as sqlite3_exec. It stops as soon as `row` doesn't give 0.
int each_row(int count, int (*row)(void *user, int n), void *user);
void both(void (*a)(void *), void *for_a, void (*b)(void *, double), void *for_b);
void walk(const char *path, void *user, void (*f)(void *user, const char *name));
void each_name(void (*f)(void *user, const char *name), const char *names);
void each_word(void (*f)(const char *word), void *user);
void keep_names(void (*f)(void *user, const char *name), void *user, void (*done)(char *user));
void keep_text(void (*f)(const char *name), const char *text, void (*done)(const char *text));
void sorts(int *items, size_t count, int (*compare)(const int *a, const int *b, void *data), void *data);
// Structs of C, which C gives with a pointer.
typedef struct { float x, y; } spot;
typedef struct { int kind; spot at; bool down; char key[8]; long when; } input;
int send_inputs(bool (*f)(void *user, const input *one), void *user);
float move_input(void (*f)(input *one, int *count));
int ask_input(int (*f)(const input *one), bool has_one);
int same_input(void (*f)(input *one, float *x));
void watch(bool (*f)(void *user, input *one), void *user, void (*done)(void *user));
bool send_input(int kind);

// `once_more` calls the function that `again` has, while that still runs.
int again(int (*f)(int depth, void *data), void *data);
int once_more(int depth);
// Whether it is still the same thread after `f`.
_Bool stays_with(void (*f)(void *data), void *data);

// Functions that C keeps with their data. `done` frees the data when C doesn't need it any more: once there is another
// function, or after `run_later`, or after the last thread.
void on_event(int (*f)(void *data, int n), void *data, void (*done)(void *data));
int event(int n);
void no_event(void);
int parts_set(void);
bool is_event(int (*f)(void *data, int n), void *data);
// Another thread calls `no_event` once somebody has called `tell`.
void a_thread_frees(void);
void tell(void);
int is_freed(void);
// Another thread calls `no_event` once somebody opens the file `pipe`.
void a_thread_feeds(void);
// Another thread frees it once it has set `*stop`.
void search(void (*f)(void *data, int *stop), void *data, void (*done)(void *data));
void later(void (*f)(void *data), void *data, void (*done)(void *data));
bool run_later(void);
// Calls it and frees it at once. Whether C is still on the same thread then.
bool stays_until_freed(void (*f)(void *data), void *data, void (*done)(void *data));
void threads_keep(void (*done)(void *data), int count, void (*f)(void *data), void *data);
// This one is never freed.
void always(int (*f)(int n, void *data), void *data);
int call_always(int n);
// A function can be missing.
int maybe(int (*f)(int n));

// All of them begin with the kind, as in SDL.
typedef struct { uint32_t kind; int32_t code; bool down; } key_input;
typedef struct { uint32_t kind; const char *text; } text_input;
typedef union { uint32_t kind; key_input key; text_input text; char room[128]; } any_input;
int32_t send_any(bool (*f)(void *user, any_input *input), void *user, int32_t count);
