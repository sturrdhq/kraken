/* Tests for `std/tls`. The other side is a server in this program, which uses AWS-LC directly on
 * threads of its own, or bytes that are wrong on purpose. */
#define KR_TASKS 1
#include "kraken_rt.h"
#include "text.h"
#include "sys.h"
#include "clock.h"
#include "sync.h"
#include "net.h"
/* The compiler compares the declarations in tls.h with these. */
#include <openssl/err.h>
#include <openssl/pem.h>
#include <openssl/pool.h>
#include <openssl/rand.h>
#include <openssl/ssl.h>
#if defined(__APPLE__)
#include <Security/Security.h>
#endif
#include "tls.h"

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

/* A new connection. `a` is for tls.h. `b` is an ordinary one, where only the thread waits. */
static void pair(int* a, int* b) {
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
    t->seen = kr_net_seen(t->fd, false);
    t->asked = true;
    IS(kr_tls_wait(t, KR_SSL_ERROR_WANT_READ, kr_time_limit(0)), ETIMEDOUT, "too late");
    t->asked = false;
    IS(kr_tls_wait(t, KR_SSL_ERROR_WANT_READ, kr_time_limit(0)), 0, "but it looks at least once");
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
    struct linger now = {1, 0};
    setsockopt(s.fd, SOL_SOCKET, SO_LINGER, &now, sizeof(now));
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
    r[0] = (Relay){near, far, step, SIZE_MAX, 0, 0, s->thread};
    r[1] = (Relay){far, near, step, most, ms, 0, s->thread};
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
        int err = kr_tls_client(&fd, lit("kraken.test"), lit(""), NULL, i == 0 ? -1 : 60000, &t);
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
    IS(kr_tls_client(&fd, lit("kraken.test"), lit(""), NULL, 60000, &t), KR_ERR_TLS_ISSUER, "refused");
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
        int err = kr_tls_client(&fd, lit("kraken.test"), lit(""), NULL, ms, &t);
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
        IS(kr_tls_client(&fd, lit("kraken.test"), lit(""), NULL, 20000, &t), want, mode);
        if (t != NULL) echo(t, 100);
        kr_tls_finish(&t, 20000);
        ended(&s);
        fd = start(&s, with, ECHOES);
        if (want == 0) {
            IS(kr_tls_client(&fd, lit("kraken.example"), lit(""), NULL, 20000, &t), KR_ERR_TLS_HOST, "host");
        }
        kr_net_close(&fd);
        ended(&s);
    }
    kr_str_drop(&pem);
    SSL_CTX_free(with);
}
#endif

/* ---- texts ---- */

static void texts(void) {
    for (int err = KR_ERR_TLS_BROKEN; err <= KR_ERR_TLS_CUT; err++) {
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
    else if (strcmp(mode, "task_pieces") == 0) {
        void (*run)(void) = pieces;
        kr_spawn(in_task, &run, sizeof(run));
        CHECK(kr_tasks_wait(180000), "the task ends");
    } else if (strcmp(mode, "many") == 0) many();
    else if (strcmp(mode, "system") == 0) both(system_refuses);
    else if (strcmp(mode, "texts") == 0) texts();
#if defined(__APPLE__)
    else if (strcmp(mode, "system_many") == 0) system_many();
    else if (strcmp(mode, "system_late") == 0) both(system_late);
#else
    else if (strncmp(mode, "list_", 5) == 0) list(mode);
#endif
    else CHECK(false, "a mode");
    clean_up();
    if (strncmp(mode, "system", 6) != 0) IS(open_files(), before, "a file was left open");
    return 0;
}
