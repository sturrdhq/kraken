#ifndef KRAKEN_WRITER_H
#define KRAKEN_WRITER_H

/* ============================================================================
 * Output that is collected, for `os.output()`
 * ============================================================================
 *
 * A write only copies its bytes and then tells the new length. It needs no lock, because only the
 * owner ever changes the text or the length. Another task can hand over what is there: for the end
 * of the program, or for a `print` if it had the writer before. It holds the lock, changes nothing
 * but `sent`, and the owner goes on behind it. The owner needs the lock to move the text.
 *
 * Locks are always taken in this order: the output, the error output, the list, one writer. */

#include <poll.h>
#include <signal.h>
#include <sys/uio.h>
#include <time.h>

/* A writer that gets more than the first number of bytes gets a larger room, once. */
#ifndef KR_WRITER_ROOM
#define KR_WRITER_FIRST ((size_t)8u << 10)
#define KR_WRITER_ROOM ((size_t)64u << 10)
#endif

typedef struct KrWriter {
    uint8_t* text;            /* NULL until the first write */
    size_t cap;
    size_t room;              /* the same as `cap`, or 0 after an error, so that no write is quick then */
    size_t used;              /* the length, only for the owner. Reading `len` again right after a write is slow on ARM */
    _Atomic(size_t) len;      /* the same for all others */
    _Atomic(uintptr_t) place; /* where on a stack the last write was, see `kr_writer_is_mine` */
    size_t sent;              /* so many bytes are out already, but still in the text */
    int fd;
    int err;                  /* the first error. After it, nothing more is written */
    bool told;                /* the program knows about the error */
    bool held;                /* the end of the program has the lock */
    struct KrWriter* before;
    struct KrWriter* next;
    pthread_mutex_t lock;     /* for `text`, `sent` and `err`, and whenever the length gets smaller */
} KrWriter;

/* All open writers, the oldest one first. */
static struct {
    pthread_mutex_t lock;
    KrWriter* first;
    KrWriter* last;
    atomic_size_t count;
    atomic_bool failed; /* there was an error that the program doesn't know about */
    atomic_bool over;   /* the end of the program has written everything */
} kr_writers = {.lock = PTHREAD_MUTEX_INITIALIZER};

/* Whether the last write was on the stack that runs this code, so in this task. That costs a write nothing but storing an
 * address. If the writer has gone to another task that hasn't written yet, it still seems to be mine, which does no harm. */
#if defined(KR_TASKS)
KR_UNUSED static inline void kr_writer_used(KrWriter* w) {
    atomic_store_explicit(&w->place, (uintptr_t)__builtin_frame_address(0), memory_order_relaxed);
}

typedef struct KrWriterStack {
    uintptr_t low, high;
} KrWriterStack;

KR_UNUSED static KrWriterStack kr_writer_stack(void) {
    KrWriterStack s;
    kr_stack_guard_own(&s.low, &s.high);
    if (s.low != 0) return s;
    /* A sanitizer finds a full stack by itself, so nobody knows where the stack of a thread is. */
    const KrTask* t = kr_task_here();
    if (t == NULL) t = kr_task_below();
    if (t != NULL) return (KrWriterStack){(uintptr_t)t->low, (uintptr_t)t->low + KR_TASK_STACK};
    uintptr_t here = (uintptr_t)__builtin_frame_address(0);
    return (KrWriterStack){here - KR_TASK_STACK / 2u, here + KR_TASK_STACK / 2u};
}

KR_UNUSED static bool kr_writer_is_mine(KrWriter* w, KrWriterStack s) {
    uintptr_t place = atomic_load_explicit(&w->place, memory_order_relaxed);
    return place >= s.low && place < s.high;
}
#else
typedef int KrWriterStack;
#define kr_writer_used(w) ((void)0)
#define kr_writer_stack() 0
#define kr_writer_is_mine(w, s) ((void)(s), true)
#endif

/* The length up to the end of the last line. It looks at 64 bytes at a time, because bytes that are no text can have a
 * very long line. */
KR_UNUSED static size_t kr_writer_lines(const uint8_t* text, size_t len) {
    while (len >= 64u) {
        uint8_t any = 0;
        for (size_t i = len - 64u; i < len; i++) any |= text[i] == '\n';
        if (any) break;
        len -= 64u;
    }
    while (len > 0 && text[len - 1u] != '\n') len--;
    return len;
}

/* The program at the other end of the pipe is gone. The system ends this program then, without a message. Here that also
 * happens if whoever started it has switched that off, or a program that never stops writing would run forever. */
KR_UNUSED KR_COLD static void kr_writer_pipe_closed(void) {
    struct sigaction normal;
    memset(&normal, 0, sizeof(normal));
    normal.sa_handler = SIG_DFL;
    sigaction(SIGPIPE, &normal, NULL);
    sigset_t pipe;
    sigemptyset(&pipe);
    sigaddset(&pipe, SIGPIPE);
    pthread_sigmask(SIG_UNBLOCK, &pipe, NULL);
    raise(SIGPIPE);
}

/* Writes both texts, one right after the other. Returns 0 or an error. */
KR_UNUSED static int kr_writer_send(int fd, KrStrView first, KrStrView second) {
    while (first.len + second.len > 0) {
        if (first.len == 0) {
            first = second;
            second.len = 0;
        }
        struct iovec parts[2] = {{(void*)(uintptr_t)first.ptr, first.len}, {(void*)(uintptr_t)second.ptr, second.len}};
        ssize_t n = second.len == 0 || first.len + second.len > KR_SYS_MOST ? kr_sys_write(fd, first.ptr, first.len)
                                                                            : writev(fd, parts, 2);
        if (n < 0) {
            int err = errno;
            if (err == EINTR) continue;
            if (err == EAGAIN || err == EWOULDBLOCK) {
                /* Somebody has set the pipe so that it never waits. */
                struct pollfd room = {fd, POLLOUT, 0};
                /* A few files can't be asked. */
                if (poll(&room, 1, -1) > 0 && (room.revents & POLLNVAL) != 0) nanosleep(&(struct timespec){0, 1000000}, NULL);
                continue;
            }
            /* There never was an output, so nobody misses anything. The same for `print`. */
            if (err == EBADF && (fd == STDOUT_FILENO || fd == STDERR_FILENO)) return 0;
            return err;
        }
        if (n == 0) return EIO; /* it would never end */
        size_t sent = (size_t)n;
        size_t of_first = sent < first.len ? sent : first.len;
        first.ptr += of_first;
        first.len -= of_first;
        second.ptr += sent - of_first;
        second.len -= sent - of_first;
    }
    return 0;
}

/* While a thread has the output, no line of another one can get between. What `print` still has comes first. */
KR_UNUSED static void kr_writer_hold(KrWriter* w) {
    if (w->fd == STDOUT_FILENO) {
        flockfile(stdout);
        fflush(stdout);
    } else if (w->fd == STDERR_FILENO) {
        flockfile(stderr);
    }
    pthread_mutex_lock(&w->lock);
}

KR_UNUSED static void kr_writer_let_go(KrWriter* w) {
    bool is_std = w->fd == STDOUT_FILENO || w->fd == STDERR_FILENO;
    if (KR_UNLIKELY(w->err == EPIPE) && is_std) kr_writer_pipe_closed();
    pthread_mutex_unlock(&w->lock);
    if (w->fd == STDOUT_FILENO) funlockfile(stdout);
    else if (w->fd == STDERR_FILENO) funlockfile(stderr);
}

/* Hands over the first `len` bytes of what is collected, and `more` after them. The rest stays. Only for the owner. */
KR_UNUSED static void kr_writer_hand_over(KrWriter* w, size_t len, KrStrView more) {
    if (len < w->sent) len = w->sent;
    if (w->err == 0) w->err = kr_writer_send(w->fd, (KrStrView){w->text + w->sent, len - w->sent}, more);
    if (w->err != 0) {
        w->room = 0;
        len = w->used;
    }
    w->used -= len;
    if (len > 0 && w->used > 0) memmove(w->text, w->text + len, w->used);
    w->sent = 0;
    atomic_store_explicit(&w->len, w->used, memory_order_release);
}

KR_UNUSED static inline void kr_writer_copy(KrWriter* w, KrStrView data) {
    if (data.len > 0) memcpy(w->text + w->used, data.ptr, data.len);
    w->used += data.len;
    atomic_store_explicit(&w->len, w->used, memory_order_release);
}

/* For a text that doesn't fit. Only whole lines go out, unless one is longer than the room. */
KR_UNUSED KR_NOINLINE static void kr_writer_add_more(KrWriter* w, KrStrView data) {
    if (w->room < w->cap) return; /* after an error */
    size_t cap = w->cap == 0 && data.len < KR_WRITER_FIRST ? KR_WRITER_FIRST : KR_WRITER_ROOM;
    /* Before the lock, because a crash needs that. */
    uint8_t* text = w->cap < KR_WRITER_ROOM ? (uint8_t*)kr_xmalloc(cap) : NULL;
    kr_writer_hold(w);
    if (text != NULL) {
        if (w->used > 0) memcpy(text, w->text, w->used);
        if (w->text != NULL) kr_free(w->text, w->cap);
        w->text = text;
        w->cap = w->room = cap;
    }
    if (w->used > 0 && data.len > w->room - w->used && data.len < w->room) {
        kr_writer_hand_over(w, kr_writer_lines(w->text, w->used), (KrStrView){NULL, 0});
    }
    if (w->err == 0 && data.len <= w->room - w->used) {
        kr_writer_copy(w, data);
    } else if (w->err == 0) {
        size_t lines = kr_writer_lines(data.ptr, data.len);
        if (lines == 0 || data.len - lines > w->room) lines = data.len;
        kr_writer_hand_over(w, w->used, (KrStrView){data.ptr, lines});
        if (w->err == 0) kr_writer_copy(w, (KrStrView){data.ptr + lines, data.len - lines});
    }
    kr_writer_let_go(w);
}

KR_UNUSED static inline void kr_writer_add(KrWriter* w, KrStrView data) {
    kr_writer_used(w);
    if (KR_UNLIKELY(data.len > w->room - w->used)) {
        kr_writer_add_more(w, data);
    } else {
        kr_writer_copy(w, data);
    }
}

/* An error that no `flush` has told must not get lost. One message is enough for all writers. */
KR_UNUSED KR_COLD static void kr_writers_complain(int err) {
    if (atomic_exchange(&kr_writers.failed, true)) return;
    KrStr why = kr_err_text(err);
    KrStr all = {NULL, 0, 0};
    kr_text_add(&all, kr_strview_lit("error: can't write the output: ", 31u));
    kr_text_add(&all, kr_str_as_view(&why));
    kr_text_add_char(&all, '\n');
    kr_os_write_error(kr_str_as_view(&all));
    kr_str_drop(&all);
    kr_str_drop(&why);
}

KR_UNUSED static int kr_writer_flush(KrWriter* w) {
    kr_writer_hold(w);
    kr_writer_hand_over(w, w->used, (KrStrView){NULL, 0});
    int err = w->err;
    if (err != 0) w->told = true;
    kr_writer_let_go(w);
    return err;
}

/* ---- All writers ---- */

/* Gets a lock. A handler of a signal doesn't wait forever, because the code that it has interrupted can have the lock. */
static bool kr_writers_get(FILE* file, pthread_mutex_t* lock, int* waits) {
    if (waits == NULL && file != NULL) flockfile(file);
    else if (waits == NULL) pthread_mutex_lock(lock);
    if (waits == NULL) return true;
    while ((file != NULL ? ftrylockfile(file) : pthread_mutex_trylock(lock)) != 0) {
        if (*waits == 0) return false;
        --*waits;
        nanosleep(&(struct timespec){0, 1000000}, NULL);
    }
    return true;
}

/* What another task than the owner can do: the first `to` bytes go out, and stay in the text. */
static void kr_writer_send_up_to(KrWriter* w, size_t to) {
    if (to <= w->sent) return;
    if (w->err == 0) w->err = kr_writer_send(w->fd, (KrStrView){w->text + w->sent, to - w->sent}, (KrStrView){NULL, 0});
    w->sent = to;
}

/* At the end of the program, writes what is in all of them: first the whole lines, then what comes after them. It keeps the
 * locks, so nobody writes anything after that, and nothing twice. Returns the first error that the program doesn't know. */
static int kr_writers_all(int* waits) {
    if (atomic_load(&kr_writers.count) == 0 || atomic_load(&kr_writers.over)) return 0;
    if (!kr_writers_get(stdout, NULL, waits) || !kr_writers_get(stderr, NULL, waits)) return 0;
    if (waits == NULL) fflush(stdout);
    if (!kr_writers_get(NULL, &kr_writers.lock, waits)) return 0;
    int first = 0;
    for (int rest = 0; rest < 2; rest++) {
        for (KrWriter* w = kr_writers.first; w != NULL; w = w->next) {
            if (rest == 0) w->held = kr_writers_get(NULL, &w->lock, waits);
            if (!w->held) continue;
            /* The owner can go on, but it only writes behind this. */
            size_t len = atomic_load_explicit(&w->len, memory_order_acquire);
            kr_writer_send_up_to(w, rest == 0 ? kr_writer_lines(w->text, len) : len);
            if (first == 0 && !w->told) first = w->err;
        }
    }
    atomic_store(&kr_writers.over, true);
    return first;
}

/* Before this task prints, or shows the message of a crash: what it has collected for the two outputs comes first. */
void kr_writers_here(void) {
    if (atomic_load_explicit(&kr_writers.count, memory_order_relaxed) == 0 || atomic_load(&kr_writers.over)) return;
    KrWriterStack stack = kr_writer_stack();
    flockfile(stdout);
    flockfile(stderr);
    pthread_mutex_lock(&kr_writers.lock);
    for (KrWriter* w = kr_writers.first; w != NULL; w = w->next) {
        if (w->fd != STDOUT_FILENO && w->fd != STDERR_FILENO) continue;
        if (atomic_load_explicit(&w->len, memory_order_relaxed) == 0 || !kr_writer_is_mine(w, stack)) continue;
        if (w->fd == STDOUT_FILENO) fflush(stdout);
        pthread_mutex_lock(&w->lock);
        kr_writer_send_up_to(w, atomic_load_explicit(&w->len, memory_order_acquire));
        pthread_mutex_unlock(&w->lock);
    }
    pthread_mutex_unlock(&kr_writers.lock);
    funlockfile(stderr);
    funlockfile(stdout);
}

/* Before a crash ends the program. The message of the crash matters more than an error here. */
void kr_writers_crash(bool in_handler) {
    int waits = 1000;
    (void)kr_writers_all(in_handler ? &waits : NULL);
}

/* Before the program ends with this code. Returns another one if some output is lost, and nobody knows. */
KR_UNUSED static int kr_writers_end(int code) {
    int err = kr_writers_all(NULL);
    if (err == EPIPE) kr_writer_pipe_closed();
    if (err != 0) kr_writers_complain(err);
    return code == 0 && atomic_load(&kr_writers.failed) ? 1 : code;
}

/* For a program that ends in C. */
static void kr_writers_at_exit(void) { (void)kr_writers_end(0); }
static void kr_writers_start(void) { atexit(kr_writers_at_exit); }

KR_UNUSED static KrWriter* kr_writer_open(int fd) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, kr_writers_start);
    KrWriter* w = (KrWriter*)kr_xcalloc(1, sizeof(KrWriter));
    w->fd = fd;
    pthread_mutex_init(&w->lock, NULL);
    pthread_mutex_lock(&kr_writers.lock);
    w->before = kr_writers.last;
    if (w->before != NULL) w->before->next = w;
    else kr_writers.first = w;
    kr_writers.last = w;
    atomic_fetch_add_explicit(&kr_writers.count, 1, memory_order_relaxed);
    pthread_mutex_unlock(&kr_writers.lock);
    return w;
}

KR_UNUSED static void kr_writer_close(KrWriter* w) {
    bool told = w->told;
    int err = kr_writer_flush(w);
    if (err != 0 && !told) kr_writers_complain(err);
    pthread_mutex_lock(&kr_writers.lock);
    if (w->before != NULL) w->before->next = w->next;
    else kr_writers.first = w->next;
    if (w->next != NULL) w->next->before = w->before;
    else kr_writers.last = w->before;
    atomic_fetch_sub_explicit(&kr_writers.count, 1, memory_order_relaxed);
    pthread_mutex_unlock(&kr_writers.lock);
    pthread_mutex_destroy(&w->lock);
    if (w->text != NULL) kr_free(w->text, w->cap);
    kr_free(w, sizeof(*w));
}

#endif
