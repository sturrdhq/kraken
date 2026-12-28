/* For the tests in this folder: what the runtime asks the system about connections goes through here. It has to come before
 * sys.h. */
#include <errno.h>
#include <poll.h>
#include <stdatomic.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

/* The next time that somebody looks at this connection and finds nothing, `look_then` runs before they know it, as if
 * the thread had to stop there. */
static atomic_int look_at = -1;
static void (*look_then)(void);

/* How often somebody asked whether something is there or whether there is room, by `poll` and by trying it. */
static atomic_int polls;
static atomic_int looks;

/* ThreadSanitizer must not look at a write to `errno`, see `kr_errno_set`. */
__attribute__((no_sanitize("thread"))) static void set_errno(int v) { errno = v; }

static ssize_t looked(int fd, ssize_t found) {
    int why = errno;
    int wanted = fd;
    atomic_fetch_add(&looks, 1);
    if (fd < 0 || found >= 0 || (why != EAGAIN && why != EWOULDBLOCK)) return found;
    if (atomic_compare_exchange_strong(&look_at, &wanted, -1)) {
        look_then();
        set_errno(why);
    }
    return found;
}
#define read(fd, to, len) looked(fd, read(fd, to, len))
#define recv(fd, to, len, flags) looked(fd, recv(fd, to, len, flags))
#define recvmsg(fd, m, flags) looked(fd, recvmsg(fd, m, flags))
#define recvfrom(fd, to, len, flags, from, from_len) looked(fd, recvfrom(fd, to, len, flags, from, from_len))
#define accept(fd, from, from_len) (int)looked(fd, accept(fd, from, from_len))
#define accept4(fd, from, from_len, flags) (int)looked(fd, accept4(fd, from, from_len, flags))

static int counted_poll(struct pollfd* p, nfds_t n, int ms) {
    atomic_fetch_add(&polls, 1);
    int ready = poll(p, n, ms);
    if (ready == 0 && ms == 0) {
        set_errno(EAGAIN);
        looked(p[0].fd, -1);
    }
    return ready;
}
#define poll(p, n, ms) counted_poll(p, n, ms)

/* The same clock as `kr_time_timer_ns`, which comes later. */
static int64_t looked_ns(void) {
#if defined(__APPLE__)
    return (int64_t)clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
#else
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
#endif
}

/* For a program that is asked with a limit of 0. The first look begins after the limit, so it is the last one too. `poll`
 * alone can take a quarter of a millisecond on macOS. */
static void now_starts(void) {
    atomic_store(&polls, 0);
    atomic_store(&looks, 0);
}

static void now_ends(const char* what, int most) {
    if (atomic_load(&polls) == 0 && atomic_load(&looks) == most) return;
    fprintf(stderr, "FAILED: %s: %d looks and %d polls, and not %d looks\n", what, atomic_load(&looks),
            atomic_load(&polls), most);
    exit(1);
}

/* What somebody sends is still on its way for a moment, on a busy computer for longer. This waits until it is there, or
 * until `limit`, and returns when that was. */
static int64_t is_there_by(int fd, int64_t limit) {
    struct pollfd p = {fd, POLLIN, 0};
    int64_t now = looked_ns();
    while (now <= limit && (poll)(&p, 1, 0) == 0) {
        usleep(100);
        now = looked_ns();
    }
    return now;
}

/* For a write that finds no room. Then the other side reads everything, and the thread stops until the limit is over. */
static struct {
    int from;      /* where the other side reads */
    size_t full;   /* how much there is to read */
    bool reads;    /* whether it does */
    int64_t limit; /* maybe a bit before the real one, never after it */
    int64_t came;  /* when there was room */
} gap;

/* Sends until there is no more room, not even for one byte. The system itself still moves on a little. Over TCP, macOS can
 * take a few more bytes much later, although nobody reads. So whoever needs that there is none takes two ends from
 * `gap_ends`. */
static void gap_closes(int fd) {
    static const char some[65536];
    size_t size = sizeof(some);
    gap.full = 0;
    for (int calm = 0; calm < 20;) {
        ssize_t n = send(fd, some, size, 0);
        if (n > 0) {
            gap.full += (size_t)n;
            if (calm > 0) size = sizeof(some);
            calm = 0;
        } else if (size > 1) {
            size = size > 1000 ? 1000 : 1;
        } else {
            calm++;
            usleep(1000);
        }
    }
}

/* Two ends of a connection inside of this computer. False if the system has none. On Linux, `kr_net_prepare` expects a
 * socket that never waits. */
static bool gap_ends(int* a, int* b) {
    int two[2];
#if defined(__linux__)
    int kind = SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK;
#else
    int kind = SOCK_STREAM;
#endif
    if (socketpair(AF_UNIX, kind, 0, two) != 0) return false;
    *a = two[0];
    *b = two[1];
    return true;
}

static void gap_comes(void) {
    static char skip[65536];
    for (size_t rest = gap.full; gap.reads && rest > 0;) {
        ssize_t n = recv(gap.from, skip, rest < sizeof(skip) ? rest : sizeof(skip), MSG_DONTWAIT);
        if (n > 0) rest -= (size_t)n;
        else usleep(100); /* the rest is still on its way */
    }
    gap.came = looked_ns();
    while (looked_ns() < gap.limit + 50000000) usleep(5000);
}

/* The next write to `fd` finds no room. `ms` is its limit. */
static void gap_starts(int fd, int64_t ms) {
    gap.limit = looked_ns() + ms * 1000000;
    look_then = gap_comes;
    atomic_store(&look_at, fd);
}

/* Whether the write with this result was right. On a busy computer the room can really come too late. Over TCP it can
 * also come before the write begins, because the system moves on without a reader. Then `again` says that this has
 * shown nothing. */
static bool gap_ended(int err, bool* again) {
    static int early;
    *again = gap.reads && err != 0;
    if (atomic_exchange(&look_at, -1) != -1) { /* it never found that there is no room */
        *again = true;
        return gap.reads && err == 0 && ++early < 50;
    }
    early = 0;
    return gap.reads ? err == 0 || (err == ETIMEDOUT && gap.came >= gap.limit) : err == ETIMEDOUT;
}
