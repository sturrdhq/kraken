/* Checks src/runtime/net.h, with connections from this computer to itself.
 *
 *   net_test addresses    where to listen, and who connects
 *   net_test errors       what can go wrong
 *   net_test limits       time limits
 *   net_test parts        writing two texts at once, with a limit for each part
 *   net_test large        reading much at once, and how large the list gets
 *   net_test closing      ending connections, from both sides
 *   net_test stop         asking the program to stop
 *   net_test stop_time    how long ago that was, for threads that hear of it at the same moment
 *   net_test echo         many connections at once, one task for each
 *   net_test interrupts   limits and echo again while signals keep coming in
 *   net_test many         many open connections on a few threads
 *   net_test idle         how much memory visitors need who do nothing
 *   net_test park         visitors without a task, which starts when something arrives
 *   net_test room         visitors who don't read, without a task until there is room to write
 *   net_test pollers      who waits for connections, with few visitors and with many
 *   net_test order        those who wait in a task do not go before those who have parked
 *   net_test late         what comes just before the limit
 *   net_test now          a limit of 0 asks the system only once
 *   net_test turns        with one processor, visitors who come back do not overtake the others. Only by hand and
 *                         without other programs: the system decides that too, and then it fails by chance
 *   net_test quick        visitors who need no lock do not wait for many others who do
 *   net_test both         reading and writing on one connection at the same time
 *   net_test closed       closing a connection that a task waits for
 *   net_test share        many tasks that wait for the same connection
 *   net_test ends         connections that end in the same moment as the last bytes
 *   net_test udp          messages over UDP
 *   net_test unix         connections by a path, in the current folder (must be empty)
 *   net_test busy         connections while the threads are kept
 *   net_test lookups      many searches for names at once
 *   net_test task_MODE    the same as MODE, but in a task
 *   net_test serve        a server for the tests of signals
 *   net_test serve_quiet  the same, started by somebody who ignores Ctrl-C
 */
#define KR_TASKS 1
#define KR_TASKS_RUSH_NS 1000000 /* the checkers need long for each visitor, see `pollers` */
#define KR_STOP_TIME 1
#include "kraken_rt.h"
#include "text.h"
#include <stdatomic.h>

/* How much the system gets at once. `parts` changes it. */
#if !defined(KR_SYS_MOST)
#define KR_SYS_MOST ((size_t)1 << 30)
#endif
static atomic_size_t sys_most = KR_SYS_MOST;
#undef KR_SYS_MOST
#define KR_SYS_MOST atomic_load(&sys_most)

#include "looked.h"
#include "sys.h"
#include "clock.h"
#include <sched.h>

/* Whoever comes to this place in tasks.h first stops there until `may_go_on`. */
static atomic_int pause_at;
static atomic_bool is_paused;
static atomic_bool may_go_on;

static void place_pause(int where) {
    int wanted = where;
    if (atomic_load(&pause_at) != where || !atomic_compare_exchange_strong(&pause_at, &wanted, 0)) return;
    atomic_store(&is_paused, true);
    while (!atomic_load(&may_go_on)) sched_yield();
}
#define KR_PLACE_PAUSE(where) place_pause(where)

#include "sync.h"
#include <netdb.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/time.h>

static int test_getaddrinfo(const char* host, const char* port, const struct addrinfo* want,
                            struct addrinfo** out);
#define getaddrinfo test_getaddrinfo

/* How often the runtime sends. */
static atomic_int sends;
#define send(fd, data, len, flags) (atomic_fetch_add(&sends, 1), looked(fd, send(fd, data, len, flags)))
#define sendmsg(fd, message, flags) (atomic_fetch_add(&sends, 1), looked(fd, sendmsg(fd, message, flags)))

#include "net.h"
#include "most_memory.h"
#undef getaddrinfo
#undef send
#undef sendmsg

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d, errno %d)\n", what, __LINE__, errno);  \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

/* The sanitizers make everything slower. */
#if defined(KR_SANITIZER_ACTIVE)
#define SLOW 1
#else
#define SLOW 0
#endif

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
        CHECK(kr_task_here() == NULL, "a slow search does not keep the thread of a task");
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

/* How much the system keeps of what nobody has read yet, for new connections, or 0. It has to be set
 * before they start, because the other side may use what it was offered once. */
static int room_to_read;

static int listen_on(const char* host, uint16_t* port) {
    int fd;
    KrNetAddress a;
    int err = kr_net_listen(lit(host), 0, &fd);
    CHECK(err == 0, "listen");
    if (room_to_read > 0) {
        err = setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &room_to_read, sizeof(room_to_read));
        CHECK(err == 0, "room");
    }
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

    /* The other side does not read, or only very slowly. Some systems would keep all 64 MB for it. */
    int room = 32768;
    CHECK(setsockopt(a, SOL_SOCKET, SO_SNDBUF, &room, sizeof(room)) == 0, "room");
    CHECK(setsockopt(b, SOL_SOCKET, SO_RCVBUF, &room, sizeof(room)) == 0, "room");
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

/* ---- parts ---- */

static void fill(KrStr* s, size_t len, size_t start) {
    kr_text_reserve(s, len + 1);
    for (size_t i = 0; i < len; i++) s->ptr[i] = (uint8_t)((start + i) * 31 + ((start + i) >> 8));
    s->len = len;
}

typedef struct Taker {
    int fd;
    size_t step;   /* how much it reads before each pause */
    int pause_ms;  /* 0 is no pause */
    int room;      /* of the one who writes, or 0 */
    bool less_room; /* later there is less of it, see `takes_room` */
    int64_t took_ms; /* how long the write took */
    KrStr got;
    atomic_size_t all; /* `got.len`, for others */
} Taker;

static void* takes(void* arg) {
    Taker* t = (Taker*)arg;
    size_t n = 1;
    while (n > 0) {
        for (size_t left = t->step; left > 0 && n > 0; left -= n) {
            int err = kr_net_read(t->fd, &t->got, left, 60000, &n);
            CHECK(err == 0 || err == ECONNRESET, "read");
            if (err != 0) n = 0;
            atomic_fetch_add(&t->all, n);
        }
        if (t->pause_ms > 0) kr_time_sleep_ms(t->pause_ms);
    }
    return NULL;
}

/* A connection where the system keeps only a little of what nobody has read. */
static void small_pair(int* a, int* b, int room_to_write) {
    room_to_read = 32768;
    pair(a, b);
    room_to_read = 0;
    CHECK(setsockopt(*a, SOL_SOCKET, SO_SNDBUF, &room_to_write, sizeof(room_to_write)) == 0, "room");
}

/* Every way to cut 20 bytes, so also inside the first text, between them and inside the second. */
static void parts_cut(void) {
    int a;
    int b;
    size_t n;
    KrStr got = {NULL, 0, 0};
    pair(&a, &b);
    size_t usual = atomic_load(&sys_most);
    for (int most = 1; most <= 21; most++) {
        atomic_store(&sys_most, (size_t)most);
        for (int len = 0; len <= 20; len++) {
            const char* text = "0123456789abcdefghij";
            KrStrView first = {(const uint8_t*)text, (size_t)len};
            KrStrView rest = {(const uint8_t*)text + len, (size_t)(20 - len)};
            if (len == 0) first.ptr = NULL;
            if (len == 20) rest.ptr = NULL;
            atomic_store(&sends, 0);
            CHECK(kr_net_write_parts(a, first, rest, 7, 60000) == 0, "write");
            CHECK(atomic_load(&sends) == (20 + most - 1) / most, "as few system calls as possible");
            got.len = 0;
            while (got.len < 20) CHECK(kr_net_read(b, &got, 100, 60000, &n) == 0 && n > 0, "read");
            CHECK(got.len == 20 && memcmp(got.ptr, text, 20) == 0, "both texts in this order");
        }
    }
    atomic_store(&sys_most, usual);

    atomic_store(&sends, 0);
    CHECK(kr_net_write_parts(a, (KrStrView){NULL, 0}, (KrStrView){NULL, 0}, 1, 0) == 0, "nothing at all");
    CHECK(kr_net_write_parts(a, lit("x"), lit("y"), 0, 60000) == EINVAL, "parts of 0 bytes");
    CHECK(atomic_load(&sends) == 0, "nothing was sent");
    CHECK(kr_net_read(b, &got, 100, 0, &n) == ETIMEDOUT, "nothing has come");
    kr_str_drop(&got);
    kr_sys_close(&a);
    kr_sys_close(&b);
}

/* When the time starts again. */
static void parts_pace(void) {
    KrNetPace p = kr_net_pace(100, 60000);
    int64_t first = p.limit;
    kr_time_sleep_ms(2);
    kr_net_pace_sent(&p, 0);
    kr_net_pace_sent(&p, 60);
    kr_net_pace_sent(&p, 39);
    CHECK(p.limit == first, "99 bytes are not enough");
    kr_net_pace_sent(&p, 1);
    CHECK(p.limit > first, "100 bytes are");
    int64_t second = p.limit;
    kr_time_sleep_ms(2);
    kr_net_pace_sent(&p, 99);
    CHECK(p.limit == second, "the next part has just started");
    kr_net_pace_sent(&p, 251);
    CHECK(p.limit > second, "more than one part at once");
    int64_t third = p.limit;
    kr_time_sleep_ms(2);
    kr_net_pace_sent(&p, 99);
    CHECK(p.limit == third, "what was too much does not count for the next part");
    kr_net_pace_sent(&p, 1);
    CHECK(p.limit > third, "100 bytes are enough again");

    p = kr_net_pace(SIZE_MAX, 60000);
    first = p.limit;
    kr_time_sleep_ms(2);
    kr_net_pace_sent(&p, SIZE_MAX / 2);
    CHECK(p.limit == first, "one limit for everything");
    CHECK(p.early == KR_TIME_NEVER && kr_net_pace_next(&p, -1) == first, "no early try, the time never starts again");
    p = kr_net_pace(1, -1);
    kr_net_pace_sent(&p, 5);
    CHECK(p.limit == KR_TIME_NEVER && kr_net_pace_next(&p, -1) == KR_TIME_NEVER, "no limit");

    /* The early try comes once for each start. */
    p = kr_net_pace(100, 60000);
    CHECK(p.limit - p.early >= 58900 * 1000000ll && p.limit - p.early <= 59000 * 1000000ll, "after a second");
    p = kr_net_pace(100, 200);
    for (int i = 0; i < 2; i++) {
        int64_t next = kr_net_pace_next(&p, -1);
        CHECK(next == p.early || kr_time_left(p.early) == 0 || p.early == KR_TIME_NEVER, "first the early try");
        kr_time_sleep_ms(21); /* a tenth, and a little more */
        kr_net_pace_sent(&p, 99);
        next = kr_net_pace_next(&p, -1);
        CHECK(next == p.limit, "then only the last one");
        CHECK(!kr_net_pace_goes_on(&p, -1), "nobody knows what has arrived");
        first = p.limit;
        kr_net_pace_sent(&p, 99);
        CHECK(p.limit == first && kr_net_pace_next(&p, -1) == first, "what came before the early try does not count");
        kr_net_pace_sent(&p, 1);
        CHECK(p.limit > first && p.early < p.limit, "again after a part");
    }

    /* If this program is so late that there was no early try, the time starts again once. */
    p = kr_net_pace(100, 20);
    kr_time_sleep_ms(21);
    CHECK(kr_net_pace_goes_on(&p, -1) && kr_time_left(p.limit) > 0, "nobody has looked yet");
    CHECK(!kr_net_pace_goes_on(&p, -1), "only once");
    p = kr_net_pace(100, 20);
    kr_time_sleep_ms(21);
    int64_t next = kr_net_pace_next(&p, -1);
    CHECK(next == p.limit && p.limit > kr_time_timer_ns(), "the same for one who waits first");
    p = kr_net_pace(SIZE_MAX, 20);
    CHECK(!kr_net_pace_goes_on(&p, -1), "never with one limit for everything");

    /* If the early try is late, but not later than the limit, the other side still gets all the time after it. */
    p = kr_net_pace(100, 1000);
    first = p.limit;
    kr_time_sleep_ms(130);
    kr_net_pace_next(&p, -1);
    CHECK(p.limit - first >= 29 * 1000000ll, "100 ms were for the early try, and the rest does not count");

    /* A part so large that it is no int64_t. Somebody who reads nothing gets the time only once. */
    int a;
    int b;
    pair(&a, &b);
    static const size_t large[] = {(size_t)INT64_MAX, (size_t)1 << 63, SIZE_MAX - 1};
    for (size_t i = 0; i < sizeof(large) / sizeof(large[0]); i++) {
        p = kr_net_pace(large[i], 20);
        kr_time_sleep_ms(3);
        kr_net_pace_next(&p, a);
        CHECK(p.waiting == 0, "everything has arrived");
        CHECK(!kr_net_pace_goes_on(&p, a), "less than a part");
    }
    kr_sys_close(&a);
    kr_sys_close(&b);
}

/* Somebody who takes less than the whole room within 500 ms, but more than a part. macOS says only after each 340 KB
 * that something has arrived. */
#if defined(__linux__)
enum { LESS_ROOM_BYTES = 1200000 };
static const Taker less_room = {.step = 16384, .pause_ms = 40, .room = 400000, .less_room = true};
#else
enum { LESS_ROOM_BYTES = 3000000 };
static const Taker less_room = {.step = 49152, .pause_ms = 40, .room = 2000000, .less_room = true};
#endif

/* As Linux does it if the memory for connections is short: the room gets smaller than what waits in it. */
static void* takes_room(void* fd) {
    int small = 32768;
    kr_time_sleep_ms(100);
    CHECK(setsockopt(*(int*)fd, SOL_SOCKET, SO_SNDBUF, &small, sizeof(small)) == 0, "less room");
    return NULL;
}

static int write_to(Taker* t, KrStrView first, KrStrView rest, size_t part, int64_t timeout_ms) {
    int a;
    pthread_t thread;
    pthread_t less;
    if (t->room > 0) small_pair(&a, &t->fd, t->room);
    else pair(&a, &t->fd);
    CHECK(pthread_create(&thread, NULL, takes, t) == 0, "thread");
    CHECK(!t->less_room || pthread_create(&less, NULL, takes_room, &a) == 0, "thread");
    int64_t start = kr_time_timer_ns();
    int err = kr_net_write_parts(a, first, rest, part, timeout_ms);
    t->took_ms = ms_since(start);
    if (t->less_room) pthread_join(less, NULL);
    kr_sys_close(&a);
    pthread_join(thread, NULL);
    kr_sys_close(&t->fd);
    return err;
}

/* Somebody who reads slowly, but fast enough. A busy computer can stop one of the two threads for
 * longer than the limit. So if it fails, it tries again with more time for each step. */
static void slowly(KrStrView first, KrStrView rest, Taker how, size_t part, int64_t limit_ms) {
    int err = ETIMEDOUT;
    for (int times = 1; times <= 8 && err != 0; times++) {
        Taker t = how;
        t.pause_ms *= times;
        int64_t timeout_ms = limit_ms * times;
        err = write_to(&t, first, rest, part, timeout_ms);
        CHECK(err == 0 || err == ETIMEDOUT, "write");
        CHECK(t.took_ms >= timeout_ms, "longer than the limit");
        CHECK(err != 0 || t.got.len == first.len + rest.len, "everything has arrived");
        kr_str_drop(&t.got);
    }
    CHECK(err == 0, "slow, but fast enough");
}

/* Nobody reads anything. The time may not start again because the system has moved bytes on by itself.
 * On a busy computer it can take longer, so it can try again. */
static void parts_nobody_reads(KrStrView much) {
    enum { LIMIT_MS = 1000 };
    int64_t took_ms = LONG_MAX;
    for (int i = 0; i < 4 && took_ms > LIMIT_MS * 8 / 5; i++) {
        int a;
        int b;
        pair(&a, &b);
        int64_t start = kr_time_timer_ns();
        CHECK(kr_net_write_parts(a, lit("x"), much, 65536, LIMIT_MS) == ETIMEDOUT, "nobody reads");
        took_ms = ms_since(start);
        CHECK(took_ms >= LIMIT_MS, "not before the limit");
        kr_sys_close(&a);
        kr_sys_close(&b);
    }
    CHECK(took_ms <= LIMIT_MS * 8 / 5, "the limit counts twice");
}

static void parts_large(void) {
    KrStr first = {NULL, 0, 0};
    KrStr rest = {NULL, 0, 0};
    static const size_t lens[][2] = {{200, 1000000}, {3000000, 3000000}, {1000000, 1}, {0, 3000000}, {3000000, 0}};
    for (int i = 0; i < 5; i++) {
        Taker t = {.step = SIZE_MAX};
        fill(&first, lens[i][0], 0);
        fill(&rest, lens[i][1], lens[i][0]);
        CHECK(write_to(&t, view(&first), view(&rest), 65536, 60000) == 0, "a large text");
        KrStr all = {NULL, 0, 0};
        fill(&all, lens[i][0] + lens[i][1], 0);
        CHECK(t.got.len == all.len && memcmp(t.got.ptr, all.ptr, all.len) == 0, "every byte in its place");
        kr_str_drop(&all);
        kr_str_drop(&t.got);
    }

    /* All of it needs longer than the limit, but each part arrives in time. With tiny steps, the
     * system's own notes about each one fill its room, so that would say nothing. */
    fill(&first, 100, 0);
    fill(&rest, 3000000, 100);
    if (KR_SYS_MOST > 65536) {
        slowly(view(&first), view(&rest), (Taker){.step = 65536, .pause_ms = 25, .room = 32768}, 65536, 500);
        /* Until there is room for one more byte, it takes longer than the limit. */
        rest.len = LESS_ROOM_BYTES;
        slowly(view(&first), view(&rest), less_room, 65536, 500);
        rest.len = 3000000;
#if defined(__linux__)
        /* Linux makes this room twice as large, and only reports it when a third is free. That takes
         * longer than the limit. */
        rest.len = 1500000;
        slowly(view(&first), view(&rest), (Taker){.step = 16384, .pause_ms = 40, .room = 400000}, 16384, 250);
#endif
    }

    /* Now it takes less than a part within the limit, but it never stops. */
    fill(&rest, 30000000, 100);
    Taker t = {.step = 1000, .pause_ms = 1, .room = 32768};
    CHECK(write_to(&t, view(&first), view(&rest), 1000000, 200) == ETIMEDOUT, "too slow");
    CHECK(t.took_ms >= 200 && t.got.len > 0 && t.got.len < 5000000, "after the limit");
    kr_str_drop(&t.got);

    parts_nobody_reads(view(&rest));

    /* The reader leaves in the middle. */
    int a;
    int b;
    size_t n;
    KrStr got = {NULL, 0, 0};
    pair(&a, &b);
    CHECK(kr_net_write_parts(a, view(&first), view(&rest), rest.len, 50) == ETIMEDOUT, "nobody reads");
    CHECK(kr_net_read(b, &got, 1000, 60000, &n) == 0 && n > 0, "read a little");
    kr_sys_close(&b);
    int err = kr_net_write_parts(a, view(&first), view(&rest), 65536, 60000);
    CHECK(err == EPIPE || err == ECONNRESET, "nobody is there any more");
    kr_sys_close(&a);
    kr_str_drop(&got);
    kr_str_drop(&first);
    kr_str_drop(&rest);
}

/* After the end of a write, nobody has to hear that the other side goes on reading. */
static void parts_reports(void* unused) {
    (void)unused;
    enum { ALL = 600000 };
    int a;
    pthread_t thread;
    KrStr text = {NULL, 0, 0};
    Taker t = {.step = 4096, .pause_ms = 1};
    fill(&text, ALL, 0);
    small_pair(&a, &t.fd, 200000);
    CHECK(pthread_create(&thread, NULL, takes, &t) == 0, "thread");
    CHECK(kr_net_write(a, view(&text), 60000) == 0, "write");
    CHECK(atomic_load(&t.all) < ALL, "the reader still has something to do");
    unsigned long long before = kr_poll_state(a) / KR_POLL_CHANGE;
    CHECK(before > 0, "the write had to wait");
    while (atomic_load(&t.all) < ALL) kr_task_sleep_ms(1);
    kr_task_sleep_ms(20);
    unsigned long long after = kr_poll_state(a) / KR_POLL_CHANGE;
    CHECK(after - before <= 1, "no reports that nobody has asked for");
    kr_net_close(&a);
    pthread_join(thread, NULL);
    kr_sys_close(&t.fd);
    kr_str_drop(&t.got);
    kr_str_drop(&text);
}

static void parts(void) {
    parts_cut();
    parts_pace();
    parts_large();
    if (kr_task_here() != NULL) parts_reports(NULL);
}

/* ---- closing ---- */

/* Writes `len` bytes of the text that `fill` makes, from `start` on, and waits until all of them can be read at `to`. */
static void large_arrives(int from, int to, size_t len, size_t start) {
    KrStr text = {NULL, 0, 0};
    fill(&text, len, start);
    CHECK(kr_net_write(from, view(&text), 60000) == 0, "write");
    int64_t begins = kr_time_timer_ns();
    int there = 0;
    while ((size_t)there < len) {
        CHECK(ioctl(to, FIONREAD, &there) == 0 && ms_since(begins) < 60000, "it arrives");
        kr_time_sleep_ms(1);
    }
    kr_str_drop(&text);
}

static void large_is(const KrStr* got, size_t len) {
    KrStr all = {NULL, 0, 0};
    fill(&all, len, 0);
    CHECK(got->len == len && memcmp(got->ptr, all.ptr, len) == 0, "every byte in its place");
    kr_str_drop(&all);
}

static atomic_ullong large_bytes;
static atomic_ullong large_sum;
static atomic_int large_readers;

/* Reads until the end, and throws the list away now and then. */
static void large_reads(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    for (size_t n = 1, i = 0; n > 0; i++) {
        got.len = 0;
        CHECK(kr_net_read(fd, &got, i % 4 == 0 ? 30000 : SIZE_MAX, 20000, &n) == 0 && n == got.len, "one of two readers");
        unsigned long long sum = 0;
        for (size_t at = 0; at < n; at++) sum += got.ptr[at];
        atomic_fetch_add(&large_sum, sum);
        atomic_fetch_add(&large_bytes, n);
        if (i % 3 != 0) continue;
        kr_str_drop(&got);
        got = (KrStr){NULL, 0, 0};
    }
    kr_str_drop(&got);
    kr_net_close(&fd);
    atomic_fetch_sub(&large_readers, 1);
}

/* Two handles read from one connection at the same moment, so each can take what the other one has just counted. Every
 * byte still arrives once, and nobody sleeps on although something is there. */
static void large_together(void) {
    static const size_t sizes[] = {20, 60000, 100000, 3, KR_NET_MOST, 40000, 1, KR_NET_MOST + 1u, 180000, 9000};
    for (int round = 0; round < 40; round++) {
        int a;
        int b;
        room_to_read = 200000;
        pair(&b, &a);
        room_to_read = 0;
        atomic_store(&large_bytes, 0);
        atomic_store(&large_sum, 0);
        atomic_store(&large_readers, 2);
        int second = kr_net_share(a);
        kr_spawn(large_reads, &a, sizeof(a));
        kr_spawn(large_reads, &second, sizeof(second));
        unsigned long long bytes = 0;
        unsigned long long sum = 0;
        for (size_t i = 0; i < 40; i++) {
            KrStr text = {NULL, 0, 0};
            fill(&text, sizes[(i * 7 + (size_t)round) % (sizeof(sizes) / sizeof(sizes[0]))], i);
            for (size_t at = 0; at < text.len; at++) sum += text.ptr[at];
            bytes += text.len;
            CHECK(kr_net_write(b, view(&text), 20000) == 0, "write");
            kr_str_drop(&text);
            /* Often both readers sleep when the next one arrives. */
            if (i % 3 == 0) kr_time_sleep_ms(1);
        }
        kr_net_close(&b);
        for (int64_t from = kr_time_timer_ns(); atomic_load(&large_readers) > 0;) {
            CHECK(ms_since(from) < 60000, "both hear of the end");
            kr_time_sleep_ms(1);
        }
        CHECK(atomic_load(&large_bytes) == bytes && atomic_load(&large_sum) == sum, "every byte once");
    }
}

static void large(void) {
    enum { LEN = 60000, PART = 16384 };
    int a;
    int b;
    size_t n;
    KrStr got = {NULL, 0, 0};
    /* The end that reads is the one that `room_to_read` is for. */
    room_to_read = 200000;
    pair(&b, &a);
    room_to_read = 0;
    /* On Linux, both ends can be ready at once. Then nobody has waited for this one yet, so nothing is known about it. */
    CHECK(kr_net_read(a, &got, 1, 1, &n) == ETIMEDOUT, "nothing is there yet");

    /* A list grows with what has arrived, not with what the caller would take. */
    large_arrives(b, a, 20, 0);
    CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == 20 && got.cap <= 40, "a small message");
    got.len = 0;
    large_arrives(b, a, PART, 0);
    CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == PART && got.cap == PART, "16 KB");
    large_is(&got, PART);
    CHECK(kr_net_read(a, &got, SIZE_MAX, 0, &n) == ETIMEDOUT && got.cap == PART, "nothing is left");

    /* About as much as one read takes. If it takes just that, it still knows that nothing is left. The report about the
     * bytes can come after the read, so it has several tries for that. */
    for (int i = -1; i <= 1; i++) {
        size_t len = i < 0 ? KR_NET_MOST - 1u : KR_NET_MOST + (size_t)i;
        bool knows = kr_task_here() == NULL;
        for (int round = 0; round == 0 || (!knows && round < 200); round++) {
            kr_str_drop(&got);
            got = (KrStr){NULL, 0, 0};
            large_arrives(b, a, len, 0);
            CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == len && got.cap <= len + 1, "one read or two");
            large_is(&got, len);
            if (kr_poll_is_empty(kr_poll_state(a))) knows = true;
            CHECK(kr_net_read(a, &got, SIZE_MAX, 0, &n) == ETIMEDOUT, "nothing is left");
        }
        CHECK(knows, "it knows that");
    }
    kr_str_drop(&got);
    got = (KrStr){NULL, 0, 0};

    /* It takes all that is there. */
    large_arrives(b, a, LEN, 0);
    CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == LEN && got.cap == LEN + 1, "a large message");
    large_is(&got, LEN);
    CHECK(kr_net_read(a, &got, SIZE_MAX, 0, &n) == ETIMEDOUT, "nothing is left");

    /* After a large one, a small one still gets a small list. The next large one goes straight to its place. */
    for (int i = 0; i < 9; i++) {
        kr_str_drop(&got);
        got = (KrStr){NULL, 0, 0};
        size_t len = i % 3 == 0 ? 20 : LEN - (size_t)i;
        large_arrives(b, a, len, 0);
        CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == len && got.cap <= len + 20, "one after the other");
        large_is(&got, len);
        CHECK(kr_net_read(a, &got, SIZE_MAX, 0, &n) == ETIMEDOUT, "nothing is left");
        KrPollFile* f = kr_poll_known(a);
        if (f != NULL) CHECK(atomic_load(&f->large) == (len > 20), "it still knows how large the last one was");
    }

    /* It never takes more than it should. The list at most doubles, as it always does. */
    kr_str_drop(&got);
    got = (KrStr){NULL, 0, 0};
    large_arrives(b, a, LEN, 0);
    CHECK(kr_net_read(a, &got, 20000, 10000, &n) == 0 && n == 20000, "as much as it wants");
    CHECK(!kr_poll_is_empty(kr_poll_state(a)), "it doesn't think that this was all");
    CHECK(kr_net_read(a, &got, LEN - 20000, 10000, &n) == 0 && n == LEN - 20000, "the last ones");
    CHECK(got.cap <= 2 * LEN, "not more room than that");
    large_is(&got, LEN);
    kr_str_drop(&got);

    /* A list that has the room already takes it with one read. */
    got = (KrStr){NULL, 0, 0};
    kr_text_reserve(&got, LEN + 1);
    const uint8_t* place = got.ptr;
    got.len = 0;
    large_arrives(b, a, LEN, 0);
    CHECK(kr_net_read(a, &got, 50000, 10000, &n) == 0 && n == 50000, "as much as it wants");
    CHECK(!kr_poll_is_empty(kr_poll_state(a)), "it doesn't think that this was all");
    CHECK(kr_net_read(a, &got, LEN - 50000, 10000, &n) == 0 && n == LEN - 50000, "the last ones");
    CHECK(got.ptr == place && got.cap == LEN + 1, "in the same place");
    large_is(&got, LEN);

    /* What it has learned from that must not hide what comes next. */
    large_arrives(b, a, 5, LEN);
    CHECK(kr_net_read(a, &got, 1, 10000, &n) == 0 && n == 1, "one more byte");
    CHECK(kr_net_read(a, &got, 100, 10000, &n) == 0 && n == 4, "four more");
    large_is(&got, LEN + 5);
    kr_str_drop(&got);

    /* There is room for more than a part, but not for all. */
    got = (KrStr){NULL, 0, 0};
    kr_text_reserve(&got, 20000);
    large_arrives(b, a, LEN, 0);
    CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == LEN && got.cap == LEN + 1, "all of it");
    large_is(&got, LEN);
    got.len = 0;
    large_arrives(b, a, LEN, 0);
    int64_t now = 0;
    CHECK(kr_net_read_now(a, &got, SIZE_MAX, &now) == 0 && now == LEN, "without waiting");
    large_is(&got, LEN);
    CHECK(kr_net_read_now(a, &got, SIZE_MAX, &now) == 0 && now == -1, "nothing is left");

    /* The end comes together with the bytes. */
    for (int i = 0; i < 3; i++) {
        size_t len = i == 0 ? LEN : i == 1 ? LEN + 1 : PART;
        got.len = 0;
        large_arrives(b, a, len, 0);
        CHECK(kr_net_end_writing(b) == 0, "the end");
        kr_time_sleep_ms(20);
        while (kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n > 0) {}
        CHECK(n == 0, "it hears of the end");
        large_is(&got, len);
        kr_net_close(&a);
        kr_net_close(&b);
        room_to_read = 200000;
        pair(&b, &a);
        room_to_read = 0;
    }

    /* The same limit on a new connection. There, any read that gives less than it asked for shows that nothing is left,
     * so what it asked for has to be right. */
    kr_str_drop(&got);
    got = (KrStr){NULL, 0, 0};
    large_arrives(b, a, LEN, 0);
    CHECK(kr_net_read(a, &got, 20000, 10000, &n) == 0 && n == 20000, "as much as it wants");
    CHECK(!kr_poll_is_empty(kr_poll_state(a)), "it doesn't think that this was all");
    CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == LEN - 20000, "the last ones");
    large_is(&got, LEN);

    /* It closes without any time left, while another large message hasn't been read. The other side still gets the
     * answer and hears of the end. Its own list has room from the first time on. */
    KrStr answer = {NULL, 0, 0};
    fill(&answer, LEN, 0);
    for (int i = 0; i < 3; i++) {
        got.len = 0;
        large_arrives(b, a, LEN, 0);
        CHECK(kr_net_read(a, &got, SIZE_MAX, 10000, &n) == 0 && n == LEN, "a large message");
        large_arrives(b, a, i == 0 ? LEN : i == 1 ? 2 * LEN : 20, 0);
        CHECK(kr_net_write(a, view(&answer), 10000) == 0, "an answer");
        kr_net_finish(&a, 0);
        got.len = 0;
        int err;
        while ((err = kr_net_read(b, &got, SIZE_MAX, 10000, &n)) == 0 && n > 0) {}
        CHECK(err == 0, "the end and no error");
        large_is(&got, LEN);
        kr_net_close(&b);
        room_to_read = 200000;
        pair(&b, &a);
        room_to_read = 0;
    }
    kr_str_drop(&answer);
    kr_net_close(&a);
    kr_net_close(&b);
    kr_str_drop(&got);
    large_together();
}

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
        /* It can have said before that nothing more will come. */
        if (i % 2 == 1) CHECK(kr_net_end_writing(b) == 0, "end");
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

static void waits_in_task(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    wait_forever(&fd);
}

static void accepts_in_task(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    accept_forever(&fd);
}

enum { STOP_ROUNDS = 300, STOP_ASKS = 2, STOP_LOOKS = 3 };
static pthread_mutex_t stop_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t stop_next = PTHREAD_COND_INITIALIZER;
static int stop_round;
static int stop_here;
static int64_t stop_from;

/* Waits until all threads are here. The last one prepares the next round. */
static void stop_meet(void) {
    pthread_mutex_lock(&stop_lock);
    int round = stop_round;
    if (++stop_here == STOP_ASKS + STOP_LOOKS) {
        stop_here = 0;
        stop_round++;
        atomic_store(&kr_stop_asked, false);
        atomic_store(&kr_stop_time, 0);
        stop_from = kr_time_timer_ns();
        pthread_cond_broadcast(&stop_next);
    }
    while (round == stop_round) pthread_cond_wait(&stop_next, &stop_lock);
    pthread_mutex_unlock(&stop_lock);
}

static void* stop_asks(void* arg) {
    (void)arg;
    for (int i = 0; i < STOP_ROUNDS; i++) {
        stop_meet();
        kr_stop_on_signal(0);
    }
    stop_meet();
    return NULL;
}

/* Whoever hears of the stop also finds its time, however soon that is. */
static void* stop_looks(void* arg) {
    (void)arg;
    for (int i = 0; i < STOP_ROUNDS; i++) {
        stop_meet();
        while (!kr_net_stopping()) {}
        int64_t time = atomic_load(&kr_stop_time);
        int64_t ms = kr_net_stopping_ms();
        CHECK(time >= stop_from && time <= kr_time_timer_ns(), "the time of this round");
        CHECK(ms >= 0 && ms <= ms_since(stop_from), "so long ago");
        CHECK(atomic_load(&kr_stop_time) == time, "it stays");
    }
    stop_meet();
    return NULL;
}

static void stop_time(void) {
    CHECK(kr_net_stopping_ms() == -1, "nobody has asked");
    CHECK(kr_net_stop_on_signals() == 0, "signals");
    CHECK(kr_net_stopping_ms() == -1, "still nobody");
    int64_t from = kr_time_timer_ns();
    raise(SIGTERM);
    int64_t first = kr_net_stopping_ms();
    CHECK(first >= 0 && first <= ms_since(from), "now");
    kr_time_sleep_ms(50);
    CHECK(kr_net_stop() == 0, "a second time");
    int64_t later = kr_net_stopping_ms();
    CHECK(later >= 50 && later <= ms_since(from), "the first time counts");
    pthread_t threads[STOP_ASKS + STOP_LOOKS];
    for (int i = 0; i < STOP_ASKS + STOP_LOOKS; i++) {
        CHECK(pthread_create(&threads[i], NULL, i < STOP_ASKS ? stop_asks : stop_looks, NULL) == 0, "thread");
    }
    for (int i = 0; i < STOP_ASKS + STOP_LOOKS; i++) pthread_join(threads[i], NULL);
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
    kr_spawn_os(waits_in_task, &a, sizeof(a));
    for (int i = 0; i < 3; i++) {
        kr_spawn(waits_in_task, &a, sizeof(a));
        kr_spawn(accepts_in_task, &listener, sizeof(listener));
    }
    kr_time_sleep_ms(50);
    CHECK(!kr_net_stopping(), "not yet");
    CHECK(kr_net_stop() == 0 && kr_net_stop() == 0 && kr_net_stopping(), "stop");
    for (int i = 0; i < 4; i++) pthread_join(threads[i], NULL);
    CHECK(kr_tasks_wait(20000), "tasks stop too, and a thread of `spawn_os`");
    unsigned asked = kr_poll_known(a)->asked | kr_poll_known(listener)->asked;
    CHECK((asked & KR_POLL_STOPS) == 0, "the system is only asked about what it can report");
    kr_spawn(waits_in_task, &a, sizeof(a));
    kr_spawn(accepts_in_task, &listener, sizeof(listener));
    CHECK(kr_tasks_wait(20000), "also those that only start to wait now");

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

/* ---- many ---- */

/* Two ends for each. If each of them kept a thread, not all could wait at once. */
#define MANY 600

static atomic_int many_ready;
static atomic_int many_step;

/* Ends a connection at once, without keeping its port for a while. */
static void cut(int* fd) {
    struct linger now = {1, 0};
    /* On macOS this fails if the other side has already done it. */
    setsockopt(*fd, SOL_SOCKET, SO_LINGER, &now, sizeof(now));
    kr_net_close(fd);
}

static void many_server(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    while (kr_net_wait(fd, -1) == 0 && kr_net_read(fd, &got, 100, 20000, &n) == 0 && n > 0) {
        CHECK(kr_net_write(fd, view(&got), 20000) == 0, "answer");
        got.len = 0;
    }
    kr_str_drop(&got);
    kr_net_close(&fd);
}

static void many_client(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    for (int round = 1; round <= 6; round++) {
        while (atomic_load(&many_step) < round) kr_task_sleep_ms(2);
        CHECK(kr_net_write(fd, lit("hello"), 20000) == 0, "ask");
        got.len = 0;
        while (got.len < 5) CHECK(kr_net_read(fd, &got, 100, 60000, &n) == 0 && n > 0, "the answer");
        CHECK(got.len == 5 && memcmp(got.ptr, "hello", 5) == 0, "the right answer");
        atomic_fetch_add(&many_ready, 1);
    }
    kr_str_drop(&got);
    cut(&fd);
}

static void many(void) {
    /* As on a Mac where nobody has changed it. The first socket raises it. */
    struct rlimit files;
    CHECK(getrlimit(RLIMIT_NOFILE, &files) == 0, "limit");
    files.rlim_cur = 256;
    CHECK(setrlimit(RLIMIT_NOFILE, &files) == 0, "limit");
    CHECK((size_t)MANY * 2 > 2 * KR_THREADS_MOST, "more than there can be threads");
    size_t before = 0;
    for (int again = 0; again < 3; again++) {
        atomic_store(&many_step, 0);
        for (int i = 0; i < MANY; i++) {
            int a;
            int b;
            pair(&a, &b);
            kr_spawn(many_server, &a, sizeof(a));
            kr_spawn(many_client, &b, sizeof(b));
        }
        for (int round = 1; round <= 6; round++) {
            atomic_store(&many_ready, 0);
            atomic_store(&many_step, round);
            while (atomic_load(&many_ready) < MANY) kr_time_sleep_ms(1);
        }
        CHECK(kr_tasks_wait(180000), "all of them end");
        if (again == 0) before = most_memory();
    }
#if defined(__OPTIMIZE__) && !defined(KR_TASKS_ASAN) && !defined(KR_TASKS_TSAN)
    CHECK(most_memory() < before + ((size_t)8 << 20), "no more memory than the first time");
#endif
    (void)before;
}

/* ---- idle ---- */

#define IDLE 2000
static int idle_first[2]; /* one byte for each visitor */
static int idle_ends[2];
static atomic_int idle_now;

static void idle_visitor(void* args) {
    (void)args;
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(idle_first[0], &got, 1, 20000, &n) == 0 && n == 1, "a first byte");
    atomic_fetch_add(&idle_now, 1);
    CHECK(kr_net_read(idle_ends[0], &got, 4096, 300000, &n) == 0 && n == 0, "the end");
    kr_str_drop(&got);
}

/* A server can have tens of thousands of visitors who do nothing. Each one should only need
 * the memory that its task needs anyway. */
static void idle(void) {
    CHECK(pipe(idle_first) == 0 && fcntl(idle_first[0], F_SETFL, O_NONBLOCK) == 0, "pipe");
    pair(&idle_ends[0], &idle_ends[1]);
    static char bytes[IDLE];
    CHECK(write(idle_first[1], bytes, IDLE) == IDLE, "write");
    size_t before = most_memory();
    for (int i = 0; i < IDLE; i++) kr_spawn(idle_visitor, NULL, 0);
    while (atomic_load(&idle_now) < IDLE) kr_time_sleep_ms(1);
    kr_time_sleep_ms(50);
    size_t each = (most_memory() - before) / IDLE;
#if defined(__OPTIMIZE__) && !defined(KR_TASKS_ASAN) && !defined(KR_TASKS_TSAN)
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    if (each > (page < 16384u ? 3u * page : page + 4096u)) {
        fprintf(stderr, "each visitor needs %zu bytes\n", each);
        CHECK(false, "a visitor who waits needs little memory");
    }
#endif
    (void)each;
    CHECK(kr_net_end_writing(idle_ends[1]) == 0, "end");
    CHECK(kr_tasks_wait(180000), "all of them end");
    for (int i = 0; i < 2; i++) {
        kr_sys_close(&idle_first[i]);
        kr_net_close(&idle_ends[i]);
    }
}

/* Waits until this is the only task that is left, or until none is. */
static void others_end(void) {
    size_t left = kr_task_here() == NULL ? 0 : 1;
    int64_t from = kr_time_timer_ns();
    for (;;) {
        kr_tasks_lock();
        bool ended = kr_tasks.left == left;
        kr_sys_unlock(&kr_tasks.lock);
        if (ended) return;
        CHECK(ms_since(from) < 60000, "every other task ends");
        kr_task_sleep_ms(1);
    }
}

/* ---- park ---- */

typedef struct Parked {
    int why; /* the runtime writes this */
    int fd;
    atomic_int* started; /* becomes 1000 + why */
    KrStr own; /* the task has to drop it, exactly once */
} Parked;

static atomic_int parked_live;
static atomic_int parked_most; /* how many there were at once */

static void parked_starts(void* args) {
    int live = atomic_fetch_add(&parked_live, 1) + 1;
    if (live > atomic_load(&parked_most)) atomic_store(&parked_most, live);
    Parked p;
    memcpy(&p, args, sizeof(p));
    CHECK(kr_strview_eq(view(&p.own), lit("arguments")), "the arguments");
    kr_str_drop(&p.own);
    CHECK(kr_task_here() != NULL, "it is a task");
    kr_task_yield();
    atomic_fetch_sub(&parked_live, 1);
    CHECK(atomic_exchange(p.started, 1000 + p.why) == 0, "it started twice");
}

static void park_it(int fd, int64_t timeout_ms, atomic_int* started) {
    atomic_store(started, 0);
    Parked p = {77, fd, started, kr_str_from_view(lit("arguments"))};
    CHECK(kr_net_park(fd, timeout_ms, parked_starts, &p, sizeof(p)) == 0, "park");
}

static void park_to_write(int fd, int64_t timeout_ms, atomic_int* started) {
    atomic_store(started, 0);
    Parked p = {77, fd, started, kr_str_from_view(lit("arguments"))};
    CHECK(kr_net_park_to_write(fd, timeout_ms, parked_starts, &p, sizeof(p)) == 0, "park");
}

static void starts_with(atomic_int* started, int why) {
    int64_t from = kr_time_timer_ns();
    while (atomic_load(started) == 0) {
        CHECK(ms_since(from) < 60000, "it has to start");
        kr_task_sleep_ms(1);
    }
    CHECK(atomic_load(started) == 1000 + why, "the reason");
}

static void waits(atomic_int* started) {
    kr_task_sleep_ms(30);
    CHECK(atomic_load(started) == 0, "it has to wait");
}

static void expect(int fd, const char* wanted) {
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(fd, &got, 100, 0, &n) == 0 && kr_strview_eq(view(&got), lit(wanted)), "it is there");
    kr_str_drop(&got);
}

static void park_reasons(void) {
    int a;
    int b;
    size_t n;
    atomic_int s;
    KrStr got = {NULL, 0, 0};
    /* Before and after it was parked, for a connection that nobody has used yet. */
    pair(&a, &b);
    CHECK(kr_net_write(b, lit("one"), 1000) == 0, "write");
    CHECK(kr_net_wait(a, 10000) == 0, "it has arrived");
    park_it(a, -1, &s);
    starts_with(&s, 0);
    expect(a, "one");
    park_it(a, 60000, &s);
    waits(&s);
    CHECK(kr_net_write(b, lit("two"), 1000) == 0, "write");
    starts_with(&s, 0);
    /* Some of it was not read. */
    CHECK(kr_net_read(a, &got, 1, 10000, &n) == 0 && n == 1, "read a part");
    park_it(a, -1, &s);
    starts_with(&s, 0);
    /* All of it was read, but the read could not know. */
    CHECK(kr_net_read(a, &got, 2, 10000, &n) == 0 && n == 2, "read the rest");
    park_it(a, -1, &s);
    waits(&s);
    CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
    starts_with(&s, 0);
    expect(a, "x");
    /* Nothing arrives. */
    int64_t from = kr_time_timer_ns();
    park_it(a, 50, &s);
    starts_with(&s, ETIMEDOUT);
    CHECK(ms_since(from) >= 50, "too early");
    park_it(a, 0, &s);
    starts_with(&s, ETIMEDOUT);
    /* Somebody closes it here, and the number belongs to another file after that. */
    park_it(a, -1, &s);
    waits(&s);
    kr_net_close(&a);
    starts_with(&s, EBADF);
    kr_net_close(&b);
    /* The end, before and after, and together with the last bytes. */
    pair(&a, &b);
    park_it(a, 60000, &s);
    waits(&s);
    kr_net_close(&b);
    starts_with(&s, 0);
    expect(a, "");
    park_it(a, 60000, &s);
    starts_with(&s, 0);
    kr_net_close(&a);
    pair(&a, &b);
    CHECK(kr_net_write(b, lit("bye"), 1000) == 0 && kr_net_end_writing(b) == 0, "write and end");
    park_it(a, -1, &s);
    starts_with(&s, 0);
    kr_task_sleep_ms(10);
    expect(a, "bye");
    park_it(a, -1, &s);
    starts_with(&s, 0);
    expect(a, "");
    kr_net_close(&a);
    kr_net_close(&b);
    /* The connection breaks. */
    pair(&a, &b);
    park_it(a, -1, &s);
    waits(&s);
    cut(&b);
    starts_with(&s, 0);
    kr_net_close(&a);
    kr_str_drop(&got);
}

/* The system can tell a worker about bytes that a task reads before that worker goes on. Then
 * there is nothing for a new task to do, so it has to wait as if nothing had happened. */
static void park_late_reports(void) {
    int a;
    int b;
    atomic_int s;
    pair(&a, &b);
    park_it(a, 60000, &s);
    for (int i = 0; i < 3; i++) {
        waits(&s);
        kr_poll_event(a, KR_POLL_IN, 5, NULL);
    }
    waits(&s);
    CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
    starts_with(&s, 0);
    expect(a, "x");
    /* The limit stays the same. */
    int64_t from = kr_time_timer_ns();
    park_it(a, 300, &s);
    while (atomic_load(&s) == 0) {
        kr_poll_event(a, KR_POLL_IN, 5, NULL);
        kr_task_sleep_ms(1);
        CHECK(ms_since(from) < 60000, "the limit has to end it");
    }
    starts_with(&s, ETIMEDOUT);
    CHECK(ms_since(from) >= 300, "too early");
    kr_net_close(&a);
    kr_net_close(&b);
}

/* The next visitor gets the same number, and says something, maybe even before that. */
static void next_visitor(int number, int* c, int d, bool early) {
    if (early) CHECK(kr_net_write(d, lit("secret"), 1000) == 0, "write");
    CHECK(dup2(*c, number) == number, "the same number");
    kr_net_close(c);
    kr_poll_start(number); /* everything that opens a connection does this */
    if (!early) CHECK(kr_net_write(d, lit("secret"), 1000) == 0, "write");
}

static void still_has_the_secret(int fd) {
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(fd, &got, 100, 60000, &n) == 0, "read");
    CHECK(kr_strview_eq(view(&got), lit("secret")), "nobody else has read it");
    kr_str_drop(&got);
}

/* Somebody closes the connection while a worker is about to look at it. The new task must
 * hear about that. It must never get what the next visitor with the same number says. */
static void park_closes(void) {
    int a;
    int b;
    int c;
    int d;
    atomic_int s;
    /* Closed without `kr_net_close`, and then the system still reports something. */
    pair(&a, &b);
    park_it(a, 60000, &s);
    CHECK(close(a) == 0, "close");
    waits(&s);
    kr_poll_event(a, KR_POLL_IN, 5, NULL);
    starts_with(&s, EBADF);
    kr_net_close(&b);
    for (int i = 0; i < 400; i++) {
        pair(&a, &b);
        pair(&c, &d);
        int number = a;
        park_it(a, i % 3 == 0 ? -1 : 60000, &s);
        kr_poll_event(a, KR_POLL_IN, 5, NULL);
        int64_t until = kr_time_timer_ns() + i % 10 * 2000;
        while (kr_time_timer_ns() < until) {}
        if (i % 4 != 3) kr_net_close(&a); /* otherwise `dup2` closes it, and nobody hears of it */
        if (i % 4 != 0) next_visitor(number, &c, d, i % 4 == 2);
        starts_with(&s, EBADF);
        if (i % 4 != 0) {
            still_has_the_secret(number);
            kr_net_close(&number);
        }
        kr_net_close(&c);
        cut(&b); /* so the system can use the ports again at once */
        cut(&d);
    }
}

/* Here the task looks itself, so a late report starts it too. */
static void park_to_try(void) {
    int a;
    int b;
    atomic_int s;
    pair(&a, &b);
    const int64_t limits[] = {-1, 60000};
    for (int i = 0; i < 2; i++) {
        Parked p = {77, a, &s, kr_str_from_view(lit("arguments"))};
        atomic_store(&s, 0);
        CHECK(kr_net_park_to_try(a, limits[i], parked_starts, &p, sizeof(p)) == 0, "park");
        waits(&s);
        kr_poll_event(a, KR_POLL_IN, 5, NULL);
        starts_with(&s, 0);
    }
    Parked p = {77, a, &s, kr_str_from_view(lit("arguments"))};
    atomic_store(&s, 0);
    CHECK(kr_net_park_to_try(a, 50, parked_starts, &p, sizeof(p)) == 0, "park");
    starts_with(&s, ETIMEDOUT);
    CHECK(kr_net_write(b, lit("x"), 1000) == 0 && kr_net_wait(a, 10000) == 0, "it has arrived");
    p = (Parked){77, a, &s, kr_str_from_view(lit("arguments"))};
    atomic_store(&s, 0);
    CHECK(kr_net_park_to_try(a, 60000, parked_starts, &p, sizeof(p)) == 0, "park");
    starts_with(&s, 0);
    expect(a, "x");
    kr_net_close(&a);
    kr_net_close(&b);
}

/* It says apart that nothing is there, that nothing comes any more, and that the connection has broken down. */
static void read_now(void) {
    int a;
    int b;
    int64_t n = 0;
    KrStr got = {NULL, 0, 0};
    pair(&a, &b);
    CHECK(kr_net_read_now(a, &got, 100, &n) == 0 && n == -1 && got.len == 0, "nothing is there");
    CHECK(kr_net_write(b, lit("hello"), 1000) == 0 && kr_net_wait(a, 10000) == 0, "it has arrived");
    CHECK(kr_net_read_now(a, &got, 2, &n) == 0 && n == 2, "a part");
    CHECK(kr_net_read_now(a, &got, 100, &n) == 0 && n == 3, "the rest");
    CHECK(kr_strview_eq(view(&got), lit("hello")), "all of it");
    CHECK(kr_net_read_now(a, &got, 100, &n) == 0 && n == -1, "nothing is left");
    /* What it has learned must not hide what comes next. */
    CHECK(kr_net_write(b, lit("more"), 1000) == 0 && kr_net_wait(a, 10000) == 0, "it has arrived");
    CHECK(kr_net_read_now(a, &got, SIZE_MAX, &n) == 0 && n == 4, "more");
    CHECK(kr_net_end_writing(b) == 0 && kr_net_wait(a, 10000) == 0, "the end");
    for (int i = 0; i < 2; i++) CHECK(kr_net_read_now(a, &got, 100, &n) == 0 && n == 0, "nothing comes any more");
    kr_net_close(&a);
    kr_net_close(&b);
    pair(&a, &b);
    cut(&b);
    CHECK(kr_net_wait(a, 10000) == 0, "it is broken");
    CHECK(kr_net_read_now(a, &got, 100, &n) == ECONNRESET, "it says so");
    kr_net_close(&a);
    CHECK(kr_net_read_now(-1, &got, 100, &n) == EBADF, "no connection");
    CHECK(kr_net_read_now(-1, &got, 0, &n) == EINVAL, "read nothing");
    kr_str_drop(&got);
}

/* After an error, everything still belongs to the caller, and nobody waits for it. */
static void park_errors(void) {
    atomic_int s;
    atomic_store(&s, 0);
    int fd = open("/dev/null", O_RDONLY | O_CLOEXEC);
    CHECK(fd >= 0 && close(fd) == 0, "a number without a file");
    const int bad[] = {-1, fd, INT_MAX};
    /* The last one could be open. There is only no place for it. */
    const int why[] = {EBADF, EBADF, EMFILE};
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        Parked p = {77, bad[i], &s, kr_str_from_view(lit("arguments"))};
        CHECK(kr_net_park(bad[i], 1000, parked_starts, &p, sizeof(p)) == why[i], "no connection");
        CHECK(p.why == 77 && kr_strview_eq(view(&p.own), lit("arguments")), "the arguments are still here");
        kr_str_drop(&p.own);
    }
    kr_task_sleep_ms(10);
    kr_sys_lock(&kr_tasks.lock);
    CHECK(atomic_load(&s) == 0 && kr_tasks.left == 0, "nothing was started");
    kr_sys_unlock(&kr_tasks.lock);
}

/* A server can have more visitors than the 65,536 that used to be the most. */
static void park_high_number(void) {
    int a;
    int b;
    atomic_int s;
    struct rlimit files;
    pair(&a, &b);
    CHECK(getrlimit(RLIMIT_NOFILE, &files) == 0, "limit");
    int last = files.rlim_cur < KR_SYS_FILES_MOST ? (int)files.rlim_cur - 1 : KR_SYS_FILES_MOST - 1;
    /* macOS can say that there is no limit, but there is one. */
    int high = -1;
    for (int from = last; high < 0 && from > 1000; from -= from / 8) high = fcntl(a, F_DUPFD_CLOEXEC, from);
    CHECK(high > 1000, "a high number");
    kr_net_close(&a);
    park_it(high, 60000, &s);
    waits(&s);
    CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
    starts_with(&s, 0);
    expect(high, "x");
    kr_net_close(&high);
    kr_net_close(&b);
}

/* Arguments that are too large for a stack. */
typedef struct Large {
    int why;
    atomic_int* started;
    uint8_t bytes[20000];
} Large;

static void large_starts(void* args) {
    const Large* l = (const Large*)args;
    for (size_t i = 0; i < sizeof(l->bytes); i++) CHECK(l->bytes[i] == (uint8_t)(i * 7u), "all bytes");
    atomic_store(l->started, 1000 + l->why);
}

static void park_large(void) {
    static Large l;
    int a;
    int b;
    atomic_int s;
    atomic_store(&s, 0);
    l.started = &s;
    for (size_t i = 0; i < sizeof(l.bytes); i++) l.bytes[i] = (uint8_t)(i * 7u);
    pair(&a, &b);
    CHECK(kr_net_park(a, 60000, large_starts, &l, sizeof(l)) == 0, "park");
    memset(l.bytes, 0, sizeof(l.bytes)); /* it has its own copy */
    CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
    starts_with(&s, 0);
    kr_net_close(&a);
    kr_net_close(&b);
}

/* Every visitor asks many times. After each answer the task ends. Sometimes the question
 * arrives at about the same time as the limit passes. */
#define PARK_VISITORS (SLOW ? 60 : 200)
#define PARK_ROUNDS (SLOW ? 40 : 150)
static atomic_int park_parks;
static atomic_int park_starts;
static atomic_int park_lates;
static atomic_int park_live;
static atomic_int park_most;

typedef struct ParkServer {
    int why;
    int fd;
    int round;
} ParkServer;

static void park_again(ParkServer p);

static void park_serves(void* args) {
    ParkServer p;
    memcpy(&p, args, sizeof(p));
    KrStr got = {NULL, 0, 0};
    size_t n = 1;
    int live = atomic_fetch_add(&park_live, 1) + 1;
    for (int most = atomic_load(&park_most); live > most;) {
        if (atomic_compare_exchange_weak(&park_most, &most, live)) break;
    }
    atomic_fetch_add(&park_starts, 1);
    CHECK(p.why == 0 || p.why == ETIMEDOUT, "the reason");
    if (p.why == 0) {
        CHECK(kr_net_read(p.fd, &got, 100, 0, &n) == 0, "there has to be something");
        if (n > 0) CHECK(kr_net_write(p.fd, view(&got), 60000) == 0, "answer");
    } else {
        atomic_fetch_add(&park_lates, 1);
    }
    kr_str_drop(&got);
    if (p.round % 7 == 0) kr_task_yield();
    p.round++;
    atomic_fetch_sub(&park_live, 1);
    if (n == 0) kr_net_close(&p.fd);
    else park_again(p);
}

static void park_again(ParkServer p) {
    atomic_fetch_add(&park_parks, 1);
    CHECK(kr_net_park(p.fd, p.round % 3 == 0 ? 1 : 60000, park_serves, &p, sizeof(p)) == 0, "park");
}

static void park_asks(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    for (int i = 0; i < PARK_ROUNDS; i++) {
        if (i % 5 == 0) kr_task_sleep_ms(i % 3);
        CHECK(kr_net_write(fd, lit("hello"), 60000) == 0, "ask");
        got.len = 0;
        while (got.len < 5) CHECK(kr_net_read(fd, &got, 100, 60000, &n) == 0 && n > 0, "the answer");
        CHECK(kr_strview_eq(view(&got), lit("hello")), "the right answer");
    }
    kr_str_drop(&got);
    kr_net_close(&fd);
}

static void park_storm(void) {
    for (int i = 0; i < PARK_VISITORS; i++) {
        int a;
        int b;
        pair(&a, &b);
        park_again((ParkServer){77, a, i});
        kr_spawn(park_asks, &b, sizeof(b));
    }
}

static void park_storm_ended(void) {
    CHECK(atomic_load(&park_parks) == atomic_load(&park_starts), "each one starts once");
    CHECK(atomic_load(&park_starts) >= PARK_VISITORS * (PARK_ROUNDS + 1), "as often as somebody asked");
}

/* Many become ready at the same moment, but only a few tasks may live. */
static void park_crowd(int most) {
    static int a[100];
    static int b[100];
    static atomic_int s[100];
    kr_tasks_limit((size_t)most);
    atomic_store(&parked_most, 0);
    for (int i = 0; i < 100; i++) {
        pair(&a[i], &b[i]);
        park_it(a[i], 60000, &s[i]);
    }
    for (size_t i = 0; i < KR_LIMITS_LISTS; i++) {
        kr_sys_lock(&kr_limits[i].lock);
        CHECK(kr_limits[i].len < 16, "their limits are not all in the same few lists");
        kr_sys_unlock(&kr_limits[i].lock);
    }
    for (int i = 0; i < 100; i++) CHECK(kr_net_write(b[i], lit("x"), 1000) == 0, "write");
    for (int i = 0; i < 100; i++) {
        starts_with(&s[i], 0);
        kr_net_close(&a[i]);
        kr_net_close(&b[i]);
    }
    CHECK(atomic_load(&parked_most) <= most, "no more tasks than the limit");
    kr_sys_lock(&kr_tasks.lock);
    CHECK(kr_tasks.waiting == 0, "no task waits for a place");
    kr_sys_unlock(&kr_tasks.lock);
    kr_tasks_limit(KR_TASKS_MOST_SAFE);
}

static atomic_bool full_ends;

static void takes_the_place(void* args) {
    (void)args;
    while (!atomic_load(&full_ends)) kr_task_sleep_ms(1);
}

/* Something arrives, but there is no place for one more task. */
static void arrives_when_full(int a, int b, atomic_int* s) {
    atomic_store(&full_ends, false);
    kr_tasks_limit(1);
    kr_spawn(takes_the_place, NULL, 0);
    park_it(a, 60000, s);
    CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
    int64_t from = kr_time_timer_ns();
    for (bool queued = false; !queued;) {
        kr_sys_lock(&kr_tasks.lock);
        queued = kr_tasks.spawn_first != NULL;
        kr_sys_unlock(&kr_tasks.lock);
        kr_time_sleep_ms(1);
        CHECK(ms_since(from) < 60000, "it has to wait for a place");
    }
    waits(s);
}

/* A visitor gets its task just when the limit goes down to 1. That one keeps its thread until another
 * task has run, which is ready but has no thread yet. */
static _Atomic(KrWait*) lowered_wait;
static atomic_bool lowered_ran;
static atomic_int lowered_there;

static void lowered_waits(void* args) {
    (void)args;
    KrWait w;
    kr_wait_start(&w);
    atomic_store(&lowered_wait, &w);
    kr_wait(&w, KR_TIME_NEVER);
    atomic_store(&lowered_ran, true);
}

static void lowered_spins(void* args) {
    (void)args;
    atomic_fetch_add(&lowered_there, 1);
    int64_t start = kr_time_timer_ns();
    while (!atomic_load(&lowered_ran)) {
        CHECK(ms_since(start) < 60000, "the other task gets a thread");
        sched_yield();
    }
}

static void park_lowered(void) {
    for (int round = 0; round < 10; round++) {
        int a, b, why = 0;
        pair(&a, &b);
        kr_tasks_limit(8);
        atomic_store(&lowered_wait, NULL);
        atomic_store(&lowered_ran, false);
        atomic_store(&lowered_there, 0);
        kr_spawn(lowered_spins, NULL, 0);
        kr_spawn(lowered_waits, NULL, 0);
        while (atomic_load(&lowered_there) < 1 || atomic_load(&lowered_wait) == NULL) kr_time_sleep_ms(1);
        kr_time_sleep_ms(20); /* the thread of the one that waits goes to sleep */
        CHECK(kr_net_park(a, 60000, lowered_spins, &why, sizeof(why)) == 0, "park");
        atomic_store(&is_paused, false);
        atomic_store(&may_go_on, false);
        atomic_store(&pause_at, 1);
        CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
        while (!atomic_load(&is_paused)) kr_time_sleep_ms(1);
        kr_tasks_limit(1);
        KrWait* w = atomic_load(&lowered_wait);
        CHECK(kr_wait_win(w, 1), "it still waits");
        kr_wait_wake(w);
        kr_time_sleep_ms(5);
        atomic_store(&may_go_on, true);
        CHECK(kr_tasks_wait(300000), "every task ends");
        kr_net_close(&a);
        kr_net_close(&b);
    }
    kr_tasks_limit(KR_TASKS_MOST_SAFE);
}

static void park_full(void) {
    int a;
    int b;
    int c;
    int d;
    atomic_int s;
    pair(&a, &b);
    arrives_when_full(a, b, &s);
    atomic_store(&full_ends, true);
    starts_with(&s, 0);
    expect(a, "x");
    CHECK(kr_tasks_wait(180000), "all of them end");
    /* Somebody closes the connection before there is a place, with or without
     * `kr_net_close`, and maybe there is a next visitor. */
    for (int how = 0; how < 3; how++) {
        if (how > 0) pair(&a, &b);
        pair(&c, &d);
        arrives_when_full(a, b, &s);
        int number = a;
        if (how != 2) kr_net_close(&a);
        if (how != 0) next_visitor(number, &c, d, how == 1);
        atomic_store(&full_ends, true);
        starts_with(&s, EBADF);
        if (how != 0) {
            still_has_the_secret(number);
            kr_net_close(&number);
        }
        kr_net_close(&b);
        kr_net_close(&c);
        kr_net_close(&d);
        CHECK(kr_tasks_wait(180000), "all of them end");
    }
    kr_tasks_limit(KR_TASKS_MOST_SAFE);
}

/* What `park` in Kraken does if the system refuses: the handler still starts, with the reason. */
typedef struct Refused {
    int why;
    int fd;
    size_t number;
} Refused;

#define REFUSED 40
static atomic_int refused_why[REFUSED];    /* what each handler has got */
static atomic_int refused_starts[REFUSED]; /* how often it ran */
static atomic_int refused_back;            /* how many are back from `park` */
static atomic_int refused_early;           /* handlers that ran while there was no place for them */

static void refused_starts_now(void* args) {
    Refused* r = (Refused*)args;
    atomic_store(&refused_why[r->number], r->why);
    atomic_fetch_add(&refused_starts[r->number], 1);
}

static void refused_parks(void* args) {
    Refused r = *(Refused*)args;
    r.why = kr_net_park(r.fd, 1000, refused_starts_now, &r, sizeof(r));
    CHECK(r.why != 0, "refused");
    kr_note_spawn(refused_starts_now, &r, sizeof(r));
    /* This one still has a place, and nobody took its time. */
    atomic_fetch_add(&refused_back, 1);
    if (kr_tasks.most == 1) {
        kr_task_sleep_ms(1);
        if (atomic_load(&refused_starts[r.number]) != 0) atomic_fetch_add(&refused_early, 1);
    }
}

/* There are fewer places than tasks, and each task needs a second one for its handler. If it kept its own while it waits
 * for that, all would wait for each other. */
static void park_refused(void) {
    const int bad[] = {-1, INT_MAX};
    const int why[] = {EBADF, EMFILE};
    const size_t most[] = {1, 2, 7};
    for (size_t k = 0; k < sizeof(most) / sizeof(most[0]); k++) {
        kr_tasks_limit(most[k]);
        for (size_t i = 0; i < REFUSED; i++) {
            atomic_store(&refused_why[i], 0);
            atomic_store(&refused_starts[i], 0);
        }
        atomic_store(&refused_back, 0);
        for (size_t i = 0; i < REFUSED; i++) {
            Refused r = {0, bad[i % 2], i};
            kr_spawn(refused_parks, &r, sizeof(r));
        }
        CHECK(kr_tasks_wait(180000), "all of them end");
        CHECK(atomic_load(&refused_back) == REFUSED && atomic_load(&refused_early) == 0, "nobody keeps two places");
        for (size_t i = 0; i < REFUSED; i++) {
            CHECK(atomic_load(&refused_starts[i]) == 1, "exactly once");
            CHECK(atomic_load(&refused_why[i]) == why[i % 2], "the reason");
        }
    }
    kr_tasks_limit(KR_TASKS_MOST_SAFE);
    /* Outside of a task it works too. */
    Refused r = {EBADF, -1, 0};
    kr_note_spawn(refused_starts_now, &r, sizeof(r));
    CHECK(kr_tasks_wait(180000) && atomic_load(&refused_starts[0]) == 2, "from a thread");
}

/* The point of all this: visitors who say nothing need almost no memory. If all of them
 * then say something at once, they need only a few stacks. */
#define QUIET 1000
static int quiet_a[QUIET];
static int quiet_b[QUIET];
static atomic_int quiet_s[QUIET];

static void park_quiet(void) {
    for (int i = 0; i < QUIET; i++) pair(&quiet_a[i], &quiet_b[i]);
    size_t before = most_memory();
    for (int i = 0; i < QUIET; i++) park_it(quiet_a[i], 60000, &quiet_s[i]);
    size_t each = (most_memory() - before) / QUIET;
#if defined(__OPTIMIZE__) && !defined(KR_TASKS_ASAN) && !defined(KR_TASKS_TSAN)
    if (each > 1000) {
        fprintf(stderr, "each one needs %zu bytes\n", each);
        CHECK(false, "a visitor without a task needs almost no memory");
    }
#endif
    (void)each;
    for (int i = 0; i < QUIET; i++) CHECK(kr_net_write(quiet_b[i], lit("x"), 1000) == 0, "write");
    for (int i = 0; i < QUIET; i++) {
        starts_with(&quiet_s[i], 0);
        expect(quiet_a[i], "x");
    }
}

static void* parks_and_stops(void* unused) {
    (void)unused;
    for (int i = 0; i < QUIET / 2; i++) park_it(quiet_a[i], 60000, &quiet_s[i]);
    return NULL;
}

/* Everybody starts, also those who are parked while the program is asked to stop, and
 * after that. They hear about it even if there is no place for one more task. */
static void park_stops(void) {
    pthread_t t;
    int a;
    int b;
    atomic_int s;
    pair(&a, &b);
    arrives_when_full(a, b, &s);
    for (int i = QUIET / 2; i < QUIET; i++) park_it(quiet_a[i], i % 2 == 0 ? -1 : 60000, &quiet_s[i]);
    CHECK(pthread_create(&t, NULL, parks_and_stops, NULL) == 0, "start");
    while (atomic_load(&quiet_s[QUIET / 4]) != 0) kr_task_sleep_ms(0);
    CHECK(kr_net_stop() == 0, "stop");
    pthread_join(t, NULL);
    int64_t from = kr_time_timer_ns();
    for (int i = 0; i < QUIET; i++) {
        KrPollFile* f = kr_poll_known(quiet_a[i]);
        for (bool heard = false; !heard;) {
            kr_sys_lock(&f->lock);
            heard = f->first == NULL;
            kr_sys_unlock(&f->lock);
            if (!heard) kr_time_sleep_ms(1);
            CHECK(ms_since(from) < 60000, "it has to hear about the end");
        }
    }
    CHECK(atomic_load(&s) == 0, "there is no place yet");
    atomic_store(&full_ends, true);
    starts_with(&s, 0);
    kr_tasks_limit(KR_TASKS_MOST_SAFE);
    kr_net_close(&a);
    kr_net_close(&b);
}

static void park_stopped(void) {
    /* Now everybody has heard about it, so this one has to find out alone. */
    CHECK(atomic_load(&quiet_s[0]) == 1000 + KR_ERR_STOPPED, "it hears that it stops");
    park_it(quiet_a[0], -1, &quiet_s[0]);
    park_it(quiet_a[1], 0, &quiet_s[1]);
    CHECK(kr_tasks_wait(180000), "it starts at once");
    for (int i = 0; i < QUIET; i++) {
        CHECK(atomic_load(&quiet_s[i]) == 1000 + KR_ERR_STOPPED, "everybody hears that it stops");
        kr_net_close(&quiet_a[i]);
        kr_net_close(&quiet_b[i]);
    }
}

static void park(void) {
    park_reasons();
    park_late_reports();
    park_to_try();
    read_now();
    park_closes();
    CHECK(kr_tasks_wait(180000), "all of them end");
    park_errors();
    park_high_number();
    park_large();
    park_quiet();
    park_lowered();
    park_full();
    park_refused();
    park_crowd(1);
    park_crowd(5);
    park_storm();
    CHECK(kr_tasks_wait(180000), "all of them end");
    park_storm_ended();
    park_stops();
    CHECK(kr_tasks_wait(180000), "it waits for those that are parked");
    park_stopped();
}

/* ---- room ---- */

/* The byte at this place of a long text. */
static uint8_t byte_at(size_t at) { return (uint8_t)(at * 31 + (at >> 8)); }

#define ROOM_TEXT ((size_t)1 << 20)
static uint8_t room_text[ROOM_TEXT];

/* Over a Unix socket, the system never moves anything on by itself. So it stays full if nobody reads,
 * and only there a test can say that something has to wait. */
static void room_pair(int* a, int* b, bool local) {
    if (!local) {
        small_pair(a, b, 32768);
        return;
    }
    int both[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, both) == 0, "a pair");
    for (int i = 0; i < 2; i++) {
        CHECK(fcntl(both[i], F_SETFL, O_NONBLOCK) == 0 && kr_net_prepare(both[i], AF_UNIX) == 0, "prepare");
    }
    *a = both[0];
    *b = both[1];
}

/* Writes until there is no more room. Returns how much that was. */
static size_t fills(int fd) {
    size_t all = 0;
    size_t sent;
    do {
        KrStrView rest = {room_text, 60000};
        CHECK(kr_net_write_some(fd, lit("first"), rest, &sent) == 0, "write");
        all += sent;
    } while (sent > 0);
    CHECK(all > 0, "there was room");
    return all;
}

static void drains(int fd, size_t all) {
    KrStr got = {NULL, 0, 0};
    size_t n;
    for (size_t done = 0; done < all; done += n) {
        got.len = 0;
        CHECK(kr_net_read(fd, &got, 65536, 60000, &n) == 0 && n > 0, "read");
    }
    kr_str_drop(&got);
}

/* `expect` for something that may still be on its way. */
static void arrives(int fd, const char* wanted) {
    KrStr got = {NULL, 0, 0};
    size_t n;
    while (got.len < strlen(wanted)) CHECK(kr_net_read(fd, &got, 100, 60000, &n) == 0 && n > 0, "read");
    CHECK(kr_strview_eq(view(&got), lit(wanted)), "the right text");
    kr_str_drop(&got);
}

static void room_reasons(bool local) {
    int a;
    int b;
    size_t sent;
    atomic_int s;
    atomic_int reads;
    room_pair(&a, &b, local);
    /* There is room, also if it has waited for that before. */
    for (int i = 0; i < 3; i++) {
        park_to_write(a, i == 1 ? -1 : 60000, &s);
        starts_with(&s, 0);
    }
    for (int i = 0; i < 3; i++) {
        size_t all = fills(a);
        park_to_write(a, i == 1 ? -1 : 60000, &s);
        if (local) waits(&s);
        drains(b, all);
        starts_with(&s, 0);
        CHECK(kr_net_write_some(a, lit("x"), lit(""), &sent) == 0 && sent == 1, "there is room");
        drains(b, 1);
    }
    /* Nobody reads. */
    size_t all = fills(a);
    if (local) {
        int64_t from = kr_time_timer_ns();
        park_to_write(a, 50, &s);
        starts_with(&s, ETIMEDOUT);
        CHECK(ms_since(from) >= 50, "too early");
        park_to_write(a, 0, &s);
        starts_with(&s, ETIMEDOUT);
    }
    /* Another task waits for something to read. Each one gets its own reason. */
    park_it(a, 60000, &reads);
    park_to_write(a, 60000, &s);
    CHECK(kr_net_write(b, lit("question"), 1000) == 0, "write");
    starts_with(&reads, 0);
    if (local) waits(&s);
    expect(a, "question");
    park_it(a, 60000, &reads);
    drains(b, all);
    starts_with(&s, 0);
    waits(&reads);
    CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
    starts_with(&reads, 0);
    expect(a, "x");
    /* The other side says that it sends nothing more. It can still read. */
    all = fills(a);
    park_to_write(a, 60000, &s);
    CHECK(kr_net_end_writing(b) == 0, "end");
    if (local) waits(&s);
    drains(b, all);
    starts_with(&s, 0);
    CHECK(kr_net_write_some(a, lit(""), lit("more"), &sent) == 0 && sent == 4, "it still reads");
    arrives(b, "more");
    /* Somebody closes it here. */
    fills(a);
    park_to_write(a, -1, &s);
    if (local) waits(&s);
    kr_net_close(&a);
    if (local) starts_with(&s, EBADF);
    else while (atomic_load(&s) == 0) kr_task_sleep_ms(1);
    kr_net_close(&b);
    /* The other side is gone, before and after. */
    for (int i = 0; i < 2; i++) {
        room_pair(&a, &b, local);
        fills(a);
        if (i == 1) kr_net_close(&b);
        park_to_write(a, 60000, &s);
        if (i == 0 && local) waits(&s);
        if (i == 0) kr_net_close(&b);
        starts_with(&s, 0);
        int err = kr_net_write_some(a, lit("x"), lit("y"), &sent);
        while (!local && err == 0) { /* there can be room before the news arrives */
            kr_task_sleep_ms(1);
            err = kr_net_write_some(a, lit("x"), lit("y"), &sent);
        }
        CHECK((err == EPIPE || err == ECONNRESET) && sent == 0, "the error");
        kr_net_close(&a);
    }
}

/* A report can come when the room is gone already. Then it goes on waiting, with the same limit. */
static void room_late_reports(void) {
    int a;
    int b;
    atomic_int s;
    room_pair(&a, &b, true);
    size_t all = fills(a);
    park_to_write(a, 60000, &s);
    for (int i = 0; i < 3; i++) {
        waits(&s);
        kr_poll_event(a, KR_POLL_OUT, 0, NULL);
    }
    waits(&s);
    drains(b, all);
    starts_with(&s, 0);
    fills(a);
    int64_t from = kr_time_timer_ns();
    park_to_write(a, 300, &s);
    while (atomic_load(&s) == 0) {
        kr_poll_event(a, KR_POLL_OUT, 0, NULL);
        kr_task_sleep_ms(1);
        CHECK(ms_since(from) < 60000, "the limit has to end it");
    }
    starts_with(&s, ETIMEDOUT);
    CHECK(ms_since(from) >= 300, "too early");
    kr_net_close(&a);
    kr_net_close(&b);
}

/* Somebody closes the connection while a worker is about to look at it, and the next visitor gets the
 * same number. The new task must not take that one for its own. Here it is always closed with
 * `kr_net_close`. Otherwise nothing could tell: the next one has room at once, and the note would wait
 * for just that. */
static void room_closes(void) {
    int a;
    int b;
    int c;
    int d;
    atomic_int s;
    for (int i = 0; i < 400; i++) {
        room_pair(&a, &b, true);
        room_pair(&c, &d, true);
        int number = a;
        fills(a);
        park_to_write(a, i % 3 == 0 ? -1 : 60000, &s);
        kr_poll_event(a, KR_POLL_OUT, 0, NULL);
        int64_t until = kr_time_timer_ns() + i % 10 * 2000;
        while (kr_time_timer_ns() < until) {}
        kr_net_close(&a);
        if (i % 2 != 0) next_visitor(number, &c, d, i % 4 == 3);
        starts_with(&s, EBADF);
        if (i % 2 != 0) kr_net_close(&number);
        kr_net_close(&b);
        kr_net_close(&c);
        kr_net_close(&d);
    }
}

static void room_errors(void) {
    atomic_int s;
    size_t sent;
    atomic_store(&s, 0);
    Parked p = {77, -1, &s, kr_str_from_view(lit("arguments"))};
    CHECK(kr_net_park_to_write(-1, 1000, parked_starts, &p, sizeof(p)) == EBADF, "no connection");
    CHECK(p.why == 77 && kr_strview_eq(view(&p.own), lit("arguments")), "the arguments are still here");
    kr_str_drop(&p.own);
    CHECK(kr_net_write_some(-1, lit("x"), lit(""), &sent) == EBADF && sent == 0, "no connection");
}

/* Every way to cut 20 bytes, as in `parts_cut`. */
static void room_cut(void) {
    int a;
    int b;
    size_t sent;
    size_t n;
    KrStr got = {NULL, 0, 0};
    KrStrView none = {NULL, 0};
    room_pair(&a, &b, false);
    atomic_store(&sends, 0);
    CHECK(kr_net_write_some(a, none, none, &sent) == 0 && sent == 0 && atomic_load(&sends) == 0, "nothing at all");
    size_t usual = atomic_load(&sys_most);
    const uint8_t* text = (const uint8_t*)"0123456789abcdefghij";
    for (int most = 1; most <= 21; most++) {
        atomic_store(&sys_most, (size_t)most);
        for (size_t len = 0; len <= 20; len++) {
            atomic_store(&sends, 0);
            for (size_t done = 0; done < 20; done += sent) {
                KrStrView first = done < len ? (KrStrView){text + done, len - done} : none;
                size_t from = done > len ? done : len;
                KrStrView rest = from < 20 ? (KrStrView){text + from, 20 - from} : none;
                CHECK(kr_net_write_some(a, first, rest, &sent) == 0 && sent > 0, "write");
            }
            CHECK(atomic_load(&sends) == (20 + most - 1) / most, "one system call each time");
            got.len = 0;
            while (got.len < 20) CHECK(kr_net_read(b, &got, 100, 60000, &n) == 0 && n > 0, "read");
            CHECK(got.len == 20 && memcmp(got.ptr, text, 20) == 0, "both texts in this order");
        }
    }
    atomic_store(&sys_most, usual);
    kr_str_drop(&got);
    kr_net_close(&a);
    kr_net_close(&b);
}

/* A server that only has a task for somebody while there is room to write. */
#define ROOM_VISITORS (SLOW ? 40 : 200)
#define ROOM_REPLY ((size_t)(SLOW ? 300000 : 1000000))
static atomic_int room_parks;
static atomic_int room_starts;
static atomic_int room_lates;
static atomic_int room_done;

typedef struct RoomServer {
    int why;
    int fd;
    int round;
    size_t done;
} RoomServer;

static void room_serves(void* args) {
    RoomServer p;
    memcpy(&p, args, sizeof(p));
    if (p.round++ > 0) atomic_fetch_add(&room_starts, 1);
    CHECK(p.why == 0 || p.why == ETIMEDOUT, "the reason");
    if (p.why == ETIMEDOUT) atomic_fetch_add(&room_lates, 1);
    size_t sent = 1;
    while (p.done < ROOM_REPLY && sent > 0) {
        size_t in_text = p.done % ROOM_TEXT;
        size_t len = ROOM_REPLY - p.done < ROOM_TEXT - in_text ? ROOM_REPLY - p.done : ROOM_TEXT - in_text;
        size_t half = len / 3;
        KrStrView first = {room_text + in_text, half};
        KrStrView rest = {room_text + in_text + half, len - half};
        CHECK(kr_net_write_some(p.fd, first, rest, &sent) == 0, "write");
        p.done += sent;
    }
    if (p.done == ROOM_REPLY) {
        kr_net_finish(&p.fd, 60000);
        return;
    }
    atomic_fetch_add(&room_parks, 1);
    CHECK(kr_net_park_to_write(p.fd, p.round % 5 == 0 ? 1 : 60000, room_serves, &p, sizeof(p)) == 0, "park");
}

static void room_reads(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t all = 0;
    size_t n = 1;
    for (int i = 0; n > 0; i++) {
        if (i % 16 == 0) kr_task_sleep_ms(i % 3);
        got.len = 0;
        CHECK(kr_net_read(fd, &got, (size_t)(i * 7919 % 60000 + 1), 60000, &n) == 0, "read");
        CHECK(memcmp(got.ptr, room_text + all, n) == 0, "the right bytes in the right order");
        all += n;
    }
    CHECK(all == ROOM_REPLY, "all of it");
    kr_str_drop(&got);
    kr_net_close(&fd);
    atomic_fetch_add(&room_done, 1);
}

static void room_storm(void) {
    _Static_assert(ROOM_TEXT >= 1000000, "a reader compares with one text");
    for (int i = 0; i < ROOM_VISITORS; i++) {
        int a;
        int b;
        room_pair(&a, &b, i % 2 == 0);
        RoomServer p = {.fd = a};
        kr_spawn(room_serves, &p, sizeof(p));
        kr_spawn(room_reads, &b, sizeof(b));
    }
}

/* If the program should stop, everybody hears about it, and the rest can still be sent. */
static void room_stops(void) {
    enum { STUCK = 20 };
    int a[STUCK];
    int b[STUCK];
    size_t all[STUCK];
    atomic_int s[STUCK];
    for (int i = 0; i < STUCK; i++) {
        room_pair(&a[i], &b[i], true);
        all[i] = fills(a[i]);
        park_to_write(a[i], i % 3 == 0 ? -1 : 60000, &s[i]);
    }
    waits(&s[0]);
    CHECK(kr_net_stop() == 0, "stop");
    for (int i = 0; i < STUCK; i++) starts_with(&s[i], KR_ERR_STOPPED);
    for (int i = 0; i < STUCK; i++) {
        park_to_write(a[i], 60000, &s[i]);
        starts_with(&s[i], KR_ERR_STOPPED);
        drains(b[i], all[i]);
        CHECK(kr_net_write_parts(a[i], lit("the "), lit("rest"), 1, 60000) == 0, "write");
        arrives(b[i], "the rest");
        kr_net_close(&a[i]);
        kr_net_close(&b[i]);
    }
}

static void room(void) {
    for (size_t i = 0; i < ROOM_TEXT; i++) room_text[i] = byte_at(i);
    room_reasons(true);
    room_reasons(false);
    room_late_reports();
    room_closes();
    room_errors();
    room_cut();
    CHECK(kr_tasks_wait(180000), "all of them end");
    room_storm();
    CHECK(kr_tasks_wait(180000), "all of them end");
    CHECK(atomic_load(&room_done) == ROOM_VISITORS, "every visitor got everything");
    CHECK(atomic_load(&room_parks) == atomic_load(&room_starts), "each one starts once");
    CHECK(atomic_load(&room_parks) > ROOM_VISITORS, "they had to wait for room");
    if (getenv("SHOW") != NULL) printf("%d parked, %d late\n", atomic_load(&room_parks), atomic_load(&room_lates));
    room_stops();
}

/* ---- pollers ---- */

typedef struct Answers {
    int why;
    int fd;
} Answers;

static atomic_int keeps_going; /* the next task that starts keeps its thread until this is 0 again */

/* Sends one byte back, and parks the connection for the next one. */
static void answers(void* args) {
    Answers x;
    memcpy(&x, args, sizeof(x));
    CHECK(x.why == 0, "something has arrived");
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(x.fd, &got, 1, 60000, &n) == 0, "read");
    int keeps = 1;
    if (atomic_compare_exchange_strong(&keeps_going, &keeps, 2)) {
        while (atomic_load(&keeps_going) != 0) {}
    }
    if (n == 0) {
        kr_net_close(&x.fd);
    } else {
        CHECK(kr_net_write(x.fd, view(&got), 60000) == 0, "write");
        CHECK(kr_net_park(x.fd, 60000, answers, &x, sizeof(x)) == 0, "park");
    }
    kr_str_drop(&got);
}

static void asks(int fd) {
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_write(fd, lit("x"), 60000) == 0, "write");
    CHECK(kr_net_read(fd, &got, 1, 60000, &n) == 0 && n == 1, "the answer");
    kr_str_drop(&got);
}

typedef struct Pollers {
    size_t n;
    size_t calls;
    size_t awake;
    bool calm;
    bool watched;
} Pollers;

static Pollers pollers_now(void) {
    KrTasks* p = &kr_tasks;
    kr_tasks_lock();
    Pollers now = {p->pollers, p->poll_calls, atomic_load(&p->awake) + atomic_load(&p->searching),
                   atomic_load(&p->poll_calm), p->poll_watched};
    kr_sys_unlock(&p->lock);
    CHECK(now.calls <= now.n && now.n <= 2, "only a poller can be called");
    return now;
}

/* How many workers have kept a stack. The checkers would not like how it looks. */
static int stacks_kept(void) {
    int n = 0;
    for (size_t i = 0; i < atomic_load(&kr_tasks.slots); i++) {
        n += *(uint8_t* volatile*)&kr_workers[i].spare != NULL;
    }
    return n;
}

static void gets_calm(int fd) {
    int64_t from = kr_time_timer_ns();
    for (Pollers now = pollers_now(); !now.calm || now.n != 2; now = pollers_now()) {
        CHECK(ms_since(from) < 60000, "with few visitors, two wait");
        asks(fd);
        kr_time_sleep_ms(5);
    }
}

static void nothing(void* args) { (void)args; }

static void all_have_come(void) {
    int64_t from = kr_time_timer_ns();
    for (Pollers now = pollers_now(); now.calls + now.awake > 0; now = pollers_now()) {
        CHECK(ms_since(from) < 20000, "whoever is called comes, and sleeps again");
        sched_yield();
    }
}

/* The system can report two calls as one, and somebody who only looks can take a call. */
static void calls_arrive(int fd) {
    int64_t from = kr_time_timer_ns();
    int both = 0;
    for (int i = 0; both < 100 || ms_since(from) < 300; i++) {
        CHECK(ms_since(from) < 60000, "both can be called at once");
        gets_calm(fd);
        all_have_come();
        int called = 0;
        for (int k = 0; k < 2; k++) {
            kr_tasks_lock();
            bool can = kr_tasks.pollers > kr_tasks.poll_calls;
            if (can) kr_tasks_call_poller();
            kr_sys_unlock(&kr_tasks.lock);
            called += can;
            if (i % 3 == 1) kr_poll_look();
            for (volatile int wait = 0; i % 3 == 2 && wait < i % 100 * 50; wait++) {}
        }
        both += called == 2;
        all_have_come();
    }
}

/* Like a web server: it calculates, answers, and keeps the task for a moment, because the next request
 * often comes at once. Otherwise it parks the connection. */
static void serves(void* args) {
    Answers x;
    memcpy(&x, args, sizeof(x));
    KrStr got = {NULL, 0, 0};
    size_t n;
    int err = kr_net_read(x.fd, &got, 1, 60000, &n);
    while (err == 0 && n > 0) {
        int64_t from = kr_time_timer_ns();
        while (kr_time_timer_ns() - from < 200000) {}
        CHECK(kr_net_write(x.fd, lit("x"), 60000) == 0, "write");
        err = kr_net_read(x.fd, &got, 1, 1, &n);
    }
    kr_str_drop(&got);
    if (err == 0) kr_net_close(&x.fd);
    else CHECK(kr_net_park(x.fd, 60000, serves, &x, sizeof(x)) == 0, "park");
}

#define VISITORS 16

/* Returns how many answers more than the last visitor somebody had, at any time. */
static int most_ahead(struct pollfd* all, int answers) {
    int had[VISITORS] = {0};
    int ahead = 0;
    for (int i = 0; i < VISITORS; i++) CHECK(write(all[i].fd, "x", 1) == 1, "write");
    for (int sum = 0; sum < answers;) {
        CHECK(poll(all, VISITORS, 20000) > 0, "somebody gets an answer");
        for (int i = 0; i < VISITORS; i++) {
            char byte;
            if (all[i].revents == 0) continue;
            CHECK(read(all[i].fd, &byte, 1) == 1, "read");
            had[i]++;
            sum++;
            CHECK(write(all[i].fd, "x", 1) == 1, "write");
        }
        int least = had[0];
        for (int i = 1; i < VISITORS; i++) least = had[i] < least ? had[i] : least;
        for (int i = 0; i < VISITORS; i++) ahead = had[i] - least > ahead ? had[i] - least : ahead;
    }
    /* Every one still gets an answer to its last request. */
    for (int i = 0; i < VISITORS; i++) {
        char byte;
        CHECK(poll(&all[i], 1, 20000) == 1 && read(all[i].fd, &byte, 1) == 1, "the last answer");
    }
    return ahead;
}

static void visitors_take_turns(void) {
    kr_tasks_lock();
    kr_tasks.processors = 1;
    kr_tasks_allow();
    kr_sys_unlock(&kr_tasks.lock);
    struct pollfd all[VISITORS];
    for (int i = 0; i < VISITORS; i++) {
        int fd;
        pair(&fd, &all[i].fd);
        all[i].events = POLLIN;
        Answers x = {0, fd};
        CHECK(kr_net_park(fd, 60000, serves, &x, sizeof(x)) == 0, "park");
    }
    /* If the computer is busy, it can stop one of the threads here in the middle of a round, and then the others
     * rightly go on. So what counts is the round in the middle, and only if it is like that each time. */
    int middle = 8;
    for (int try = 0; try < 6 && middle > 7; try++) {
        int rounds[17] = {0}; /* how many rounds had so many */
        for (int round = 0; round < 41; round++) {
            int ahead = most_ahead(all, 5 * VISITORS);
            rounds[ahead < 16 ? ahead : 16]++;
        }
        middle = 0;
        for (int n = rounds[0]; n <= 20; n += rounds[middle]) middle++;
        if (getenv("SHOW") != NULL) printf("somebody was %d answers ahead\n", middle);
    }
    CHECK(middle <= 7, "a visitor who comes back does not overtake the others");
    for (int i = 0; i < VISITORS; i++) kr_net_close(&all[i].fd);
    others_end();
}

/* ---- order ---- */

#define EACH 32 /* so many visitors who wait in a task, and so many who are parked */

static atomic_int order_open; /* 1: the worker is held, 2: it goes on */
static atomic_int order_next;
static atomic_int order_waits;  /* tasks that are about to wait */
static int order[2 * EACH];     /* who had their turn when, a number below EACH waits in a task */

static void takes_a_turn(int who) { order[atomic_fetch_add(&order_next, 1)] = who; }

static void has_waited(void* args) {
    Answers x;
    memcpy(&x, args, sizeof(x));
    KrStr got = {NULL, 0, 0};
    size_t n;
    atomic_fetch_add(&order_waits, 1);
    CHECK(kr_net_read(x.fd, &got, 1, 60000, &n) == 0 && n == 1, "read");
    takes_a_turn(x.why);
    kr_str_drop(&got);
    kr_net_close(&x.fd);
}

static void was_parked(void* args) {
    Answers x;
    memcpy(&x, args, sizeof(x));
    CHECK(x.why == 0, "something has arrived");
    takes_a_turn(EACH);
    kr_net_close(&x.fd);
}

static void holds_the_worker(void* args) {
    (void)args;
    atomic_store(&order_open, 1);
    while (atomic_load(&order_open) != 2) sched_yield();
}

/* Waits until so many tasks are ready, or until all have stopped. */
static void until_ready(size_t want) {
    int64_t from = kr_time_timer_ns();
    while (kr_tasks_ready() != want) {
        CHECK(ms_since(from) < 60000, "all visitors are ready");
        kr_time_sleep_ms(1);
    }
}

static void workers_for(size_t processors) {
    kr_tasks_lock();
    kr_tasks.processors = processors;
    kr_tasks_allow();
    kr_sys_unlock(&kr_tasks.lock);
}

/* Whoever waits in a task for their visitor must not go before those who have parked and were ready sooner. Otherwise
 * a visitor who asks again and again holds up the others. No time decides here: one worker is held until all have
 * something to read, and then only the order counts in which they get their turn. */
static void visitors_go_in_order(void) {
    workers_for(1);
    int far[2 * EACH];
    for (int i = 0; i < 2 * EACH; i++) {
        Answers x = {i < EACH ? i : 0, 0};
        pair(&x.fd, &far[i]);
        if (i < EACH) kr_spawn(has_waited, &x, sizeof(x));
        else CHECK(kr_net_park(x.fd, 60000, was_parked, &x, sizeof(x)) == 0, "park");
    }
    int64_t from = kr_time_timer_ns();
    while (atomic_load(&order_waits) < EACH) {
        CHECK(ms_since(from) < 60000, "all wait");
        kr_time_sleep_ms(1);
    }
    kr_time_sleep_ms(50);
    kr_spawn(holds_the_worker, NULL, 0);
    while (atomic_load(&order_open) != 1) kr_time_sleep_ms(1);
    workers_for(0); /* or another one would start, because this one is held for so long */
    /* The parked ones are ready first. */
    for (int i = EACH; i < 2 * EACH; i++) CHECK(write(far[i], "x", 1) == 1, "write");
    until_ready(EACH);
    for (int i = 0; i < EACH; i++) CHECK(write(far[i], "x", 1) == 1, "write");
    until_ready(2 * EACH);
    workers_for(1);
    atomic_store(&order_open, 2);
    others_end();
    CHECK(atomic_load(&order_next) == 2 * EACH, "everybody has had a turn");
    /* How many pairs there are in which one who waits goes before one who has parked. */
    int before = 0, waited = 0;
    for (int i = 0; i < 2 * EACH; i++) {
        if (order[i] < EACH) waited++;
        else before += waited;
    }
    if (getenv("SHOW") != NULL) printf("%d of %d pairs are in the wrong order\n", before, EACH * EACH);
    /* When all is right, there are at most 145, because now and then a task of the shared list has its turn early,
     * see `kr_worker_sees_others`. In the wrong order there are more than 500. */
    if (before >= 200) {
        fprintf(stderr, "%d of %d pairs are in the wrong order. Who had their turn, P has parked:", before, EACH * EACH);
        for (int i = 0; i < 2 * EACH; i++) fprintf(stderr, order[i] < EACH ? " %d" : " P", order[i]);
        fprintf(stderr, "\n");
    }
    CHECK(before < 200, "those who wait in a task do not go before those who have parked");
    for (int i = 0; i < 2 * EACH; i++) kr_sys_close(&far[i]);
}

/* ---- quick ---- */

#define QUICK_VISITORS 20
static KrMutex visits_lock;
static atomic_int visits_locked; /* visitors who have had the lock */
static atomic_int visits_quick;  /* visitors who needed none and have their answer */
static int visits_before;        /* how many of the first there were at the last of the second */

/* All visitors run this function. */
static void is_visited(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(fd, &got, 1, 60000, &n) == 0 && n == 1, "read");
    if (got.ptr[0] == 'l') {
        kr_mutex_lock(visits_lock);
        int64_t from = kr_time_timer_ns();
        while (kr_time_timer_ns() - from < 5000000) {}
        atomic_fetch_add(&visits_locked, 1);
        kr_mutex_unlock(visits_lock);
    } else if (atomic_fetch_add(&visits_quick, 1) == QUICK_VISITORS - 1) {
        visits_before = atomic_load(&visits_locked);
    }
    CHECK(kr_net_write(fd, view(&got), 60000) == 0, "write");
    kr_str_drop(&got);
    kr_net_close(&fd);
}

typedef struct Accepts {
    int listener;
    int visitors;
} Accepts;

static void accepts(void* args) {
    Accepts a;
    memcpy(&a, args, sizeof(a));
    for (int i = 0; i < a.visitors; i++) {
        int fd;
        KrNetAddress from;
        CHECK(kr_net_accept(a.listener, 60000, &fd, &from) == 0, "accept");
        kr_spawn(is_visited, &fd, sizeof(fd));
    }
}

static int visits(uint16_t port, const char* what) {
    int fd;
    CHECK(kr_net_connect(lit("127.0.0.1"), port, 60000, &fd) == 0, "connect");
    CHECK(kr_net_write(fd, lit(what), 60000) == 0, "write");
    return fd;
}

/* A server that accepts its visitors itself, and starts the same function for each. Many want a lock, and
 * each of them has it for 5 ms. Those who need no lock come after them. */
static void quick_visitors(void) {
    enum { MOST = 1000 };
    static int all[MOST];
    int want = (int)kr_tasks.processors + 40;
    if (want + QUICK_VISITORS > MOST) return;
    visits_lock = kr_mutex_new();
    /* If the computer is busy, it can stop a thread for longer than that. So the best round counts. */
    int least = want;
    for (int round = 0; round < 5 && least > 10; round++) {
        uint16_t port;
        Accepts a = {.listener = listen_on("127.0.0.1", &port), .visitors = want + QUICK_VISITORS};
        atomic_store(&visits_locked, 0);
        atomic_store(&visits_quick, 0);
        kr_spawn(accepts, &a, sizeof(a));
        for (int i = 0; i < want; i++) all[i] = visits(port, "l");
        while (atomic_load(&visits_locked) == 0) kr_time_sleep_ms(1);
        int before = atomic_load(&visits_locked);
        for (int i = 0; i < QUICK_VISITORS; i++) all[want + i] = visits(port, "q");
        others_end();
        if (getenv("SHOW") != NULL) printf("%d of %d had the lock before\n", visits_before - before, want - before);
        if (visits_before - before < least) least = visits_before - before;
        for (int i = 0; i < want + QUICK_VISITORS; i++) kr_net_close(&all[i]);
        kr_net_close(&a.listener);
    }
    CHECK(least <= 10, "those who need no lock do not wait for all the others");
    kr_mutex_drop(&visits_lock);
}

static void pollers(void) {
    int a;
    int b;
    pair(&a, &b);
    Answers x = {0, a};
    kr_tasks_limit(1);
    CHECK(kr_net_park(a, 60000, answers, &x, sizeof(x)) == 0, "park");
    for (int i = 0; i < 20; i++) {
        asks(b);
        kr_time_sleep_ms(3);
    }
    CHECK(atomic_load(&kr_tasks.slots) == 1, "one task at a time needs only one thread");
    kr_tasks_limit(KR_TASKS_MOST_SAFE);

    gets_calm(b);
    enum { ROUNDS = 40 };
    int watched = 0;
    int kept = 0;
    for (int i = 0; i < ROUNDS; i++) {
        asks(b);
        watched += pollers_now().watched;
        kr_time_sleep_ms(3);
        if (!SLOW) kept += stacks_kept() > 0;
    }
    CHECK(watched < ROUNDS / 2, "the watcher does not wake up for each visitor");
    CHECK(SLOW || kept > ROUNDS / 2, "the next task gets the same stack");
    int64_t from = kr_time_timer_ns();
    while (!SLOW && stacks_kept() > 0) {
        CHECK(ms_since(from) < 60000, "without visitors, the stacks are given back");
        kr_time_sleep_ms(10);
    }

    /* While one of them calculates, the other one is there. */
    int c;
    int d;
    pair(&c, &d);
    Answers y = {0, c};
    CHECK(kr_net_park(c, 60000, answers, &y, sizeof(y)) == 0, "park");
    gets_calm(b);
    atomic_store(&keeps_going, 1);
    CHECK(kr_net_write(d, lit("x"), 60000) == 0, "write");
    while (atomic_load(&keeps_going) != 2) sched_yield();
    for (int i = 0; i < 20; i++) asks(b);
    atomic_store(&keeps_going, 0);
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(d, &got, 1, 60000, &n) == 0 && n == 1, "the answer");
    kr_str_drop(&got);

    from = kr_time_timer_ns();
    while (pollers_now().calm) {
        CHECK(ms_since(from) < 60000, "with many visitors, one is enough");
        asks(b);
    }
    while (pollers_now().n > 1) {
        CHECK(ms_since(from) < 60000, "the second one stops");
        kr_time_sleep_ms(1);
    }

    calls_arrive(b);
    /* Without other workers, all calls go to the pollers. */
    kr_tasks_lock();
    kr_tasks.idle_ms = 1;
    kr_sys_unlock(&kr_tasks.lock);
    from = kr_time_timer_ns();
    for (int i = 0; i < 100 || ms_since(from) < 700; i++) {
        if (i % 50 == 0) gets_calm(b);
        for (int k = 0; k < i % 4; k++) kr_spawn(nothing, NULL, 0);
        asks(b);
        for (int k = 0; k < i % 3; k++) kr_spawn(nothing, NULL, 0);
        if (i % 5 == 0) kr_time_sleep_ms(2);
        all_have_come();
    }
    kr_net_close(&b);
    kr_net_close(&d);
    others_end();
}

/* ---- both ---- */

#define BOTH_BYTES ((size_t)3 << 20)
static atomic_int both_ended;

static void both_reader(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    size_t all = 0;
    while (all < 200) {
        got.len = 0;
        CHECK(kr_net_read(fd, &got, 1, -1, &n) == 0 && n == 1, "one byte");
        all += n;
    }
    kr_str_drop(&got);
    atomic_fetch_add(&both_ended, 1);
}

static void both_writer(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr data = {NULL, 0, 0};
    uint8_t part[1024];
    memset(part, 'x', sizeof(part));
    while (data.len < BOTH_BYTES) kr_text_add(&data, (KrStrView){part, sizeof(part)});
    CHECK(kr_net_write(fd, view(&data), -1) == 0, "write all");
    kr_str_drop(&data);
    atomic_fetch_add(&both_ended, 1);
}

/* While one task waits until it can write more, something arrives for the one that reads.
 * That must not make the system forget the one that writes. */
static void both(void) {
    for (int round = 0; round < 5; round++) {
        int a;
        int b;
        pair(&a, &b);
        atomic_store(&both_ended, 0);
        kr_spawn(both_writer, &a, sizeof(a));
        kr_spawn(both_reader, &a, sizeof(a));
        kr_time_sleep_ms(30); /* now the writer cannot go on */
        KrStr got = {NULL, 0, 0};
        size_t n;
        for (int i = 0; i < 200; i++) {
            CHECK(kr_net_write(b, lit("y"), 20000) == 0, "one byte");
            if (i % 50 == 0) kr_time_sleep_ms(2);
        }
        while (atomic_load(&both_ended) < 1) kr_time_sleep_ms(1); /* the reader is done */
        size_t all = 0;
        while (all < BOTH_BYTES) {
            got.len = 0;
            CHECK(kr_net_read(b, &got, 65536, 20000, &n) == 0 && n > 0, "the writer goes on");
            all += n;
        }
        CHECK(kr_tasks_wait(20000) && atomic_load(&both_ended) == 2, "both end");
        kr_str_drop(&got);
        cut(&a);
        cut(&b);
    }
}

/* ---- closed ---- */

static atomic_int closed_here;
static atomic_int closed_ended;

static void waits_until_closed(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    atomic_fetch_add(&closed_here, 1);
    CHECK(kr_net_wait(fd, -1) == EBADF, "it was closed");
    atomic_fetch_add(&closed_ended, 1);
}

static void reads_one(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(fd, &got, 10, 20000, &n) == 0 && n == 3, "only for the new one");
    kr_str_drop(&got);
    atomic_fetch_add(&closed_ended, 1);
}

/* How many wait for this file. */
static size_t waiting_for(int fd) {
    KrPollFile* f = kr_poll_known(fd);
    if (f == NULL) return 0;
    size_t n = 0;
    kr_sys_lock(&f->lock);
    for (KrPollWait* w = f->first; w != NULL; w = w->next) n++;
    kr_sys_unlock(&f->lock);
    return n;
}

static void wait_for_closed(int wanted) {
    int64_t start = kr_time_timer_ns();
    while (atomic_load(&closed_ended) < wanted) {
        CHECK(ms_since(start) < 20000, "everybody who waited wakes up");
        kr_time_sleep_ms(1);
    }
}

static void closing_here(void) {
    int same_number = 0;
    for (int round = 0; round < 100; round++) {
        int a;
        int b;
        pair(&a, &b);
        atomic_store(&closed_here, 0);
        atomic_store(&closed_ended, 0);
        for (int i = 0; i < 3; i++) kr_spawn(waits_until_closed, &a, sizeof(a));
        while (waiting_for(a) < 3) kr_time_sleep_ms(1);
        int old = a;
        kr_net_close(&a);
        /* Closing alone has to be enough. In the other rounds, the next one is there first. */
        if (round % 2 == 0) wait_for_closed(3);
        cut(&b);
        CHECK(a == -1, "it is gone");
        /* Most of the time, the next one gets the same number. */
        pair(&a, &b);
        same_number += a == old || b == old;
        kr_spawn(reads_one, &a, sizeof(a));
        CHECK(kr_net_write(b, lit("new"), 20000) == 0, "write");
        CHECK(kr_tasks_wait(20000) && atomic_load(&closed_ended) == 4, "nobody waits for ever");
        CHECK(waiting_for(a) == 0 && waiting_for(b) == 0, "nobody is left in a list");
        cut(&a);
        cut(&b);
    }
    CHECK(same_number > 0, "the same number came back at least once");
}

/* ---- lookups ---- */

#define SHARE 12
static atomic_int shared_out;

static void share_read(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(fd, &got, 1, -1, &n) == 0 && n == 1, "one byte for each");
    kr_str_drop(&got);
    atomic_fetch_add(&shared_out, 1);
}

static void share_accept(void* args) {
    int listener;
    memcpy(&listener, args, sizeof(listener));
    int fd;
    KrNetAddress from;
    CHECK(kr_net_accept(listener, -1, &fd, &from) == 0, "one visitor for each");
    kr_net_close(&fd);
    atomic_fetch_add(&shared_out, 1);
}

/* The system reports what arrives only after a task has waited for the connection. On a busy
 * computer a short limit can be over before the task gets that far, so it tries again with
 * more time. Nothing may be there to read. */
static void wait_once(int fd) {
    KrStr got = {NULL, 0, 0};
    size_t n;
    for (int64_t limit = 1; (kr_poll_file(fd)->asked & KR_POLL_IN) == 0; limit *= 2) {
        CHECK(limit < 20000, "the system reports");
        CHECK(kr_net_read(fd, &got, 1, limit, &n) == ETIMEDOUT, "nothing is there");
    }
    kr_str_drop(&got);
}

/* Something arrives after the task has tried to read, and before it waits. The system
 * reports that only once, and nobody waits for it at that moment. */
static void share_late(void* args) {
    int ends[2];
    memcpy(ends, args, sizeof(ends));
    KrStr got = {NULL, 0, 0};
    size_t n;
    wait_once(ends[0]);
    for (int i = 0; i < 20; i++) {
        KrNetSeen seen = kr_net_seen(ends[0], false);
        CHECK(kr_net_write(ends[1], lit("x"), 1000) == 0, "one byte");
        int64_t start = kr_time_timer_ns();
        while (kr_net_seen(ends[0], false).state[0] == seen.state[0]) {
            CHECK(ms_since(start) < 20000, "a change is counted");
            kr_task_sleep_ms(1);
        }
        CHECK(kr_net_again(ends[0], POLLIN, kr_time_limit(20000), false, seen) == 0, "it does not wait");
        CHECK(kr_net_read(ends[0], &got, 1, 0, &n) == 0 && n == 1, "it is there");
    }
    kr_str_drop(&got);
}

/* The system may report many bytes or visitors only once. Each task takes one and does not
 * come back, so nobody may rely on the others. */
static void share(void) {
    uint16_t port;
    int ends[2];
    pair(&ends[0], &ends[1]);
    kr_spawn(share_late, ends, sizeof(ends));
    CHECK(kr_tasks_wait(60000), "it ends");
    kr_net_close(&ends[0]);
    kr_net_close(&ends[1]);

    int listener = listen_on("127.0.0.1", &port);
    for (int round = 0; round < 60; round++) {
        int a;
        int b;
        pair(&a, &b);
        atomic_store(&shared_out, 0);
        for (int i = 0; i < SHARE; i++) {
            kr_spawn(share_read, &a, sizeof(a));
            if (round % 3 == 0 && i == SHARE / 2) kr_time_sleep_ms(1);
        }
        if (round % 3 == 1) kr_time_sleep_ms(1);
        CHECK(kr_net_write(b, lit("abcdefghijkl"), 1000) == 0, "all at once");
        CHECK(kr_tasks_wait(20000) && atomic_load(&shared_out) == SHARE, "nobody is forgotten");

        int visitors[SHARE];
        for (int i = 0; i < SHARE; i++) {
            if (i % 2 == 0) kr_spawn(share_accept, &listener, sizeof(listener));
            CHECK(kr_net_connect(lit("127.0.0.1"), port, 10000, &visitors[i]) == 0, "connect");
        }
        for (int i = 1; i < SHARE; i += 2) kr_spawn(share_accept, &listener, sizeof(listener));
        CHECK(kr_tasks_wait(20000) && atomic_load(&shared_out) == 2 * SHARE, "no visitor either");

        /* The next round gets these numbers again. */
        for (int i = 0; i < SHARE; i++) kr_sys_close(&visitors[i]);
        kr_sys_close(&a);
        kr_sys_close(&b);
    }
    kr_net_close(&listener);
}

/* ---- handles ---- */

#define HANDLES 8
#define HANDLE_TEXTS 4
#define HANDLE_TEXT ((size_t)3000)

typedef struct Handle {
    int fd;
    int number;
} Handle;

static atomic_int handles_failed;

static void handle_writes(void* args) {
    Handle h;
    memcpy(&h, args, sizeof(h));
    uint8_t text[HANDLE_TEXT];
    memset(text, 'a' + h.number, sizeof(text));
    for (int i = 0; i < HANDLE_TEXTS; i++) {
        CHECK(kr_net_write(h.fd, (KrStrView){text, sizeof(text)}, 20000) == 0, "write");
        if (h.number % 2 == 0) kr_task_yield();
    }
    if (h.number % 2 != 0) kr_net_reads_again(h.fd);
    if (h.number % 3 == 0) kr_net_finish(&h.fd, 0);
    else kr_net_close(&h.fd);
    CHECK(h.fd == -1, "it has given back its handle");
}

/* Who only writes doesn't count. */
static void handles_readers(void) {
    int a;
    int b;
    pair(&a, &b);
    CHECK(kr_net_readers(a) == 1, "a connection with one handle");
    int second = kr_net_share(a);
    CHECK(kr_net_readers(a) == 2, "both can read");
    int writer = kr_net_reads_no_more(kr_net_share(second));
    int other = kr_net_reads_no_more(kr_net_share(writer));
    CHECK(kr_net_readers(a) == 2, "writers don't count");
    kr_net_close(&second);
    CHECK(kr_net_readers(a) == 1, "only the first one is left");
    kr_net_reads_again(writer);
    kr_net_finish(&writer, 0);
    CHECK(kr_net_readers(a) == 1, "a writer goes");
    kr_net_close(&a);
    CHECK(kr_net_readers(other) == 0, "nobody can read");
    CHECK(kr_net_write(other, lit("x"), 1000) == 0, "it can still write");
    CHECK(kr_net_wait(b, 20000) == 0, "it arrives");
    expect(b, "x");
    kr_net_reads_again(other);
    kr_net_close(&other);
    CHECK(kr_net_wait(b, 20000) == 0, "the end arrives");
    expect(b, "");
    CHECK(kr_net_reads_no_more(other) == -1, "a closed one");
    kr_net_reads_again(other);
    kr_net_close(&b);
}

/* Many write, each with a handle of its own, while one waits to read. The last one closes the connection, and the next
 * round gets its number. */
static void handles_storm(void) {
    for (int round = 0; round < 100; round++) {
        int a;
        int b;
        atomic_int s;
        pair(&a, &b);
        CHECK(kr_net_shared(a) == NULL, "a new connection has one handle");
        int number = a;
        int reader = kr_net_share(a);
        park_it(reader, -1, &s);
        for (int i = 0; i < HANDLES; i++) {
            Handle h = {kr_net_share(a), i};
            if (i % 2 != 0) kr_net_reads_no_more(h.fd);
            kr_spawn(handle_writes, &h, sizeof(h));
        }
        kr_net_close(&a);
        KrStr got = {NULL, 0, 0};
        size_t n;
        while (got.len < HANDLES * HANDLE_TEXTS * HANDLE_TEXT) {
            CHECK(kr_net_read(b, &got, 65536, 20000, &n) == 0 && n > 0, "all of it arrives");
            CHECK(kr_net_readers(reader) >= 1, "never fewer than there are");
        }
        for (size_t i = 0; i < got.len; i++) {
            CHECK(got.ptr[i] == got.ptr[i - i % HANDLE_TEXT], "nobody writes into the text of another");
        }
        kr_str_drop(&got);
        CHECK(atomic_load(&s) == 0, "the reader still waits");
        CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
        starts_with(&s, 0);
        others_end();
        CHECK(kr_net_readers(reader) == 1, "only this one is left");
        expect(reader, "x");
        CHECK(kr_net_wait(b, 0) == ETIMEDOUT, "it is still open");
        kr_net_close(&reader);
        CHECK(kr_net_wait(b, 20000) == 0, "it is closed");
        expect(b, "");
        CHECK(kr_net_shared(number) == NULL, "nothing is left of the handles");
        kr_net_close(&b);
    }
}

static void handle_waits(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n = 1;
    CHECK(kr_net_wait(fd, 60000) == 0, "it wakes up");
    /* After `kr_net_end`, a busy Mac sometimes says that the other side has reset the connection. */
    int err = kr_net_read(fd, &got, 10, 0, &n);
    CHECK((err == 0 && n == 0) || err == ECONNRESET, "that is the end");
    kr_net_close(&fd);
}

static void handle_is_stuck(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    CHECK(kr_net_write(fd, (KrStrView){room_text, ROOM_TEXT}, 60000) != 0, "nobody has read all of it");
    size_t sent;
    CHECK(kr_net_write_some(fd, lit("x"), (KrStrView){NULL, 0}, &sent) != 0 && sent == 0, "nothing can follow");
    atomic_fetch_add(&handles_failed, 1);
    kr_net_close(&fd);
}

/* It ends for everybody, in every way in which one can wait. */
static void handles_end(void) {
    for (int round = 0; round < 40; round++) {
        int a;
        int b;
        atomic_int reads;
        atomic_int writes;
        small_pair(&a, &b, 4096);
        size_t sent = 1;
        while (sent > 0) {
            CHECK(kr_net_write_some(a, (KrStrView){room_text, ROOM_TEXT}, (KrStrView){NULL, 0}, &sent) == 0, "fill");
        }
        atomic_store(&handles_failed, 0);
        int reader = kr_net_share(a);
        int writer = kr_net_share(a);
        park_it(reader, -1, &reads);
        park_to_write(writer, -1, &writes);
        for (int i = 0; i < 3; i++) {
            int waiter = kr_net_share(a);
            int stuck = kr_net_share(a);
            kr_spawn(handle_waits, &waiter, sizeof(waiter));
            kr_spawn(handle_is_stuck, &stuck, sizeof(stuck));
        }
        if (round % 2 == 0) kr_task_sleep_ms(round % 4 == 0 ? 1 : 5);
        kr_net_end(a);
        kr_net_close(&a);
        starts_with(&reads, 0);
        while (atomic_load(&writes) == 0) kr_task_sleep_ms(1);
        CHECK(atomic_load(&writes) == 1000, "that is no limit and no closed file");
        others_end();
        CHECK(atomic_load(&handles_failed) == 3, "nobody can write");
        kr_net_close(&reader);
        kr_net_close(&writer);
        kr_net_close(&b);
    }
}

static void handle_ends(void* args) {
    Handle h;
    memcpy(&h, args, sizeof(h));
    if (h.number % 3 == 0) CHECK(kr_net_write(h.fd, lit("x"), 1000) == 0, "write");
    if (h.number % 3 == 1) kr_net_end(h.fd);
    kr_net_close(&h.fd);
}

/* With a limit of 0 it starts at once, exactly once, also if something happens at the same moment. */
static void handles_late(void) {
    int a;
    int b;
    atomic_int s;
    pair(&a, &b);
    CHECK(kr_net_write(b, lit("one"), 1000) == 0 && kr_net_wait(a, 10000) == 0, "it has arrived");
    park_it(a, 0, &s);
    starts_with(&s, 0);
    expect(a, "one");
    park_to_write(a, 0, &s);
    starts_with(&s, 0);
    for (int round = 0; round < 600; round++) {
        int other = kr_net_share(a);
        Handle h = {round % 3 == 0 ? kr_net_share(b) : other, round};
        if (round % 3 == 0) kr_net_close(&other);
        kr_spawn(handle_ends, &h, sizeof(h));
        park_it(a, 0, &s);
        while (atomic_load(&s) == 0) kr_task_sleep_ms(1);
        int why = atomic_load(&s) - 1000;
        CHECK(why == 0 || why == ETIMEDOUT, "the reason");
        CHECK(why == ETIMEDOUT || round % 3 != 2, "nothing was there");
        others_end();
        if (round % 3 != 2) CHECK(kr_net_wait(a, 10000) == 0, "it has arrived now");
        if (round % 3 == 0) expect(a, "x");
        if (round % 3 != 1) continue;
        kr_net_close(&a);
        kr_net_close(&b);
        pair(&a, &b);
    }
    kr_net_close(&a);
    kr_net_close(&b);
}

#define LOOKERS 6

static atomic_int looks_left;

/* Bytes are there all the time, so whoever looks has to see them, also while others look or read. */
static void handle_looks(void* args) {
    Handle h;
    memcpy(&h, args, sizeof(h));
    for (int i = 0; i < 3000; i++) {
        CHECK(kr_poll_peek(h.fd, KR_POLL_IN) == KR_POLL_LOOK, "there is something");
        CHECK(kr_net_wait(h.fd, 0) == 0, "nobody waits for what is there");
        if (i % 64 == 0) kr_task_yield();
    }
    if (h.number > 0) kr_net_close(&h.fd);
    atomic_fetch_sub(&looks_left, 1);
}

/* It never reads all of it, so there is always something. */
static void handle_reads(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    for (int i = 0; i < 10000 && atomic_load(&looks_left) > 0; i++) {
        CHECK(kr_net_read(fd, &got, 1, 0, &n) == 0 && n == 1, "read");
    }
    kr_str_drop(&got);
}

/* Many look at one connection at the same time: with a handle for each, and all with the same one, as with a TcpStream
 * in a `Shared`. */
static void handles_look(void) {
    for (int round = 0; round < 6; round++) {
        int a;
        int b;
        pair(&a, &b);
        uint8_t text[12000] = {0};
        CHECK(kr_net_write(b, (KrStrView){text, sizeof(text)}, 1000) == 0 && kr_net_wait(a, 10000) == 0, "write");
        atomic_store(&looks_left, LOOKERS);
        if (round % 3 == 2) kr_spawn(handle_reads, &a, sizeof(a));
        for (int i = 0; i < LOOKERS; i++) {
            Handle h = round % 2 == 0 ? (Handle){kr_net_share(a), 1} : (Handle){a, 0};
            kr_spawn(handle_looks, &h, sizeof(h));
        }
        others_end();
        kr_net_close(&a);
        kr_net_close(&b);
    }
}

static void handles(void) {
    int closed = -1;
    CHECK(kr_net_share(closed) == -1, "nothing to share");
    kr_net_end(closed);
    handles_readers();
    handles_storm();
    handles_end();
    handles_late();
    handles_look();
}

/* ---- wait ---- */

#define WAITERS 200
#define WAIT_ROUNDS 300
static int wait_a[WAITERS];
static int wait_b[WAITERS];
static atomic_int wait_ended;
static atomic_bool wait_over;

/* A report without anything to read, as if somebody had just read it. */
static void wait_reports(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    while (!atomic_load(&wait_over)) {
        kr_poll_event(fd, KR_POLL_IN, 5, NULL);
        kr_task_sleep_ms(1);
    }
}

static atomic_bool wait_wrote;

static void wait_writes(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    kr_task_sleep_ms(20);
    CHECK(kr_net_write(fd, lit("x"), 1000) == 0, "write");
    atomic_store(&wait_wrote, true);
}

/* From now on the system reports nothing that arrives at `fd`. Nothing may be there yet. */
static void no_reports(int fd) {
    /* It has to have been asked for reports before. On a busy computer, a short wait can end without that. */
    for (bool asked = false; !asked;) {
        CHECK(kr_net_wait(fd, 1) == ETIMEDOUT, "nothing yet");
        KrPollFile* f = kr_poll_known(fd);
        if (f == NULL) continue;
        kr_sys_lock(&f->lock);
        asked = (f->asked & KR_POLL_IN) != 0;
        kr_sys_unlock(&f->lock);
    }
#if defined(__linux__)
    struct epoll_event e = {0, {0}};
    CHECK(epoll_ctl(atomic_load(&kr_poll_all.fd), EPOLL_CTL_DEL, fd, &e) == 0, "no reports");
#else
    struct kevent e;
    EV_SET(&e, fd, EVFILT_READ, EV_DELETE, 0, 0, NULL);
    CHECK(kr_poll_tell(atomic_load(&kr_poll_all.fd), &e, 1) == 0, "no reports");
#endif
}

/* It says that there is something only if that is true, and always if it is. */
static void wait_true(void* args) {
    (void)args;
    int a;
    int b;
    size_t n;
    KrStr got = {NULL, 0, 0};
    pair(&a, &b);
    CHECK(kr_net_wait(a, 0) == ETIMEDOUT && kr_net_wait(a, 20) == ETIMEDOUT, "nothing on a new one");
    wait_once(a);
    for (int i = 0; i < WAIT_ROUNDS; i++) {
        if (i % 3 == 0) kr_poll_event(a, KR_POLL_IN, 5, NULL);
        CHECK(kr_net_wait(a, i % 2) == ETIMEDOUT, "nothing is there");
        CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
        struct pollfd p = {a, POLLIN, 0};
        CHECK(poll(&p, 1, 20000) == 1, "it arrives");
        CHECK(kr_net_wait(a, i % 2) == 0, "it is there, even if nobody has reported it");
        CHECK(kr_net_read(a, &got, 100, 0, &n) == 0 && n == 1, "read");
    }
    atomic_store(&wait_over, false);
    kr_spawn(wait_reports, &a, sizeof(a));
    CHECK(kr_net_wait(a, 100) == ETIMEDOUT, "still nothing is there");
    CHECK(kr_net_write(b, lit("x"), 1000) == 0, "write");
    CHECK(kr_net_wait(a, -1) == 0 && kr_net_read(a, &got, 100, 0, &n) == 0 && n == 1, "now it is");
    atomic_store(&wait_over, true);
    kr_task_sleep_ms(50); /* until the other one does not use `a` any more */

    /* The report comes later than the limit: here it never comes. */
    no_reports(a);
    int64_t limit = 200;
    for (int err = ETIMEDOUT; err != 0; limit *= 2) {
        char c;
        atomic_store(&wait_wrote, false);
        kr_spawn(wait_writes, &b, sizeof(b));
        err = kr_net_wait(a, limit);
        while (!atomic_load(&wait_wrote)) kr_task_sleep_ms(1);
        /* On a busy computer the other task can be too late, or this one stands still between its last look and the
         * clock. Then this tries again with more time. */
        CHECK(err == 0 || (err == ETIMEDOUT && limit < 10000), "it looks once more at the end");
        struct pollfd p = {a, POLLIN, 0};
        CHECK(poll(&p, 1, 20000) == 1 && recv(a, &c, 1, 0) == 1, "read");
    }
    kr_str_drop(&got);
    kr_net_close(&a);
    kr_net_close(&b);
}

/* Also the end, an error, and what is no connection. */
static void wait_others(void* args) {
    (void)args;
    for (int i = 0; i < 40; i++) {
        int a;
        int b;
        pair(&a, &b);
        if (i % 2 == 0) CHECK(kr_net_wait(a, 1) == ETIMEDOUT, "nothing yet");
        if (i % 4 < 2) kr_net_close(&b);
        else cut(&b);
        CHECK(kr_net_wait(a, 20000) == 0 && kr_net_wait(a, 0) == 0, "the end counts, every time");
        cut(&a);
    }
    uint16_t port;
    int visitor;
    int listener = listen_on("127.0.0.1", &port);
    CHECK(kr_net_wait(listener, 0) == ETIMEDOUT && kr_net_wait(listener, 20) == ETIMEDOUT, "nobody");
    CHECK(kr_net_connect(lit("127.0.0.1"), port, 20000, &visitor) == 0, "connect");
    CHECK(kr_net_wait(listener, 20000) == 0, "a visitor");
    kr_net_close(&visitor);
    kr_net_close(&listener);

    int udp;
    KrNetAddress to;
    CHECK(kr_net_udp_bind(lit("127.0.0.1"), 0, &udp) == 0 && kr_net_own_address(udp, &to) == 0, "udp");
    CHECK(kr_net_wait(udp, 1) == ETIMEDOUT, "no message");
    CHECK(kr_net_udp_send(udp, lit(""), &to, 1000) == 0, "send");
    CHECK(kr_net_wait(udp, 20000) == 0, "an empty message is one too");
    kr_net_close(&udp);
}

static void wait_answers(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    while (kr_net_wait(fd, 60000) == 0 && kr_net_read(fd, &got, 100, 20000, &n) == 0 && n > 0) {
        CHECK(kr_net_write(fd, lit("answer"), 20000) == 0, "answer");
    }
    kr_str_drop(&got);
    kr_net_close(&fd);
}

/* A question to the system for each request would be a good part of the whole answer. */
static void wait_asks(void* args) {
    (void)args;
    int a;
    int b;
    size_t n;
    KrStr got = {NULL, 0, 0};
    pair(&a, &b);
    int before = atomic_load(&polls);
    kr_spawn(wait_answers, &a, sizeof(a));
    for (int i = 0; i < WAIT_ROUNDS; i++) {
        CHECK(kr_net_write(b, lit("question"), 20000) == 0, "ask");
        CHECK(kr_net_read(b, &got, 100, 20000, &n) == 0 && n == 6, "the answer");
    }
    int asked = atomic_load(&polls) - before;
#if defined(__linux__)
    const int most = WAIT_ROUNDS + WAIT_ROUNDS / 10; /* there, `poll` is what looks at the end */
#else
    const int most = WAIT_ROUNDS / 10;
#endif
    if (asked > most) fprintf(stderr, "%d questions for %d requests\n", asked, WAIT_ROUNDS);
    CHECK(asked <= most, "it only asks if it has to");
    kr_str_drop(&got);
    kr_net_close(&b);
}

static atomic_bool wait_stop;

static void wait_for_stop(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    struct pollfd p = {fd, POLLIN, 0};
    unsigned long long seen = kr_poll_state(fd);
    int won = kr_poll_park(&p, 1, &seen, kr_time_limit(60000), &wait_stop);
    CHECK(won == KR_POLL_STOPPED || won == KR_POLL_LOOK, "it hears that it should stop");
    atomic_fetch_add(&wait_ended, 1);
}

static void wait_until_stopped(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    CHECK(kr_net_wait(fd, fd % 2 == 0 ? -1 : 60000) == KR_ERR_STOPPED, "it stops");
    atomic_fetch_add(&wait_ended, 1);
}

static void wait_for_request(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    CHECK(kr_net_wait(fd, 0) == 0, "a request that is here comes first");
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(fd, &got, 100, 0, &n) == 0 && n == 4, "read");
    CHECK(kr_net_wait(fd, -1) == KR_ERR_STOPPED, "and then it stops");
    kr_str_drop(&got);
    atomic_fetch_add(&wait_ended, 1);
}

/* ---- late ---- */

#define LATE_MS 100

static struct {
    int fd;    /* where it comes */
    int from;  /* who sends it */
    int port;  /* not 0 if `fd` waits for visitors. Then `from` is the next one. */
    int64_t limit;        /* maybe a bit before the real one, never after it */
    _Atomic int64_t came; /* when, or 0 */
} late;

/* This also runs in the middle of net.h, so nothing here may use the runtime. */
static void late_comes(void) {
    if (late.port != 0) {
        struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons((uint16_t)late.port)};
        to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        late.from = socket(AF_INET, SOCK_STREAM, 0);
        CHECK(late.from >= 0 && connect(late.from, (struct sockaddr*)&to, sizeof(to)) == 0, "connect");
    } else {
        CHECK(send(late.from, "x", 1, 0) == 1, "send");
    }
    atomic_store(&late.came, is_there_by(late.fd, late.limit));
}

/* The thread stops until the limit is over, and just before that it comes. */
static void late_stops(void) {
    late_comes();
    while (kr_time_timer_ns() < late.limit + 50000000) usleep(5000);
}

static void late_sends(void* args) {
    (void)args;
    kr_task_sleep_ms(20);
    late_comes();
}

static int late_wait(int fd) { return kr_net_wait(fd, LATE_MS); }

static int late_read(int fd) {
    KrStr got = {NULL, 0, 0};
    size_t n;
    int err = kr_net_read(fd, &got, 100, LATE_MS, &n);
    CHECK(err != 0 || n == 1, "one byte");
    kr_str_drop(&got);
    return err;
}

static int late_accept(int fd) {
    int visitor;
    KrNetAddress from;
    int err = kr_net_accept(fd, LATE_MS, &visitor, &from);
    if (err == 0) kr_net_close(&visitor);
    return err;
}

static int late_message(int fd) {
    KrStr got;
    KrNetAddress from;
    int err = kr_net_udp_recv_from(fd, 100, LATE_MS, false, &got, &from);
    if (err == 0) kr_str_drop(&got);
    return err;
}

static int late_park(int fd) {
    atomic_int started;
    park_it(fd, LATE_MS, &started);
    while (atomic_load(&started) == 0) kr_task_sleep_ms(1);
    return atomic_load(&started) - 1000;
}

/* With `stops`, it comes right after a look that has found nothing. Without, it comes while somebody waits, and the
 * system doesn't report it. */
static void late_try(int (*asks)(int fd), bool stops) {
    for (int err = ETIMEDOUT; err != 0;) {
        atomic_store(&late.came, 0);
        late.limit = kr_time_timer_ns() + (int64_t)LATE_MS * 1000000;
        kr_poll_event(late.fd, KR_POLL_IN, 5, NULL); /* so that it looks before it waits */
        if (stops) {
            look_then = late_stops;
            atomic_store(&look_at, late.fd);
        } else {
            kr_spawn(late_sends, NULL, 0);
        }
        err = asks(late.fd);
        CHECK(!stops || atomic_load(&late.came) != 0, "it looks");
        while (atomic_load(&late.came) == 0) kr_task_sleep_ms(1);
        /* On a busy computer it can really come too late. Then this tries again. */
        CHECK(err == 0 || (err == ETIMEDOUT && atomic_load(&late.came) > late.limit), "it was in time");
        /* What nobody has taken. */
        struct pollfd p = {late.fd, POLLIN, 0};
        char c;
        if (poll(&p, 1, err == 0 ? 0 : 20000) == 1) {
            if (late.port != 0) close(accept(late.fd, NULL, NULL));
            else CHECK(recv(late.fd, &c, 1, 0) == 1, "read");
        }
        if (late.port != 0) close(late.from);
    }
}

static void late_all(int (*const* asks)(int fd), size_t len, bool stops) {
    CHECK(kr_net_wait(late.fd, 1) == ETIMEDOUT, "nothing yet");
    if (!stops) no_reports(late.fd);
    for (size_t i = 0; i < len; i++) late_try(asks[i], stops);
    kr_net_close(&late.fd);
}

static void late_in_task(void* args) {
    (void)args;
    int (*const of_bytes[])(int) = {late_wait, late_read, late_park};
    int (*const of_visitors[])(int) = {late_wait, late_accept};
    int (*const of_messages[])(int) = {late_wait, late_message};
    for (int stops = 0; stops < 2; stops++) {
        late.port = 0;
        pair(&late.fd, &late.from);
        late_all(of_bytes, 3, stops == 1);
        kr_net_close(&late.from);

        KrNetAddress own;
        CHECK(kr_net_udp_bind(lit("127.0.0.1"), 0, &late.fd) == 0 && kr_net_own_address(late.fd, &own) == 0, "udp");
        struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(own.port)};
        to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        late.from = socket(AF_INET, SOCK_DGRAM, 0);
        CHECK(late.from >= 0 && connect(late.from, (struct sockaddr*)&to, sizeof(to)) == 0, "udp");
        late_all(of_messages, 2, stops == 1);
        close(late.from);

        uint16_t port;
        late.fd = listen_on("127.0.0.1", &port);
        late.port = port;
        late_all(of_visitors, 2, stops == 1);
    }
}

static void local_pair(int* a, int* b) {
    CHECK(gap_ends(a, b), "socketpair");
    CHECK(kr_net_prepare(*a, AF_UNIX) == 0 && kr_net_prepare(*b, AF_UNIX) == 0, "prepare");
}

/* Room that came before the limit counts, for one part and for everything. */
static void gap_in_task(void* args) {
    (void)args;
    static const uint8_t data[1000];
    for (int how = 0; how < 6;) {
        int fd;
        gap.reads = how < 4;
        if (how < 2) pair(&fd, &gap.from);
        else local_pair(&fd, &gap.from);
        gap_closes(fd);
        size_t part = how % 2 == 1 ? 65536 : SIZE_MAX;
        gap_starts(fd, LATE_MS);
        errno = kr_net_write_parts(fd, (KrStrView){data, sizeof(data)}, (KrStrView){NULL, 0}, part, LATE_MS);
        bool again;
        CHECK(gap_ended(errno, &again), "there was room in time");
        if (!again) how++;
        kr_net_close(&fd);
        kr_net_close(&gap.from);
    }
}

/* What has come before the limit counts, also if the system reports it later, or if the thread had to stop for a while
 * and only then looks at the clock. A busy server would send visitors away who were in time. */
static void lates(void) {
    kr_spawn(late_in_task, NULL, 0);
    CHECK(kr_tasks_wait(120000), "it ends");
    kr_spawn(gap_in_task, NULL, 0);
    CHECK(kr_tasks_wait(120000), "it ends");
}

/* With a limit of 0, the first look begins after the limit. So it is the last one too. This also counts for every
 * connection that a program closes. */
static void now_in_task(void* args) {
    (void)args;
    int a, b, own, visitor;
    uint16_t port;
    size_t n;
    KrStr got = {NULL, 0, 0};
    KrNetAddress from;
    for (int waited = 0; waited < 2; waited++) {
        pair(&a, &b);
        CHECK(kr_net_udp_bind(lit("127.0.0.1"), 0, &own) == 0, "udp");
        int listener = listen_on("127.0.0.1", &port);
        if (waited) CHECK(kr_net_wait(a, 1) == ETIMEDOUT && kr_net_wait(listener, 1) == ETIMEDOUT, "nothing yet");
        for (int again = 0; again < 2; again++) {
            now_starts();
            CHECK(kr_net_read(a, &got, 100, 0, &n) == ETIMEDOUT, "nothing to read");
            now_ends("read", 1);
            now_starts();
            CHECK(kr_net_accept(listener, 0, &visitor, &from) == ETIMEDOUT, "no visitor");
            now_ends("accept", 1);
            now_starts();
            CHECK(kr_net_udp_recv_from(own, 100, 0, false, &got, &from) == ETIMEDOUT, "no message");
            now_ends("udp", 1);
        }
        kr_net_close(&a);
        kr_net_close(&b);
        local_pair(&a, &b);
        gap_closes(b);
        now_starts();
        CHECK(kr_net_write(b, lit("x"), 0) == ETIMEDOUT, "no room");
        now_ends("write", 1);
        kr_net_close(&a);
        kr_net_close(&b);
        pair(&a, &b);
        now_starts();
        kr_net_finish(&a, 0);
        now_ends("close", 1);
        kr_net_close(&b);
        kr_net_close(&own);
        kr_net_close(&listener);
    }
}

static void asks_now(void) {
    kr_spawn(now_in_task, NULL, 0);
    CHECK(kr_tasks_wait(20000), "it ends");
}

static void waiting(void) {
    kr_spawn(wait_true, NULL, 0);
    kr_spawn(wait_others, NULL, 0);
    CHECK(kr_tasks_wait(180000), "it ends");
    kr_spawn(wait_asks, NULL, 0);
    CHECK(kr_tasks_wait(180000), "it ends");

    /* Some start to wait in the same moment. */
    for (int i = 0; i < WAITERS; i++) pair(&wait_a[i], &wait_b[i]);
    for (int round = 0; round < WAIT_ROUNDS; round++) {
        atomic_store(&wait_stop, false);
        atomic_store(&wait_ended, 0);
        for (int i = 0; i < 20; i++) kr_spawn(wait_for_stop, &wait_a[i], sizeof(int));
        if (round % 4 == 0) kr_time_sleep_ms(1);
        atomic_store(&wait_stop, true);
        kr_poll_stop_all();
        CHECK(kr_tasks_wait(20000) && atomic_load(&wait_ended) == 20, "nobody is forgotten");
    }

    atomic_store(&wait_ended, 0);
    for (int i = 0; i < WAITERS / 2; i++) kr_spawn(wait_until_stopped, &wait_a[i], sizeof(int));
    for (int i = 0; i < WAITERS / 2; i++) {
        int64_t start = kr_time_timer_ns();
        while (waiting_for(wait_a[i]) == 0) {
            CHECK(ms_since(start) < 20000, "it waits");
            kr_time_sleep_ms(1);
        }
    }
    CHECK(waiting_for(kr_stop_pipe[0]) == 1, "only one waits for the pipe");
    CHECK(atomic_load(&wait_ended) == 0, "not yet");
    CHECK(kr_net_stop() == 0, "stop");
    for (int i = WAITERS / 2; i < WAITERS; i++) {
        if (i % 2 == 0) {
            kr_spawn(wait_until_stopped, &wait_a[i], sizeof(int));
            continue;
        }
        CHECK(kr_net_write(wait_b[i], lit("last"), 1000) == 0, "write");
        struct pollfd p = {wait_a[i], POLLIN, 0};
        CHECK(poll(&p, 1, 20000) == 1, "it arrives");
        kr_spawn(wait_for_request, &wait_a[i], sizeof(int));
    }
    CHECK(kr_tasks_wait(20000) && atomic_load(&wait_ended) == WAITERS, "everybody stops");
    for (int i = 0; i < WAITERS; i++) {
        cut(&wait_a[i]);
        cut(&wait_b[i]);
    }
}

#define BUSY 40
static atomic_int busy_got;
static atomic_bool busy_over;

/* Keeps its thread, like a task that computes for a long time. */
static void busy_task(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got = {NULL, 0, 0};
    size_t n;
    CHECK(kr_net_read(fd, &got, 10, -1, &n) == 0 && n == 1, "one byte");
    atomic_fetch_add(&busy_got, 1);
    while (!atomic_load(&busy_over)) kr_time_sleep_ms(1);
    kr_str_drop(&got);
    kr_net_close(&fd);
}

/* Whoever has just waited for connections is always the next one to keep its thread. So
 * another thread has to go on with that, until there are no more, and then the watcher. */
/* The end arrives together with the last bytes, or just after them, or before anybody
 * reads. The reader must always see it. */
#define ENDS 30
#define ENDS_ROUNDS 20
static atomic_int ends_seen;

static void ends_read(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr all = {NULL, 0, 0};
    size_t n = 1;
    while (n > 0) CHECK(kr_net_read(fd, &all, 100, 20000, &n) == 0, "the end");
    CHECK(kr_text_ends_with(view(&all), lit("last")) && all.len % 4 == 0, "all of it");
    kr_str_drop(&all);
    kr_net_close(&fd);
    atomic_fetch_add(&ends_seen, 1);
}

/* Without any time to wait, a task still gets what is there. */
static void ends_no_time(void* args) {
    (void)args;
    int a;
    int b;
    pair(&a, &b);
    for (int i = 0; i < 300; i++) {
        KrStr got = {NULL, 0, 0};
        size_t n;
        CHECK(kr_net_read(a, &got, 100, 0, &n) == ETIMEDOUT, "nothing is there");
        CHECK(kr_net_write(b, lit("one"), 1000) == 0, "write");
        CHECK(kr_net_read(a, &got, 100, 20000, &n) == 0 && n == 3, "read");
        CHECK(kr_net_write(b, lit("three"), 1000) == 0, "write");
        struct pollfd p = {a, POLLIN, 0};
        CHECK(poll(&p, 1, 20000) == 1, "it arrives");
        CHECK(kr_net_read(a, &got, 100, 0, &n) == 0 && n == 5, "what is there");
        kr_str_drop(&got);
    }
    kr_net_close(&a);
    kr_net_close(&b);
}

/* One question after the other on the same connection. After each one, the task has to know
 * that there is nothing more, and the system has to report each question only once.
 * Otherwise every answer needs more calls of the system than it should. */
static void ends_knows(void* args) {
    (void)args;
    enum { ROUNDS = 200 };
    int a;
    int b;
    pair(&a, &b);
    KrStr got = {NULL, 0, 0};
    size_t n;
    int knows = 0;
    wait_once(a);
    unsigned long long before = kr_poll_state(a) / KR_POLL_CHANGE;
    for (int i = 0; i < ROUNDS; i++) {
        CHECK(kr_net_write(b, lit("question"), 1000) == 0, "write");
        CHECK(kr_net_read(a, &got, 100, 20000, &n) == 0 && n == 8, "read");
        knows += kr_poll_is_empty(kr_poll_state(a));
    }
    unsigned long long changes = kr_poll_state(a) / KR_POLL_CHANGE - before;
    if (knows < ROUNDS * 9 / 10 || changes > ROUNDS * 11 / 10) {
        fprintf(stderr, "of %d times it knew %d, and there were %llu changes\n", ROUNDS, knows, changes);
        CHECK(false, "it knows that there is nothing more");
    }
    kr_str_drop(&got);
    kr_net_close(&a);
    kr_net_close(&b);
}

/* Reading stops at an urgent byte, although there is more after it. */
static void ends_urgent(void* args) {
    (void)args;
    for (int i = 0; i < 100; i++) {
        int a;
        int b;
        pair(&a, &b);
        KrStr got = {NULL, 0, 0};
        size_t n;
        wait_once(a);
        CHECK(kr_net_write(b, lit("one"), 1000) == 0, "write");
        CHECK(send(b, "!", 1, MSG_OOB) == 1, "an urgent byte");
        CHECK(kr_net_write(b, lit("three"), 1000) == 0, "write");
        if (i % 2 == 0) kr_task_sleep_ms(1);
        while (got.len < 8) CHECK(kr_net_read(a, &got, 100, -1, &n) == 0 && n > 0, "read on");
        CHECK(kr_strview_eq(view(&got), lit("onethree")), "all but the urgent byte");
        /* The same once more, and twice in a row. */
        got.len = 0;
        CHECK(kr_net_write(b, lit("a"), 1000) == 0 && send(b, "!", 1, MSG_OOB) == 1, "write");
        CHECK(kr_net_write(b, lit("b"), 1000) == 0 && send(b, "!", 1, MSG_OOB) == 1, "write");
        CHECK(kr_net_write(b, lit("last"), 1000) == 0, "write");
        if (i % 3 == 0) kr_task_sleep_ms(1);
        while (!kr_text_ends_with(view(&got), lit("last"))) {
            CHECK(kr_net_read(a, &got, 100, -1, &n) == 0 && n > 0, "read on");
        }
        kr_str_drop(&got);
        kr_net_close(&a);
        kr_net_close(&b);
    }
}

static void ends(void) {
    kr_spawn(ends_knows, NULL, 0);
    CHECK(kr_tasks_wait(60000), "it ends");
    kr_spawn(ends_urgent, NULL, 0);
    CHECK(kr_tasks_wait(60000), "it ends");
    for (int round = 0; round < ENDS_ROUNDS; round++) {
        int fds[ENDS][2];
        for (int i = 0; i < ENDS; i++) {
            pair(&fds[i][0], &fds[i][1]);
            kr_spawn(ends_read, &fds[i][0], sizeof(int));
            for (int k = 0; k < i % 4; k++) {
                CHECK(kr_net_write(fds[i][1], lit("more"), 1000) == 0, "write");
                if (round % 4 == 1) kr_time_sleep_ms(1);
            }
        }
        if (round % 2 == 0) kr_time_sleep_ms(1);
        for (int i = 0; i < ENDS; i++) {
            int hold = 1; /* the system sends the last bytes and the end in one packet */
#if defined(__linux__)
            int option = TCP_CORK;
#else
            int option = TCP_NOPUSH;
#endif
            if (i % 3 != 0) setsockopt(fds[i][1], IPPROTO_TCP, option, &hold, sizeof(hold));
            CHECK(kr_net_write(fds[i][1], lit("last"), 1000) == 0, "write");
            if (i % 3 == 2) CHECK(shutdown(fds[i][1], SHUT_WR) == 0, "shutdown");
            else kr_net_close(&fds[i][1]);
        }
        CHECK(kr_tasks_wait(30000), "every reader sees the end");
        for (int i = 2; i < ENDS; i += 3) kr_net_close(&fds[i][1]);
    }
    CHECK(atomic_load(&ends_seen) == ENDS_ROUNDS * ENDS, "all of them");
    kr_spawn(ends_no_time, NULL, 0);
    CHECK(kr_tasks_wait(60000), "it ends");
}

static void busy(void) {
    static int ends[BUSY];
    atomic_store(&busy_got, 0);
    atomic_store(&busy_over, false);
    for (int i = 0; i < BUSY; i++) {
        int a;
        pair(&a, &ends[i]);
        kr_spawn(busy_task, &a, sizeof(a));
    }
    kr_time_sleep_ms(50); /* now all of them wait */
    for (int i = 0; i < BUSY; i++) {
        CHECK(kr_net_write(ends[i], lit("x"), 1000) == 0, "one byte");
        int64_t start = kr_time_timer_ns();
        while (atomic_load(&busy_got) <= i) {
            CHECK(ms_since(start) < 20000, "somebody still looks at the connections");
            kr_time_sleep_ms(1);
        }
    }
    atomic_store(&busy_over, true);
    CHECK(kr_tasks_wait(20000), "all end");
    for (int i = 0; i < BUSY; i++) kr_net_close(&ends[i]);
}

static atomic_int found_ended;

static void finds_slow(void* args) {
    int64_t ms;
    memcpy(&ms, args, sizeof(ms));
    struct addrinfo* found = NULL;
    int err = kr_net_find(lit("slow.test"), kr_time_limit(ms), &found);
    CHECK(ms == 50 ? err == ETIMEDOUT && found == NULL : err == 0 && found != NULL, "search");
    if (found != NULL) freeaddrinfo(found);
    atomic_fetch_add(&found_ended, 1);
}

static void finding_many(void) {
    int64_t forever = -1;
    int64_t short_time = 50;
    for (int i = 0; i < 300; i++) kr_spawn(finds_slow, &forever, sizeof(forever));
    for (int i = 0; i < 100; i++) kr_spawn(finds_slow, &short_time, sizeof(short_time));
    while (atomic_load(&found_ended) < 100) kr_time_sleep_ms(1);
    /* Each of these can also be one that has just seen that there is no room. */
    kr_sys_lock(&kr_tasks.lock);
    size_t threads = kr_tasks.threads;
    kr_sys_unlock(&kr_tasks.lock);
    CHECK(atomic_load(&kr_lookups) <= KR_LOOKUPS_MOST + (int)threads, "not a thread for each");
    CHECK(atomic_load(&found_ended) == 100, "the others still wait");
    atomic_store(&lookup_may_end, true);
    CHECK(kr_tasks_wait(60000) && atomic_load(&found_ended) == 400, "all of them end");
    while (atomic_load(&kr_lookups) > 0) kr_time_sleep_ms(1);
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

/* ---- udp ---- */

static int udp_on(const char* host, KrNetAddress* own) {
    int fd;
    CHECK(kr_net_udp_bind(lit(host), 0, &fd) == 0, "bind");
    CHECK(kr_net_own_address(fd, own) == 0 && own->port != 0, "own address");
    CHECK((fcntl(fd, F_GETFD) & FD_CLOEXEC) != 0, "other programs would get this");
    CHECK((fcntl(fd, F_GETFL) & O_NONBLOCK) != 0, "this could wait without a limit");
    return fd;
}

/* The next message from this port. Another program could send something here too. */
static int udp_next(int fd, uint16_t port, size_t most, KrStr* out, KrNetAddress* from) {
    for (;;) {
        int err = kr_net_udp_recv_from(fd, most, 20000, false, out, from);
        if (err == ETIMEDOUT || from->port == port) return err;
        kr_str_drop(out);
    }
}

static void udp_expect(int fd, uint16_t port, KrStrView wanted, KrNetAddress* from) {
    KrStr got;
    CHECK(udp_next(fd, port, SIZE_MAX, &got, from) == 0, "receive");
    CHECK(kr_strview_eq(view(&got), wanted), "the same message");
    kr_str_drop(&got);
}

/* From a socket on `a` to one on `b`, and the answer. */
static void udp_visit(const char* a, const char* b, const char* host, const char* wanted) {
    KrNetAddress a_own;
    KrNetAddress b_own;
    KrNetAddress from;
    int x = udp_on(a, &a_own);
    int y = udp_on(b, &b_own);
    CHECK(kr_net_udp_send_to(x, lit("question"), lit(host), b_own.port, 10000) == 0, "send");
    udp_expect(y, a_own.port, lit("question"), &from);
    KrStr ip = kr_net_ip_text(from);
    CHECK(kr_strview_eq(view(&ip), lit(wanted)), "the sender's address");
    CHECK(kr_net_udp_send(y, lit("answer"), &from, 10000) == 0, "answer");
    udp_expect(x, b_own.port, lit("answer"), &from);
    kr_str_drop(&ip);
    kr_net_close(&x);
    kr_net_close(&y);
}

static void udp_sizes(void) {
    KrNetAddress a_own;
    KrNetAddress b_own;
    KrNetAddress from;
    KrStr got;
    int a = udp_on("127.0.0.1", &a_own);
    int b = udp_on("127.0.0.1", &b_own);
    KrStr all = {NULL, 0, 0};
    for (size_t i = 0; i < KR_NET_UDP_MOST + 1u; i++) {
        uint8_t byte = (uint8_t)(i * 7u);
        kr_text_add(&all, (KrStrView){&byte, 1});
    }
    const size_t sizes[] = {0, 1, 1200, 9216, 9217, 16384, 16385, KR_NET_UDP_MOST};
    for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++) {
        KrStrView v = {all.ptr, sizes[i]};
        CHECK(kr_net_udp_send(a, v, &b_own, 10000) == 0, "send");
        udp_expect(b, a_own.port, v, &from);
    }
    CHECK(kr_net_udp_send(a, view(&all), &b_own, 10000) == EMSGSIZE, "more than one message can have");
    CHECK(kr_err_kind(EMSGSIZE) == KR_KIND_TOO_LARGE, "kind");

    /* A message that is too long for the caller does not harm the next one. */
    const size_t most[] = {0, 5, 16384, 16385};
    for (size_t i = 0; i < sizeof(most) / sizeof(most[0]); i++) {
        CHECK(kr_net_udp_send(a, (KrStrView){all.ptr, most[i] + 1u}, &b_own, 10000) == 0, "too long");
        CHECK(kr_net_udp_send(a, (KrStrView){all.ptr, most[i]}, &b_own, 10000) == 0, "just right");
        CHECK(udp_next(b, a_own.port, most[i], &got, &from) == KR_ERR_TOO_LARGE && got.ptr == NULL, "too long");
        CHECK(udp_next(b, a_own.port, most[i], &got, &from) == 0 && got.len == most[i], "just right");
        kr_str_drop(&got);
    }

    /* Several short messages that are there already. */
    CHECK(kr_net_udp_recv_from(b, 100, 1, false, &got, &from) == ETIMEDOUT, "nothing is there");
    for (int i = 0; i < 20; i++) {
        KrStrView v = {all.ptr, (size_t)i};
        CHECK(kr_net_udp_send(a, v, &b_own, 10000) == 0, "send");
    }
    for (int i = 0; i < 20; i++) {
        KrStrView v = {all.ptr, (size_t)i};
        struct pollfd p = {b, POLLIN, 0};
        CHECK(poll(&p, 1, 20000) == 1, "it arrives");
        CHECK(kr_net_udp_recv_from(b, 100, 0, false, &got, &from) == 0, "without any time to wait");
        CHECK(kr_strview_eq(view(&got), v), "in this order, on one computer");
        kr_str_drop(&got);
    }
    kr_str_drop(&all);
    kr_net_close(&a);
    kr_net_close(&b);
}

static void udp_errors(void) {
    KrNetAddress own;
    KrNetAddress from;
    KrStr got;
    int other;
    int a = udp_on("127.0.0.1", &own);
    CHECK(kr_net_udp_bind(lit("127.0.0.1"), own.port, &other) == EADDRINUSE && other == -1, "in use");
    CHECK(kr_net_udp_bind(lit("192.0.2.1"), 0, &other) == EADDRNOTAVAIL, "not an address of this computer");
    CHECK(kr_net_udp_send_to(a, lit("x"), lit("missing.test"), 9, 10000) == KR_ERR_NO_ADDRESS, "no such name");
    CHECK(kr_net_udp_send_to(a, lit("x"), lit(""), 9, 10000) == KR_ERR_NO_ADDRESS, "no name");
    int64_t start = kr_time_timer_ns();
    CHECK(kr_net_udp_recv_from(a, 100, 60, false, &got, &from) == ETIMEDOUT, "a limit");
    CHECK(ms_since(start) >= 59, "not too early");
    /* Nobody has this port any more, and that is no error, now or later. */
    KrNetAddress gone;
    int b = udp_on("127.0.0.1", &gone);
    kr_net_close(&b);
    for (int i = 0; i < 3; i++) CHECK(kr_net_udp_send(a, lit("x"), &gone, 1000) == 0, "to nobody");
    CHECK(kr_net_udp_recv_from(a, 100, 30, false, &got, &from) == ETIMEDOUT, "still a limit");
    kr_net_close(&a);
    CHECK(kr_net_udp_recv_from(a, 100, 1000, false, &got, &from) == EBADF, "it is closed");
    CHECK(kr_net_udp_send(a, lit("x"), &gone, 1000) == EBADF, "it is closed");
}

#define UDP_CLIENTS 100
#define UDP_QUESTIONS 10
static atomic_int udp_answers;

static void udp_server(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    for (;;) {
        KrStr got;
        KrNetAddress from;
        int err = kr_net_udp_recv_from(fd, 100, -1, true, &got, &from);
        if (err == KR_ERR_STOPPED) return;
        CHECK(err == 0, "receive");
        CHECK(kr_net_udp_send(fd, view(&got), &from, 20000) == 0, "answer");
        kr_str_drop(&got);
    }
}

/* If too many messages wait, the system throws some away. So it asks again. */
static void udp_client(void* args) {
    int id[2];
    memcpy(&id[0], args, sizeof(int));
    KrNetAddress to;
    memcpy(&to, (char*)args + sizeof(int), sizeof(to));
    KrNetAddress own;
    KrNetAddress from;
    int fd = udp_on("127.0.0.1", &own);
    for (id[1] = 0; id[1] < UDP_QUESTIONS; id[1]++) {
        KrStrView question = {(const uint8_t*)id, sizeof(id)};
        for (bool answered = false; !answered;) {
            KrStr got;
            CHECK(kr_net_udp_send(fd, question, &to, 20000) == 0, "ask");
            int err = kr_net_udp_recv_from(fd, 100, 300, false, &got, &from);
            CHECK(err == 0 || err == ETIMEDOUT, "receive");
            answered = err == 0 && kr_strview_eq(view(&got), question);
            kr_str_drop(&got);
        }
        atomic_fetch_add(&udp_answers, 1);
    }
    kr_net_close(&fd);
}

static void udp_waits(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    KrStr got;
    KrNetAddress from;
    CHECK(kr_net_udp_recv_from(fd, 100, 60000, false, &got, &from) == EBADF, "somebody closes it");
    atomic_fetch_add(&udp_answers, 1);
}

static void udp(void) {
    udp_visit("127.0.0.1", "127.0.0.1", "127.0.0.1", "127.0.0.1");
    udp_visit("", "127.0.0.1", "127.0.0.1", "127.0.0.1");
    udp_visit("127.0.0.1", "", "127.0.0.1", "127.0.0.1");
    udp_visit("", "", "127.0.0.1", "127.0.0.1");
    udp_visit("", "localhost", "localhost", "127.0.0.1");
    if (has_ipv6()) {
        udp_visit("::1", "::1", "::1", "::1");
        udp_visit("", "", "::1", "::1");
        /* No other socket can answer for this one. */
        KrNetAddress own;
        int fd = udp_on("::1", &own);
        CHECK(kr_net_udp_send_to(fd, lit("x"), lit("127.0.0.1"), 9, 1000) != 0, "only for IPv6");
        kr_net_close(&fd);
        fd = udp_on("127.0.0.1", &own);
        CHECK(kr_net_udp_send_to(fd, lit("x"), lit("::1"), 9, 1000) != 0, "only for IPv4");
        kr_net_close(&fd);
    }
    udp_sizes();
    udp_errors();

    /* A task gets the answer to its question also after the server was closed here. */
    KrNetAddress own;
    int fd = udp_on("127.0.0.1", &own);
    for (int i = 0; i < 3; i++) kr_spawn(udp_waits, &fd, sizeof(fd));
    size_t waiting = 0;
    while (waiting < 3) {
        kr_task_sleep_ms(1);
        waiting = waiting_for(fd);
    }
    kr_net_close(&fd);
    while (atomic_load(&udp_answers) < 3) kr_task_sleep_ms(1);
    atomic_store(&udp_answers, 0);

    fd = udp_on("127.0.0.1", &own);
    for (int i = 0; i < 4; i++) kr_spawn(udp_server, &fd, sizeof(fd));
    for (int i = 0; i < UDP_CLIENTS; i++) {
        char args[sizeof(int) + sizeof(own)];
        memcpy(args, &i, sizeof(int));
        memcpy(args + sizeof(int), &own, sizeof(own));
        kr_spawn(udp_client, args, sizeof(args));
    }
    int64_t start = kr_time_timer_ns();
    while (atomic_load(&udp_answers) < UDP_CLIENTS * UDP_QUESTIONS) {
        CHECK(ms_since(start) < 60000, "every question gets its answer");
        kr_task_sleep_ms(1);
    }

    /* The servers stop. Somebody who waits for an answer still gets it. */
    KrNetAddress from;
    KrStr got;
    KrNetAddress a_own;
    int a = udp_on("127.0.0.1", &a_own);
    CHECK(kr_net_stop() == 0, "stop");
    CHECK(kr_net_udp_recv_from(a, 100, -1, true, &got, &from) == KR_ERR_STOPPED, "a server stops");
    CHECK(kr_net_udp_recv_from(a, 100, 20, false, &got, &from) == ETIMEDOUT, "others do not");
    CHECK(kr_net_udp_send(a, lit("last"), &a_own, 1000) == 0, "to itself");
    udp_expect(a, a_own.port, lit("last"), &from);
    others_end();
    kr_net_close(&a);
    kr_net_close(&fd);
}

/* ---- unix ---- */

static int unix_on(const char* path) {
    int fd;
    CHECK(kr_net_unix_listen(lit(path), &fd) == 0, "listen");
    return fd;
}

static void unix_errors(void) {
    int fd;
    char path[300];
    memset(path, 'a', sizeof(path));
    path[299] = 0;
    CHECK(kr_net_unix_listen(lit(path), &fd) == ENAMETOOLONG && fd == -1, "a long path");
    CHECK(kr_net_unix_connect(lit(path), 1000, &fd) == ENAMETOOLONG && fd == -1, "a long path");
    CHECK(kr_net_unix_listen(kr_strview_lit("a\0b", 3), &fd) == KR_ERR_ZERO_BYTE, "a zero byte");
    CHECK(kr_net_unix_connect(kr_strview_lit("\0b", 2), 1000, &fd) == KR_ERR_ZERO_BYTE, "a zero byte");
    CHECK(kr_net_unix_listen(lit(""), &fd) == ENOENT, "no path");
    CHECK(kr_net_unix_connect(lit(""), 1000, &fd) == ENOENT, "no path");
    CHECK(kr_net_unix_listen(lit("missing/socket"), &fd) == ENOENT, "no such folder");
    CHECK(kr_net_unix_connect(lit("missing"), 1000, &fd) == ENOENT, "no such file");

    /* The longest path that fits. */
    size_t most = sizeof(((struct sockaddr_un*)NULL)->sun_path) - 1u;
    path[most] = 0;
    int listener = unix_on(path);
    CHECK(kr_net_unix_connect(lit(path), 1000, &fd) == 0, "connect");
    kr_net_close(&fd);
    kr_net_close(&listener);
    CHECK(unlink(path) == 0, "the file is there");

    /* A normal file stays. */
    int file = open("file", O_CREAT | O_WRONLY | O_CLOEXEC, 0600);
    CHECK(file >= 0 && write(file, "data", 4) == 4 && close(file) == 0, "a file");
    CHECK(kr_net_unix_listen(lit("file"), &fd) == EADDRINUSE && fd == -1, "a normal file");
    int64_t start = kr_time_timer_ns();
    int err = kr_net_unix_connect(lit("file"), -1, &fd);
    CHECK(err == ECONNREFUSED || err == ENOTSOCK, "nobody can listen there");
    CHECK(ms_since(start) < 10000, "it does not wait for a server");
    struct stat st;
    CHECK(stat("file", &st) == 0 && st.st_size == 4 && unlink("file") == 0, "it is still there");
}

static void unix_in_use(void) {
    int fd;
    int a;
    int b;
    int listener = unix_on("socket");
    CHECK((fcntl(listener, F_GETFD) & FD_CLOEXEC) != 0, "other programs would get this");
    CHECK((fcntl(listener, F_GETFL) & O_NONBLOCK) != 0, "this could wait without a limit");
    CHECK(kr_net_unix_listen(lit("socket"), &fd) == EADDRINUSE && fd == -1, "in use");
    CHECK(kr_net_unix_listen(lit("./socket"), &fd) == EADDRINUSE, "in use, by another path");
    CHECK(kr_net_unix_accept(listener, 20, &b) == ETIMEDOUT && b == -1, "nobody has come yet");

    /* Too many visitors wait. The server is still there. */
    int waiting[8];
    int came = 0;
    CHECK(listen(listener, 1) == 0, "a shorter queue");
    while (came < 8 && kr_net_unix_connect(lit("socket"), 50, &waiting[came]) == 0) came++;
    CHECK(came > 0 && came < 8, "the queue is full");
    int64_t start = kr_time_timer_ns();
    CHECK(kr_net_unix_connect(lit("socket"), 60, &a) == ETIMEDOUT && a == -1, "it waits");
    CHECK(ms_since(start) >= 59, "until the limit");
    CHECK(kr_net_unix_listen(lit("socket"), &fd) == EADDRINUSE, "still in use");
    for (int i = 0; i < came; i++) {
        CHECK(kr_net_unix_accept(listener, 10000, &b) == 0, "accept");
        kr_net_close(&b);
        kr_net_close(&waiting[i]);
    }
    CHECK(kr_net_unix_connect(lit("socket"), 10000, &a) == 0, "now there is room");
    CHECK(kr_net_unix_accept(listener, 10000, &b) == 0, "accept");
    CHECK((fcntl(b, F_GETFD) & FD_CLOEXEC) != 0 && (fcntl(b, F_GETFL) & O_NONBLOCK) != 0, "options");
    kr_net_close(&a);
    CHECK(kr_net_write(b, lit("x"), 1000) == EPIPE, "nobody is there, and no signal");
    kr_net_close(&b);

    /* The file of a server that has ended. */
    kr_net_close(&listener);
    CHECK(kr_net_unix_connect(lit("socket"), 10000, &a) == ECONNREFUSED, "nobody listens");
    listener = unix_on("socket");
    CHECK(kr_net_unix_connect(lit("socket"), 10000, &a) == 0, "the new server");
    kr_net_close(&a);
    kr_net_close(&listener);
}

/* Several servers start at once, while there is an old file. Only one may get the path, and
 * visitors have to reach that one. */
#define UNIX_STARTS 8
#define UNIX_ROUNDS 20
static atomic_int unix_ready;
static atomic_int unix_round;
static int unix_got[UNIX_STARTS];

static void* unix_start(void* arg) {
    int me = *(int*)arg;
    for (int round = 1; round <= UNIX_ROUNDS; round++) {
        while (atomic_load(&unix_round) < round) sched_yield();
        int err = kr_net_unix_listen(lit("start"), &unix_got[me]);
        CHECK(err == 0 || err == EADDRINUSE, "listen");
        atomic_fetch_add(&unix_ready, 1);
    }
    return NULL;
}

static void unix_starts(void) {
    pthread_t threads[UNIX_STARTS];
    int numbers[UNIX_STARTS];
    int old = unix_on("start");
    kr_net_close(&old);
    for (int i = 0; i < UNIX_STARTS; i++) {
        numbers[i] = i;
        CHECK(pthread_create(&threads[i], NULL, unix_start, &numbers[i]) == 0, "thread");
    }
    for (int round = 1; round <= UNIX_ROUNDS; round++) {
        atomic_store(&unix_ready, 0);
        atomic_store(&unix_round, round);
        while (atomic_load(&unix_ready) < UNIX_STARTS) kr_task_sleep_ms(1);
        int listener = -1;
        for (int i = 0; i < UNIX_STARTS; i++) {
            if (unix_got[i] < 0) continue;
            CHECK(listener == -1, "only one server gets the path");
            listener = unix_got[i];
        }
        int a;
        int b;
        CHECK(listener != -1, "one server gets the path");
        CHECK(kr_net_unix_connect(lit("start"), 10000, &a) == 0, "connect");
        CHECK(kr_net_unix_accept(listener, 10000, &b) == 0, "the visitor comes to that server");
        kr_net_close(&a);
        kr_net_close(&b);
        kr_net_close(&listener);
    }
    for (int i = 0; i < UNIX_STARTS; i++) pthread_join(threads[i], NULL);
}

/* Sends the open file `count` times with these bytes. */
static void unix_send(int to, const char* text, int file, size_t count) {
    enum { MOST = 100 };
    CHECK(count <= MOST, "that fits");
    union {
        struct cmsghdr head;
        char space[CMSG_SPACE(MOST * sizeof(int))];
    } extra;
    memset(&extra, 0, sizeof(extra));
    struct iovec io = {(void*)(uintptr_t)text, strlen(text)};
    struct msghdr m;
    memset(&m, 0, sizeof(m));
    m.msg_iov = &io;
    m.msg_iovlen = 1;
    m.msg_control = &extra;
    m.msg_controllen = CMSG_SPACE(count * sizeof(int));
    struct cmsghdr* c = CMSG_FIRSTHDR(&m);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(count * sizeof(int));
    for (size_t i = 0; i < count; i++) memcpy(CMSG_DATA(c) + i * sizeof(int), &file, sizeof(int));
    CHECK(sendmsg(to, &m, 0) == (ssize_t)strlen(text), "bytes with open files");
}

#if defined(__APPLE__)
static void* finish_it(void* fd) {
    kr_net_finish((int*)fd, 60000);
    return NULL;
}

/* Files without any bytes are not the end, but nobody may be kept busy with them for longer
 * than the limit. */
static void unix_only_files(void) {
    int a;
    int b;
    size_t n;
    KrStr got = {NULL, 0, 0};
    uint8_t* part = kr_xmalloc(KR_NET_MOST + KR_NET_FILES);
    int listener = unix_on("only_files");
    CHECK(kr_net_unix_connect(lit("only_files"), 10000, &a) == 0, "connect");
    CHECK(kr_net_unix_accept(listener, 10000, &b) == 0, "accept");
    unix_send(b, "", listener, 3);
    CHECK(kr_net_read_local(a, part, 10) == -1 && errno == EINTR, "it has to look at the clock");
    unix_send(b, "", listener, 3);
    CHECK(kr_net_read(a, &got, 10, 50, &n) == ETIMEDOUT && got.len == 0, "only files");
    /* This also reads on until the other side is done. */
    pthread_t t;
    unix_send(b, "", listener, 3);
    int left = a;
    CHECK(pthread_create(&t, NULL, finish_it, &left) == 0, "start");
    kr_time_sleep_ms(50);
    CHECK(kr_net_write(b, lit("more"), 1000) == 0, "it closed the connection too early");
    kr_net_close(&b);
    pthread_join(t, NULL);
    kr_net_close(&listener);
    kr_free(part, KR_NET_MOST + KR_NET_FILES);
}
#endif

/* The other side sends open files with its bytes. They are not wanted, but all bytes have
 * to arrive. The end of this program checks that no file is left open. */
static void unix_files(void) {
    int a;
    int b;
    size_t n;
    int listener = unix_on("files");
    for (int i = 0; i < 100; i++) {
        KrStr got = {NULL, 0, 0};
        /* With so much room, nothing would have to go through other memory, if there were no files. */
        if (i % 3 == 0) kr_text_reserve(&got, 2u * KR_NET_MOST);
        CHECK(kr_net_unix_connect(lit("files"), 10000, &a) == 0, "connect");
        CHECK(kr_net_unix_accept(listener, 10000, &b) == 0, "accept");
        CHECK(kr_net_read(a, &got, 100, 1, &n) == ETIMEDOUT, "nothing is there");
        unix_send(b, "one", listener, i % 2 == 0 ? 1 : 100);
#if defined(__APPLE__)
        /* A Mac sends files without any bytes too, and the reader gets them together. */
        if (i % 4 == 1) unix_send(b, "", listener, 100);
#endif
        unix_send(b, "two", listener, i % 2 == 0 ? 1 : 100);
        CHECK(kr_net_write(b, lit("three"), 1000) == 0, "write");
        while (got.len < 11) CHECK(kr_net_read(a, &got, 100, 20000, &n) == 0 && n > 0, "read on");
        CHECK(kr_strview_eq(view(&got), lit("onetwothree")), "all bytes");
        /* Also those that nobody reads any more. */
        unix_send(b, "last", listener, 100);
        kr_net_close(&b);
        kr_net_finish(&a, 1000);
        kr_str_drop(&got);
    }
    kr_net_close(&listener);
}

#define UNIX_CLIENTS 300
static atomic_int unix_answers;

static void unix_accepts(void* args) {
    int listener;
    memcpy(&listener, args, sizeof(listener));
    for (int i = 0; i < UNIX_CLIENTS; i++) {
        int fd;
        CHECK(kr_net_unix_accept(listener, 60000, &fd) == 0, "accept");
        kr_spawn(echo_task, &fd, sizeof(fd));
    }
}

typedef struct UnixWrites {
    int fd;
    int me;
} UnixWrites;

static KrStr unix_data(int me) {
    /* Some send more than fits into the connection at once. */
    size_t size = me % 30 == 0 ? 60000 : 10;
    KrStr data = {NULL, 0, 0};
    for (size_t i = 0; i < size; i++) kr_text_add_char(&data, 'a' + (uint32_t)(((size_t)me + i) % 26u));
    return data;
}

/* All of it can have come back before this has ended, so it has its own copy. */
static void unix_writes(void* args) {
    UnixWrites w;
    memcpy(&w, args, sizeof(w));
    KrStr data = unix_data(w.me);
    CHECK(kr_net_write(w.fd, view(&data), 60000) == 0, "write");
    kr_str_drop(&data);
}

static void unix_client(void* args) {
    int me;
    memcpy(&me, args, sizeof(me));
    int fd;
    size_t n;
    KrStr got = {NULL, 0, 0};
    KrStr data = unix_data(me);
    CHECK(kr_net_unix_connect(lit("many"), 60000, &fd) == 0, "connect");
    for (int i = 0; i < 5; i++) {
        got.len = 0;
        UnixWrites w = {fd, me};
        kr_spawn(unix_writes, &w, sizeof(w));
        while (got.len < data.len) CHECK(kr_net_read(fd, &got, 65536, 60000, &n) == 0 && n > 0, "read");
        CHECK(kr_strview_eq(view(&got), view(&data)), "the same bytes");
    }
    CHECK(kr_net_end_writing(fd) == 0, "end");
    CHECK(kr_net_read(fd, &got, 100, 60000, &n) == 0 && n == 0, "the end");
    kr_net_close(&fd);
    kr_str_drop(&got);
    kr_str_drop(&data);
    atomic_fetch_add(&unix_answers, 1);
}

static void unix_sockets(void) {
    unix_errors();
    unix_in_use();
    unix_starts();
    unix_files();
#if defined(__APPLE__)
    unix_only_files();
#endif
    int listener = unix_on("many");
    /* All of them come at once, and more than a Mac lets wait. */
    for (int i = 0; i < UNIX_CLIENTS; i++) kr_spawn(unix_client, &i, sizeof(i));
    kr_task_sleep_ms(20);
    kr_spawn(unix_accepts, &listener, sizeof(listener));
    int64_t start = kr_time_timer_ns();
    while (atomic_load(&unix_answers) < UNIX_CLIENTS) {
        CHECK(ms_since(start) < 60000, "everybody gets an answer");
        kr_task_sleep_ms(1);
    }
    CHECK(kr_net_stop() == 0, "stop");
    int fd;
    CHECK(kr_net_unix_accept(listener, -1, &fd) == KR_ERR_STOPPED, "stop");
    kr_net_close(&listener);
    others_end();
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

static bool run_mode(const char* mode) {
    if (strcmp(mode, "addresses") == 0) addresses();
    else if (strcmp(mode, "errors") == 0) errors();
    else if (strcmp(mode, "limits") == 0) limits();
    else if (strcmp(mode, "parts") == 0) parts();
    else if (strcmp(mode, "large") == 0) large();
    else if (strcmp(mode, "closing") == 0) closing();
    else if (strcmp(mode, "stop") == 0) stop();
    else if (strcmp(mode, "stop_time") == 0) stop_time();
    else if (strcmp(mode, "echo") == 0) echo();
    else if (strcmp(mode, "interrupts") == 0) interrupts();
    else if (strcmp(mode, "many") == 0) many();
    else if (strcmp(mode, "idle") == 0) idle();
    else if (strcmp(mode, "park") == 0) park();
    else if (strcmp(mode, "room") == 0) room();
    else if (strcmp(mode, "pollers") == 0) pollers();
    else if (strcmp(mode, "turns") == 0) visitors_take_turns();
    else if (strcmp(mode, "order") == 0) visitors_go_in_order();
    else if (strcmp(mode, "quick") == 0) quick_visitors();
    else if (strcmp(mode, "both") == 0) both();
    else if (strcmp(mode, "closed") == 0) closing_here();
    else if (strcmp(mode, "share") == 0) share();
    else if (strcmp(mode, "handles") == 0) handles();
    else if (strcmp(mode, "wait") == 0) waiting();
    else if (strcmp(mode, "late") == 0) lates();
    else if (strcmp(mode, "now") == 0) asks_now();
    else if (strcmp(mode, "ends") == 0) ends();
    else if (strcmp(mode, "udp") == 0) udp();
    else if (strcmp(mode, "unix") == 0) unix_sockets();
    else if (strcmp(mode, "busy") == 0) busy();
    else if (strcmp(mode, "lookups") == 0) finding_many();
    else return false;
    return true;
}

static void mode_task(void* args) {
    const char* mode;
    memcpy(&mode, args, sizeof(mode));
    CHECK(run_mode(mode), "unknown mode");
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    CHECK(kr_stop_open() == 0, "stop pipe");
    CHECK(kr_poll_open() == 0, "epoll or kqueue");
    /* On macOS the first search for a name leaves files open for the next one. */
    struct addrinfo* found;
    CHECK(kr_net_find(lit("localhost"), KR_TIME_NEVER, &found) == 0, "localhost");
    freeaddrinfo(found);
    int before = open_files();
    if (strcmp(mode, "serve") == 0) return serve(false);
    if (strcmp(mode, "serve_quiet") == 0) return serve(true);
    if (strncmp(mode, "task_", 5) == 0) {
        mode += 5;
        kr_spawn(mode_task, &mode, sizeof(mode));
        CHECK(kr_tasks_wait(-1), "wait");
    } else if (!run_mode(mode)) {
        fprintf(stderr, "unknown mode\n");
        return 2;
    }
    CHECK(open_files() == before, "a connection was left open");
    return 0;
}
