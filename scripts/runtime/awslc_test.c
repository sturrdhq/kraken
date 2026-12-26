/* Tests that AWS-LC was built correctly on this system: that its code for this processor
 * calculates the right results, that both sides of a connection understand each other, and
 * that it refuses the wrong ones. The tests of AWS-LC itself are not in our copy.
 *
 * Both sides are in this program and there is no network. The certificates are made here. */
#include <openssl/aead.h>
#include <openssl/digest.h>
#include <openssl/err.h>
#include <openssl/rand.h>
#include <openssl/rsa.h>
#include <openssl/ssl.h>
#include <openssl/x509v3.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#if defined(__APPLE__)
#include <malloc/malloc.h>
#else
#include <malloc.h>
#endif

#define CHECK(ok, what)                                                          \
    do {                                                                         \
        if (!(ok)) {                                                             \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);           \
            ERR_print_errors_fp(stderr);                                         \
            exit(1);                                                             \
        }                                                                        \
    } while (0)

/* ---- hashes ---- */

static void digest_is(const EVP_MD* md, const char* text, const char* want) {
    uint8_t got[EVP_MAX_MD_SIZE];
    unsigned len;
    char hex[2 * EVP_MAX_MD_SIZE + 1];
    CHECK(EVP_Digest(text, strlen(text), got, &len, md, NULL) == 1, "digest");
    for (unsigned i = 0; i < len; i++) snprintf(hex + 2 * i, 3, "%02x", got[i]);
    CHECK(strcmp(hex, want) == 0, want);
}

/* The library has known answers for everything that a connection needs, and compares them. */
static void answers(void) {
    CHECK(BORINGSSL_self_test() == 1, "the known answers of the library");
    digest_is(EVP_sha256(), "abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    digest_is(EVP_sha384(), "abc",
              "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed"
              "8086072ba1e7cc2358baeca134c825a7");
    digest_is(EVP_sha3_256(), "abc", "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532");

    /* What is packed can be unpacked, at every length, and not if one bit is different. */
    const EVP_AEAD* aeads[] = {EVP_aead_aes_128_gcm(), EVP_aead_aes_256_gcm(), EVP_aead_chacha20_poly1305()};
    static uint8_t plain[2000];
    static uint8_t packed[2100];
    static uint8_t back[2100];
    uint8_t key[32];
    uint8_t nonce[12];
    CHECK(RAND_bytes(plain, sizeof(plain)) && RAND_bytes(key, 32) && RAND_bytes(nonce, 12), "random");
    for (size_t a = 0; a < 3; a++) {
        EVP_AEAD_CTX c;
        CHECK(EVP_AEAD_CTX_init(&c, aeads[a], key, EVP_AEAD_key_length(aeads[a]), 16, NULL), "key");
        for (size_t len = 0; len < sizeof(plain); len += len < 300 ? 1 : 97) {
            size_t n;
            size_t m;
            CHECK(EVP_AEAD_CTX_seal(&c, packed, &n, sizeof(packed), nonce, 12, plain, len, key, 5), "seal");
            CHECK(n == len + 16, "the length");
            CHECK(EVP_AEAD_CTX_open(&c, back, &m, sizeof(back), nonce, 12, packed, n, key, 5), "open");
            CHECK(m == len && memcmp(back, plain, len) == 0, "the same bytes");
            packed[len / 2] ^= 1;
            CHECK(!EVP_AEAD_CTX_open(&c, back, &m, sizeof(back), nonce, 12, packed, n, key, 5), "changed");
        }
        EVP_AEAD_CTX_cleanup(&c);
    }
    ERR_clear_error();
}

/* ---- Certificates ---- */

static EVP_PKEY* new_key(bool rsa) {
    EVP_PKEY* key = NULL;
    EVP_PKEY_CTX* c = EVP_PKEY_CTX_new_id(rsa ? EVP_PKEY_RSA : EVP_PKEY_EC, NULL);
    CHECK(c != NULL && EVP_PKEY_keygen_init(c) == 1, "key");
    if (rsa) CHECK(EVP_PKEY_CTX_set_rsa_keygen_bits(c, 2048) == 1, "bits");
    else CHECK(EVP_PKEY_CTX_set_ec_paramgen_curve_nid(c, NID_X9_62_prime256v1) == 1, "curve");
    CHECK(EVP_PKEY_keygen(c, &key) == 1, "a new key");
    EVP_PKEY_CTX_free(c);
    return key;
}

static void extend(X509* x, int nid, const char* value) {
    X509_EXTENSION* e = X509V3_EXT_conf_nid(NULL, NULL, nid, value);
    CHECK(e != NULL && X509_add_ext(x, e, -1) == 1, value);
    X509_EXTENSION_free(e);
}

/* `days` can be negative, then it is not valid any more. Without `by` it signs itself. */
static X509* new_cert(const char* name, const char* hosts, int days, EVP_PKEY* key, X509* by, EVP_PKEY* by_key) {
    X509* x = X509_new();
    CHECK(x != NULL && X509_set_version(x, X509_VERSION_3) == 1, "certificate");
    CHECK(ASN1_INTEGER_set(X509_get_serialNumber(x), by != NULL ? 2 : 1) == 1, "number");
    CHECK(X509_gmtime_adj(X509_getm_notBefore(x), -100L * 86400) != NULL, "from");
    CHECK(X509_gmtime_adj(X509_getm_notAfter(x), days * 86400L) != NULL, "to");
    X509_NAME* n = X509_get_subject_name(x);
    CHECK(X509_NAME_add_entry_by_txt(n, "CN", MBSTRING_ASC, (const uint8_t*)name, -1, -1, 0) == 1, "name");
    CHECK(X509_set_issuer_name(x, by != NULL ? X509_get_subject_name(by) : n) == 1, "issuer");
    CHECK(X509_set_pubkey(x, key) == 1, "public key");
    extend(x, NID_basic_constraints, hosts == NULL ? "critical,CA:TRUE" : "critical,CA:FALSE");
    if (hosts != NULL) extend(x, NID_subject_alt_name, hosts);
    CHECK(X509_sign(x, by_key != NULL ? by_key : key, EVP_sha256()) > 0, "signature");
    return x;
}

/* ---- Connections ---- */

#define HOSTS "DNS:kraken.test,DNS:*.kraken.test,IP:127.0.0.1"

typedef struct Side {
    EVP_PKEY* root_key;
    X509* root;
    SSL_CTX* server;
    SSL_CTX* client;
} Side;

static int choose(SSL* s, const uint8_t** out, uint8_t* n, const uint8_t* in, unsigned in_n, void* arg) {
    (void)s;
    (void)arg;
    static const uint8_t ours[] = "\x08http/1.1";
    int won = SSL_select_next_proto((uint8_t**)out, n, ours, 9, in, in_n);
    return won == OPENSSL_NPN_NEGOTIATED ? SSL_TLSEXT_ERR_OK : SSL_TLSEXT_ERR_NOACK;
}

static Side new_side(bool rsa, int days) {
    Side s;
    s.root_key = new_key(false);
    s.root = new_cert("Test root", NULL, 100, s.root_key, NULL, NULL);
    EVP_PKEY* key = new_key(rsa);
    X509* cert = new_cert("Test server", HOSTS, days, key, s.root, s.root_key);
    s.server = SSL_CTX_new(TLS_server_method());
    s.client = SSL_CTX_new(TLS_client_method());
    CHECK(s.server != NULL && s.client != NULL, "settings");
    CHECK(SSL_CTX_use_certificate(s.server, cert) == 1 && SSL_CTX_use_PrivateKey(s.server, key) == 1, "use");
    SSL_CTX_set_alpn_select_cb(s.server, choose, NULL);
    CHECK(X509_STORE_add_cert(SSL_CTX_get_cert_store(s.client), s.root) == 1, "trust");
    SSL_CTX_set_verify(s.client, SSL_VERIFY_PEER, NULL);
    CHECK(SSL_CTX_set_alpn_protos(s.client, (const uint8_t*)"\x08http/1.1", 9) == 0, "alpn");
    X509_free(cert);
    EVP_PKEY_free(key);
    return s;
}

static void end_side(Side* s) {
    SSL_CTX_free(s->server);
    SSL_CTX_free(s->client);
    X509_free(s->root);
    EVP_PKEY_free(s->root_key);
}

typedef struct Pair {
    SSL* server;
    SSL* client;
} Pair;

static Pair new_pair(const Side* s, const char* host) {
    Pair p = {SSL_new(s->server), SSL_new(s->client)};
    BIO* a;
    BIO* b;
    CHECK(p.server != NULL && p.client != NULL && BIO_new_bio_pair(&a, 0, &b, 0) == 1, "pair");
    SSL_set_bio(p.server, a, a);
    SSL_set_bio(p.client, b, b);
    SSL_set_accept_state(p.server);
    SSL_set_connect_state(p.client);
    CHECK(SSL_set1_host(p.client, host) == 1 && SSL_set_tlsext_host_name(p.client, host) == 1, "host");
    return p;
}

static void end_pair(Pair* p) {
    SSL_free(p->server);
    SSL_free(p->client);
}

/* True once this side is ready. */
static bool step(SSL* s, bool* failed) {
    int got = SSL_do_handshake(s);
    int err = SSL_get_error(s, got);
    if (got != 1 && err != SSL_ERROR_WANT_READ && err != SSL_ERROR_WANT_WRITE) *failed = true;
    return got == 1;
}

/* Returns X509_V_OK, or why the client refuses the certificate. */
static long meet(Pair* p) {
    for (int i = 0; i < 100; i++) {
        bool failed = false;
        bool client = step(p->client, &failed);
        if (failed) {
            long why = SSL_get_verify_result(p->client);
            CHECK(why != X509_V_OK, "it only fails because of the certificate");
            ERR_clear_error();
            return why;
        }
        bool server = step(p->server, &failed);
        CHECK(!failed, "the server");
        if (client && server) return X509_V_OK;
    }
    CHECK(false, "it never ends");
    return -1;
}

/* Sends random bytes and compares what arrives. */
static void send_all(SSL* from, SSL* to, size_t len) {
    uint8_t* out = malloc(len);
    uint8_t* in = malloc(len);
    CHECK(out != NULL && in != NULL && RAND_bytes(out, len) == 1, "random");
    size_t sent = 0;
    size_t got = 0;
    while (got < len) {
        size_t before = sent + got;
        if (sent < len) {
            int n = SSL_write(from, out + sent, (int)(len - sent < 16384 ? len - sent : 16384));
            if (n > 0) sent += (size_t)n;
            else CHECK(SSL_get_error(from, n) == SSL_ERROR_WANT_WRITE, "write");
        }
        int n = SSL_read(to, in + got, (int)(len - got));
        if (n > 0) got += (size_t)n;
        else CHECK(SSL_get_error(to, n) == SSL_ERROR_WANT_READ, "read");
        /* A full pair of BIOs can need another look on one side. */
        if (sent + got == before) CHECK(BIO_ctrl_pending(SSL_get_rbio(to)) > 0, "it goes on");
    }
    CHECK(memcmp(in, out, len) == 0, "the same bytes");
    free(in);
    free(out);
}

static void talk(Pair* p, size_t len) {
    send_all(p->client, p->server, len);
    send_all(p->server, p->client, len);
    uint8_t byte;
    CHECK(SSL_shutdown(p->client) == 0, "the end");
    int n = SSL_read(p->server, &byte, 1);
    CHECK(n == 0 && SSL_get_error(p->server, n) == SSL_ERROR_ZERO_RETURN, "a clean end");
}

static void handshakes(void) {
    static const char* const groups[] = {"X25519MLKEM768", "X25519", "P-256", "P-384"};
    static const char* const old[] = {"AES128-GCM-SHA256", "AES256-GCM-SHA384", "CHACHA20-POLY1305"};
    for (int rsa = 0; rsa < 2; rsa++) {
        Side s = new_side(rsa == 1, 10);
        for (size_t g = 0; g < 4; g++) {
            CHECK(SSL_CTX_set1_groups_list(s.client, groups[g]) == 1, groups[g]);
            CHECK(SSL_CTX_set1_groups_list(s.server, groups[g]) == 1, groups[g]);
            Pair p = new_pair(&s, "kraken.test");
            CHECK(meet(&p) == X509_V_OK, groups[g]);
            CHECK(SSL_version(p.client) == TLS1_3_VERSION, "TLS 1.3");
            CHECK(strcmp(SSL_get_curve_name(SSL_get_curve_id(p.client)), groups[g]) == 0, "the group");
            const uint8_t* name;
            unsigned len;
            SSL_get0_alpn_selected(p.client, &name, &len);
            CHECK(len == 8 && memcmp(name, "http/1.1", 8) == 0, "the protocol");
            talk(&p, g == 0 ? 1000000 : 5000);
            end_pair(&p);
        }
        CHECK(SSL_CTX_set1_groups_list(s.client, "X25519:P-256") == 1, "groups");
        CHECK(SSL_CTX_set1_groups_list(s.server, "X25519:P-256") == 1, "groups");
        CHECK(SSL_CTX_set_max_proto_version(s.client, TLS1_2_VERSION) == 1, "TLS 1.2");
        for (size_t c = 0; c < 3; c++) {
            char full[80];
            snprintf(full, sizeof(full), "ECDHE-%s-%s", rsa == 1 ? "RSA" : "ECDSA", old[c]);
            CHECK(SSL_CTX_set_strict_cipher_list(s.client, full) == 1, full);
            Pair p = new_pair(&s, "www.kraken.test");
            CHECK(meet(&p) == X509_V_OK && SSL_version(p.client) == TLS1_2_VERSION, full);
            CHECK(strcmp(SSL_get_cipher_name(p.client), full) == 0, "the cipher");
            talk(&p, 100000);
            end_pair(&p);
        }
        end_side(&s);
    }
}

static long refused(const Side* server, const Side* client, const char* host) {
    Side both = {NULL, NULL, server->server, client->client};
    Pair p = new_pair(&both, host);
    long why = meet(&p);
    end_pair(&p);
    return why;
}

static void refuses(void) {
    Side good = new_side(false, 10);
    Side other = new_side(false, 10);
    Side old = new_side(false, -1);
    CHECK(refused(&good, &good, "a.kraken.test") == X509_V_OK, "a good one");
    CHECK(refused(&good, &good, "kraken.example") == X509_V_ERR_HOSTNAME_MISMATCH, "the wrong host");
    CHECK(refused(&good, &good, "a.b.kraken.test") == X509_V_ERR_HOSTNAME_MISMATCH, "`*` is one part");
    CHECK(refused(&good, &other, "kraken.test") == X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY ||
              refused(&good, &other, "kraken.test") == X509_V_ERR_CERT_SIGNATURE_FAILURE,
          "nobody knows who signed it");
    CHECK(refused(&old, &old, "kraken.test") == X509_V_ERR_CERT_HAS_EXPIRED, "too old");
    end_side(&good);
    end_side(&other);
    end_side(&old);
}

/* ---- threads ---- */

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define COUNTS_ALL 1
#endif
#endif

static size_t used(void) {
#if defined(COUNTS_ALL)
    return 0; /* its number also has the memory that is free again */
#elif defined(__APPLE__)
    malloc_statistics_t m;
    malloc_zone_statistics(NULL, &m);
    return m.size_in_use;
#else
    return mallinfo2().uordblks;
#endif
}

/* An error stays in a list that belongs to the thread, until somebody reads it. */
static void* leaves_errors(void* arg) {
    (void)arg;
    for (int i = 0; i < 20; i++) {
        SSL_CTX* c = SSL_CTX_new(TLS_server_method());
        CHECK(c != NULL && SSL_CTX_set_strict_cipher_list(c, "no such cipher") == 0, "an error");
        SSL_CTX_free(c);
    }
    CHECK(ERR_peek_error() != 0, "it is there");
    ERR_add_error_data(1, "a longer text, which needs its own memory as well");
    return NULL;
}

/* Kraken's threads end when there is nothing to do, so nothing of a thread may stay. With
 * AddressSanitizer, that itself checks this at the end, on Linux. */
static void ends(void) {
    size_t before = 0;
    for (int i = 0; i < 1100; i++) {
        pthread_t t;
        CHECK(pthread_create(&t, NULL, leaves_errors, NULL) == 0 && pthread_join(t, NULL) == 0, "thread");
        if (i == 99) before = used();
    }
    size_t after = used();
    if (after > before + 100000) fprintf(stderr, "%zu bytes more\n", after - before);
    CHECK(after <= before + 100000, "the memory of a thread is free after its end");
}

static void* meets_often(void* arg) {
    for (int i = 0; i < 20; i++) {
        Pair p = new_pair(arg, i % 5 == 4 ? "kraken.example" : "kraken.test");
        CHECK((meet(&p) == X509_V_OK) == (i % 5 != 4), "handshake");
        if (i % 5 != 4) talk(&p, 3000);
        end_pair(&p);
    }
    return NULL;
}

/* Many threads use the same settings, as in a server. */
static void shared(void) {
    Side s = new_side(false, 10);
    pthread_t t[8];
    for (int i = 0; i < 8; i++) CHECK(pthread_create(&t[i], NULL, meets_often, &s) == 0, "thread");
    for (int i = 0; i < 8; i++) pthread_join(t[i], NULL);
    end_side(&s);
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "answers") == 0) answers();
    else if (strcmp(mode, "handshakes") == 0) handshakes();
    else if (strcmp(mode, "refuses") == 0) refuses();
    else if (strcmp(mode, "ends") == 0) ends();
    else if (strcmp(mode, "shared") == 0) shared();
    else CHECK(false, "a mode");
    return 0;
}
