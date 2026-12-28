#ifndef KRAKEN_WRITER_H
#define KRAKEN_WRITER_H

/* ============================================================================
 * Output that is collected, for `os.output()`
 * ============================================================================
 *
 * A write only copies its bytes and then tells the new length. It needs no lock, because nobody
 * else changes the text or the length. Whoever hands the text over to the system holds the lock.
 * So another thread that ends the program can read what is there, while the owner goes on.
 *
 * Locks are always taken in this order: the output, the error output, the list, one writer. */

#include <poll.h>
#include <signal.h>
#include <sys/uio.h>

#ifndef KR_WRITER_ROOM
#define KR_WRITER_ROOM ((size_t)8u << 10)
#endif

typedef struct KrWriter {
    uint8_t* text;      /* KR_WRITER_ROOM bytes, or NULL until the first write */
    size_t room;        /* 0 without a text, and after an error, so that a write always asks then */
    _Atomic(size_t) len;
    int fd;
    int err;            /* the first error. After it, nothing more is written */
    bool told;          /* the program knows about the error */
    pthread_mutex_t lock;
} KrWriter;

static atomic_bool kr_writers_failed; /* an error that the program doesn't know about */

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
                if (poll(&room, 1, 1000) < 0 && errno != EINTR) return errno;
                continue;
            }
            if (err == EPIPE && (fd == STDOUT_FILENO || fd == STDERR_FILENO)) kr_writer_pipe_closed();
            return err;
        }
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
    pthread_mutex_unlock(&w->lock);
    if (w->fd == STDOUT_FILENO) funlockfile(stdout);
    else if (w->fd == STDERR_FILENO) funlockfile(stderr);
}

/* Hands over the first `len` bytes of what is collected, and `more` after them. The rest stays. */
KR_UNUSED static void kr_writer_hand_over(KrWriter* w, size_t len, KrStrView more) {
    size_t all = atomic_load_explicit(&w->len, memory_order_relaxed);
    if (w->err == 0) w->err = kr_writer_send(w->fd, (KrStrView){w->text, len}, more);
    if (w->err != 0) {
        w->room = 0;
        all = len = 0;
    }
    if (len > 0 && len < all) memmove(w->text, w->text + len, all - len);
    atomic_store_explicit(&w->len, all - len, memory_order_release);
}

KR_UNUSED static void kr_writer_copy(KrWriter* w, KrStrView data) {
    size_t len = atomic_load_explicit(&w->len, memory_order_relaxed);
    if (data.len > 0) memcpy(w->text + len, data.ptr, data.len);
    atomic_store_explicit(&w->len, len + data.len, memory_order_release);
}

/* For a text that doesn't fit. Only whole lines go out, unless one is longer than the room. */
KR_UNUSED KR_NOINLINE static void kr_writer_add_more(KrWriter* w, KrStrView data) {
    if (w->err != 0) return;
    uint8_t* text = w->text == NULL ? (uint8_t*)kr_xmalloc(KR_WRITER_ROOM) : NULL;
    kr_writer_hold(w);
    if (text != NULL) {
        w->text = text;
        w->room = KR_WRITER_ROOM;
    }
    size_t len = atomic_load_explicit(&w->len, memory_order_relaxed);
    if (w->err == 0 && len > 0 && data.len > w->room - len && data.len < w->room) {
        size_t lines = kr_writer_lines(w->text, len);
        if (lines > 0) kr_writer_hand_over(w, lines, (KrStrView){NULL, 0});
        len -= lines;
    }
    if (w->err == 0 && data.len <= w->room - len) {
        kr_writer_copy(w, data);
    } else if (w->err == 0) {
        size_t lines = kr_writer_lines(data.ptr, data.len);
        if (lines == 0 || data.len - lines > w->room) lines = data.len;
        kr_writer_hand_over(w, len, (KrStrView){data.ptr, lines});
        if (w->err == 0) kr_writer_copy(w, (KrStrView){data.ptr + lines, data.len - lines});
    }
    kr_writer_let_go(w);
}

KR_UNUSED static inline void kr_writer_add(KrWriter* w, KrStrView data) {
    if (KR_UNLIKELY(data.len > w->room - atomic_load_explicit(&w->len, memory_order_relaxed))) {
        kr_writer_add_more(w, data);
        return;
    }
    if (w->room > 0) kr_writer_copy(w, data);
}

KR_UNUSED static int kr_writer_flush(KrWriter* w) {
    kr_writer_hold(w);
    size_t len = atomic_load_explicit(&w->len, memory_order_relaxed);
    if (len > 0) kr_writer_hand_over(w, len, (KrStrView){NULL, 0});
    int err = w->err;
    if (err != 0) w->told = true;
    kr_writer_let_go(w);
    return err;
}

KR_UNUSED static KrWriter* kr_writer_open(int fd) {
    KrWriter* w = (KrWriter*)kr_xcalloc(1, sizeof(KrWriter));
    w->fd = fd;
    pthread_mutex_init(&w->lock, NULL);
    return w;
}

/* An error that no `flush` has told must not get lost. */
KR_UNUSED KR_COLD static void kr_writer_complain(int err) {
    KrStr why = kr_err_text(err);
    KrStr all = {NULL, 0, 0};
    kr_text_add(&all, kr_strview_lit("error: can't write the output: ", 31u));
    kr_text_add(&all, kr_str_as_view(&why));
    kr_text_add_char(&all, '\n');
    kr_os_write_error(kr_str_as_view(&all));
    kr_str_drop(&all);
    kr_str_drop(&why);
    atomic_store(&kr_writers_failed, true);
}

KR_UNUSED static void kr_writer_close(KrWriter* w) {
    bool told = w->told;
    int err = kr_writer_flush(w);
    if (err != 0 && !told) kr_writer_complain(err);
    pthread_mutex_destroy(&w->lock);
    if (w->text != NULL) kr_free(w->text, KR_WRITER_ROOM);
    kr_free(w, sizeof(*w));
}

#endif
