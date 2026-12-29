/* Checks src/runtime/sync.h.
 *
 *   sync_test shared       values with several owners
 *   sync_test lock         locks
 *   sync_test channel      channels
 *   sync_test naps         a thread that finds a channel full, and sleeps until it is half empty
 *   sync_test sides        what happens when all senders or all receivers of a channel are gone
 *   sync_test tasks        tasks, their limit, and threads that end
 *   sync_test changes      tasks while their limit goes up and down
 *   sync_test no_threads   tasks when the system refuses new threads
 *   sync_test waits        many tasks that wait for locks and channels
 *   sync_test crowd        thousands of tasks that all want the same lock
 *   sync_test select       waiting for several channels
 *   sync_test storm        everybody sends and takes in every way, and no value is lost
 *   sync_test bursts       a wait ends soon after a send, also while others compute (only on Linux)
 *   sync_test panic WHAT   mistakes that have to end the program with a message
 */
#define KR_TASKS 1
#include "kraken_rt.h"
#include "clock.h"
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>

/* Lets a test pretend that the system refuses new threads. */
static atomic_bool refuse_threads;
static int test_pthread_create(pthread_t* t, const pthread_attr_t* a, void* (*run)(void*), void* arg) {
    return refuse_threads ? EAGAIN : pthread_create(t, a, run, arg);
}
/* Counts how often a worker sleeps because it is too early for the next new task. */
static atomic_int naps;
static int test_nanosleep(const struct timespec* t, struct timespec* rest);

/* How long a sender sleeps at most, although its value is in. */
static int64_t nap_ns = 100000;
#define KR_CHANNEL_NAP_NS nap_ns
#define pthread_create test_pthread_create
#define nanosleep test_nanosleep
#include "sync.h"
#undef pthread_create
#undef nanosleep

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

static int test_nanosleep(const struct timespec* t, struct timespec* rest) {
    CHECK(!kr_worker_here()->searching, "nobody relies on a worker that sleeps");
    atomic_fetch_add(&naps, 1);
    return nanosleep(t, rest);
}

#define THREADS 8

/* Runs `run` on several threads and waits for them. */
static void on_threads(void* (*run)(void*), void* arg) {
    pthread_t threads[THREADS];
    for (int i = 0; i < THREADS; i++) CHECK(pthread_create(&threads[i], NULL, run, arg) == 0, "thread");
    for (int i = 0; i < THREADS; i++) pthread_join(threads[i], NULL);
}

static int64_t ms_since(int64_t start) { return (kr_time_timer_ns() - start) / 1000000; }

/* ---- Shared ---- */

typedef struct Value {
    kr_i128 number; /* the type with the largest alignment */
    KrStr text;
} Value;

static atomic_int values_dropped;

static void value_release(void* v) {
    if (!kr_shared_release(v)) return;
    Value* value = (Value*)v;
    /* Not a fair change while others look at it, so this is only right for the last. */
    value->number++;
    kr_str_drop(&value->text);
    atomic_fetch_add(&values_dropped, 1);
    kr_shared_free(v, sizeof(Value));
}

static void* use_shared(void* arg) {
    for (int i = 0; i < 2000; i++) {
        void* own = kr_shared_keep(arg);
        const Value* v = (const Value*)own;
        CHECK(v->number == 7 && v->text.len == 5 && v->text.ptr[0] == 'h', "the shared value");
        value_release(own);
    }
    value_release(arg);
    return NULL;
}

static void shared(void) {
    for (int round = 0; round < 20; round++) {
        Value* v = (Value*)kr_shared_new(sizeof(Value));
        CHECK((uintptr_t)v % 16u == 0, "alignment");
        v->number = 7;
        v->text = kr_str_from_view(kr_strview_lit("hello", 5));
        for (int i = 1; i < THREADS; i++) kr_shared_keep(v);
        on_threads(use_shared, v);
        CHECK(atomic_load(&values_dropped) == round + 1, "dropped once");
    }
}

/* ---- Locks ---- */

typedef struct Counter {
    KrMutex lock;
    int64_t count;
} Counter;

static void* use_lock(void* arg) {
    Counter* c = (Counter*)arg;
    for (int i = 0; i < 5000; i++) {
        kr_mutex_lock(c->lock);
        c->count++;
        kr_mutex_unlock(c->lock);
    }
    return NULL;
}

static void lock(void) {
    Counter first = {kr_mutex_new(), 0};
    kr_mutex_lock(first.lock);
    kr_mutex_unlock(first.lock);
    Counter moved = first; /* a Kraken value can move in memory */
    memset(&first, 0, sizeof(first));
    on_threads(use_lock, &moved);
    CHECK(moved.count == THREADS * 5000, "every step counts");
    kr_mutex_drop(&moved.lock);
    kr_mutex_drop(&moved.lock);
}

/* ---- Channels ---- */

typedef struct Message {
    int64_t from;
    int64_t number;
    KrStr text;
} Message;

#define MESSAGES 3000
static atomic_llong total;
static atomic_int next_thread;

static void* send_or_take(void* arg) {
    KrChannel* c = (KrChannel*)arg;
    int me = atomic_fetch_add(&next_thread, 1);
    int64_t last[THREADS];
    for (int i = 0; i < THREADS; i++) last[i] = -1;
    Message m;
    if (me % 2 == 0) {
        for (int64_t i = 0; i < MESSAGES; i++) {
            m = (Message){me, i, kr_str_from_view(kr_strview_lit("text", 4))};
            CHECK(kr_channel_send(c, &m, -1) == KR_CHANNEL_OK, "send");
        }
        CHECK(!kr_channel_drop_sender(c), "the test is still there");
    } else {
        while (kr_channel_take(c, &m, -1) == KR_CHANNEL_OK) {
            CHECK(m.number > last[m.from], "one sender's messages stay in order");
            last[m.from] = m.number;
            CHECK(m.text.len == 4 && m.text.ptr[3] == 't', "the message");
            kr_str_drop(&m.text);
            atomic_fetch_add(&total, m.number + 1);
        }
        CHECK(!kr_channel_leave_receiver(c), "the test is still there");
    }
    return NULL;
}

static void* send_when_full(void* arg) {
    int v = 1;
    CHECK(kr_channel_send((KrChannel*)arg, &v, -1) == KR_CHANNEL_CLOSED, "closing wakes senders");
    return NULL;
}

static void* take_when_empty(void* arg) {
    int v = 1;
    CHECK(kr_channel_take((KrChannel*)arg, &v, -1) == KR_CHANNEL_CLOSED, "closing wakes receivers");
    return NULL;
}

static void* close_soon(void* arg) {
    kr_time_sleep_ms(50);
    kr_channel_close((KrChannel*)arg);
    return NULL;
}

/* The test has the last sender and the last receiver. */
static void channel_free(KrChannel* c) {
    CHECK(!kr_channel_drop_sender(c), "a receiver is left");
    CHECK(kr_channel_leave_receiver(c), "the last receiver");
    CHECK(kr_channel_receiver_done(c), "nobody is left");
    kr_channel_free(c);
}

static void nobody_waits(KrChannel* c) {
    kr_sys_lock(&c->lock);
    CHECK(c->senders.first == NULL && c->senders.last == NULL, "no sender is left");
    CHECK(c->takers.first == NULL && c->takers.last == NULL, "no receiver is left");
    kr_sys_unlock(&c->lock);
}

static void channel(void) {
    int v;
    /* Every way that the values can lie in the ring. */
    for (int room = 1; room < 5; room++) {
        KrChannel* c = kr_channel_new((size_t)room, sizeof(int));
        int in = 0;
        int out = 0;
        for (int start = 0; start < room; start++) {
            for (int len = 0; len <= room; len++) {
                for (int i = 0; i < len; i++, in++) CHECK(kr_channel_send(c, &in, 0) == 0, "send");
                if (len == room) CHECK(kr_channel_send(c, &in, 0) == KR_CHANNEL_TIMED_OUT, "full");
                for (int i = 0; i < len; i++, out++) {
                    CHECK(kr_channel_take(c, &v, 0) == 0 && v == out, "take");
                }
                CHECK(kr_channel_take(c, &v, 0) == KR_CHANNEL_TIMED_OUT, "empty");
            }
            CHECK(kr_channel_send(c, &in, 0) == 0 && kr_channel_take(c, &v, 0) == 0, "move on");
            in++;
            out++;
        }
        channel_free(c);
    }

    /* It grows while values are in it, from every position in the ring. */
    const size_t most[] = {KR_CHANNEL_NO_LIMIT, SIZE_MAX / 2, 100};
    for (size_t k = 0; k < 3; k++) {
        for (int before = 0; before <= 8; before++) {
            KrChannel* c = kr_channel_new(most[k], sizeof(int));
            int in = 0;
            int out = 0;
            for (int i = 0; i < before; i++, in++) CHECK(kr_channel_send(c, &in, 0) == 0, "send");
            for (int i = 0; i < before; i++, out++) CHECK(kr_channel_take(c, &v, 0) == 0 && v == out, "take");
            for (int i = 0; i < 100; i++, in++) CHECK(kr_channel_send(c, &in, 0) == 0, "send");
            CHECK(kr_channel_send(c, &in, 0) == (k == 2 ? KR_CHANNEL_TIMED_OUT : KR_CHANNEL_OK), "limit");
            for (int i = 0; i < 100; i++, out++) CHECK(kr_channel_take(c, &v, 0) == 0 && v == out, "take");
            channel_free(c);
        }
    }

    KrChannel* c = kr_channel_new(2, sizeof(int));
    int64_t start = kr_time_timer_ns();
    CHECK(kr_channel_take(c, &v, 60) == KR_CHANNEL_TIMED_OUT, "take with a limit");
    v = 1;
    CHECK(kr_channel_send(c, &v, 0) == 0, "send");
    v = 2;
    CHECK(kr_channel_send(c, &v, 0) == 0, "send");
    CHECK(kr_channel_send(c, &v, 60) == KR_CHANNEL_TIMED_OUT, "send with a limit");
    CHECK(ms_since(start) >= 119 && ms_since(start) < 10000, "the limits");
    nobody_waits(c);
    kr_channel_close(c);
    kr_channel_close(c);
    CHECK(kr_channel_send(c, &v, -1) == KR_CHANNEL_CLOSED, "send after closing");
    CHECK(kr_channel_take(c, &v, -1) == 0 && v == 1, "what was left");
    CHECK(kr_channel_take(c, &v, -1) == 0 && v == 2, "what was left");
    CHECK(kr_channel_take(c, &v, -1) == KR_CHANNEL_CLOSED, "nothing left");
    channel_free(c);

    /* Closing while everybody waits. */
    for (int full = 0; full < 2; full++) {
        c = kr_channel_new(1, sizeof(int));
        if (full) CHECK(kr_channel_send(c, &v, 0) == 0, "send");
        pthread_t closer;
        CHECK(pthread_create(&closer, NULL, close_soon, c) == 0, "thread");
        on_threads(full ? send_when_full : take_when_empty, c);
        pthread_join(closer, NULL);
        if (full) CHECK(kr_channel_take(c, &v, 0) == 0, "take");
        channel_free(c);
    }

    /* Values of 0 bytes. */
    c = kr_channel_new(3, 0);
    for (int i = 0; i < 3; i++) CHECK(kr_channel_send(c, NULL, 0) == 0, "send nothing");
    CHECK(kr_channel_send(c, NULL, 0) == KR_CHANNEL_TIMED_OUT, "full");
    CHECK(kr_channel_take(c, NULL, 0) == 0, "take nothing");
    channel_free(c);

    /* Many senders and receivers. */
    for (int k = 0; k < 2; k++) {
        c = kr_channel_new(k == 0 ? 5 : KR_CHANNEL_NO_LIMIT, sizeof(Message));
        atomic_store(&total, 0);
        atomic_store(&next_thread, 0);
        for (int i = 0; i < THREADS / 2; i++) {
            kr_channel_keep_sender(c);
            kr_channel_keep_receiver(c);
        }
        CHECK(!kr_channel_drop_sender(c), "only the threads send");
        on_threads(send_or_take, c);
        int64_t wanted = (int64_t)(THREADS / 2) * MESSAGES * (MESSAGES + 1) / 2;
        CHECK(atomic_load(&total) == wanted, "every message arrives once");
        CHECK(kr_channel_leave_receiver(c) && kr_channel_receiver_done(c), "nobody is left");
        kr_channel_free(c);
    }
}

/* ---- A long sleep of a sender ---- */

#define NAP_ROOM 16
static atomic_int nap_sent; /* how many sends have ended */
static KrChannelResult nap_wanted;

static void* nap_select(void* arg) {
    int v = NAP_ROOM + 1;
    KrCase one = {(KrChannel*)arg, &v, true};
    KrChannelResult result;
    CHECK(kr_select(&one, 1, -1, &result) == 0 && result == nap_wanted, "a select that waited");
    atomic_fetch_add(&nap_sent, 1);
    return NULL;
}

static void* nap_send(void* arg) {
    int v = NAP_ROOM + 1;
    CHECK(kr_channel_send((KrChannel*)arg, &v, -1) == nap_wanted, "a send that waited");
    atomic_fetch_add(&nap_sent, 1);
    return NULL;
}

static void nap_waits(KrChannel* c, int wanted) {
    for (int n = -1; n != wanted; kr_time_sleep_ms(1)) {
        kr_sys_lock(&c->lock);
        n = 0;
        for (KrChannelWait* w = c->senders.first; w != NULL; w = w->next) n++;
        kr_sys_unlock(&c->lock);
    }
}

static bool nap_goes_on(KrChannel* c) {
    kr_sys_lock(&c->lock);
    bool naps = c->napping != NULL;
    kr_sys_unlock(&c->lock);
    return naps;
}

/* A full channel, and one that waits to send to it. */
static KrChannel* nap_start(pthread_t* sender, size_t room, KrChannelResult wanted) {
    KrChannel* c = kr_channel_new(room, sizeof(int));
    for (int i = 0; i < (int)room; i++) CHECK(kr_channel_send(c, &i, 0) == KR_CHANNEL_OK, "send");
    atomic_store(&nap_sent, 0);
    nap_wanted = wanted;
    CHECK(pthread_create(sender, NULL, nap_send, c) == 0, "thread");
    nap_waits(c, 1);
    return c;
}

static void nap_take(KrChannel* c, int from, int to) {
    int v;
    for (int i = from; i < to; i++) CHECK(kr_channel_take(c, &v, 0) == KR_CHANNEL_OK && v == i, "the next value");
}

static void naps_channel(void) {
    pthread_t a;
    pthread_t b;
    int v;
    const int64_t usual = nap_ns;
    nap_ns = (int64_t)3600 * 1000000000; /* only what wakes it ends it */

    /* It goes on when half of the channel is empty, and not before. Its value went in at its turn. */
    KrChannel* c = nap_start(&a, NAP_ROOM, KR_CHANNEL_OK);
    nap_take(c, 0, NAP_ROOM / 2);
    kr_time_sleep_ms(20);
    CHECK(nap_goes_on(c) && atomic_load(&nap_sent) == 0, "more than half is left");
    nap_take(c, NAP_ROOM / 2, NAP_ROOM / 2 + 1);
    pthread_join(a, NULL);
    nap_take(c, NAP_ROOM / 2 + 1, NAP_ROOM);
    CHECK(kr_channel_take(c, &v, 0) == KR_CHANNEL_OK && v == NAP_ROOM + 1, "the one that waited");
    channel_free(c);

    /* A second one that waits ends that at once, before the first value is in and after it. */
    for (int k = 0; k < 4; k++) {
        int in = k % 2;
        c = nap_start(&a, NAP_ROOM, KR_CHANNEL_OK);
        if (in) nap_take(c, 0, 1);
        CHECK(nap_goes_on(c) == (in == 1), "its value is in");
        CHECK(pthread_create(&b, NULL, k < 2 ? nap_send : nap_select, c) == 0, "thread");
        if (in) pthread_join(a, NULL);
        nap_waits(c, 2 - in);
        nap_take(c, in, 2);
        if (!in) pthread_join(a, NULL);
        pthread_join(b, NULL);
        channel_free(c);
    }

    /* The end of the channel wakes it. Its value was in, or was not. */
    for (int k = 0; k < 4; k++) {
        bool in = k % 2 == 1;
        c = nap_start(&a, NAP_ROOM, in ? KR_CHANNEL_OK : KR_CHANNEL_CLOSED);
        if (in) nap_take(c, 0, 1);
        if (k < 2) kr_channel_close(c);
        else CHECK(kr_channel_leave_receiver(c), "the last receiver");
        pthread_join(a, NULL);
        if (k >= 2) kr_channel_keep_receiver(c);
        channel_free(c);
    }

    /* With little room, it goes on as soon as its value is in. */
    c = nap_start(&a, 4, KR_CHANNEL_OK);
    nap_take(c, 0, 1);
    pthread_join(a, NULL);
    channel_free(c);

    /* The time is over: its value is in, or it waits on as usual and the next ones do too. */
    nap_ns = 50000000;
    c = nap_start(&a, NAP_ROOM, KR_CHANNEL_OK);
    nap_take(c, 0, 1);
    pthread_join(a, NULL);
    CHECK(!nap_goes_on(c), "it is gone");
    channel_free(c);
    nap_ns = 1000;
    c = nap_start(&a, NAP_ROOM, KR_CHANNEL_OK);
    for (unsigned n = 0; n == 0; kr_time_sleep_ms(1)) {
        kr_sys_lock(&c->lock);
        n = c->no_naps;
        kr_sys_unlock(&c->lock);
    }
    nap_ns = (int64_t)3600 * 1000000000;
    nap_take(c, 0, 1);
    pthread_join(a, NULL);
    CHECK(pthread_create(&b, NULL, nap_send, c) == 0, "thread");
    nap_waits(c, 1);
    nap_take(c, 1, 2);
    pthread_join(b, NULL);
    channel_free(c);

    /* Many values, with every way to end it at once. */
    const int64_t times[] = {0, 1000, usual};
    for (int k = 0; k < 6; k++) {
        nap_ns = times[k % 3];
        c = kr_channel_new(k < 3 ? 8 : 64, sizeof(Message));
        atomic_store(&total, 0);
        atomic_store(&next_thread, 0);
        for (int i = 0; i < THREADS / 2; i++) {
            kr_channel_keep_sender(c);
            kr_channel_keep_receiver(c);
        }
        CHECK(!kr_channel_drop_sender(c), "only the threads send");
        on_threads(send_or_take, c);
        int64_t wanted = (int64_t)(THREADS / 2) * MESSAGES * (MESSAGES + 1) / 2;
        CHECK(atomic_load(&total) == wanted, "every message arrives once");
        CHECK(kr_channel_leave_receiver(c) && kr_channel_receiver_done(c), "nobody is left");
        kr_channel_free(c);
    }
    nap_ns = usual;
}

/* ---- The two sides of a channel ---- */

static atomic_int parts_live;  /* how many Parts there are */
static atomic_int parts_left;  /* how many were dropped with the channel */
static atomic_int parts_taken;
static atomic_int parts_back;  /* how many a sender has kept */
static atomic_int channels_freed;

/* A value that can have a sender of a channel in it. */
typedef struct Part {
    int64_t number;
    void* memory; /* so that a checker sees a second drop, or none */
    KrChannel* sender;
} Part;

static Part part_new(int64_t number, KrChannel* sender) {
    atomic_fetch_add(&parts_live, 1);
    return (Part){number, kr_xmalloc(24), sender};
}

static void side_free(KrChannel* c) {
    atomic_fetch_add(&channels_freed, 1);
    /* Not a fair change while others look at it, so this is only right for the last. The checker on a Mac
     * does not see a race with `free`, but it sees one with this. */
    c->first++;
    c->len++;
    kr_channel_free(c);
}

static void sender_drop(KrChannel* c) {
    if (kr_channel_drop_sender(c)) side_free(c);
}

static void part_drop(Part* p) {
    atomic_fetch_sub(&parts_live, 1);
    kr_free(p->memory, 24);
    if (p->sender != NULL) sender_drop(p->sender);
}

static void receiver_drop(KrChannel* c) {
    if (!kr_channel_leave_receiver(c)) return;
    Part p;
    while (kr_channel_take(c, &p, 0) == KR_CHANNEL_OK) {
        part_drop(&p);
        atomic_fetch_add(&parts_left, 1);
    }
    if (kr_channel_receiver_done(c)) side_free(c);
}

static void sides_start(void) {
    CHECK(atomic_load(&parts_live) == 0, "no value is left from before");
    atomic_store(&parts_left, 0);
    atomic_store(&parts_taken, 0);
    atomic_store(&parts_back, 0);
    atomic_store(&channels_freed, 0);
}

/* How somebody waits. With an even number it is a task, with an odd one a thread. */
enum { WAITS_LONG, WAITS_WITH_LIMIT = 2, WAITS_IN_SELECT = 4, WAITS_END = 6 };

typedef struct Side {
    KrChannel* c;
    int how;
} Side;

static KrChannelResult side_use(const Side* s, bool send, Part* p) {
    if (s->how / 2 * 2 != WAITS_IN_SELECT) {
        int64_t ms = s->how / 2 * 2 == WAITS_LONG ? -1 : 60000;
        return send ? kr_channel_send(s->c, p, ms) : kr_channel_take(s->c, p, ms);
    }
    KrChannelResult r;
    const KrCase one = {.channel = s->c, .send = send, .value = p};
    KrCase cases[2] = {one, one};
    CHECK(kr_select(cases, 2, -1, &r) >= 0, "select");
    return r;
}

/* Takes until nothing more can come. */
static void side_takes(void* args) {
    Side s = *(Side*)args;
    Part p;
    while (side_use(&s, false, &p) == KR_CHANNEL_OK) {
        part_drop(&p);
        atomic_fetch_add(&parts_taken, 1);
    }
    CHECK(kr_channel_has_ended(s.c), "it has ended for good");
    CHECK(kr_channel_take(s.c, &p, 0) == KR_CHANNEL_CLOSED, "and stays so");
    receiver_drop(s.c);
}

/* Sends until nobody can take it any more. Then it still has its last value. */
static void side_sends(void* args) {
    Side s = *(Side*)args;
    Part p;
    int64_t number = 0;
    do p = part_new(++number, NULL);
    while (side_use(&s, true, &p) == KR_CHANNEL_OK);
    CHECK(p.number == number && p.sender == NULL, "the value is still there");
    CHECK(kr_channel_send(s.c, &p, 0) == KR_CHANNEL_CLOSED, "it stays closed");
    part_drop(&p);
    atomic_fetch_add(&parts_back, 1);
    sender_drop(s.c);
}

static void side_start(void (*run)(void*), KrChannel* c, int how) {
    Side s = {c, how};
    (how % 2 == 0 ? kr_spawn : kr_spawn_os)(run, &s, sizeof(s));
}

/* Until so many wait in one of the lists. A `select` with the same channel twice is there twice. */
static void side_waits(KrChannel* c, const KrChannelList* list, int wanted) {
    int64_t start = kr_time_timer_ns();
    for (int n = -1; n != wanted; kr_time_sleep_ms(1)) {
        CHECK(ms_since(start) < 60000, "they have to wait");
        kr_sys_lock(&c->lock);
        n = 0;
        for (const KrChannelWait* w = list->first; w != NULL; w = w->next) n++;
        kr_sys_unlock(&c->lock);
    }
}

/* The last sender goes away. */
static void sides_no_sender(void) {
    for (int waiting = 0; waiting < 2; waiting++) {
        sides_start();
        KrChannel* c = kr_channel_new(6, sizeof(Part));
        KrChannel* second = kr_channel_keep_sender(c);
        if (waiting) {
            for (int how = 0; how < WAITS_END; how++) side_start(side_takes, kr_channel_keep_receiver(c), how);
            side_waits(c, &c->takers, WAITS_END + 2);
        }
        for (int i = 0; i < 5; i++) {
            Part p = part_new(i, NULL);
            CHECK(kr_channel_send(c, &p, 0) == KR_CHANNEL_OK, "send");
        }
        CHECK(!kr_channel_has_ended(c), "two senders are left");
        sender_drop(c);
        Part p = part_new(5, NULL);
        CHECK(kr_channel_send(second, &p, 0) == KR_CHANNEL_OK, "one is left");
        CHECK(!c->closed, "one is left");
        if (!waiting) {
            sender_drop(second);
            CHECK(!kr_channel_has_ended(c), "there are values left");
            for (int how = 0; how < WAITS_END; how++) side_start(side_takes, kr_channel_keep_receiver(c), how);
        } else {
            sender_drop(second);
        }
        CHECK(kr_tasks_wait(60000), "nobody waits for a sender who is gone");
        CHECK(atomic_load(&parts_taken) == 6, "they still got what was left");
        CHECK(kr_channel_has_ended(c) && atomic_load(&channels_freed) == 0, "one receiver is left");
        receiver_drop(c);
        CHECK(atomic_load(&channels_freed) == 1 && atomic_load(&parts_left) == 0, "nobody is left");
    }
}

/* The last receiver goes away. */
static void sides_no_receiver(void) {
    sides_start();
    KrChannel* c = kr_channel_new(3, sizeof(Part));
    KrChannel* second = kr_channel_keep_receiver(c);
    for (int how = 0; how < WAITS_END; how++) side_start(side_sends, kr_channel_keep_sender(c), how);
    side_waits(c, &c->senders, WAITS_END + 2);
    receiver_drop(second);
    CHECK(!c->closed && c->len == 3, "one is left");
    receiver_drop(c);
    CHECK(atomic_load(&parts_left) == 3, "what was inside is dropped at once");
    CHECK(kr_tasks_wait(60000), "nobody waits for a receiver who is gone");
    CHECK(atomic_load(&parts_back) == WAITS_END, "every sender keeps its value");
    Part p = part_new(1, NULL);
    CHECK(kr_channel_send(c, &p, -1) == KR_CHANNEL_CLOSED, "nobody can take it");
    part_drop(&p);
    CHECK(atomic_load(&channels_freed) == 0, "one sender is left");
    sender_drop(c);
    CHECK(atomic_load(&channels_freed) == 1, "nobody is left");
}

/* A value inside has a sender, of this channel or of another one. */
static void sides_inside(void) {
    sides_start();
    KrChannel* c = kr_channel_new(4, sizeof(Part));
    KrChannel* other = kr_channel_new(1, sizeof(Part));
    side_start(side_takes, other, WAITS_LONG);
    Part p = part_new(1, kr_channel_keep_sender(c));
    CHECK(kr_channel_send(c, &p, 0) == KR_CHANNEL_OK, "send");
    p = part_new(2, other);
    CHECK(kr_channel_send(c, &p, 0) == KR_CHANNEL_OK, "send");
    p = part_new(3, c); /* the last one outside goes in too */
    CHECK(kr_channel_send(c, &p, 0) == KR_CHANNEL_OK, "send");
    CHECK(!c->closed && !other->closed, "their senders are still there");
    receiver_drop(c);
    CHECK(kr_tasks_wait(60000), "the other channel ends too");
    CHECK(atomic_load(&parts_left) == 3 && atomic_load(&channels_freed) == 2, "both are gone");
}

/* The last sender and the last receiver go away at the same moment. */
static _Atomic(KrChannel*) sides_now;
static atomic_bool sides_enough;
static atomic_int sides_gone;

static void side_drop(KrChannel* c, bool send) {
    if (send) sender_drop(c);
    else receiver_drop(c);
}

static void* sides_other_thread(void* unused) {
    for (int i = 0;; i++) {
        KrChannel* c;
        while ((c = atomic_load(&sides_now)) == NULL && !atomic_load(&sides_enough)) {}
        if (c == NULL) return unused;
        atomic_store(&sides_now, NULL);
        side_drop(c, i % 2 == 0);
        atomic_fetch_add(&sides_gone, 1);
    }
}

static void sides_at_once(void) {
    sides_start();
    pthread_t t;
    CHECK(pthread_create(&t, NULL, sides_other_thread, NULL) == 0, "thread");
    int64_t start = kr_time_timer_ns();
    for (int i = 0; i < 200 || (i < 100000 && ms_since(start) < 500); i++) {
        KrChannel* c = kr_channel_new(2, sizeof(Part));
        for (int k = 0; k < i % 3; k++) {
            Part p = part_new(k, NULL);
            CHECK(kr_channel_send(c, &p, 0) == KR_CHANNEL_OK, "send");
        }
        atomic_store(&sides_now, c);
        while (atomic_load(&sides_now) != NULL) {}
        side_drop(c, i % 2 != 0);
        while (atomic_load(&sides_gone) <= i) sched_yield();
        CHECK(atomic_load(&channels_freed) == i + 1, "one of the two frees it");
        CHECK(atomic_load(&parts_live) == 0, "nothing is left inside");
    }
    atomic_store(&sides_enough, true);
    pthread_join(t, NULL);
}

/* Everybody comes and goes at any time. Every value ends in exactly one place. */
#define SIDES_TASKS 12
static atomic_int sides_sent;

static void sides_coming(void* args) {
    Side s = *(Side*)args;
    bool send = s.how % 2 == 0;
    uint32_t x = (uint32_t)s.how * 7919u + 1u;
    for (int left = 20 + s.how * 5; left > 0; left--) {
        x = x * 1103515245u + 12345u;
        int64_t ms = (int64_t)(x >> 16) % 3 - 1;
        KrChannel* one = send ? kr_channel_keep_sender(s.c) : kr_channel_keep_receiver(s.c);
        Part p;
        if (send) p = part_new(left, NULL);
        KrChannelResult r = send ? kr_channel_send(s.c, &p, ms) : kr_channel_take(s.c, &p, ms);
        if (send && r == KR_CHANNEL_OK) atomic_fetch_add(&sides_sent, 1);
        if (!send && r == KR_CHANNEL_OK) atomic_fetch_add(&parts_taken, 1);
        if (send ? r != KR_CHANNEL_OK : r == KR_CHANNEL_OK) part_drop(&p);
        /* The new one stays, and the one from before goes. */
        side_drop(s.c, send);
        s.c = one;
        if (r == KR_CHANNEL_CLOSED) break;
    }
    side_drop(s.c, send);
}

static void sides_storm(void) {
    int64_t start = kr_time_timer_ns();
    int round = 0;
    for (; round < 20 || (round < 400 && ms_since(start) < 1000); round++) {
        sides_start();
        atomic_store(&sides_sent, 0);
        KrChannel* c = kr_channel_new((size_t)(round % 4) + 1u, sizeof(Part));
        for (int i = 0; i < SIDES_TASKS; i++) {
            Side s = {i % 2 == 0 ? kr_channel_keep_sender(c) : kr_channel_keep_receiver(c), i};
            (i % 6 < 4 ? kr_spawn : kr_spawn_os)(sides_coming, &s, sizeof(s));
        }
        sender_drop(c);
        receiver_drop(c);
        CHECK(kr_tasks_wait(60000), "nobody waits for a side that is gone");
        CHECK(atomic_load(&channels_freed) == 1, "it is freed once");
        CHECK(atomic_load(&parts_taken) + atomic_load(&parts_left) == atomic_load(&sides_sent), "every value");
    }
    sides_start();
}

static void sides(void) {
    sides_no_sender();
    sides_no_receiver();
    sides_inside();
    sides_at_once();
    sides_storm();
}

/* ---- Tasks ---- */

static atomic_int running;
static atomic_int most_running;
static atomic_int ended;

typedef struct Work {
    KrStr text;
    int depth;
    int ms;
} Work;

static void begin(void) {
    int now = atomic_fetch_add(&running, 1) + 1;
    int most = atomic_load(&most_running);
    while (now > most && !atomic_compare_exchange_weak(&most_running, &most, now)) {}
}

static void end(void) {
    atomic_fetch_sub(&running, 1);
    atomic_fetch_add(&ended, 1);
}

static void work(void* args) {
    Work w;
    memcpy(&w, args, sizeof(w));
    begin();
    CHECK(w.text.len == 11 && w.text.ptr[10] == 'd', "the argument");
    kr_str_drop(&w.text);
    if (w.ms > 0) kr_time_sleep_ms(w.ms);
    if (w.depth > 0) {
        for (int i = 0; i < 2; i++) {
            Work next = {kr_str_from_view(kr_strview_lit("hello world", 11)), w.depth - 1, 0};
            kr_spawn(work, &next, sizeof(next));
        }
    }
    end();
}

static void spawn(int depth, int ms) {
    Work w = {kr_str_from_view(kr_strview_lit("hello world", 11)), depth, ms};
    kr_spawn(work, &w, sizeof(w));
}

/* Ends when this many tasks have run at once. Tasks that only sleep for a while may run
 * one after the other when the computer is busy. */
static void together(void* args) {
    int wanted;
    memcpy(&wanted, args, sizeof(wanted));
    int64_t start = kr_time_timer_ns();
    begin();
    while (atomic_load(&most_running) < wanted) {
        CHECK(ms_since(start) < 60000, "tasks have to run at once");
        kr_time_sleep_ms(1);
    }
    end();
}

/* Starts `n` tasks that all run at once. */
static void spawn_together(int n) {
    atomic_store(&most_running, 0);
    for (int i = 0; i < n; i++) kr_spawn(together, &n, sizeof(n));
}

static atomic_int step;

static void wait_for_step(int wanted) {
    while (atomic_load(&step) < wanted) kr_time_sleep_ms(1);
}

static void end_at_step(void* args) {
    int when;
    memcpy(&when, args, sizeof(when));
    wait_for_step(when);
}

/* Uses more than 4 KB of stack for each level, and touches all of it. */
static KR_NOINLINE int deep(int levels) {
    volatile char part[4096];
    for (size_t i = 0; i < sizeof(part); i += 512) part[i] = 1;
    return levels == 0 ? part[0] : deep(levels - 1) + part[512];
}

static void large_stack(void* args) {
    (void)args;
    CHECK(deep(1400) == 1401, "room for 6 MB on the stack");
    atomic_fetch_add(&ended, 1);
}

/* One of two tasks that need each other. */
static void meet(void* args) {
    KrChannel* c[2];
    memcpy(c, args, sizeof(c));
    int v = 1;
    CHECK(kr_channel_send(c[0], &v, 20000) == KR_CHANNEL_OK, "send");
    CHECK(kr_channel_take(c[1], &v, 20000) == KR_CHANNEL_OK, "the other task has to run too");
}

/* Starts more tasks than can run, one after the other. */
static void start_many(void* args) {
    (void)args;
    for (int i = 0; i < 50; i++) spawn(0, 1);
}

static size_t threads_now(void) {
    pthread_mutex_t* l = kr_tasks_lock();
    size_t n = kr_tasks.threads;
    kr_sys_unlock(l);
    return n;
}

/* How long a thread waits for a task before it ends. */
static void idle_time(int64_t ms) {
    pthread_mutex_t* l = kr_tasks_lock();
    kr_tasks.idle_ms = ms;
    kr_sys_unlock(l);
}

static void tasks(void) {
    CHECK(kr_tasks_wait(-1), "nothing to wait for");
    kr_tasks_limit(4);
    for (int i = 0; i < 3000; i++) spawn(0, 0);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 3000, "every task ran");
    spawn_together(4);
    for (int i = 0; i < 40; i++) spawn(0, 5);
    CHECK(kr_tasks_wait(-1), "wait");
    CHECK(atomic_load(&most_running) == 4, "as many at once as the limit");
    CHECK(threads_now() <= 4, "no more threads than the limit");

    /* Tasks that start tasks. */
    kr_tasks_limit(64);
    atomic_store(&ended, 0);
    spawn(5, 0);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 63, "tasks of tasks");

    int64_t start = kr_time_timer_ns();
    int when = 1;
    kr_spawn(end_at_step, &when, sizeof(when));
    CHECK(!kr_tasks_wait(0), "still running");
    CHECK(!kr_tasks_wait(50), "still running after a while");
    CHECK(ms_since(start) >= 50, "it waited");
    atomic_store(&step, 1);
    CHECK(kr_tasks_wait(-1), "ended");
    atomic_store(&ended, 0);
    spawn(0, 100);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 1, "it waited until the end");

    /* Two tasks in a row never get the same thread, also when just one is waiting. */
    KrChannel* c[2] = {kr_channel_new(1, sizeof(int)), kr_channel_new(1, sizeof(int))};
    KrChannel* other[2] = {c[1], c[0]};
    for (int i = 0; i < 50; i++) {
        kr_tasks_limit(1);
        while (threads_now() != 1) {
            CHECK(ms_since(start) < 60000, "one thread stays");
            kr_time_sleep_ms(1);
        }
        kr_tasks_limit(8);
        kr_spawn(meet, c, sizeof(c));
        kr_spawn(meet, other, sizeof(other));
        CHECK(kr_tasks_wait(-1), "wait");
    }
    channel_free(c[0]);
    channel_free(c[1]);

    /* A task that often waits in `spawn` is no reason to panic. */
    kr_tasks_limit(3);
    atomic_store(&ended, 0);
    kr_spawn(start_many, NULL, 0);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 50, "a task that starts many");
    kr_tasks_limit(64);

    kr_spawn(large_stack, NULL, 0);
    CHECK(kr_tasks_wait(-1), "wait");

    /* A lower limit ends the threads that are too many. */
    idle_time(600000);
    spawn_together(20);
    CHECK(kr_tasks_wait(-1) && threads_now() >= 20, "many threads");
    kr_tasks_limit(3);
    start = kr_time_timer_ns();
    while (threads_now() > 3) {
        /* Sooner than threads that only have nothing to do. */
        CHECK(ms_since(start) < 60000, "threads above the limit have to end");
        kr_time_sleep_ms(1);
    }
    atomic_store(&most_running, 0);
    for (int i = 0; i < 12; i++) spawn(0, 5);
    CHECK(kr_tasks_wait(-1) && atomic_load(&most_running) <= 3, "the lower limit");

    /* Threads with nothing to do end, and tasks work after that. */
    const int idle_ms = 5;
    idle_time(idle_ms);
    kr_tasks_limit(8);
    spawn_together(8); /* so that every thread sees the new time */
    start = kr_time_timer_ns();
    while (threads_now() > 0) {
        CHECK(ms_since(start) < 20000, "idle threads have to end");
        kr_time_sleep_ms(1);
    }
    /* Give each thread just enough time to be about to end. */
    atomic_store(&ended, 0);
    for (int i = 0; i < 100; i++) {
        spawn(0, 0);
        kr_time_sleep_ms(idle_ms - 1 + i % 3);
    }
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 100, "every task ran");
}

static void* spawn_often(void* arg) {
    (void)arg;
    for (int i = 0; i < 400; i++) spawn(0, 0);
    return NULL;
}

/* The limit goes up and down while many others start tasks. */
static void changes(void) {
    idle_time(1);
    pthread_t threads[THREADS];
    for (int i = 0; i < THREADS; i++) {
        CHECK(pthread_create(&threads[i], NULL, spawn_often, NULL) == 0, "thread");
    }
    uint32_t x = 1;
    while (atomic_load(&ended) < THREADS * 400) {
        x = x * 1103515245u + 12345u;
        kr_tasks_limit(1u + (x >> 16) % 5u);
        if (x >> 28 == 0) kr_time_sleep_ms(2);
    }
    for (int i = 0; i < THREADS; i++) pthread_join(threads[i], NULL);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == THREADS * 400, "every task ran once");
}

static void no_threads(void) {
    kr_tasks_limit(50);
    spawn_together(2);
    while (atomic_load(&most_running) < 2) kr_time_sleep_ms(1);
    refuse_threads = true;
    size_t threads = threads_now();
    for (int i = 0; i < 20; i++) spawn(0, 1);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 22, "the threads there are do it all");
    CHECK(threads_now() == threads, "no new threads");
    CHECK((size_t)atomic_load(&most_running) <= threads, "one task for each thread");
}

/* ---- Waiting tasks ---- */

static atomic_int here;

static void until(atomic_int* what, int wanted) {
    int64_t start = kr_time_timer_ns();
    while (atomic_load(what) < wanted) {
        CHECK(ms_since(start) < 60000, "this takes too long");
        kr_time_sleep_ms(1);
    }
}

static void take_one(void* args) {
    KrChannel* c = *(KrChannel**)args;
    int v = 0;
    atomic_fetch_add(&here, 1);
    CHECK(kr_channel_take(c, &v, -1) == KR_CHANNEL_OK && v == 5, "take");
    atomic_fetch_add(&ended, 1);
}

static void send_one(void* args) {
    KrChannel* c = *(KrChannel**)args;
    int v = 5;
    atomic_fetch_add(&here, 1);
    CHECK(kr_channel_send(c, &v, -1) == KR_CHANNEL_OK, "send");
    atomic_fetch_add(&ended, 1);
}

typedef struct Held {
    KrMutex lock;
    int64_t count;
    int inside;
} Held;

static Held held;

/* Keeps the lock while it waits, so it can go on on another thread before it unlocks. */
static void lock_and_wait(void* args) {
    int times;
    memcpy(&times, args, sizeof(times));
    atomic_fetch_add(&here, 1);
    for (int i = 0; i < times; i++) {
        kr_mutex_lock(held.lock);
        CHECK(held.inside++ == 0, "only one at a time");
        held.count++;
        if (i % 2 == 0) kr_task_yield();
        if (i % 50 == 49) kr_task_sleep_ms(1);
        CHECK(held.inside-- == 1, "still only one");
        kr_mutex_unlock(held.lock);
    }
    atomic_fetch_add(&ended, 1);
}

static atomic_bool greedy;

static void lock_all_the_time(void* args) {
    (void)args;
    while (atomic_load(&greedy)) {
        kr_mutex_lock(held.lock);
        for (int i = 0; i < 100; i++) held.count++;
        kr_mutex_unlock(held.lock);
    }
}

static void lock_politely(void* args) {
    (void)args;
    for (int i = 0; i < 50; i++) {
        kr_mutex_lock(held.lock);
        held.count++;
        kr_mutex_unlock(held.lock);
        kr_task_sleep_ms(1);
    }
    atomic_store(&greedy, false);
}

static void spawn_more(void* args) {
    (void)args;
    atomic_fetch_add(&here, 1);
    spawn(0, 0);
}

static void until_all_wait(void* args) {
    (void)args;
    while (atomic_load(&step) < 1) kr_task_sleep_ms(1);
}

/* Somebody can win just before the limit, and still prepare something after it. The waiter
 * may not go on before that is done. */
typedef struct LateWin {
    KrWait wait;
    int prepared;
} LateWin;

static void* win_late(void* arg) {
    LateWin* w = (LateWin*)arg;
    CHECK(kr_wait_win(&w->wait, 5), "nobody else wins");
    kr_time_sleep_ms(30);
    w->prepared = 1;
    kr_wait_wake(&w->wait);
    return NULL;
}

static void wait_for_late_win(void* unused) {
    (void)unused;
    LateWin w = {.prepared = 0};
    pthread_t thread;
    kr_wait_start(&w.wait);
    CHECK(pthread_create(&thread, NULL, win_late, &w) == 0, "thread");
    while (atomic_load(&w.wait.won) == 0) sched_yield();
    int won = kr_wait(&w.wait, kr_time_limit(5));
    CHECK(won == 5 && w.prepared == 1, "the winner is ready");
    pthread_join(thread, NULL);
}

static void waits(void) {
    const int n = 1000;
    CHECK((size_t)n > 2 * KR_THREADS_MOST, "if each kept a thread, not all could wait at once");
    kr_tasks_limit((size_t)n + 10);
    for (int full = 0; full < 2; full++) {
        KrChannel* c = kr_channel_new(1, sizeof(int));
        int v = 5;
        if (full) CHECK(kr_channel_send(c, &v, 0) == 0, "send");
        for (int i = 0; i < n; i++) kr_spawn(full ? send_one : take_one, &c, sizeof(c));
        until(&here, n);
        for (int i = 0; i < n + full; i++) {
            if (full) CHECK(kr_channel_take(c, &v, -1) == 0 && v == 5, "take");
            else CHECK(kr_channel_send(c, &v, -1) == 0, "send");
        }
        CHECK(kr_tasks_wait(60000) && atomic_load(&ended) == n, "all of them go on");
        atomic_store(&ended, 0);
        atomic_store(&here, 0);
        channel_free(c);
    }

    held.lock = kr_mutex_new();
    kr_mutex_lock(held.lock);
    int times = 1;
    for (int i = 0; i < n; i++) kr_spawn(lock_and_wait, &times, sizeof(times));
    until(&here, n);
    kr_mutex_unlock(held.lock);
    CHECK(kr_tasks_wait(60000) && held.count == n, "each had the lock once");

    /* Tasks, threads and the main thread, all at once. */
    held.count = 0;
    atomic_store(&ended, 0);
    times = 300;
    for (int i = 0; i < 20; i++) kr_spawn(lock_and_wait, &times, sizeof(times));
    for (int i = 0; i < 4; i++) kr_spawn_os(lock_and_wait, &times, sizeof(times));
    lock_and_wait(&times);
    CHECK(kr_tasks_wait(60000) && atomic_load(&ended) == 25, "nobody is forgotten");
    CHECK(held.count == 25 * 300, "every step counts");

    /* After some time, the one who waits gets it before the one who is faster. */
    for (int i = 0; i < 20; i++) {
        kr_mutex_lock(held.lock);
        held.count = 0;
        times = 1;
        (i % 2 == 0 ? kr_spawn : kr_spawn_os)(lock_and_wait, &times, sizeof(times));
        for (bool waits = false; !waits;) {
            kr_time_sleep_ms(1);
            kr_sys_lock(&held.lock.lock->lock);
            waits = held.lock.lock->first != NULL;
            kr_sys_unlock(&held.lock.lock->lock);
        }
        kr_time_sleep_ms(3);
        kr_mutex_unlock(held.lock);
        kr_mutex_lock(held.lock);
        CHECK(held.count == 1, "the other one was first");
        kr_mutex_unlock(held.lock);
        CHECK(kr_tasks_wait(60000), "wait");
    }

    /* Those who take it all the time do not keep it from the others. */
    atomic_store(&greedy, true);
    for (int i = 0; i < 4; i++) kr_spawn(lock_all_the_time, NULL, 0);
    kr_spawn_os(lock_all_the_time, NULL, 0);
    kr_spawn(lock_politely, NULL, 0);
    CHECK(kr_tasks_wait(60000), "everybody gets the lock");
    kr_mutex_drop(&held.lock);

    /* Tasks that wait in `spawn` keep no threads either. The first one keeps its place, so
     * nobody can go on before it ends. */
    atomic_store(&here, 0);
    atomic_store(&ended, 0);
    atomic_store(&step, 0);
    kr_tasks_limit((size_t)n + 1);
    kr_spawn(until_all_wait, NULL, 0);
    for (int i = 0; i < n; i++) kr_spawn(spawn_more, NULL, 0);
    until(&here, n);
    atomic_store(&step, 1);
    CHECK(kr_tasks_wait(60000) && atomic_load(&ended) == n, "all could start another one");

    for (int in_task = 0; in_task < 2; in_task++) {
        if (in_task) kr_spawn(wait_for_late_win, NULL, 0);
        else wait_for_late_win(NULL);
        kr_tasks_wait(-1);
    }
}

/* ---- Crowd ---- */

typedef enum CrowdWhat {
    CROWD_USES,    /* has the lock once */
    CROWD_IS_FREE, /* needs no lock */
    CROWD_ANSWERS, /* somebody waits for it */
    CROWD_ASKS,    /* the same, but first it waits for `n` more, one after the other */
    CROWD_HAS_TWO, /* the same, but first it has the second lock and waits for a new one */
} CrowdWhat;

typedef struct CrowdTask {
    CrowdWhat what;
    int n;
    KrChannel* answer;
} CrowdTask;

static KrMutex crowd_lock;
static KrMutex second_lock;
static int crowd_count;       /* needs the lock */
static int crowd_us;          /* so long everybody works before it wants the lock */
static int crowd_after_us;    /* and so long after it */
static atomic_int crowd_here; /* tasks that have started and not ended */
static atomic_int crowd_most;
static atomic_int crowd_free;

static void in_crowd(void* args);

static void crowd_spawn(CrowdTask t) { kr_spawn(in_crowd, &t, sizeof(t)); }

static void spin_us(int us) {
    int64_t from = kr_time_timer_ns();
    while (kr_time_timer_ns() - from < (int64_t)us * 1000) {}
}

/* Waits for a new task. */
static void crowd_ask(CrowdWhat what, int n) {
    KrChannel* answer = kr_channel_new(1, sizeof(int));
    int v;
    crowd_spawn((CrowdTask){.what = what, .n = n, .answer = answer});
    CHECK(kr_channel_take(answer, &v, -1) == KR_CHANNEL_OK && v == n, "the answer");
    channel_free(answer);
}

static void in_crowd(void* args) {
    CrowdTask t;
    memcpy(&t, args, sizeof(t));
    int now = atomic_fetch_add(&crowd_here, 1) + 1;
    for (int most = atomic_load(&crowd_most); now > most;) {
        if (atomic_compare_exchange_weak(&crowd_most, &most, now)) break;
    }
    if (t.what == CROWD_USES) {
        spin_us(crowd_us);
        kr_mutex_lock(crowd_lock);
        crowd_count++;
        kr_mutex_unlock(crowd_lock);
        atomic_fetch_sub(&crowd_here, 1);
        spin_us(crowd_after_us);
        atomic_fetch_add(&crowd_here, 1);
    } else if (t.what == CROWD_ASKS && t.n > 0) {
        crowd_ask(CROWD_ASKS, t.n - 1);
    } else if (t.what == CROWD_HAS_TWO) {
        kr_mutex_lock(second_lock);
        crowd_ask(CROWD_ANSWERS, 0);
        kr_mutex_unlock(second_lock);
    } else if (t.what == CROWD_IS_FREE) {
        atomic_fetch_add(&crowd_free, 1);
    }
    atomic_fetch_sub(&crowd_here, 1);
    if (t.answer != NULL) CHECK(kr_channel_send(t.answer, &t.n, -1) == KR_CHANNEL_OK, "send");
}

static void other_is_free(void* args) {
    (void)args;
    atomic_fetch_add(&crowd_free, 1);
}

static void crowd_starts(int n) {
    crowd_count = 0;
    atomic_store(&crowd_most, 0);
    atomic_store(&crowd_free, 0);
    for (int i = 0; i < n; i++) crowd_spawn((CrowdTask){.what = CROWD_USES});
}

static void crowd_ends(int n) {
    CHECK(kr_tasks_wait(60000) && crowd_count == n, "each had the lock once");
}

/* Somebody has the lock for long, but only once. Those who have come until then wait for it, and that must
 * not go on until all of them have come. Returns how many there were at once. */
static int crowd_goes_away(int after_us) {
    kr_mutex_lock(crowd_lock);
    crowd_us = 100;
    crowd_after_us = after_us;
    crowd_starts(3000);
    while (atomic_load(&crowd_here) < 200) {}
    kr_time_sleep_ms(2); /* so each of them gets the lock from the one before */
    kr_mutex_unlock(crowd_lock);
    crowd_ends(3000);
    crowd_us = 0;
    crowd_after_us = 0;
    return atomic_load(&crowd_most);
}

/* A task or thread that has the lock needs a new task, which comes after all that want the lock. */
typedef enum CrowdHolder {
    HOLDER_WAITS,
    HOLDER_YIELDS,
    HOLDER_CALCULATES,
    HOLDER_SLEEPS, /* its whole thread, if it is no task */
    HOLDER_ASKS,
    HOLDER_HAS_TWO,
    HOLDER_CATCHES, /* waits in a function whose crash would be caught */
    HOLDERS,
} CrowdHolder;

typedef struct CrowdHold {
    CrowdHolder how;
    int others;
} CrowdHold;

static void asks_in_catch(void* unused) {
    (void)unused;
    crowd_ask(CROWD_ANSWERS, 0);
}

static void has_crowd_lock(void* args) {
    CrowdHold h;
    memcpy(&h, args, sizeof(h));
    kr_mutex_lock(crowd_lock);
    crowd_starts(h.others);
    if (h.how == HOLDER_WAITS) {
        crowd_ask(CROWD_ANSWERS, 0);
    } else if (h.how == HOLDER_ASKS) {
        crowd_ask(CROWD_ASKS, 20);
    } else if (h.how == HOLDER_HAS_TWO) {
        crowd_ask(CROWD_HAS_TWO, 0);
    } else if (h.how == HOLDER_CATCHES) {
#if defined(KR_CLEANS_UP)
        CHECK(!kr_crash_catch(asks_in_catch, NULL), "it does not crash");
#else
        asks_in_catch(NULL);
#endif
    } else {
        crowd_spawn((CrowdTask){.what = CROWD_IS_FREE});
        while (atomic_load(&crowd_free) == 0) {
            if (h.how == HOLDER_YIELDS) kr_task_yield();
            else if (h.how == HOLDER_SLEEPS) kr_task_sleep_ms(1);
        }
    }
    kr_mutex_unlock(crowd_lock);
}

static void crowd_never_stands_still(void) {
    static const int others[] = {1, 100, 2000};
    for (int how = 0; how < HOLDERS; how++) {
        for (int k = 0; k < 6; k++) {
            CrowdHold h = {(CrowdHolder)how, others[k / 2]};
            if (k % 2 == 0) kr_spawn(has_crowd_lock, &h, sizeof(h));
            else has_crowd_lock(&h);
            CHECK(kr_tasks_wait(60000), "nobody waits forever for a new task");
            CHECK(crowd_count == h.others, "each had the lock once");
        }
    }
}

static int new_after; /* how many had the lock before all the new tasks have begun. Needs the lock */
static atomic_int new_left;

static void is_new(void* args) {
    (void)args;
    atomic_fetch_sub(&new_left, 1);
}

/* So many want the lock that each of them waits for long, and is given it by the one before. */
static void has_lock_often(void* args) {
    int times;
    memcpy(&times, args, sizeof(times));
    atomic_fetch_add(&crowd_here, 1);
    for (int i = 0; i < times && atomic_load(&new_left) > 0; i++) {
        kr_mutex_lock(crowd_lock);
        for (int n = atomic_load(&new_left); new_after == 0 && n > 0; n--) kr_spawn(is_new, NULL, 0);
        spin_us(times > 1 ? 10 : 0);
        if (atomic_load(&new_left) > 0) new_after++;
        kr_mutex_unlock(crowd_lock);
    }
    atomic_fetch_sub(&crowd_here, 1);
}

/* If the only worker is busy for long, the watcher starts another one. Returns whether it could do that. If somebody
 * has just asked it to look, it would still do so once, and then help again. So that is taken back too. */
static bool crowd_no_help(void) {
    kr_tasks_lock();
    bool helps = atomic_exchange(&kr_tasks.look_helps, false);
    atomic_store(&kr_tasks.looks, false);
    kr_sys_unlock(&kr_tasks.lock);
    return helps;
}

/* With one worker. Many tasks give a lock to each other, and the first one starts `n` new tasks. Those still
 * begin soon. Returns how many had the lock before the last of them. */
static int crowd_lets_new_begin(int tasks, int times, int n) {
    kr_mutex_lock(crowd_lock);
    new_after = 0;
    atomic_store(&new_left, n);
    for (int i = 0; i < tasks; i++) kr_spawn(has_lock_often, &times, sizeof(times));
    while (atomic_load(&crowd_here) < tasks) {}
    kr_time_sleep_ms(2);
    kr_mutex_unlock(crowd_lock);
    CHECK(kr_tasks_wait(60000), "all of them end");
    return new_after;
}

static int free_yields; /* how often the one with the lock had to yield, at least */

/* It keeps the lock until those who do not need it have run. */
static void waits_for_the_free(void* args) {
    int yields = 0;
    CrowdHold h;
    memcpy(&h, args, sizeof(h));
    kr_mutex_lock(crowd_lock);
    crowd_starts(100);
    for (int i = 0; i < h.others; i++) kr_spawn(other_is_free, NULL, 0);
    while (atomic_load(&crowd_free) < h.others) {
        if (h.how == HOLDER_YIELDS) kr_task_yield();
        yields++;
    }
    if (kr_task_here() != NULL && h.how == HOLDER_YIELDS && yields < free_yields) free_yields = yields;
    kr_mutex_unlock(crowd_lock);
}

/* The others go on while it calculates or yields. */
static void crowd_lets_others_go_on(bool one) {
    free_yields = INT_MAX;
    for (int how = HOLDER_YIELDS; how <= HOLDER_CALCULATES; how++) {
        for (int k = 0; k < 4; k++) {
            CrowdHold h = {(CrowdHolder)how, 1000};
            if (k % 2 == 1 && how == HOLDER_CALCULATES) waits_for_the_free(&h);
            else kr_spawn(waits_for_the_free, &h, sizeof(h));
            crowd_ends(100);
        }
    }
    if (getenv("SHOW") != NULL) printf("%d yields\n", free_yields);
#if defined(KR_CLEANS_UP)
    /* It has a lock, so the others have every eighth turn. The 100 that want the lock do not end, and then the
     * next one may only begin after 64 turns. */
    int most = 1000 * 8 + 100 * 64 + 200;
#else
    /* Here it is like all that yield, and the 100 begin one in 10 us. Meanwhile it often is the only one. */
    int most = 50000;
#endif
    CHECK(!one || free_yields <= most, "after it yields, all that are ready have their turn");
}

#if defined(KR_CLEANS_UP)
static int begun_while_yielding;

static void yields_with_lock(void* args) {
    int others = *(int*)args;
    kr_mutex_lock(crowd_lock);
    for (int i = 0; i < others; i++) kr_spawn(other_is_free, NULL, 0);
    for (int i = 0; i < 160; i++) kr_task_yield();
    begun_while_yielding = atomic_load(&crowd_free);
    kr_mutex_unlock(crowd_lock);
}

/* With one worker. Whoever yields with a lock goes on before all the new tasks, but not all the time. */
static void crowd_yields_with_lock(bool show) {
    int least = 1000;
    for (int round = 0; round < 10; round++) {
        /* All of a few are in the queue of the worker. Of many, some are in the list for all workers. */
        int others = round % 2 == 0 ? 100 : 1000;
        atomic_store(&crowd_free, 0);
        kr_spawn(yields_with_lock, &others, sizeof(others));
        CHECK(kr_tasks_wait(60000), "all of them end");
        CHECK(begun_while_yielding >= 10, "the others have a turn while somebody yields with a lock");
        if (begun_while_yielding < least) least = begun_while_yielding;
    }
    if (show) printf("%d new tasks began while one yielded 160 times with a lock\n", least);
    CHECK(least <= 40, "whoever yields with a lock is back soon");
}
#endif

#define CROWD_TASKS 4000
static KrMutex turns_lock;
static int turns[CROWD_TASKS]; /* needs the lock */
static int turns_tasks;
static int turns_begun;
static int turns_before_last; /* the most turns that one had when the last one had its first */
static bool turns_sleep;      /* they wait between their turns, or yield */

static void takes_turns(void* args) {
    int me;
    memcpy(&me, (char*)args + sizeof(void*), sizeof(me));
    bool all = false;
    for (int i = 0; i < 30 && !all; i++) {
        kr_mutex_lock(turns_lock);
        spin_us(turns_sleep ? 5 : 100);
        if (turns[me]++ == 0 && ++turns_begun == turns_tasks) {
            for (int k = 0; k < turns_tasks; k++) {
                if (turns[k] > turns_before_last) turns_before_last = turns[k];
            }
        }
        all = turns_begun == turns_tasks;
        kr_mutex_unlock(turns_lock);
        if (turns_sleep) kr_task_sleep_ms(1);
        else kr_task_yield();
    }
}

/* Those who come back to a lock again and again do not overtake those who have not begun. */
static int crowd_takes_turns(void) {
    memset(turns, 0, sizeof(turns));
    turns_tasks = turns_sleep ? CROWD_TASKS : 100;
    turns_begun = 0;
    turns_before_last = 0;
    for (int i = 0; i < turns_tasks; i++) {
        struct {
            void* function;
            int me;
        } args = {&turns_lock, i};
        kr_spawn(takes_turns, &args, sizeof(args));
    }
    CHECK(kr_tasks_wait(60000) && turns_begun == turns_tasks, "all of them end");
    return turns_before_last;
}

#define CROWD_LOCKS 16
static KrMutex crowd_locks[CROWD_LOCKS];
static atomic_int locks_used;

static void uses_one_of_many(void* args) {
    int which;
    memcpy(&which, args, sizeof(which));
    kr_mutex_lock(crowd_locks[which]);
    spin_us(20);
    kr_mutex_unlock(crowd_locks[which]);
    atomic_fetch_add(&locks_used, 1);
}

/* Workers take tasks from each other all the time, and hold some of them back. */
static void crowd_with_many_locks(int n) {
    atomic_store(&locks_used, 0);
    for (int i = 0; i < CROWD_LOCKS; i++) crowd_locks[i] = kr_mutex_new();
    for (int i = 0; i < n; i++) {
        int which = i % CROWD_LOCKS;
        kr_spawn(uses_one_of_many, &which, sizeof(which));
    }
    CHECK(kr_tasks_wait(60000) && atomic_load(&locks_used) == n, "no task is lost");
    for (int i = 0; i < CROWD_LOCKS; i++) kr_mutex_drop(&crowd_locks[i]);
}

#define WOKEN_EACH 250
static KrChannel* woken_from[CROWD_LOCKS];
static atomic_int woken;

static void is_woken(void* args) {
    int which;
    int v;
    memcpy(&which, args, sizeof(which));
    CHECK(kr_channel_take(woken_from[which], &v, -1) == KR_CHANNEL_OK, "take");
    atomic_fetch_add(&woken, 1);
}

static void wakes_many(void* args) {
    int which;
    memcpy(&which, args, sizeof(which));
    for (int i = 0; i < WOKEN_EACH; i++) {
        CHECK(kr_channel_send(woken_from[which], &i, -1) == KR_CHANNEL_OK, "send");
    }
}

/* So several workers have nearly as many woken tasks as they have room for, and take them from each other. */
static void crowd_of_woken(void) {
    atomic_store(&woken, 0);
    for (int i = 0; i < CROWD_LOCKS; i++) woken_from[i] = kr_channel_new(1, sizeof(int));
    for (int i = 0; i < CROWD_LOCKS * WOKEN_EACH; i++) {
        int which = i % CROWD_LOCKS;
        kr_spawn(is_woken, &which, sizeof(which));
    }
    for (int i = 0; i < CROWD_LOCKS; i++) kr_spawn(wakes_many, &i, sizeof(i));
    CHECK(kr_tasks_wait(60000), "no woken task is lost");
    CHECK(atomic_load(&woken) == CROWD_LOCKS * WOKEN_EACH, "each has its value");
    for (int i = 0; i < CROWD_LOCKS; i++) channel_free(woken_from[i]);
}

static int runs_before; /* rounds in which the other one ran first */
static _Atomic(KrWait*) other_wait;

static void other_is_woken(void* args) {
    (void)args;
    KrWait w;
    kr_wait_start(&w);
    atomic_store(&other_wait, &w);
    CHECK(kr_wait(&w, KR_TIME_NEVER) == 1, "it goes on");
    atomic_fetch_add(&crowd_free, 1);
}

/* It has stopped, and then it is ready again, and in turn. One that only yields would not count: it lets all others go
 * first, also those that come later. */
static void starts_the_other(void) {
    KrReady ready = {{NULL, NULL, 0}};
    atomic_store(&other_wait, NULL);
    kr_spawn(other_is_woken, NULL, 0);
    while (atomic_load(&other_wait) == NULL) kr_task_yield();
    KrWait* w = atomic_load(&other_wait);
    while (atomic_load(&w->task->state) != KR_TASK_WAITS) kr_task_yield();
    CHECK(kr_wait_win(w, 1), "nobody else wakes it up");
    kr_wait_wake_with(w, &ready);
    kr_ready_end(&ready);
}

/* Like one whose bytes come from the network just before it stops. */
static void is_woken_early(void* args) {
    (void)args;
    KrWait w;
    KrReady ready = {{NULL, NULL, 0}};
    int free_before = atomic_load(&crowd_free);
    starts_the_other();
    kr_wait_start(&w);
    CHECK(kr_wait_win(&w, 1), "nobody else wakes it up");
    kr_wait_wake_with(&w, &ready);
    kr_ready_end(&ready);
    CHECK(kr_wait(&w, KR_TIME_NEVER) == 1, "it goes on");
    if (atomic_load(&crowd_free) > free_before) runs_before++;
}

static _Atomic(KrWait*) network_waits;

/* The same, but it has stopped long before. */
static void is_woken_late(void* args) {
    (void)args;
    KrWait w;
    kr_wait_start(&w);
    atomic_store(&network_waits, &w);
    CHECK(kr_wait(&w, KR_TIME_NEVER) == 1, "it goes on");
    if (atomic_load(&crowd_free) > 0) runs_before++;
}

static void wakes_like_the_network(void* args) {
    (void)args;
    KrReady ready = {{NULL, NULL, 0}};
    while (atomic_load(&network_waits) == NULL) kr_task_yield();
    KrWait* w = atomic_load(&network_waits);
    while (atomic_load(&w->task->state) != KR_TASK_WAITS) kr_task_yield();
    atomic_store(&crowd_free, 0);
    starts_the_other();
    CHECK(kr_wait_win(w, 1), "nobody else wakes it up");
    kr_wait_wake_with(w, &ready);
    kr_ready_end(&ready);
}

/* They have to wait for their turn, like all others from the network. */
static void crowd_woken_in_turn(void) {
    for (int late = 0; late < 2; late++) {
        runs_before = 0;
        for (int round = 0; round < 40; round++) {
            atomic_store(&network_waits, NULL);
            kr_spawn(late ? is_woken_late : is_woken_early, NULL, 0);
            if (late) kr_spawn(wakes_like_the_network, NULL, 0);
            CHECK(kr_tasks_wait(60000), "all of them end");
        }
        if (getenv("SHOW") != NULL) printf("late %d: %d of 40 in turn\n", late, runs_before);
        CHECK(runs_before >= 30, "it does not overtake those that are ready");
    }
}

/* Tasks that have begun and not ended. */
static atomic_int begun_now;
static atomic_int begun_most;
static atomic_bool hogs_stop;

static void begins(void) {
    int n = atomic_fetch_add(&begun_now, 1) + 1;
    int most = atomic_load(&begun_most);
    while (n > most && !atomic_compare_exchange_weak(&begun_most, &most, n)) {}
}

typedef struct PairHalf {
    KrChannel* from;
    KrChannel* to;
    int times; /* 0: until `hogs_stop` */
    bool starts;
} PairHalf;

static void is_half(void* args) {
    PairHalf h;
    memcpy(&h, args, sizeof(h));
    begins();
    int n = 1;
    if (h.starts) CHECK(kr_channel_send(h.to, &n, -1) == KR_CHANNEL_OK, "the other one is there");
    for (int i = 0; h.times == 0 || i < h.times; i++) {
        if (kr_channel_take(h.from, &n, -1) != KR_CHANNEL_OK) break;
        if (h.times == 0 && atomic_load(&hogs_stop)) break;
        if (kr_channel_send(h.to, &n, -1) != KR_CHANNEL_OK) break;
    }
    kr_channel_close(h.to);
    atomic_fetch_sub(&begun_now, 1);
}

static void starts_pair(KrChannel** c, int times) {
    for (int i = 0; i < 2; i++) c[i] = kr_channel_new(2, sizeof(int));
    for (int i = 0; i < 2; i++) {
        PairHalf h = {c[i], c[1 - i], times, i == 0};
        kr_spawn(is_half, &h, sizeof(h));
    }
}

#define PAIRS 1000

/* Pairs that need many turns. If all of them began at once, all would need a stack. */
static int crowd_of_pairs(void) {
    static KrChannel* c[PAIRS][2];
    atomic_store(&begun_most, 0);
    for (int i = 0; i < PAIRS; i++) starts_pair(c[i], 50);
    CHECK(kr_tasks_wait(60000), "all pairs end");
    for (int i = 0; i < PAIRS * 2; i++) channel_free(c[i / 2][i % 2]);
    return atomic_load(&begun_most);
}

static KrChannel* news_wait;
static atomic_int news_begun;

static void begins_and_waits(void* args) {
    (void)args;
    int n;
    atomic_fetch_add(&news_begun, 1);
    CHECK(kr_channel_take(news_wait, &n, -1) == KR_CHANNEL_CLOSED, "it waits for the end");
}

static void ends_at_once(void* args) {
    (void)args;
    atomic_fetch_add(&news_begun, 1);
}

static _Atomic int64_t only_calculates_ns; /* so long it has worked */
static atomic_bool only_calculates_stop;

static void* only_calculates(void* arg) {
    while (!atomic_load(&only_calculates_stop)) {
        struct timespec t;
        clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t);
        atomic_store(&only_calculates_ns, (int64_t)t.tv_sec * 1000000000 + t.tv_nsec);
    }
    return arg;
}

/* These pairs always have a task that is ready, and never end on their own. New ones begin all the same, also
 * if none of them ends. Returns how many us that took for each. The clock for that is a thread that only calculates:
 * if other programs need the processors, it gets less time, as the workers do. But if a worker sleeps, it goes on.
 * When the pairs have ended and nothing is left to do, five more begin, one after the other. `waits` is how often
 * the worker thought that it was too early for one of those. How long they take says little: on a busy computer, a
 * thread that has worked hard can wait for more than 10 ms until it runs again. */
static int crowd_with_hogs(int n, int* waits) {
    enum { HOGS = 32 };
    KrChannel* c[HOGS][2];
    atomic_store(&hogs_stop, false);
    atomic_store(&news_begun, 0);
    news_wait = kr_channel_new(1, sizeof(int));
    for (int i = 0; i < HOGS; i++) starts_pair(c[i], 0);
    pthread_t beside;
    atomic_store(&only_calculates_ns, 0);
    atomic_store(&only_calculates_stop, false);
    CHECK(pthread_create(&beside, NULL, only_calculates, NULL) == 0, "thread");
    while (atomic_load(&only_calculates_ns) < 2000000) kr_time_sleep_ms(1);
    int64_t start = kr_time_timer_ns();
    int64_t worked = atomic_load(&only_calculates_ns);
    for (int i = 0; i < n; i++) kr_spawn(begins_and_waits, NULL, 0);
    while (atomic_load(&news_begun) < n && kr_time_timer_ns() - start < 20000000000) kr_time_sleep_ms(1);
    int64_t took = atomic_load(&only_calculates_ns) - worked;
    atomic_store(&only_calculates_stop, true);
    CHECK(pthread_join(beside, NULL) == 0, "join");
    CHECK(atomic_load(&news_begun) == n, "new tasks begin although others are always ready");
    atomic_store(&hogs_stop, true);
    while (atomic_load(&begun_now) > 0) kr_time_sleep_ms(1);
    kr_time_sleep_ms(1);
    int before = atomic_load(&naps);
    for (int i = 1; i <= 5; i++) {
        kr_spawn(ends_at_once, NULL, 0);
        while (atomic_load(&news_begun) < n + i) kr_time_sleep_ms(1);
    }
    *waits = atomic_load(&naps) - before;
    kr_channel_close(news_wait);
    CHECK(kr_tasks_wait(60000), "all of them end");
    for (int i = 0; i < HOGS * 2; i++) channel_free(c[i / 2][i % 2]);
    channel_free(news_wait);
    return (int)(took / n / 1000);
}

static void uses_quick_lock(void* args) {
    (void)args;
    begins();
    for (int i = 0; i < 100; i++) {
        kr_mutex_lock(crowd_lock);
        crowd_count++;
        kr_mutex_unlock(crowd_lock);
    }
    atomic_fetch_sub(&begun_now, 1);
}

/* All want the same lock, and nobody has it for long. */
static int crowd_at_quick_lock(void) {
    crowd_count = 0;
    atomic_store(&begun_most, 0);
    for (int i = 0; i < 2000; i++) kr_spawn(uses_quick_lock, NULL, 0);
    CHECK(kr_tasks_wait(60000), "all of them end");
    CHECK(crowd_count == 200000, "each had the lock 100 times");
    return atomic_load(&begun_most);
}

typedef struct Took {
    int us;
    int processor_us; /* of all threads together */
} Took;

static int64_t processor_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

/* The time until `n` new tasks have begun of which none can end. */
static Took crowd_that_stays(int n) {
    news_wait = kr_channel_new(1, sizeof(int));
    atomic_store(&news_begun, 0);
    int64_t start = kr_time_timer_ns();
    int64_t processor = processor_ns();
    for (int i = 0; i < n; i++) kr_spawn(begins_and_waits, NULL, 0);
    while (atomic_load(&news_begun) < n && kr_time_timer_ns() - start < 20000000000) kr_time_sleep_ms(1);
    Took took = {(int)((kr_time_timer_ns() - start) / 1000), (int)((processor_ns() - processor) / 1000)};
    CHECK(atomic_load(&news_begun) == n, "all begin although none ends");
    kr_channel_close(news_wait);
    CHECK(kr_tasks_wait(60000), "all of them end");
    channel_free(news_wait);
    return took;
}

/* The same, but each ends at once. Returns the us for all. */
static int crowd_that_ends(int n) {
    int64_t start = kr_time_timer_ns();
    for (int i = 0; i < n; i++) kr_spawn(ends_at_once, NULL, 0);
    CHECK(kr_tasks_wait(60000), "all of them end");
    return (int)((kr_time_timer_ns() - start) / 1000);
}

static void calculates_and_ends(void* args) {
    (void)args;
    spin_us(100);
    atomic_fetch_add(&news_begun, 1);
}

static void calculates_little(void* args) {
    (void)args;
    spin_us(5);
    atomic_fetch_add(&news_begun, 1);
}

static int news_before; /* new tasks that ended while one yielded */

typedef struct Yielder {
    void (*starts)(void* args);
    int tasks;
    int yields;
} Yielder;

static void yields_often(void* args) {
    Yielder y;
    memcpy(&y, args, sizeof(y));
    for (int i = 0; i < y.tasks; i++) kr_spawn(y.starts, NULL, 0);
    atomic_store(&news_begun, 0);
    for (int i = 0; i < y.yields; i++) kr_task_yield();
    news_before = atomic_load(&news_begun);
}

/* With one worker. Returns how many new tasks ended meanwhile. */
static int crowd_that_yields_to(Yielder y) {
    kr_spawn(yields_often, &y, sizeof(y));
    CHECK(kr_tasks_wait(60000), "all of them end");
    return news_before;
}

/* Calculates, starts ten small ones, and lets them go first. Its own time does not count as theirs. */
static void starts_ten_each_turn(void* args) {
    (void)args;
    atomic_store(&news_begun, 0);
    news_before = 0;
    for (int i = 0; i < 20; i++) {
        spin_us(100);
        int before = atomic_load(&news_begun);
        for (int k = 0; k < 10; k++) kr_spawn(ends_at_once, NULL, 0);
        kr_task_yield();
        int ended = atomic_load(&news_begun) - before;
        news_before += ended < 10 ? ended : 10; /* those that are left over come later, and do not count */
    }
}

static atomic_int late_news;

static void yields_once(void* args) {
    (void)args;
    int before = atomic_load(&news_begun);
    kr_task_yield();
    atomic_fetch_add(&late_news, atomic_load(&news_begun) - before);
}

static void starts_large_ones(void* args) {
    (void)args;
    kr_task_yield(); /* so the worker begins to count here */
    for (int i = 0; i < 3; i++) {
        for (int k = 0; k < 33; k++) kr_spawn(ends_at_once, NULL, 0);
        kr_spawn(yields_once, NULL, 0);
        for (int k = 0; k < 40; k++) kr_spawn(calculates_and_ends, NULL, 0);
    }
}

/* With one worker. Nobody is in turn while 33 quick ones follow each other. Then somebody is, and from then on
 * the new ones are large. Returns how many of those ended before its turn, for three such tasks together. */
static int crowd_yields_late(void) {
    bool helps = crowd_no_help();
    atomic_store(&late_news, 0);
    kr_spawn(starts_large_ones, NULL, 0);
    CHECK(kr_tasks_wait(60000), "all of them end");
    atomic_store(&kr_tasks.look_helps, helps);
    return atomic_load(&late_news);
}

static void crowd_workers(size_t n) {
    kr_tasks_lock();
    kr_tasks.processors = n;
    kr_tasks_allow();
    kr_sys_unlock(&kr_tasks.lock);
}

enum { HELP_NEWS = 1000, HELP_YIELDERS = 40 };
static _Atomic(KrWorker*) help_first;
static atomic_int help_ready;
static atomic_int help_turns[2]; /* of those that yield: at the first worker, and at another one */

static void yields_beside_large(void* args) {
    (void)args;
    atomic_store(&help_first, kr_worker_here());
    atomic_fetch_add(&help_ready, 1);
    while (atomic_load(&news_begun) < HELP_NEWS / 4) {
        atomic_fetch_add(&help_turns[kr_worker_here() != atomic_load(&help_first)], 1);
        kr_task_yield();
    }
}

/* All who yield are at one worker, which also begins large new ones. A second worker comes. It has new ones to
 * begin too, but it helps with those who yield. Returns how many turns they had there. */
static int crowd_helps_in_turn(void) {
    atomic_store(&news_begun, 0);
    atomic_store(&help_ready, 0);
    for (int i = 0; i < 2; i++) atomic_store(&help_turns[i], 0);
    while (atomic_load(&kr_tasks.awake) > 0) kr_time_sleep_ms(1); /* or both begin some of those who yield */
    for (int i = 0; i < HELP_YIELDERS; i++) kr_spawn(yields_beside_large, NULL, 0);
    while (atomic_load(&help_ready) < HELP_YIELDERS) kr_time_sleep_ms(1);
    /* The second one only comes when enough new ones are there. Otherwise it soon has nothing to do. */
    for (int i = 1; i < HELP_NEWS; i++) kr_spawn(calculates_and_ends, NULL, 0);
    crowd_workers(2);
    (void)crowd_no_help(); /* there shall not be a third one */
    kr_spawn(calculates_and_ends, NULL, 0);
    CHECK(kr_tasks_wait(60000), "all of them end");
    crowd_workers(1);
    return atomic_load(&help_turns[1]);
}

/* Two that wake each other up, and each time one of them starts a new one that ends at once. */
static void starts_and_wakes(void* args) {
    PairHalf h;
    memcpy(&h, args, sizeof(h));
    int n = 1;
    if (h.starts) CHECK(kr_channel_send(h.to, &n, -1) == KR_CHANNEL_OK, "the other one is there");
    for (int i = 0; i < h.times && !atomic_load(&hogs_stop); i++) {
        kr_spawn(ends_at_once, NULL, 0);
        if (kr_channel_take(h.from, &n, -1) != KR_CHANNEL_OK) break;
        if (kr_channel_send(h.to, &n, -1) != KR_CHANNEL_OK) break;
    }
    kr_channel_close(h.to);
}

/* Only counts its turns after the pair has begun. */
static void yields_and_stops(void* args) {
    (void)args;
    for (int turns = 0; turns < 200;) {
        kr_task_yield();
        if (atomic_load(&news_begun) > 0) turns++;
    }
    news_before = atomic_load(&news_begun);
    atomic_store(&hogs_stop, true);
}

/* There are always tasks of all three kinds. Those that yield have their turn too. */
static void crowd_of_all_kinds(void) {
    KrChannel* c[2];
    bool helps = crowd_no_help();
    atomic_store(&hogs_stop, false);
    atomic_store(&news_begun, 0);
    kr_spawn(yields_and_stops, NULL, 0);
    for (int i = 0; i < 2; i++) c[i] = kr_channel_new(2, sizeof(int));
    for (int i = 0; i < 2; i++) {
        PairHalf h = {c[i], c[1 - i], 5000, i == 0};
        kr_spawn(starts_and_wakes, &h, sizeof(h));
    }
    CHECK(kr_tasks_wait(60000), "all of them end");
    atomic_store(&kr_tasks.look_helps, helps);
    int begun = news_before;
    if (getenv("SHOW") != NULL) printf("%d new ones ended while one yielded 200 times beside a pair\n", begun);
    CHECK(begun <= 300, "new tasks and woken ones do not hold up those that yield");
    for (int i = 0; i < 2; i++) channel_free(c[i]);
}

/* Before it ends, it starts the next one. So its worker always has a new one of its own. */
static void starts_the_next(void* args) {
    (void)args;
    if (atomic_fetch_add(&news_begun, 1) < 200000 && !atomic_load(&hogs_stop)) kr_spawn(starts_the_next, NULL, 0);
}

static void begins_from_outside(void* args) {
    (void)args;
    news_before = atomic_load(&news_begun);
    atomic_store(&hogs_stop, true);
}

/* One worker, which always has new ones of its own. One that a thread starts begins too, because each eighth new one
 * is from the shared list. */
static void crowd_new_from_outside(void) {
    bool helps = crowd_no_help();
    atomic_store(&hogs_stop, false);
    atomic_store(&news_begun, 0);
    kr_spawn(starts_the_next, NULL, 0);
    while (atomic_load(&news_begun) == 0) kr_time_sleep_ms(0);
    kr_spawn(begins_from_outside, NULL, 0);
    /* If the system stops this thread before the next line, it only counts fewer. */
    int from = atomic_load(&news_begun);
    CHECK(kr_tasks_wait(60000), "all of them end");
    atomic_store(&kr_tasks.look_helps, helps);
    int others = news_before - from;
    if (getenv("SHOW") != NULL) printf("%d other new ones before the one from outside\n", others);
    CHECK(others <= 50, "a new task from a thread begins, although a worker always has new ones of its own");
}

static KrChannel* outside_to;
static atomic_int outside_got;

static void takes_from_outside(void* args) {
    (void)args;
    for (int v; kr_channel_take(outside_to, &v, -1) == KR_CHANNEL_OK;) atomic_store(&outside_got, v);
}

static void sleeps_again_and_again(void* args) {
    (void)args;
    for (int i = 1; !atomic_load(&hogs_stop); i++) {
        kr_task_sleep_ms(1);
        atomic_store(&outside_got, i);
    }
}

static void yields_until_stop(void* args) {
    (void)args;
    while (!atomic_load(&hogs_stop)) kr_task_yield();
}

static void outside_waits_for(int v) {
    int64_t start = kr_time_timer_ns();
    while (atomic_load(&outside_got) < v) {
        CHECK(ms_since(start) < 5000, "whoever is woken from outside has a turn, although others always have one");
        kr_time_sleep_ms(1);
    }
}

/* With one worker, which always has something to do. A thread or the watcher wakes up a task, so that one is not
 * in the queue of the worker. It has its turn all the same. */
static void crowd_woken_from_outside(void) {
    KrChannel* c[2];
    atomic_store(&hogs_stop, false);
    atomic_store(&outside_got, 0);
    outside_to = kr_channel_new(1, sizeof(int));
    starts_pair(c, 0);
    kr_spawn(takes_from_outside, NULL, 0);
    for (int v = 1; v <= 20; v++) {
        kr_time_sleep_ms(1); /* now it waits */
        CHECK(kr_channel_send(outside_to, &v, 5000) == KR_CHANNEL_OK, "send");
        outside_waits_for(v);
    }
    kr_channel_close(outside_to);
    atomic_store(&hogs_stop, true);
    CHECK(kr_tasks_wait(60000), "all of them end");
    for (int i = 0; i < 2; i++) channel_free(c[i]);
    channel_free(outside_to);

    atomic_store(&hogs_stop, false);
    atomic_store(&outside_got, 0);
    for (int i = 0; i < 3; i++) kr_spawn(yields_until_stop, NULL, 0);
    kr_spawn(sleeps_again_and_again, NULL, 0);
    outside_waits_for(20);
    atomic_store(&hogs_stop, true);
    CHECK(kr_tasks_wait(60000), "all of them end");
}

static atomic_bool thread_has_started_one;
static atomic_bool other_waits;

/* Starts new tasks all the time, so its worker always has some of its own. */
static void starts_many(void* args) {
    (void)args;
    for (int i = 0; i < 100; i++) kr_spawn(ends_at_once, NULL, 0);
    atomic_store(&other_waits, true);
    for (int turns = 0; turns < 1000 && !atomic_load(&hogs_stop);) {
        kr_spawn(ends_at_once, NULL, 0);
        kr_task_yield();
        if (atomic_load(&thread_has_started_one)) turns++;
    }
    CHECK(atomic_load(&hogs_stop), "a task that a thread has started also has its turn");
}

static void stops_the_other(void* args) {
    (void)args;
    atomic_store(&hogs_stop, true);
}

/* Tasks begin when others have ended, and not all at once. */
static void crowd_begins_later(bool one, bool show) {
    Took stay = {INT_MAX, INT_MAX};
    int end = INT_MAX;
    int most_naps = 0;
    /* Other programs can only make it slower, so the best round counts. The sanitizers look for other mistakes
     * and are slow, so with them one round is enough. */
#if defined(KR_TASKS_TSAN) || defined(KR_TASKS_ASAN)
    int rounds = 1;
#else
    int rounds = 8;
#endif
    for (int round = 0; round < rounds; round++) {
        atomic_store(&naps, 0);
        Took took = crowd_that_stays(4000);
        if (atomic_load(&naps) > most_naps) most_naps = atomic_load(&naps);
        if (took.us < stay.us) stay.us = took.us;
        if (took.processor_us < stay.processor_us) stay.processor_us = took.processor_us;
        if (end <= 150000 && round >= 4) continue;
        int us = crowd_that_ends(20000);
        if (us < end) end = us;
    }
    if (show) printf("4000 that stay: %d us, %d of the processor. ", stay.us, stay.processor_us);
    if (show) printf("%d naps. ", most_naps);
    if (show) printf("20000 that end: %d us\n", end);
    /* One in 10 us, with up to 20 workers. More of them do not take more time for each. */
    size_t workers = atomic_load(&kr_tasks.allowed);
    int right = 30000 / (int)(workers > 20 ? (workers + 19) / 20 : 1);
    CHECK(stay.us >= right, "if none ends, they begin one after the other");
#if !defined(KR_TASKS_TSAN) && !defined(KR_TASKS_ASAN)
    CHECK(stay.processor_us <= 150000 && most_naps >= 10, "a worker sleeps until the next one may begin");
    CHECK(end <= 150000, "if they end at once, nobody waits");
#endif
    if (one) {
        /* On a busy computer, the worker can seem to be stuck. Then a second one would take tasks from it. */
        bool helps = crowd_no_help();
        int small = 0;
        for (int round = 0; round < rounds && small < 1500; round++) {
            int n = crowd_that_yields_to((Yielder){ends_at_once, 5000, 10});
            if (n > small) small = n;
        }
        int ten = 0;
        for (int round = 0; round < rounds && ten < 150; round++) {
            kr_spawn(starts_ten_each_turn, NULL, 0);
            CHECK(kr_tasks_wait(60000), "all of them end");
            if (news_before > ten) ten = news_before;
        }
        /* These do not depend on how busy it is: a new one calculates for at least 5 or 100 us. */
        int brief = crowd_that_yields_to((Yielder){calculates_little, 4000, 5});
        int large = crowd_that_yields_to((Yielder){calculates_and_ends, 100, 5});
        int late = crowd_yields_late();
        atomic_store(&kr_tasks.look_helps, helps);
        /* By chance, that can also happen in one of 40 rounds without such a rule. */
        int help = 0;
        for (int round = 0; round < 12 && help < 3; round++) help += crowd_helps_in_turn() >= 5;
        if (show) printf("new ones that ended: %d small in 10 yields, %d of 5 us in 5, ", small, brief);
        if (show) printf("%d large in 5\n", large);
        if (show) printf("%d large before those who come later, help in %d rounds, ", late, help);
        if (show) printf("%d of 10 in 20 yields\n", ten);
#if !defined(KR_TASKS_TSAN) && !defined(KR_TASKS_ASAN)
        CHECK(small >= 1500, "a task that yields lets new ones that end at once go first");
        CHECK(ten >= 150, "also if it has calculated before");
#endif
        CHECK(brief <= 550, "but only for some time");
        CHECK(large <= 6, "after a large one, somebody in turn is next");
        CHECK(late <= 6, "also if they were quick before");
        CHECK(help >= 3, "a worker with new ones helps another one with those in turn");
        CHECK(large >= 5, "after a yield, a new one goes first");
        crowd_of_all_kinds();
        crowd_new_from_outside();
        crowd_woken_from_outside();
        /* A worker that seems to be stuck gets help after some ms. Here it has to do this on its own. */
        helps = crowd_no_help();
        int waits = 0;
        for (int round = 0; round < rounds; round++) {
            int more;
            (void)crowd_with_hogs(1000, &more);
            waits += more;
        }
        atomic_store(&kr_tasks.look_helps, helps);
        if (show) printf("after a busy time, the worker waits %d times before the next new ones\n", waits);
        CHECK(waits == 0, "after a busy time, the next new ones begin without waiting");
        atomic_store(&hogs_stop, false);
        atomic_store(&other_waits, false);
        atomic_store(&thread_has_started_one, false);
        kr_spawn(starts_many, NULL, 0);
        while (!atomic_load(&other_waits)) {}
        kr_spawn(stops_the_other, NULL, 0);
        atomic_store(&thread_has_started_one, true);
        CHECK(kr_tasks_wait(60000), "all of them end");
    }

    int pairs = INT_MAX;
    int quick = INT_MAX;
    int hogs = INT_MAX;
    int many = INT_MAX;
    int waits;
    for (int round = 0; round < rounds; round++) {
        if (pairs <= PAIRS / 2 && quick <= 1000 && hogs <= 10000 && many <= 100) break;
        int n = crowd_of_pairs();
        if (n < pairs) pairs = n;
        n = crowd_at_quick_lock();
        if (n < quick) quick = n;
        n = crowd_with_hogs(50, &waits);
        if (n < hogs) hogs = n;
        n = crowd_with_hogs(1000, &waits);
        if (n < many) many = n;
    }
    if (show) printf("begun together: %d in pairs, %d at a quick lock\n", pairs, quick);
    if (show) printf("with hogs, one begins in %d us, and of many in %d us\n", hogs, many);
#if !defined(KR_TASKS_TSAN) && !defined(KR_TASKS_ASAN)
    CHECK(pairs <= PAIRS / 2, "pairs do not all begin at once");
    CHECK(quick <= 1000, "those that want a quick lock do not all begin at once");
    CHECK(many <= 100, "if none ends, new ones begin more and more often");
#endif
    CHECK(hogs <= 10000, "a new task does not wait long for its beginning");
}

#define BRIEF_ROUNDS 10

/* Gives the lock back after it seemed to be held for so long, with somebody in the list. Returns how long it was held
 * at most. This needs no second thread: the two would have to run at the same time, and on a busy computer they hardly
 * ever do. */
static int64_t crowd_lock_held(KrLock* l, int64_t ns) {
    /* It can't give the lock back. So it never seems to wait for long enough to be given it, also if the system stops
     * this thread. */
    KrLockWait w = {.who = 1u, .since = kr_time_timer_ns() + 60000000000};
    kr_wait_start(&w.wait);
    kr_mutex_lock(crowd_lock);
    kr_sys_lock(&l->lock);
    l->first = l->last = &w;
    atomic_fetch_or(&l->holder, KR_LOCK_WAITED);
    kr_sys_unlock(&l->lock);
    int64_t from = kr_time_timer_ns() - ns;
    atomic_store(&l->from, from);
    spin_us(3);
    kr_mutex_unlock(crowd_lock);
    int64_t took = kr_time_timer_ns() - from;
    CHECK(l->first == NULL && w.wait.woken, "whoever waits is woken up");
    kr_wait_end(&w.wait);
    return took;
}

/* A lock that is only used for a moment is not slow, also if nobody was given it and the one who has it did not wait
 * for it. First: does the lock count from when somebody waits? That needs no limit, so a busy computer can't change it.
 * Then: is a long use slow, and a brief one not? If the system stops this thread during a brief one, it was a long one
 * and says nothing. */
static void crowd_brief_lock(void) {
    KrMutex own = crowd_lock;
    crowd_lock = kr_mutex_new();
    KrLock* l = crowd_lock.lock;
    crowd_count = 0;
    l->slow = KR_LOCK_SLOW_MOST;
    for (int i = 0; i < BRIEF_ROUNDS; i++) {
        kr_mutex_lock(crowd_lock);
        int64_t before = kr_time_timer_ns();
        crowd_spawn((CrowdTask){.what = CROWD_USES});
        while (!(atomic_load(&l->holder) & KR_LOCK_WAITED)) sched_yield();
        kr_sys_lock(&l->lock); /* whoever waits has this while it notes the time */
        int64_t from = atomic_load(&l->from);
        unsigned slow = l->slow;
        kr_sys_unlock(&l->lock);
        CHECK(from >= before && from <= kr_time_timer_ns(), "the time of a lock counts from when somebody waits");
        kr_mutex_unlock(crowd_lock);
        bool was_brief = kr_time_timer_ns() - from <= KR_LOCK_SLOW_NS;
        CHECK(kr_tasks_wait(60000), "it has the lock");
        /* Also not after the other one has woken up, taken the lock and given it back. */
        if (was_brief) CHECK(l->slow == (slow > 0 ? slow - 1u : 0u), "a brief use of a lock with a waiter is not slow");
    }
    CHECK(crowd_count == BRIEF_ROUNDS, "each had the lock once");

    l->slow = 0;
    for (unsigned i = 1; i <= KR_LOCK_SLOW_MOST + 1u; i++) {
        crowd_lock_held(l, 2 * KR_LOCK_SLOW_NS);
        CHECK(l->slow == (i < KR_LOCK_SLOW_MOST ? i : KR_LOCK_SLOW_MOST), "a lock that is used for long is slow");
    }
    int brief = 0;
    for (int64_t end = kr_time_timer_ns() + 60000000000; brief < BRIEF_ROUNDS && kr_time_timer_ns() < end;) {
        unsigned slow = l->slow;
        if (crowd_lock_held(l, 0) > KR_LOCK_SLOW_NS) continue;
        brief++;
        CHECK(l->slow == (slow > 0 ? slow - 1u : 0u), "a lock that is only used for a moment is not slow");
    }
    CHECK(brief == BRIEF_ROUNDS, "the computer lets a thread run for a moment, and the lock itself is quick");
    kr_mutex_drop(&crowd_lock);
    crowd_lock = own;
}

#define SLOW_TURNS 2000

static atomic_int slow_turns; /* of those that need no lock */

static void has_slow_lock(void* args) {
    (void)args;
    atomic_fetch_add(&crowd_here, 1);
    while (atomic_load(&slow_turns) < SLOW_TURNS) {
        kr_mutex_lock(crowd_lock);
        spin_us(100);
        crowd_count++;
        kr_mutex_unlock(crowd_lock);
    }
    atomic_fetch_sub(&crowd_here, 1);
}

static void has_turns(void* args) {
    (void)args;
    while (atomic_fetch_add(&slow_turns, 1) < SLOW_TURNS) kr_task_yield();
}

/* With one worker. Everybody has the lock for long, each time. Then it does not help to hurry, and the 40 that
 * need no lock would have to wait for each of them. Returns how many had the lock while those had their
 * turns. */
static int crowd_slow_lock(void) {
    kr_mutex_lock(crowd_lock);
    crowd_count = 0;
    atomic_store(&slow_turns, 0);
    for (int i = 0; i < 20; i++) kr_spawn(has_slow_lock, NULL, 0);
    while (atomic_load(&crowd_here) < 20) {}
    kr_time_sleep_ms(2);
    for (int i = 0; i < 40; i++) kr_spawn(has_turns, NULL, 0);
    kr_mutex_unlock(crowd_lock);
    CHECK(kr_tasks_wait(60000), "all of them end");
    return crowd_count;
}

#define GIVEN_ROUNDS 10

static KrChannel* given_from;
static KrMutex given_locks[GIVEN_ROUNDS + 1]; /* a new one in each round, so it is not known to be slow */
static atomic_int given_waits; /* in this round, it comes to the lock now */
static atomic_int given_done;
static atomic_int given_held; /* in this round, the other one has the lock */
static int given_next;        /* so often it ran before the new tasks */
static atomic_bool given_over;

static void is_given_the_lock(void* args) {
    (void)args;
    for (int round = 1; round <= GIVEN_ROUNDS; round++) {
        while (atomic_load(&given_held) < round) kr_task_sleep_ms(1); /* so it has waited for its turn */
        atomic_store(&given_waits, round);
        kr_mutex_lock(given_locks[round]);
        if (atomic_load(&crowd_free) <= 2) given_next++;
        kr_mutex_unlock(given_locks[round]);
        atomic_store(&given_done, round);
    }
}

static void is_given_a_value(void* args) {
    (void)args;
    int v;
    CHECK(kr_channel_take(given_from, &v, -1) == KR_CHANNEL_OK, "take");
}

static void is_in_line(void* args) {
    (void)args;
    while (!atomic_load(&given_over)) {
        atomic_fetch_add(&crowd_free, 1);
        kr_task_yield();
    }
}

static void gives_all(void* args) {
    (void)args;
    for (int round = 1; round <= GIVEN_ROUNDS; round++) {
        kr_mutex_lock(given_locks[round]);
        atomic_store(&given_held, round);
        for (int i = 0; i < 5; i++) kr_spawn(is_given_a_value, NULL, 0);
        while (atomic_load(&given_waits) < round) kr_task_sleep_ms(1);
        kr_task_sleep_ms(3); /* now all of them wait */
        atomic_store(&crowd_free, 0);
        for (int i = 0; i < 20; i++) kr_spawn(other_is_free, NULL, 0);
        for (int i = 0; i < 5; i++) CHECK(kr_channel_send(given_from, &i, -1) == KR_CHANNEL_OK, "send");
        kr_mutex_unlock(given_locks[round]);
        while (atomic_load(&given_done) < round) kr_task_sleep_ms(1);
    }
    atomic_store(&given_over, true);
}

/* With one worker. Whoever is given the lock runs before the new tasks, before those that others have woken up,
 * and before `line` others who always wait for their turn. If it waits for its turn in between, that is so each
 * time. Each lock was used for long once, and that alone does not make it a slow one. */
static void crowd_gives_the_lock(int line, bool show) {
    given_next = 0;
    atomic_store(&given_over, false);
    atomic_store(&given_waits, 0);
    atomic_store(&given_done, 0);
    atomic_store(&given_held, 0);
    given_from = kr_channel_new(5, sizeof(int));
    for (int i = 1; i <= GIVEN_ROUNDS; i++) given_locks[i] = kr_mutex_new();
    kr_spawn(gives_all, NULL, 0);
    kr_spawn(is_given_the_lock, NULL, 0);
    for (int i = 0; i < line; i++) kr_spawn(is_in_line, NULL, 0);
    CHECK(kr_tasks_wait(60000), "all of them end");
    channel_free(given_from);
    for (int i = 1; i <= GIVEN_ROUNDS; i++) kr_mutex_drop(&given_locks[i]);
    if (show) printf("it was given the lock and ran next %d of %d times\n", given_next, GIVEN_ROUNDS);
    CHECK(given_next >= GIVEN_ROUNDS - 2, "whoever has been given the lock runs next");
}

static atomic_int keeps_step;

static void keeps_worker(void* args) {
    (void)args;
    atomic_store(&keeps_step, 1);
    while (atomic_load(&keeps_step) == 1) {}
}

/* With one worker, which is busy. A task that is given a lock counts as ready, or all workers could sleep
 * while it is. */
static void crowd_given_is_ready(void) {
    CrowdTask t = {.what = CROWD_USES};
    bool helps = crowd_no_help();
    kr_mutex_lock(crowd_lock);
    crowd_count = 0;
    atomic_store(&keeps_step, 0);
    crowd_spawn(t);
    kr_time_sleep_ms(3);
    kr_spawn(keeps_worker, NULL, 0);
    while (atomic_load(&keeps_step) == 0) {}
    kr_time_sleep_ms(2);
    CHECK(kr_tasks_ready() == 0, "it waits for the lock");
    kr_mutex_unlock(crowd_lock);
    CHECK(kr_tasks_ready() == 1, "now it can run");
    atomic_store(&keeps_step, 2);
    crowd_ends(1);
    atomic_store(&kr_tasks.look_helps, helps);
}

/* ---- New ones that a worker takes from the shared list before it needs them ---- */

enum { TAKEN_LARGE = 500, TAKEN_NEAR = 64, TAKEN_CHILDREN = 20, TAKEN_ALL = 2000, TAKEN_LONG = 20000 };
static atomic_int taken_near; /* so many of those around the large one have begun */
static atomic_int taken_all;
static atomic_int taken_ready; /* workers that wait until the list is full */
static atomic_bool taken_go;
static atomic_int taken_later; /* and so many later ones before all of those */
static atomic_int taken_apart; /* the most that began between a task and the one that it has started */

static void holds_a_worker(void* args) {
    (void)args;
    atomic_fetch_add(&taken_ready, 1);
    while (!atomic_load(&taken_go)) {}
}

/* So many workers may be awake, also while tasks run. Those read `processors`, so that stays as it is. But whenever the
 * watcher looks, it computes `allowed` from that again. So first it must not look any more. */
static void crowd_allows(size_t n) {
    (void)crowd_no_help();
    kr_tasks_lock();
    atomic_store(&kr_tasks.allowed, n);
    kr_sys_unlock(&kr_tasks.lock);
}

/* So many workers do nothing until `taken_go`. If the list is nearly empty, a worker takes one at a time. The watcher
 * does not help them. */
static void hold_workers(int n) {
    crowd_workers((size_t)n);
    (void)crowd_no_help(); /* not earlier, because `kr_tasks_allow` lets it help again */
    atomic_store(&taken_go, false);
    atomic_store(&taken_ready, 0);
    for (int i = 0; i < n; i++) kr_spawn(holds_a_worker, NULL, 0);
    while (atomic_load(&taken_ready) < n) kr_time_sleep_ms(0);
}

static void is_near_a_large_one(void* args) {
    int n;
    memcpy(&n, args, sizeof(n));
    if (n < TAKEN_LARGE + TAKEN_NEAR) {
        atomic_fetch_add(&taken_near, 1);
    } else {
        if (atomic_load(&taken_near) < TAKEN_LARGE + TAKEN_NEAR) atomic_fetch_add(&taken_later, 1);
        spin_us(2);
    }
    if (n != TAKEN_LARGE) return;
    while (atomic_load(&taken_near) < TAKEN_LARGE + TAKEN_NEAR) {}
}

/* Two workers and a long list. One of the workers has a large task, and has taken some that come after it. The other
 * one begins those long before the list is empty. */
static void crowd_large_before_taken(void) {
    bool helps = crowd_no_help();
    int most = 0;
    for (int round = 0; round < 10; round++) {
        atomic_store(&taken_near, 0);
        atomic_store(&taken_later, 0);
        hold_workers(2);
        for (int n = 0; n < TAKEN_LONG; n++) kr_spawn(is_near_a_large_one, &n, sizeof(n));
        atomic_store(&taken_go, true);
        CHECK(kr_tasks_wait(60000), "all of them end");
        int later = atomic_load(&taken_later);
        if (later > most) most = later;
    }
    atomic_store(&kr_tasks.look_helps, helps);
    if (getenv("SHOW") != NULL) printf("%d later ones before all that were taken with a large one\n", most);
    CHECK(most < TAKEN_LONG / 2, "a large task does not hold up those that its worker has taken");
}

static void is_a_child(void* args) {
    int began;
    memcpy(&began, args, sizeof(began));
    int apart = atomic_load(&taken_all) - began;
    if (apart > atomic_load(&taken_apart)) atomic_store(&taken_apart, apart);
}

static void starts_a_child(void* args) {
    int n;
    memcpy(&n, args, sizeof(n));
    int began = atomic_fetch_add(&taken_all, 1) + 1;
    if (n % 50 == 49) kr_spawn(is_a_child, &began, sizeof(began));
}

/* One worker. What a task starts comes before the ones that its worker has taken. */
static void crowd_child_before_taken(void) {
    bool helps = crowd_no_help();
    atomic_store(&taken_all, 0);
    atomic_store(&taken_apart, 0);
    hold_workers(1);
    for (int n = 0; n < 50 * TAKEN_CHILDREN; n++) kr_spawn(starts_a_child, &n, sizeof(n));
    atomic_store(&taken_go, true);
    CHECK(kr_tasks_wait(60000), "all of them end");
    atomic_store(&kr_tasks.look_helps, helps);
    int apart = atomic_load(&taken_apart);
    if (getenv("SHOW") != NULL) printf("%d others before one that a task has started\n", apart);
    CHECK(apart <= 1, "a task that another one starts is next, or the one after it");
}

static void counts_as_taken(void* args) {
    (void)args;
    atomic_fetch_add(&taken_all, 1);
}

static atomic_bool taken_waited; /* the others did not all begin while there was always a new one */

/* Before it ends, it starts the next one. */
static void goes_on_beside_taken(void* args) {
    int64_t from;
    memcpy(&from, args, sizeof(from));
    if (atomic_load(&taken_all) == 200) return;
    if (kr_time_timer_ns() - from > 10000000000) {
        atomic_store(&taken_waited, true);
        return;
    }
    kr_spawn(goes_on_beside_taken, &from, sizeof(from));
}

static atomic_bool taken_seen;

static void looks_for_taken(void* args) {
    (void)args;
    KrWorker* w = kr_worker_here();
    if (atomic_load(&kr_tasks.shared[KR_NEW].len) > 0 || kr_queue_is_empty(&w->ready[KR_TAKEN])) return;
    CHECK(kr_queue_is_empty(&w->ready[KR_NEW]) && kr_worker_has_new(w), "those that were taken are new ones too");
    atomic_store(&taken_seen, true);
}

/* One worker, which always has a new one of its own. Those that it has taken begin too. */
static void crowd_taken_have_a_turn(void) {
    bool helps = crowd_no_help();
    atomic_store(&taken_all, 0);
    atomic_store(&taken_waited, false);
    hold_workers(1);
    for (int i = 0; i < 200; i++) {
        kr_spawn(counts_as_taken, NULL, 0);
        int64_t from = kr_time_timer_ns();
        if (i == 5) kr_spawn(goes_on_beside_taken, &from, sizeof(from));
    }
    atomic_store(&taken_go, true);
    CHECK(kr_tasks_wait(60000), "all of them end");
    CHECK(atomic_load(&taken_all) == 200, "each of them runs once");
    CHECK(!atomic_load(&taken_waited), "those that were taken begin, although there is always a new one");
    /* After a small one, the worker takes the last two. If the system stops it just then, it only takes one. */
    atomic_store(&taken_seen, false);
    for (int round = 0; round < 1000 && !atomic_load(&taken_seen); round++) {
        hold_workers(1);
        kr_spawn(counts_as_taken, NULL, 0);
        kr_spawn(looks_for_taken, NULL, 0);
        kr_spawn(counts_as_taken, NULL, 0);
        spin_us(100); /* the one that holds the worker has to be a large one, or it takes two at once after that */
        atomic_store(&taken_go, true);
        CHECK(kr_tasks_wait(60000), "all of them end");
    }
    CHECK(atomic_load(&taken_seen), "a worker takes several small ones");
    atomic_store(&kr_tasks.look_helps, helps);
}

enum { WOKEN_PAIRS = 32, WOKEN_WORKERS = 4, WOKEN_SEEN = 10, WOKEN_ROUNDS = 1000 };
static atomic_int woken_state;   /* 1: the large one runs, 2: all pairs are awake, 3: the large one has looked */
static atomic_bool woken_waited; /* the one behind it did not begin while it ran */
static atomic_int woken_rounds;  /* so often, one was behind it when all pairs were awake */

static void is_large_beside_woken(void* args) {
    (void)args;
    atomic_store(&woken_state, 1);
    while (atomic_load(&woken_state) == 1) {}
    if (!kr_queue_is_empty(&kr_worker_here()->ready[KR_TAKEN])) atomic_fetch_add(&woken_rounds, 1);
    atomic_store(&woken_state, 3);
    int64_t from = kr_time_timer_ns();
    while (atomic_load(&taken_all) < 2 && !atomic_load(&woken_waited)) {
        if (kr_time_timer_ns() - from > 2000000000) atomic_store(&woken_waited, true);
    }
    atomic_store(&hogs_stop, true);
}

/* One worker has a large task, and has taken a small one that comes after it. All the others always have woken tasks,
 * so none of them searches, and there are no other new ones. The small one begins all the same, and long before the
 * large one ends. The others only come when all pairs are awake, or they would search first.
 *
 * On a busy computer, the first small one can take so long that the worker only takes one after it, or another worker
 * is still awake. So this goes on until the case has come up a few times. */
static void crowd_taken_beside_woken(void) {
    static KrChannel* c[WOKEN_PAIRS][2];
    bool helps = crowd_no_help();
    int first = 1;
    atomic_store(&woken_waited, false);
    atomic_store(&woken_rounds, 0);
    for (int round = 0; round < WOKEN_ROUNDS; round++) {
        if (atomic_load(&woken_rounds) == WOKEN_SEEN || atomic_load(&woken_waited)) break;
        atomic_store(&hogs_stop, false);
        atomic_store(&taken_all, 0);
        atomic_store(&woken_state, 0);
        crowd_workers(WOKEN_WORKERS);
        int before = atomic_load(&begun_now);
        for (int i = 0; i < WOKEN_PAIRS; i++) {
            for (int k = 0; k < 2; k++) c[i][k] = kr_channel_new(2, sizeof(int));
            for (int k = 0; k < 2; k++) {
                PairHalf h = {c[i][k], c[i][1 - k], 0, false};
                kr_spawn(is_half, &h, sizeof(h));
            }
        }
        while (atomic_load(&begun_now) < before + 2 * WOKEN_PAIRS) kr_time_sleep_ms(0);
        /* Only one worker may be awake now. The others sleep when they find nothing. */
        crowd_allows(1);
        atomic_store(&taken_go, false);
        atomic_store(&taken_ready, 0);
        kr_spawn(holds_a_worker, NULL, 0);
        while (atomic_load(&taken_ready) < 1 || atomic_load(&kr_tasks.awake) > 1) kr_time_sleep_ms(0);
        kr_spawn(counts_as_taken, NULL, 0);
        kr_spawn(is_large_beside_woken, NULL, 0); /* after a small one, the worker takes the last two */
        kr_spawn(counts_as_taken, NULL, 0);
        spin_us(100); /* the one that holds the worker has to be a large one, or it takes two at once after that */
        atomic_store(&taken_go, true);
        while (atomic_load(&woken_state) == 0) {}
        for (int i = 0; i < WOKEN_PAIRS; i++) (void)kr_channel_send(c[i][0], &first, -1);
        atomic_store(&woken_state, 2);
        while (atomic_load(&woken_state) == 2) {}
        crowd_allows(WOKEN_WORKERS);
        kr_tasks_look(); /* whoever finds a task wakes the next one */
        CHECK(kr_tasks_wait(60000), "all of them end");
        for (int i = 0; i < WOKEN_PAIRS; i++) {
            for (int k = 0; k < 2; k++) channel_free(c[i][k]);
        }
    }
    atomic_store(&kr_tasks.look_helps, helps);
    if (getenv("SHOW") != NULL) printf("%d rounds with one behind the large one\n", atomic_load(&woken_rounds));
    CHECK(atomic_load(&woken_rounds) > 0, "a small one is behind the large one");
    CHECK(!atomic_load(&woken_waited), "woken tasks do not hold up new ones that another worker has taken");
}

static void is_small_but_counts(void* args) {
    (void)args;
    spin_us(5);
    atomic_fetch_add(&taken_all, 1);
}

/* A worker that has to stop gives back those that it has taken, and none is lost. */
static void crowd_gives_back_taken(void) {
    for (int round = 0; round < 20; round++) {
        atomic_store(&taken_all, 0);
        hold_workers(4);
        for (int i = 0; i < TAKEN_ALL; i++) kr_spawn(is_small_but_counts, NULL, 0);
        atomic_store(&taken_go, true);
        while (atomic_load(&taken_all) < 100) {}
        crowd_workers(1);
        CHECK(kr_tasks_wait(60000) && atomic_load(&taken_all) == TAKEN_ALL, "each of them runs once");
    }
}

static void crowd(void) {
    crowd_lock = kr_mutex_new();
    second_lock = kr_mutex_new();
    turns_lock = kr_mutex_new();
    bool show = getenv("SHOW") != NULL;
    for (int one = 0; one < 2; one++) {
        /* Other programs can stop a thread for some time. On a very busy computer, that happens in two of three
         * rounds. So the best of many counts here. */
        int least = 3000;
#if defined(KR_TASKS_TSAN)
        crowd_goes_away(0); /* the lock is so slow here that everybody has to wait for it */
        least = 0;
#endif
        for (int after_us = 0; after_us <= 300; after_us += 300) {
            for (int round = 0; round < 24 && least >= 600; round++) {
                int most = crowd_goes_away(after_us);
                if (show) printf("one %d, after %d: at most %d at once\n", one, after_us, most);
                if (most < least) least = most;
            }
            CHECK(least < 600, "those who come later do not have to wait too");
            least = after_us == 0 && least > 0 ? 3000 : 0;
        }

        crowd_brief_lock();
        crowd_never_stands_still();
        crowd_lets_others_go_on(one);
        for (int sleep = 0; sleep < 2; sleep++) {
            turns_sleep = sleep;
            least = 30;
            /* Those that yield take turns with the new ones. So while there are k of them, each has every k-th of
             * those turns: the first one has 1 + 1/2 + 1/3 and so on, about 5 with 100 tasks and 9 with 4,000. */
            int right = sleep ? 14 : 10;
            for (int round = 0; round < 8 && least > right; round++) {
                int most = crowd_takes_turns();
                if (show) printf("one %d, sleep %d: %d turns\n", one, sleep, most);
                if (most < least) least = most;
            }
            CHECK(least <= right, "nobody has many turns before the last one has its first");
        }
        for (int round = 0; round < 5; round++) {
            crowd_with_many_locks(3000);
            crowd_of_woken();
        }
        crowd_begins_later(one, show);
        if (one) {
            crowd_woken_in_turn();
            crowd_gives_the_lock(0, show);
            crowd_gives_the_lock(20, show);
#if defined(KR_CLEANS_UP)
            crowd_yields_with_lock(show);
#endif
            crowd_given_is_ready();
            /* It also depends on when the worker has last looked at the others. So the worst of a few rounds
             * counts. */
            int first = 0;
            int all = 0;
            bool helps = crowd_no_help();
            for (int round = 0; round < 8; round++) {
                int n = crowd_lets_new_begin(500, 1, 1);
                if (n > first) first = n;
                n = crowd_lets_new_begin(150, 100, 400);
                if (n > all) all = n;
            }
            int slow = crowd_slow_lock();
            atomic_store(&kr_tasks.look_helps, helps);
            if (show) printf("the slow lock was used %d times in %d turns of others\n", slow, SLOW_TURNS);
            /* 50 rounds of all 40, and in each, one or two have the lock. At the end, 20 more. */
            CHECK(slow <= 200, "a lock that is always slow does not hold up those who do not need it");
            if (show) printf("a new one began after %d, and 400 of them after %d\n", first, all);
            CHECK(first <= 20, "those who are given the lock do not hold up a new task");
            /* First, 150 tasks can hurry 4 times. From then on, every second turn is for a new one. */
            CHECK(all <= 150 * 4 + 400 + 200, "those who take the lock again and again do not hold up others");
        }

        crowd_workers(1); /* the same with one processor */
    }
    crowd_large_before_taken();
    crowd_child_before_taken();
    crowd_taken_have_a_turn();
    crowd_taken_beside_woken();
    crowd_gives_back_taken();
    kr_mutex_drop(&crowd_lock);
    kr_mutex_drop(&second_lock);
    kr_mutex_drop(&turns_lock);
}

/* ---- select ---- */

static KrChannel* channel_with(int len) {
    KrChannel* c = kr_channel_new(4, sizeof(int));
    for (int i = 0; i < len; i++) CHECK(kr_channel_send(c, &i, 0) == 0, "send");
    return c;
}

static KrCase take_from(KrChannel* c, int* v) { return (KrCase){.channel = c, .value = v}; }
static KrCase send_to(KrChannel* c, int* v) { return (KrCase){.channel = c, .value = v, .send = true}; }

static void send_later(void* args) {
    KrChannel* c = *(KrChannel**)args;
    int v = 77;
    kr_task_sleep_ms(30);
    CHECK(kr_channel_send(c, &v, 0) == KR_CHANNEL_OK, "send later");
}

static void close_later(void* args) {
    kr_task_sleep_ms(30);
    kr_channel_close(*(KrChannel**)args);
}

static void select_cases(void* args) {
    (void)args;
    KrChannelResult r;
    int64_t start = kr_time_timer_ns();
    CHECK(kr_select(NULL, 0, 0, &r) == -1 && r == KR_CHANNEL_TIMED_OUT, "nothing, at once");
    CHECK(kr_select(NULL, 0, 20, &r) == -1 && ms_since(start) >= 20, "nothing, after a while");

    /* Several are ready: each gets its turn. */
    KrChannel* c[3] = {channel_with(3), channel_with(0), channel_with(3)};
    int v[4] = {0, 0, 0, 0};
    int picked[4] = {0, 0, 0, 0};
    for (int i = 0; i < 3000; i++) {
        KrCase cases[4] = {take_from(c[0], &v[0]), take_from(c[1], &v[1]), take_from(c[2], &v[2]), send_to(c[2], &v[3])};
        for (int k = 0; k < 3; k++) v[k] = -5;
        int got = kr_select(cases, 4, -1, &r);
        CHECK(got >= 0 && got != 1 && r == KR_CHANNEL_OK, "one that is ready");
        for (int k = 0; k < 3; k++) CHECK((v[k] != -5) == (k == got), "only this one has changed");
        picked[got]++;
        if (got == 3) CHECK(kr_channel_take(c[2], &v[0], 0) == 0, "take it out again");
        else CHECK(kr_channel_send(c[got], &v[got], 0) == 0, "put it back");
    }
    for (int k = 0; k < 4; k++) CHECK(k == 1 || picked[k] > 700, "all get about the same");

    /* None is ready, and then the time is over. */
    CHECK(kr_channel_send(c[0], &v[0], 0) == 0, "now it is full");
    KrCase none[3] = {send_to(c[0], &v[0]), take_from(c[1], &v[1]), take_from(c[1], &v[2])};
    CHECK(kr_select(none, 3, 0, &r) == -1 && r == KR_CHANNEL_TIMED_OUT, "not now");
    start = kr_time_timer_ns();
    CHECK(kr_select(none, 3, 40, &r) == -1 && r == KR_CHANNEL_TIMED_OUT, "not in this time");
    CHECK(ms_since(start) >= 40 && ms_since(start) < 20000, "the limit");
    for (int k = 0; k < 3; k++) nobody_waits(c[k]);

    /* It waits until somebody sends. The channel is there twice. */
    kr_spawn(send_later, &c[1], sizeof(c[1]));
    int got = kr_select(none, 3, -1, &r);
    CHECK((got == 1 || got == 2) && r == KR_CHANNEL_OK && v[got] == 77, "somebody sent");
    for (int k = 0; k < 3; k++) nobody_waits(c[k]);

    /* It waits until there is room. */
    KrCase room[2] = {send_to(c[0], &v[3]), take_from(c[1], &v[1])};
    v[3] = 99;
    int first;
    kr_spawn(close_later, &c[1], sizeof(c[1]));
    got = kr_select(room, 2, -1, &r);
    CHECK(got == 1 && r == KR_CHANNEL_CLOSED, "closing ends it");
    CHECK(kr_select(room, 2, -1, &r) == 1 && r == KR_CHANNEL_CLOSED, "closed is ready");
    CHECK(kr_channel_take(c[0], &first, 0) == 0, "make room");
    CHECK(kr_select(room, 1, -1, &r) == 0 && r == KR_CHANNEL_OK, "send");
    for (int i = 0; i < 4; i++) CHECK(kr_channel_take(c[0], &first, 0) == 0, "take all");
    CHECK(first == 99, "what it sent");
    KrCase closed[1] = {send_to(c[1], &v[3])};
    CHECK(kr_select(closed, 1, -1, &r) == 0 && r == KR_CHANNEL_CLOSED, "send after closing");
    for (int k = 0; k < 3; k++) nobody_waits(c[k]);
    for (int k = 0; k < 3; k++) channel_free(c[k]);

    /* So many that they do not fit on the stack. */
    enum { MANY = 500 };
    static KrChannel* many[MANY];
    static KrCase all[MANY];
    for (int i = 0; i < MANY; i++) many[i] = channel_with(0);
    for (int i = 0; i < MANY; i++) all[i] = take_from(many[i], &v[0]);
    kr_spawn(send_later, &many[321], sizeof(many[0]));
    CHECK(kr_select(all, MANY, -1, &r) == 321 && v[0] == 77, "the right one of many");
    for (int i = 0; i < MANY; i++) nobody_waits(many[i]);
    for (int i = 0; i < MANY; i++) channel_free(many[i]);
    atomic_fetch_add(&ended, 1);
}

/* Without a limit, nothing helps if a value comes at a bad moment and nobody notices. */
static void select_there(void* args) {
    KrChannel* c[2];
    memcpy(c, args, sizeof(c));
    for (int i = 0; i < 20000; i++) {
        int v = i;
        int other = -1;
        KrChannelResult r;
        KrCase send = send_to(c[0], &v);
        CHECK(kr_select(&send, 1, -1, &r) == 0 && r == KR_CHANNEL_OK, "send");
        KrCase take[2] = {take_from(c[1], &other), take_from(c[1], &other)};
        CHECK(kr_select(take, 2, -1, &r) >= 0 && r == KR_CHANNEL_OK && other == i, "take");
    }
}

static void selecting(void) {
    for (int k = 0; k < 3; k++) {
        KrChannel* c[2] = {kr_channel_new(1, sizeof(int)), kr_channel_new(1, sizeof(int))};
        KrChannel* other[2] = {c[1], c[0]};
        (k == 0 ? kr_spawn : kr_spawn_os)(select_there, c, sizeof(c));
        (k == 2 ? kr_spawn_os : kr_spawn)(select_there, other, sizeof(other));
        CHECK(kr_tasks_wait(60000), "a value was forgotten");
        channel_free(c[0]);
        channel_free(c[1]);
    }
    select_cases(NULL); /* on the main thread */
    CHECK(kr_tasks_wait(60000), "wait");
    kr_spawn(select_cases, NULL, 0);
    CHECK(kr_tasks_wait(60000), "wait");
    kr_spawn_os(select_cases, NULL, 0);
    CHECK(kr_tasks_wait(60000) && atomic_load(&ended) == 3, "a task and a thread do the same");
}

/* ---- Storm ---- */

#define STORM_CHANNELS 5
#define STORM_EACH 400
#define STORM_SENDERS 16

static KrChannel* storm_channels[STORM_CHANNELS];
static atomic_llong storm_sum;
static atomic_int storm_count;
static atomic_int storm_senders;

static uint32_t storm_random(uint32_t* x) {
    *x = *x * 1103515245u + 12345u;
    return *x >> 16;
}

/* Any two channels, in any order, also the same one twice. Mostly with a short limit. */
static void storm_send(void* args) {
    int id;
    memcpy(&id, args, sizeof(id));
    uint32_t x = (uint32_t)id * 7919u + 1u;
    for (int i = 0; i < STORM_EACH; i++) {
        int v = id * STORM_EACH + i + 1;
        KrChannelResult r = KR_CHANNEL_TIMED_OUT;
        while (r != KR_CHANNEL_OK) {
            KrChannel* a = storm_channels[storm_random(&x) % STORM_CHANNELS];
            KrChannel* b = storm_channels[storm_random(&x) % STORM_CHANNELS];
            int64_t ms = (int64_t)(storm_random(&x) % 4u);
            if (storm_random(&x) % 3u == 0) {
                r = kr_channel_send(a, &v, ms);
            } else {
                KrCase cases[2] = {send_to(a, &v), send_to(b, &v)};
                int got = kr_select(cases, 2, ms, &r);
                CHECK((got == -1) == (r == KR_CHANNEL_TIMED_OUT), "which one");
            }
            CHECK(r != KR_CHANNEL_CLOSED, "not closed yet");
        }
    }
    if (atomic_fetch_sub(&storm_senders, 1) == 1) {
        for (int i = 0; i < STORM_CHANNELS; i++) kr_channel_close(storm_channels[i]);
    }
}

static void storm_note(int v) {
    atomic_fetch_add(&storm_sum, v);
    atomic_fetch_add(&storm_count, 1);
}

/* Takes from any channel, and also sends what it got to another one now and then. */
static void storm_take(void* args) {
    int id;
    memcpy(&id, args, sizeof(id));
    uint32_t x = (uint32_t)id * 104729u + 3u;
    int open = STORM_CHANNELS;
    bool closed[STORM_CHANNELS] = {false};
    while (open > 0) {
        int v[STORM_CHANNELS];
        int which[STORM_CHANNELS];
        KrCase cases[STORM_CHANNELS];
        size_t n = 0;
        for (int i = 0; i < STORM_CHANNELS; i++) {
            if (closed[i] || (open > 1 && storm_random(&x) % 4u == 0)) continue;
            which[n] = i;
            cases[n] = take_from(storm_channels[i], &v[n]);
            n++;
        }
        KrChannelResult r = KR_CHANNEL_TIMED_OUT;
        int got = kr_select(cases, n, (int64_t)(storm_random(&x) % 3u), &r);
        if (got < 0) continue;
        if (r == KR_CHANNEL_CLOSED) {
            closed[which[got]] = true;
            open--;
            continue;
        }
        KrChannelResult back = KR_CHANNEL_TIMED_OUT;
        if (storm_random(&x) % 5u == 0) {
            back = kr_channel_send(storm_channels[storm_random(&x) % STORM_CHANNELS], &v[got], 0);
        }
        if (back != KR_CHANNEL_OK) storm_note(v[got]);
    }
}

static void storming(void) {
    int64_t start = kr_time_timer_ns();
    for (int round = 0; round < 3 || (round < 20 && ms_since(start) < 2000); round++) {
        for (int i = 0; i < STORM_CHANNELS; i++) storm_channels[i] = kr_channel_new((size_t)i + 1u, sizeof(int));
        atomic_store(&storm_sum, 0);
        atomic_store(&storm_count, 0);
        atomic_store(&storm_senders, STORM_SENDERS);
        for (int i = 0; i < STORM_SENDERS; i++) {
            (i % 4 == 3 ? kr_spawn_os : kr_spawn)(storm_send, &i, sizeof(i));
            (i % 4 == 2 ? kr_spawn_os : kr_spawn)(storm_take, &i, sizeof(i));
        }
        CHECK(kr_tasks_wait(60000), "nobody is stuck");
        const int64_t n = STORM_SENDERS * STORM_EACH;
        CHECK(atomic_load(&storm_count) == n, "as many as were sent");
        CHECK(atomic_load(&storm_sum) == n * (n + 1) / 2, "each of them once");
        for (int i = 0; i < STORM_CHANNELS; i++) nobody_waits(storm_channels[i]);
        for (int i = 0; i < STORM_CHANNELS; i++) channel_free(storm_channels[i]);
    }
}

/* ---- Bursts ----
 *
 * A thread or task that waits has to go on soon after somebody has sent a value, also if others
 * compute on the same processor. A wait that first gives them a turn, to save a sleep, would find a
 * lot of values after it, but much too late. */

#if defined(__linux__)
static cpu_set_t processors; /* that this program had at the start */

/* From now on, this thread and those that it starts only have one processor. Tests that run at the
 * same time should not all take the same one. */
static void use_processor(int which) {
    cpu_set_t only;
    int skip = ((int)getpid() + which) % CPU_COUNT(&processors);
    int one = 0;
    while (!CPU_ISSET(one, &processors) || skip-- > 0) one++;
    CPU_ZERO(&only);
    CPU_SET(one, &only);
    CHECK(sched_setaffinity(0, sizeof(only), &only) == 0, "sched_setaffinity");
}

/* What a thread computes while others use the processor in between. This is counted and not timed, so
 * it does not matter what else this computer does. */
static atomic_long computed;
static atomic_bool computed_enough;

static void* computes(void* unused) {
    while (!atomic_load(&computed_enough)) {
        for (volatile int i = 0; i < 1000; i++) {}
        atomic_fetch_add(&computed, 1);
    }
    return unused;
}

enum { BURSTS = 200, BURST_VALUES = 300 };

static atomic_long late_bursts;
static atomic_long late_after;

/* Each value says how much was computed when it was sent. */
static void* takes_bursts(void* in) {
    long at;
    for (long i = 0; kr_channel_take((KrChannel*)in, &at, -1) == KR_CHANNEL_OK; i++) {
        bool late = atomic_load(&computed) - at > atomic_load(&late_after);
        if (i % BURST_VALUES == 0 && late) atomic_fetch_add(&late_bursts, 1);
    }
    return NULL;
}

static void takes_bursts_task(void* c) { takes_bursts(*(KrChannel**)c); }

/* The same with a pipe, so only the system decides when it goes on. */
static void* reads_bursts(void* from) {
    long at;
    while (read(*(int*)from, &at, sizeof(at)) == (ssize_t)sizeof(at)) {
        if (atomic_load(&computed) - at > atomic_load(&late_after)) atomic_fetch_add(&late_bursts, 1);
    }
    return NULL;
}

/* Returns how many bursts a thread takes late that has nothing to do with our channels. Some versions of Linux let
 * whoever computes go on for a while if a thread on another processor wakes somebody up. Then nobody is in time. */
static long bursts_late_in_a_pipe(bool apart) {
    int ends[2];
    pthread_t reader;
    CHECK(pipe(ends) == 0, "pipe");
    use_processor(0);
    atomic_store(&late_bursts, 0);
    CHECK(pthread_create(&reader, NULL, reads_bursts, &ends[0]) == 0, "thread");
    if (apart) use_processor(1);
    for (int i = 0; i < BURSTS; i++) {
        kr_time_sleep_ms(3);
        long now = atomic_load(&computed);
        CHECK(write(ends[1], &now, sizeof(now)) == (ssize_t)sizeof(now), "write");
    }
    close(ends[1]);
    pthread_join(reader, NULL);
    close(ends[0]);
    return atomic_load(&late_bursts);
}

/* The taker shares its processor with threads that compute. The sender is there too, or it has
 * another one. In both cases nothing becomes ready any sooner if the taker gives the others a long
 * turn, but it takes it too late. Returns how many bursts were late. */
static long bursts_late(bool with_task, bool apart) {
    KrChannel* c = kr_channel_new(1024, sizeof(long));
    pthread_t taker;
    use_processor(0);
    atomic_store(&late_bursts, 0);
    if (with_task) kr_spawn(takes_bursts_task, &c, sizeof(c));
    else CHECK(pthread_create(&taker, NULL, takes_bursts, c) == 0, "thread");
    if (apart) use_processor(1);
    for (int i = 0; i < BURSTS; i++) {
        kr_time_sleep_ms(3);
        for (int k = 0; k < BURST_VALUES; k++) {
            long now = atomic_load(&computed);
            CHECK(kr_channel_send(c, &now, -1) == KR_CHANNEL_OK, "send");
        }
    }
    kr_channel_close(c);
    if (with_task) kr_tasks_wait(-1);
    else pthread_join(taker, NULL);
    kr_channel_free(c);
    return atomic_load(&late_bursts);
}

static void bursts(void) {
    CHECK(sched_getaffinity(0, sizeof(processors), &processors) == 0, "sched_getaffinity");
    use_processor(0);
    pthread_t others[2];
    for (int n = 0; n < 2; n++) CHECK(pthread_create(&others[n], NULL, computes, NULL) == 0, "thread");
    for (int i = 0; i < 4; i++) {
        bool with_task = i % 2 == 1;
        bool apart = i >= 2;
        if (apart && CPU_COUNT(&processors) < 2) break;
        /* Other programs can keep this processor for a while, so it can try again. */
        long late = BURSTS;
        for (int k = 0; k < 6 && late > BURSTS / 5; k++) {
            long before = atomic_load(&computed);
            kr_time_sleep_ms(100);
            atomic_store(&late_after, (atomic_load(&computed) - before) / 500); /* 0.2 ms */
            late = bursts_late(with_task, apart);
            long others = late > BURSTS / 5 ? bursts_late_in_a_pipe(apart) : 0;
            if (getenv("SHOW") != NULL) printf("task %d, apart %d: %ld late, %ld in a pipe\n", with_task, apart, late, others);
            if (others > BURSTS / 5) late = 0;
        }
        CHECK(late <= BURSTS / 5, "too many bursts are taken late");
    }
    atomic_store(&computed_enough, true);
    for (int n = 0; n < 2; n++) pthread_join(others[n], NULL);
}
#else
static void bursts(void) {}
#endif

/* ---- Mistakes ---- */

static void start_and_wait(void* args) {
    (void)args;
    begin();
    while (atomic_load(&most_running) < 3) kr_time_sleep_ms(1);
    kr_spawn(start_and_wait, NULL, 0);
    end();
}

static void spawn_at_step_1(void* args) {
    (void)args;
    wait_for_step(1);
    int now = 0;
    kr_spawn(end_at_step, &now, sizeof(now));
}

static void* spawn_outside(void* arg) {
    (void)arg;
    int now = 0;
    kr_spawn(end_at_step, &now, sizeof(now));
    return NULL;
}

/* Until this many tasks have started or wait in `spawn`. */
static void until_left(size_t wanted) {
    for (size_t left = 0; left < wanted;) {
        pthread_mutex_t* l = kr_tasks_lock();
        left = kr_tasks.left;
        kr_sys_unlock(l);
        kr_time_sleep_ms(1);
    }
}

/* Two others wait in `spawn` before the only task that is left does. */
static void behind_others(void) {
    int later = 2;
    kr_tasks_limit(2);
    kr_spawn(spawn_at_step_1, NULL, 0);
    kr_spawn(end_at_step, &later, sizeof(later));
    kr_tasks_limit(1);
    pthread_t t;
    for (size_t i = 0; i < 2; i++) {
        CHECK(pthread_create(&t, NULL, spawn_outside, NULL) == 0, "thread");
        until_left(3 + i);
    }
    atomic_store(&step, 1);
    until_left(5);
    atomic_store(&step, 2); /* now one of the two threads ends */
    kr_tasks_wait(-1);
}

static void wait_in_task(void* args) {
    (void)args;
    kr_tasks_wait(-1);
}

static int endless(int n) {
    volatile char part[1000];
    part[n % 1000] = (char)n;
    return n < 0 ? 0 : endless(n + 1) + part[n % 1000];
}

static void overflow(void* args) {
    (void)args;
    printf("%d", endless(0));
}

static void* unlock_other(void* arg) {
    kr_mutex_unlock(*(KrMutex*)arg);
    return NULL;
}

static void panics(const char* what) {
    KrMutex m = kr_mutex_new();
    pthread_t t;
    if (strcmp(what, "twice") == 0) {
        kr_mutex_lock(m);
        kr_mutex_lock(m);
    } else if (strcmp(what, "other") == 0) {
        kr_mutex_lock(m);
        CHECK(pthread_create(&t, NULL, unlock_other, &m) == 0, "thread");
        pthread_join(t, NULL);
    } else if (strcmp(what, "all") == 0) {
        kr_tasks_limit(3);
        for (int i = 0; i < 3; i++) kr_spawn(start_and_wait, NULL, 0);
        kr_tasks_wait(-1);
    } else if (strcmp(what, "behind") == 0) {
        behind_others();
    } else if (strcmp(what, "wait") == 0) {
        kr_spawn(wait_in_task, NULL, 0);
        kr_tasks_wait(-1);
    } else if (strcmp(what, "none") == 0) {
        refuse_threads = true;
        kr_spawn(wait_in_task, NULL, 0);
    } else if (strcmp(what, "none_os") == 0) {
        refuse_threads = true;
        kr_spawn_os(wait_in_task, NULL, 0);
    } else if (strcmp(what, "stack") == 0) {
        kr_spawn(overflow, NULL, 0);
        kr_tasks_wait(-1);
    } else if (strcmp(what, "select") == 0) {
        KrChannelResult r;
        kr_select(NULL, 0, -1, &r);
    } else if (strcmp(what, "in_use") == 0) {
        kr_mutex_lock(m);
        kr_mutex_drop(&m);
    } else if (strcmp(what, "room") == 0) {
        kr_channel_new(0, 1);
    } else if (strcmp(what, "limit") == 0) {
        kr_tasks_limit(0);
    }
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "shared") == 0) {
        shared();
    } else if (strcmp(mode, "lock") == 0) {
        lock();
    } else if (strcmp(mode, "channel") == 0) {
        channel();
    } else if (strcmp(mode, "naps") == 0) {
        naps_channel();
    } else if (strcmp(mode, "sides") == 0) {
        sides();
    } else if (strcmp(mode, "tasks") == 0) {
        tasks();
    } else if (strcmp(mode, "changes") == 0) {
        changes();
    } else if (strcmp(mode, "no_threads") == 0) {
        no_threads();
    } else if (strcmp(mode, "waits") == 0) {
        waits();
    } else if (strcmp(mode, "crowd") == 0) {
        crowd();
    } else if (strcmp(mode, "select") == 0) {
        selecting();
    } else if (strcmp(mode, "storm") == 0) {
        storming();
    } else if (strcmp(mode, "bursts") == 0) {
        bursts();
    } else if (strcmp(mode, "panic") == 0 && argc > 2) {
        panics(argv[2]);
        fprintf(stderr, "no panic\n");
        return 3;
    } else {
        fprintf(stderr, "unknown mode\n");
        return 2;
    }
    return 0;
}
