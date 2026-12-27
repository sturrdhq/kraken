// Another compiler, or C code that copies bytes, can give any number for `true`.
#include <stdbool.h>
#include <stddef.h>

bool answers(int n);
void sets(bool *one, int n);
void fills(bool *items, size_t count, int n);
int reads(const bool *items, size_t count);
int gives(int (*f)(bool), int n);
int shows(int (*f)(const bool *), int n);
int lends(int (*f)(bool *), int n);
int lends_constant(int (*f)(bool *));
int shares(int (*f)(void *, const bool *), void *data, int n);
