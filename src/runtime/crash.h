/* ============================================================================
 * Crashes of one task
 *
 * In a program that can start tasks (KR_CLEANS_UP), a crash ends only its task.
 * ============================================================================ */

#if defined(KR_CLEANS_UP)

/* Closes what the task owns and ends the task, or ends the program if that is not possible. */
KR_CRASH_LINK _Noreturn void kr_crash(void) { abort(); }

/* A crash between these two ends the whole program. They can be nested. */
KR_CRASH_LINK void kr_crash_off(void) {}
KR_CRASH_LINK void kr_crash_on(void) {}

/* The exit code of the program: not 0 if a task has crashed. */
KR_CRASH_LINK int kr_exit_code(int code) { return code; }

#endif
