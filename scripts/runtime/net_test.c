/* Checks src/runtime/net.h, with connections from this computer to itself.
 *
 *   net_test addresses    where to listen, and who connects
 *   net_test errors       what can go wrong
 *   net_test limits       time limits
 *   net_test closing      ending connections, from both sides
 *   net_test stop         asking the program to stop
 *   net_test echo         many connections at once, one task for each
 *   net_test interrupts   limits and echo again while signals keep coming in
 *   net_test serve        a server for the tests of signals
 *   net_test serve_quiet  the same, started by somebody who ignores Ctrl-C
 */
#define KR_TASKS 1
#include "kraken_rt.h"
#include "text.h"
#include "sys.h"
#include "clock.h"
#include "sync.h"
#include <netdb.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/time.h>

static int test_getaddrinfo(const char* host, const char* port, const struct addrinfo* want,
                            struct addrinfo** out);
#define getaddrinfo test_getaddrinfo
#include "net.h"
#undef getaddrinfo

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d, errno %d)\n", what, __LINE__, errno);  \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

static KrStrView view(const KrStr* s) { return kr_str_as_view(s); }

static KrStrView lit(const char* s) { return kr_strview_lit(s, strlen(s)); }

static int64_t ms_since(int64_t start) { return (kr_time_timer_ns() - start) / 1000000; }

static int open_files(void) {
    int n = 0;
    for (int fd = 0; fd < 1024; fd++) n += fcntl(fd, F_GETFD) != -1;
    return n;
}

/* Some names for the tests. The real search would need a network. */
static atomic_int lookups_ended;
static atomic_bool lookup_may_end;
static int test_getaddrinfo(const char* host, const char* port, const struct addrinfo* want,
                            struct addrinfo** out) {
    if (want->ai_flags & AI_NUMERICHOST) return getaddrinfo(host, port, want, out);
    if (strcmp(host, "slow.test") == 0) {
        while (!atomic_load(&lookup_may_end)) kr_time_sleep_ms(1);
        int r = getaddrinfo("127.0.0.1", port, want, out);
        atomic_fetch_add(&lookups_ended, 1);
        return r;
    }
    if (strcmp(host, "missing.test") == 0) return EAI_NONAME;
    if (strcmp(host, "files.test") == 0) {
        errno = EMFILE;
        return EAI_SYSTEM;
    }
    if (strcmp(host, "two.test") == 0) { /* the first one does not work */
        struct addrinfo* a;
        int r = getaddrinfo("127.0.0.2", port, want, &a);
        if (r == 0) r = getaddrinfo("127.0.0.1", port, want, &a->ai_next);
        *out = a;
        return r;
    }
    return getaddrinfo(host, port, want, out);
}

static int listen_on(const char* host, uint16_t* port) {
    int fd;
    KrNetAddress a;
    int err = kr_net_listen(lit(host), 0, &fd);
    CHECK(err == 0, "listen");
    CHECK(kr_net_own_address(fd, &a) == 0 && a.port != 0, "own address");
    *port = a.port;
    return fd;
}

/* Connects to a new listener, and gives both ends. macOS lets another program use the
 * same port on a different address, such as this same test running twice. So the
 * visitor can end up there, or somebody else's visitor here. Then it tries again. */
static int meet(const char* listen_host, const char* host, int* a, int* b, KrNetAddress* from) {
    for (int i = 0; i < 5; i++) {
        uint16_t port;
        KrNetAddress own;
        int listener = listen_on(listen_host, &port);
        CHECK(kr_net_connect(lit(host), port, 10000, a) == 0, "connect");
        CHECK(kr_net_own_address(*a, &own) == 0, "own address");
        int err = kr_net_accept(listener, 3000, b, from);
        CHECK(err == 0 || err == ETIMEDOUT, "accept");
        if (err == 0 && from->port == own.port) return listener;
        kr_sys_close(a);
        kr_sys_close(b);
        kr_sys_close(&listener);
    }
    CHECK(false, "the visitor never came");
    return -1;
}

static void pair(int* a, int* b) {
    KrNetAddress from;
    int listener = meet("127.0.0.1", "127.0.0.1", a, b, &from);
    kr_sys_close(&listener);
}

/* ---- addresses ---- */

static void visit(const char* listen_host, const char* host, const char* wanted) {
    int a;
    int b;
    KrNetAddress from;
    KrNetAddress own;
    int listener = meet(listen_host, host, &a, &b, &from);
    KrStr ip = kr_net_ip_text(from);
    CHECK(kr_strview_eq(view(&ip), lit(wanted)), "the visitor's address");
    CHECK(kr_net_own_address(a, &own) == 0 && own.port == from.port, "the visitor's port");
    CHECK(own.v6 == from.v6 && memcmp(own.ip, from.ip, 16) == 0, "the visitor's address");
    const int all[] = {listener, a, b};
    for (size_t i = 0; i < 3; i++) {
        CHECK((fcntl(all[i], F_GETFD) & FD_CLOEXEC) != 0, "other programs would get this");
        CHECK((fcntl(all[i], F_GETFL) & O_NONBLOCK) != 0, "this could wait without a limit");
    }
    kr_str_drop(&ip);
    kr_sys_close(&a);
    kr_sys_close(&b);
    kr_sys_close(&listener);
}

/* Whether somebody who connects to `host` gets to a listener on `listen_host`. The
 * connection can also work because another program has the same port there. */
static bool reaches(const char* listen_host, const char* host) {
    uint16_t port;
    int a;
    int b;
    KrNetAddress from;
    int listener = listen_on(listen_host, &port);
    kr_net_connect(lit(host), port, 10000, &a);
    int err = kr_net_accept(listener, 100, &b, &from);
    CHECK(err == 0 || err == ETIMEDOUT, "accept");
    kr_sys_close(&a);
    kr_sys_close(&b);
    kr_sys_close(&listener);
    return err == 0;
}

static bool has_ipv6(void) {
    int fd;
    int err = kr_net_listen(lit("::1"), 0, &fd);
    kr_sys_close(&fd);
    return err == 0;
}

static void addresses(void) {
    uint16_t port;
    visit("127.0.0.1", "127.0.0.1", "127.0.0.1");
    visit("localhost", "localhost", "127.0.0.1");
    visit("0.0.0.0", "127.0.0.1", "127.0.0.1");
    visit("", "127.0.0.1", "127.0.0.1");
    if (has_ipv6()) {
        visit("::1", "::1", "::1");
        visit("::", "::1", "::1");
        visit("", "::1", "::1");
        /* Each address is only what it says. */
        CHECK(!reaches("::", "127.0.0.1"), "only IPv6");
        CHECK(!reaches("127.0.0.1", "::1"), "only IPv4");
    } else {
        printf("no IPv6\n");
    }

    /* The port is free again at once, also with old connections on it. */
    int a;
    int b;
    KrNetAddress from;
    KrNetAddress own;
    int listener = meet("127.0.0.1", "127.0.0.1", &a, &b, &from);
    CHECK(kr_net_own_address(listener, &own) == 0, "own address");
    port = own.port;
    kr_sys_close(&b);
    kr_sys_close(&a);
    kr_sys_close(&listener);
    CHECK(kr_net_listen(lit("127.0.0.1"), port, &listener) == 0, "listen again");
    kr_sys_close(&listener);

    struct sockaddr_storage other;
    memset(&other, 0, sizeof(other));
    KrStr text = kr_net_ip_text(kr_net_address(&other));
    CHECK(kr_strview_eq(view(&text), lit("0.0.0.0")), "no address");
    kr_str_drop(&text);
}

/* ---- errors ---- */

static void errors(void) {
    uint16_t port;
    int fd = 5;
    KrNetAddress from;
    int listener = listen_on("127.0.0.1", &port);
    int err = kr_net_listen(lit("127.0.0.1"), port, &fd);
    CHECK(err == EADDRINUSE && kr_err_kind(err) == KR_KIND_IN_USE && fd == -1, "in use");
    err = kr_net_listen(lit("192.0.2.1"), 0, &fd);
    CHECK(err == EADDRNOTAVAIL && fd == -1, "listen on another computer");
    kr_sys_close(&listener);
    /* Another program can get the port in the meantime, so try more than once. */
    err = 0;
    for (int i = 0; i < 5 && err != ECONNREFUSED; i++) {
        listener = listen_on("127.0.0.1", &port);
        kr_sys_close(&listener);
        err = kr_net_connect(lit("127.0.0.1"), port, 10000, &fd);
        if (err == 0) kr_sys_close(&fd);
    }
    CHECK(err == ECONNREFUSED && kr_err_kind(err) == KR_KIND_REFUSED && fd == -1, "refused");
    CHECK(kr_net_accept(-1, 10000, &fd, &from) == EBADF, "not a listener");
    int closed = listen_on("127.0.0.1", &port);
    close(closed);
    CHECK(kr_net_wait(closed, 10000) == EBADF && kr_net_wait(-1, 10000) == EBADF, "not a connection");

    const KrStrView bad[] = {lit(""), lit("missing.test"), kr_strview_lit("a\0b", 3)};
    const int wanted[] = {KR_ERR_NO_ADDRESS, KR_ERR_NO_ADDRESS, KR_ERR_ZERO_BYTE};
    for (size_t i = 0; i < 3; i++) {
        CHECK(kr_net_connect(bad[i], 80, 10000, &fd) == wanted[i] && fd == -1, "a bad name");
        CHECK(kr_net_connect(bad[i], 80, -1, &fd) == wanted[i] && fd == -1, "a bad name");
        if (i > 0) CHECK(kr_net_listen(bad[i], 0, &fd) == wanted[i] && fd == -1, "a bad name");
    }
    CHECK(kr_net_connect(lit("files.test"), 80, 10000, &fd) == EMFILE, "too many files for a search");

    /* An address that does not work, and then one that does. */
    listener = listen_on("127.0.0.1", &port);
    CHECK(kr_net_connect(lit("two.test"), port, 2000, &fd) == 0, "the second address");
    kr_sys_close(&fd);
    const int64_t longest = (KR_TIME_NEVER - kr_time_timer_ns()) / 1000000;
    for (int64_t less = 0; less < 3; less++) {
        CHECK(kr_net_connect(lit("127.0.0.1"), port, longest - less, &fd) == 0, "292 years");
        kr_sys_close(&fd);
    }
    kr_sys_close(&listener);

    /* No file left for the visitor. */
    int a;
    int waiting[3];
    listener = listen_on("127.0.0.1", &port);
    for (int i = 0; i < 3; i++) {
        CHECK(kr_net_connect(lit("127.0.0.1"), port, 10000, &waiting[i]) == 0, "connect");
    }
    kr_time_sleep_ms(50); /* until they are all there */
    struct rlimit normal;
    CHECK(getrlimit(RLIMIT_NOFILE, &normal) == 0, "getrlimit");
    struct rlimit few = normal;
    int lowest = dup(0);
    close(lowest);
    few.rlim_cur = (rlim_t)lowest;
    CHECK(setrlimit(RLIMIT_NOFILE, &few) == 0, "setrlimit");
    int64_t start = kr_time_timer_ns();
    for (int i = 0; i < 3; i++) CHECK(kr_net_accept(listener, 10000, &fd, &from) == EMFILE, "too many files");
    CHECK(ms_since(start) >= 150, "a server that tries again has to be slowed down");
    CHECK(kr_net_connect(lit("127.0.0.1"), port, 10000, &fd) == EMFILE, "too many files");
    CHECK(setrlimit(RLIMIT_NOFILE, &normal) == 0, "setrlimit");
#if defined(__APPLE__)
    CHECK(kr_net_accept(listener, 0, &fd, &from) == ETIMEDOUT, "macOS turned them away");
#else
    for (int i = 0; i < 3; i++) {
        CHECK(kr_net_accept(listener, 10000, &fd, &from) == 0, "the visitors still wait");
        kr_sys_close(&fd);
    }
#endif
    for (int i = 0; i < 3; i++) kr_sys_close(&waiting[i]);

    /* Visitors who leave before they are accepted. */
    for (int i = 0; i < 20; i++) {
        CHECK(kr_net_connect(lit("127.0.0.1"), port, 10000, &a) == 0, "connect");
        if (i != 10) {
            const struct linger at_once = {1, 0};
            CHECK(setsockopt(a, SOL_SOCKET, SO_LINGER, &at_once, sizeof(at_once)) == 0, "linger");
            kr_sys_close(&a);
        } else {
            lowest = a;
        }
    }
    CHECK(kr_net_write(lowest, lit("here"), 10000) == 0, "write");
    KrStr got = {NULL, 0, 0};
    while (got.len == 0) {
        size_t n;
        CHECK(kr_net_accept(listener, 10000, &fd, &from) == 0, "accept after visitors who left");
        kr_net_read(fd, &got, 100, 10000, &n);
        kr_sys_close(&fd);
    }
    CHECK(kr_strview_eq(view(&got), lit("here")), "the visitor who stayed");
    kr_str_drop(&got);
    kr_sys_close(&lowest);
    kr_sys_close(&listener);
}

/* ---- limits ---- */

typedef struct Reader {
    int fd;
    bool slow; /* a little at a time */
    atomic_bool stop;
} Reader;

static void* read_all(void* arg) {
    Reader* r = (Reader*)arg;
    uint8_t part[65536];
    while (!atomic_load(&r->stop)) {
        ssize_t n = read(r->fd, part, r->slow ? 4096 : sizeof(part));
        if (r->slow || n <= 0) kr_time_sleep_ms(1);
    }
    return NULL;
}

static void limits(void) {
    uint16_t port;
    int fd;
    int a;
    int b;
    size_t n;
    KrNetAddress from;
    KrStr got = {NULL, 0, 0};
    KrStr large = {NULL, 0, 0};
    int listener = listen_on("127.0.0.1", &port);
    int64_t start = kr_time_timer_ns();
    CHECK(kr_net_accept(listener, 0, &fd, &from) == ETIMEDOUT, "nobody there");
    CHECK(kr_net_accept(listener, 80, &fd, &from) == ETIMEDOUT && fd == -1, "nobody came");
    CHECK(ms_since(start) >= 80, "accept waited");
    kr_sys_close(&listener);

    pair(&a, &b);
    start = kr_time_timer_ns();
    CHECK(kr_net_read(a, &got, 100, 0, &n) == ETIMEDOUT, "nothing there");
    CHECK(kr_net_read(a, &got, 100, 80, &n) == ETIMEDOUT && n == 0, "nothing came");
    CHECK(kr_net_wait(a, 0) == ETIMEDOUT && kr_net_wait(a, 80) == ETIMEDOUT, "wait for nothing");
    CHECK(ms_since(start) >= 160, "read and wait waited");
    CHECK(kr_err_kind(ETIMEDOUT) == KR_KIND_TIMED_OUT, "kind");
    CHECK(kr_net_read(a, &got, 0, 0, &n) == EINVAL, "read nothing");

    /* The other side does not read, or only very slowly. */
    kr_text_reserve(&large, (size_t)64 << 20);
    large.len = (size_t)64 << 20;
    memset(large.ptr, 'x', large.len);
    start = kr_time_timer_ns();
    CHECK(kr_net_write(a, view(&large), 80) == ETIMEDOUT, "nobody reads");
    CHECK(ms_since(start) >= 80, "write waited");
    for (int slow = 0; slow < 2; slow++) {
        Reader reader;
        reader.fd = b;
        reader.slow = slow == 1;
        atomic_init(&reader.stop, false);
        pthread_t thread;
        CHECK(pthread_create(&thread, NULL, read_all, &reader) == 0, "thread");
        /* Nobody can read 64 MB in 1 ms, so the limit has to end it. */
        const int64_t limit = slow ? 200 : 1;
        start = kr_time_timer_ns();
        CHECK(kr_net_write(a, view(&large), limit) == ETIMEDOUT, "somebody reads all the time");
        CHECK(ms_since(start) >= limit, "the limit is for everything");
        atomic_store(&reader.stop, true);
        pthread_join(thread, NULL);
    }
    kr_str_drop(&large);
    kr_sys_close(&a);
    kr_sys_close(&b);

    /* A slow search for a name. */
    listener = listen_on("127.0.0.1", &port);
    start = kr_time_timer_ns();
    CHECK(kr_net_connect(lit("slow.test"), port, 50, &fd) == ETIMEDOUT && fd == -1, "a slow search");
    CHECK(ms_since(start) >= 50, "the search had its time");
    CHECK(atomic_load(&lookups_ended) == 0, "nobody waits for the search");
    atomic_store(&lookup_may_end, true);
    CHECK(kr_net_connect(lit("slow.test"), port, 10000, &fd) == 0, "a slow search in time");
    kr_sys_close(&fd);
    CHECK(kr_net_connect(lit("slow.test"), port, -1, &fd) == 0, "a slow search without a limit");
    kr_sys_close(&fd);
    while (atomic_load(&lookups_ended) < 3) kr_time_sleep_ms(1);
    atomic_store(&lookup_may_end, false);
    atomic_store(&lookups_ended, 0);
    kr_sys_close(&listener);
    kr_time_sleep_ms(50); /* the search that was left behind cleans up */

    /* An address where nobody answers. Without a network it is another error. */
    start = kr_time_timer_ns();
    int err = kr_net_connect(lit("192.0.2.1"), 80, 100, &fd);
    CHECK(err != 0 && fd == -1 && ms_since(start) < 20000, "nobody answers");
    CHECK(err != ETIMEDOUT || ms_since(start) >= 100, "connect waited");
}

/* ---- closing ---- */

static void* send_a_lot(void* arg) {
    int fd = *(int*)arg;
    uint8_t part[1000] = {0};
    for (int i = 0; i < 300; i++) {
        if (kr_net_write(fd, (KrStrView){part, sizeof(part)}, 10000) != 0) break;
    }
    kr_net_end_writing(fd);
    return NULL;
}

static void* send_forever(void* arg) {
    static const uint8_t part[65536];
    while (kr_net_write(*(int*)arg, (KrStrView){part, sizeof(part)}, 10000) == 0) {}
    return NULL;
}

static void closing(void) {
    int a;
    int b;
    size_t n;
    KrStr got = {NULL, 0, 0};

    /* One side is done, and the other still answers. */
    pair(&a, &b);
    CHECK(kr_net_write(a, lit("question"), 10000) == 0 && kr_net_end_writing(a) == 0, "ask");
    while (kr_net_read(b, &got, 3, 10000, &n) == 0 && n > 0) CHECK(n <= 3, "no more than asked");
    CHECK(kr_strview_eq(view(&got), lit("question")) && n == 0, "the question and its end");
    CHECK(kr_net_wait(b, 10000) == 0, "the end counts as something to read");
    CHECK(kr_net_write(b, lit(""), 0) == 0 && kr_net_write(b, lit(" answer"), 10000) == 0, "answer");
    kr_sys_close(&b);
    while (kr_net_read(a, &got, 100, 10000, &n) == 0 && n > 0) {}
    CHECK(kr_strview_eq(view(&got), lit("question answer")), "the answer comes after it");
    kr_str_drop(&got);
    kr_sys_close(&a);
    kr_sys_close(&a);

    /* Writing to somebody who has left. */
    pair(&a, &b);
    kr_sys_close(&b);
    int err = 0;
    for (int i = 0; i < 1000 && err == 0; i++) {
        err = kr_net_write(a, lit("hello?"), 10000);
        kr_time_sleep_ms(1);
    }
    CHECK(err == EPIPE || err == ECONNRESET, "they have left");
    CHECK(kr_err_kind(err) == KR_KIND_CLOSED, "kind");
    kr_sys_close(&a);

    /* An answer before everything was read still arrives. */
    for (int i = 0; i < 10; i++) {
        pair(&a, &b);
        pthread_t sender;
        CHECK(pthread_create(&sender, NULL, send_a_lot, &a) == 0, "thread");
        CHECK(kr_net_write(b, lit("too large"), 10000) == 0, "answer early");
        kr_net_finish(&b, 10000);
        CHECK(b == -1, "closed");
        pthread_join(sender, NULL);
        while ((err = kr_net_read(a, &got, 100, 10000, &n)) == 0 && n > 0) {}
        CHECK(err == 0 && kr_strview_eq(view(&got), lit("too large")), "the early answer");
        kr_str_drop(&got);
        kr_sys_close(&a);
    }

    /* The other side never ends. */
    pair(&a, &b);
    int64_t start = kr_time_timer_ns();
    kr_net_finish(&b, 80);
    CHECK(ms_since(start) >= 80 && ms_since(start) < 20000, "finish has a limit");
    kr_sys_close(&a);

    /* The other side never stops sending. */
    pair(&a, &b);
    pthread_t sender;
    CHECK(pthread_create(&sender, NULL, send_forever, &a) == 0, "thread");
    start = kr_time_timer_ns();
    kr_net_finish(&b, 80);
    CHECK(ms_since(start) >= 80 && ms_since(start) < 20000, "finish has a limit here too");
    pthread_join(sender, NULL);
    kr_sys_close(&a);
}

/* ---- stop ---- */

static void* accept_forever(void* arg) {
    int fd;
    KrNetAddress from;
    CHECK(kr_net_accept(*(int*)arg, -1, &fd, &from) == KR_ERR_STOPPED && fd == -1, "accept");
    return NULL;
}

static void* wait_forever(void* arg) {
    CHECK(kr_net_wait(*(int*)arg, -1) == KR_ERR_STOPPED, "wait");
    return NULL;
}

static void waits_on_own_thread(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    wait_forever(&fd);
}

static void stop(void) {
    uint16_t port;
    int a;
    int b;
    int c;
    size_t n;
    KrNetAddress from;
    KrStr got = {NULL, 0, 0};
    pair(&a, &b);
    int listener = listen_on("127.0.0.1", &port);
    pthread_t threads[4];
    for (int i = 0; i < 4; i++) {
        CHECK(pthread_create(&threads[i], NULL, i < 2 ? accept_forever : wait_forever,
                             i < 2 ? &listener : &a) == 0, "thread");
    }
    kr_spawn_os(waits_on_own_thread, &a, sizeof(a));
    kr_time_sleep_ms(50);
    CHECK(!kr_net_stopping(), "not yet");
    CHECK(kr_net_stop() == 0 && kr_net_stop() == 0 && kr_net_stopping(), "stop");
    for (int i = 0; i < 4; i++) pthread_join(threads[i], NULL);
    CHECK(kr_tasks_wait(20000), "a thread of `spawn_os` stops too");

    /* A request that has started can still end, but nobody else gets in. */
    CHECK(kr_net_wait(a, 0) == KR_ERR_STOPPED, "nothing more to do");
    CHECK(kr_net_write(b, lit("last"), 10000) == 0, "write");
    CHECK(kr_net_ready(a, POLLIN, KR_TIME_NEVER, false) == 0, "until it is there");
    CHECK(kr_net_wait(a, 10000) == 0, "a request that is here comes first");
    CHECK(kr_net_read(a, &got, 100, 10000, &n) == 0 && n == 4, "read");
    CHECK(kr_net_read(a, &got, 100, 30, &n) == ETIMEDOUT, "reading does not stop");
    CHECK(kr_net_connect(lit("127.0.0.1"), port, 10000, &c) == 0, "connect");
    int fd;
    CHECK(kr_net_accept(listener, 10000, &fd, &from) == KR_ERR_STOPPED, "no new visitors");
    CHECK(kr_err_kind(KR_ERR_STOPPED) == KR_KIND_STOPPED, "kind");
    kr_str_drop(&got);
    kr_sys_close(&a);
    kr_sys_close(&b);
    kr_sys_close(&c);
    kr_sys_close(&listener);
}

/* ---- echo ---- */

static void echo_task(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    while (kr_net_read(fd, &got, 65536, 20000, &n) == 0 && n > 0) {
        CHECK(kr_net_write(fd, view(&got), 20000) == 0, "echo");
        got.len = 0;
    }
    kr_str_drop(&got);
    kr_net_finish(&fd, 1000);
}

static void* echo_server(void* arg) {
    int listener = *(int*)arg;
    for (;;) {
        int fd;
        KrNetAddress from;
        int err = kr_net_accept(listener, -1, &fd, &from);
        if (err == KR_ERR_STOPPED) return NULL;
        if (err != 0) continue;
        kr_spawn(echo_task, &fd, sizeof(fd));
    }
}

#define CLIENTS 40
#define VISITS 10
static uint16_t echo_port;

static void* echo_client(void* arg) {
    uint32_t seed = (uint32_t)(uintptr_t)arg * 7919u + 1u;
    for (int visit_number = 0; visit_number < VISITS; visit_number++) {
        int fd;
        CHECK(kr_net_connect(lit("127.0.0.1"), echo_port, 20000, &fd) == 0, "connect");
        for (int i = 0; i < 4; i++) {
            KrStr sent = {NULL, 0, 0};
            KrStr got = {NULL, 0, 0};
            seed = seed * 1103515245u + 12345u;
            size_t len = seed >> 16 & (i == 3 ? 0x7fffu : 0xffu);
            for (size_t k = 0; k <= len; k++) {
                seed = seed * 1103515245u + 12345u;
                uint8_t byte = (uint8_t)(seed >> 16);
                kr_text_add(&sent, (KrStrView){&byte, 1});
            }
            CHECK(kr_net_write(fd, view(&sent), 20000) == 0, "write");
            while (got.len < sent.len) {
                size_t n;
                CHECK(kr_net_read(fd, &got, sent.len - got.len, 20000, &n) == 0 && n > 0, "read");
            }
            CHECK(kr_str_eq(sent, got), "the same comes back");
            kr_str_drop(&sent);
            kr_str_drop(&got);
        }
        kr_sys_close(&fd);
    }
    return NULL;
}

static void echo(void) {
    int listener = listen_on("127.0.0.1", &echo_port);
    kr_tasks_limit(16); /* fewer than there are clients */
    pthread_t server;
    pthread_t clients[CLIENTS];
    CHECK(pthread_create(&server, NULL, echo_server, &listener) == 0, "thread");
    for (size_t i = 0; i < CLIENTS; i++) {
        CHECK(pthread_create(&clients[i], NULL, echo_client, (void*)(uintptr_t)i) == 0, "thread");
    }
    for (size_t i = 0; i < CLIENTS; i++) pthread_join(clients[i], NULL);
    CHECK(kr_net_stop() == 0, "stop");
    pthread_join(server, NULL);
    CHECK(kr_tasks_wait(20000), "every task ends");
    kr_sys_close(&listener);
}

/* ---- interrupts ---- */

static atomic_int alarms;
static void on_alarm(int sig) {
    (void)sig;
    atomic_fetch_add(&alarms, 1);
}

static void interrupts(void) {
    struct sigaction act;
    memset(&act, 0, sizeof(act));
    act.sa_handler = on_alarm; /* without SA_RESTART, so calls return EINTR */
    CHECK(sigaction(SIGALRM, &act, NULL) == 0, "sigaction");
    struct itimerval often = {{0, 1000}, {0, 1000}};
    CHECK(setitimer(ITIMER_REAL, &often, NULL) == 0, "setitimer");
    limits();
    closing();
    echo();
    CHECK(atomic_load(&alarms) > 50, "too few signals to test anything");
    struct itimerval never = {{0, 0}, {0, 0}};
    setitimer(ITIMER_REAL, &never, NULL);
}

/* ---- serve ---- */

/* Answers each line, and waits between them like a web server. */
static void serve_task(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    while (kr_net_wait(fd, 20000) == 0) {
        while (got.len == 0 || got.ptr[got.len - 1u] != '\n') {
            if (kr_net_read(fd, &got, 100, 20000, &n) != 0 || n == 0) goto end;
        }
        kr_net_write(fd, view(&got), 20000);
        got.len = 0;
    }
end:
    kr_str_drop(&got);
    kr_net_finish(&fd, 1000);
}

static int serve(bool ignore) {
    uint16_t port;
    alarm(100); /* never stay behind if a test fails */
    /* A shell script turns Ctrl-C off for the programs it starts in the background. */
    signal(SIGINT, ignore ? SIG_IGN : SIG_DFL);
    int listener = listen_on("127.0.0.1", &port);
    CHECK(kr_net_stop_on_signals() == 0, "signals");
    printf("%d\n", port);
    fflush(stdout);
    for (;;) {
        int fd;
        KrNetAddress from;
        int err = kr_net_accept(listener, -1, &fd, &from);
        if (err == KR_ERR_STOPPED) break;
        if (err == 0) kr_spawn(serve_task, &fd, sizeof(fd));
    }
    printf("stopping\n");
    fflush(stdout);
    kr_sys_close(&listener);
    bool all = kr_tasks_wait(20000);
    printf("%s\n", all ? "all done" : "too slow");
    return 0;
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    CHECK(kr_stop_open() == 0, "stop pipe");
    /* On macOS the first search for a name leaves files open for the next one. */
    struct addrinfo* found;
    CHECK(kr_net_find(lit("localhost"), KR_TIME_NEVER, &found) == 0, "localhost");
    freeaddrinfo(found);
    int before = open_files();
    if (strcmp(mode, "addresses") == 0) addresses();
    else if (strcmp(mode, "errors") == 0) errors();
    else if (strcmp(mode, "limits") == 0) limits();
    else if (strcmp(mode, "closing") == 0) closing();
    else if (strcmp(mode, "stop") == 0) stop();
    else if (strcmp(mode, "echo") == 0) echo();
    else if (strcmp(mode, "interrupts") == 0) interrupts();
    else if (strcmp(mode, "serve") == 0) return serve(false);
    else if (strcmp(mode, "serve_quiet") == 0) return serve(true);
    else {
        fprintf(stderr, "unknown mode\n");
        return 2;
    }
    CHECK(open_files() == before, "a connection was left open");
    return 0;
}
