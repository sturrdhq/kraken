#pragma once
#include <errno.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>

#define MOST 0xFFFFFFFFFFFFFFFFull
#define LEAST INT64_MIN
#define LETTER 'a'
#define HELLO "hello " "wor\0ld \xc3\xa9"
#define NOTHING ""
#define ZERO 0
#define THREE 3
#define SMALL (-128)
#define YES true
#define HALF 0.5f
#define FIFTH 0.2f
#define TENTH 0.1
#define NO_NUMBER NAN
#define NEVER_ENDS INFINITY
#define BELOW_ZERO -0.0
#define PAIR (1, 2)
// What the compiler looks for in the answers of clang, with the number of a question.
#define MARKED "KRAKEN-ANSWER-1\0\2\0\0\0\0\0\0\0\7KRAKEN-ANSWER-1\0\177\177\177\177\177\177\177\177"

enum color { RED, GREEN = 5, BLUE = -2 };
static const int FIXED = 9;

// None of these can be a constant in Kraken.
extern const int OUTSIDE;
int twice(int x);
static const char LETTERS[] = "abc";
#define NOT_UTF8 "\xff\xfe"
#define WIDE u"abc"
#define POINTER ((void *)-1)
#define EMPTY
#define SIZE 800, 600
#define SEMICOLON 5;
#define TWICE(x) ((x) * 2)
