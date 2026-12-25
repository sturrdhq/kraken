/* ============================================================================
 * std/net: connections over TCP
 *
 * Needs KRAKEN_RUNTIME_H, text.h, sys.h, clock.h and sync.h before it.
 *
 * - Every function that can wait has a time limit, so a slow or silent visitor
 *   cannot keep a task busy forever.
 * - Writing to somebody who has left is an error, and does not end the program with
 *   SIGPIPE.
 * - Programs that this one starts do not get its connections.
 * - A task that waits gives its thread to other tasks. So close connections with
 *   `kr_net_close` or `kr_net_finish`, not with `kr_sys_close`. Otherwise a task that
 *   still waits for one could wait forever.
 * ============================================================================ */
#ifndef KR_STD_NET
#define KR_STD_NET

#include <arpa/inet.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <signal.h>
#include <sys/socket.h>

/* ---- Asking the program to stop ----
 *
 * A server stops cleanly like this: `kr_net_accept` returns KR_ERR_STOPPED, so the
 * program accepts nobody else, lets its tasks finish, and ends.
 *
 * A signal can arrive at any moment and on any thread, so its handler only writes
 * one byte to a pipe. That byte stays there, so everybody who waits on the pipe
 * wakes up, now and later. */

static int kr_stop_pipe[2] = {-1, -1};
static atomic_bool kr_stop_asked;

KR_UNUSED static int kr_stop_open(void) {
    static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
    pthread_mutex_lock(&lock);
    int err = 0;
    if (kr_stop_pipe[0] < 0) {
        int ends[2] = {-1, -1};
        err = kr_sys_pipe(ends);
        if (err == 0) {
            kr_poll_start(ends[0]);
            kr_stop_pipe[0] = ends[0];
            kr_stop_pipe[1] = ends[1];
        } else {
            kr_sys_close(&ends[0]);
            kr_sys_close(&ends[1]);
        }
    }
    pthread_mutex_unlock(&lock);
    return err;
}

KR_UNUSED static void kr_stop_on_signal(int sig) {
    int before = errno;
    if (!atomic_exchange(&kr_stop_asked, true)) {
        ssize_t n = write(kr_stop_pipe[1], "", 1);
        (void)n;
    } else if (sig != 0) {
        /* The second time. The signal ends the program when this handler returns. The
         * option SA_RESETHAND also does this, but not under every emulator. */
        struct sigaction normal;
        memset(&normal, 0, sizeof(normal));
        normal.sa_handler = SIG_DFL;
        sigaction(sig, &normal, NULL);
        raise(sig);
    }
    kr_errno_set(before);
}

/* The same from inside the program. */
KR_UNUSED static int kr_net_stop(void) {
    int err = kr_stop_open();
    if (err == 0) kr_stop_on_signal(0);
    return err;
}

KR_UNUSED static bool kr_net_stopping(void) { return atomic_load(&kr_stop_asked); }

/* From now on, SIGTERM (from the system, Docker or Pier) and SIGINT (Ctrl-C) ask the
 * program to stop. Without this call they end it at once. The second time they do
 * that anyway, for a program that does not stop.
 *
 * In Docker the first program ignores a SIGTERM that it does not handle, and is
 * stopped by force ten seconds later. This call also solves that. */
KR_UNUSED static int kr_net_stop_on_signals(void) {
    static const int signals[] = {SIGTERM, SIGINT};
    int err = kr_stop_open();
    if (err != 0) return err;
    for (size_t i = 0; i < sizeof(signals) / sizeof(signals[0]); i++) {
        struct sigaction act;
        /* Whoever started us may want us to ignore it, such as `nohup`. */
        if (sigaction(signals[i], NULL, &act) != 0 || act.sa_handler == SIG_IGN) continue;
        memset(&act, 0, sizeof(act));
        act.sa_handler = kr_stop_on_signal;
        act.sa_flags = SA_RESTART;
        sigemptyset(&act.sa_mask);
        if (sigaction(signals[i], &act, NULL) != 0) return errno;
    }
    return 0;
}

/* ---- Addresses ---- */

typedef struct KrNetAddress {
    uint8_t ip[16]; /* an IPv4 address uses the first 4 */
    bool v6;
    uint16_t port;
} KrNetAddress;

KR_UNUSED static KrNetAddress kr_net_address(const struct sockaddr_storage* s) {
    /* An IPv4 visitor of an IPv6 listener has an address such as ::ffff:1.2.3.4. */
    static const uint8_t v4_in_v6[12] = {0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff};
    KrNetAddress a;
    memset(&a, 0, sizeof(a));
    if (s->ss_family == AF_INET6) {
        struct sockaddr_in6 in;
        memcpy(&in, s, sizeof(in));
        a.port = ntohs(in.sin6_port);
        a.v6 = memcmp(&in.sin6_addr, v4_in_v6, 12) != 0;
        if (a.v6) memcpy(a.ip, &in.sin6_addr, 16);
        else memcpy(a.ip, (const uint8_t*)&in.sin6_addr + 12, 4);
    } else if (s->ss_family == AF_INET) {
        struct sockaddr_in in;
        memcpy(&in, s, sizeof(in));
        a.port = ntohs(in.sin_port);
        memcpy(a.ip, &in.sin_addr, 4);
    }
    return a;
}

/* Such as 127.0.0.1 or ::1. */
KR_UNUSED static KrStr kr_net_ip_text(KrNetAddress a) {
    char buf[INET6_ADDRSTRLEN];
    if (inet_ntop(a.v6 ? AF_INET6 : AF_INET, a.ip, buf, sizeof(buf)) == NULL) buf[0] = 0;
    return kr_str_from_view(kr_strview_lit(buf, strlen(buf)));
}

/* The address on this side. After `kr_net_listen` with port 0, this has the port
 * that the system chose. */
KR_UNUSED static int kr_net_own_address(int fd, KrNetAddress* out) {
    struct sockaddr_storage s;
    socklen_t len = sizeof(s);
    memset(&s, 0, sizeof(s));
    if (getsockname(fd, (struct sockaddr*)&s, &len) != 0) return errno;
    *out = kr_net_address(&s);
    return 0;
}

/* A search for the addresses of a name. The system's search has no time limit and keeps
 * its thread, so it runs on one of its own. The caller and that thread both hold on to
 * this, and the last one to let go cleans up. */
typedef struct KrLookup {
    atomic_int users;
    pthread_mutex_t lock;
    KrWait* caller; /* NULL if nobody waits any more */
    KrStr host;
    struct addrinfo* found;
    int err;
    bool done;
} KrLookup;

/* More searches than this at once wait for each other. */
#define KR_LOOKUPS_MOST 64
static atomic_int kr_lookups;

KR_UNUSED static int kr_net_find_now(const char* host, int flags, struct addrinfo** out) {
    struct addrinfo want;
    memset(&want, 0, sizeof(want));
    want.ai_family = AF_UNSPEC;
    want.ai_socktype = SOCK_STREAM;
    want.ai_flags = flags;
    *out = NULL;
    switch (getaddrinfo(host, NULL, &want, out)) {
    case 0: return 0;
    case EAI_MEMORY: return ENOMEM;
    case EAI_SYSTEM: return errno != 0 ? errno : KR_ERR_NO_ADDRESS;
    default: return KR_ERR_NO_ADDRESS;
    }
}

KR_UNUSED static void kr_lookup_release(KrLookup* l) {
    if (atomic_fetch_sub(&l->users, 1) != 1) return;
    if (l->found != NULL) freeaddrinfo(l->found);
    pthread_mutex_destroy(&l->lock);
    kr_str_drop(&l->host);
    kr_free(l, sizeof(*l));
}

KR_UNUSED static void* kr_lookup_run(void* arg) {
    kr_stack_guard_start();
    KrLookup* l = (KrLookup*)arg;
    struct addrinfo* found;
    int err = kr_net_find_now((const char*)l->host.ptr, 0, &found);
    atomic_fetch_sub(&kr_lookups, 1);
    kr_sys_lock(&l->lock);
    l->found = found;
    l->err = err;
    l->done = true;
    KrWait* caller = l->caller;
    bool won = caller != NULL && kr_wait_win(caller, 1);
    kr_sys_unlock(&l->lock);
    if (won) kr_wait_wake(caller);
    kr_lookup_release(l);
    kr_stack_guard_end();
    return NULL;
}

/* The caller frees `out` with `freeaddrinfo`. */
KR_UNUSED static int kr_net_find(KrStrView host, int64_t limit, struct addrinfo** out) {
    KrStr name;
    *out = NULL;
    if (host.len == 0) return KR_ERR_NO_ADDRESS;
    int err = kr_sys_name(host, &name);
    if (err != 0) return err;
    /* An address such as 127.0.0.1 needs no search. */
    err = kr_net_find_now((const char*)name.ptr, AI_NUMERICHOST, out);
    if (err != KR_ERR_NO_ADDRESS || (limit == KR_TIME_NEVER && kr_task_here() == NULL)) {
        if (err != 0) err = kr_net_find_now((const char*)name.ptr, 0, out);
        kr_str_drop(&name);
        return err;
    }
    while (atomic_fetch_add(&kr_lookups, 1) >= KR_LOOKUPS_MOST) {
        atomic_fetch_sub(&kr_lookups, 1);
        if (kr_time_left(limit) == 0) {
            kr_str_drop(&name);
            return ETIMEDOUT;
        }
        kr_task_sleep_ms(1);
    }
    KrLookup* l = (KrLookup*)kr_xmalloc(sizeof(KrLookup));
    memset(l, 0, sizeof(*l));
    kr_mutex_start(&l->lock);
    KrWait wait;
    kr_wait_start(&wait);
    l->caller = &wait;
    l->host = name;
    atomic_init(&l->users, 2);
    err = kr_thread_start(kr_lookup_run, l);
    if (err != 0) {
        atomic_fetch_sub(&kr_lookups, 1);
        kr_wait_end(&wait);
        kr_lookup_release(l);
        kr_lookup_release(l);
        return err;
    }
    kr_wait(&wait, limit);
    kr_sys_lock(&l->lock);
    l->caller = NULL;
    err = l->done ? l->err : ETIMEDOUT;
    *out = l->found;
    l->found = NULL;
    kr_sys_unlock(&l->lock);
    kr_lookup_release(l);
    return err;
}

/* ---- Waiting ---- */

/* Waits until `fd` is ready. Returns 0, ETIMEDOUT, or, if `stops` is set,
 * KR_ERR_STOPPED. With number -1 it only waits. */
KR_UNUSED static int kr_net_ready_as(int fd, short events, int64_t limit, bool stops,
                                     const unsigned long long* seen) {
    struct pollfd p[2] = {{fd, events, 0}, {stops ? kr_stop_pipe[0] : -1, POLLIN, 0}};
    int ready = kr_poll(p, 2, limit, seen);
    if (ready < 0) return -ready;
    if (ready == 0) return ETIMEDOUT;
    if ((p[0].revents & POLLNVAL) != 0) return EBADF; /* it is closed */
    return p[0].revents != 0 ? 0 : KR_ERR_STOPPED;
}

KR_UNUSED static int kr_net_ready(int fd, short events, int64_t limit, bool stops) {
    return kr_net_ready_as(fd, events, limit, stops, NULL);
}

/* For somebody who tries first, waits only if that does not work, and then tries again.
 * That is faster:
 *
 *     for (;;) {
 *         KrNetSeen seen = kr_net_seen(fd, stops);
 *         ... look whether the program should stop, if `stops` is set, and try ...
 *         int err = kr_net_again(fd, events, limit, stops, seen);
 *     }
 *
 * What happens after `kr_net_seen` is not missed, and `kr_net_again` returns at once. */
typedef struct KrNetSeen {
    unsigned long long state[2]; /* see events.h */
} KrNetSeen;

KR_UNUSED static KrNetSeen kr_net_seen(int fd, bool stops) {
    return (KrNetSeen){{kr_poll_state(fd), stops ? kr_poll_state(kr_stop_pipe[0]) : 0}};
}

KR_UNUSED static int kr_net_again(int fd, short events, int64_t limit, bool stops, KrNetSeen seen) {
    return kr_net_ready_as(fd, events, limit, stops, seen.state);
}

/* Closes a connection or a listener at once. Tasks that still wait for it get EBADF. */
KR_UNUSED static void kr_net_close(int* fd) { kr_poll_close(fd); }

/* ---- Making connections ---- */

KR_UNUSED static int kr_net_set(int fd, int level, int option, int value) {
    return setsockopt(fd, level, option, &value, sizeof(value)) == 0 ? 0 : errno;
}

/* Sets up a new socket: never wait, do not pass it on, and no SIGPIPE. */
KR_UNUSED static int kr_net_prepare(int fd) {
    int err = 0;
    kr_poll_start(fd);
#if !defined(__linux__) /* there, these come with the socket and with each write */
    if (fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) err = errno;
    if (err == 0) err = kr_sys_no_wait(fd);
    if (err == 0) err = kr_net_set(fd, SOL_SOCKET, SO_NOSIGPIPE, 1);
#endif
    /* Send small writes at once, without waiting for more. Not worth an error. */
    kr_net_set(fd, IPPROTO_TCP, TCP_NODELAY, 1);
    return err;
}

KR_UNUSED static int kr_net_socket(int family, int* out) {
    kr_sys_more_files();
#if defined(__linux__)
    *out = socket(family, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
#else
    *out = socket(family, SOCK_STREAM, 0);
#endif
    if (*out < 0) return errno;
    int err = kr_net_prepare(*out);
    if (err != 0) kr_sys_close(out);
    return err;
}

KR_UNUSED static int kr_net_listen_at(const struct sockaddr* a, socklen_t len, bool only_v6, int* out) {
    int err = kr_net_socket(a->sa_family, out);
    if (err != 0) return err;
    /* After a restart, old connections must not keep the port in use. */
    err = kr_net_set(*out, SOL_SOCKET, SO_REUSEADDR, 1);
    if (err == 0 && a->sa_family == AF_INET6) err = kr_net_set(*out, IPPROTO_IPV6, IPV6_V6ONLY, only_v6);
    if (err == 0 && bind(*out, a, len) != 0) err = errno;
    if (err == 0 && listen(*out, SOMAXCONN) != 0) err = errno;
    if (err != 0) kr_sys_close(out);
    return err;
}

/* Listens on one address of this computer. "127.0.0.1" and "localhost" can only be
 * reached from this computer. An empty `host` means every address, both IPv4 and
 * IPv6. With port 0 the system chooses a free one.
 *
 * macOS lets two programs use one port if their addresses differ, such as
 * "127.0.0.1" and an empty one. The more exact address then gets the visitors. */
KR_UNUSED static int kr_net_listen(KrStrView host, uint16_t port, int* out) {
    *out = -1;
    struct sockaddr_in v4;
    struct sockaddr_in6 v6;
    memset(&v4, 0, sizeof(v4));
    memset(&v6, 0, sizeof(v6));
    v4.sin_family = AF_INET;
    v4.sin_port = htons(port);
    v4.sin_addr.s_addr = htonl(INADDR_ANY);
    v6.sin6_family = AF_INET6;
    v6.sin6_port = htons(port);
    v6.sin6_addr = in6addr_any;
    if (host.len == 0) {
        int err = kr_net_listen_at((const struct sockaddr*)&v6, sizeof(v6), false, out);
        /* Some computers and containers have no IPv6. */
        if (err != EAFNOSUPPORT && err != EADDRNOTAVAIL) return err;
        return kr_net_listen_at((const struct sockaddr*)&v4, sizeof(v4), false, out);
    }
    struct addrinfo* found;
    int err = kr_net_find(host, KR_TIME_NEVER, &found);
    if (err != 0) return err;
    /* A name such as localhost can have both kinds. Then IPv4 is the one that every
     * other program tries. */
    const struct addrinfo* use = found;
    for (const struct addrinfo* a = found; a != NULL; a = a->ai_next) {
        if (a->ai_family == AF_INET) {
            use = a;
            break;
        }
    }
    if (use->ai_family == AF_INET) {
        memcpy(&v4, use->ai_addr, sizeof(v4));
        v4.sin_port = htons(port);
        err = kr_net_listen_at((const struct sockaddr*)&v4, sizeof(v4), false, out);
    } else if (use->ai_family == AF_INET6) {
        memcpy(&v6, use->ai_addr, sizeof(v6));
        v6.sin6_port = htons(port);
        err = kr_net_listen_at((const struct sockaddr*)&v6, sizeof(v6), true, out);
    } else {
        err = KR_ERR_NO_ADDRESS;
    }
    freeaddrinfo(found);
    return err;
}

/* Whether `accept` failed because of one visitor, who has already left. */
KR_UNUSED static bool kr_net_visitor_left(int err) {
    switch (err) {
    case EINTR:
    case ECONNABORTED:
    case EPROTO:
#if defined(__linux__) /* Linux reports network errors of the new connection here */
    case ENETDOWN:
    case ENOPROTOOPT:
    case EHOSTDOWN:
    case ENONET:
    case EHOSTUNREACH:
    case EOPNOTSUPP:
    case ENETUNREACH:
#endif
        return true;
    default: return false;
    }
}

/* Waits for the next visitor. After an error the listener still works, so a server
 * can go on, except after KR_ERR_STOPPED. */
KR_UNUSED static int kr_net_accept(int listener, int64_t timeout_ms, int* out, KrNetAddress* from) {
    *out = -1;
    memset(from, 0, sizeof(*from));
    int64_t limit = kr_time_limit(timeout_ms);
    int err = kr_stop_open();
    while (err == 0) {
        KrNetSeen seen = kr_net_seen(listener, true);
        if (kr_net_stopping()) return KR_ERR_STOPPED;
        struct sockaddr_storage s;
        socklen_t len = sizeof(s);
        memset(&s, 0, sizeof(s));
#if defined(__linux__)
        int fd = accept4(listener, (struct sockaddr*)&s, &len, SOCK_CLOEXEC | SOCK_NONBLOCK);
#else
        int fd = accept(listener, (struct sockaddr*)&s, &len);
#endif
        if (fd >= 0) {
            err = kr_net_prepare(fd);
            if (err == 0) {
                *out = fd;
                *from = kr_net_address(&s);
                return 0;
            }
            close(fd);
            if (err == EINVAL) err = 0; /* what macOS says if the visitor has left */
            continue;
        }
        err = errno;
        if (kr_net_visitor_left(err)) {
            err = 0;
        } else if (err == EAGAIN || err == EWOULDBLOCK) {
            err = kr_net_again(listener, POLLIN, limit, true, seen);
        } else if (err == EMFILE || err == ENFILE || err == ENOBUFS || err == ENOMEM) {
            /* There are too many open files or connections. On Linux the visitor still
             * waits, so a server that tries again at once would do nothing else. Give
             * the others some time to end. (macOS turns the visitor away.) */
            if (kr_net_ready(-1, 0, kr_time_limit(50), true) == KR_ERR_STOPPED) err = KR_ERR_STOPPED;
        }
    }
    return err;
}

KR_UNUSED static int kr_net_connect_to(const struct sockaddr* a, socklen_t len, int64_t limit, int* out) {
    int err = kr_net_socket(a->sa_family, out);
    if (err != 0) return err;
    if (connect(*out, a, len) != 0) err = errno;
    if (err == EINPROGRESS || err == EINTR) {
        err = kr_net_ready(*out, POLLOUT, limit, false);
        socklen_t size = sizeof(err);
        if (err == 0 && getsockopt(*out, SOL_SOCKET, SO_ERROR, &err, &size) != 0) err = errno;
    }
    if (err == 0) {
        /* On one computer, a connection can get the port that it wants to reach as
         * its own, and then reach itself. */
        struct sockaddr_storage own;
        struct sockaddr_storage other;
        socklen_t own_len = sizeof(own);
        socklen_t other_len = sizeof(other);
        memset(&own, 0, sizeof(own));
        memset(&other, 0, sizeof(other));
        if (getsockname(*out, (struct sockaddr*)&own, &own_len) != 0 ||
            getpeername(*out, (struct sockaddr*)&other, &other_len) != 0) {
            err = errno;
        } else if (own_len == other_len && memcmp(&own, &other, own_len) == 0) {
            err = ECONNREFUSED;
        }
    }
    if (err != 0) kr_net_close(out);
    return err;
}

/* Connects to a name or an address. The limit is for everything together: finding
 * the name and trying each of its addresses. */
KR_UNUSED static int kr_net_connect(KrStrView host, uint16_t port, int64_t timeout_ms, int* out) {
    *out = -1;
    int64_t limit = kr_time_limit(timeout_ms);
    struct addrinfo* found;
    int err = kr_net_find(host, limit, &found);
    if (err != 0) return err;
    int64_t count = 0;
    for (const struct addrinfo* a = found; a != NULL; a = a->ai_next) count++;
    err = KR_ERR_NO_ADDRESS;
    for (const struct addrinfo* a = found; a != NULL && *out < 0; a = a->ai_next, count--) {
        struct sockaddr_storage s;
        if ((a->ai_family != AF_INET && a->ai_family != AF_INET6) || a->ai_addrlen > sizeof(s)) continue;
        memcpy(&s, a->ai_addr, a->ai_addrlen);
        if (a->ai_family == AF_INET) ((struct sockaddr_in*)&s)->sin_port = htons(port);
        else ((struct sockaddr_in6*)&s)->sin6_port = htons(port);
        /* One address that never answers must leave time for the others. */
        int64_t until = limit;
        if (limit != KR_TIME_NEVER && count > 1) {
            int64_t now = kr_time_timer_ns();
            until = now + (limit > now ? limit - now : 0) / count;
        }
        int failed = kr_net_connect_to((const struct sockaddr*)&s, a->ai_addrlen, until, out);
        /* The system puts the best address first, so its error says the most. */
        if (*out >= 0) err = 0;
        else if (err == KR_ERR_NO_ADDRESS) err = failed;
    }
    freeaddrinfo(found);
    return err;
}

/* ---- Using a connection ---- */

/* Waits until there is something to read, or the other side has ended. Between two
 * requests this is the place to wait: if somebody asks the program to stop, it
 * returns KR_ERR_STOPPED, and nothing is lost. */
KR_UNUSED static int kr_net_wait(int fd, int64_t timeout_ms) {
    if (fd < 0) return EBADF; /* `poll` would skip it and wait */
    int err = kr_stop_open();
    return err != 0 ? err : kr_net_ready(fd, POLLIN, kr_time_limit(timeout_ms), true);
}

/* Nobody knows how much will arrive, so this first goes to a place that is large enough. It
 * cannot be on the stack of a task: there can be tens of thousands that wait, and each one
 * would keep this memory. So every worker has one. A task does not stop while it uses it. */
#define KR_NET_PART ((size_t)16384)
static uint8_t kr_net_parts[KR_THREADS_MOST][KR_NET_PART];

KR_UNUSED static ssize_t kr_net_take_with(int fd, KrStr* to, size_t most, uint8_t* part) {
    ssize_t n = kr_sys_read(fd, part, most);
    if (n > 0 && to != NULL) kr_text_add(to, (KrStrView){part, (size_t)n});
    return n;
}

/* For threads that are not workers. */
KR_UNUSED KR_NOINLINE static ssize_t kr_net_take_alone(int fd, KrStr* to, size_t most) {
    uint8_t part[KR_NET_PART];
    return kr_net_take_with(fd, to, most, part);
}

/* Like `read`, but adds it to `to`. If that is NULL, it forgets what it reads. `most` is at
 * most KR_NET_PART. */
KR_UNUSED static ssize_t kr_net_take(int fd, KrStr* to, size_t most) {
    KrWorker* w = kr_worker_here();
    if (w == NULL) return kr_net_take_alone(fd, to, most);
    uint8_t* part = kr_net_parts[w - kr_workers];
    kr_order_take(part);
    ssize_t n = kr_net_take_with(fd, to, most, part);
    kr_order_give(part);
    return n;
}

/* Adds what has arrived to `to`, at most `most` bytes. It waits for the first byte,
 * but not for more. `got` is 0 when the other side sends nothing more. */
KR_UNUSED static int kr_net_read(int fd, KrStr* to, size_t most, int64_t timeout_ms, size_t* got) {
    int64_t limit = kr_time_limit(timeout_ms);
    *got = 0;
    if (most == 0) return EINVAL; /* 0 bytes would look like the end */
    size_t room = KR_NET_PART < KR_SYS_MOST ? KR_NET_PART : KR_SYS_MOST;
    if (most > room) most = room;
    bool waited = false;
    bool last = false;
    for (;;) {
        KrNetSeen seen = kr_net_seen(fd, false);
        bool tries = waited || !kr_poll_is_empty(seen.state[0]);
        if (tries) {
            ssize_t n = kr_net_take(fd, to, most);
            if (n >= 0) {
                if (n > 0 && (size_t)n < most) kr_poll_has_read(fd, seen.state[0], (size_t)n);
                *got = (size_t)n;
                return 0;
            }
            if (errno != EAGAIN && errno != EWOULDBLOCK) return errno;
            kr_poll_has_read(fd, seen.state[0], SIZE_MAX);
            if (last) return ETIMEDOUT;
        }
        int err = kr_net_again(fd, POLLIN, limit, false, seen);
        waited = true;
        /* Something can have arrived that nobody has heard about yet, so try once. */
        if (err == ETIMEDOUT && !tries) last = true;
        else if (err != 0) return err;
    }
}

/* Writes everything. The limit is for all of it. After an error, part of it may have
 * been sent, so the connection is of no more use. */
KR_UNUSED static int kr_net_write(int fd, KrStrView data, int64_t timeout_ms) {
#if defined(__linux__)
    const int flags = MSG_NOSIGNAL;
#else
    const int flags = 0;
#endif
    int64_t limit = kr_time_limit(timeout_ms);
    size_t done = 0;
    while (done < data.len) {
        size_t rest = data.len - done;
        KrNetSeen seen = kr_net_seen(fd, false);
        ssize_t n = send(fd, data.ptr + done, rest < KR_SYS_MOST ? rest : KR_SYS_MOST, flags);
        if (n >= 0) {
            done += (size_t)n;
        } else if (errno == EAGAIN || errno == EWOULDBLOCK) {
            int err = kr_net_again(fd, POLLOUT, limit, false, seen);
            if (err != 0) return err;
        } else if (errno != EINTR) {
            return errno;
        }
        /* Look at the clock after every step, so somebody who reads a little at a time
         * cannot get past the limit. */
        if (done < data.len && kr_time_left(limit) == 0) return ETIMEDOUT;
    }
    return 0;
}

/* Tells the other side that nothing more will come. Reading still works. */
KR_UNUSED static int kr_net_end_writing(int fd) {
    return shutdown(fd, SHUT_WR) == 0 ? 0 : errno;
}

/* Closes a connection so that the other side can still read all that was written. If
 * something it sent has not been read, a plain `kr_net_close` makes the system throw
 * away what is still on its way to them. So this first reads until they are done, but
 * not longer than the limit. */
KR_UNUSED static void kr_net_finish(int* fd, int64_t timeout_ms) {
    int64_t limit = kr_time_limit(timeout_ms);
    bool more = kr_net_end_writing(*fd) == 0;
    while (more && kr_time_left(limit) > 0) {
        KrNetSeen seen = kr_net_seen(*fd, false);
        ssize_t n = kr_net_take(*fd, NULL, KR_NET_PART);
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            more = kr_net_again(*fd, POLLIN, limit, false, seen) == 0;
        } else {
            more = n > 0;
        }
    }
    kr_net_close(fd);
}

#endif
