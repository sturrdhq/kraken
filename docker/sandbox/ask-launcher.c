/* Asks the launcher for one job, and ends as the job did.
 *
 *   ask-launcher run       compiles and runs the program on stdin
 *   ask-launcher format    formats it
 *   ask-launcher read FILE    describes the package in FILE as JSON. It isn't on stdin, because it is no text
 *
 * The website starts this, with the rights of the website, which are none. The first line of stderr is always from here
 * and says which stage ended last: `compile`, `run`, `format`, `read`, or `nothing` if there was a problem before that. Behind
 * it comes what the stage has written to stderr. The exit code is that of the stage, or 125 for a problem. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#include "launcher.h"

static _Noreturn void give_up(const char* what, const char* why) {
    fprintf(stderr, "nothing\nask-launcher: %s: %s\n", what, why);
    exit(125);
}

/* Reads until the end, or until there are `most` bytes. */
static size_t read_all(int fd, unsigned char* to, size_t most) {
    size_t got = 0;
    while (got < most) {
        ssize_t n = read(fd, to + got, most - got);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) give_up("could not read", strerror(errno));
        if (n == 0) break;
        got += (size_t)n;
    }
    return got;
}

static bool write_all(int fd, const unsigned char* from, size_t len) {
    while (len > 0) {
        ssize_t n = write(fd, from, len);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return false;
        from += n;
        len -= (size_t)n;
    }
    return true;
}

int main(int argc, char** argv) {
    char kind = 0;
    if (argc == 2 && strcmp(argv[1], "run") == 0) kind = TO_RUN;
    if (argc == 2 && strcmp(argv[1], "format") == 0) kind = TO_FORMAT;
    if (argc == 3 && strcmp(argv[1], "read") == 0) kind = TO_READ;
    if (kind == 0) give_up("usage", "ask-launcher run|format|read FILE");
    signal(SIGPIPE, SIG_IGN);

    int from = kind == TO_READ ? open(argv[2], O_RDONLY | O_CLOEXEC) : 0;
    if (from < 0) give_up(argv[2], strerror(errno));
    /* One byte more than allowed, to see if there is more. */
    size_t most = most_for((unsigned char)kind);
    unsigned char* request = malloc(ASK_HEAD + most + 1);
    if (request == NULL) give_up("memory", strerror(errno));
    size_t len = read_all(from, request + ASK_HEAD, most + 1);
    if (len > most) give_up("the program", kind == TO_READ ? "it has more than 24 MB" : "it has more than 64 KB");
    memcpy(request, ASK, 4);
    request[4] = (unsigned char)kind;
    put_length(request + 5, (uint32_t)len);

    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un at = {.sun_family = AF_UNIX, .sun_path = SOCKET_PATH};
    if (fd < 0 || connect(fd, (struct sockaddr*)&at, sizeof(at)) != 0) {
        give_up(SOCKET_PATH, strerror(errno));
    }
    /* If the launcher refuses the request early, its answer says why. So a failed `write` is no reason to stop. */
    if (write_all(fd, request, ASK_HEAD + len)) shutdown(fd, SHUT_WR);

    unsigned char head[ANSWER_HEAD];
    if (read_all(fd, head, sizeof(head)) != sizeof(head) || memcmp(head, ANSWER, 4) != 0) {
        give_up("the launcher", "it gave no answer");
    }
    size_t out = get_length(head + 6), err = get_length(head + 10);
    if (out > MOST_OUTPUT || err > MOST_OUTPUT) give_up("the launcher", "its answer is too long");
    unsigned char* text = malloc(out + err + 1);
    if (text == NULL) give_up("memory", strerror(errno));
    if (read_all(fd, text, out + err) != out + err) give_up("the launcher", "its answer is not complete");

    const char* stage = head[4] == COMPILED    ? "compile\n"
                        : head[4] == RAN       ? "run\n"
                        : head[4] == FORMATTED ? "format\n"
                        : head[4] == HAS_READ  ? "read\n"
                                               : "nothing\n";
    bool written = write_all(1, text, out) && write_all(2, (const unsigned char*)stage, strlen(stage)) &&
                   write_all(2, text + out, err);
    return written ? head[5] : 125;
}
