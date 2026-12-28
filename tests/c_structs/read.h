#include <stdint.h>
#include <time.h>
typedef struct { int32_t kind; union { struct { int32_t code; float x; } key; uint8_t all[120]; } in; } event;
typedef struct __attribute__((packed)) { char tag; double four[4]; } packed;
typedef struct { _Bool on; const char *name; } entry;
struct hidden;
static event *next(void) { static event e; e.kind++; e.in.key.code = e.kind * 2; e.in.key.x = 0.5f; return &e; }
static const packed *odd(void) { static const packed p = {'a', {1, 2, 3, 4}}; return &p; }
static const double *inside(void) { return (const double *)odd()->four; }
static const entry *one(void) { static union { unsigned char b[sizeof(entry)]; entry e; } u; u.e.name = "one"; u.b[0] = 7; return &u.e; }
static const _Bool *flag(void) { return &one()->on; }
static const char *const *names(void) { static const char *n[] = {"a", 0}; return n; }
static struct hidden *none_known(void) { return (struct hidden *)1; }
