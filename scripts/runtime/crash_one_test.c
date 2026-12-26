/* Checks `kr_crash_catch` in a program that uses it only once. It needs `-fexceptions`. It is on its
 * own, because clang does more with a function that has only one use. */
#define KR_TASKS 1
#define KR_CLEANS_UP 1
#include "kraken_rt.h"
#include "clock.h"
#include "sync.h"

static void number_close(int* n) { printf("%s%d", *n == 2 ? "closed " : " and ", *n); }

static void crashes(void* arg) {
    __attribute__((cleanup(number_close))) int first = 1;
    __attribute__((cleanup(number_close))) int second = 2;
    if (arg == NULL) kr_panic("the only crash");
    printf("%d and %d went on\n", first, second);
}

int main(void) {
    bool crashed = kr_crash_catch(crashes, NULL);
    printf("\n");
    return crashed ? 0 : 1;
}
