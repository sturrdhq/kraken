#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

enum { KEY = 3, TEXT = 7 };

struct common {
    uint32_t type;
    uint32_t window;
};

struct key_event {
    uint32_t type;
    uint32_t window;
    bool down, repeat;
    unsigned mods : 3;
    int32_t key;
};

struct text_event {
    uint32_t type;
    uint32_t window;
    uint64_t time;
    const char *text;
};

struct user_event {
    uint32_t type;
    uint32_t window;
    int32_t code;
    void *data;
};

typedef union event {
    uint32_t type;
    struct common common;
    struct key_event key;
    struct text_event text;
    struct user_event user;
    uint8_t padding[128];
} event;

typedef union {
    int64_t i;
    double f;
    uint8_t bytes[8];
    int64_t many[1];
    bool on;
    struct { float x, y; } unnamed;
} number;

// Some of its fields stand in a gap that the named ones would have anyway.
struct partly {
    uint8_t a;
    uint16_t hidden;
    uint32_t b;
    uint8_t last;
    uint8_t rest;
};

union two { int *a; const char *b; };
typedef union { union two one, other; int n; } pair_of_two;

// Some fields of its parts without a name are further back.
typedef union {
    struct { uint32_t low; int32_t high; };
    struct { uint32_t low; int32_t high; } parts;
    struct { long long key; int *place; };
    int64_t all[2];
    int64_t first;
} large_integer;

// Its union has no name.
struct tagged {
    int kind;
    union { const char *text; double number; };
    int after;
};

static inline double tagged_sum(const struct tagged *t) { return t->kind * 100 + t->number * 10 + t->after; }

struct with_union {
    int32_t kind;
    number value;
    int after[];
};

static inline bool poll(event *e, int32_t round) {
    memset(e, 0, sizeof *e);
    if (round == 0) {
        e->key = (struct key_event){.type = KEY, .window = 1, .down = true, .repeat = round > 0, .mods = 5, .key = 42};
    } else {
        e->text = (struct text_event){TEXT, 2, 0, "typed"};
    }
    return round < 2;
}

static inline uint32_t sum(const struct partly *p) {
    uint32_t sum = 0;
    for (size_t i = 0; i < sizeof *p; i++) sum += ((const uint8_t *)p)[i];
    return sum;
}

static inline void hide(struct partly *p) { p->hidden = 0x0203, p->rest = 4; }

static inline bool is_zero(const event *e) {
    for (size_t i = 0; i < sizeof *e; i++) if (((const char *)e)[i] != 0) return false;
    return true;
}

static inline const char *greeting(void) { return "hello"; }
