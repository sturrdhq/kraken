#define _POSIX_C_SOURCE 200809L
#include "calls.h"
#include <fcntl.h>
#include <stdarg.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

struct room { int number; };

void call_now(plain f) { f(); }
void call_often(plain f, int times) { for (int i = 0; i < times; i++) f(); }

int8_t small(int8_t (*f)(int8_t, uint16_t, bool, float)) { return f(-5, 65000, true, 1.5f); }

double many(double (*f)(int32_t, int64_t, float, double, int32_t, int64_t, float, double, uint32_t, int64_t, uint8_t, int16_t)) {
    return f(-1, -2, 3.5f, 4.25, -5, -6, 7.5f, 8.25, 4000000000u, -10, 200, -12);
}

long sizes(long (*f)(size_t, long, unsigned long long)) { return f(3, -4, 5); }
int moods(int (*f)(enum mood, unsigned)) { return f(LOUD, 7); }

bool texts(bool (*f)(const char *, void *)) { return f("a text of C", NULL); }

static room only = {7};
room *rooms(room *(*f)(room *, room *)) { return f(&only, NULL); }
int room_number(const room *one) { return one->number; }

int changes(void (*f)(int *)) {
    int n = 1;
    f(&n);
    f(&n);
    return n;
}

int two(void (*f)(int *, const int *), bool same) {
    int a = 1, b = 2;
    f(&a, same ? &a : &b);
    return a;
}

int nothing(int (*f)(const int *)) { return f(NULL); }

static plain kept[8];
void keep(plain f) {
    for (int i = 0; i < 8; i++) if (!kept[i]) { kept[i] = f; return; }
}
bool forget(plain f) {
    for (int i = 0; i < 8; i++) if (kept[i] == f) { kept[i] = NULL; return true; }
    return false;
}
int asks(int (*f)(int n), int n) { return f ? f(n) : -1; }
room *opens(const float *volume, void (*fill)(void *user, room *where, int more), void *user) {
    static room made = {7};
    if (fill) fill(user, &made, *volume > 1);
    return fill ? &made : NULL;
}
int call_kept(void) {
    int n = 0;
    for (int i = 0; i < 8; i++) if (kept[i]) { kept[i](); n++; }
    return n;
}

int takes_any(void *any) { return any != NULL; }
int takes_flag(bool flag) { return flag; }
int takes_rest(int count, ...) {
    va_list rest;
    va_start(rest, count);
    for (int i = 0; i < count; i++) va_arg(rest, plain)();
    va_end(rest);
    return count;
}

bool stays_on_thread(plain f) {
    pthread_t before = pthread_self();
    f();
    return pthread_equal(before, pthread_self());
}

static void *run(void *f) {
    plain call;
    memcpy(&call, &f, sizeof(f));
    call();
    return NULL;
}

void on_threads(plain f, int count) {
    pthread_t all[64];
    void *data;
    memcpy(&data, &f, sizeof(f));
    for (int i = 0; i < count; i++) pthread_create(&all[i], NULL, run, data);
    for (int i = 0; i < count; i++) pthread_join(all[i], NULL);
}

void clicks(void (*clicked)(void *, int), void *data) { for (int i = 0; i < 4; i++) clicked(data, i % 2); }

int repeats(void *user, int times, int (*f)(int, const void *)) {
    int n = 1;
    for (int i = 0; i < times; i++) n = f(n, user);
    return n;
}

int each_row(int count, int (*row)(void *, int), void *user) {
    if (!row) return user ? -2 : -1;
    int end = 0;
    for (int n = 0; n < count && end == 0; n++) end = row(user, n);
    return end;
}

void both(void (*a)(void *), void *for_a, void (*b)(void *, double), void *for_b) {
    a(for_a);
    b(for_b, 1.5);
    a(for_a);
}

void sorts(int *items, size_t count, int (*compare)(const int *, const int *, void *), void *data) {
    for (size_t i = 1; i < count; i++) {
        for (size_t j = i; j > 0 && compare(&items[j - 1], &items[j], data) > 0; j--) {
            int item = items[j];
            items[j] = items[j - 1];
            items[j - 1] = item;
        }
    }
}

static int (*running)(int, void *);
static void *data_of_running;
int again(int (*f)(int, void *), void *data) {
    running = f;
    data_of_running = data;
    int result = f(0, data);
    running = NULL;
    return result;
}
int once_more(int depth) { return running && depth < 3 ? running(depth + 1, data_of_running) : depth; }

bool stays_with(void (*f)(void *), void *data) {
    pthread_t before = pthread_self();
    f(data);
    return pthread_equal(before, pthread_self());
}

static struct { int (*f)(void *, int); void *data; void (*done)(void *); } now;
void no_event(void) {
    void *data = now.data;
    void (*done)(void *) = now.done;
    memset(&now, 0, sizeof(now));
    if (done) done(data);
}
void on_event(int (*f)(void *, int), void *data, void (*done)(void *)) {
    no_event();
    now.f = f, now.data = data, now.done = done;
}
int event(int n) { return now.f ? now.f(now.data, n) : -1; }
bool is_event(int (*f)(void *, int), void *data) { return f == now.f && data == now.data; }
static atomic_int told, was_freed;
static void *frees(void *unused) {
    while (!atomic_load(&told)) sched_yield();
    no_event();
    atomic_store(&was_freed, 1);
    return unused;
}
void a_thread_frees(void) {
    pthread_t thread;
    if (pthread_create(&thread, NULL, frees, NULL) == 0) pthread_detach(thread);
}
void tell(void) { atomic_store(&told, 1); }
int is_freed(void) { return atomic_load(&was_freed); }
static void *feeds(void *unused) {
    int pipe = open("pipe", O_WRONLY);
    no_event();
    close(pipe);
    return unused;
}
void a_thread_feeds(void) {
    pthread_t thread;
    if (mkfifo("pipe", 0600) == 0 && pthread_create(&thread, NULL, feeds, NULL) == 0) pthread_detach(thread);
}
static struct { void *data; void (*done)(void *); int stop; } searching;
static void *frees_after_stop(void *unused) {
    while (!__atomic_load_n(&searching.stop, __ATOMIC_SEQ_CST)) sched_yield();
    searching.done(searching.data);
    return unused;
}
void search(void (*f)(void *, int *), void *data, void (*done)(void *)) {
    pthread_t thread;
    searching.data = data, searching.done = done, searching.stop = 0;
    if (pthread_create(&thread, NULL, frees_after_stop, NULL) != 0) return;
    f(data, &searching.stop);
    pthread_join(thread, NULL);
}
int parts_set(void) { return (now.f != NULL) + (now.data != NULL) + (now.done != NULL); }

static struct { void (*f)(void *); void *data; void (*done)(void *); } next;
void later(void (*f)(void *), void *data, void (*done)(void *)) { next.f = f, next.data = data, next.done = done; }
bool run_later(void) {
    if (!next.f) return false;
    next.f(next.data);
    next.done(next.data);
    next.f = NULL;
    return true;
}

bool stays_until_freed(void (*f)(void *), void *data, void (*done)(void *)) {
    pthread_t before = pthread_self();
    f(data);
    done(data);
    return pthread_equal(before, pthread_self());
}

struct shared { void (*f)(void *); void *data; void (*done)(void *); int left; pthread_mutex_t lock; };
static void *run_shared(void *of) {
    struct shared *all = of;
    for (int i = 0; i < 50; i++) all->f(all->data);
    pthread_mutex_lock(&all->lock);
    bool is_last = --all->left == 0;
    pthread_mutex_unlock(&all->lock);
    if (is_last) all->done(all->data);
    return NULL;
}
void threads_keep(void (*done)(void *), int count, void (*f)(void *), void *data) {
    pthread_t threads[16];
    struct shared all = {f, data, done, count, PTHREAD_MUTEX_INITIALIZER};
    for (int i = 0; i < count; i++) pthread_create(&threads[i], NULL, run_shared, &all);
    for (int i = 0; i < count; i++) pthread_join(threads[i], NULL);
}

static struct { int (*f)(int, void *); void *data; } ever;
void always(int (*f)(int, void *), void *data) { ever.f = f, ever.data = data; }
int call_always(int n) { return ever.f(n, ever.data); }

int maybe(int (*f)(int)) { return f ? f(20) : -1; }

static input make(int kind) { return (input){.kind = kind, .at = {kind * 1.5f, -kind}, .down = kind % 2, .key = "key", .when = 1000 + kind}; }
int send_inputs(bool (*f)(void *, const input *), void *user) {
    int n = 0;
    for (int kind = 1; kind <= 4; kind++) {
        input one = make(kind);
        n += f(user, &one);
    }
    return n;
}
float move_input(void (*f)(input *, int *)) {
    input one = make(3);
    int count = 1;
    f(&one, &count);
    return one.at.x * 100 + one.at.y * 10 + count + (one.down ? 0.5f : 0);
}
int ask_input(int (*f)(const input *), bool has_one) {
    input one = make(7);
    return f(has_one ? &one : NULL);
}
int same_input(void (*f)(input *, float *)) {
    input one = make(2);
    f(&one, &one.at.y);
    return one.kind;
}
static struct { bool (*f)(void *, input *); void *user; void (*done)(void *); } watching;
void watch(bool (*f)(void *, input *), void *user, void (*done)(void *)) {
    if (watching.done) watching.done(watching.user);
    watching.f = f, watching.user = user, watching.done = done;
}
bool send_input(int kind) {
    input one = make(kind);
    return watching.f && watching.f(watching.user, &one) && one.kind == 0;
}

int32_t send_any(bool (*f)(void *user, any_input *input), void *user, int32_t count) {
    int32_t all = 0;
    for (int32_t i = 0; i < count; i++) {
        any_input input = {0};
        if (i % 2 == 1) {
            input.key = (key_input){.kind = 1, .code = i * 10};
            memset(&input.key.down, 96, 1);
        } else {
            input.text = (text_input){.kind = 2, .text = "typed"};
        }
        if (f(user, &input)) all += input.kind == 1 ? input.key.code : 1000;
    }
    return all;
}
