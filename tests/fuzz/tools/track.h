/* This file is the first to include a system header, so on Linux it has to ask for all that the runtime needs. */
#define _GNU_SOURCE 1
#include <stdlib.h>
#include <stdio.h>
/* Tasks of a program can run on several threads. In a program with several files, one has KR_TRACK_ONCE, and the others KR_TRACK_EXTERN. */
#if defined(KR_TRACK_EXTERN)
extern _Atomic long kr_live;
#else
#if defined(KR_TRACK_ONCE)
_Atomic long kr_live;
#else
static _Atomic long kr_live;
#endif
static void kr_rep(void){ if(kr_live) fprintf(stderr,"LEAKED %ld blocks\n",(long)kr_live); }
__attribute__((constructor)) static void kr_ini(void){ atexit(kr_rep); }
#endif
static inline void* t_malloc(size_t n){ void*p=malloc(n); if(p)kr_live++; return p; }
static inline void* t_calloc(size_t a,size_t b){ void*p=calloc(a,b); if(p)kr_live++; return p; }
static inline void* t_realloc(void*q,size_t n){ void*p=realloc(q,n); if(!q&&p)kr_live++; return p; }
static inline void t_free(void*p){ if(p)kr_live--; free(p); }
#define malloc t_malloc
#define calloc t_calloc
#define realloc t_realloc
#define free t_free
