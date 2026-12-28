/* Checks how `print` hands a line to the system, in src/runtime.rs.
 *
 *   print_test one       each line up to 64 KB is one call, and no byte of a longer one is wrong
 *   print_test waits     nothing is lost if the pipe is full and never waits
 *   print_test signals   nothing is lost if signals interrupt the calls
 *   print_test ends      what C code printed comes first, and an output that is gone stops nothing
 *   print_test full FILE a file with a limit: the program ends with the reason
 */
#include "kraken_rt.h"

#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/time.h>

#define CHECK(ok, ...) do { \
    if (!(ok)) { fprintf(stderr, "FAILED: " __VA_ARGS__); fprintf(stderr, "\n"); exit(1); } \
} while (0)

#define MOST 200000u
static uint8_t text[MOST], line[2u * MOST], got[1u << 22];
static size_t line_len;
static uint64_t turn = 1;

static size_t below(size_t n) {
    turn = turn * 6364136223846793005u + 1442695040888963407u;
    return (size_t)(turn >> 33) % n;
}

/* Prints a value, and keeps what has to come out in `line`. */
static void add(size_t len, char after) {
    const uint8_t* from = text + below(MOST - len + 1u);
    uint8_t own[KR_FMT_MOST];
    memcpy(line + line_len, from, len);
    line[line_len + len] = (uint8_t)after;
    line_len += len + 1u;
    if (len < sizeof(own)) {
        /* A short text can be gone after the call. */
        memcpy(own, from, len);
        kr_print_text(own, len, after);
        memset(own, '!', sizeof(own));
        __asm__ volatile("" : : "r"(own) : "memory");
    } else {
        kr_print_text(from, len, after);
    }
}

/* One line of `values` values with up to `each` bytes, but not more than `most` bytes in all. */
static void print_line(size_t values, size_t each, size_t most) {
    size_t left = most;
    line_len = 0;
    for (size_t i = 0; i < values; i++) {
        size_t len = below(each + 1u);
        bool is_last = i + 1u == values || len + 2u >= left;
        if (len + 1u > left) len = left - 1u;
        add(len, is_last ? '\n' : ' ');
        left -= len + 1u;
        if (is_last) return;
    }
}

static void output_is(int fd) {
    CHECK(dup2(fd, STDOUT_FILENO) == STDOUT_FILENO, "dup2");
    close(fd);
}

/* The socket keeps the calls apart. */
static void one(void) {
    int ends[2], room = 1 << 20;
    CHECK(socketpair(AF_UNIX, SOCK_DGRAM, 0, ends) == 0, "socketpair");
    for (int i = 0; i < 2; i++) {
        setsockopt(ends[i], SOL_SOCKET, SO_SNDBUF, &room, sizeof(room));
        setsockopt(ends[i], SOL_SOCKET, SO_RCVBUF, &room, sizeof(room));
    }
    output_is(ends[1]);
    static const size_t EACH[] = {0, 1, 20, 63, 64, 65, 200, 510, 511, 512, 513, 5000, 30000, 65535};
    static const size_t VALUES[] = {1, 2, 3, 4, 5, 6, 9, 40, 1000, 40000};
    for (size_t round = 0; round < 40u * 14u * 10u; round++) {
        size_t most = round % 7u != 0 ? KR_LINE_MOST : KR_LINE_MOST + 1u + below(60000);
        print_line(VALUES[round % 10u], EACH[round / 10u % 14u], most);
        size_t len = 0, calls = 0;
        ssize_t n;
        while ((n = recv(ends[0], got + len, sizeof(got) - len, MSG_DONTWAIT)) > 0) {
            len += (size_t)n;
            calls++;
        }
        CHECK(len == line_len && memcmp(got, line, len) == 0, "round %zu: %zu of %zu bytes", round, len, line_len);
        CHECK(calls == 1u || len > KR_LINE_MOST, "round %zu: %zu calls for %zu bytes", round, calls, len);
        CHECK(kr_line.more == NULL && !kr_line.holds && kr_line.len == 0, "round %zu: something is left", round);
    }
}

static void* read_slowly(void* arg) {
    static size_t len;
    ssize_t n;
    len = 0;
    while ((n = read(*(int*)arg, got + len, 1u + len % 7000u)) != 0) {
        if (n > 0) len += (size_t)n;
        if (len % 3u == 0) usleep(50);
    }
    return &len;
}

static void nothing(int number) { (void)number; }

static void nothing_is_lost(bool waits, bool signals) {
    int ends[2];
    static uint8_t all[sizeof(got)];
    size_t len = 0;
    void* read_len;
    pthread_t reader;
    CHECK(pipe(ends) == 0, "pipe");
    if (!waits) fcntl(ends[1], F_SETFL, O_NONBLOCK);
    output_is(ends[1]);
    CHECK(pthread_create(&reader, NULL, read_slowly, &ends[0]) == 0, "pthread_create");
    if (signals) {
        /* The signals are for this thread, which prints. Without SA_RESTART they end a call that waits. */
        struct sigaction action = {.sa_handler = nothing};
        struct itimerval often = {{0, 100}, {0, 100}};
        sigaction(SIGALRM, &action, NULL);
        setitimer(ITIMER_REAL, &often, NULL);
    }
    while (len < sizeof(all) / 2u) {
        print_line(1u + below(12), 1u + below(below(4) == 0 ? 90000 : 300), 2u * MOST);
        memcpy(all + len, line, line_len);
        len += line_len;
    }
    setitimer(ITIMER_REAL, &(struct itimerval){{0, 0}, {0, 0}}, NULL);
    close(STDOUT_FILENO);
    CHECK(pthread_join(reader, &read_len) == 0, "pthread_join");
    CHECK(*(size_t*)read_len == len && memcmp(got, all, len) == 0, "%zu of %zu bytes", *(size_t*)read_len, len);
}

static void* can_lock(void* arg) {
    *(bool*)arg = ftrylockfile(stdout) == 0;
    if (*(bool*)arg) funlockfile(stdout);
    return NULL;
}

static void check_lock(const char* when) {
    bool is_free = false;
    pthread_t other;
    CHECK(pthread_create(&other, NULL, can_lock, &is_free) == 0, "pthread_create");
    pthread_join(other, NULL);
    CHECK(is_free, "the output is still locked: %s", when);
}

static void ends(void) {
    int out[2];
    CHECK(pipe(out) == 0, "pipe");
    output_is(out[1]);
    printf("from C ");
    kr_print_text((const uint8_t*)"one", 3, ' ');
    kr_print_text((const uint8_t*)"two", 3, '\n');
    printf("more");
    kr_print_text(NULL, 0, '\n');
    static const char WANTED[] = "from C one two\nmore\n";
    CHECK(read(out[0], got, sizeof(got)) == (ssize_t)strlen(WANTED), "the length");
    CHECK(memcmp(got, WANTED, strlen(WANTED)) == 0, "the order");
    /* C code can put another file in this place, which the system doesn't know. */
    char* kept = NULL;
    size_t kept_len = 0;
    FILE* before = stdout;
    stdout = open_memstream(&kept, &kept_len);
    print_line(9, 1000, 5000);
    fclose(stdout);
    stdout = before;
    CHECK(kept_len == line_len && memcmp(kept, line, line_len) == 0, "a text in memory: %zu bytes", kept_len);
    free(kept);
    signal(SIGPIPE, SIG_IGN);
    close(out[0]);
    for (size_t most = 10; most < MOST; most *= 5u) print_line(50, most, most);
    check_lock("nobody reads the pipe");
    int window = posix_openpt(O_RDWR | O_NOCTTY);
    CHECK(window >= 0 && grantpt(window) == 0 && unlockpt(window) == 0, "a terminal");
    output_is(open(ptsname(window), O_RDWR | O_NOCTTY));
    close(window);
    for (size_t most = 10; most < MOST; most *= 5u) print_line(50, most, most);
    check_lock("the terminal is gone");
    close(STDOUT_FILENO);
    for (size_t most = 10; most < MOST; most *= 5u) print_line(50, most, most);
    check_lock("there is no output");
}

static void full(const char* file) {
    struct rlimit limit = {50000, 50000};
    signal(SIGXFSZ, SIG_IGN);
    CHECK(setrlimit(RLIMIT_FSIZE, &limit) == 0, "setrlimit");
    output_is(open(file, O_WRONLY | O_CREAT | O_TRUNC, 0644));
    for (int i = 0; i < 100; i++) print_line(3, 1000, 1000);
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    for (size_t i = 0; i < MOST; i++) text[i] = (uint8_t)("abcdefghijklmnopqrstuvwxyz\n0123456789"[below(37)]);
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (strcmp(mode, "one") == 0) one();
    else if (strcmp(mode, "waits") == 0) nothing_is_lost(false, false);
    else if (strcmp(mode, "signals") == 0) nothing_is_lost(true, true);
    else if (strcmp(mode, "ends") == 0) ends();
    else if (strcmp(mode, "full") == 0 && argc > 2) full(argv[2]);
    else CHECK(false, "see the top of print_test.c");
    return 0;
}
