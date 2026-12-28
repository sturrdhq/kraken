/* Tests for `std/tls`. The other side is a server in this program, which uses AWS-LC directly on
 * threads of its own, or bytes that are wrong on purpose. */
#define KR_TASKS 1
#define KR_TLS_SYSTEM
#include "kraken_rt.h"
#include "text.h"
#include "looked.h"
#include "sys.h"
#include "clock.h"
#include "sync.h"
#include "net.h"
/* The compiler compares the declarations in tls.h with these. */
#include <openssl/aead.h>
#include <openssl/err.h>
#include <openssl/hkdf.h>
#include <openssl/pem.h>
#include <openssl/pool.h>
#include <openssl/rand.h>
#include <openssl/ssl.h>
#if defined(__APPLE__)
#include <Security/Security.h>
#endif

/* How often the runtime sends. */
static atomic_int sends;
#define send(fd, data, len, flags) (atomic_fetch_add(&sends, 1), looked(fd, send(fd, data, len, flags)))
#include "tls.h"
#undef send

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d, errno %d)\n", what, __LINE__, errno);  \
            ERR_print_errors_fp(stderr);                                                 \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

/* Also says which error it was. */
#define IS(got, want, what)                                                              \
    do {                                                                                 \
        int is_ = (got);                                                                 \
        if (is_ != (want)) fprintf(stderr, "%d and not %d\n", is_, (int)(want));         \
        CHECK(is_ == (want), what);                                                      \
    } while (0)

#if defined(__APPLE__)
_Static_assert(KR_CF_UTF8 == kCFStringEncodingUTF8, "utf-8");
_Static_assert(KR_SEC_HOST_NAME_MISMATCH == errSecHostNameMismatch, "host");
_Static_assert(KR_SEC_CERTIFICATE_EXPIRED == errSecCertificateExpired, "expired");
_Static_assert(KR_SEC_CERTIFICATE_NOT_VALID_YET == errSecCertificateNotValidYet, "not yet");
_Static_assert(KR_SEC_NOT_TRUSTED == errSecNotTrusted, "issuer");
_Static_assert(KR_SEC_CREATE_CHAIN_FAILED == errSecCreateChainFailed, "chain");
#endif

#include "test_certs.h"

static KrStrView lit(const char* s) { return kr_strview_lit(s, strlen(s)); }
static KrStrView view(const KrStr* s) { return kr_str_as_view(s); }
static int64_t ms_since(int64_t from) { return (kr_time_timer_ns() - from) / 1000000; }

/* ---- Servers ---- */

typedef enum Does {
    ECHOES,   /* sends everything back, and says goodbye when the client does */
    ENDS,     /* sends "all" and says goodbye */
    CUTS,     /* sends "half" and closes, without a goodbye */
    WAITS,    /* does nothing after the handshake */
    SILENT,   /* does not even answer the first message */
    HTTP,     /* does not know TLS */
    GARBAGE,  /* sends random bytes */
} Does;

typedef struct Server {
    SSL_CTX* settings;
    Does does;
    int fd;
    atomic_bool alone; /* the client has ended */
    char host[80];     /* whom the client wanted, if it said that */
    bool goodbye;      /* the client has ended properly */
    pthread_t thread;
} Server;

static EVP_PKEY* root_key;
static X509* root;
static KrTlsTrust* trust; /* only `root` */

static int choose(SSL* s, const uint8_t** out, uint8_t* n, const uint8_t* in, unsigned in_n, void* arg) {
    (void)s;
    (void)arg;
    static const uint8_t ours[] = "\x08http/1.1";
    int won = SSL_select_next_proto((uint8_t**)out, n, ours, 9, in, in_n);
    return won == OPENSSL_NPN_NEGOTIATED ? SSL_TLSEXT_ERR_OK : SSL_TLSEXT_ERR_NOACK;
}

/* `by` signs the certificate. NULL is `root`. */
static SSL_CTX* settings_of(const char* owner, const char* hosts, int days, X509* by, EVP_PKEY* by_key) {
    SSL_CTX* s = SSL_CTX_new(TLS_server_method());
    EVP_PKEY* key = new_key(false);
    X509* cert = new_cert(owner, hosts, days, key, by != NULL ? by : root, by != NULL ? by_key : root_key);
    CHECK(s != NULL && SSL_CTX_use_certificate(s, cert) == 1 && SSL_CTX_use_PrivateKey(s, key) == 1, "server");
    SSL_CTX_set_alpn_select_cb(s, choose, NULL);
    X509_free(cert);
    EVP_PKEY_free(key);
    return s;
}

static SSL_CTX* settings(const char* hosts, int days, X509* by, EVP_PKEY* by_key) {
    return settings_of("Test server", hosts, days, by, by_key);
}

static KrStr pem_of(X509* x) {
    BIO* b = BIO_new(BIO_s_mem());
    const uint8_t* bytes;
    size_t len;
    CHECK(b != NULL && PEM_write_bio_X509(b, x) == 1 && BIO_mem_contents(b, &bytes, &len) == 1, "pem");
    KrStr out = {NULL, 0, 0};
    kr_text_add(&out, (KrStrView){bytes, len});
    BIO_free(b);
    return out;
}

static void prepare(void) {
    root_key = new_key(false);
    root = new_cert("Test root", NULL, 100, root_key, NULL, NULL);
    KrStr pem = pem_of(root);
    CHECK(kr_tls_trust(view(&pem), &trust) == 0, "trust");
    kr_str_drop(&pem);
}

static void clean_up(void) {
    kr_tls_trust_drop(&trust);
    X509_free(root);
    EVP_PKEY_free(root_key);
}

/* Reads until the client has closed. macOS does not always report that, if the client sent many
 * small packets and closed without reading everything. */
static void drain(Server* s) {
    char part[4096];
    struct timeval often = {0, 100000};
    setsockopt(s->fd, SOL_SOCKET, SO_RCVTIMEO, &often, sizeof(often));
    for (;;) {
        ssize_t n = read(s->fd, part, sizeof(part));
        if (n == 0 || (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK)) return;
        if (n < 0 && atomic_load(&s->alone)) return;
    }
}

static void* serve(void* arg) {
    Server* s = arg;
    /* If the client is gone, that may not end the test. Only for this thread, because the client
     * has to manage without. */
    sigset_t pipe_only;
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_only, NULL);
    if (s->does == HTTP) {
        char part[100];
        CHECK(read(s->fd, part, sizeof(part)) > 0, "a first message");
        CHECK(write(s->fd, "HTTP/1.1 400 Bad Request\r\n\r\n", 28) == 28, "http");
    }
    if (s->does == GARBAGE) {
        uint8_t noise[300];
        RAND_bytes(noise, sizeof(noise));
        CHECK(write(s->fd, noise, sizeof(noise)) == sizeof(noise), "noise");
    }
    if (s->does == SILENT || s->does == HTTP || s->does == GARBAGE) {
        drain(s);
        close(s->fd);
        return NULL;
    }
    SSL* ssl = SSL_new(s->settings);
    CHECK(ssl != NULL && SSL_set_fd(ssl, s->fd) == 1, "a server");
    if (SSL_accept(ssl) == 1) {
        const char* host = SSL_get_servername(ssl, TLSEXT_NAMETYPE_host_name);
        snprintf(s->host, sizeof(s->host), "%s", host != NULL ? host : "");
        static _Thread_local uint8_t part[20000];
        /* This fails if the client is already gone. */
        if (s->does == ENDS && SSL_write(ssl, "all", 3) == 3) SSL_shutdown(ssl);
        if (s->does == CUTS) SSL_write(ssl, "half", 4);
        if (s->does == ECHOES) {
            int n;
            while ((n = SSL_read(ssl, part, sizeof(part))) > 0) {
                if (SSL_write(ssl, part, n) != n) break;
            }
            s->goodbye = n == 0 && SSL_get_error(ssl, n) == SSL_ERROR_ZERO_RETURN;
            if (s->goodbye) SSL_shutdown(ssl);
        }
        if (s->does == CUTS) shutdown(s->fd, SHUT_WR);
        drain(s);
    }
    ERR_clear_error();
    SSL_free(ssl);
    close(s->fd);
    return NULL;
}

/* A new connection. `a` is for tls.h. `b` is an ordinary one, where only the thread waits.
 *
 * A Mac has about 16,000 ports, and each one is blocked for 30 seconds after its use. So most
 * connections do not need one. */
typedef enum Pairs {
    MIXED,
    ONLY_TCP,
    ONLY_UNIX, /* the system never moves anything on by itself, so it stays full if nobody reads */
} Pairs;
static atomic_int pairs;

static void pair(int* a, int* b) {
    static atomic_uint count;
    int which = atomic_load(&pairs);
    if (which == ONLY_UNIX || (which == MIXED && atomic_fetch_add(&count, 1) % 4 != 0)) {
        int both[2];
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, both) == 0, "a pair");
        *a = both[0];
        *b = both[1];
        for (int i = 0; i < 2; i++) {
            /* As much room as TCP has, or both sides of `echo` can wait for each other. */
            int room = 200000;
            CHECK(setsockopt(both[i], SOL_SOCKET, SO_SNDBUF, &room, sizeof(room)) == 0, "room");
            CHECK(setsockopt(both[i], SOL_SOCKET, SO_RCVBUF, &room, sizeof(room)) == 0, "room");
#if defined(__APPLE__)
            /* On macOS, blocking SIGPIPE in one thread is not enough. */
            int yes = 1;
            CHECK(setsockopt(*b, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof(yes)) == 0, "no signal");
#endif
        }
        CHECK(fcntl(*a, F_SETFL, O_NONBLOCK) == 0, "only the task waits");
        CHECK(kr_net_prepare(*a, AF_UNIX) == 0, "for tls.h");
        return;
    }
    int listener;
    KrNetAddress at;
    CHECK(kr_net_listen(lit("127.0.0.1"), 0, &listener) == 0 && kr_net_own_address(listener, &at) == 0, "listen");
    CHECK(kr_net_connect(lit("127.0.0.1"), at.port, 20000, a) == 0, "connect");
    KrNetAddress from;
    CHECK(kr_net_accept(listener, 20000, b, &from) == 0, "accept");
    int flags = fcntl(*b, F_GETFL);
    CHECK(flags >= 0 && fcntl(*b, F_SETFL, flags & ~O_NONBLOCK) == 0, "an ordinary one");
    kr_net_close(&listener);
}

/* Returns the end for the client. */
static int start(Server* s, SSL_CTX* with, Does does) {
    int fd;
    s->settings = with;
    s->does = does;
    atomic_store(&s->alone, false);
    s->host[0] = 0;
    s->goodbye = false;
    pair(&fd, &s->fd);
    CHECK(pthread_create(&s->thread, NULL, serve, s) == 0, "thread");
    return fd;
}

static void ended(Server* s) {
    atomic_store(&s->alone, true);
    CHECK(pthread_join(s->thread, NULL) == 0, "join");
}

#define HOSTS "DNS:kraken.test,DNS:*.kraken.test,IP:127.0.0.1,IP:::1"

static int connect_to(Server* s, SSL_CTX* with, Does does, const char* host, int64_t ms, KrTls** out) {
    int fd = start(s, with, does);
    int err = kr_tls_client(&fd, lit(host), lit("http/1.1"), trust, ms, out);
    CHECK(fd == -1, "the connection is not ours any more");
    CHECK((err == 0) == (*out != NULL), "one of both");
    CHECK(ERR_peek_error() == 0, "no error stays behind");
    return err;
}

/* ---- Running every test on a thread and in a task ---- */

static void in_task(void* args) {
    void (*run)(void);
    memcpy(&run, args, sizeof(run));
    run();
}

static void both(void (*run)(void)) {
    run();
    kr_spawn(in_task, &run, sizeof(run));
    CHECK(kr_tasks_wait(120000), "the task ends");
}

/* ---- talk ---- */

static void echo(KrTls* t, size_t len) {
    KrStr out = {NULL, 0, 0};
    KrStr in = {NULL, 0, 0};
    kr_text_reserve(&out, len);
    kr_tls_enter(); /* the task uses AWS-LC itself here */
    RAND_bytes(out.ptr, len);
    kr_tls_leave();
    out.len = len;
    size_t sent = 0;
    while (in.len < len) {
        /* Not everything at once, or both sides only write. */
        size_t part = len - sent < 30000 ? len - sent : 30000;
        IS(kr_tls_write(t, (KrStrView){out.ptr + sent, part}, 20000), 0, "write");
        sent += part;
        while (in.len < sent) {
            size_t n;
            IS(kr_tls_read(t, &in, 1 + (in.len * 7) % 40000, 20000, &n), 0, "read");
            CHECK(n > 0, "not the end");
        }
    }
    CHECK(in.len == len && memcmp(in.ptr, out.ptr, len) == 0, "the same bytes");
    kr_str_drop(&in);
    kr_str_drop(&out);
}

/* What arrives goes behind what is in the list, also if there is just enough room, or one byte less. */
static void rooms(KrTls* t) {
    KrStrView before = lit("seventeen letters");
    uint8_t out[100];
    memset(out, 'x', sizeof(out));
    for (size_t room = 99; room <= 101; room++) {
        KrStr in = {NULL, 0, 0};
        kr_text_reserve(&in, before.len + room);
        size_t cap = in.cap;
        CHECK(cap == before.len + room, "the room");
        kr_text_add(&in, before);
        IS(kr_tls_write(t, (KrStrView){out, sizeof(out)}, 20000), 0, "write");
        size_t n;
        IS(kr_tls_read(t, &in, sizeof(out), 20000, &n), 0, "read");
        CHECK(n == sizeof(out) && in.len == before.len + n, "all of it");
        CHECK(memcmp(in.ptr, before.ptr, before.len) == 0, "what was there");
        CHECK(memcmp(in.ptr + before.len, out, n) == 0, "what has arrived");
        CHECK(room < n || in.cap == cap, "there was enough room");
        kr_str_drop(&in);
    }
}

static void talks(void) {
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    for (int version = TLS1_3_VERSION; version >= TLS1_2_VERSION; version--) {
        CHECK(SSL_CTX_set_max_proto_version(with, (uint16_t)version) == 1, "version");
        Server s;
        KrTls* t;
        size_t n;
        KrStr got = {NULL, 0, 0};
        IS(connect_to(&s, with, ECHOES, "kraken.test", 20000, &t), 0, "connect");
        CHECK(SSL_version(t->ssl) == version, "the version");
        KrStr alpn = kr_tls_alpn(t);
        CHECK(alpn.len == 8 && memcmp(alpn.ptr, "http/1.1", 8) == 0, "the protocol");
        kr_str_drop(&alpn);
        IS(kr_tls_read(t, &got, 100, 0, &n), ETIMEDOUT, "nothing is there");
        IS(kr_tls_read(t, &got, 100, 30, &n), ETIMEDOUT, "still nothing");
        IS(kr_tls_read(t, &got, 0, 30, &n), EINVAL, "0 bytes");
        echo(t, 1);
        echo(t, 5);
        rooms(t);
        echo(t, 1000000);
        CHECK(t->ahead.cap == 0, "an idle connection keeps nothing");
        kr_tls_finish(&t, 20000);
        CHECK(t == NULL, "it is gone");
        ended(&s);
        CHECK(s.goodbye, "the server knows that it was everything");
        CHECK(strcmp(s.host, "kraken.test") == 0, "it knows the host");

        IS(connect_to(&s, with, ENDS, "www.kraken.test.", 20000, &t), 0, "connect");
        IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "read");
        CHECK(n == 3 && memcmp(got.ptr, "all", 3) == 0, "all");
        IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "the end");
        CHECK(n == 0, "nothing more comes");
        IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "again");
        CHECK(n == 0, "still the end");
        kr_tls_finish(&t, 20000);
        ended(&s);
        CHECK(strcmp(s.host, "www.kraken.test") == 0, "without the last dot");

        got.len = 0;
        IS(connect_to(&s, with, CUTS, "127.0.0.1", 20000, &t), 0, "connect");
        IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "read");
        CHECK(n == 4 && memcmp(got.ptr, "half", 4) == 0, "half");
        IS(kr_tls_read(t, &got, 100, 20000, &n), KR_ERR_TLS_CUT, "it was cut");
        IS(kr_tls_read(t, &got, 100, 20000, &n), KR_ERR_TLS_CUT, "it stays like that");
        IS(kr_tls_write(t, lit("x"), 20000), KR_ERR_TLS_CUT, "writing too");
        kr_tls_finish(&t, 20000);
        ended(&s);

        /* Without a protocol, and closed at once. */
        int fd = start(&s, with, ECHOES);
        IS(kr_tls_client(&fd, lit("::1"), lit(""), trust, 20000, &t), 0, "connect");
        alpn = kr_tls_alpn(t);
        CHECK(alpn.len == 0, "no protocol");
        kr_str_drop(&alpn);
        kr_tls_close(&t);
        kr_tls_close(&t);
        kr_tls_finish(&t, 1000);
        ended(&s);
        CHECK(!s.goodbye, "that was a cut");
        CHECK(s.host[0] == 0, "an address is not sent as a name");
        kr_str_drop(&got);
    }
    SSL_CTX_free(with);
}

/* ---- refuses ---- */

static void refused(SSL_CTX* with, Does does, const char* host, int want, const char* what) {
    Server s;
    KrTls* t;
    IS(connect_to(&s, with, does, host, 20000, &t), want, what);
    ended(&s);
}

static void refuses(void) {
    EVP_PKEY* other_key = new_key(false);
    X509* other = new_cert("Other root", NULL, 100, other_key, NULL, NULL);
    SSL_CTX* good = settings(HOSTS, 10, NULL, NULL);
    SSL_CTX* old = settings(HOSTS, -1, NULL, NULL);
    SSL_CTX* unknown = settings(HOSTS, 10, other, other_key);
    SSL_CTX* only_owner = settings_of("kraken.test", "IP:127.0.0.1", 10, NULL, NULL);
    SSL_CTX* no_ip = settings("DNS:kraken.test,DNS:127.0.0.1", 10, NULL, NULL);
    refused(good, ECHOES, "kraken.example", KR_ERR_TLS_HOST, "another host");
    refused(good, ECHOES, "a.b.kraken.test", KR_ERR_TLS_HOST, "`*` is only one part");
    refused(only_owner, ECHOES, "kraken.test", KR_ERR_TLS_HOST, "the name of the owner does not count");
    refused(good, ECHOES, "127.0.0.2", KR_ERR_TLS_HOST, "another address");
    refused(good, ECHOES, "::2", KR_ERR_TLS_HOST, "another address");
    refused(no_ip, ECHOES, "127.0.0.1", KR_ERR_TLS_HOST, "a name is no address");
    refused(old, ECHOES, "kraken.test", KR_ERR_TLS_EXPIRED, "too old");
    refused(unknown, ECHOES, "kraken.test", KR_ERR_TLS_ISSUER, "nobody knows who signed it");
    refused(good, HTTP, "kraken.test", KR_ERR_TLS_NOT_TLS, "no TLS");
    CHECK(SSL_CTX_set_min_proto_version(good, TLS1_VERSION) == 1, "old versions");
    CHECK(SSL_CTX_set_max_proto_version(good, TLS1_1_VERSION) == 1, "old versions");
    refused(good, ECHOES, "kraken.test", KR_ERR_TLS_VERSION, "TLS 1.1");
    for (int i = 0; i < 20; i++) {
        Server s;
        KrTls* t;
        CHECK(connect_to(&s, good, GARBAGE, "kraken.test", 20000, &t) != 0, "noise");
        ended(&s);
    }

    /* Wrong questions. */
    Server s;
    KrTls* t;
    char many[400];
    memset(many, 'a', sizeof(many));
    IS(connect_to(&s, good, SILENT, "", 20000, &t), KR_ERR_NO_ADDRESS, "no host");
    ended(&s);
    int fd = start(&s, good, SILENT);
    IS(kr_tls_client(&fd, (KrStrView){(uint8_t*)many, 400}, lit(""), trust, 20000, &t), KR_ERR_NO_ADDRESS, "long");
    ended(&s);
    fd = start(&s, good, SILENT);
    KrStrView zero = {(const uint8_t*)"a\0b", 3};
    IS(kr_tls_client(&fd, zero, lit(""), trust, 20000, &t), KR_ERR_ZERO_BYTE, "a zero byte");
    ended(&s);
    fd = start(&s, good, SILENT);
    IS(kr_tls_client(&fd, lit("a"), (KrStrView){(uint8_t*)many, 256}, trust, 20000, &t), EINVAL, "long protocol");
    CHECK(fd == -1 && t == NULL, "closed");
    ended(&s);
    uint16_t port = 1; /* nothing listens there */
    IS(kr_tls_connect(lit("127.0.0.1"), port, lit(""), trust, 20000, &t), ECONNREFUSED, "nobody");
    CHECK(t == NULL, "nothing");

    KrTlsTrust* bad;
    KrStr pem = pem_of(root);
    KrStr pem2 = pem_of(other);
    IS(kr_tls_trust(lit(""), &bad), KR_ERR_TLS_BAD_LIST, "empty");
    IS(kr_tls_trust(lit("hello"), &bad), KR_ERR_TLS_BAD_LIST, "no list");
    IS(kr_tls_trust((KrStrView){pem.ptr, pem.len - 40}, &bad), KR_ERR_TLS_BAD_LIST, "half of one");
    CHECK(bad == NULL, "nothing");
    kr_text_add(&pem2, (KrStrView){pem.ptr, pem.len / 2});
    IS(kr_tls_trust(view(&pem2), &bad), KR_ERR_TLS_BAD_LIST, "the second one is damaged");
    pem2.len -= pem.len / 2;
    kr_text_add(&pem2, view(&pem));
    kr_text_add(&pem2, view(&pem));
    KrTlsTrust* two;
    IS(kr_tls_trust(view(&pem2), &two), 0, "two, and one of them twice");
    KrTlsTrust* before = trust;
    trust = two;
    Server s2;
    IS(connect_to(&s2, unknown, ECHOES, "kraken.test", 20000, &t), 0, "now it is known");
    kr_tls_trust_drop(&two); /* the connection still has it */
    echo(t, 100);
    kr_tls_finish(&t, 20000);
    ended(&s2);

    /* The certificate of the server itself, without the one that signed it. */
    X509* own = SSL_CTX_get0_certificate(unknown);
    KrStr pem3 = pem_of(own);
    IS(kr_tls_trust(view(&pem3), &trust), 0, "one that is no root");
    IS(connect_to(&s2, unknown, ECHOES, "kraken.test", 20000, &t), 0, "it is enough");
    echo(t, 100);
    kr_tls_finish(&t, 20000);
    ended(&s2);
    SSL_CTX* by_own = settings(HOSTS, 10, own, SSL_CTX_get0_privatekey(unknown));
    SSL_CTX* good2 = settings(HOSTS, 10, NULL, NULL);
    refused(unknown, ECHOES, "kraken.example", KR_ERR_TLS_HOST, "still only for its hosts");
    refused(good2, ECHOES, "kraken.test", KR_ERR_TLS_ISSUER, "another one");
    refused(by_own, ECHOES, "kraken.test", KR_ERR_TLS_ISSUER, "it may not sign others");
    kr_tls_trust_drop(&trust);
    kr_str_drop(&pem3);
    SSL_CTX_free(by_own);
    SSL_CTX_free(good2);

    /* Somebody uses the name of our root, but has another key. */
    X509* fake = new_cert("Test root", NULL, 100, other_key, NULL, NULL);
    SSL_CTX* by_fake = settings(HOSTS, 10, fake, other_key);
    trust = before;
    refused(by_fake, ECHOES, "kraken.test", KR_ERR_TLS_CERT, "the name of our root, but not its key");
    SSL_CTX_free(by_fake);
    X509_free(fake);
    kr_str_drop(&pem);
    kr_str_drop(&pem2);

    SSL_CTX_free(good);
    SSL_CTX_free(old);
    SSL_CTX_free(unknown);
    SSL_CTX_free(no_ip);
    SSL_CTX_free(only_owner);
    X509_free(other);
    EVP_PKEY_free(other_key);
}

/* ---- limits ---- */

static void limits(void) {
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    Server s;
    KrTls* t;
    int64_t from = kr_time_timer_ns();
    IS(connect_to(&s, with, SILENT, "kraken.test", 100, &t), ETIMEDOUT, "no answer");
    CHECK(ms_since(from) >= 99 && ms_since(from) < 15000, "after the limit");
    ended(&s);
    IS(connect_to(&s, with, SILENT, "kraken.test", 0, &t), ETIMEDOUT, "no time at all");
    ended(&s);

    /* After the limit nothing goes on, even if more arrives all the time. */
    IS(connect_to(&s, with, ECHOES, "kraken.test", 20000, &t), 0, "connect");
    IS(kr_tls_write(t, lit("x"), 20000), 0, "write");
    struct pollfd p = {t->fd, POLLIN, 0};
    CHECK(poll(&p, 1, 20000) == 1, "the answer");
    KrTlsTry now = {.seen = kr_net_seen(t->fd, false), .what = KR_SSL_ERROR_WANT_READ};
    IS(kr_tls_wait(t, &now, kr_time_limit(0)), 0, "it looks once more");
    CHECK(now.must_ask, "and asks the system");
    IS(kr_tls_wait(t, &now, kr_time_limit(0)), ETIMEDOUT, "too late");
    now.again = true;
    IS(kr_tls_wait(t, &now, kr_time_limit(0)), ETIMEDOUT, "also too late");
    from = kr_time_timer_ns();
    IS(kr_tls_wait(t, &now, kr_time_limit(20000)), 0, "it tries again");
    CHECK(!now.again && ms_since(from) < 15000, "without waiting");
    IS(kr_tls_wait(t, &now, kr_time_limit(0)), 0, "that wasn't after the limit");
    kr_tls_finish(&t, 20000);
    ended(&s);

    IS(connect_to(&s, with, WAITS, "kraken.test", 20000, &t), 0, "connect");
    KrStr much = {NULL, 0, 0};
    kr_text_reserve(&much, 30000000);
    memset(much.ptr, 'x', 30000000);
    much.len = 30000000;
    from = kr_time_timer_ns();
    int err = kr_tls_write(t, view(&much), 200);
    /* The server reads without understanding, so it may also be fast enough. */
    CHECK(err == 0 || err == ETIMEDOUT, "a large write");
    if (err != 0) IS(kr_tls_write(t, lit("x"), 100), ETIMEDOUT, "it is of no more use");
    kr_str_drop(&much);
    kr_tls_close(&t);
    ended(&s);

    /* The other side has closed, and we find out by writing. That may not end the program. */
    IS(connect_to(&s, with, CUTS, "kraken.test", 20000, &t), 0, "connect");
    struct linger none = {1, 0};
    setsockopt(s.fd, SOL_SOCKET, SO_LINGER, &none, sizeof(none));
    shutdown(t->fd, SHUT_WR);
    ended(&s);
    err = 0;
    for (int i = 0; i < 100 && err == 0; i++) err = kr_tls_write(t, lit("hello"), 20000);
    CHECK(err == EPIPE || err == ECONNRESET, "it is closed");
    kr_tls_finish(&t, 100);
    SSL_CTX_free(with);
}

/* ---- pieces ---- */

/* Passes on what the server sends, `step` bytes at a time, and at most `most` of it. */
typedef struct Relay {
    int from;
    int to;
    size_t step;
    size_t most;
    int pause_ms;
    size_t passed;
    pthread_t thread;
    bool late; /* it had a limit, and nothing came */
} Relay;

static void* relay(void* arg) {
    Relay* r = arg;
    char part[4096];
    sigset_t pipe_only;
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_only, NULL);
    while (r->passed < r->most) {
        size_t want = r->most - r->passed < r->step ? r->most - r->passed : r->step;
        ssize_t n = read(r->from, part, want);
        r->late = n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK);
        if (n <= 0 || write(r->to, part, (size_t)n) != n) break;
        r->passed += (size_t)n;
        if (r->pause_ms > 0) kr_time_sleep_ms(r->pause_ms);
    }
    shutdown(r->to, SHUT_WR);
    shutdown(r->from, SHUT_RD);
    return NULL;
}

static void plain(int fd) { CHECK(fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) & ~O_NONBLOCK) == 0, "an ordinary one"); }

/* A client, a server, and one relay in each direction. */
static int start_with_relay(Server* s, SSL_CTX* with, Does does, Relay r[2], size_t step, size_t most, int ms) {
    int client;
    int near;
    int far = start(s, with, does);
    pair(&client, &near);
    plain(far);
    r[0] = (Relay){near, far, step, SIZE_MAX, 0, 0, s->thread, false};
    r[1] = (Relay){far, near, step, most, ms, 0, s->thread, false};
    for (int i = 0; i < 2; i++) CHECK(pthread_create(&r[i].thread, NULL, relay, &r[i]) == 0, "thread");
    return client;
}

static void ended_with_relay(Server* s, Relay r[2]) {
    for (int i = 0; i < 2; i++) pthread_join(r[i].thread, NULL);
    close(r[0].from);
    close(r[0].to);
    ended(s);
}

static void pieces(void) {
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    for (int version = TLS1_3_VERSION; version >= TLS1_2_VERSION; version--) {
        CHECK(SSL_CTX_set_max_proto_version(with, (uint16_t)version) == 1, "version");
        Server s;
        Relay r[2];
        KrTls* t;
        KrStr got = {NULL, 0, 0};
        size_t n;
        for (size_t step = 1; step < 4000; step = step * 5 + 1) {
            int fd = start_with_relay(&s, with, ECHOES, r, step, SIZE_MAX, 0);
            IS(kr_tls_client(&fd, lit("kraken.test"), lit(""), trust, 60000, &t), 0, "connect in pieces");
            echo(t, step < 10 ? 3000 : 60000);
            kr_tls_finish(&t, 20000);
            ended_with_relay(&s, r);
        }

        /* Cut at every place. The client never takes a part for the whole. */
        int fd = start_with_relay(&s, with, ENDS, r, 4096, SIZE_MAX, 0);
        IS(kr_tls_client(&fd, lit("kraken.test"), lit(""), trust, 20000, &t), 0, "connect");
        do IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "read");
        while (n > 0);
        kr_tls_finish(&t, 20000);
        ended_with_relay(&s, r);
        size_t all = r[1].passed;
        CHECK(all > 500, "everything");
        /* Signatures do not always have the same length. */
        for (size_t most = 0; most < all - 10; most += most > all - 60 ? 3 : 41) {
            fd = start_with_relay(&s, with, ENDS, r, 4096, most, 0);
            int err = kr_tls_client(&fd, lit("kraken.test"), lit(""), trust, 20000, &t);
            while (err == 0) {
                err = kr_tls_read(t, &got, 100, 20000, &n);
                CHECK(err != 0 || n > 0, "it is not the end");
            }
            CHECK(err == KR_ERR_TLS_CUT || err == ECONNRESET || err == EPIPE, "it was cut");
            kr_tls_close(&t);
            ended_with_relay(&s, r);
        }

        /* One byte at a time does not get past the limit. */
        fd = start_with_relay(&s, with, ECHOES, r, 1, SIZE_MAX, 5);
        int64_t from = kr_time_timer_ns();
        IS(kr_tls_client(&fd, lit("kraken.test"), lit(""), trust, 300, &t), ETIMEDOUT, "too slow");
        CHECK(ms_since(from) >= 299 && ms_since(from) < 15000, "after the limit");
        ended_with_relay(&s, r);
        kr_str_drop(&got);
    }
    SSL_CTX_free(with);
}

/* ---- many ---- */

#define MANY 60
static Server many_servers[MANY];
static atomic_int many_done;

static void many_client(void* args) {
    int fd;
    KrTls* t;
    memcpy(&fd, args, sizeof(fd));
    IS(kr_tls_client(&fd, lit("kraken.test"), lit("http/1.1"), trust, 60000, &t), 0, "connect");
    for (int i = 0; i < 10; i++) {
        echo(t, 1 + (size_t)i * 4000);
        kr_task_yield();
    }
    kr_tls_finish(&t, 20000);
    atomic_fetch_add(&many_done, 1);
}

static void many(void) {
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    for (int i = 0; i < MANY; i++) {
        int fd = start(&many_servers[i], with, ECHOES);
        kr_spawn(many_client, &fd, sizeof(fd));
    }
    CHECK(kr_tasks_wait(120000) && atomic_load(&many_done) == MANY, "all of them");
    for (int i = 0; i < MANY; i++) ended(&many_servers[i]);
    SSL_CTX_free(with);
}

/* ---- system ---- */

/* Whom the computer trusts. It does not know our root. */
static void system_refuses(void) {
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    KrTls* t;
    Server s;
    for (int i = 0; i < 3; i++) {
        /* Without a limit and outside tasks, macOS is asked on this thread. */
        int fd = start(&s, with, ECHOES);
        int err = kr_tls_client_system(&fd, lit("kraken.test"), kr_time_limit(i == 0 ? -1 : 60000), &t);
#if defined(__linux__)
        if (err == KR_ERR_TLS_NO_LIST) err = KR_ERR_TLS_ISSUER; /* a small system */
#endif
        IS(err, KR_ERR_TLS_ISSUER, "it does not know our root");
        CHECK(t == NULL && fd == -1, "closed");
        ended(&s);
    }
    SSL_CTX_free(with);
}

#if defined(__APPLE__)
static void system_task(void* args) {
    int fd;
    KrTls* t;
    memcpy(&fd, args, sizeof(fd));
    IS(kr_tls_client_system(&fd, lit("kraken.test"), kr_time_limit(60000), &t), KR_ERR_TLS_ISSUER, "refused");
    atomic_fetch_add(&many_done, 1);
}

/* More than KR_TLS_CHECKS_MOST at once. */
static void system_many(void) {
    static Server servers[100];
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    for (int i = 0; i < 100; i++) {
        int fd = start(&servers[i], with, ECHOES);
        kr_spawn(system_task, &fd, sizeof(fd));
    }
    CHECK(kr_tasks_wait(120000) && atomic_load(&many_done) == 100, "all of them");
    CHECK(atomic_load(&kr_tls_checks) == 0, "no question is left");
    for (int i = 0; i < 100; i++) ended(&servers[i]);
    SSL_CTX_free(with);
}

/* If the answer comes too late, nobody uses it. The thread that asks still ends. */
static void system_late(void) {
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    for (int ms = 1; ms < 40; ms += 2) {
        Server s;
        KrTls* t;
        int fd = start(&s, with, ECHOES);
        int err = kr_tls_client_system(&fd, lit("kraken.test"), kr_time_limit(ms), &t);
        CHECK(err == ETIMEDOUT || err == KR_ERR_TLS_ISSUER, "too late, or refused");
        ended(&s);
    }
    SSL_CTX_free(with);
    int64_t from = kr_time_timer_ns();
    while (atomic_load(&kr_tls_checks) > 0) {
        CHECK(ms_since(from) < 60000, "it ends");
        kr_time_sleep_ms(1);
    }
}
#else
static void list(const char* mode) {
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    KrStr pem = pem_of(root);
    int fd = open("roots.pem", O_WRONLY | O_CREAT | O_TRUNC, 0600);
    CHECK(fd >= 0 && write(fd, pem.ptr, pem.len) == (ssize_t)pem.len && close(fd) == 0, "write");
    fd = open("bad.pem", O_WRONLY | O_CREAT | O_TRUNC, 0600);
    CHECK(fd >= 0 && write(fd, "hello", 5) == 5 && close(fd) == 0, "write");
    int want = 0;
    if (strcmp(mode, "list_file") == 0) setenv("SSL_CERT_FILE", "roots.pem", 1);
    if (strcmp(mode, "list_none") == 0) setenv("SSL_CERT_FILE", "nothing.pem", 1), want = KR_ERR_TLS_NO_LIST;
    if (strcmp(mode, "list_bad") == 0) setenv("SSL_CERT_FILE", "bad.pem", 1), want = KR_ERR_TLS_BAD_LIST;
    if (strcmp(mode, "list_folder") == 0) {
        char name[40];
        snprintf(name, sizeof(name), "%08lx.0", (unsigned long)X509_subject_name_hash(root));
        CHECK(symlink("roots.pem", name) == 0, "link");
        setenv("SSL_CERT_DIR", ".", 1);
    }
    if (strcmp(mode, "list_empty") == 0) {
        /* As if nobody had set them. Then the list of the computer counts, if it has one. */
        const char* const places[] = {
            "/etc/ssl/certs/ca-certificates.crt", "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
            "/etc/pki/tls/certs/ca-bundle.crt",   "/etc/ssl/ca-bundle.pem",
            "/etc/ssl/cert.pem",
        };
        setenv("SSL_CERT_FILE", "", 1);
        setenv("SSL_CERT_DIR", "", 1);
        want = KR_ERR_TLS_NO_LIST;
        for (int i = 0; i < 5; i++) {
            if (access(places[i], R_OK) == 0) want = KR_ERR_TLS_ISSUER;
        }
    }
    for (int i = 0; i < 3; i++) {
        Server s;
        KrTls* t;
        fd = start(&s, with, ECHOES);
        IS(kr_tls_client_system(&fd, lit("kraken.test"), kr_time_limit(20000), &t), want, mode);
        if (t != NULL) echo(t, 100);
        kr_tls_finish(&t, 20000);
        ended(&s);
        fd = start(&s, with, ECHOES);
        if (want == 0) {
            IS(kr_tls_client_system(&fd, lit("kraken.example"), kr_time_limit(20000), &t), KR_ERR_TLS_HOST, "host");
        }
        kr_net_close(&fd);
        ended(&s);
    }
    kr_str_drop(&pem);
    SSL_CTX_free(with);
}

static void add_block(KrStr* list, const char* kind, const uint8_t* der, size_t len) {
    BIO* b = BIO_new(BIO_s_mem());
    const uint8_t* bytes;
    size_t size;
    CHECK(PEM_write_bio(b, kind, "", der, (long)len) > 0 && BIO_mem_contents(b, &bytes, &size) == 1, "pem");
    kr_text_add(list, (KrStrView){bytes, size});
    BIO_free(b);
}

static void add_cert(KrStr* list, const char* kind, X509* x) {
    uint8_t* der = NULL;
    int len = i2d_X509(x, &der);
    CHECK(len > 0, "der");
    add_block(list, kind, der, (size_t)len);
    OPENSSL_free(der);
}

static void accepted(SSL_CTX* with, const char* host, const char* why) {
    Server s;
    KrTls* t;
    IS(connect_to(&s, with, ECHOES, host, 20000, &t), 0, why);
    if (t != NULL) echo(t, 100);
    kr_tls_finish(&t, 20000);
    ended(&s);
}

typedef struct ListArgs {
    KrTlsTrust* trust;
    int fd;
    int want;
} ListArgs;

static void list_task(void* args) {
    ListArgs a;
    memcpy(&a, args, sizeof(a));
    KrTls* t;
    IS(kr_tls_client(&a.fd, lit("kraken.test"), lit(""), a.trust, 60000, &t), a.want, "at once");
    if (t != NULL) echo(t, 100);
    kr_tls_finish(&t, 20000);
    atomic_fetch_add(&many_done, 1);
}

/* A list as computers have it. Only what a server needs is made ready, and the answers are the same as
 * with all of them. With "list_other", AWS-LC reads the list, as it does if it has another form. */
static void list_long(const char* mode) {
    bool other_form = strcmp(mode, "list_other") == 0;
    EVP_PKEY* key = new_key(false);
    X509* others[20];
    KrStr all = {NULL, 0, 0};
    kr_text_add(&all, lit("# Certificates that this computer trusts\n\n"));
    for (int i = 0; i < 20; i++) {
        char name[20];
        snprintf(name, sizeof(name), "Root %d", i);
        others[i] = new_cert(name, NULL, 100, key, NULL, NULL);
        kr_text_add(&all, lit(name));
        kr_text_add(&all, lit("\n====\n"));
        add_cert(&all, other_form && i == 3 ? "X509 CERTIFICATE" : "CERTIFICATE", others[i]);
    }
    /* Our root is the new one for this one, and has the same name. */
    X509* decoy = new_cert("Test root", NULL, -1, key, NULL, NULL);
    add_cert(&all, "CERTIFICATE", decoy);
    add_cert(&all, "CERTIFICATE", root);
    /* A server that is on the list itself. */
    X509* nobody = new_cert("Nobody", NULL, 100, key, NULL, NULL);
    SSL_CTX* own = settings_of("On the list", HOSTS, 10, nobody, key);
    add_cert(&all, "CERTIFICATE", SSL_CTX_get0_certificate(own));
    X509* damaged = new_cert("Damaged", NULL, 100, key, NULL, NULL);
    if (!other_form) {
        KrTlsRoot r = {0};
        uint8_t* der = NULL;
        r.len = (uint32_t)i2d_X509(damaged, &der);
        r.der = der;
        CHECK(kr_tls_root_name(&r), "its name");
        der[r.name - der + r.name_len] = 0x31; /* where its key starts */
        add_block(&all, "CERTIFICATE", der, r.len);
        OPENSSL_free(der);
    }
    int fd = open("roots.pem", O_WRONLY | O_CREAT | O_TRUNC, 0600);
    CHECK(fd >= 0 && write(fd, all.ptr, all.len) == (ssize_t)all.len && close(fd) == 0, "write");
    setenv("SSL_CERT_FILE", "roots.pem", 1);

    SSL_CTX* good = settings(HOSTS, 10, NULL, NULL);
    SSL_CTX* unknown = settings(HOSTS, 10, nobody, key);
    SSL_CTX* old = settings(HOSTS, -1, NULL, NULL);
    SSL_CTX* seventh = settings(HOSTS, 10, others[7], key);
    SSL_CTX* by_damaged = settings(HOSTS, 10, damaged, key);
    /* The same name for AWS-LC, but not the same bytes. */
    X509* loud = new_cert("TEST  ROOT", NULL, 100, root_key, NULL, NULL);
    SSL_CTX* by_loud = settings(HOSTS, 10, loud, root_key);
    EVP_PKEY* middle_key = new_key(false);
    X509* middle = new_cert("Middle", NULL, 100, middle_key, others[9], key);
    SSL_CTX* by_middle = settings(HOSTS, 10, middle, middle_key);
    SSL_CTX* without = settings(HOSTS, 10, middle, middle_key);
    CHECK(SSL_CTX_add1_chain_cert(by_middle, middle) == 1, "chain");

    KrTlsTrust* before = trust;
    IS(kr_tls_trust_system(&trust), 0, mode);
    CHECK((trust->roots == NULL) == other_form, "who reads it");
    size_t count = other_form ? 0 : trust->roots->count;
    CHECK(other_form || (count == 24 && trust->roots->left == 24), "only the names");
    if (strcmp(mode, "list_at_once") == 0) {
        static Server servers[60];
        int started = 0;
        /* Each time with a new list. With only two, one can make all ready while the other one is checked. */
        for (int round = 0; round < 100; round++) {
            int many = round == 0 ? 60 : 2;
            KrTlsTrust* list = kr_tls_trust_new();
            IS(kr_tls_trust_list(list), 0, mode);
            CHECK(list->roots != NULL && list->roots->left == 24, "only the names");
            for (int i = 0; i < many; i++) {
                SSL_CTX* with = i % 5 == 4 ? unknown : round > 0 || i % 5 == 3 ? by_loud : good;
                ListArgs args = {list, start(&servers[i], with, ECHOES), with == unknown ? KR_ERR_TLS_ISSUER : 0};
                kr_spawn(list_task, &args, sizeof(args));
            }
            started += many;
            CHECK(kr_tasks_wait(120000) && atomic_load(&many_done) == started, "all of them");
            for (int i = 0; i < many; i++) ended(&servers[i]);
            CHECK(list->roots->left == 0, "one had to look at all");
            kr_tls_trust_drop(&list);
        }
    }
    if (strcmp(mode, "list_refuses") == 0) {
        refused(unknown, ECHOES, "kraken.test", KR_ERR_TLS_ISSUER, "nobody knows who signed it");
        CHECK(trust->roots->left == 0, "it had to look at all");
    }
    if (strcmp(mode, "list_spelling") == 0) {
        accepted(by_loud, "kraken.test", "nobody has asked for our root before");
        CHECK(trust->roots->left == 0, "it had to look at all");
    }
    for (int i = 0; i < 2; i++) {
        accepted(good, "kraken.test", "our root");
        if (strcmp(mode, "list_long") == 0 && i == 0) CHECK(trust->roots->left == 22, "two have this name");
        accepted(own, "kraken.test", "on the list itself");
        if (strcmp(mode, "list_long") == 0 && i == 0) CHECK(trust->roots->left == 21, "and only itself");
        accepted(seventh, "kraken.test", "another root");
        accepted(by_middle, "kraken.test", "with one in the middle");
        if (strcmp(mode, "list_long") == 0 && i == 0) CHECK(trust->roots->left == 19, "one for each");
        accepted(by_loud, "kraken.test", "the name is written in another way");
        refused(good, ECHOES, "kraken.example", KR_ERR_TLS_HOST, "another host");
        CHECK(other_form || trust->roots->left == 0, "it had to look at all");
        refused(own, ECHOES, "kraken.example", KR_ERR_TLS_HOST, "still only for its hosts");
        refused(old, ECHOES, "kraken.test", KR_ERR_TLS_EXPIRED, "too old");
        refused(unknown, ECHOES, "kraken.test", KR_ERR_TLS_ISSUER, "nobody knows who signed it");
        refused(without, ECHOES, "kraken.test", KR_ERR_TLS_ISSUER, "the one in the middle is missing");
        refused(by_damaged, ECHOES, "kraken.test", KR_ERR_TLS_ISSUER, "a damaged one signs for nobody");
    }
    kr_tls_trust_drop(&trust);
    trust = before;
    for (int i = 0; i < 20; i++) X509_free(others[i]);
    X509* certs[] = {decoy, nobody, damaged, loud, middle};
    for (int i = 0; i < 5; i++) X509_free(certs[i]);
    SSL_CTX* all_settings[] = {good, unknown, old, seventh, by_damaged, by_loud, by_middle, without, own};
    for (int i = 0; i < 9; i++) SSL_CTX_free(all_settings[i]);
    EVP_PKEY_free(key);
    EVP_PKEY_free(middle_key);
    kr_str_drop(&all);
}

/* What our own reader finds in this list is what AWS-LC finds in it. AWS-LC stops at a damaged certificate and ours
 * goes on, because that one harms nobody. With `strict`, ours also refuses the lines that AWS-LC refuses. Returns
 * whether ours has read it. */
static bool list_same(const char* text, size_t len, bool strict) {
    int fd = open("random.pem", O_WRONLY | O_CREAT | O_TRUNC, 0600);
    CHECK(fd >= 0 && write(fd, text, len) == (ssize_t)len && close(fd) == 0, "write");
    KrTlsRoots* r = kr_tls_roots_read("random.pem");
    if (r == NULL) return false;
    BIO* b = BIO_new_mem_buf(text, (int)len);
    size_t at = 0;
    for (;;) {
        X509* real = PEM_read_bio_X509(b, NULL, NULL, NULL);
        uint32_t err = ERR_peek_last_error();
        bool ends = real == NULL && ERR_GET_LIB(err) == ERR_LIB_PEM && ERR_GET_REASON(err) == PEM_R_NO_START_LINE;
        CHECK(!strict || real != NULL || ends || ERR_GET_LIB(err) != ERR_LIB_PEM, "AWS-LC doesn't take these lines");
        ERR_clear_error();
        if (real == NULL && !ends) break;
        X509* own = NULL;
        while (own == NULL && at < r->count) {
            const uint8_t* der = r->all[at].der;
            own = d2i_X509(NULL, &der, (long)r->all[at++].len);
            ERR_clear_error();
        }
        CHECK((real == NULL) == (own == NULL), "as many as AWS-LC");
        if (real == NULL || own == NULL) break;
        CHECK(X509_cmp(real, own) == 0, "the same certificate");
        X509_free(real);
        X509_free(own);
    }
    BIO_free(b);
    kr_tls_roots_drop(r);
    return true;
}

/* Somebody has switched one off, or has written something next to the lines that count. */
static void list_edits(void) {
    EVP_PKEY* key = new_key(false);
    X509* first = new_cert("First", NULL, 100, key, NULL, NULL);
    KrStr one = {NULL, 0, 0};
    KrStr two = {NULL, 0, 0};
    add_cert(&one, "CERTIFICATE", first);
    add_cert(&two, "CERTIFICATE", root);
    static const char* const before[] = {"", "#", "# ", "off ", " ", "\t", "\r", "-", "x\n", "\n\n", "# x\r\n"};
    static const char* const ends[] = {"\n", "\r\n", " \n", "x\n", " # off\n", "\r", "\n\n"};
    char* text = (char*)malloc(2 * (one.len + two.len) + 100);
    const char* list = (const char*)two.ptr;
    size_t first_line = strlen("-----BEGIN CERTIFICATE-----");
    size_t last_line = strlen("-----END CERTIFICATE-----");
    size_t middle = two.len - first_line - last_line - 2;
    size_t read = 0;
    for (size_t i = 0; i < 11 * 7 * 11 * 7; i++) {
        size_t a = i % 11, c = i / 11 % 7, d = i / 77 % 11, e = i / 847;
        /* Most of these change something in both lines. That is not needed twice. */
        if ((a > 0) + (c > 0) + (d > 0) + (e > 0) > 2) continue;
        int len = sprintf(text, "%.*s%s%.*s%s%.*s\n%s%.*s%s%.*s", (int)one.len, (const char*)one.ptr, before[a],
                          (int)first_line, list, ends[c], (int)middle - 1, list + first_line + 1, before[d],
                          (int)last_line, list + two.len - last_line - 1, ends[e], (int)one.len, (const char*)one.ptr);
        /* Ours goes on after an empty line between the letters. */
        read += list_same(text, (size_t)len, strcmp(before[d], "\n\n") != 0);
    }
    CHECK(read > 20, "it can read some of them");
    CHECK(list_same((const char*)two.ptr, two.len, true), "without a change");

    static const char odd[] = "#- \n\r\t=A";
    unsigned seed = 11;
    read = 0;
    for (int round = 0; round < 6000; round++) {
        size_t len = 0;
        const KrStr* parts[3] = {&one, &two, &one};
        for (int i = 0; i < 3; i++) memcpy(text + len, parts[i]->ptr, parts[i]->len), len += parts[i]->len;
        for (int k = rand_r(&seed) % 3; k >= 0; k--) {
            /* Next to one of the lines, or anywhere. */
            size_t near = rand_r(&seed) % 2 ? one.len : one.len + two.len;
            size_t at = rand_r(&seed) % 4 ? near - 30 + (size_t)rand_r(&seed) % 60 : (size_t)rand_r(&seed) % len;
            if (rand_r(&seed) % 3 == 0) {
                memmove(text + at, text + at + 1, --len - at);
            } else {
                memmove(text + at + 1, text + at, len++ - at);
                text[at] = odd[(size_t)rand_r(&seed) % (sizeof(odd) - 1)];
            }
        }
        read += list_same(text, len, false);
    }
    CHECK(read > 500, "it can read some of them");
    free(text);
    kr_str_drop(&one);
    kr_str_drop(&two);
    X509_free(first);
    EVP_PKEY_free(key);
}

/* Our own reader gives the same as AWS-LC, and nothing in a list makes it read or write somewhere else. */
static void list_reader(void) {
    static const char spaces[] = "\n\r \t";
    uint8_t table[256];
    memset(table, 0xff, sizeof(table));
    const char* digits = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for (int i = 0; i < 64; i++) table[(uint8_t)digits[i]] = (uint8_t)i;
    unsigned seed = 7;
    size_t right = 0;
    for (int round = 0; round < 60000; round++) {
        uint8_t data[96];
        uint8_t plain[200];
        size_t len = (size_t)rand_r(&seed) % (sizeof(data) + 1);
        for (size_t i = 0; i < len; i++) data[i] = (uint8_t)rand_r(&seed);
        size_t plain_len = EVP_EncodeBlock(plain, data, len);
        if (round % 3 == 2 && plain_len > 0) plain[(size_t)rand_r(&seed) % plain_len] = (uint8_t)rand_r(&seed);
        uint8_t* text = (uint8_t*)calloc(1, plain_len * 3 + 5);
        size_t text_len = 0;
        for (size_t i = 0; i < plain_len; i++) {
            text[text_len++] = plain[i];
            for (int k = 0; k < 2 && rand_r(&seed) % (round % 2 ? 7 : 1000) == 0; k++) {
                text[text_len++] = (uint8_t)spaces[plain[i] == '=' ? k : rand_r(&seed) % 4];
            }
        }
        size_t room = (text_len + 5) / 4 * 3 + 3;
        uint8_t* out = (uint8_t*)malloc(room);
        const uint8_t* from = text;
        uint8_t* end = kr_tls_base64(&from, out, table);
        if (round % 3 != 2) {
            CHECK(end != NULL && *from == 0, "all of it");
            CHECK((size_t)(end - out) == len && memcmp(out, data, len) == 0, "the same bytes");
        } else if (end != NULL && *from == 0) {
            uint8_t real[200];
            size_t real_len;
            if (EVP_DecodeBase64(real, &real_len, sizeof(real), plain, plain_len) == 1) {
                CHECK((size_t)(end - out) == real_len && memcmp(out, real, real_len) == 0, "as AWS-LC");
                right++;
            }
        }
        free(out);
        free(text);
    }
    CHECK(right > 1000, "some are right in spite of the change");

    uint8_t* whole = NULL;
    size_t whole_len = (size_t)i2d_X509(root, &whole);
    right = 0;
    for (int round = 0; round < 60000; round++) {
        size_t len = round % 4 == 0 ? (size_t)rand_r(&seed) % whole_len : whole_len;
        uint8_t* der = (uint8_t*)malloc(len + (len == 0));
        memcpy(der, whole, len);
        for (int k = round % 4; k > 0 && len > 0; k--) {
            der[(size_t)rand_r(&seed) % (round % 2 && len > 100 ? 100 : len)] = (uint8_t)rand_r(&seed);
        }
        KrTlsRoot r = {0};
        r.der = der;
        r.len = (uint32_t)len;
        bool found = kr_tls_root_name(&r);
        if (found) CHECK(r.name > der && r.name + r.name_len <= der + len, "inside of it");
        const uint8_t* at = der;
        X509* x = d2i_X509(NULL, &at, (long)len);
        const uint8_t* name;
        size_t name_len;
        /* AWS-LC also reads forms that no certificate should have. Then it reads the whole list itself. */
        if (found && x != NULL && at == der + len) {
            CHECK(X509_NAME_get0_der(X509_get_subject_name(x), &name, &name_len) == 1, "name");
            CHECK(name_len == r.name_len && memcmp(name, r.name, name_len) == 0, "the same name");
            right++;
        }
        ERR_clear_error();
        X509_free(x);
        free(der);
    }
    CHECK(right > 1000, "some are right in spite of the change");
    OPENSSL_free(whole);
}
#endif

/* ---- Our server ----
 *
 * The visitors use AWS-LC directly, on threads of their own. */

typedef struct Visitor {
    int fd;
    const char* host;   /* whom it wants, or NULL */
    const char* offers; /* for ALPN, or NULL */
    int version;        /* the newest that it knows, or 0 */
    X509* knows;        /* whom it trusts */
    size_t sends;
    bool leaves;        /* without a goodbye */
    /* What happened. */
    bool welcome;
    char owner[40];     /* of the certificate */
    char inside[40];    /* what the server has chosen from `offers` */
    int reason;
    bool goodbye;       /* the server has said that */
    pthread_t thread;
} Visitor;

static void* visit(void* arg) {
    Visitor* v = arg;
    sigset_t pipe_only;
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_only, NULL);
    SSL_CTX* c = SSL_CTX_new(TLS_client_method());
    CHECK(c != NULL && X509_STORE_add_cert(SSL_CTX_get_cert_store(c), v->knows) == 1, "visitor");
    SSL_CTX_set_verify(c, SSL_VERIFY_PEER, NULL);
    if (v->version != 0) {
        CHECK(SSL_CTX_set_min_proto_version(c, TLS1_VERSION) == 1, "version");
        CHECK(SSL_CTX_set_max_proto_version(c, (uint16_t)v->version) == 1, "version");
    }
    SSL* s = SSL_new(c);
    CHECK(s != NULL && SSL_set_fd(s, v->fd) == 1, "visitor");
    if (v->host != NULL) CHECK(SSL_set_tlsext_host_name(s, v->host) == 1, "host");
    if (v->offers != NULL) {
        CHECK(SSL_set_alpn_protos(s, (const uint8_t*)v->offers, strlen(v->offers)) == 0, "offers");
    }
    v->welcome = SSL_connect(s) == 1;
    v->reason = v->welcome ? 0 : (int)ERR_GET_REASON(ERR_peek_error());
    if (v->welcome) {
        X509_NAME* n = X509_get_subject_name(SSL_get0_peer_certificate(s));
        CHECK(X509_NAME_get_text_by_NID(n, NID_commonName, v->owner, sizeof(v->owner)) > 0, "owner");
        const uint8_t* name;
        unsigned len;
        SSL_get0_alpn_selected(s, &name, &len);
        snprintf(v->inside, sizeof(v->inside), "%.*s", (int)len, (const char*)name);
        static _Thread_local uint8_t out[16000];
        static _Thread_local uint8_t in[16000];
        for (size_t done = 0; done < v->sends && v->reason == 0;) {
            size_t part = v->sends - done < sizeof(out) ? v->sends - done : sizeof(out);
            RAND_bytes(out, part);
            if (SSL_write(s, out, (int)part) != (int)part) v->reason = -1;
            for (size_t k = 0; k < part && v->reason == 0;) {
                int n2 = SSL_read(s, in + k, (int)(part - k));
                if (n2 <= 0) v->reason = -2;
                else k += (size_t)n2;
            }
            if (v->reason == 0 && memcmp(in, out, part) != 0) v->reason = -3;
            done += part;
        }
        if (!v->leaves) {
            SSL_shutdown(s);
            uint8_t one;
            int n3 = SSL_read(s, &one, 1);
            v->goodbye = n3 == 0 && SSL_get_error(s, n3) == SSL_ERROR_ZERO_RETURN;
        }
    }
    ERR_clear_error();
    SSL_free(s);
    SSL_CTX_free(c);
    close(v->fd);
    return NULL;
}

/* Returns the end for our server. */
static int arrives(Visitor* v) {
    int fd;
    pair(&fd, &v->fd);
    if (v->knows == NULL) v->knows = root;
    CHECK(pthread_create(&v->thread, NULL, visit, v) == 0, "thread");
    return fd;
}

static void gone(Visitor* v) { CHECK(pthread_join(v->thread, NULL) == 0, "join"); }

/* Sends everything back until the visitor says goodbye. */
static int serve_echo(KrTls* t) {
    KrStr got = {NULL, 0, 0};
    int err;
    for (;;) {
        size_t n;
        got.len = 0;
        err = kr_tls_read(t, &got, 100000, 20000, &n);
        if (err != 0 || n == 0) break;
        err = kr_tls_write(t, view(&got), 20000);
        if (err != 0) break;
    }
    kr_str_drop(&got);
    return err;
}

/* One visitor from the start to the end. Returns what `kr_tls_accept` says. */
static int serve_one(KrTlsServer* s, Visitor* v) {
    KrTls* t;
    int fd = arrives(v);
    int err = kr_tls_accept(s, &fd, 20000, &t);
    CHECK(fd == -1 && (err == 0) == (t != NULL), "it is not ours any more");
    if (err == 0) IS(serve_echo(t), v->leaves ? KR_ERR_TLS_CUT : 0, "talk");
    kr_tls_finish(&t, 20000);
    gone(v);
    kr_tls_enter();
    CHECK(ERR_peek_error() == 0, "no error stays behind");
    kr_tls_leave();
    if (err == 0) {
        CHECK(v->welcome && v->reason == 0, "the visitor is happy too");
        CHECK(v->leaves || v->goodbye, "it knows that it was everything");
    }
    return err;
}

/* The text of a certificate and its key. */
typedef struct Pem {
    KrStr chain;
    KrStr key;
    X509* cert;
    EVP_PKEY* own;
} Pem;

static KrStr key_pem(EVP_PKEY* key, const char* password) {
    BIO* b = BIO_new(BIO_s_mem());
    const uint8_t* bytes;
    size_t len;
    const EVP_CIPHER* how = password != NULL ? EVP_aes_256_cbc() : NULL;
    int n = password != NULL ? (int)strlen(password) : 0;
    CHECK(PEM_write_bio_PKCS8PrivateKey(b, key, how, password, n, NULL, NULL) == 1, "key");
    CHECK(BIO_mem_contents(b, &bytes, &len) == 1, "key");
    KrStr out = {NULL, 0, 0};
    kr_text_add(&out, (KrStrView){bytes, len});
    BIO_free(b);
    return out;
}

static Pem make_by(const char* owner, const char* hosts, bool rsa, X509* by, EVP_PKEY* by_key) {
    Pem p;
    p.own = new_key(rsa);
    p.cert = new_cert(owner, hosts, 10, p.own, by, by_key);
    p.chain = pem_of(p.cert);
    p.key = key_pem(p.own, NULL);
    return p;
}

static Pem make(const char* owner, const char* hosts) { return make_by(owner, hosts, false, root, root_key); }
static KrTlsCert as_cert(const Pem* p) { return (KrTlsCert){view(&p->chain), view(&p->key)}; }

static void drop_pem(Pem* p) {
    kr_str_drop(&p->chain);
    kr_str_drop(&p->key);
    X509_free(p->cert);
    EVP_PKEY_free(p->own);
}

static void serve_talks(void) {
    /* The root has signed the one in the middle, and that one the server. */
    Pem middle = make("Middle", NULL);
    Pem p[2] = {make_by("ec", HOSTS, false, middle.cert, middle.own), make_by("rsa", HOSTS, true, root, root_key)};
    kr_text_add(&p[0].chain, view(&middle.chain));
    for (int kind = 0; kind < 2; kind++) {
        KrTlsCert cert = as_cert(&p[kind]);
        KrTlsServer* s;
        IS(kr_tls_server(&cert, 1, lit(""), &s), 0, "server");
        for (int version = TLS1_2_VERSION; version <= TLS1_3_VERSION; version++) {
            static const size_t sizes[] = {0, 1, 5000, 16000, 300000};
            for (size_t i = 0; i < 5; i++) {
                Visitor v = {.host = "kraken.test", .version = version, .sends = sizes[i]};
                IS(serve_one(s, &v), 0, "a visitor");
                CHECK(strcmp(v.owner, kind == 0 ? "ec" : "rsa") == 0, "the certificate");
            }
            Visitor cuts = {.host = "kraken.test", .version = version, .sends = 100, .leaves = true};
            IS(serve_one(s, &cuts), 0, "a visitor that leaves without a goodbye");
        }

        /* A connection that is closed already. */
        int a;
        int b;
        KrTls* t;
        pair(&a, &b);
        kr_net_close(&a);
        close(b);
        IS(kr_tls_accept(s, &a, 20000, &t), EBADF, "a closed connection");
        kr_tls_server_drop(&s);
        CHECK(s == NULL, "it is gone");
        kr_tls_server_drop(&s);
    }
    drop_pem(&p[0]);
    drop_pem(&p[1]);
    drop_pem(&middle);
}

static void serve_hosts(void) {
    /* The name of the owner is no host. */
    Pem p[4] = {make("first", "DNS:kraken.test"), make("stars", "DNS:*.kraken.test"),
                make("api", "DNS:api.kraken.test,DNS:kraken.example"), make("other.example", "IP:127.0.0.1")};
    KrTlsCert all[4] = {as_cert(&p[0]), as_cert(&p[1]), as_cert(&p[2]), as_cert(&p[3])};
    static const char* const wants[][2] = {
        {"kraken.test", "first"},    {"KRAKEN.Test", "first"},    {"a.kraken.test", "stars"},
        {"A.Kraken.TEST", "stars"},  {"api.kraken.test", "api"},  {"Api.KRAKEN.test", "api"},
        {"a.b.kraken.test", "first"}, {"kraken.example", "api"},  {"other.example", "first"},
        {NULL, "first"},             {"kraken.tes", "first"},     {"xkraken.test", "first"},
        {"first", "first"},          {"api", "first"},            {"*.kraken.test", "stars"},
        {".kraken.test", "first"},   {"test", "first"},           {"z.example", "first"},
    };
    KrTlsServer* s;
    IS(kr_tls_server(all, 4, lit("http/1.1"), &s), 0, "server");
    for (size_t i = 0; i < sizeof(wants) / sizeof(wants[0]); i++) {
        for (int version = TLS1_2_VERSION; version <= TLS1_3_VERSION; version++) {
            Visitor v = {.host = wants[i][0], .version = version, .sends = 10, .offers = "\x08http/1.1"};
            IS(serve_one(s, &v), 0, "a visitor");
            if (strcmp(v.owner, wants[i][1]) != 0) fprintf(stderr, "%s: %s\n", v.host, v.owner);
            CHECK(strcmp(v.owner, wants[i][1]) == 0, "the certificate for this host");
            CHECK(strcmp(v.inside, "http/1.1") == 0, "the same for all certificates");
        }
    }
    kr_tls_server_drop(&s);

    /* The first of two certificates for the same host, among many. */
    enum { LOTS = 60 };
    static Pem lots[LOTS];
    static KrTlsCert certs[LOTS];
    for (int i = 0; i < LOTS; i++) {
        char owner[20];
        char hosts[80];
        snprintf(owner, sizeof(owner), "n%d", i);
        snprintf(hosts, sizeof(hosts), "DNS:H%d.example,DNS:*.h%d.example,IP:::1,DNS:same.example", i, i);
        lots[i] = make(owner, hosts);
        certs[i] = as_cert(&lots[i]);
    }
    IS(kr_tls_server(certs, LOTS, lit(""), &s), 0, "server");
    CHECK(s->now->names_len == 3 * LOTS, "all hosts");
    for (int i = 0; i < LOTS; i++) {
        char host[40];
        snprintf(host, sizeof(host), i % 2 == 0 ? "h%d.example" : "www.h%d.example", i);
        Visitor v = {.host = host, .sends = 1};
        IS(serve_one(s, &v), 0, "a visitor");
        CHECK(v.owner[0] == 'n' && atoi(v.owner + 1) == i, "the right one");
    }
    Visitor v = {.host = "same.example", .sends = 1};
    IS(serve_one(s, &v), 0, "a visitor");
    CHECK(strcmp(v.owner, "n0") == 0, "the first one");
    kr_tls_server_drop(&s);
    for (int i = 0; i < LOTS; i++) drop_pem(&lots[i]);
    for (int i = 0; i < 4; i++) drop_pem(&p[i]);
}

/* Our own client, on a thread. */
typedef struct Dials {
    int fd;
    const char* alpn;
    KrTls* t;
    int err;
    pthread_t thread;
} Dials;

static void* dial(void* arg) {
    Dials* d = arg;
    d->err = kr_tls_client(&d->fd, lit("kraken.test"), lit(d->alpn), trust, 60000, &d->t);
    return NULL;
}

/* Returns the end for our server. */
static int dials(Dials* d, const char* alpn) {
    int fd;
    d->alpn = alpn;
    pair(&fd, &d->fd);
    CHECK(fcntl(d->fd, F_SETFL, O_NONBLOCK) == 0, "it does not wait itself");
    CHECK(kr_net_prepare(d->fd, AF_INET) == 0, "for our client");
    CHECK(pthread_create(&d->thread, NULL, dial, d) == 0, "thread");
    return fd;
}

static void serve_alpn(void) {
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    static const struct {
        const char* ours;
        const char* offers;
        const char* chosen; /* NULL if the visitor is refused */
    } all[] = {
        {"http/1.1", "\x02h2\x08http/1.1", "http/1.1"}, {"http/1.1", NULL, ""},
        {"http/1.1", "\x02h2", NULL},                   {"http/1.1", "\x08http/1.0", NULL},
        {"http/1.1", "\x09http/1.1x\x03h2c", NULL},     {"h2", "\x08http/1.1\x02h2", "h2"},
        {"", "\x02h2\x08http/1.1", ""},                 {"", NULL, ""},
    };
    for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++) {
        KrTlsServer* s;
        IS(kr_tls_server(&cert, 1, lit(all[i].ours), &s), 0, "server");
        Visitor v = {.host = "kraken.test", .offers = all[i].offers, .sends = 10};
        IS(serve_one(s, &v), all[i].chosen != NULL ? 0 : KR_ERR_TLS_PROTOCOL, "what is spoken inside");
        CHECK(strcmp(v.inside, all[i].chosen != NULL ? all[i].chosen : "") == 0, "the visitor knows it");
        if (all[i].chosen == NULL) CHECK(v.reason == SSL_R_TLSV1_ALERT_NO_APPLICATION_PROTOCOL, "why");

        /* The server knows it too. */
        KrTls* t;
        Visitor again = {.host = "kraken.test", .offers = all[i].offers};
        int fd = arrives(&again);
        int err = kr_tls_accept(s, &fd, 20000, &t);
        if (err == 0) {
            KrStr name = kr_tls_alpn(t);
            size_t len = strlen(all[i].chosen);
            CHECK(name.len == len && (len == 0 || memcmp(name.ptr, all[i].chosen, len) == 0), "the name");
            kr_str_drop(&name);
        }
        kr_tls_finish(&t, 20000);
        gone(&again);
        kr_tls_server_drop(&s);
    }
    /* Our own client. */
    KrTlsServer* s;
    IS(kr_tls_server(&cert, 1, lit("http/1.1"), &s), 0, "server");
    for (int i = 0; i < 2; i++) {
        Dials d;
        KrTls* t;
        int fd = dials(&d, i == 0 ? "h2" : "http/1.1");
        int want = i == 0 ? KR_ERR_TLS_PROTOCOL : 0;
        IS(kr_tls_accept(s, &fd, 20000, &t), want, "the server");
        CHECK(pthread_join(d.thread, NULL) == 0, "join");
        IS(d.err, want, "and the client");
        kr_tls_close(&t);
        kr_tls_close(&d.t);
    }
    kr_tls_server_drop(&s);

    char many[256];
    memset(many, 'a', sizeof(many));
    IS(kr_tls_server(&cert, 1, (KrStrView){(uint8_t*)many, 256}, &s), EINVAL, "too long");
    IS(kr_tls_server(&cert, 1, (KrStrView){(uint8_t*)many, 255}, &s), 0, "just right");
    kr_tls_server_drop(&s);
    drop_pem(&p);
}

/* Certificates and keys that a server may not start with. */
static void serve_certs(void) {
    Pem p = make("first", HOSTS);
    Pem other = make("other", HOSTS);
    Pem rsa = make_by("rsa", HOSTS, true, root, root_key);
    KrStrView chain = view(&p.chain);
    KrStrView key = view(&p.key);
    KrStr locked = key_pem(p.own, "secret");
    KrStr wrong_order = pem_of(root);
    kr_text_add(&wrong_order, chain);
    KrStr half = pem_of(p.cert);
    kr_text_add(&half, (KrStrView){other.chain.ptr, other.chain.len / 2});
    /* What `openssl ecparam` writes before the key, and the certificate in the same file. */
    KrStr together = {NULL, 0, 0};
    kr_text_add(&together, lit("-----BEGIN EC PARAMETERS-----\nBggqhkjOPQMBBw==\n-----END EC PARAMETERS-----\n"));
    kr_text_add(&together, key);
    kr_text_add(&together, chain);
    const struct {
        KrTlsCert cert;
        int want;
        const char* what;
    } all[] = {
        {{chain, key}, 0, "good"},
        {{view(&together), view(&together)}, 0, "both in one file"},
        {{lit(""), key}, KR_ERR_TLS_BAD_CERT, "no certificate"},
        {{lit("hello"), key}, KR_ERR_TLS_BAD_CERT, "no certificate"},
        {{key, key}, KR_ERR_TLS_BAD_CERT, "a key is no certificate"},
        {{(KrStrView){chain.ptr, chain.len - 40}, key}, KR_ERR_TLS_BAD_CERT, "half of one"},
        {{view(&half), key}, KR_ERR_TLS_BAD_CERT, "the second one is damaged"},
        {{chain, lit("")}, KR_ERR_TLS_BAD_KEY, "no key"},
        {{chain, lit("hello")}, KR_ERR_TLS_BAD_KEY, "no key"},
        {{chain, chain}, KR_ERR_TLS_BAD_KEY, "a certificate is no key"},
        {{chain, (KrStrView){key.ptr, key.len - 40}}, KR_ERR_TLS_BAD_KEY, "half of one"},
        {{chain, view(&locked)}, KR_ERR_TLS_BAD_KEY, "with a password"},
        {{chain, view(&other.key)}, KR_ERR_TLS_OTHER_KEY, "the key of another one"},
        {{chain, view(&rsa.key)}, KR_ERR_TLS_OTHER_KEY, "another kind of key"},
        {{view(&wrong_order), key}, KR_ERR_TLS_OTHER_KEY, "the wrong one is first"},
    };
    KrTlsServer* s;
    KrTlsServer* runs;
    IS(kr_tls_server(&all[0].cert, 1, lit(""), &runs), 0, "server");
    for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++) {
        IS(kr_tls_server(&all[i].cert, 1, lit(""), &s), all[i].want, all[i].what);
        CHECK((s != NULL) == (all[i].want == 0), "one of both");
        kr_tls_server_drop(&s);
        /* One that is not good spoils the others, wherever it is. */
        for (int at = 0; at < 2; at++) {
            KrTlsCert two[2] = {all[0].cert, all[0].cert};
            two[at] = all[i].cert;
            IS(kr_tls_server_change(runs, two, 2), all[i].want, all[i].what);
        }
        Visitor v = {.host = "kraken.test", .sends = 10};
        IS(serve_one(runs, &v), 0, "it still runs");
        CHECK(strcmp(v.owner, "first") == 0, "with the good one");
    }
    IS(kr_tls_server(NULL, 0, lit(""), &s), EINVAL, "none at all");
    IS(kr_tls_server_change(runs, NULL, 0), EINVAL, "none at all");

    /* Open connections keep the old one, even without the server. */
    KrTls* t[2];
    Visitor v[2] = {{.host = "kraken.test", .sends = 300000}, {.host = "kraken.test", .sends = 300000}};
    KrTlsCert next = as_cert(&other);
    for (int i = 0; i < 2; i++) {
        int fd = arrives(&v[i]);
        IS(kr_tls_accept(runs, &fd, 20000, &t[i]), 0, "a visitor");
        if (i == 0) IS(kr_tls_server_change(runs, &next, 1), 0, "a new one");
    }
    KrTlsServer* shared = kr_tls_server_share(runs);
    kr_tls_server_drop(&runs);
    kr_tls_server_drop(&shared);
    for (int i = 0; i < 2; i++) {
        IS(serve_echo(t[i]), 0, "it goes on");
        kr_tls_finish(&t[i], 20000);
        gone(&v[i]);
        CHECK(v[i].reason == 0 && v[i].goodbye, "the visitor is happy too");
        CHECK(strcmp(v[i].owner, i == 0 ? "first" : "other") == 0, "the old one, then the new one");
    }
    kr_str_drop(&locked);
    kr_str_drop(&wrong_order);
    kr_str_drop(&half);
    kr_str_drop(&together);
    drop_pem(&p);
    drop_pem(&other);
    drop_pem(&rsa);
}

/* Somebody who does not speak TLS, or breaks its rules, or does not like the server. */
static void serve_refuses(void) {
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    KrTlsServer* s;
    KrTls* t;
    int fd;
    int visitor;
    IS(kr_tls_server(&cert, 1, lit(""), &s), 0, "server");
    Visitor old = {.host = "kraken.test", .version = TLS1_1_VERSION};
    IS(serve_one(s, &old), KR_ERR_TLS_VERSION, "TLS 1.1");
    CHECK(old.reason == SSL_R_TLSV1_ALERT_PROTOCOL_VERSION, "it hears why");
    X509* stranger = new_cert("Stranger", NULL, 10, p.own, NULL, NULL);
    for (int version = TLS1_2_VERSION; version <= TLS1_3_VERSION; version++) {
        Visitor strict = {.host = "kraken.test", .version = version, .knows = stranger};
        int err = serve_one(s, &strict);
        /* It can close while we still send. */
        if (err != EPIPE && err != ECONNRESET) IS(err, KR_ERR_TLS_BROKEN, "it does not trust us");
        CHECK(strict.reason == SSL_R_CERTIFICATE_VERIFY_FAILED, "that was the reason");
    }
    X509_free(stranger);

    static const char* const texts[] = {"GET / HTTP/1.1\r\n\r\n", "CONNECT a:443 HTTP/1.1\r\n\r\n", "hello, hello"};
    for (int i = 0; i < 3; i++) {
        pair(&fd, &visitor);
        ssize_t len = (ssize_t)strlen(texts[i]);
        CHECK(write(visitor, texts[i], (size_t)len) == len, "text");
        IS(kr_tls_accept(s, &fd, 20000, &t), KR_ERR_TLS_NOT_TLS, texts[i]);
        close(visitor);
    }
    pair(&fd, &visitor);
    close(visitor);
    IS(kr_tls_accept(s, &fd, 20000, &t), KR_ERR_TLS_CUT, "it says nothing and leaves");
    for (int i = 0; i < 60; i++) {
        uint8_t noise[600];
        kr_tls_enter();
        RAND_bytes(noise, sizeof(noise));
        kr_tls_leave();
        /* Sometimes it starts like TLS. */
        static const uint8_t begins[] = {22, 3, 1, 2, 0, 1, 0, 1, 0xfc, 3, 3};
        memcpy(noise, begins, (size_t)i % 12);
        pair(&fd, &visitor);
        CHECK(write(visitor, noise, sizeof(noise)) == sizeof(noise), "noise");
        shutdown(visitor, SHUT_WR);
        CHECK(kr_tls_accept(s, &fd, 20000, &t) != 0 && t == NULL && fd == -1, "noise");
        close(visitor);
    }
    kr_tls_server_drop(&s);
    drop_pem(&p);
}

/* A visitor, our server, and one relay in each direction. The server hears at most `most`. */
static int arrives_with_relay(Visitor* v, Relay r[2], size_t step, size_t most, int ms) {
    int ours;
    int near;
    int visitor;
    int far;
    pair(&ours, &near);
    pair(&visitor, &far);
    plain(visitor);
    v->fd = visitor;
    v->knows = root;
    r[0] = (Relay){.from = near, .to = far, .step = step, .most = SIZE_MAX};
    r[1] = (Relay){.from = far, .to = near, .step = step, .most = most, .pause_ms = ms};
    for (int i = 0; i < 2; i++) CHECK(pthread_create(&r[i].thread, NULL, relay, &r[i]) == 0, "thread");
    CHECK(pthread_create(&v->thread, NULL, visit, v) == 0, "thread");
    return ours;
}

static void gone_with_relay(Visitor* v, Relay r[2]) {
    for (int i = 0; i < 2; i++) pthread_join(r[i].thread, NULL);
    gone(v);
    close(r[0].from);
    close(r[0].to);
}

static void serve_pieces(void) {
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    KrTlsServer* s;
    KrTls* t;
    Relay r[2];
    IS(kr_tls_server(&cert, 1, lit(""), &s), 0, "server");
    for (int version = TLS1_3_VERSION; version >= TLS1_2_VERSION; version--) {
        size_t all = 0;
        for (size_t step = 1; step < 4000; step = step * 5 + 1) {
            Visitor v = {.host = "kraken.test", .version = version, .sends = step < 10 ? 3000 : 60000};
            int fd = arrives_with_relay(&v, r, step, SIZE_MAX, 0);
            IS(kr_tls_accept(s, &fd, 60000, &t), 0, "in pieces");
            IS(serve_echo(t), 0, "talk");
            kr_tls_finish(&t, 20000);
            gone_with_relay(&v, r);
            CHECK(v.reason == 0 && v.goodbye, "the visitor is happy too");
            all = r[1].passed;
        }
        CHECK(all > 60000, "everything");

        /* Cut at every place. The server never takes a part for the whole. */
        Visitor whole = {.host = "kraken.test", .version = version, .sends = 100};
        int fd = arrives_with_relay(&whole, r, 4096, SIZE_MAX, 0);
        IS(kr_tls_accept(s, &fd, 20000, &t), 0, "a visitor");
        IS(serve_echo(t), 0, "talk");
        kr_tls_finish(&t, 20000);
        gone_with_relay(&whole, r);
        all = r[1].passed;
        for (size_t most = 0; most < all - 10; most += most > all - 60 ? 3 : 41) {
            Visitor v = {.host = "kraken.test", .version = version, .sends = 100};
            fd = arrives_with_relay(&v, r, 4096, most, 0);
            int err = kr_tls_accept(s, &fd, 20000, &t);
            if (err == 0) err = serve_echo(t);
            CHECK(err == KR_ERR_TLS_CUT || err == ECONNRESET || err == EPIPE, "it was cut");
            kr_tls_close(&t);
            gone_with_relay(&v, r);
        }

        /* One byte at a time does not get past the limit. */
        Visitor slow = {.host = "kraken.test", .version = version};
        fd = arrives_with_relay(&slow, r, 1, SIZE_MAX, 5);
        int64_t from = kr_time_timer_ns();
        IS(kr_tls_accept(s, &fd, 300, &t), ETIMEDOUT, "too slow");
        CHECK(ms_since(from) >= 299 && ms_since(from) < 15000, "after the limit");
        gone_with_relay(&slow, r);
    }
    kr_tls_server_drop(&s);
    drop_pem(&p);
}

/* `kr_net_stop` ends handshakes, but not connections. */
static KrTlsServer* stop_server;
static atomic_int stop_waits;
static atomic_int stop_done;

static void stop_silent(void* args) {
    int fd;
    KrTls* t;
    memcpy(&fd, args, sizeof(fd));
    atomic_fetch_add(&stop_waits, 1);
    IS(kr_tls_accept(stop_server, &fd, 60000, &t), KR_ERR_STOPPED, "the handshake ends");
    atomic_fetch_add(&stop_done, 1);
}

static void* stop_silent_thread(void* args) {
    stop_silent(args);
    return NULL;
}

static void stop_open(void* args) {
    KrTls* t;
    memcpy(&t, args, sizeof(t));
    atomic_fetch_add(&stop_waits, 1);
    KrStr got = {NULL, 0, 0};
    size_t n;
    IS(kr_tls_read(t, &got, 100, 60000, &n), 0, "it goes on");
    CHECK(n == 5 && memcmp(got.ptr, "hello", 5) == 0, "what came after the stop");
    IS(kr_tls_write(t, view(&got), 20000), 0, "the answer");
    kr_str_drop(&got);
    IS(serve_echo(t), 0, "the goodbye");
    kr_tls_finish(&t, 20000);
    atomic_fetch_add(&stop_done, 1);
}

static void serve_stops(void) {
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    IS(kr_tls_server(&cert, 1, lit(""), &stop_server), 0, "server");
    int visitors[21];
    int fds[21];
    for (int i = 0; i < 21; i++) {
        pair(&fds[i], &visitors[i]);
        /* Some have sent the start of a message. */
        if (i % 2 == 0) CHECK(write(visitors[i], "\x16\x03\x01\x02", 4) == 4, "a start");
        if (i > 0) kr_spawn(stop_silent, &fds[i], sizeof(fds[i]));
    }
    pthread_t alone;
    CHECK(pthread_create(&alone, NULL, stop_silent_thread, &fds[0]) == 0, "thread");
    KrTls* t;
    int fd;
    int late;
    int late_visitor;
    pair(&late, &late_visitor);
    Dials client;
    fd = dials(&client, "");
    IS(kr_tls_accept(stop_server, &fd, 60000, &t), 0, "a connection");
    CHECK(pthread_join(client.thread, NULL) == 0, "join");
    IS(client.err, 0, "connect");
    kr_spawn(stop_open, &t, sizeof(t));
    Dials eager;
    int eager_fd = dials(&eager, "");
    while (atomic_load(&stop_waits) < 22) kr_time_sleep_ms(1);
    kr_time_sleep_ms(30);
    IS(kr_net_stop(), 0, "stop");
    int64_t from = kr_time_timer_ns();
    CHECK(pthread_join(alone, NULL) == 0, "join");
    while (atomic_load(&stop_done) < 21) {
        CHECK(ms_since(from) < 15000, "at once, not after the limit");
        kr_time_sleep_ms(1);
    }
    IS(kr_tls_write(client.t, lit("hello"), 20000), 0, "after the stop");
    KrStr got = {NULL, 0, 0};
    size_t n;
    IS(kr_tls_read(client.t, &got, 100, 20000, &n), 0, "the answer");
    CHECK(n == 5, "all of it");
    kr_tls_finish(&client.t, 20000);
    CHECK(kr_tasks_wait(60000) && atomic_load(&stop_done) == 22, "all of them");
    kr_str_drop(&got);
    /* A new one does not even start to wait. */
    IS(kr_tls_accept(stop_server, &late, 60000, &t), KR_ERR_STOPPED, "too late");
    close(late_visitor);
    /* This one has already sent its first message, but it gets no answer. */
    struct pollfd first = {eager_fd, POLLIN, 0};
    CHECK(poll(&first, 1, 20000) == 1, "the first message");
    IS(kr_tls_accept(stop_server, &eager_fd, 60000, &t), KR_ERR_STOPPED, "too late as well");
    CHECK(eager_fd == -1 && pthread_join(eager.thread, NULL) == 0, "join");
    CHECK(eager.err == KR_ERR_TLS_CUT || eager.err == ECONNRESET, "not even the start of an answer");
    for (int i = 0; i < 21; i++) close(visitors[i]);
    kr_tls_server_drop(&stop_server);
    drop_pem(&p);
}

/* Many visitors at once, while the certificates change all the time. */
static KrTlsServer* many_server;
static Pem many_pems[2];
static atomic_bool many_over;

static void many_serve(void* args) {
    int fd;
    KrTls* t;
    memcpy(&fd, args, sizeof(fd));
    IS(kr_tls_accept(many_server, &fd, 60000, &t), 0, "a visitor");
    IS(serve_echo(t), 0, "talk");
    kr_tls_finish(&t, 20000);
    atomic_fetch_add(&many_done, 1);
}

static void many_change(void* args) {
    int first;
    memcpy(&first, args, sizeof(first));
    while (!atomic_load(&many_over)) {
        KrTlsCert all[2] = {as_cert(&many_pems[first]), as_cert(&many_pems[1 - first])};
        IS(kr_tls_server_change(many_server, all, 2), 0, "other ones");
        kr_task_sleep_ms(1);
    }
}

static void serve_many(void) {
    static Visitor all[MANY];
    many_pems[0] = make("zero", HOSTS);
    many_pems[1] = make("one", HOSTS);
    KrTlsCert cert = as_cert(&many_pems[0]);
    IS(kr_tls_server(&cert, 1, lit("http/1.1"), &many_server), 0, "server");
    for (int i = 0; i < 2; i++) kr_spawn(many_change, &i, sizeof(i));
    for (int i = 0; i < MANY; i++) {
        all[i] = (Visitor){.host = "kraken.test", .sends = (size_t)i * 1000, .offers = "\x08http/1.1"};
        int fd = arrives(&all[i]);
        kr_spawn(many_serve, &fd, sizeof(fd));
    }
    int64_t from = kr_time_timer_ns();
    while (atomic_load(&many_done) < MANY) {
        CHECK(ms_since(from) < 120000, "all of them");
        kr_time_sleep_ms(1);
    }
    atomic_store(&many_over, true);
    CHECK(kr_tasks_wait(20000), "nobody is left");
    for (int i = 0; i < MANY; i++) {
        gone(&all[i]);
        CHECK(all[i].reason == 0 && all[i].goodbye && strcmp(all[i].inside, "http/1.1") == 0, "a happy visitor");
    }
    kr_tls_server_drop(&many_server);
    drop_pem(&many_pems[0]);
    drop_pem(&many_pems[1]);
}

/* ---- Quiet visitors ---- */

static KrTlsServer* meets_server;
static Pem meets_pem;

/* Our client and our server, connected. */
static void meet(KrTls** ours, KrTls** theirs) {
    Dials d;
    int fd = dials(&d, "");
    IS(kr_tls_accept(meets_server, &fd, 20000, ours), 0, "the server");
    CHECK(pthread_join(d.thread, NULL) == 0, "join");
    IS(d.err, 0, "the client");
    *theirs = d.t;
}

static void meet_start(void) {
    meets_pem = make("first", HOSTS);
    KrTlsCert cert = as_cert(&meets_pem);
    IS(kr_tls_server(&cert, 1, lit(""), &meets_server), 0, "server");
}

static void meet_end(void) {
    kr_tls_server_drop(&meets_server);
    drop_pem(&meets_pem);
}

/* A visitor whose bytes the test sends itself. So it can stop in the middle of a message. */
typedef struct Hand {
    SSL_CTX* settings;
    SSL* ssl;
    int fd;
    pthread_t thread;
} Hand;

static void* hand_connects(void* arg) {
    Hand* h = arg;
    CHECK(SSL_connect(h->ssl) == 1, "it connects");
    return NULL;
}

/* Returns the end of our server, which is `fd`. The other one is in `h`. */
static KrTls* hand_start_with(Hand* h, int version, int fd) {
    KrTls* t;
    h->settings = SSL_CTX_new(TLS_client_method());
    CHECK(SSL_CTX_set_max_proto_version(h->settings, (uint16_t)version) == 1, "version");
    h->ssl = SSL_new(h->settings);
    CHECK(h->ssl != NULL && SSL_set_fd(h->ssl, h->fd) == 1, "visitor");
    CHECK(pthread_create(&h->thread, NULL, hand_connects, h) == 0, "thread");
    IS(kr_tls_accept(meets_server, &fd, 20000, &t), 0, "a visitor");
    CHECK(pthread_join(h->thread, NULL) == 0, "join");
    /* From now on it does not send anything itself. */
    SSL_set0_wbio(h->ssl, BIO_new(BIO_s_mem()));
    return t;
}

static KrTls* hand_start(Hand* h, int version) {
    int fd;
    pair(&fd, &h->fd);
    return hand_start_with(h, version, fd);
}

/* For a test that needs a connection without any more room, see `gap_closes`. */
static KrTls* hand_start_local(Hand* h) {
    int fd;
    CHECK(gap_ends(&fd, &h->fd) && kr_net_prepare(fd, AF_UNIX) == 0, "a connection inside of this computer");
    /* The visitor waits in its system calls, as over TCP. */
    CHECK(fcntl(h->fd, F_SETFL, fcntl(h->fd, F_GETFL) & ~O_NONBLOCK) == 0, "the visitor waits");
    return hand_start_with(h, TLS1_3_VERSION, fd);
}

/* The message that AWS-LC would send. */
static KrStr hand_message(Hand* h, KrStrView data) {
    const uint8_t* bytes;
    size_t len;
    KrStr out = {NULL, 0, 0};
    if (data.len > 0) CHECK(SSL_write(h->ssl, data.ptr, (int)data.len) == (int)data.len, "write");
    BIO* b = SSL_get_wbio(h->ssl);
    CHECK(BIO_mem_contents(b, &bytes, &len) == 1, "the message");
    kr_text_add(&out, (KrStrView){bytes, len});
    BIO_reset(b);
    return out;
}

static void hand_sends(Hand* h, const uint8_t* bytes, size_t len) {
    CHECK(write(h->fd, bytes, len) == (ssize_t)len, "send");
}

static void hand_end(Hand* h) {
    ERR_clear_error();
    SSL_free(h->ssl);
    SSL_CTX_free(h->settings);
    if (h->fd >= 0) close(h->fd);
}

/* What the new task gets. */
typedef struct Wakes {
    int why;
    KrTls* t;
    char more[40]; /* to see that everything arrives */
} Wakes;

static struct {
    atomic_int count;
    int why;
    int err;
    size_t n;
    KrStr got;
    int64_t since;
} woken;

static void wakes(void* args) {
    Wakes w;
    memcpy(&w, args, sizeof(w));
    CHECK((uintptr_t)args % 16 == 0 && strcmp(w.more, "all the arguments") == 0, "the arguments");
    woken.why = w.why;
    woken.got.len = 0;
    woken.n = 0;
    /* If there is something, it does not have to wait for it. */
    woken.err = w.why == 0 ? kr_tls_read(w.t, &woken.got, 1000, 0, &woken.n) : 0;
    atomic_fetch_add(&woken.count, 1);
}

static void parks(KrTls* t, int64_t ms) {
    Wakes w = {.why = 77, .t = t, .more = "all the arguments"};
    atomic_store(&woken.count, 0);
    woken.since = kr_time_timer_ns();
    IS(kr_tls_park(t, ms, wakes, &w, sizeof(w)), 0, "park");
}

static void woke(int why, int err, const char* got, const char* what) {
    while (atomic_load(&woken.count) == 0) {
        CHECK(ms_since(woken.since) < 20000, what);
        kr_time_sleep_ms(1);
    }
    IS(woken.why, why, what);
    IS(woken.err, err, what);
    CHECK(woken.n == strlen(got) && (woken.n == 0 || memcmp(woken.got.ptr, got, woken.n) == 0), what);
}

static int64_t work_ms(void) {
    struct timespec t;
    CHECK(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t) == 0, "the time");
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

typedef struct Drips {
    Hand* h;
    KrStr bytes;
} Drips;

/* Sends one byte every 10 ms. */
static void* drips(void* arg) {
    Drips* d = arg;
    for (size_t i = 0; i < d->bytes.len; i++) {
        kr_time_sleep_ms(10);
        hand_sends(d->h, d->bytes.ptr + i, 1);
    }
    return NULL;
}

/* Waiting on a thread that is no task, such as the one of `main`. There, nothing tells events.h that bytes have
 * arrived. */
static void wait_outside(int version) {
    Hand h;
    KrStr got = {NULL, 0, 0};
    size_t n;
    KrTls* t = hand_start(&h, version);
    IS(kr_tls_wait_to_read(t, 0), ETIMEDOUT, "nothing, without waiting");
    IS(kr_tls_wait_to_read(t, 20), ETIMEDOUT, "nothing");

    KrStr one = hand_message(&h, lit("five"));
    hand_sends(&h, one.ptr, one.len / 2);
    int64_t from = kr_time_timer_ns();
    int64_t work = work_ms();
    IS(kr_tls_wait_to_read(t, 300), ETIMEDOUT, "half a message");
    CHECK(ms_since(from) >= 299 && ms_since(from) < 10000, "at the limit");
    CHECK(work_ms() - work < 150, "it doesn't ask all the time");
    IS(kr_tls_wait_to_read(t, 0), ETIMEDOUT, "half a message, without waiting");
    hand_sends(&h, one.ptr + one.len / 2, one.len - one.len / 2);
    IS(kr_tls_wait_to_read(t, 20000), 0, "all of it");
    IS(kr_tls_read(t, &got, 2, 0, &n), 0, "read");
    IS(kr_tls_wait_to_read(t, 0), 0, "the rest is decrypted already");
    IS(kr_tls_read(t, &got, 100, 0, &n), 0, "read the rest");
    CHECK(got.len == 4 && memcmp(got.ptr, "five", 4) == 0, "five");

    /* It arrives while somebody waits, and in many parts. */
    Drips d = {&h, hand_message(&h, lit("later"))};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, drips, &d) == 0, "thread");
    IS(kr_tls_wait_to_read(t, 50), ETIMEDOUT, "a little at a time doesn't move the limit");
    IS(kr_tls_wait_to_read(t, 20000), 0, "the last part");
    CHECK(pthread_join(thread, NULL) == 0, "join");
    got.len = 0;
    IS(kr_tls_read(t, &got, 100, 0, &n), 0, "read");
    CHECK(got.len == 5 && memcmp(got.ptr, "later", 5) == 0, "later");

    close(h.fd);
    h.fd = -1;
    IS(kr_tls_wait_to_read(t, 20000), 0, "a cut is something to read too");
    CHECK(kr_tls_read(t, &got, 10, 0, &n) != 0, "and reading says so");
    kr_str_drop(&d.bytes);
    kr_str_drop(&one);
    kr_str_drop(&got);
    kr_tls_close(&t);
    hand_end(&h);
}

static void waits_outside(void) {
    meet_start();
    wait_outside(TLS1_2_VERSION);
    wait_outside(TLS1_3_VERSION);
    meet_end();
}

static void sleeps(const char* what) {
    kr_time_sleep_ms(20);
    CHECK(atomic_load(&woken.count) == 0, what);
}

/* For `late_reports`: bytes that arrive while somebody waits. */
static struct {
    int fd;
    int to; /* where they arrive */
    KrStr bytes;
    int64_t limit;
    _Atomic int64_t came; /* when, or 0 */
} later;

static void sends_later(void* args) {
    (void)args;
    kr_task_sleep_ms(20);
    CHECK(write(later.fd, later.bytes.ptr, later.bytes.len) == (ssize_t)later.bytes.len, "send");
    atomic_store(&later.came, is_there_by(later.to, later.limit));
}

/* The system reports what arrives later than the limit: here it never does. What was there in time counts all the same. */
static void late_reports_in_task(void* args) {
    (void)args;
    Hand h;
    size_t n;
    KrTls* t = hand_start(&h, TLS1_3_VERSION);
    /* It has to have been asked for reports before. On a busy computer, a short wait can end without that. */
    for (bool asked = false; !asked;) {
        IS(kr_tls_wait_to_read(t, 1), ETIMEDOUT, "nothing yet");
        KrPollFile* f = kr_poll_known(t->fd);
        if (f == NULL) continue;
        kr_sys_lock(&f->lock);
        asked = (f->asked & KR_POLL_IN) != 0;
        kr_sys_unlock(&f->lock);
    }
#if defined(__linux__)
    struct epoll_event e = {0, {0}};
    CHECK(epoll_ctl(atomic_load(&kr_poll_all.fd), EPOLL_CTL_DEL, t->fd, &e) == 0, "no reports");
#else
    struct kevent e;
    EV_SET(&e, t->fd, EVFILT_READ, EV_DELETE, 0, 0, NULL);
    CHECK(kr_poll_tell(atomic_load(&kr_poll_all.fd), &e, 1) == 0, "no reports");
#endif
    for (int how = 0; how < 3;) {
        later.fd = h.fd;
        later.to = t->fd;
        later.bytes = hand_message(&h, lit("late"));
        atomic_store(&later.came, 0);
        later.limit = kr_time_timer_ns() + 100000000;
        kr_poll_event(t->fd, KR_POLL_IN, 5, NULL); /* so that it looks before it waits */
        kr_spawn(sends_later, NULL, 0);
        woken.got.len = 0;
        int err;
        if (how == 0) {
            err = kr_tls_wait_to_read(t, 100);
        } else if (how == 1) {
            err = kr_tls_read(t, &woken.got, 100, 100, &n);
        } else {
            parks(t, 100);
            while (atomic_load(&woken.count) == 0) kr_task_sleep_ms(1);
            err = woken.why != 0 ? woken.why : woken.err;
        }
        while (atomic_load(&later.came) == 0) kr_task_sleep_ms(1);
        /* On a busy computer it can really come too late. Then this tries again. */
        CHECK(err == 0 || (err == ETIMEDOUT && atomic_load(&later.came) > later.limit), "it was in time");
        if (err != 0 || how == 0) {
            woken.got.len = 0;
            IS(kr_tls_wait_to_read(t, 100), 0, "it is there");
            IS(kr_tls_read(t, &woken.got, 100, 100, &n), 0, "read");
        }
        CHECK(kr_strview_eq(view(&woken.got), lit("late")), "all of it");
        kr_str_drop(&later.bytes);
        if (err == 0) how++;
    }

    /* A long message is more than the runtime reads at once, and events.h knows of nothing. */
    static uint8_t much[KR_NET_PART];
    KrStr all = hand_message(&h, (KrStrView){much, sizeof(much)});
    CHECK(all.len > KR_NET_PART, "in two steps");
    for (int how = 0; how < 3; how++) {
        KrStr long_one = how == 0 ? all : hand_message(&h, (KrStrView){much, sizeof(much)});
        IS(kr_tls_read(t, &woken.got, 100, 0, &n), ETIMEDOUT, "nothing yet");
        hand_sends(&h, long_one.ptr, long_one.len);
        for (int there = 0; there < (int)long_one.len;) {
            CHECK(ioctl(t->fd, FIONREAD, &there) == 0, "how much is there");
            kr_task_sleep_ms(1);
        }
        woken.got.len = 0;
        if (how == 0) IS(kr_tls_wait_to_read(t, 0), 0, "a long message is there");
        IS(kr_tls_read(t, &woken.got, sizeof(much), how == 2 ? 10 : 0, &n), 0, "read a long message");
        CHECK(n == sizeof(much), "the whole message");
        kr_str_drop(&long_one);
    }
    kr_tls_close(&t);
    hand_end(&h);
}

/* Room that came before the limit counts, for one part and for everything, and also for a text that goes out in several
 * steps. */
static void gap_in_task(void* args) {
    (void)args;
    static const uint8_t data[1 << 20];
    static const size_t lens[] = {1000, 100000, sizeof(data)};
    for (int how = 0; how < 9;) {
        Hand h;
        gap.reads = how < 6;
        KrTls* t = gap.reads ? hand_start(&h, TLS1_3_VERSION) : hand_start_local(&h);
        /* There has to be room for everything. */
        int most = 4 * (int)sizeof(data);
        CHECK(setsockopt(t->fd, SOL_SOCKET, SO_SNDBUF, &most, sizeof(most)) == 0, "room");
        gap_closes(t->fd);
        size_t len = lens[how % 3];
        if (len > gap.full / 2) len = gap.full / 2;
        gap.from = h.fd;
        size_t part = how / 3 == 1 ? 65536 : SIZE_MAX;
        gap_starts(t->fd, 100);
        int err = kr_tls_write_parts(t, (KrStrView){data, len}, (KrStrView){NULL, 0}, part, 100);
        bool again;
        if (!gap_ended(err, &again)) {
            fprintf(stderr, "%zu bytes, %zu kept, limit for %s\n", len, gap.full, part == SIZE_MAX ? "everything" : "a part");
            IS(err, gap.reads ? 0 : ETIMEDOUT, "there was room in time");
        }
        if (!again) how++;
        kr_tls_close(&t);
        hand_end(&h);
    }
}

/* With a limit of 0, everything asks the system only once, also when a program closes a connection. */
static void now_in_task(void* args) {
    (void)args;
    size_t n;
    KrStr got = {NULL, 0, 0};
    for (int full = 0; full < 2; full++) {
        Hand h;
        KrTls* t = hand_start(&h, TLS1_3_VERSION);
        for (int again = 0; again < 3; again++) {
            now_starts();
            IS(kr_tls_read(t, &got, 100, 0, &n), ETIMEDOUT, "nothing to read");
            now_ends("read", 1);
            now_starts();
            IS(kr_tls_wait_to_read(t, 0), ETIMEDOUT, "nothing to read");
            now_ends("wait", 1);
            if (again == 0) IS(kr_tls_wait_to_read(t, 1), ETIMEDOUT, "nothing yet");
            if (again == 1) kr_poll_event(t->fd, KR_POLL_IN, 5, NULL); /* as if something had come */
        }
        if (full == 1) {
            kr_tls_close(&t);
            hand_end(&h);
            t = hand_start_local(&h);
            gap_closes(t->fd);
            now_starts();
            IS(kr_tls_write(t, lit("no room"), 0), ETIMEDOUT, "no room");
            now_ends("write", 1);
            kr_tls_close(&t);
            hand_end(&h);
            t = hand_start_local(&h);
            gap_closes(t->fd);
        }
        now_starts();
        kr_tls_finish(&t, 0);
        now_ends("close", 2); /* the goodbye, and what was still there */
        hand_end(&h);
    }
}

static void asks_now(void) {
    meet_start();
    kr_spawn(now_in_task, NULL, 0);
    CHECK(kr_tasks_wait(60000), "it ends");
    meet_end();
}

static void late_reports(void) {
    kr_text_reserve(&woken.got, 1000);
    meet_start();
    kr_spawn(late_reports_in_task, NULL, 0);
    CHECK(kr_tasks_wait(60000), "it ends");
    kr_spawn(gap_in_task, NULL, 0);
    CHECK(kr_tasks_wait(60000), "it ends");
    meet_end();
    kr_str_drop(&woken.got);
}

static void park_starts(void) {
    kr_text_reserve(&woken.got, 1000);
    meet_start();
    for (int version = TLS1_2_VERSION; version <= TLS1_3_VERSION; version++) {
        Hand h;
        KrStr got = {NULL, 0, 0};
        size_t n;
        KrTls* t = hand_start(&h, version);

        parks(t, 50);
        woke(ETIMEDOUT, 0, "", "nothing arrives");
        CHECK(ms_since(woken.since) >= 49, "not before the limit");

        parks(t, 20000);
        sleeps("nothing has arrived");
        KrStr one = hand_message(&h, lit("one"));
        hand_sends(&h, one.ptr, one.len);
        woke(0, 0, "one", "a message");

        /* AWS-LC already has the rest, and the system does not know about it. */
        KrStr two = hand_message(&h, lit("two, and more"));
        hand_sends(&h, two.ptr, two.len);
        IS(kr_tls_read(t, &got, 3, 20000, &n), 0, "read");
        CHECK(n == 3, "a part");
        kr_time_sleep_ms(20); /* so that events.h has heard of it, and nothing new comes */
        parks(t, 20000);
        woke(0, 0, ", and more", "the rest");

        /* Two messages at once. The second one is in `ahead`. */
        KrStr three = hand_message(&h, lit("three"));
        KrStr four = hand_message(&h, lit("four"));
        kr_text_add(&three, view(&four));
        hand_sends(&h, three.ptr, three.len);
        IS(kr_tls_read(t, &got, 1000, 20000, &n), 0, "read");
        CHECK(n == 5, "the first one");
        kr_time_sleep_ms(20);
        parks(t, 20000);
        woke(0, 0, "four", "the second one");

        /* A message in two parts, and one byte at a time. */
        for (int steps = 0; steps < 2; steps++) {
            KrStr five = hand_message(&h, lit("five"));
            parks(t, 20000);
            size_t sent = steps == 0 ? five.len / 2 : 0;
            hand_sends(&h, five.ptr, sent);
            sleeps("half a message is not enough");
            for (; steps == 1 && sent < five.len - 1; sent++) {
                hand_sends(&h, five.ptr + sent, 1);
                kr_time_sleep_ms(1);
            }
            sleeps("still not everything");
            hand_sends(&h, five.ptr + sent, five.len - sent);
            woke(0, 0, "five", "now it is complete");
            kr_str_drop(&five);
        }

        /* The limit stays the same, even if a little arrives all the time. */
        static const uint8_t many_bytes[10000]; /* enough for a busy computer */
        KrStr slow = hand_message(&h, (KrStrView){many_bytes, sizeof(many_bytes)});
        parks(t, 200);
        size_t sent = 0;
        while (atomic_load(&woken.count) == 0) {
            CHECK(sent < slow.len - 1, "it has to end before the message does");
            hand_sends(&h, slow.ptr + sent++, 1);
            kr_time_sleep_ms(5);
        }
        woke(ETIMEDOUT, 0, "", "too slow");
        CHECK(ms_since(woken.since) >= 199, "not before the limit");
        hand_sends(&h, slow.ptr + sent, slow.len - sent);
        got.len = 0;
        IS(kr_tls_read(t, &got, 16000, 20000, &n), 0, "the connection is still good");
        CHECK(n == sizeof(many_bytes), "all of it");

        /* If the limit is over, it does not wait again. */
        KrTlsNote* note = kr_xmalloc(sizeof(KrTlsNote) + sizeof(Wakes));
        Wakes w = {.t = t, .more = "all the arguments"};
        *note = (KrTlsNote){.what = KR_POLL_IN, .t = kr_tls_share(t), .limit = kr_time_limit(0), .run = wakes,
                             .size = sizeof(w)};
        memcpy(note->args, &w, sizeof(w));
        atomic_store(&woken.count, 0);
        kr_tls_wakes(note);
        CHECK(atomic_load(&woken.count) == 1, "at once");
        woke(ETIMEDOUT, 0, "", "the limit is over");
        kr_free(note, sizeof(KrTlsNote) + sizeof(Wakes));

        /* A message of TLS itself is not for the program. */
        if (version == TLS1_3_VERSION) {
            CHECK(SSL_key_update(h.ssl, SSL_KEY_UPDATE_REQUESTED) == 1, "new keys");
            KrStr both = hand_message(&h, lit("after it"));
            size_t first = 5 + ((size_t)both.ptr[3] << 8 | both.ptr[4]);
            CHECK(first < both.len, "two messages");
            parks(t, 20000);
            hand_sends(&h, both.ptr, first);
            sleeps("that was for TLS");
            hand_sends(&h, both.ptr + first, both.len - first);
            woke(0, 0, "after it", "with the new keys");
            kr_str_drop(&both);
        }

        /* The end. */
        CHECK(SSL_shutdown(h.ssl) == 0, "goodbye");
        KrStr bye = hand_message(&h, lit(""));
        parks(t, 20000);
        hand_sends(&h, bye.ptr, bye.len);
        woke(0, 0, "", "goodbye");
        parks(t, 20000);
        woke(0, 0, "", "still the end");
        IS(kr_tls_write(t, lit("bye"), 20000), 0, "it can still get an answer");
        char last[10];
        CHECK(SSL_read(h.ssl, last, 10) == 3, "the answer");
        hand_end(&h);
        kr_tls_finish(&t, 20000);

        /* The end without a goodbye, and something that is wrong. */
        for (int wrong = 0; wrong < 2; wrong++) {
            t = hand_start(&h, version);
            parks(t, 20000);
            if (wrong == 0) {
                close(h.fd);
                h.fd = -1;
            } else {
                hand_sends(&h, (const uint8_t*)"\x17\x03\x03\x00\x14" "01234567890123456789", 25);
            }
            woke(0, wrong == 0 ? KR_ERR_TLS_CUT : KR_ERR_TLS_BROKEN, "", "an error");
            parks(t, 20000);
            woke(0, wrong == 0 ? KR_ERR_TLS_CUT : KR_ERR_TLS_BROKEN, "", "the same error again");
            hand_end(&h);
            kr_tls_finish(&t, 100);
        }
        kr_str_drop(&one);
        kr_str_drop(&two);
        kr_str_drop(&three);
        kr_str_drop(&four);
        kr_str_drop(&slow);
        kr_str_drop(&bye);
        kr_str_drop(&got);
    }

    /* Another owner closes it. */
    KrTls* ours;
    KrTls* theirs;
    for (int before = 0; before < 2; before++) {
        meet(&ours, &theirs);
        KrTls* other = kr_tls_share(ours);
        if (before == 1) kr_tls_close(&other);
        parks(ours, 20000);
        if (before == 0) {
            sleeps("nothing has happened");
            kr_tls_close(&other);
        }
        woke(EBADF, 0, "", "closed");
        IS(kr_tls_write(ours, lit("x"), 1000), EBADF, "of no more use");
        kr_tls_finish(&ours, 1000);
        kr_tls_close(&theirs);
    }
    /* The only owner does. That is wrong, but nothing may break. */
    for (int ends = 0; ends < 2; ends++) {
        meet(&ours, &theirs);
        parks(ours, 20000);
        if (ends == 0) kr_tls_close(&ours);
        else kr_tls_finish(&ours, 20000);
        if (ends == 1) IS(kr_tls_write(theirs, lit("late"), 20000), 0, "write");
        woke(EBADF, 0, "", "closed");
        kr_tls_close(&theirs);
    }
    /* If it does not work, nothing starts, and the caller is still the owner. */
    meet(&ours, &theirs);
    int fd = ours->fd;
    ours->fd = -1;
    Wakes none = {.t = ours};
    atomic_store(&woken.count, 0);
    IS(kr_tls_park(ours, 20000, wakes, &none, sizeof(none)), EBADF, "no connection");
    ours->fd = fd;
    CHECK(atomic_load(&ours->users) == 1 && atomic_load(&woken.count) == 0, "nothing has started");
    kr_tls_close(&ours);
    kr_tls_close(&theirs);
    CHECK(kr_tasks_wait(20000), "nobody is left");
    kr_str_drop(&woken.got);
    meet_end();
}

/* Over a Unix socket, a visitor can send open files with the bytes. The end of this program checks
 * that none is left. Returns false if there is no room. */
static bool hand_sends_files(int to, const uint8_t* bytes, size_t len, int file) {
    union {
        struct cmsghdr head;
        char space[CMSG_SPACE(3 * sizeof(int))];
    } extra;
    memset(&extra, 0, sizeof(extra));
    struct iovec io = {(void*)(uintptr_t)bytes, len};
    struct msghdr m;
    memset(&m, 0, sizeof(m));
    m.msg_iov = &io;
    m.msg_iovlen = 1;
    m.msg_control = &extra;
    m.msg_controllen = CMSG_SPACE(3 * sizeof(int));
    struct cmsghdr* c = CMSG_FIRSTHDR(&m);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(3 * sizeof(int));
    for (size_t i = 0; i < 3; i++) memcpy(CMSG_DATA(c) + i * sizeof(int), &file, sizeof(int));
    return sendmsg(to, &m, MSG_DONTWAIT) == (ssize_t)len;
}

#if defined(__APPLE__)
typedef struct Flood {
    int fd;
    int file;
    atomic_bool over;
    atomic_bool ended;
    size_t sent;
} Flood;

static void* only_files(void* arg) {
    Flood* f = arg;
    while (!atomic_load(&f->over)) f->sent += hand_sends_files(f->fd, (const uint8_t*)"", 0, f->file);
    atomic_store(&f->ended, true);
    return NULL;
}
#endif

static void files(void) {
    static const uint8_t large[16000];
    Hand h;
    KrTls* t;
    KrStr got = {NULL, 0, 0};
    size_t n;
    int file = open("/dev/null", O_RDONLY | O_CLOEXEC);
    CHECK(file >= 0, "a file");
    meet_start();
    /* Not every `pair` is a Unix socket. */
    while (t = hand_start(&h, TLS1_3_VERSION), !kr_poll_is_local(t->fd)) {
        kr_tls_close(&t);
        hand_end(&h);
    }

    KrStr small = hand_message(&h, lit("small"));
    CHECK(hand_sends_files(h.fd, small.ptr, small.len, file), "send");
    IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "read");
    CHECK(n == 5, "all of it");
    /* AWS-LC knows how much is missing, and asks for all of it. */
    KrStr all = hand_message(&h, (KrStrView){large, sizeof(large)});
    hand_sends(&h, all.ptr, 100);
    IS(kr_tls_read(t, &got, 100, 20, &n), ETIMEDOUT, "only a part");
    CHECK(hand_sends_files(h.fd, all.ptr + 100, all.len - 100, file), "send");
    got.len = 0;
    IS(kr_tls_read(t, &got, 16384, 20000, &n), 0, "read");
    CHECK(n == sizeof(large), "all of it");

#if defined(__APPLE__)
    /* Files without any bytes, again and again. Nobody may be kept busy for longer than the limit. */
    pthread_t thread;
    Flood f = {.fd = h.fd, .file = file};
    CHECK(pthread_create(&thread, NULL, only_files, &f) == 0, "thread");
    int64_t from = kr_time_timer_ns();
    IS(kr_tls_read(t, &got, 100, 100, &n), ETIMEDOUT, "nothing but files");
    CHECK(ms_since(from) >= 99, "not before the limit");
    kr_text_reserve(&woken.got, 1000);
    parks(t, 100);
    woke(ETIMEDOUT, 0, "", "nothing but files");
    CHECK(ms_since(woken.since) >= 99, "not before the limit");
    atomic_store(&f.over, true);
    /* On macOS sending can still wait for room, so somebody has to read. And at the end there has to
     * be room for the last message. */
    while (!atomic_load(&f.ended)) IS(kr_tls_read(t, &got, 100, 1, &n), ETIMEDOUT, "nothing but files");
    pthread_join(thread, NULL);
    IS(kr_tls_read(t, &got, 100, 200, &n), ETIMEDOUT, "the rest of them");
    /* The system does not have to report the next ones, so it has to look again itself. */
    KrTlsTry now = {.must_ask = true};
    CHECK(hand_sends_files(h.fd, (const uint8_t*)"", 0, file), "send");
    CHECK(kr_tls_start(t, &now), "start");
    kr_tls_end(t, &now, SSL_read(t->ssl, got.ptr, 1));
    CHECK(now.err == 0 && now.what == KR_SSL_ERROR_WANT_READ && now.again, "only files");
    CHECK(f.sent > 10, "there were some");
    kr_str_drop(&woken.got);
#endif
    KrStr last = hand_message(&h, lit("last"));
    hand_sends(&h, last.ptr, last.len);
    got.len = 0;
    IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "nothing is lost");
    CHECK(n == 4 && memcmp(got.ptr, "last", 4) == 0, "all of it");
    kr_str_drop(&small);
    kr_str_drop(&all);
    kr_str_drop(&last);
    kr_str_drop(&got);
    kr_tls_close(&t);
    hand_end(&h);
    close(file);
    CHECK(kr_tasks_wait(20000), "nobody is left");
    meet_end();
}

/* Many visitors. The server only has a task while there is something to do. */
static void park_serves(void* args) {
    Wakes w;
    memcpy(&w, args, sizeof(w));
    IS(w.why, 0, "a reason");
    KrStr got = {NULL, 0, 0};
    size_t n;
    /* Sometimes it leaves a part of a message. */
    IS(kr_tls_read(w.t, &got, 7000, 20000, &n), 0, "read");
    if (n > 0) {
        IS(kr_tls_write(w.t, view(&got), 20000), 0, "answer");
        IS(kr_tls_park(w.t, 60000, park_serves, &w, sizeof(w)), 0, "park");
    } else {
        kr_tls_finish(&w.t, 20000);
        atomic_fetch_add(&many_done, 1);
    }
    kr_str_drop(&got);
}

/* First it also waits for the visitor to say something at all. */
typedef struct Arrived {
    int why;
    int fd;
} Arrived;

static void park_accepts(void* args) {
    Arrived a;
    memcpy(&a, args, sizeof(a));
    IS(a.why, 0, "a reason");
    Wakes w = {.why = 0};
    IS(kr_tls_accept(meets_server, &a.fd, 60000, &w.t), 0, "a visitor");
    IS(kr_tls_park(w.t, 60000, park_serves, &w, sizeof(w)), 0, "park");
}

static void park_many(void) {
    static Visitor all[MANY];
    meet_start();
    for (int i = 0; i < MANY; i++) {
        all[i] = (Visitor){.host = "kraken.test", .sends = (size_t)i * 2000,
                           .version = i % 2 == 0 ? TLS1_2_VERSION : TLS1_3_VERSION};
        Arrived a = {.fd = arrives(&all[i])};
        IS(kr_net_park(a.fd, 60000, park_accepts, &a, sizeof(a)), 0, "park");
    }
    CHECK(kr_tasks_wait(120000) && atomic_load(&many_done) == MANY, "all of them");
    for (int i = 0; i < MANY; i++) {
        gone(&all[i]);
        CHECK(all[i].reason == 0 && all[i].goodbye, "a happy visitor");
    }
    meet_end();
}

/* ---- Sending what there is room for ---- */

#define SOME_BYTES ((size_t)3000000)
static uint8_t some_text[SOME_BYTES];

static void some_start(void) {
    for (size_t i = 0; i < SOME_BYTES; i++) some_text[i] = (uint8_t)(i * 31 + (i >> 8));
    meet_start();
}

/* The system only keeps a little of what the other side has not read. */
static void some_room(const KrTls* t, int other) {
    int room = 100000;
    CHECK(setsockopt(t->fd, SOL_SOCKET, SO_SNDBUF, &room, sizeof(room)) == 0, "room");
    CHECK(setsockopt(other, SOL_SOCKET, SO_RCVBUF, &room, sizeof(room)) == 0, "room");
}

/* What is left of the text. The first 1000 bytes are a text of their own. */
static int some_more(KrTls* t, size_t done, size_t* sent) {
    const size_t head = 1000;
    KrStrView first = done < head ? (KrStrView){some_text + done, head - done} : (KrStrView){NULL, 0};
    size_t from = done > head ? done : head;
    return kr_tls_write_some(t, first, (KrStrView){some_text + from, SOME_BYTES - from}, sent);
}

/* Writes from here until there is no more room. Returns up to where the text has gone out. */
static size_t some_fill_from(KrTls* t, size_t done) {
    size_t sent;
    do {
        IS(some_more(t, done, &sent), 0, "write");
        done += sent;
        CHECK(done < SOME_BYTES, "nobody reads, so it cannot take everything");
    } while (sent > 0);
    CHECK(done > 0 && t->kept > 0 && t->kept <= KR_TLS_SOME, "some of it is only encrypted");
    CHECK(t->out.cap < KR_TLS_SOME + 4000, "it needs only so much memory");
    return done;
}

static size_t some_fill(KrTls* t) { return some_fill_from(t, 0); }

/* The visitor. */
typedef struct SomeReader {
    SSL* ssl;
    size_t wants;
} SomeReader;

static void* some_reads(void* arg) {
    SomeReader* r = arg;
    static uint8_t part[20000];
    for (size_t done = 0; done < r->wants;) {
        size_t most = r->wants - done < sizeof(part) ? r->wants - done : sizeof(part);
        int n = SSL_read(r->ssl, part, (int)most);
        CHECK(n > 0 && memcmp(part, some_text + done, (size_t)n) == 0, "the right bytes in the right order");
        done += (size_t)n;
    }
    return NULL;
}

/* Only has a task while there is room. */
typedef struct Some {
    int why;
    KrTls* t;
    size_t done;
} Some;
static atomic_int some_parks;

static void some_sends(void* args) {
    Some s;
    memcpy(&s, args, sizeof(s));
    IS(s.why, 0, "there is room");
    size_t sent = 1;
    while (sent > 0 && s.done < SOME_BYTES) {
        IS(some_more(s.t, s.done, &sent), 0, "write");
        s.done += sent;
    }
    if (s.done == SOME_BYTES) {
        CHECK(s.t->kept == 0 && s.t->out.cap == 0, "nothing is kept");
        return;
    }
    atomic_fetch_add(&some_parks, 1);
    IS(kr_tls_park_to_write(s.t, 60000, some_sends, &s, sizeof(s)), 0, "park");
}

static void some_all(int version) {
    Hand h;
    KrTls* t = hand_start(&h, version);
    some_room(t, h.fd);
    size_t sent;
    KrStrView none = {NULL, 0};
    atomic_store(&sends, 0);
    IS(kr_tls_write_some(t, none, none, &sent), 0, "nothing at all");
    CHECK(sent == 0 && atomic_load(&sends) == 0, "nothing at all");
    IS(kr_tls_write_some(t, lit("ab"), lit("c"), &sent), 0, "write");
    CHECK(sent == 3 && atomic_load(&sends) == 1 && t->out.cap == 0, "both go out together");
    char got[4] = {0};
    while (strlen(got) < 3) CHECK(SSL_read(h.ssl, got + strlen(got), 1) == 1, "read");
    CHECK(strcmp(got, "abc") == 0, "both of them");
    Some s = {.t = t};
    SomeReader r = {h.ssl, SOME_BYTES};
    pthread_t thread;
    atomic_store(&some_parks, 0);
    kr_spawn(some_sends, &s, sizeof(s));
    while (atomic_load(&some_parks) == 0) kr_time_sleep_ms(1); /* it has to wait for room */
    CHECK(pthread_create(&thread, NULL, some_reads, &r) == 0, "thread");
    CHECK(kr_tasks_wait(60000), "everything is sent");
    CHECK(pthread_join(thread, NULL) == 0, "join");
    kr_tls_close(&t);
    hand_end(&h);
}

/* What is encrypted already must not go out twice, whoever sends the rest. */
static void some_kept(int version) {
    for (int how = 0; how < 5; how++) {
        Hand h;
        KrTls* t = hand_start(&h, version);
        some_room(t, h.fd);
        size_t done = some_fill(t);
        size_t sent;
        SomeReader r = {h.ssl, SOME_BYTES};
        pthread_t thread;
        if (how == 2) r.wants = done + t->kept;
        if (how == 3) {
            /* The visitor wants new keys. Our answer to that has to wait too, and the order counts. */
            if (version == TLS1_3_VERSION) CHECK(SSL_key_update(h.ssl, SSL_KEY_UPDATE_REQUESTED) == 1, "new keys");
            KrStr message = hand_message(&h, lit("k"));
            hand_sends(&h, message.ptr, message.len);
            kr_str_drop(&message);
            KrStr got = {NULL, 0, 0};
            size_t n;
            IS(kr_tls_read(t, &got, 100, 20000, &n), 0, "read");
            CHECK(n == 1, "the message after the new keys");
            kr_str_drop(&got);
        }
        CHECK(pthread_create(&thread, NULL, some_reads, &r) == 0, "thread");
        KrStrView left = {some_text + done, SOME_BYTES - done};
        KrStrView none = {NULL, 0};
        if (how == 0) IS(kr_tls_write_parts(t, left, none, 65536, 20000), 0, "the rest");
        if (how == 1) IS(kr_tls_write_parts(t, (KrStrView){left.ptr, 1},
                                            (KrStrView){left.ptr + 1, left.len - 1}, 65536, 20000), 0, "the rest");
        if (how == 2) IS(kr_tls_write(t, (KrStrView){left.ptr, t->kept}, 20000), 0, "only what is encrypted");
        while (how >= 3 && done < SOME_BYTES) {
            IS(some_more(t, done, &sent), 0, "write");
            done += sent;
            if (sent == 0) kr_time_sleep_ms(1);
        }
        CHECK(t->kept == 0 && t->out.cap == 0, "nothing is kept");
        CHECK(pthread_join(thread, NULL) == 0, "join");
        kr_tls_close(&t);
        hand_end(&h);
    }
}

/* Whoever stops in the middle of a text cannot say goodbye. The visitor has to see that it is cut. */
static void some_cut(void) {
    static uint8_t part[20000];
    static uint8_t other[SOME_BYTES];
    for (int how = 0; how < 7; how++) {
        Hand h;
        KrTls* t = hand_start(&h, TLS1_3_VERSION);
        some_room(t, h.fd);
        size_t done = some_fill(t);
        size_t sent;
        KrStrView less = {some_text + done, t->kept - 1};
        KrStrView none = {NULL, 0};
        /* As long as the right one, but one byte is not the same. It can also be in `rest`. */
        const size_t kept = t->kept;
        size_t wrong = how % 2 == 0 ? 0 : kept - 1;
        memcpy(other, some_text + done, SOME_BYTES - done);
        other[wrong]++;
        KrStrView start = {other, 100};
        KrStrView rest = {other + 100, SOME_BYTES - done - 100};
        if (how >= 5) {
            IS(kr_tls_write_parts(t, start, rest, 65536, 20000), EINVAL, "another text");
        } else if (how >= 3) {
            IS(kr_tls_write_some(t, start, rest, &sent), EINVAL, "another text");
            CHECK(sent == 0, "nothing");
            IS(some_more(t, done, &sent), EINVAL, "nothing can follow");
        } else if (how == 0) {
            IS(kr_tls_write_some(t, less, none, &sent), EINVAL, "another text");
            CHECK(sent == 0, "nothing");
            IS(some_more(t, done, &sent), EINVAL, "nothing can follow");
        } else if (how == 1) {
            IS(kr_tls_write(t, less, 20000), EINVAL, "another text");
        } else {
            IS(kr_tls_end_writing(t, 20000), EPIPE, "in the middle of a text");
        }
        CHECK(t->kept == 0 && t->out.cap == 0, "nothing is kept");
        kr_tls_close(&t);
        size_t all = 0;
        int n;
        while ((n = SSL_read(h.ssl, part, sizeof(part))) > 0) {
            CHECK(memcmp(part, some_text + all, (size_t)n) == 0, "the right bytes");
            all += (size_t)n;
        }
        CHECK(all <= done + kept, "some of what was kept can be out already");
        CHECK(SSL_get_error(h.ssl, n) != SSL_ERROR_ZERO_RETURN, "that was no goodbye");
        hand_end(&h);
    }
}

static void some_blocks(void* args) {
    KrTls* t;
    memcpy(&t, args, sizeof(t));
    IS(kr_tls_write(t, (KrStrView){some_text, SOME_BYTES}, -1), EBADF, "closed while it writes");
    kr_tls_close(&t);
}

/* It never waits, also not for another task. */
static void some_busy(void) {
    KrTls* ours;
    KrTls* theirs;
    size_t sent;
    meet(&ours, &theirs);
    some_room(ours, theirs->fd);
    KrTls* second = kr_tls_share(ours);
    kr_spawn(some_blocks, &second, sizeof(second));
    while (atomic_load(&ours->turn.holder) == 0) kr_time_sleep_ms(1);
    IS(kr_tls_write_some(ours, lit("x"), lit(""), &sent), KR_ERR_WRITING, "another task is writing");
    CHECK(sent == 0, "nothing");
    kr_tls_close(&ours);
    kr_tls_close(&theirs);
    CHECK(kr_tasks_wait(20000), "nobody is left");
}

static void woke_to_write(void* args) {
    Wakes w;
    memcpy(&w, args, sizeof(w));
    CHECK((uintptr_t)args % 16 == 0 && strcmp(w.more, "all the arguments") == 0, "the arguments");
    woken.why = w.why;
    woken.err = 0;
    woken.n = 0;
    atomic_fetch_add(&woken.count, 1);
}

static void parks_to_write(KrTls* t, int64_t ms) {
    Wakes w = {.why = 77, .t = t, .more = "all the arguments"};
    atomic_store(&woken.count, 0);
    woken.since = kr_time_timer_ns();
    IS(kr_tls_park_to_write(t, ms, woke_to_write, &w, sizeof(w)), 0, "park");
}

static void some_reasons(void) {
    Hand h;
    atomic_store(&pairs, ONLY_UNIX);
    KrTls* t = hand_start(&h, TLS1_3_VERSION);
    atomic_store(&pairs, MIXED);
    some_room(t, h.fd);
    parks_to_write(t, 20000);
    woke(0, 0, "", "there is room");
    size_t done = some_fill(t);
    parks_to_write(t, 50);
    woke(ETIMEDOUT, 0, "", "nobody reads");
    CHECK(ms_since(woken.since) >= 50, "not before the limit");
    /* The visitor reads all that was sent. */
    parks_to_write(t, 20000);
    SomeReader r = {h.ssl, done};
    some_reads(&r);
    woke(0, 0, "", "there is room again");
    /* Another owner closes it. */
    some_fill_from(t, done);
    parks_to_write(t, 20000);
    KrTls* second = kr_tls_share(t);
    kr_tls_close(&second);
    woke(EBADF, 0, "", "closed");
    CHECK(atomic_load(&t->users) == 1, "one owner is left");
    kr_tls_close(&t);
    hand_end(&h);
    CHECK(kr_tasks_wait(20000), "nobody is left");
}

static void some(void) {
    some_start();
    for (int version = TLS1_2_VERSION; version <= TLS1_3_VERSION; version++) {
        some_all(version);
        some_kept(version);
    }
    some_cut();
    some_busy();
    some_reasons();
    meet_end();
}

/* If the program stops, this still sends the rest to somebody who did not read. */
static void some_stopped(void* args) {
    Some s;
    memcpy(&s, args, sizeof(s));
    IS(s.why, KR_ERR_STOPPED, "it stops");
    KrStrView rest = {some_text + s.done, SOME_BYTES - s.done};
    IS(kr_tls_write_parts(s.t, rest, lit(""), 65536, 20000), 0, "the rest");
}

static void park_stops(void) {
    some_start();
    KrTls* ours[4];
    KrTls* theirs[4];
    KrStr got = {NULL, 0, 0};
    size_t n;
    for (int i = 0; i < 4; i++) {
        atomic_store(&pairs, i == 3 ? ONLY_UNIX : MIXED);
        meet(&ours[i], &theirs[i]);
    }
    /* AWS-LC still has something for this one, but stopping is more important. */
    IS(kr_tls_write(theirs[1], lit("hello"), 20000), 0, "write");
    IS(kr_tls_read(ours[1], &got, 1, 20000, &n), 0, "read");
    some_room(ours[3], theirs[3]->fd);
    Some stuck = {.t = ours[3], .done = some_fill(ours[3])};
    IS(kr_tls_park_to_write(ours[3], 60000, some_stopped, &stuck, sizeof(stuck)), 0, "park");
    parks(ours[0], 60000);
    sleeps("nothing has happened");
    IS(kr_net_stop(), 0, "stop");
    woke(KR_ERR_STOPPED, 0, "", "it stops");
    parks(ours[1], 60000);
    woke(KR_ERR_STOPPED, 0, "", "it was already stopping");
    parks(ours[2], 60000);
    woke(KR_ERR_STOPPED, 0, "", "it was already stopping");
    parks_to_write(ours[2], 60000);
    woke(KR_ERR_STOPPED, 0, "", "it was already stopping");
    IS(kr_tls_read(ours[1], &got, 100, 20000, &n), 0, "nothing is lost");
    CHECK(n == 4 && memcmp(got.ptr, "hello", 5) == 0, "all of it");
    for (size_t done = 0; done < SOME_BYTES; done += n) {
        got.len = 0;
        IS(kr_tls_read(theirs[3], &got, 60000, 20000, &n), 0, "read");
        CHECK(n > 0 && memcmp(got.ptr, some_text + done, n) == 0, "the right bytes");
    }
    CHECK(kr_tasks_wait(20000), "the rest is sent");
    for (int i = 0; i < 4; i++) {
        kr_tls_close(&ours[i]);
        kr_tls_close(&theirs[i]);
    }
    CHECK(kr_tasks_wait(20000), "nobody is left");
    kr_str_drop(&got);
    kr_str_drop(&woken.got);
    meet_end();
}

/* ---- Several tasks with one connection ---- */

#define SHARED_BYTES ((size_t)1500000)

typedef struct Shares {
    KrTls* t;
    unsigned seed;
} Shares;

static uint8_t shared_byte(unsigned seed, size_t i) { return (uint8_t)((i * 31) ^ (i >> 9) ^ seed); }

static void shared_sends(void* args) {
    Shares s;
    memcpy(&s, args, sizeof(s));
    KrStr part = {NULL, 0, 0};
    kr_text_reserve(&part, 50000);
    for (size_t done = 0; done < SHARED_BYTES;) {
        size_t len = 1 + (done * 7919 + s.seed) % 50000;
        if (len > SHARED_BYTES - done) len = SHARED_BYTES - done;
        for (size_t i = 0; i < len; i++) part.ptr[i] = shared_byte(s.seed, done + i);
        IS(kr_tls_write(s.t, (KrStrView){part.ptr, len}, 60000), 0, "write");
        done += len;
    }
    IS(kr_tls_end_writing(s.t, 20000), 0, "goodbye");
    kr_str_drop(&part);
    kr_tls_finish(&s.t, 20000);
    atomic_fetch_add(&many_done, 1);
}

static void shared_takes(void* args) {
    Shares s;
    memcpy(&s, args, sizeof(s));
    KrStr got = {NULL, 0, 0};
    size_t done = 0;
    for (size_t n = 1; n > 0; done += n) {
        got.len = 0;
        IS(kr_tls_read(s.t, &got, 1 + (done * 104729) % 60000, 60000, &n), 0, "read");
        for (size_t i = 0; i < n; i++) CHECK(got.ptr[i] == shared_byte(s.seed, done + i), "the right bytes");
    }
    CHECK(done == SHARED_BYTES, "all of them");
    kr_str_drop(&got);
    kr_tls_finish(&s.t, 20000);
    atomic_fetch_add(&many_done, 1);
}

/* Little room, so that both sides often have to wait to write. */
static void shared_little_room(const KrTls* t) {
    int room = 5000;
    setsockopt(t->fd, SOL_SOCKET, SO_SNDBUF, &room, sizeof(room));
    setsockopt(t->fd, SOL_SOCKET, SO_RCVBUF, &room, sizeof(room));
}

static void shared_both_ways(void) {
    meet_start();
    enum { PAIRS = 6 };
    for (unsigned i = 0; i < PAIRS; i++) {
        KrTls* t[2];
        meet(&t[0], &t[1]);
        for (unsigned k = 0; k < 2; k++) {
            if (i % 2 == 0) shared_little_room(t[k]);
            Shares sends = {kr_tls_share(t[k]), i * 2 + k};
            Shares takes = {t[k], i * 2 + 1 - k};
            kr_spawn(shared_sends, &sends, sizeof(sends));
            kr_spawn(shared_takes, &takes, sizeof(takes));
        }
    }
    CHECK(kr_tasks_wait(120000) && atomic_load(&many_done) == PAIRS * 4, "all of them");
    meet_end();
}

/* Each one writes whole messages. */
#define SHARED_MESSAGE ((size_t)40000)

static void shared_writes(void* args) {
    Shares s;
    memcpy(&s, args, sizeof(s));
    KrStr message = {NULL, 0, 0};
    kr_text_reserve(&message, SHARED_MESSAGE);
    memset(message.ptr, 'a' + (int)s.seed, SHARED_MESSAGE);
    for (int i = 0; i < 20; i++) {
        IS(kr_tls_write(s.t, (KrStrView){message.ptr, SHARED_MESSAGE}, 60000), 0, "write");
    }
    kr_str_drop(&message);
    kr_tls_finish(&s.t, 20000);
}

static void shared_writers(void) {
    meet_start();
    enum { WRITERS = 4 };
    KrTls* ours;
    KrTls* theirs;
    meet(&ours, &theirs);
    shared_little_room(ours);
    for (unsigned i = 0; i < WRITERS; i++) {
        Shares s = {i == 0 ? ours : kr_tls_share(ours), i};
        kr_spawn(shared_writes, &s, sizeof(s));
    }
    KrStr got = {NULL, 0, 0};
    int count[WRITERS] = {0};
    size_t n = 1;
    size_t total = 0;
    while (n > 0) {
        IS(kr_tls_read(theirs, &got, 100000, 60000, &n), 0, "read");
        total += n;
        for (; got.len >= SHARED_MESSAGE; got.len -= SHARED_MESSAGE) {
            for (size_t i = 1; i < SHARED_MESSAGE; i++) CHECK(got.ptr[i] == got.ptr[0], "one message at a time");
            count[got.ptr[0] - 'a']++;
            memmove(got.ptr, got.ptr + SHARED_MESSAGE, got.len - SHARED_MESSAGE);
        }
    }
    CHECK(total == WRITERS * 20 * SHARED_MESSAGE && got.len == 0, "everything");
    for (int i = 0; i < WRITERS; i++) CHECK(count[i] == 20, "from each one");
    kr_str_drop(&got);
    kr_tls_finish(&theirs, 20000);
    CHECK(kr_tasks_wait(20000), "nobody is left");
    meet_end();
}

/* The visitor wants new keys all the time, while a large answer is on its way. The task that reads
 * makes them, and the one that writes has to use them for the right messages. */
static atomic_int keys_read;

static void keys_reads(void* args) {
    KrTls* t;
    memcpy(&t, args, sizeof(t));
    KrStr got = {NULL, 0, 0};
    size_t n;
    do {
        IS(kr_tls_read(t, &got, 100, 60000, &n), 0, "read");
        atomic_store(&keys_read, (int)got.len);
    } while (n > 0);
    for (size_t i = 0; i < got.len; i++) CHECK(got.ptr[i] == 'k', "what the visitor sends");
    CHECK(got.len > 1010, "it has changed them often");
    kr_str_drop(&got);
    kr_tls_finish(&t, 20000);
}

static void shared_keys(void) {
    meet_start();
    Hand h;
    KrTls* t = hand_start(&h, TLS1_3_VERSION);
    shared_little_room(t);
    Shares sends = {kr_tls_share(t), 3};
    kr_spawn(shared_sends, &sends, sizeof(sends));
    kr_spawn(keys_reads, &t, sizeof(t));

    /* If the visitor reads nothing, the answers must not use more and more memory. */
    for (int i = 0; i < 1000; i++) {
        CHECK(SSL_key_update(h.ssl, SSL_KEY_UPDATE_REQUESTED) == 1, "new keys");
        KrStr message = hand_message(&h, lit("k"));
        hand_sends(&h, message.ptr, message.len);
        kr_str_drop(&message);
    }
    while (atomic_load(&keys_read) < 1000) kr_time_sleep_ms(1);
    kr_sys_lock(&t->lock);
    size_t kept = t->out.cap;
    kr_sys_unlock(&t->lock);
    CHECK(kept > 0 && kept < KR_TLS_GATHER + 4000, "it keeps only so much");

    static uint8_t part[5000];
    size_t done = 0;
    size_t next = 0;
    int n;
    while ((n = SSL_read(h.ssl, part, sizeof(part))) > 0) {
        for (size_t i = 0; i < (size_t)n; i++) CHECK(part[i] == shared_byte(3, done + i), "the right bytes");
        done += (size_t)n;
        if (done < next) continue;
        next = done + 50000;
        CHECK(SSL_key_update(h.ssl, SSL_KEY_UPDATE_REQUESTED) == 1, "new keys");
        KrStr message = hand_message(&h, lit("k"));
        hand_sends(&h, message.ptr, message.len);
        kr_str_drop(&message);
    }
    CHECK(SSL_get_error(h.ssl, n) == SSL_ERROR_ZERO_RETURN && done == SHARED_BYTES, "all of them");
    CHECK(SSL_shutdown(h.ssl) >= 0, "goodbye");
    KrStr bye = hand_message(&h, lit(""));
    hand_sends(&h, bye.ptr, bye.len);
    kr_str_drop(&bye);
    shutdown(h.fd, SHUT_WR); /* or the server waits for more */
    CHECK(kr_tasks_wait(60000), "nobody is left");
    hand_end(&h);
    meet_end();
}

/* Reads what has arrived, without understanding it. */
static size_t hand_drains(const Hand* h) {
    static uint8_t part[65536];
    size_t all = 0;
    ssize_t n;
    while ((n = recv(h->fd, part, sizeof(part), MSG_DONTWAIT)) > 0) all += (size_t)n;
    CHECK(n < 0 ? errno == EAGAIN || errno == EWOULDBLOCK || errno == ECONNRESET : true, "drain");
    return all;
}

static void gathers(void) {
    static uint8_t much[5000000];
    meet_start();
    Hand h;
    KrStr got = {NULL, 0, 0};
    size_t n;
    KrTls* t = hand_start(&h, TLS1_3_VERSION);

    /* A few messages go out together, and after that nothing is kept. */
    IS(kr_tls_write(t, (KrStrView){much, 60000}, 20000), 0, "write");
    CHECK(t->out.cap == 0, "a connection that does not write keeps nothing");
    for (size_t done = 0; done < 60000; done += n) {
        int k = SSL_read(h.ssl, much, sizeof(much));
        CHECK(k > 0, "read");
        n = (size_t)k;
    }

    /* While something still has to be sent, everything else comes after it. */
    hand_drains(&h);
    KrTlsTry now = {.writes = true};
    kr_text_add(&t->out, lit("first"));
    CHECK(kr_tls_start(t, &now), "start");
    n = (size_t)SSL_write(t->ssl, "second", 6);
    kr_tls_end(t, &now, (int)n);
    CHECK(n == 6 && t->out.len > 11 && hand_drains(&h) == 0, "it waits");
    size_t all = t->out.len;
    KrNetPace pace = kr_net_pace(SIZE_MAX, 20000);
    IS(kr_tls_flush(t, &now, &pace), 0, "flush");
    char first[6] = {0};
    CHECK(recv(h.fd, first, 5, MSG_WAITALL) == 5 && strcmp(first, "first") == 0, "in this order");
    CHECK(hand_drains(&h) == all - 5, "and then the rest");
    kr_tls_close(&t);
    hand_end(&h);

    /* After half a message, not even the news of an error may follow. */
    t = hand_start(&h, TLS1_3_VERSION);
    IS(kr_tls_write(t, (KrStrView){much, sizeof(much)}, 500), ETIMEDOUT, "nobody reads it");
    CHECK(t->out.cap == 0, "nothing is kept");
    CHECK(hand_drains(&h) > 1000, "a part of it");
    hand_sends(&h, (const uint8_t*)"\x17\x03\x03\x00\x14" "01234567890123456789", 25);
    IS(kr_tls_read(t, &got, 100, 20000, &n), KR_ERR_TLS_BROKEN, "nonsense");
    kr_tls_finish(&t, 0);
    CHECK(hand_drains(&h) == 0, "nothing more has come");
    hand_end(&h);

    /* Nobody is there any more. */
    t = hand_start(&h, TLS1_3_VERSION);
    hand_end(&h);
    int err = kr_tls_write(t, (KrStrView){much, sizeof(much)}, 20000);
    CHECK(err == EPIPE || err == ECONNRESET, "it is closed");
    kr_tls_close(&t);
    kr_str_drop(&got);
    meet_end();
}

/* Takes bytes from the visitor's connection without understanding them. */
typedef struct Taker {
    int fd;
    size_t step;   /* how much it reads before each pause */
    int pause_ms;
    int room;      /* of the one who writes, or 0 */
    bool less_room; /* later there is less of it, see `takes_room` */
    size_t all;
    int64_t took_ms; /* how long the write took */
} Taker;

static void* takes(void* arg) {
    Taker* t = arg;
    static uint8_t part[65536];
    for (;;) {
        ssize_t n = recv(t->fd, part, t->step, MSG_WAITALL);
        if (n <= 0) return NULL;
        t->all += (size_t)n;
        kr_time_sleep_ms(t->pause_ms);
    }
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

static int write_to(Taker* taker, KrStrView first, KrStrView rest, size_t part, int64_t timeout_ms) {
    Hand h;
    KrTls* t = hand_start(&h, TLS1_3_VERSION);
    CHECK(fcntl(h.fd, F_SETFL, 0) == 0, "it waits");
    taker->fd = h.fd;
    if (taker->room > 0) {
        int small = 32768;
        CHECK(setsockopt(t->fd, SOL_SOCKET, SO_SNDBUF, &taker->room, sizeof(taker->room)) == 0, "room");
        CHECK(setsockopt(h.fd, SOL_SOCKET, SO_RCVBUF, &small, sizeof(small)) == 0, "room");
    }
    pthread_t thread;
    pthread_t less;
    CHECK(pthread_create(&thread, NULL, takes, taker) == 0, "thread");
    CHECK(!taker->less_room || pthread_create(&less, NULL, takes_room, &t->fd) == 0, "thread");
    int64_t from = kr_time_timer_ns();
    int err = kr_tls_write_parts(t, first, rest, part, timeout_ms);
    taker->took_ms = ms_since(from);
    if (taker->less_room) CHECK(pthread_join(less, NULL) == 0, "join");
    if (err != 0) IS(kr_tls_write_parts(t, lit("x"), lit("y"), 1, 20000), err, "nothing can follow");
    kr_tls_close(&t);
    CHECK(pthread_join(thread, NULL) == 0, "join");
    hand_end(&h);
    return err;
}

/* Somebody who reads slowly, but fast enough. A busy computer can stop one of the two threads for
 * longer than the limit. So if it fails, it tries again with more time for each step. */
static void slowly(KrStrView first, KrStrView rest, Taker how, size_t part, int64_t limit_ms) {
    int err = ETIMEDOUT;
    for (int times = 1; times <= 8 && err != 0; times++) {
        Taker taker = how;
        taker.pause_ms *= times;
        int64_t timeout_ms = limit_ms * times;
        err = write_to(&taker, first, rest, part, timeout_ms);
        CHECK(err == 0 || err == ETIMEDOUT, "write");
        CHECK(taker.took_ms >= timeout_ms, "longer than the limit");
        CHECK(err != 0 || taker.all > first.len + rest.len, "everything has arrived");
    }
    IS(err, 0, "slow, but fast enough");
}

/* Nobody reads anything. The time may not start again because the system has moved bytes on by itself.
 * That only happens with TCP. On a busy computer it can take longer, so it can try again. */
static void parts_nobody_reads(void) {
    enum { LIMIT_MS = 1000, MUCH = 20000000 };
    uint8_t* much = calloc(1, MUCH);
    CHECK(much != NULL, "memory");
    int64_t took_ms = INT64_MAX;
    atomic_store(&pairs, ONLY_TCP);
    for (int i = 0; i < 4 && took_ms > LIMIT_MS * 8 / 5; i++) {
        KrTls* ours;
        KrTls* theirs;
        meet(&ours, &theirs);
        int64_t from = kr_time_timer_ns();
        IS(kr_tls_write_parts(ours, lit("x"), (KrStrView){much, MUCH}, 1000, LIMIT_MS), ETIMEDOUT, "nobody reads");
        took_ms = ms_since(from);
        CHECK(took_ms >= LIMIT_MS, "not before the limit");
        kr_tls_close(&ours);
        kr_tls_close(&theirs);
    }
    atomic_store(&pairs, MIXED);
    CHECK(took_ms <= LIMIT_MS * 8 / 5, "the limit counts twice");
    free(much);
}

/* Two texts at once, with a limit for each part. */
static void parts(void) {
    enum { MOST = 3000000 };
    static uint8_t much[MOST];
    static uint8_t got[MOST];
    for (size_t i = 0; i < MOST; i++) much[i] = (uint8_t)(i * 31 + (i >> 8));
    meet_start();
    Hand h;
    KrTls* t = hand_start(&h, TLS1_3_VERSION);
    KrStrView none = {NULL, 0};

    atomic_store(&sends, 0);
    IS(kr_tls_write_parts(t, none, none, 1, 0), 0, "nothing at all");
    IS(kr_tls_write_parts(t, lit("x"), lit("y"), 0, 20000), EINVAL, "parts of 0 bytes");
    CHECK(atomic_load(&sends) == 0, "nothing was sent");
    static const size_t lens[][2] = {{5, 10}, {5, 60000}, {60000, 5}, {20000, 20000}, {0, 100}, {100, 0}};
    for (int i = 0; i < 6; i++) {
        size_t all = lens[i][0] + lens[i][1];
        KrStrView first = {lens[i][0] > 0 ? much : NULL, lens[i][0]};
        KrStrView rest = {lens[i][1] > 0 ? much + lens[i][0] : NULL, lens[i][1]};
        atomic_store(&sends, 0);
        IS(kr_tls_write_parts(t, first, rest, 65536, 20000), 0, "write");
        CHECK(atomic_load(&sends) == 1, "both go out together");
        CHECK(t->out.cap == 0, "nothing is kept");
        for (size_t done = 0; done < all;) {
            int n = SSL_read(h.ssl, got + done, (int)(all - done));
            CHECK(n > 0, "read");
            done += (size_t)n;
        }
        CHECK(memcmp(got, much, all) == 0, "both texts in this order");
    }
    kr_tls_close(&t);
    hand_end(&h);

    /* All of it needs longer than the limit, but each part arrives in time. */
    KrStrView first = {much, 100};
    KrStrView rest = {much + 100, MOST - 100};
    slowly(first, rest, (Taker){.step = 65536, .pause_ms = 25, .room = 32768}, 65536, 500);
    /* Until there is room for one more byte, it takes longer than the limit. */
    rest.len = LESS_ROOM_BYTES;
    slowly(first, rest, less_room, 65536, 500);
    rest.len = MOST - 100;
#if defined(__linux__)
    /* Linux only reports room when a third is free, which takes longer than the limit. So each time the
     * last try finds the room, and often it sends all that is left of the bytes that go out together. */
    rest.len = 1500000;
    slowly(first, rest, (Taker){.step = 16384, .pause_ms = 40, .room = 400000}, 16384, 250);
    rest.len = MOST - 100;
    /* Now what is left of them is less than a part, so the last try has to send more than that. */
    slowly(first, rest, (Taker){.step = 32768, .pause_ms = 30, .room = 800000}, 140000, 250);
#endif

    /* Now it takes less than a part within the limit, but it never stops. */
    Taker taker = {.step = 1000, .pause_ms = 1, .room = 32768};
    IS(write_to(&taker, first, rest, 1000000, 200), ETIMEDOUT, "too slow");
    CHECK(taker.took_ms >= 200 && taker.all > 0 && taker.all < MOST, "after the limit");
    parts_nobody_reads();
    meet_end();
}

/* A task that waits without a limit, until somebody closes the connection. */
typedef struct Blocked {
    KrTls* t;
    bool writes;
} Blocked;

static void shared_blocked(void* args) {
    Blocked b;
    memcpy(&b, args, sizeof(b));
    KrStr much = {NULL, 0, 0};
    size_t n;
    atomic_fetch_add(&stop_waits, 1);
    if (b.writes) {
        /* The system can take 8 MB although nobody reads. */
        kr_text_reserve(&much, 30000000);
        memset(much.ptr, 'x', 30000000);
        IS(kr_tls_write(b.t, (KrStrView){much.ptr, 30000000}, -1), EBADF, "closed while it writes");
    } else {
        IS(kr_tls_read(b.t, &much, 100, -1, &n), EBADF, "closed while it reads");
    }
    kr_str_drop(&much);
    if (b.writes) kr_tls_close(&b.t);
    else kr_tls_finish(&b.t, -1);
    atomic_fetch_add(&stop_done, 1);
}

static void shared_ends(void) {
    meet_start();
    KrTls* ours;
    KrTls* theirs;
    KrStr got = {NULL, 0, 0};
    size_t n;

    /* After a goodbye, only reading goes on. */
    meet(&ours, &theirs);
    IS(kr_tls_end_writing(ours, 20000), 0, "goodbye");
    IS(kr_tls_write(ours, lit("x"), 20000), EPIPE, "nothing more");
    IS(kr_tls_end_writing(ours, 20000), EPIPE, "only once");
    IS(kr_tls_read(theirs, &got, 100, 20000, &n), 0, "the end");
    CHECK(n == 0, "the end");
    IS(kr_tls_write(theirs, lit("late"), 20000), 0, "the other way still works");
    IS(kr_tls_read(ours, &got, 100, 20000, &n), 0, "and arrives");
    CHECK(n == 4 && memcmp(got.ptr, "late", 4) == 0, "all of it");
    kr_tls_close(&theirs);
    IS(kr_tls_read(ours, &got, 100, 20000, &n), KR_ERR_TLS_CUT, "that was no goodbye");
    kr_tls_finish(&ours, 20000);

    /* Only the last owner says goodbye. */
    meet(&ours, &theirs);
    KrTls* second = kr_tls_share(ours);
    kr_tls_finish(&second, 20000);
    CHECK(second == NULL, "it is gone");
    IS(kr_tls_read(theirs, &got, 100, 50, &n), ETIMEDOUT, "the connection goes on");
    IS(kr_tls_write(ours, lit("more"), 20000), 0, "for the other owner");
    IS(kr_tls_read(theirs, &got, 100, 20000, &n), 0, "read");
    CHECK(n == 4, "all of it");
    kr_tls_finish(&theirs, 100);
    kr_tls_finish(&ours, 20000);

    /* A write that took too long does not take away what the other side has said. */
    meet(&ours, &theirs);
    IS(kr_tls_write(theirs, lit("too much"), 20000), 0, "an early answer");
    KrStr much = {NULL, 0, 0};
    kr_text_reserve(&much, 30000000);
    memset(much.ptr, 'x', 30000000);
    IS(kr_tls_write(ours, (KrStrView){much.ptr, 30000000}, 50), ETIMEDOUT, "nobody reads it");
    IS(kr_tls_write(ours, lit("x"), 20000), ETIMEDOUT, "half a message cannot be taken back");
    got.len = 0;
    IS(kr_tls_read(ours, &got, 100, 20000, &n), 0, "but the answer is there");
    CHECK(n == 8 && memcmp(got.ptr, "too much", 8) == 0, "all of it");
    kr_str_drop(&much);
    kr_tls_close(&ours);
    kr_tls_close(&theirs);

    /* Closing ends the waiting of everybody. */
    for (int i = 0; i < 10; i++) {
        meet(&ours, &theirs);
        Blocked reads = {kr_tls_share(ours), false};
        Blocked writes = {kr_tls_share(ours), true};
        atomic_store(&stop_waits, 0);
        atomic_store(&stop_done, 0);
        kr_spawn(shared_blocked, &reads, sizeof(reads));
        kr_spawn(shared_blocked, &writes, sizeof(writes));
        while (atomic_load(&stop_waits) < 2) kr_time_sleep_ms(1);
        kr_time_sleep_ms(i * 2); /* sometimes they do not wait yet */
        int64_t from = kr_time_timer_ns();
        kr_tls_close(&ours);
        while (atomic_load(&stop_done) < 2) {
            CHECK(ms_since(from) < 15000, "at once");
            kr_time_sleep_ms(1);
        }
        kr_tls_close(&theirs);
    }
    kr_str_drop(&got);
    meet_end();
}

/* ---- texts ---- */

/* ---- alerts ---- */

/* None of this may take until the limit, which is 20 seconds everywhere. */
static void soon(int64_t from, const char* what) { CHECK(ms_since(from) < 10000, what); }

/* Starts TLS with somebody who only sends `count` alerts. With `s` as a server, and without it as a client. */
static int alerts_first(KrTlsServer* s, int level, int alert, int count, bool leaves, int64_t ms) {
    int fd;
    int other;
    KrTls* t;
    const uint8_t bytes[] = {21, 3, 3, 0, 2, (uint8_t)level, (uint8_t)alert};
    pair(&fd, &other);
    for (int i = 0; i < count; i++) CHECK(write(other, bytes, 7) == 7, "an alert");
    if (leaves) shutdown(other, SHUT_WR);
    int err = s != NULL ? kr_tls_accept(s, &fd, ms, &t)
                        : kr_tls_client(&fd, lit("kraken.test"), lit(""), trust, ms, &t);
    CHECK(err != 0 && t == NULL && fd == -1, "it does not start");
    close(other);
    return err;
}

/* Every alert, before anything else. The other side stays, so only the alert can end it. */
static void alerts_start(void) {
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    KrTlsServer* server;
    IS(kr_tls_server(&cert, 1, lit(""), &server), 0, "server");
    for (int serves = 0; serves < 2; serves++) {
        KrTlsServer* s = serves == 1 ? server : NULL;
        for (int alert = 0; alert <= 121; alert++) {
            int64_t from = kr_time_timer_ns();
            /* Level 1 is a warning. TLS goes on after it, so here the other side leaves. A goodbye is one too. */
            IS(alerts_first(s, 1, alert, 1, alert != 0, 20000), KR_ERR_TLS_CUT, "a goodbye, or a warning");
            CHECK(alerts_first(s, 2, alert, 1, false, 20000) != ETIMEDOUT, "an error");
            CHECK(alerts_first(s, 3, alert, 1, false, 20000) != ETIMEDOUT, "no level");
            soon(from, "an alert");
        }
        /* After a few warnings it waits, and does not use the processor. */
        clock_t used = clock();
        IS(alerts_first(s, 1, 100, 4, false, 1000), ETIMEDOUT, "it waits");
        CHECK((clock() - used) / (CLOCKS_PER_SEC / 1000) < 500, "it only waits");
        CHECK(alerts_first(s, 1, 100, 5, false, 20000) != ETIMEDOUT, "too many warnings");
    }
    kr_tls_server_drop(&server);
    drop_pem(&p);
}

/* Passes on whole messages. Before the one with the number `at` it adds an alert. */
typedef struct Sneak {
    int from;
    int to;
    int at;
    uint8_t alert[7];
    pthread_t thread;
} Sneak;

static bool sneak_reads(int fd, uint8_t* to, size_t len) {
    while (len > 0) {
        ssize_t n = read(fd, to, len);
        if (n <= 0) return false;
        to += n;
        len -= (size_t)n;
    }
    return true;
}

static void* sneaks(void* arg) {
    Sneak* s = arg;
    static _Thread_local uint8_t part[5 + 65535];
    sigset_t pipe_only;
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_only, NULL);
    for (int i = 0;; i++) {
        if (i == s->at && write(s->to, s->alert, 7) != 7) break;
        if (!sneak_reads(s->from, part, 5)) break;
        size_t len = 5 + ((size_t)part[3] << 8 | part[4]);
        if (!sneak_reads(s->from, part + 5, len - 5) || write(s->to, part, len) != (ssize_t)len) break;
    }
    shutdown(s->to, SHUT_WR);
    shutdown(s->from, SHUT_RD);
    return NULL;
}

/* One connection with an alert in it. Returns what the start says. */
static int alerts_at(KrTlsServer* server, SSL_CTX* with, int version, int at, int level, int alert) {
    Server s;
    Visitor v = {.host = "kraken.test", .version = version};
    int fd;
    int near;
    int far = server != NULL ? arrives(&v) : start(&s, with, ENDS);
    pair(&fd, &near);
    plain(far);
    struct timeval limit = {10, 0};
    CHECK(setsockopt(near, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof(limit)) == 0, "a limit");
    Relay out = {.from = near, .to = far, .step = 4096, .most = SIZE_MAX};
    Sneak in = {.from = far, .to = near, .at = at, .alert = {21, 3, 3, 0, 2, (uint8_t)level, (uint8_t)alert}};
    CHECK(pthread_create(&out.thread, NULL, relay, &out) == 0, "thread");
    CHECK(pthread_create(&in.thread, NULL, sneaks, &in) == 0, "thread");
    KrTls* t;
    int64_t from = kr_time_timer_ns();
    int err = server != NULL ? kr_tls_accept(server, &fd, 20000, &t)
                             : kr_tls_client(&fd, lit("kraken.test"), lit(""), trust, 20000, &t);
    if (err == 0) {
        KrStr got = {NULL, 0, 0};
        size_t n = 1;
        for (int more = 0; more == 0 && n > 0;) more = kr_tls_read(t, &got, 100, 20000, &n);
        kr_str_drop(&got);
    }
    kr_tls_finish(&t, 100);
    soon(from, "an alert in the middle");
    pthread_join(out.thread, NULL);
    CHECK(!out.late, "the other side hears that we have closed");
    if (server != NULL) gone(&v);
    else ended(&s);
    shutdown(far, SHUT_RDWR);
    pthread_join(in.thread, NULL);
    close(near);
    close(far);
    return err;
}

/* An alert between any two messages, until long after the start. */
static void alerts_middle(void) {
    static const uint8_t alerts[][2] = {{1, 0}, {1, 90}, {1, 100}, {2, 0}, {2, 40}, {2, 80}};
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    KrTlsServer* server;
    IS(kr_tls_server(&cert, 1, lit(""), &server), 0, "server");
    SSL_CTX* with = settings(HOSTS, 10, NULL, NULL);
    for (int version = TLS1_2_VERSION; version <= TLS1_3_VERSION; version++) {
        CHECK(SSL_CTX_set_max_proto_version(with, (uint16_t)version) == 1, "version");
        for (int serves = 0; serves < 2; serves++) {
            int early = 0;
            for (int at = 0; at < 8; at++) {
                for (size_t i = 0; i < sizeof(alerts) / sizeof(alerts[0]); i++) {
                    int err = alerts_at(serves == 1 ? server : NULL, with, version, at, alerts[i][0], alerts[i][1]);
                    if (i == 0 && err == KR_ERR_TLS_CUT) early++;
                }
            }
            /* In TLS 1.3 only the first message isn't encrypted, so a later goodbye from outside is an error. */
            CHECK(early >= (version == TLS1_2_VERSION ? 2 : 1), "a goodbye in the middle of the start");
        }
    }
    SSL_CTX_free(with);
    kr_tls_server_drop(&server);
    drop_pem(&p);
}

/* Somebody who starts with TLS 1.3 like everybody else, and then says goodbye in place of the first message that they have
 * to encrypt. For a client that is its last message. It is encrypted too, with the right key, so this is no error. */
typedef struct Leaver {
    int fd;
    SSL* ssl;
    uint8_t secret[32];
    bool has_secret;
    bool said;
    pthread_t thread;
} Leaver;

static void leaver_key(const SSL* s, const char* line) {
    Leaver* l = SSL_get_app_data(s);
    const char* name = SSL_is_server(s) ? "SERVER_HANDSHAKE_TRAFFIC_SECRET " : "CLIENT_HANDSHAKE_TRAFFIC_SECRET ";
    if (strncmp(line, name, strlen(name)) != 0) return;
    const char* hex = strrchr(line, ' ') + 1;
    CHECK(strlen(hex) == 64, "a secret for SHA-256");
    for (int i = 0; i < 32; i++) {
        unsigned byte;
        CHECK(sscanf(hex + 2 * i, "%2x", &byte) == 1, "a secret");
        l->secret[i] = (uint8_t)byte;
    }
    l->has_secret = true;
}

/* RFC 8446, 7.1. All that is encrypted with a secret begins with two of these. */
static void leaver_derive(const Leaver* l, const char* name, uint8_t* out, uint8_t len) {
    uint8_t info[32] = {0, len, (uint8_t)(6 + strlen(name))};
    size_t n = 3 + (size_t)snprintf((char*)info + 3, sizeof(info) - 3, "tls13 %s", name);
    info[n++] = 0;
    CHECK(HKDF_expand(out, len, EVP_sha256(), l->secret, 32, info, n) == 1, "derive");
}

static void leaver_goodbye(const Leaver* l) {
    uint8_t key[16];
    uint8_t iv[12]; /* for the first message, with the number 0, it is used as it is */
    leaver_derive(l, "key", key, sizeof(key));
    leaver_derive(l, "iv", iv, sizeof(iv));
    const uint8_t goodbye[] = {1, 0, 21}; /* the last byte says that this is an alert */
    uint8_t out[5 + sizeof(goodbye) + 16] = {23, 3, 3, 0, sizeof(goodbye) + 16};
    EVP_AEAD_CTX c;
    size_t len;
    CHECK(EVP_AEAD_CTX_init(&c, EVP_aead_aes_128_gcm(), key, sizeof(key), 16, NULL) == 1, "key");
    CHECK(EVP_AEAD_CTX_seal(&c, out + 5, &len, sizeof(out) - 5, iv, 12, goodbye, sizeof(goodbye), out, 5) == 1, "seal");
    EVP_AEAD_CTX_cleanup(&c);
    CHECK(len == sizeof(out) - 5 && write(l->fd, out, sizeof(out)) == (ssize_t)sizeof(out), "send");
}

static void* leaves(void* arg) {
    Leaver* l = arg;
    struct timeval limit = {30, 0}; /* otherwise the test would wait for ever if we didn't close */
    CHECK(setsockopt(l->fd, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof(limit)) == 0, "a limit");
    BIO* in = SSL_get_rbio(l->ssl);
    BIO* out = SSL_get_wbio(l->ssl);
    static _Thread_local uint8_t part[5 + 65535];
    while (!l->said) {
        SSL_do_handshake(l->ssl);
        while (!l->said && BIO_read(out, part, 5) == 5) {
            int len = part[3] << 8 | part[4];
            CHECK(BIO_read(out, part + 5, len) == len, "a whole message");
            l->said = part[0] == 23;
            if (l->said) leaver_goodbye(l);
            else CHECK(write(l->fd, part, 5 + (size_t)len) == 5 + len, "send");
        }
        if (l->said) break;
        ssize_t n = read(l->fd, part, sizeof(part));
        if (n <= 0) break;
        CHECK(BIO_write(in, part, (int)n) == n, "receive");
    }
    /* It stays until we have closed. */
    ssize_t last;
    while ((last = read(l->fd, part, sizeof(part))) > 0) {}
    CHECK(last == 0, "it hears that we have closed");
    return NULL;
}

static void alerts_sealed(void) {
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    KrTlsServer* server;
    IS(kr_tls_server(&cert, 1, lit(""), &server), 0, "server");
    for (int serves = 0; serves < 2; serves++) {
        SSL_CTX* with = serves == 1 ? SSL_CTX_new(TLS_client_method()) : settings(HOSTS, 10, NULL, NULL);
        CHECK(with != NULL && SSL_CTX_set_min_proto_version(with, TLS1_3_VERSION) == 1, "version");
        CHECK(SSL_CTX_set_ciphersuites(with, "TLS_AES_128_GCM_SHA256") == 1, "cipher");
        SSL_CTX_set_keylog_callback(with, leaver_key);
        Leaver l = {.ssl = SSL_new(with)};
        CHECK(l.ssl != NULL && SSL_set_app_data(l.ssl, &l) == 1, "leaver");
        SSL_set_bio(l.ssl, BIO_new(BIO_s_mem()), BIO_new(BIO_s_mem()));
        if (serves == 1) SSL_set_connect_state(l.ssl);
        else SSL_set_accept_state(l.ssl);
        int fd;
        pair(&fd, &l.fd);
        plain(l.fd);
        CHECK(pthread_create(&l.thread, NULL, leaves, &l) == 0, "thread");
        KrTls* t;
        int64_t from = kr_time_timer_ns();
        IS(serves == 1 ? kr_tls_accept(server, &fd, 20000, &t)
                       : kr_tls_client(&fd, lit("kraken.test"), lit(""), trust, 20000, &t),
           KR_ERR_TLS_CUT, "an encrypted goodbye");
        soon(from, "an encrypted goodbye");
        CHECK(t == NULL && fd == -1, "it does not start");
        pthread_join(l.thread, NULL);
        CHECK(l.said && l.has_secret, "it was said");
        close(l.fd);
        SSL_free(l.ssl);
        SSL_CTX_free(with);
    }
    kr_tls_server_drop(&server);
    drop_pem(&p);
}

/* What everything else says after an alert. `err` is 0 after a goodbye. */
static void alerts_then(KrTls* t, int err) {
    int64_t from = kr_time_timer_ns();
    KrStr got = {NULL, 0, 0};
    size_t n;
    for (int i = 0; i < 3; i++) {
        IS(kr_tls_read(t, &got, 100, 20000, &n), err, "read");
        CHECK(n == 0, "nothing");
        parks(t, 20000);
        woke(0, err, "", "park");
    }
    /* Only the other side has ended, so after a goodbye it can still hear something. */
    IS(kr_tls_write(t, lit("one"), 20000), err, "write");
    IS(kr_tls_write_some(t, lit("two"), lit(""), &n), err, "write what there is room for");
    kr_tls_end_writing(t, 20000);
    CHECK(kr_tls_write(t, lit("three"), 20000) != 0, "we have ended too");
    IS(kr_tls_read(t, &got, 100, 20000, &n), err, "read once more");
    kr_tls_finish(&t, 100); /* it waits for the other side to close, which only happens after this */
    soon(from, "after an alert");
    kr_str_drop(&got);
}

static void alerts_after(void) {
    kr_text_reserve(&woken.got, 1000);
    meet_start();
    for (int version = TLS1_2_VERSION; version <= TLS1_3_VERSION; version++) {
        static const uint8_t alerts[] = {0, 10, 20, 22, 40, 42, 45, 47, 48, 51, 70, 71, 80, 86, 90, 100, 109, 116, 120};
        for (size_t i = 0; i < sizeof(alerts); i++) {
            Hand h;
            KrTls* t = hand_start(&h, version);
            if (alerts[i] == 0) CHECK(SSL_shutdown(h.ssl) == 0, "goodbye");
            else SSL_send_fatal_alert(h.ssl, alerts[i]);
            KrStr bytes = hand_message(&h, lit(""));
            CHECK(bytes.len > 0, "an alert");
            hand_sends(&h, bytes.ptr, bytes.len);
            kr_str_drop(&bytes);
            int err = 0;
            if (alerts[i] != 0) {
                size_t n;
                KrStr got = {NULL, 0, 0};
                err = kr_tls_read(t, &got, 100, 20000, &n);
                CHECK(err != 0 && err != ETIMEDOUT, "an error");
            }
            alerts_then(t, err);
            hand_end(&h);
        }
    }
    meet_end();
    kr_str_drop(&woken.got);
    woken.got = (KrStr){NULL, 0, 0};
}

/* The server writes a lot and closes, and an alert from the visitor is still unread. The visitor has to get everything, and
 * then hear that it was all. */
enum { MUCH_BYTES = 4000000, MUCH_AT_ONCE = 4 };
static KrTlsServer* much_server;
static uint8_t* much;

typedef struct MuchVisitor {
    int fd;
    int version;
    size_t got;
    bool ended;
    pthread_t thread;
} MuchVisitor;

static void* much_visit(void* arg) {
    MuchVisitor* v = arg;
    static _Thread_local uint8_t part[65536];
    const uint8_t alert[] = {21, 3, 3, 0, 2, 2, 40};
    sigset_t pipe_only;
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_only, NULL);
    SSL_CTX* c = SSL_CTX_new(TLS_client_method());
    CHECK(c != NULL && SSL_CTX_set_max_proto_version(c, (uint16_t)v->version) == 1, "version");
    SSL* s = SSL_new(c);
    CHECK(s != NULL && SSL_set_fd(s, v->fd) == 1 && SSL_connect(s) == 1, "visitor");
    /* From here on only the bytes count, and not what they mean. */
    struct timeval limit = {5, 0};
    CHECK(setsockopt(v->fd, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof(limit)) == 0, "a limit");
    for (;;) {
        ssize_t n = read(v->fd, part, sizeof(part));
        if (n <= 0) {
            v->ended = n == 0;
            break;
        }
        if (v->got == 0) CHECK(write(v->fd, alert, sizeof(alert)) == sizeof(alert), "an alert");
        v->got += (size_t)n;
    }
    SSL_free(s);
    SSL_CTX_free(c);
    close(v->fd);
    return NULL;
}

static void much_serve(void* arg) {
    int fd = *(int*)arg;
    KrTls* t;
    IS(kr_tls_accept(much_server, &fd, 20000, &t), 0, "accept");
    IS(kr_tls_write(t, (KrStrView){much, MUCH_BYTES}, 20000), 0, "write a lot");
    kr_tls_close(&t);
}

static void alerts_much(void) {
    if (KR_SYS_MOST < 1000) return; /* it would take minutes */
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    IS(kr_tls_server(&cert, 1, lit(""), &much_server), 0, "server");
    much = calloc(1, MUCH_BYTES);
    CHECK(much != NULL, "memory");
    atomic_store(&pairs, ONLY_TCP);
    for (int i = 0; i < 60; i += MUCH_AT_ONCE) {
        MuchVisitor all[MUCH_AT_ONCE];
        for (int k = 0; k < MUCH_AT_ONCE; k++) {
            int fd;
            all[k] = (MuchVisitor){.version = k == 0 ? TLS1_3_VERSION : TLS1_2_VERSION};
            pair(&fd, &all[k].fd);
            CHECK(pthread_create(&all[k].thread, NULL, much_visit, &all[k]) == 0, "thread");
            kr_spawn(much_serve, &fd, sizeof(fd));
        }
        CHECK(kr_tasks_wait(60000), "the server has closed all");
        for (int k = 0; k < MUCH_AT_ONCE; k++) {
            pthread_join(all[k].thread, NULL);
            CHECK(all[k].ended, "the visitor hears that this was all");
            CHECK(all[k].got > MUCH_BYTES, "everything has arrived");
        }
    }
    atomic_store(&pairs, MIXED);
    free(much);
    kr_tls_server_drop(&much_server);
    drop_pem(&p);
}

static void* floods(void* arg) {
    static const uint8_t part[65536];
    sigset_t pipe_only;
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_only, NULL);
    while (write(*(int*)arg, part, sizeof(part)) > 0) {}
    return NULL;
}

/* Closing without any time left never waits: not for somebody who says nothing, and not for somebody who never stops. */
static void closes_at_once(void) {
    /* The fastest round of each kind has to be fast. The others can take longer, because a busy computer can stop this
     * program for a moment. */
    int64_t least[2] = {INT64_MAX, INT64_MAX};
    for (int i = 0; i < 20; i++) {
        int fd;
        int other;
        pthread_t thread;
        bool flood = i % 2 == 1;
        pair(&fd, &other);
        if (flood) {
            CHECK(pthread_create(&thread, NULL, floods, &other) == 0, "thread");
            kr_time_sleep_ms(5);
        }
        int64_t from = kr_time_timer_ns();
        kr_net_finish(&fd, 0);
        int64_t took = ms_since(from);
        if (took < least[flood]) least[flood] = took;
        CHECK(took < 15000, "at once");
        CHECK(fd == -1, "closed");
        if (flood) CHECK(pthread_join(thread, NULL) == 0, "join");
        close(other);
    }
    CHECK(least[0] < 1000 && least[1] < 1000, "at once");
}

/* A visitor who doesn't speak TLS. The start fails and gives back its handle, and the other handle can still answer. */
static void other_handle_goes_on(void) {
    Pem p = make("first", HOSTS);
    KrTlsCert cert = as_cert(&p);
    KrTlsServer* s;
    IS(kr_tls_server(&cert, 1, lit(""), &s), 0, "server");
    for (int i = 0; i < 8; i++) {
        int fd;
        int visitor;
        KrTls* t;
        const char asks[] = "GET / HTTP/1.1\r\n\r\n";
        const char answer[] = "HTTP/1.1 400 Use https\r\n\r\n";
        struct timeval limit = {30, 0}; /* otherwise the test would wait for ever if we didn't close */
        pair(&fd, &visitor);
        CHECK(setsockopt(visitor, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof(limit)) == 0, "a limit");
        int keeps = kr_net_share(fd);
        CHECK(keeps >= 0, "another handle");
        CHECK(write(visitor, asks, strlen(asks)) == (ssize_t)strlen(asks), "ask");
        CHECK(kr_tls_accept(s, &fd, 20000, &t) != 0 && t == NULL && fd == -1, "this is not TLS");
        IS(kr_net_write(keeps, lit(answer), 20000), 0, "the other handle can still write");
        kr_net_finish(&keeps, 0);
        char got[200];
        size_t len = 0;
        for (ssize_t n = 1; n > 0 && len < sizeof(got); len += n > 0 ? (size_t)n : 0) {
            n = read(visitor, got + len, sizeof(got) - len);
            CHECK(n >= 0, "no reset");
        }
        /* TLS may have said before that it doesn't understand this. */
        CHECK(len >= strlen(answer) && memcmp(got + len - strlen(answer), answer, strlen(answer)) == 0, "the answer");
        close(visitor);
    }
    kr_tls_server_drop(&s);
    drop_pem(&p);
}

static void texts(void) {
    for (int err = KR_ERR_TLS_OTHER_KEY; err <= KR_ERR_TLS_CUT; err++) {
        KrStr text = kr_tls_err_text(err);
        KrStr other = kr_err_text(-899);
        CHECK(text.len > 10 && (text.len != other.len || memcmp(text.ptr, other.ptr, text.len) != 0), "a text");
        kr_str_drop(&text);
        kr_str_drop(&other);
    }
    CHECK(kr_tls_err_kind(KR_ERR_TLS_CUT) == KR_KIND_CLOSED, "kind");
    CHECK(kr_tls_err_kind(KR_ERR_TLS_HOST) == KR_KIND_DENIED, "kind");
    CHECK(kr_tls_err_kind(ETIMEDOUT) == KR_KIND_TIMED_OUT, "the others too");
}

static int open_files(void) {
    int count = 0;
    for (int fd = 0; fd < 2000; fd++) count += fcntl(fd, F_GETFD) >= 0;
    return count;
}

static void waits_once(void* args) {
    int fd;
    memcpy(&fd, args, sizeof(fd));
    /* On a busy computer, the limit can be over before it really waits. */
    do CHECK(kr_net_wait(fd, 1) == ETIMEDOUT, "nothing");
    while (!kr_poll_is_open());
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    prepare();
    /* What the runtime itself needs, first. */
    int a;
    int b;
    pair(&a, &b);
    kr_spawn(waits_once, &a, sizeof(a));
    CHECK(kr_tasks_wait(20000), "a task");
    kr_net_close(&a);
    kr_net_close(&b);
    int before = open_files();

    if (strcmp(mode, "talks") == 0) both(talks);
    else if (strcmp(mode, "refuses") == 0) both(refuses);
    else if (strcmp(mode, "limits") == 0) both(limits);
    else if (strcmp(mode, "pieces") == 0) pieces();
    else if (strcmp(mode, "waits_outside") == 0) waits_outside();
    else if (strcmp(mode, "late") == 0) late_reports();
    else if (strcmp(mode, "now") == 0) asks_now();
    else if (strcmp(mode, "task_pieces") == 0) {
        void (*run)(void) = pieces;
        kr_spawn(in_task, &run, sizeof(run));
        CHECK(kr_tasks_wait(180000), "the task ends");
    } else if (strcmp(mode, "many") == 0) many();
    else if (strcmp(mode, "system") == 0) both(system_refuses);
    else if (strcmp(mode, "serve_talks") == 0) both(serve_talks);
    else if (strcmp(mode, "serve_hosts") == 0) both(serve_hosts);
    else if (strcmp(mode, "serve_alpn") == 0) both(serve_alpn);
    else if (strcmp(mode, "serve_certs") == 0) both(serve_certs);
    else if (strcmp(mode, "serve_refuses") == 0) both(serve_refuses);
    else if (strcmp(mode, "serve_pieces") == 0) both(serve_pieces);
    else if (strcmp(mode, "serve_stops") == 0) serve_stops();
    else if (strcmp(mode, "serve_many") == 0) serve_many();
    else if (strcmp(mode, "park_starts") == 0) park_starts();
    else if (strcmp(mode, "park_many") == 0) park_many();
    else if (strcmp(mode, "files") == 0) files();
    else if (strcmp(mode, "park_stops") == 0) park_stops();
    else if (strcmp(mode, "shared_both_ways") == 0) shared_both_ways();
    else if (strcmp(mode, "shared_writers") == 0) shared_writers();
    else if (strcmp(mode, "shared_keys") == 0) shared_keys();
    else if (strcmp(mode, "gathers") == 0) gathers();
    else if (strcmp(mode, "parts") == 0) parts();
    else if (strcmp(mode, "some") == 0) some();
    else if (strcmp(mode, "shared_ends") == 0) both(shared_ends);
    else if (strcmp(mode, "alerts") == 0) {
        both(alerts_start);
        both(alerts_middle);
        both(alerts_sealed);
        alerts_after();
        alerts_much();
        both(closes_at_once);
        both(other_handle_goes_on);
    } else if (strcmp(mode, "texts") == 0) texts();
#if defined(__APPLE__)
    else if (strcmp(mode, "system_many") == 0) system_many();
    else if (strcmp(mode, "system_late") == 0) both(system_late);
#else
    else if (strcmp(mode, "list_reader") == 0) list_reader();
    else if (strcmp(mode, "list_edits") == 0) list_edits();
    else if (strcmp(mode, "list_long") == 0 || strcmp(mode, "list_other") == 0) list_long(mode);
    else if (strcmp(mode, "list_spelling") == 0) list_long(mode);
    else if (strcmp(mode, "list_refuses") == 0 || strcmp(mode, "list_at_once") == 0) list_long(mode);
    else if (strncmp(mode, "list_", 5) == 0) list(mode);
#endif
    else CHECK(false, "a mode");
    clean_up();
    if (strncmp(mode, "system", 6) != 0) IS(open_files(), before, "a file was left open");
    return 0;
}
