#include <stddef.h>
#include <stdint.h>

/// For valgrind, these bytes are now like memory that was never written.
void mark_secret(uint8_t* bytes, size_t len);
/// And these are like all others again.
void mark_public(const uint8_t* bytes, size_t len);
