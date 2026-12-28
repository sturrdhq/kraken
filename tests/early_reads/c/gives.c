#define _GNU_SOURCE
#include "gives.h"
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>

static int32_t *given;

static int32_t *new_number(int32_t value) {
    given = mmap(NULL, (size_t)sysconf(_SC_PAGESIZE), PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (given == MAP_FAILED) abort();
    *given = value;
    return given;
}

void gives(void (*f)(const int32_t *number)) { f(new_number(5)); }
void gives_with(void (*f)(void *data, int32_t *number), void *data) { f(data, new_number(6)); }
void takes_back(void) { mprotect(given, (size_t)sysconf(_SC_PAGESIZE), PROT_NONE); }
