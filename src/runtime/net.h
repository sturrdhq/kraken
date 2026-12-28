/* ============================================================================
 * std/net: connections over TCP and inside this computer, and messages over UDP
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
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/un.h>
#if defined(__linux__)
#include <sys/ioctl.h>
#endif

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

/* When that was, on the clock of `kr_time_timer_ns`. The compiler sets this to 1 for a program that asks for it. */
#ifndef KR_STOP_TIME
#define KR_STOP_TIME 0
#endif
static _Atomic int64_t kr_stop_time;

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
    if (KR_STOP_TIME) {
        /* Before the flag, so whoever sees the flag also finds the time. Only the first one counts. */
        int64_t none = 0;
        atomic_compare_exchange_strong(&kr_stop_time, &none, kr_time_timer_ns());
    }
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

/* For so many milliseconds, or -1 if nobody has asked the program to stop. */
KR_UNUSED static int64_t kr_net_stopping_ms(void) {
    _Static_assert(ATOMIC_LLONG_LOCK_FREE == 2, "a signal handler can write it");
    if (!KR_STOP_TIME) kr_fatal("the time of the stop was left out of this program, which is a mistake in Kraken");
    if (!kr_net_stopping()) return -1;
    return (kr_time_timer_ns() - atomic_load(&kr_stop_time)) / 1000000;
}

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
    uint32_t scope; /* for an IPv6 address such as fe80::1, which network it is in */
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
        if (a.v6) a.scope = in.sin6_scope_id;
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

typedef struct KrNumber {
    const char* host;
    struct addrinfo** out;
    int err;
} KrNumber;

/* An address such as 127.0.0.1 needs no search. */
KR_UNUSED static void kr_net_find_number(void* number) {
    KrNumber* n = (KrNumber*)number;
    n->err = kr_net_find_now(n->host, AI_NUMERICHOST, n->out);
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
    /* The system uses 4 KB of the stack for this. It never waits here. */
    KrNumber number = {(const char*)name.ptr, out, 0};
    kr_task_call_below(kr_net_find_number, &number);
    err = number.err;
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

/* `kr_poll_file` in events.h needs a place for each number that a file can get. */
_Static_assert(KR_SYS_FILES_MOST <= KR_POLL_PART * KR_POLL_PARTS, "a place for every file");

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
 * What happens after `kr_net_seen` is not missed, and `kr_net_again` returns at once. After the limit, it asks the
 * system once more. A try that began after the limit needs no such question, as with a limit of 0. */
typedef struct KrNetSeen {
    unsigned long long state[2]; /* see events.h */
} KrNetSeen;

KR_UNUSED static KrNetSeen kr_net_seen(int fd, bool stops) {
    return (KrNetSeen){{kr_poll_state(fd), stops ? kr_poll_state(kr_stop_pipe[0]) : 0}};
}

KR_UNUSED static int kr_net_again(int fd, short events, int64_t limit, bool stops, KrNetSeen seen) {
    return kr_net_ready_as(fd, events, limit, stops, seen.state);
}

/* ---- Several handles for one connection ----
 *
 * So that one task can read while others write. Each handle has the same number. The connection stays open until
 * the last one is gone, so the number can't belong to another connection in the meantime. A connection with one
 * handle has nothing of this, and only looks whether it is there. */

typedef struct KrNetShared {
    atomic_int handles;
    atomic_int readers; /* those of them that can read, or a few more for a moment, but never less */
    KrLock turn; /* for writing. One text has to end before the next one starts */
    int failed;  /* why writing does not work any more, or 0. For the one who has the turn */
} KrNetShared;

KR_UNUSED static KrNetShared* kr_net_shared(int fd) {
    KrPollFile* f = kr_poll_known(fd);
    return f == NULL ? NULL : (KrNetShared*)atomic_load_explicit(&f->shared, memory_order_acquire);
}

/* How many handles can read. If this is the only one, nobody but its owner can make another. */
KR_UNUSED static int kr_net_readers(int fd) {
    KrNetShared* s = kr_net_shared(fd);
    return s == NULL ? 1 : atomic_load(&s->readers);
}

/* A handle that has been made with `kr_net_share` only writes from now on. Before it is given back, it has to count as
 * a reader again, because `kr_net_let_go` takes one away. */
KR_UNUSED static int kr_net_reads_no_more(int fd) {
    KrNetShared* s = kr_net_shared(fd);
    if (s != NULL) atomic_fetch_sub(&s->readers, 1);
    return fd;
}

KR_UNUSED static void kr_net_reads_again(int fd) {
    KrNetShared* s = kr_net_shared(fd);
    if (s != NULL) atomic_fetch_add(&s->readers, 1);
}

/* Returns the number for another handle, which ends with `kr_net_close` or `kr_net_finish` too. That is -1, as for a
 * closed connection, if this one is closed, or if its number is larger than events.h can handle. */
KR_UNUSED static int kr_net_share(int fd) {
    KrPollFile* f = kr_poll_file(fd);
    if (f == NULL) return -1;
    KrNetShared* s = (KrNetShared*)atomic_load_explicit(&f->shared, memory_order_acquire);
    if (s == NULL) {
        kr_sys_lock(&f->lock); /* two tasks can do this at once with the same handle */
        s = (KrNetShared*)atomic_load(&f->shared);
        if (s == NULL) {
            s = (KrNetShared*)kr_xmalloc(sizeof(KrNetShared));
            memset(s, 0, sizeof(*s));
            atomic_init(&s->handles, 1);
            atomic_init(&s->readers, 1);
            kr_mutex_start(&s->turn.lock);
            atomic_store_explicit(&f->shared, s, memory_order_release);
        }
        kr_sys_unlock(&f->lock);
    }
    /* The caller has a handle, so it can't go away. */
    atomic_fetch_add(&s->readers, 1);
    atomic_fetch_add_explicit(&s->handles, 1, memory_order_relaxed);
    return fd;
}

/* Gives back a handle. Returns false if it was the last one, and then the caller closes the connection. */
KR_UNUSED static bool kr_net_let_go(int* fd) {
    KrNetShared* s = kr_net_shared(*fd);
    if (s == NULL) return false;
    atomic_fetch_sub(&s->readers, 1);
    if (atomic_fetch_sub(&s->handles, 1) > 1) {
        *fd = -1;
        return true;
    }
    atomic_store(&kr_poll_known(*fd)->shared, NULL);
    pthread_mutex_destroy(&s->turn.lock);
    kr_free(s, sizeof(*s));
    return false;
}

/* Ends the connection for all handles at once, in both directions. Whoever waits for something to read finds the end,
 * and writing is an error. What has been written before can get lost, because Linux resets the connection if the other
 * side sends anything after this. For a clean end there is `kr_net_end_writing`. */
KR_UNUSED static void kr_net_end(int fd) {
    if (fd >= 0) shutdown(fd, SHUT_RDWR); /* an error means that it has ended already */
}

/* Closes a connection or a listener at once. Tasks that still wait for it get EBADF. If there are other handles, this
 * only gives back this one. */
KR_UNUSED static void kr_net_close(int* fd) {
    if (!kr_net_let_go(fd)) kr_poll_close(fd);
}

/* ---- Making connections ---- */

KR_UNUSED static int kr_net_set(int fd, int level, int option, int value) {
    return setsockopt(fd, level, option, &value, sizeof(value)) == 0 ? 0 : errno;
}

/* Sets up a new socket: never wait, do not pass it on, and no SIGPIPE. */
KR_UNUSED static int kr_net_prepare(int fd, int family) {
    int err = 0;
    kr_poll_start(fd);
#if !defined(__linux__) /* there, these come with the socket and with each write */
    if (fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) err = errno;
    if (err == 0) err = kr_sys_no_wait(fd);
    if (err == 0) err = kr_net_set(fd, SOL_SOCKET, SO_NOSIGPIPE, 1);
#endif
    if (family == AF_UNIX) {
        kr_poll_set_local(fd);
    } else {
        /* Send small writes at once, without waiting for more. Not worth an error, and UDP
         * does not have this. */
        kr_net_set(fd, IPPROTO_TCP, TCP_NODELAY, 1);
    }
    return err;
}

/* `kind` is SOCK_STREAM or SOCK_DGRAM. */
KR_UNUSED static int kr_net_socket(int family, int kind, int* out) {
    kr_sys_more_files();
#if defined(__linux__)
    *out = socket(family, kind | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
#else
    *out = socket(family, kind, 0);
#endif
    if (*out < 0) return errno;
    int err = kr_net_prepare(*out, family);
    if (err != 0) kr_sys_close(out);
    return err;
}

KR_UNUSED static int kr_net_bind_at(const struct sockaddr* a, socklen_t len, bool only_v6, int kind, int* out) {
    int err = kr_net_socket(a->sa_family, kind, out);
    if (err != 0) return err;
    /* After a restart, old connections must not keep the port in use. UDP has none, and
     * there this would let two programs use one port. */
    if (kind == SOCK_STREAM) err = kr_net_set(*out, SOL_SOCKET, SO_REUSEADDR, 1);
    if (err == 0 && a->sa_family == AF_INET6) err = kr_net_set(*out, IPPROTO_IPV6, IPV6_V6ONLY, only_v6);
    if (err == 0 && bind(*out, a, len) != 0) err = errno;
    if (err == 0 && kind == SOCK_STREAM && listen(*out, SOMAXCONN) != 0) err = errno;
    if (err != 0) kr_sys_close(out);
    return err;
}

/* For `kr_net_listen` and `kr_net_udp_bind`. */
KR_UNUSED static int kr_net_bind(KrStrView host, uint16_t port, int kind, int* out) {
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
        int err = kr_net_bind_at((const struct sockaddr*)&v6, sizeof(v6), false, kind, out);
        /* Some computers and containers have no IPv6. */
        if (err != EAFNOSUPPORT && err != EADDRNOTAVAIL) return err;
        return kr_net_bind_at((const struct sockaddr*)&v4, sizeof(v4), false, kind, out);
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
        err = kr_net_bind_at((const struct sockaddr*)&v4, sizeof(v4), false, kind, out);
    } else if (use->ai_family == AF_INET6) {
        memcpy(&v6, use->ai_addr, sizeof(v6));
        v6.sin6_port = htons(port);
        err = kr_net_bind_at((const struct sockaddr*)&v6, sizeof(v6), true, kind, out);
    } else {
        err = KR_ERR_NO_ADDRESS;
    }
    freeaddrinfo(found);
    return err;
}

/* Listens on one address of this computer. "127.0.0.1" and "localhost" can only be
 * reached from this computer. An empty `host` means every address, both IPv4 and
 * IPv6. With port 0 the system chooses a free one.
 *
 * macOS lets two programs use one port if their addresses differ, such as
 * "127.0.0.1" and an empty one. The more exact address then gets the visitors. */
KR_UNUSED static int kr_net_listen(KrStrView host, uint16_t port, int* out) {
    return kr_net_bind(host, port, SOCK_STREAM, out);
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
            err = kr_net_prepare(fd, s.ss_family == AF_INET || s.ss_family == AF_INET6 ? AF_INET : AF_UNIX);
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
            err = timeout_ms == 0 ? ETIMEDOUT : kr_net_again(listener, POLLIN, limit, true, seen);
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
    int err = kr_net_socket(a->sa_family, SOCK_STREAM, out);
    if (err != 0) return err;
    if (connect(*out, a, len) != 0) err = errno;
    if (err == EINPROGRESS || err == EINTR) {
        err = kr_net_ready(*out, POLLOUT, limit, false);
        socklen_t size = sizeof(err);
        if (err == 0 && getsockopt(*out, SOL_SOCKET, SO_ERROR, &err, &size) != 0) err = errno;
    }
    if (err == 0 && a->sa_family != AF_UNIX) {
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

KR_UNUSED static int kr_net_connect_by(KrStrView host, uint16_t port, int64_t limit, int* out) {
    *out = -1;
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

/* Connects to a name or an address. The limit is for everything together: finding
 * the name and trying each of its addresses. */
KR_UNUSED static int kr_net_connect(KrStrView host, uint16_t port, int64_t timeout_ms, int* out) {
    return kr_net_connect_by(host, port, kr_time_limit(timeout_ms), out);
}

/* ---- Using a connection ---- */

/* There can be thousands of visitors who wait for their next request. If each of them also
 * waited for the pipe, they would all need the lock of its list. So only this one does, and
 * wakes up the others. */
KR_UNUSED static void kr_net_stop_all(void* why) {
    (void)why;
    kr_poll_stop_all();
}

/* After this, `kr_stop_asked` works as `stop` for the functions in events.h. If the program ends while tasks still
 * wait, the leak checker on Linux reports this one note: it is in a list that goes through the stacks of those tasks, and
 * the checker does not read them. */
KR_UNUSED static int kr_net_stop_reaches_all(void) {
    static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
    static atomic_bool done;
    if (atomic_load(&done)) return 0;
    int err = kr_stop_open();
    if (err != 0) return err;
    pthread_mutex_lock(&lock);
    if (!atomic_load(&done)) {
        int why = 0;
        err = kr_poll_note(kr_stop_pipe[0], KR_POLL_IN, KR_TIME_NEVER, NULL, false, KR_NOTE_LOOKS,
                           kr_net_stop_all, &why, sizeof(why));
        atomic_store(&done, err == 0);
    }
    pthread_mutex_unlock(&lock);
    return err;
}

/* `kr_net_wait` for a task. Most of the time there is nothing yet, and events.h knows that.
 * Then the only question to the system is the one at the end, whether there really is
 * something. A report can come late, when somebody has already read what it was about.
 * With `last`, one look is enough. */
KR_UNUSED static int kr_net_wait_in_task(int fd, int64_t limit, bool last) {
    struct pollfd p = {fd, POLLIN, 0};
    for (;;) {
        unsigned long long seen = kr_poll_state(fd);
        bool stops = kr_net_stopping();
        /* At the end something can be there that has not been reported yet. */
        bool looks = stops || last || !kr_poll_is_empty(seen);
        if (looks) {
            int there = kr_poll_peek(fd, KR_POLL_IN);
            if (there != 0) return there == KR_POLL_CLOSED ? EBADF : 0;
            if (stops) return KR_ERR_STOPPED;
            if (last) return ETIMEDOUT;
        }
        /* If this thread had to stop after the look, something can have arrived in time. So the last look
         * begins after the limit. */
        if (kr_time_left(limit) == 0) {
            last = true;
            continue;
        }
        switch (kr_poll_park(&p, 1, &seen, limit, &kr_stop_asked)) {
            case KR_POLL_LOOK:
            case KR_POLL_STOPPED: break;
            case KR_WAIT_TIMED_OUT: last = true; break;
            case KR_POLL_CLOSED: return EBADF;
            default: return kr_net_ready(fd, POLLIN, limit, true); /* it keeps the thread */
        }
    }
}

/* `kr_net_wait` with the moment when it ends. `now` only asks whether something is there. */
KR_UNUSED static int kr_net_wait_by(int fd, int64_t limit, bool now) {
    if (fd < 0) return EBADF; /* `poll` would skip it and wait */
    bool task = kr_task_here() != NULL;
    int err = task ? kr_net_stop_reaches_all() : kr_stop_open();
    if (err != 0) return err;
    return task ? kr_net_wait_in_task(fd, limit, now) : kr_net_ready(fd, POLLIN, limit, true);
}

/* Waits until there is something to read, or the other side has ended. Between two
 * requests this is the place to wait: if somebody asks the program to stop, it
 * returns KR_ERR_STOPPED, and nothing is lost. */
KR_UNUSED static int kr_net_wait(int fd, int64_t timeout_ms) {
    return kr_net_wait_by(fd, kr_time_limit(timeout_ms), timeout_ms == 0);
}

/* Nobody knows how much will arrive, so this first goes to a place that is large enough. It
 * cannot be on the stack of a task: there can be tens of thousands that wait, and each one
 * would keep this memory. So every worker has one. A task does not stop while it uses it. */
#define KR_NET_PART ((size_t)16384)
/* Many send 16 KB with a few bytes before them, such as the head of a message. One read takes both. */
#define KR_NET_MOST (KR_NET_PART + 1024u)

#if defined(__linux__)
#define KR_NET_FILES ((size_t)0)
#else
/* Over a Unix socket somebody can send open files with their bytes. On Linux, `read` leaves
 * them out. On a Mac it makes them files of this program, and tells nobody. So a visitor
 * could use up all files that the program may open. This closes them. There can be as many
 * as fit into 8 KB, which is what the system keeps for such a socket. */
#define KR_NET_FILES ((size_t)16384)

/* If only files came, without any bytes, that is not the end. Then the error is EINTR, and
 * the caller has to look at its time limit and try again. Otherwise somebody who sends more
 * and more of them could keep it here. */
KR_UNUSED static ssize_t kr_net_read_local(int fd, uint8_t* part, size_t most) {
    for (;;) {
        struct iovec to = {part, most};
        struct msghdr m;
        memset(&m, 0, sizeof(m));
        m.msg_iov = &to;
        m.msg_iovlen = 1;
        m.msg_control = part + KR_NET_MOST;
        m.msg_controllen = (socklen_t)KR_NET_FILES;
        ssize_t n = recvmsg(fd, &m, 0);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return n;
        struct cmsghdr* first = CMSG_FIRSTHDR(&m);
        for (struct cmsghdr* c = first; c != NULL; c = CMSG_NXTHDR(&m, c)) {
            if (c->cmsg_level != SOL_SOCKET || c->cmsg_type != SCM_RIGHTS) continue;
            for (size_t at = CMSG_LEN(0); at + sizeof(int) <= c->cmsg_len; at += sizeof(int)) {
                int file;
                memcpy(&file, (uint8_t*)c + at, sizeof(file));
                close(file);
            }
        }
        if (n > 0 || first == NULL) return n;
        errno = EINTR;
        return -1;
    }
}
#endif

static _Alignas(16) uint8_t kr_net_parts[KR_THREADS_MOST][KR_NET_MOST + KR_NET_FILES];

/* The first read asks for no more than this, unless the list has room for more. */
KR_UNUSED static size_t kr_net_part_of(size_t most) {
    size_t part = KR_NET_MOST < KR_SYS_MOST ? KR_NET_MOST : KR_SYS_MOST;
    return most < part ? most : part;
}

/* How many bytes have arrived and wait for the next read, at most `most`. */
KR_UNUSED static size_t kr_net_arrived(int fd, size_t most) {
    int n = 0;
    if (ioctl(fd, FIONREAD, &n) != 0 || n <= 0) return 0;
    return (size_t)n < most ? (size_t)n : most;
}

/* `to` can be NULL. Then it forgets what it reads. `more` is how many bytes are wanted after these. If this read gives
 * all it can, `more` becomes the number of those that have arrived, and the list gets the room for them too. */
KR_UNUSED static ssize_t kr_net_take_with(int fd, KrStr* to, size_t most, size_t* more, uint8_t* part) {
#if defined(__linux__)
    ssize_t n = kr_sys_read(fd, part, most);
#else
    ssize_t n = kr_poll_is_local(fd) ? kr_net_read_local(fd, part, most) : kr_sys_read(fd, part, most);
#endif
    if (n <= 0 || to == NULL) return n;
    if (KR_UNLIKELY(*more > 0 && (size_t)n == most)) {
        *more = kr_net_arrived(fd, *more);
        kr_text_reserve(to, (size_t)n + *more + 1u);
    }
    kr_text_add(to, (KrStrView){part, (size_t)n});
    return n;
}

/* For threads that are not workers. */
KR_UNUSED KR_NOINLINE static ssize_t kr_net_take_alone(int fd, KrStr* to, size_t most, size_t* more) {
    _Alignas(16) uint8_t part[KR_NET_MOST + KR_NET_FILES];
    return kr_net_take_with(fd, to, most, more, part);
}

/* `kr_net_take_with` with the memory of this worker. `most` is at most KR_NET_MOST. */
KR_UNUSED static ssize_t kr_net_take_more(int fd, KrStr* to, size_t most, size_t* more) {
    KrWorker* w = kr_worker_here();
    if (w == NULL) return kr_net_take_alone(fd, to, most, more);
    uint8_t* part = kr_net_parts[w - kr_workers];
    kr_order_take(part);
    ssize_t n = kr_net_take_with(fd, to, most, more, part);
    kr_order_give(part);
    return n;
}

/* Like `read`, but adds it to `to`. If that is NULL, it forgets what it reads. `most` is at most KR_NET_MOST. */
KR_UNUSED static ssize_t kr_net_take(int fd, KrStr* to, size_t most) {
    size_t more = 0;
    return kr_net_take_more(fd, to, most, &more);
}

/* From here on, asking how much there is costs less than a copy. What is smaller comes with one read anyway. */
#define KR_NET_LARGE KR_NET_MOST

/* Takes what has arrived, at most `most` bytes. If it returns less than `asked`, nothing is left.
 *
 * Most messages are small. Nobody knows that before, so they go through the memory of the worker, and the list gets
 * just the room it needs. That is a copy, so what comes after the first 17 KB goes straight to the list. So does
 * everything if the list has the room already, or if the last read of this connection was large. Then it first asks how
 * much there is. The list only grows with what is there, so the other side can't make it larger by only saying that a
 * lot will come, or by sending a lot once. */
KR_UNUSED static ssize_t kr_net_take_all(int fd, KrStr* to, size_t most, size_t* asked) {
    KrPollFile* f = kr_poll_known(fd);
    /* Only `kr_net_take` takes care of files that come with the bytes. */
    bool is_plain = KR_NET_FILES == 0 || f == NULL || !atomic_load(&f->local);
    bool was_large = f != NULL && atomic_load_explicit(&f->large, memory_order_relaxed);
    size_t want = kr_net_part_of(most);
    bool has_room = is_plain && to->cap - to->len >= want;
    if (KR_UNLIKELY(was_large) && is_plain && !has_room) {
        size_t there = kr_net_arrived(fd, most);
        if (there >= KR_NET_LARGE) {
            /* One more than there is, see below. */
            kr_text_reserve(to, there < most ? there + 1u : there);
            has_room = true;
        }
    }
    size_t more;
    ssize_t n;
    if (KR_LIKELY(!has_room)) {
        more = is_plain ? most - want : 0;
        n = kr_net_take_more(fd, to, want, &more);
    } else {
        size_t room = to->cap - to->len;
        want = most < room ? most : room;
        if (want > KR_SYS_MOST) want = KR_SYS_MOST;
        more = most - want;
        n = kr_sys_read(fd, to->ptr + to->len, want);
        if (n > 0) to->len += (size_t)n;
        if (n > 0 && (size_t)n == want && more > 0) more = kr_net_arrived(fd, more);
    }
    /* A read that finds nothing says nothing about the next message. */
    bool is_large = n > 0 ? (size_t)n >= KR_NET_LARGE : was_large;
    if (f != NULL && KR_UNLIKELY(is_large != was_large)) atomic_store_explicit(&f->large, is_large, memory_order_relaxed);
    *asked = want;
    if (KR_LIKELY(n <= 0 || (size_t)n < want || want == most || !is_plain)) return n;
    /* One more than there is, if so many are wanted. That shows whether anything is left, also if there is nothing. */
    size_t rest = more < most - want ? more + 1u : more;
    if (rest > KR_SYS_MOST) rest = KR_SYS_MOST;
    *asked += rest;
    if (more == 0) return n;
    kr_text_reserve(to, rest);
    ssize_t got = kr_sys_read(fd, to->ptr + to->len, rest);
    /* Somebody else with a handle can have been faster. Nothing else can go wrong as long as there are bytes. */
    if (got <= 0) return n;
    to->len += (size_t)got;
    return n + got;
}

/* Adds what has arrived to `to`, at most `most` bytes. It waits for the first byte,
 * but not for more. `got` is 0 when the other side sends nothing more. */
KR_UNUSED static int kr_net_read(int fd, KrStr* to, size_t most, int64_t timeout_ms, size_t* got) {
    int64_t limit = kr_time_limit(timeout_ms);
    *got = 0;
    if (most == 0) return EINVAL; /* 0 bytes would look like the end */
    const bool now = timeout_ms == 0;
    bool waited = now;
    for (;;) {
        KrNetSeen seen = kr_net_seen(fd, false);
        if (waited || !kr_poll_is_empty(seen.state[0])) {
            size_t asked;
            ssize_t n = kr_net_take_all(fd, to, most, &asked);
            if (n >= 0) {
                if (n > 0 && (size_t)n < asked) kr_poll_has_read(fd, seen.state[0], (size_t)n);
                *got = (size_t)n;
                return 0;
            }
            if (errno == EINTR) continue;
            if (errno != EAGAIN && errno != EWOULDBLOCK) return errno;
            kr_poll_has_read(fd, seen.state[0], SIZE_MAX);
            if (now) return ETIMEDOUT;
        }
        int err = kr_net_again(fd, POLLIN, limit, false, seen);
        if (err != 0) return err;
        waited = true;
    }
}

/* The same without waiting. `got` is -1 if nothing is there. The error of `kr_net_read` for that looks like the one of a
 * connection that has broken down. */
KR_UNUSED static int kr_net_read_now(int fd, KrStr* to, size_t most, int64_t* got) {
    if (most == 0) return EINVAL; /* 0 bytes would look like the end */
    KrNetSeen seen = kr_net_seen(fd, false);
    size_t asked;
    ssize_t n;
    do n = kr_net_take_all(fd, to, most, &asked);
    while (n < 0 && errno == EINTR);
    if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK) return errno;
    if (n < 0) kr_poll_has_read(fd, seen.state[0], SIZE_MAX);
    else if (n > 0 && (size_t)n < asked) kr_poll_has_read(fd, seen.state[0], (size_t)n);
    *got = n;
    return 0;
}

/* How many bytes the other side has not confirmed yet, or -1. For somebody who does not read, this stays the same as
 * soon as the system there is full. `fd` can be a connection that a parked visitor owns. */
KR_UNUSED static int64_t kr_net_unconfirmed(int fd) {
    int left = 0;
#if defined(__linux__)
    bool known = ioctl(fd, TIOCOUTQ, &left) == 0;
#else
    socklen_t size = sizeof(left);
    bool known = getsockopt(fd, SOL_SOCKET, SO_NWRITE, &left, &size) == 0;
#endif
    return known ? left : -1;
}

/* How long a write may take. The time starts again after `part` bytes.
 *
 * Linux only reports room when a third of all is free. Until the other side has taken so much, the
 * limit can be over. So a write also tries when nothing was reported:
 * - At the end of the limit, for somebody who has taken enough by then.
 * - Once early. After the first bytes, the system still moves some of them on to the other side by
 *   itself. If the last try were the first to find that room, the time would start again for
 *   somebody who reads nothing.
 * If the last try finds too little room, what has arrived since the early try decides. If the memory for connections is
 * short, Linux makes the room of each one smaller than what waits in it. Then somebody has to take up to 2 MB before
 * there is room for one more byte.
 *
 * The bytes are counted from 0 when the time starts, and again after the early try. If nobody reads,
 * macOS still takes some more about 5 seconds after the others. Mostly that is less than 16 KB, but
 * together with earlier ones it could be enough for a part. For a few connections it is about 1 MB at
 * once. Then the time starts again, so on macOS somebody who reads nothing can stay about 5 seconds
 * longer than the limit. A server in Rust gets these bytes too, and nothing tells them from those of
 * somebody who reads. */
typedef struct KrNetPace {
    int64_t timeout_ms;
    int64_t limit;
    int64_t early; /* when to try early, or KR_TIME_NEVER */
    size_t part;
    size_t since;    /* bytes that count for the next part */
    int64_t waiting; /* what had not arrived at the early try, or -1 */
} KrNetPace;

#define KR_NET_EARLY_MS 1000 /* or a tenth of the limit, if that is less */

KR_UNUSED static void kr_net_pace_start(KrNetPace* pace) {
    int64_t tenth = pace->timeout_ms / 10;
    bool starts_again = pace->timeout_ms > 0 && pace->part < SIZE_MAX;
    pace->limit = kr_time_limit(pace->timeout_ms);
    pace->early = starts_again ? kr_time_limit(tenth < KR_NET_EARLY_MS ? tenth : KR_NET_EARLY_MS) : KR_TIME_NEVER;
}

KR_UNUSED static KrNetPace kr_net_pace(size_t part, int64_t timeout_ms) {
    KrNetPace pace = {.timeout_ms = timeout_ms, .part = part, .waiting = -1};
    kr_net_pace_start(&pace);
    return pace;
}

KR_UNUSED static void kr_net_pace_sent(KrNetPace* pace, size_t len) {
    pace->since += len;
    if (pace->since < pace->part) return;
    pace->since = 0;
    kr_net_pace_start(pace);
}

KR_UNUSED static void kr_net_pace_tried(KrNetPace* pace, int fd) {
    /* If this program is late, the other side still gets all the time after the early try. */
    int64_t late = kr_time_timer_ns() - pace->early;
    pace->limit = pace->limit > KR_TIME_NEVER - late ? KR_TIME_NEVER : pace->limit + late;
    pace->early = KR_TIME_NEVER;
    pace->since = 0;
    pace->waiting = kr_net_unconfirmed(fd);
}

/* The limit is over, and the last try has not sent a whole part. Does the time start again anyway? */
KR_UNUSED static bool kr_net_pace_goes_on(KrNetPace* pace, int fd) {
    if (pace->early != KR_TIME_NEVER) {
        /* This program is so late that there was no early try. So nobody knows yet whether the other side reads. */
        kr_net_pace_tried(pace, fd);
        pace->limit = kr_time_limit(pace->timeout_ms);
        return true;
    }
    int64_t waiting = pace->waiting < 0 ? -1 : kr_net_unconfirmed(fd);
    int64_t arrived = pace->waiting + (int64_t)pace->since - waiting;
    if (waiting < 0 || arrived < 0 || (size_t)arrived < pace->part) return false;
    pace->since = 0;
    kr_net_pace_start(pace);
    return true;
}

/* Until when to wait for room before the next try. */
KR_UNUSED static int64_t kr_net_pace_next(KrNetPace* pace, int fd) {
    if (kr_time_left(pace->early) == 0) {
        if (kr_time_left(pace->limit) == 0) kr_net_pace_goes_on(pace, fd);
        else kr_net_pace_tried(pace, fd);
    }
    return pace->early < pace->limit ? pace->early : pace->limit;
}

/* What is left of two texts after their first `done` bytes, the part in `first` and the part in
 * `rest`. Together they are at most `most` bytes. */
KR_UNUSED static void kr_net_left(KrStrView* first, KrStrView* rest, size_t done, size_t most) {
    size_t a = done < first->len ? done : first->len;
    size_t b = done - a;
    if (a > 0) *first = (KrStrView){first->ptr + a, first->len - a}; /* an empty text can be NULL */
    if (b > 0) *rest = (KrStrView){rest->ptr + b, rest->len - b};
    if (first->len > most) first->len = most;
    if (rest->len > most - first->len) rest->len = most - first->len;
}

/* A small head and its small content go out as one text, because this copy costs less than `sendmsg`. */
#define KR_NET_SMALL ((size_t)1024)

/* Sends as much of both texts as there is room for, like `send`. One of them can be empty. */
KR_UNUSED static ssize_t kr_net_send(int fd, KrStrView first, KrStrView rest) {
#if defined(__linux__)
    const int flags = MSG_NOSIGNAL;
#else
    const int flags = 0;
#endif
    /* For a single text, the system has less to do with `send`. */
    if (rest.len == 0) return send(fd, first.ptr, first.len, flags);
    if (first.len == 0) return send(fd, rest.ptr, rest.len, flags);
    KrWorker* w = kr_worker_here();
    if (w != NULL && first.len <= KR_NET_SMALL && rest.len <= KR_NET_SMALL - first.len) {
        uint8_t* one = kr_net_parts[w - kr_workers];
        kr_order_take(one);
        memcpy(one, first.ptr, first.len);
        memcpy(one + first.len, rest.ptr, rest.len);
        ssize_t n = send(fd, one, first.len + rest.len, flags);
        kr_order_give(one);
        return n;
    }
    struct iovec both[2] = {{(void*)(uintptr_t)first.ptr, first.len}, {(void*)(uintptr_t)rest.ptr, rest.len}};
    struct msghdr message = {.msg_iov = both, .msg_iovlen = 2};
    return sendmsg(fd, &message, flags);
}

/* Sends as much of both texts as there is room for, without waiting. `sent` is how many bytes that
 * were. 0 means that there is no room, see `kr_net_park_to_write`. After an error the connection is
 * of no more use. It returns KR_ERR_WRITING if another handle is writing. */
KR_UNUSED static int kr_net_write_some(int fd, KrStrView first, KrStrView rest, size_t* sent) {
    *sent = 0;
    kr_net_left(&first, &rest, 0, KR_SYS_MOST);
    if (first.len == 0 && rest.len == 0) return 0;
    KrNetShared* s = kr_net_shared(fd);
    KrMutex turn = {s == NULL ? NULL : &s->turn};
    if (s != NULL && !kr_mutex_try(turn)) return KR_ERR_WRITING;
    int err = s == NULL ? 0 : s->failed;
    if (err == 0) {
        ssize_t n;
        do n = kr_net_send(fd, first, rest);
        while (n < 0 && errno == EINTR);
        if (n >= 0) *sent = (size_t)n;
        else if (errno != EAGAIN && errno != EWOULDBLOCK) err = errno;
    }
    if (s != NULL) {
        s->failed = err;
        kr_mutex_unlock(turn);
    }
    return err;
}

/* `kr_net_write_parts` for the only one who writes. */
KR_UNUSED static int kr_net_write_now(int fd, KrStrView first, KrStrView rest, size_t part, int64_t timeout_ms) {
    KrNetPace pace = kr_net_pace(part, timeout_ms);
    const size_t all = first.len + rest.len;
    size_t done = 0;
    bool last = timeout_ms == 0; /* this try began after the limit */
    while (done < all) {
        KrStrView a = first;
        KrStrView b = rest;
        kr_net_left(&a, &b, done, KR_SYS_MOST);
        KrNetSeen seen = kr_net_seen(fd, false);
        ssize_t n = kr_net_send(fd, a, b);
        int failed = n < 0 ? errno : 0;
        if (failed != 0 && failed != EAGAIN && failed != EWOULDBLOCK && failed != EINTR) return failed;
        if (n > 0) {
            done += (size_t)n;
            kr_net_pace_sent(&pace, (size_t)n);
        }
        if (done == all) break;
        /* Look at the clock after every step, so somebody who reads a little at a time
         * cannot get past the limit. There can be room since the try, so the last one begins after the limit. */
        bool late = kr_time_left(pace.limit) == 0;
        if (late && last) {
            if (!kr_net_pace_goes_on(&pace, fd)) return ETIMEDOUT;
            late = false;
        }
        last = late;
        /* If the system took less than it got, there is no more room. */
        if (late || failed == EINTR || (n >= 0 && (size_t)n == a.len + b.len)) continue;
        int64_t until = kr_net_pace_next(&pace, fd);
        int err = kr_net_again(fd, POLLOUT, until, false, seen);
        if (err != 0 && err != ETIMEDOUT) return err; /* after the time it tries, see KrNetPace */
        last = err == ETIMEDOUT && until == pace.limit;
    }
    return 0;
}

/* Writes `first` and then `rest`, in as few system calls as possible. The time starts again after
 * every `part` bytes. So somebody who reads slowly has enough time for a large text, but has to
 * take at least `part` bytes within the limit. What goes out before the early try only counts if it is
 * a whole part, see KrNetPace. The system of the other side can report in steps of up to about 400 KB
 * what has been read, so the limit has to be long enough for that. After an error, some of it may have
 * been sent, so the connection is of no more use. If another handle is writing, this first waits for its
 * end, and the limit starts after that. */
KR_UNUSED static int kr_net_write_parts(int fd, KrStrView first, KrStrView rest, size_t part, int64_t timeout_ms) {
    if (part == 0) return EINVAL;
    KrNetShared* s = kr_net_shared(fd);
    if (s == NULL) return kr_net_write_now(fd, first, rest, part, timeout_ms);
    KrMutex turn = {&s->turn};
    kr_mutex_lock(turn);
    int err = s->failed;
    if (err == 0) err = kr_net_write_now(fd, first, rest, part, timeout_ms);
    s->failed = err;
    kr_mutex_unlock(turn);
    return err;
}

/* The same for one text, and the limit is for all of it. */
KR_UNUSED static int kr_net_write(int fd, KrStrView data, int64_t timeout_ms) {
    return kr_net_write_parts(fd, data, (KrStrView){NULL, 0}, SIZE_MAX, timeout_ms);
}

/* Tells the other side that nothing more will come. Reading still works. If another handle is writing, this first waits
 * for its end. */
KR_UNUSED static int kr_net_end_writing(int fd) {
    KrNetShared* s = kr_net_shared(fd);
    if (s == NULL) return shutdown(fd, SHUT_WR) == 0 ? 0 : errno;
    KrMutex turn = {&s->turn};
    kr_mutex_lock(turn);
    int err = shutdown(fd, SHUT_WR) == 0 ? 0 : errno;
    s->failed = EPIPE;
    kr_mutex_unlock(turn);
    return err;
}

KR_UNUSED static void kr_net_finish_last(int* fd, int64_t limit) {
    /* On macOS this is ENOTCONN if the program has ended writing before. The other side can still be
     * there, and reading finds that out. */
    int err = kr_net_end_writing(*fd);
    bool more = err == 0 || err == ENOTCONN;
    /* What has already arrived is taken away without any time left too, because `close` with something unread throws away
     * all that is still on its way to them, also the end. But only 16 parts, so nobody can hold us here. With a limit of 0
     * this never waits. */
    int parts = 16;
    while (more) {
        bool late = kr_time_left(limit) == 0;
        if (late && parts == 0) break;
        if (parts > 0) parts--;
        KrNetSeen seen = kr_net_seen(*fd, false);
        ssize_t n = kr_net_take(*fd, NULL, KR_NET_PART);
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            more = !late && kr_net_again(*fd, POLLIN, limit, false, seen) == 0;
        } else {
            more = n > 0 || (n < 0 && errno == EINTR);
        }
    }
    kr_net_close(fd);
}

KR_UNUSED static void kr_net_finish_by(int* fd, int64_t limit) {
    if (!kr_net_let_go(fd)) kr_net_finish_last(fd, limit);
}

/* Closes a connection so that the other side can still read all that was written. If
 * something it sent has not been read, a plain `kr_net_close` makes the system throw
 * away what is still on its way to them. So this first reads until they are done, but
 * not longer than the limit. If there are other handles, this only gives back this one, and
 * doesn't even look at the clock, which takes longer than all the rest. */
KR_UNUSED static void kr_net_finish(int* fd, int64_t timeout_ms) {
    if (!kr_net_let_go(fd)) kr_net_finish_last(fd, kr_time_limit(timeout_ms));
}

/* ---- Quiet visitors ---- */

/* For `kr_net_park` below, and for tls.h. */
KR_UNUSED static int kr_net_park_by(int fd, unsigned what, int64_t limit, KrNoteLooks looks,
                                    void (*run)(void* args), const void* args, size_t size) {
    _Static_assert(KR_NOTE_STOPPED == KR_ERR_STOPPED, "the same number for stopping");
    if (size < sizeof(int)) kr_fatal("the arguments have to start with a number");
    int err = kr_net_stop_reaches_all();
    if (err != 0) return err;
    return kr_poll_note(fd, what, limit, &kr_stop_asked, true, looks, run, args, size);
}

/* For a visitor who may say nothing for a long time. Until something arrives there is no
 * task, so this one should end now. Then `run` starts in a new task, with a copy of these
 * bytes, as for `kr_spawn`. `args` has to start with an `int`, which says why it starts:
 *
 * - 0: there is something to read. That can also be the end, or an error.
 * - ETIMEDOUT: nothing has arrived for `timeout_ms`.
 * - KR_ERR_STOPPED: the program should stop. It also starts at once if it was already asked
 *   to.
 * - EBADF: somebody has closed the connection here.
 *
 * It always starts exactly once, and `kr_tasks_wait` waits for it. So a server that stops
 * can drop all arguments.
 *
 * Returns 0. After any other number nothing will start, and the arguments and the connection
 * still belong to the caller.
 *
 * Everything that has been read has to be used before this. It only knows about what has not
 * been read. */
KR_UNUSED static int kr_net_park(int fd, int64_t timeout_ms, void (*run)(void* args), const void* args,
                                 size_t size) {
    return kr_net_park_by(fd, KR_POLL_IN, kr_time_limit(timeout_ms), KR_NOTE_LOOKS, run, args, size);
}

/* The same for a `run` that first reads without waiting, and parks again if nothing is there. So it needs one call to
 * the system less. */
KR_UNUSED static int kr_net_park_to_try(int fd, int64_t timeout_ms, void (*run)(void* args), const void* args,
                                        size_t size) {
    return kr_net_park_by(fd, KR_POLL_IN, kr_time_limit(timeout_ms), KR_NOTE_TRIES, run, args, size);
}

/* The same as `kr_net_park` for a visitor who does not read, after `kr_net_write_some` found no more room. 0 means
 * that there is room now, or an error. If the other side only says that it sends nothing more, that
 * is no reason, because it can still read.
 *
 * Linux only reports room when a third of all is free. So after the limit, there can be room too. */
KR_UNUSED static int kr_net_park_to_write(int fd, int64_t timeout_ms, void (*run)(void* args),
                                          const void* args, size_t size) {
    return kr_net_park_by(fd, KR_POLL_OUT, kr_time_limit(timeout_ms), KR_NOTE_LOOKS, run, args, size);
}

/* ---- Connections inside this computer ----
 *
 * A Unix socket has a path instead of a port. The rights of the file and its folder say
 * who may connect. `kr_net_read`, `kr_net_write`, `kr_net_finish` and the others work as
 * for TCP. A path has at most 103 bytes on macOS and 107 on Linux. */

KR_UNUSED static int kr_net_unix_name(KrStrView path, struct sockaddr_un* out) {
    memset(out, 0, sizeof(*out));
    out->sun_family = AF_UNIX;
    if (path.len == 0) return ENOENT;
    if (memchr(path.ptr, 0, path.len) != NULL) return KR_ERR_ZERO_BYTE;
    if (path.len >= sizeof(out->sun_path)) return ENAMETOOLONG;
    memcpy(out->sun_path, path.ptr, path.len);
    return 0;
}

/* Asks who has this path, without a visit that the server could see. A socket of another
 * kind cannot connect. The error is EPROTOTYPE if a server has the path, also while it
 * starts or while too many visitors wait. It is ECONNREFUSED if nobody has it. */
KR_UNUSED static int kr_net_unix_ask(const struct sockaddr_un* a) {
    int fd;
    int err = kr_net_socket(AF_UNIX, SOCK_DGRAM, &fd);
    if (err != 0) return err;
    if (connect(fd, (const struct sockaddr*)a, sizeof(*a)) != 0) err = errno;
    kr_sys_close(&fd);
    return err;
}

/* Only one program at a time may replace a file in this folder. Otherwise two servers that
 * start together could remove each other's. If a program keeps the folder for longer than
 * a second, or the system cannot do this, it goes on without. */
KR_UNUSED static int kr_net_unix_lock(const struct sockaddr_un* a) {
    char folder[sizeof(a->sun_path)] = ".";
    const char* last = strrchr(a->sun_path, '/');
    if (last != NULL) {
        size_t len = last == a->sun_path ? 1u : (size_t)(last - a->sun_path);
        memcpy(folder, a->sun_path, len);
        folder[len] = 0;
    }
    int fd = open(folder, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) return fd;
    int64_t limit = kr_time_limit(1000);
    while (flock(fd, LOCK_EX | LOCK_NB) != 0) {
        if ((errno != EWOULDBLOCK && errno != EINTR) || kr_time_left(limit) == 0) break;
        kr_task_sleep_ms(1);
    }
    return fd;
}

/* Makes the file and listens. The file stays after `kr_net_close`, and also if the program
 * is stopped by force. So if nobody uses it any more, the next call replaces it. If
 * a server still has it, or it is no socket, the error is EADDRINUSE. */
KR_UNUSED static int kr_net_unix_listen(KrStrView path, int* out) {
    *out = -1;
    struct sockaddr_un a;
    int err = kr_net_unix_name(path, &a);
    if (err != 0) return err;
    err = kr_net_socket(AF_UNIX, SOCK_STREAM, out);
    if (err != 0) return err;
    int folder = kr_net_unix_lock(&a);
    if (bind(*out, (const struct sockaddr*)&a, sizeof(a)) != 0) err = errno;
    struct stat st;
    if (err == EADDRINUSE && lstat(a.sun_path, &st) == 0 && S_ISSOCK(st.st_mode) &&
        kr_net_unix_ask(&a) == ECONNREFUSED) {
        err = unlink(a.sun_path) == 0 ? 0 : errno;
        if (err == 0 && bind(*out, (const struct sockaddr*)&a, sizeof(a)) != 0) err = errno;
    }
    if (err == 0 && listen(*out, SOMAXCONN) != 0) err = errno;
    if (err != 0) kr_sys_close(out);
    kr_sys_close(&folder);
    return err;
}

/* Like `kr_net_accept`, but a visitor has no address. */
KR_UNUSED static int kr_net_unix_accept(int listener, int64_t timeout_ms, int* out) {
    KrNetAddress from;
    return kr_net_accept(listener, timeout_ms, out, &from);
}

/* While too many visitors wait for the server, or it is just starting, this waits too. The
 * system does not say when that is over, so it tries again now and then. */
KR_UNUSED static int kr_net_unix_connect(KrStrView path, int64_t timeout_ms, int* out) {
    *out = -1;
    struct sockaddr_un a;
    int err = kr_net_unix_name(path, &a);
    if (err != 0) return err;
    int64_t limit = kr_time_limit(timeout_ms);
    for (int64_t pause = 1;; pause = pause < 16 ? pause * 2 : pause) {
        err = kr_net_connect_to((const struct sockaddr*)&a, sizeof(a), limit, out);
        /* With too many, Linux says EAGAIN, and macOS that nobody listens. */
        bool again = err == EAGAIN || (err == ECONNREFUSED && kr_net_unix_ask(&a) == EPROTOTYPE);
        if (!again) return err;
        int64_t left = kr_time_left(limit);
        if (left == 0) return ETIMEDOUT;
        kr_task_sleep_ms(left < pause * 1000000 ? left / 1000000 + 1 : pause);
    }
}

/* ---- Messages over UDP ----
 *
 * Each message arrives whole or not at all. Some never arrive, some arrive twice, or in
 * another order, and nobody is told. `kr_net_own_address`, `kr_net_wait` and
 * `kr_net_close` work as for TCP. */

/* The most bytes in one message over IPv4. Over the internet, more than about 1,200 can
 * get lost on the way. */
#define KR_NET_UDP_MOST ((size_t)65507)

/* Receives messages at this address, and can send too. `host` and `port` are as for
 * `kr_net_listen`. Somebody who only sends and gets answers uses "" and 0. */
KR_UNUSED static int kr_net_udp_bind(KrStrView host, uint16_t port, int* out) {
    int err = kr_net_bind(host, port, SOCK_DGRAM, out);
#if defined(__APPLE__)
    /* Otherwise the most is 9,216 bytes. */
    if (err == 0) err = kr_net_set(*out, SOL_SOCKET, SO_SNDBUF, 65535);
    if (err != 0) kr_sys_close(out);
#endif
    return err;
}

KR_UNUSED static int kr_net_udp_send_by(int fd, KrStrView data, const KrNetAddress* to, int64_t limit, bool now) {
    if (data.len > KR_NET_UDP_MOST) return EMSGSIZE;
    struct sockaddr_in v4;
    struct sockaddr_in6 v6;
    memset(&v4, 0, sizeof(v4));
    memset(&v6, 0, sizeof(v6));
    v4.sin_family = AF_INET;
    v4.sin_port = htons(to->port);
    memcpy(&v4.sin_addr, to->ip, 4);
    v6.sin6_family = AF_INET6;
    v6.sin6_port = htons(to->port);
    v6.sin6_scope_id = to->scope;
    memcpy(&v6.sin6_addr, to->ip, 16);
    bool use_v6 = to->v6;
#if defined(__linux__)
    const int flags = MSG_NOSIGNAL;
#else
    const int flags = 0;
    struct sockaddr_storage own;
    socklen_t own_len = sizeof(own);
    if (!use_v6) {
        /* A socket for both kinds wants an IPv4 address as ::ffff:1.2.3.4. */
        if (getsockname(fd, (struct sockaddr*)&own, &own_len) != 0) return errno;
        use_v6 = own.ss_family == AF_INET6;
    }
    if (use_v6 && !to->v6) {
        memset(&v6.sin6_addr, 0, 10);
        memset((uint8_t*)&v6.sin6_addr + 10, 0xff, 2);
        memcpy((uint8_t*)&v6.sin6_addr + 12, to->ip, 4);
    }
#endif
    const struct sockaddr* a = use_v6 ? (const struct sockaddr*)&v6 : (const struct sockaddr*)&v4;
    socklen_t len = use_v6 ? sizeof(v6) : sizeof(v4);
    for (;;) {
        KrNetSeen seen = kr_net_seen(fd, false);
        if (sendto(fd, data.ptr, data.len, flags, a, len) >= 0) return 0;
        if (errno == EAGAIN || errno == EWOULDBLOCK) {
            int err = now ? ETIMEDOUT : kr_net_again(fd, POLLOUT, limit, false, seen);
            if (err != 0) return err;
        } else if (errno == ENOBUFS) {
            /* Too much is on its way to the network. The system does not say when that is
             * over. */
            if (kr_time_left(limit) == 0) return ETIMEDOUT;
            kr_task_sleep_ms(1);
        } else if (errno != EINTR) {
            return errno;
        }
    }
}

/* Sends one message to an address from `kr_net_udp_recv_from`, such as an answer. */
KR_UNUSED static int kr_net_udp_send(int fd, KrStrView data, const KrNetAddress* to, int64_t timeout_ms) {
    return kr_net_udp_send_by(fd, data, to, kr_time_limit(timeout_ms), timeout_ms == 0);
}

/* Sends one message to a name or an address. 0 only means that it is on its way. A name
 * can have more than one address, and nobody says which one works. So this uses IPv4
 * first, as `kr_net_listen` does, and the others only if the system cannot send there. */
KR_UNUSED static int kr_net_udp_send_to(int fd, KrStrView data, KrStrView host, uint16_t port, int64_t timeout_ms) {
    int64_t limit = kr_time_limit(timeout_ms);
    struct addrinfo* found;
    int err = kr_net_find(host, limit, &found);
    if (err != 0) return err;
    bool sent = false;
    err = KR_ERR_NO_ADDRESS;
    for (int round = 0; round < 2 && !sent; round++) {
        for (const struct addrinfo* a = found; a != NULL && !sent; a = a->ai_next) {
            struct sockaddr_storage s;
            if (a->ai_family != (round == 0 ? AF_INET : AF_INET6) || a->ai_addrlen > sizeof(s)) continue;
            memset(&s, 0, sizeof(s));
            memcpy(&s, a->ai_addr, a->ai_addrlen);
            KrNetAddress to = kr_net_address(&s);
            to.port = port;
            int failed = kr_net_udp_send_by(fd, data, &to, limit, timeout_ms == 0);
            sent = failed == 0;
            if (err == KR_ERR_NO_ADDRESS) err = failed;
        }
    }
    freeaddrinfo(found);
    return sent ? 0 : err;
}

typedef struct KrNetFrom {
    struct sockaddr_storage address;
    socklen_t len;
} KrNetFrom;

KR_UNUSED static ssize_t kr_net_udp_take_with(int fd, size_t room, KrStr* out, KrNetFrom* from, uint8_t* part) {
    ssize_t n = recvfrom(fd, part, room, 0, (struct sockaddr*)&from->address, &from->len);
    if (n > 0) kr_text_add(out, (KrStrView){part, (size_t)n});
    return n;
}

/* For threads that are not workers. */
KR_UNUSED KR_NOINLINE static ssize_t kr_net_udp_take_alone(int fd, size_t room, KrStr* out, KrNetFrom* from) {
    uint8_t part[KR_NET_PART];
    return kr_net_udp_take_with(fd, room, out, from, part);
}

/* Takes a message of at most KR_NET_PART bytes. Like `kr_net_take`, it uses the memory of the
 * worker, so a task that waits does not keep any. */
KR_UNUSED static ssize_t kr_net_udp_take(int fd, size_t room, KrStr* out, KrNetFrom* from) {
    KrWorker* w = kr_worker_here();
    if (w == NULL) return kr_net_udp_take_alone(fd, room, out, from);
    uint8_t* part = kr_net_parts[w - kr_workers];
    kr_order_take(part);
    ssize_t n = kr_net_udp_take_with(fd, room, out, from, part);
    kr_order_give(part);
    return n;
}

/* Waits for the next message, which can be empty, and gives a copy of it. If it has more
 * than `most` bytes, it is lost, and the error is KR_ERR_TOO_LARGE.
 *
 * A server sets `stops`. Then this returns KR_ERR_STOPPED if somebody asks the program to
 * stop, like `kr_net_accept`. Without it, a task can still get the answer that it waits
 * for. */
KR_UNUSED static int kr_net_udp_recv_from(int fd, size_t most, int64_t timeout_ms, bool stops, KrStr* out,
                                          KrNetAddress* from) {
    KrStr got = {NULL, 0, 0};
    *out = got;
    memset(from, 0, sizeof(*from));
    if (most > KR_NET_UDP_MOST) most = KR_NET_UDP_MOST;
    size_t room = most + 1u; /* the one byte more finds out if it is too long */
    bool small = room <= KR_NET_PART;
    if (!small) kr_text_reserve(&got, room);
    int64_t limit = kr_time_limit(timeout_ms);
    int err = stops ? kr_stop_open() : 0;
    while (err == 0) {
        KrNetSeen seen = kr_net_seen(fd, stops);
        if (stops && kr_net_stopping()) {
            err = KR_ERR_STOPPED;
            break;
        }
        KrNetFrom sender;
        memset(&sender, 0, sizeof(sender));
        sender.len = sizeof(sender.address);
        ssize_t n = small ? kr_net_udp_take(fd, room, &got, &sender)
                          : recvfrom(fd, got.ptr, room, 0, (struct sockaddr*)&sender.address, &sender.len);
        if (n >= 0) {
            *from = kr_net_address(&sender.address);
            got.len = (size_t)n;
            if (got.len > most) err = KR_ERR_TOO_LARGE;
            else *out = kr_str_from_view(kr_str_as_view(&got));
            break;
        }
        if (errno == EAGAIN || errno == EWOULDBLOCK) {
            err = timeout_ms == 0 ? ETIMEDOUT : kr_net_again(fd, POLLIN, limit, stops, seen);
        } else if (errno != EINTR) {
            err = errno;
        }
    }
    kr_str_drop(&got);
    return err;
}

#endif
