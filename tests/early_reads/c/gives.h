#include <stdint.h>

// Both give `f` a number in a block of its own.
void gives(void (*f)(const int32_t *number));
void gives_with(void (*f)(void *data, int32_t *number), void *data);

// Takes the number back, also while `f` runs. Nobody can read it after that.
void takes_back(void);
