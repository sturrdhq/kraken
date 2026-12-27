#include "calls.h"
#include <stdarg.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>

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
