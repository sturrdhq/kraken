/* For the tests in this folder. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>

/* The most memory that this program had at once until now, in bytes. On Linux, `ru_maxrss` begins with the memory of the
 * program that started this one, here all tests together. That could hide what is lost.
 * A test doesn't ask for it with the sanitizers, because they need a lot of memory themselves. */
__attribute__((unused)) static size_t most_memory(void) {
    size_t most = 0;
#if defined(__APPLE__)
    struct rusage used;
    if (getrusage(RUSAGE_SELF, &used) == 0) most = (size_t)used.ru_maxrss;
#else
    char line[256];
    FILE* status = fopen("/proc/self/status", "r");
    while (status != NULL && fgets(line, sizeof(line), status) != NULL) {
        if (strncmp(line, "VmHWM:", 6) == 0) most = strtoul(line + 6, NULL, 10) * 1024u;
    }
    if (status != NULL) fclose(status);
#endif
    if (most == 0) {
        fputs("FAILED: the system doesn't say how much memory this program had\n", stderr);
        exit(1);
    }
    return most;
}
