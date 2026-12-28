#include "marks.h"

#include <valgrind/memcheck.h>

void mark_secret(uint8_t* bytes, size_t len) {
    (void)VALGRIND_MAKE_MEM_UNDEFINED(bytes, len);
}

void mark_public(const uint8_t* bytes, size_t len) {
    (void)VALGRIND_MAKE_MEM_DEFINED(bytes, len);
}
