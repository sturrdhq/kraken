/* What the rest of the runtime calls in a program that collects output, see `runtime/writer.h`. In all other programs, this
   is nothing. */
#if defined(KR_WRITERS)
extern void kr_writers_here(void) KR_HIDDEN;
extern void kr_writers_lock(FILE* file) KR_HIDDEN;
extern void kr_writers_before_crash(bool in_line) KR_HIDDEN;
extern bool kr_writers_in_line(void) KR_HIDDEN;
extern void kr_writers_crash(bool in_handler) KR_HIDDEN;
#else
#define kr_writers_here() ((void)0)
#define kr_writers_lock(file) flockfile(file)
#define kr_writers_before_crash(in_line) ((void)0)
#define kr_writers_in_line() false
#define kr_writers_crash(in_handler) ((void)0)
#endif
