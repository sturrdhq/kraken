/* For the tests in this folder: what the runtime asks the system about connections goes through here. It has to come before
 * sys.h. */
#include <errno.h>
#include <poll.h>
#include <stdatomic.h>
#include <sys/socket.h>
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

/* For a write that finds no room. Then the other side reads everything, and the thread stops until the limit is over. */
static struct {
    int from;      /* where the other side reads */
    size_t full;   /* how much there is to read */
    bool reads;    /* whether it does */
    int64_t limit; /* maybe a bit before the real one, never after it */
    int64_t came;  /* when there was room */
} gap;

static int64_t gap_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

/* Sends until there is really no more room. The system itself still moves on a little. */
static void gap_closes(int fd) {
    static const char some[65536];
    gap.full = 0;
    for (int calm = 0; calm < 20;) {
        ssize_t n = send(fd, some, calm == 0 ? sizeof(some) : 1000, 0);
        if (n > 0) gap.full += (size_t)n;
        calm = n > 0 ? 0 : calm + 1;
        if (n < 0) usleep(1000);
    }
}

static void gap_comes(void) {
    static char skip[65536];
    for (size_t rest = gap.full; gap.reads && rest > 0;) {
        ssize_t n = recv(gap.from, skip, rest < sizeof(skip) ? rest : sizeof(skip), MSG_DONTWAIT);
        if (n > 0) rest -= (size_t)n;
        else usleep(100); /* the rest is still on its way */
    }
    gap.came = gap_now();
    while (gap_now() < gap.limit + 50000000) usleep(5000);
}

/* The next write to `fd` finds no room. `ms` is its limit. */
static void gap_starts(int fd, int64_t ms) {
    gap.limit = gap_now() + ms * 1000000;
    look_then = gap_comes;
    atomic_store(&look_at, fd);
}

/* Whether the write with this result was right. On a busy computer the room can really come too late. Then `again` says
 * that this has shown nothing. */
static bool gap_ended(int err, bool* again) {
    *again = gap.reads && err != 0;
    if (atomic_load(&look_at) != -1) return false; /* it never looked */
    return gap.reads ? err == 0 || (err == ETIMEDOUT && gap.came >= gap.limit) : err == ETIMEDOUT;
}
