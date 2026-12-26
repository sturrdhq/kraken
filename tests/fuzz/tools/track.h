#include <stdlib.h>
#include <stdio.h>
static _Atomic long kr_live; /* tasks of a program can run on several threads */
static void kr_rep(void){ if(kr_live) fprintf(stderr,"LEAKED %ld blocks\n",(long)kr_live); }
__attribute__((constructor)) static void kr_ini(void){ atexit(kr_rep); }
static inline void* t_malloc(size_t n){ void*p=malloc(n); if(p)kr_live++; return p; }
static inline void* t_calloc(size_t a,size_t b){ void*p=calloc(a,b); if(p)kr_live++; return p; }
static inline void* t_realloc(void*q,size_t n){ void*p=realloc(q,n); if(!q&&p)kr_live++; return p; }
static inline void t_free(void*p){ if(p)kr_live--; free(p); }
#define malloc t_malloc
#define calloc t_calloc
#define realloc t_realloc
#define free t_free
