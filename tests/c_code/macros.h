// Macros that look like functions. Only their call says what they are.
#include <stdio.h>

static inline int other_name(int n) { return n; }
#define say(n) do { printf("say %d\n", n); fflush(stdout); } while (0)
#define say_in_block(n) { printf("block %d\n", n); fflush(stdout); }
#define say_if(n) if (n) { printf("if %d\n", n); fflush(stdout); }
#define say_twice(n) printf("one %d\n", n); printf("two %d\n", n); fflush(stdout);
#define say_nothing(n)
#define say_hello() do { \
    printf("hello\n"); \
    fflush(stdout); \
} while (0)
#define say_value(n) (void)(printf("value %d\n", n), fflush(stdout))
#define add_one(n) ((n) + 1)

#define leaves(n) do { if (n) return; printf("not here\n"); } while (0)
#define needs_more(n) do { not_in_any_header(n); } while (0)
#define takes_two(a, b) do { printf("%d\n", (a) + (b)); } while (0)
#define reads_field(p) do { printf("%d\n", (p)->x); } while (0)
#define other_names(n) do { (void)(n); } while (0)
