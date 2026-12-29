/* ============================================================================
 * std/tls: encrypted connections, for https and others
 *
 * Needs KRAKEN_RUNTIME_H, text.h, sys.h, clock.h, sync.h and net.h before it. The program has
 * to be linked with AWS-LC (see awslc.rs).
 *
 * Errors
 * - A function that can fail returns an `int` like the ones in sys.h. Ask `kr_tls_err_kind`
 *   and `kr_tls_err_text` about it, which also know the others.
 *
 * Safety
 * - A client always checks who the other side is: whether somebody trusted has signed its
 *   certificate, whether it is still valid, and whether it is for this host. Nothing turns
 *   that off. On macOS the system decides, on Linux AWS-LC with the list of the system.
 * - Only TLS 1.2 and 1.3.
 * - A server does not start with a key that belongs to another certificate, and never asks for the
 *   password of a key. New certificates only count if all of them are good.
 * - If a connection ends without a goodbye, reading returns KR_ERR_TLS_CUT. Somebody could
 *   have cut it, so what has arrived may not be everything.
 *
 * Tasks
 * - Only the task waits, as in net.h.
 * - Two tasks can use one connection, one to read and one to write. Each of them needs an owner
 *   of its own, see `kr_tls_share`.
 * ============================================================================ */
#ifndef KR_STD_TLS
#define KR_STD_TLS

#if !defined(KR_STD_NET)
#error "net.h has to come before tls.h"
#endif

/* ---- From AWS-LC ----
 *
 * Only what this file uses. A test compares it with the real one. */

typedef struct ssl_st SSL;
typedef struct ssl_ctx_st SSL_CTX;
typedef struct ssl_method_st SSL_METHOD;
typedef struct bio_st BIO;
typedef struct bio_method_st BIO_METHOD;
typedef struct x509_st X509;
typedef struct x509_store_st X509_STORE;
typedef struct x509_store_ctx_st X509_STORE_CTX;
typedef struct X509_VERIFY_PARAM_st X509_VERIFY_PARAM;
typedef struct evp_pkey_st EVP_PKEY;
typedef struct asn1_string_st ASN1_STRING;
typedef struct GENERAL_NAME_st GENERAL_NAME;
typedef struct stack_st OPENSSL_STACK;
struct stack_st_GENERAL_NAME;

const SSL_METHOD* TLS_client_method(void);
const SSL_METHOD* TLS_server_method(void);
SSL_CTX* SSL_CTX_new(const SSL_METHOD*);
void SSL_CTX_free(SSL_CTX*);
int SSL_CTX_set_min_proto_version(SSL_CTX*, uint16_t);
uint32_t SSL_CTX_set_mode(SSL_CTX*, uint32_t);
int SSL_CTX_set_session_cache_mode(SSL_CTX*, int);
int SSL_CTX_set_read_ahead(SSL_CTX*, int);
int SSL_CTX_set_default_read_buffer_len(SSL_CTX*, size_t);
int SSL_set_default_read_buffer_len(SSL*, size_t);
void SSL_CTX_set_verify(SSL_CTX*, int, int (*)(int, X509_STORE_CTX*));
X509_STORE* SSL_CTX_get_cert_store(const SSL_CTX*);
X509_VERIFY_PARAM* SSL_CTX_get0_param(SSL_CTX*);
int SSL_CTX_use_certificate(SSL_CTX*, X509*);
int SSL_CTX_add0_chain_cert(SSL_CTX*, X509*);
int SSL_CTX_use_PrivateKey(SSL_CTX*, EVP_PKEY*);
int SSL_CTX_check_private_key(const SSL_CTX*);
X509* SSL_CTX_get0_certificate(const SSL_CTX*);
int SSL_CTX_set_tlsext_servername_callback(SSL_CTX*, int (*)(SSL*, int*, void*));
int SSL_CTX_set_tlsext_servername_arg(SSL_CTX*, void*);
void SSL_CTX_set_alpn_select_cb(SSL_CTX*,
                                int (*)(SSL*, const uint8_t**, uint8_t*, const uint8_t*, unsigned, void*), void*);

SSL* SSL_new(SSL_CTX*);
void SSL_free(SSL*);
void SSL_set_bio(SSL*, BIO*, BIO*);
void SSL_set_connect_state(SSL*);
void SSL_set_accept_state(SSL*);
SSL_CTX* SSL_set_SSL_CTX(SSL*, SSL_CTX*);
const char* SSL_get_servername(const SSL*, int);
int SSL_set1_host(SSL*, const char*);
int SSL_set_tlsext_host_name(SSL*, const char*);
int SSL_set_alpn_protos(SSL*, const uint8_t*, size_t);
void SSL_get0_alpn_selected(const SSL*, const uint8_t**, unsigned*);
X509_VERIFY_PARAM* SSL_get0_param(SSL*);
long SSL_get_verify_result(const SSL*);
int SSL_do_handshake(SSL*);
int SSL_read(SSL*, void*, int);
int SSL_peek(SSL*, void*, int);
int SSL_write(SSL*, const void*, int);
int SSL_shutdown(SSL*);
int SSL_get_error(const SSL*, int);

BIO_METHOD* BIO_meth_new(int, const char*);
int BIO_meth_set_read(BIO_METHOD*, int (*)(BIO*, char*, int));
int BIO_meth_set_write(BIO_METHOD*, int (*)(BIO*, const char*, int));
int BIO_meth_set_ctrl(BIO_METHOD*, long (*)(BIO*, int, long, void*));
int BIO_get_new_index(void);
BIO* BIO_new(const BIO_METHOD*);
BIO* BIO_new_mem_buf(const void*, ptrdiff_t);
int BIO_free(BIO*);
void BIO_set_data(BIO*, void*);
void* BIO_get_data(BIO*);
void BIO_set_init(BIO*, int);
void BIO_set_retry_read(BIO*);
void BIO_set_retry_write(BIO*);
void BIO_clear_retry_flags(BIO*);

void ERR_clear_error(void);
uint32_t ERR_get_error(void);
uint32_t ERR_peek_last_error(void);

X509* PEM_read_bio_X509(BIO*, X509**, int (*)(char*, int, int, void*), void*);
void X509_free(X509*);
void* X509_get_ext_d2i(const X509*, int, int*, int*);
void* GENERAL_NAME_get0_value(const GENERAL_NAME*, int*);
void GENERAL_NAMES_free(struct stack_st_GENERAL_NAME*);
const unsigned char* ASN1_STRING_get0_data(const ASN1_STRING*);
int ASN1_STRING_length(const ASN1_STRING*);
size_t OPENSSL_sk_num(const OPENSSL_STACK*);
void* OPENSSL_sk_value(const OPENSSL_STACK*, size_t);
EVP_PKEY* PEM_read_bio_PrivateKey(BIO*, EVP_PKEY**, int (*)(char*, int, int, void*), void*);
void EVP_PKEY_free(EVP_PKEY*);
int X509_STORE_add_cert(X509_STORE*, X509*);
int X509_STORE_load_locations(X509_STORE*, const char*, const char*);
int X509_VERIFY_PARAM_set1_ip(X509_VERIFY_PARAM*, const uint8_t*, size_t);
void X509_VERIFY_PARAM_set_hostflags(X509_VERIFY_PARAM*, unsigned);
int X509_VERIFY_PARAM_set_flags(X509_VERIFY_PARAM*, unsigned long);

enum {
    KR_TLS1_2_VERSION = 0x0303,

    KR_SSL_VERIFY_PEER = 1,
    KR_SSL_SESS_CACHE_OFF = 0,
    KR_SSL_MODE_ENABLE_PARTIAL_WRITE = 1,
    KR_SSL_MODE_ACCEPT_MOVING_WRITE_BUFFER = 2,

    KR_SSL_ERROR_NONE = 0,
    KR_SSL_ERROR_WANT_READ = 2,
    KR_SSL_ERROR_WANT_WRITE = 3,
    KR_SSL_ERROR_ZERO_RETURN = 6,
    KR_SSL_ERROR_WANT_CERTIFICATE_VERIFY = 16,

    KR_SSL_AD_CERTIFICATE_EXPIRED = 45,
    KR_SSL_AD_CERTIFICATE_UNKNOWN = 46,
    KR_SSL_AD_UNKNOWN_CA = 48,

    KR_SSL_TLSEXT_ERR_OK = 0,
    KR_SSL_TLSEXT_ERR_ALERT_FATAL = 2,
    KR_TLSEXT_NAMETYPE_host_name = 0,

    KR_BIO_CTRL_FLUSH = 11,
    KR_BIO_TYPE_SOURCE_SINK = 0x0400,

    KR_ERR_LIB_PEM = 9,
    KR_ERR_LIB_SSL = 16,
    KR_PEM_R_NO_START_LINE = 110,

    KR_SSL_R_CERTIFICATE_VERIFY_FAILED = 125,
    KR_SSL_R_HTTPS_PROXY_REQUEST = 155,
    KR_SSL_R_HTTP_REQUEST = 156,
    KR_SSL_R_NO_SHARED_CIPHER = 184,
    KR_SSL_R_UNSUPPORTED_PROTOCOL = 240,
    KR_SSL_R_WRONG_VERSION_NUMBER = 247,
    KR_SSL_R_NO_COMMON_SIGNATURE_ALGORITHMS = 253,
    KR_SSL_R_NO_SHARED_GROUP = 266,
    KR_SSL_R_NO_APPLICATION_PROTOCOL = 307,
    KR_SSL_R_SSLV3_ALERT_HANDSHAKE_FAILURE = 1040,
    KR_SSL_R_TLSV1_ALERT_PROTOCOL_VERSION = 1070,
    KR_SSL_R_TLSV1_ALERT_INSUFFICIENT_SECURITY = 1071,
    KR_SSL_R_TLSV1_ALERT_NO_APPLICATION_PROTOCOL = 1120,

    KR_NID_subject_alt_name = 85,
    KR_GEN_DNS = 2,

    KR_X509_V_FLAG_PARTIAL_CHAIN = 0x80000,
    KR_X509_CHECK_FLAG_NEVER_CHECK_SUBJECT = 0x20,

    KR_X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT = 2,
    KR_X509_V_ERR_CERT_NOT_YET_VALID = 9,
    KR_X509_V_ERR_CERT_HAS_EXPIRED = 10,
    KR_X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT = 18,
    KR_X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN = 19,
    KR_X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY = 20,
    KR_X509_V_ERR_UNABLE_TO_VERIFY_LEAF_SIGNATURE = 21,
    KR_X509_V_ERR_CERT_UNTRUSTED = 27,
    KR_X509_V_ERR_HOSTNAME_MISMATCH = 62,
    KR_X509_V_ERR_IP_ADDRESS_MISMATCH = 64,
};

#if defined(__APPLE__)
typedef struct crypto_buffer_st CRYPTO_BUFFER;
#if !defined(OPENSSL_HEADER_SSL_H) /* a test has the real ones */
enum ssl_verify_result_t { ssl_verify_ok, ssl_verify_invalid, ssl_verify_retry };
#endif

void SSL_CTX_set_custom_verify(SSL_CTX*, int, enum ssl_verify_result_t (*)(SSL*, uint8_t*));
const struct stack_st_CRYPTO_BUFFER* SSL_get0_peer_certificates(const SSL*);
BIO* SSL_get_rbio(const SSL*);
const uint8_t* CRYPTO_BUFFER_data(const CRYPTO_BUFFER*);
size_t CRYPTO_BUFFER_len(const CRYPTO_BUFFER*);
#endif

#if !defined(__APPLE__)
typedef struct X509_name_st X509_NAME;
struct stack_st_X509;

void SSL_CTX_set_cert_verify_callback(SSL_CTX*, int (*)(X509_STORE_CTX*, void*), void*);
X509* d2i_X509(X509**, const uint8_t**, long);
X509_NAME* X509_get_subject_name(const X509*);
X509_NAME* X509_get_issuer_name(const X509*);
int X509_NAME_get0_der(X509_NAME*, const uint8_t**, size_t*);
int X509_verify_cert(X509_STORE_CTX*);
X509_STORE_CTX* X509_STORE_CTX_new(void);
int X509_STORE_CTX_init(X509_STORE_CTX*, X509_STORE*, X509*, struct stack_st_X509*);
void X509_STORE_CTX_free(X509_STORE_CTX*);
X509* X509_STORE_CTX_get0_cert(X509_STORE_CTX*);
struct stack_st_X509* X509_STORE_CTX_get0_untrusted(X509_STORE_CTX*);
X509_VERIFY_PARAM* X509_STORE_CTX_get0_param(X509_STORE_CTX*);
int X509_VERIFY_PARAM_set1(X509_VERIFY_PARAM*, const X509_VERIFY_PARAM*);
int X509_STORE_CTX_get_error(X509_STORE_CTX*);
void X509_STORE_CTX_set_error(X509_STORE_CTX*, int);
#endif

/* ---- End of AWS-LC ---- */

/* ---- Errors ---- */

#define KR_ERR_TLS_CUT (-801)      /* it ended without a goodbye */
#define KR_ERR_TLS_NOT_TLS (-802)  /* the other side speaks something else */
#define KR_ERR_TLS_VERSION (-803)  /* the two sides have no version or cipher in common */
#define KR_ERR_TLS_ISSUER (-804)   /* nobody trusted has signed the certificate */
#define KR_ERR_TLS_EXPIRED (-805)  /* the certificate is too old, or not valid yet */
#define KR_ERR_TLS_HOST (-806)     /* the certificate is for another host */
#define KR_ERR_TLS_CERT (-807)     /* something else is wrong with the certificate */
#define KR_ERR_TLS_NO_LIST (-808)  /* this computer has no list of trusted certificates */
#define KR_ERR_TLS_BAD_LIST (-809) /* the text is no list of certificates */
#define KR_ERR_TLS_BROKEN (-810)   /* the other side broke the rules of TLS, or has refused */
#define KR_ERR_TLS_PROTOCOL (-811) /* no protocol in common for what comes inside (ALPN) */
#define KR_ERR_TLS_BAD_CERT (-812) /* for a server: the text is no certificate */
#define KR_ERR_TLS_BAD_KEY (-813)  /* the text is no private key, or it has a password */
#define KR_ERR_TLS_OTHER_KEY (-814) /* the key belongs to another certificate */

KR_UNUSED static KrErrKind kr_tls_err_kind(int err) {
    switch (err) {
    case KR_ERR_TLS_CUT: return KR_KIND_CLOSED;
    case KR_ERR_TLS_ISSUER:
    case KR_ERR_TLS_EXPIRED:
    case KR_ERR_TLS_HOST:
    case KR_ERR_TLS_CERT: return KR_KIND_DENIED;
    case KR_ERR_TLS_NO_LIST: return KR_KIND_NOT_FOUND;
    default: return kr_err_kind(err);
    }
}

KR_UNUSED static KrStr kr_tls_err_text(int err) {
    const char* text;
    switch (err) {
    case KR_ERR_TLS_CUT: text = "The connection was cut off before its end"; break;
    case KR_ERR_TLS_NOT_TLS: text = "The other side does not use TLS"; break;
    case KR_ERR_TLS_VERSION: text = "The other side has no version or cipher of TLS in common with us"; break;
    case KR_ERR_TLS_ISSUER: text = "Nobody we trust has signed the certificate"; break;
    case KR_ERR_TLS_EXPIRED: text = "The certificate has expired or is not valid yet"; break;
    case KR_ERR_TLS_HOST: text = "The certificate is for another host"; break;
    case KR_ERR_TLS_CERT: text = "The certificate is not valid"; break;
    case KR_ERR_TLS_NO_LIST: text = "This computer has no list of trusted certificates"; break;
    case KR_ERR_TLS_BAD_LIST: text = "The list of trusted certificates is not valid"; break;
    case KR_ERR_TLS_BROKEN: text = "The other side has refused or broken the TLS connection"; break;
    case KR_ERR_TLS_PROTOCOL: text = "The two sides have no protocol in common for use inside TLS"; break;
    case KR_ERR_TLS_BAD_CERT: text = "The text is not a valid certificate"; break;
    case KR_ERR_TLS_BAD_KEY: text = "The text is not a valid private key without a password"; break;
    case KR_ERR_TLS_OTHER_KEY: text = "The private key does not belong to the first certificate"; break;
    default: return kr_err_text(err);
    }
    return kr_str_from_view(kr_strview_lit(text, strlen(text)));
}

/* AWS-LC only fails like this without memory, and then a program cannot go on. */
KR_UNUSED static void* kr_tls_need(void* p) {
    if (p == NULL) kr_fatal("out of memory");
    return p;
}

/* What arrives first goes here, as in `kr_net_take`. While AWS-LC works on it, that one is used
 * for what comes from the system. */
static _Alignas(16) uint8_t kr_tls_parts[KR_THREADS_MOST][KR_NET_PART];

/* AWS-LC keeps a few things for each thread, such as the last error. So these are around every
 * use of it. The task does not wait between them, so it stays on the same thread. */
KR_UNUSED static void kr_tls_enter(void) {
    KrWorker* w = kr_worker_here();
    if (w != NULL) kr_order_take(kr_tls_parts[w - kr_workers]);
}

KR_UNUSED static void kr_tls_leave(void) {
    KrWorker* w = kr_worker_here();
    if (w != NULL) kr_order_give(kr_tls_parts[w - kr_workers]);
}

/* AWS-LC reads up to so much at once, or one message if that is more. It only has a buffer of this size while a message
 * is on its way. Most answers are small, so this is just above KR_TLS_DIRECT. */
#define KR_TLS_READ_FIRST ((size_t)4200)

/* The same for a connection where more has arrived than that: two of the largest messages, which have 16,406 bytes with
 * TLS 1.3. */
#define KR_TLS_READ_MORE ((size_t)33000)

/* What clients and servers have in common. Use it between `kr_tls_enter` and `kr_tls_leave`. */
KR_UNUSED static SSL_CTX* kr_tls_settings(const SSL_METHOD* method) {
    SSL_CTX* c = (SSL_CTX*)kr_tls_need(SSL_CTX_new(method));
    SSL_CTX_set_min_proto_version(c, KR_TLS1_2_VERSION);
    SSL_CTX_set_mode(c, KR_SSL_MODE_ENABLE_PARTIAL_WRITE | KR_SSL_MODE_ACCEPT_MOVING_WRITE_BUFFER);
    SSL_CTX_set_session_cache_mode(c, KR_SSL_SESS_CACHE_OFF);
    SSL_CTX_set_read_ahead(c, 1);
    SSL_CTX_set_default_read_buffer_len(c, KR_TLS_READ_FIRST);
    return c;
}

/* The next certificate in a text, or NULL. Then `damaged` says if there is one that cannot be
 * read. */
KR_UNUSED static X509* kr_tls_next_cert(BIO* from, bool* damaged) {
    *damaged = false;
    ERR_clear_error();
    X509* x = PEM_read_bio_X509(from, NULL, NULL, NULL);
    if (x != NULL) return x;
    uint32_t why = ERR_peek_last_error();
    /* That is how it says that there are no more. */
    *damaged = (why >> 24 & 0xff) != KR_ERR_LIB_PEM || (why & 0xfff) != KR_PEM_R_NO_START_LINE;
    ERR_clear_error();
    return NULL;
}

/* ---- Whom to trust ---- */

/* Settings for many connections. Each owner holds one of `users`. */
typedef struct KrTlsTrust {
    atomic_int users;
    SSL_CTX* settings;
    bool by_system;           /* macOS decides */
    struct KrTlsRoots* roots; /* on Linux, what is not in `settings` yet, or NULL */
} KrTlsTrust;

KR_UNUSED static void kr_tls_roots_drop(struct KrTlsRoots* r);

KR_UNUSED static KrTlsTrust* kr_tls_trust_new(void) {
    KrTlsTrust* t = (KrTlsTrust*)kr_xmalloc(sizeof(KrTlsTrust));
    atomic_init(&t->users, 1);
    t->by_system = false;
    t->roots = NULL;
    kr_tls_enter();
    t->settings = kr_tls_settings(TLS_client_method());
    SSL_CTX_set_verify(t->settings, KR_SSL_VERIFY_PEER, NULL);
    /* Who is on the list is trusted, even if somebody else has signed that certificate. */
    X509_VERIFY_PARAM_set_flags(SSL_CTX_get0_param(t->settings), KR_X509_V_FLAG_PARTIAL_CHAIN);
    kr_tls_leave();
    return t;
}

KR_UNUSED static KrTlsTrust* kr_tls_trust_share(KrTlsTrust* t) {
    atomic_fetch_add_explicit(&t->users, 1, memory_order_relaxed);
    return t;
}

KR_UNUSED static void kr_tls_trust_drop(KrTlsTrust** at) {
    KrTlsTrust* t = *at;
    *at = NULL;
    if (t == NULL || atomic_fetch_sub(&t->users, 1) != 1) return;
    kr_tls_enter();
    SSL_CTX_free(t->settings);
    kr_tls_leave();
    kr_tls_roots_drop(t->roots);
    kr_free(t, sizeof(*t));
}

/* Trusts only these certificates, and those that they have signed. For servers of your own.
 * `pem` has one or more of them as text, as in a `.pem` file. One can also be the certificate of
 * the server itself. */
KR_UNUSED static int kr_tls_trust(KrStrView pem, KrTlsTrust** out) {
    *out = NULL;
    if (pem.len == 0) return KR_ERR_TLS_BAD_LIST;
    KrTlsTrust* t = kr_tls_trust_new();
    kr_tls_enter();
    X509_STORE* store = SSL_CTX_get_cert_store(t->settings);
    BIO* from = (BIO*)kr_tls_need(BIO_new_mem_buf(pem.ptr, (ptrdiff_t)pem.len));
    size_t count = 0;
    bool damaged;
    for (X509* x; (x = kr_tls_next_cert(from, &damaged)) != NULL; count++) {
        if (X509_STORE_add_cert(store, x) != 1) kr_fatal("out of memory");
        X509_free(x);
    }
    BIO_free(from);
    kr_tls_leave();
    if (count == 0 || damaged) {
        kr_tls_trust_drop(&t);
        return KR_ERR_TLS_BAD_LIST;
    }
    *out = t;
    return 0;
}

/* The compiler defines KR_TLS_SYSTEM if the program can ask whom this computer trusts. On macOS that needs
 * two frameworks, and loading them takes longer than the rest of a small program. */
#if !defined(KR_TLS_SYSTEM)
KR_UNUSED static void kr_tls_roots_drop(struct KrTlsRoots* r) { (void)r; }
#elif defined(__APPLE__)
KR_UNUSED static enum ssl_verify_result_t kr_tls_ask_system(SSL* ssl, uint8_t* alert);

KR_UNUSED static int kr_tls_trust_list(KrTlsTrust* t) {
    t->by_system = true;
    SSL_CTX_set_custom_verify(t->settings, KR_SSL_VERIFY_PEER, kr_tls_ask_system);
    return 0;
}

KR_UNUSED static void kr_tls_roots_drop(struct KrTlsRoots* r) { (void)r; }
#else
/* The list of a computer has about 150 certificates, and a server needs one of them. To make all of
 * them ready takes longer than the rest of a connection. So this only reads their names at first. A
 * certificate is made ready when its name is in the chain that a server sends. If the check of the
 * chain fails then, all others are made ready too, and it runs once more. */
typedef struct KrTlsRoot {
    const uint8_t* der;
    const uint8_t* name; /* the subject, a part of `der` */
    uint32_t len;
    uint32_t name_len;
    bool ready;
} KrTlsRoot;

typedef struct KrTlsRoots {
    pthread_mutex_t lock; /* for `ready` and `left` */
    size_t count;
    size_t left; /* not ready yet */
    uint8_t* bytes;
    size_t bytes_size;
    KrTlsRoot all[];
} KrTlsRoots;

KR_UNUSED static size_t kr_tls_roots_size(size_t count) { return sizeof(KrTlsRoots) + count * sizeof(KrTlsRoot); }

KR_UNUSED static void kr_tls_roots_drop(struct KrTlsRoots* r) {
    if (r == NULL) return;
    pthread_mutex_destroy(&r->lock);
    kr_free(r->bytes, r->bytes_size);
    kr_free(r, kr_tls_roots_size(r->count));
}

/* Goes over the next value in DER, which has to be of this kind. `inside` is where its content starts. */
KR_UNUSED static bool kr_tls_der(const uint8_t** at, const uint8_t* end, uint8_t kind, const uint8_t** inside) {
    const uint8_t* p = *at;
    if (end - p < 2 || p[0] != kind) return false;
    size_t len = p[1];
    p += 2;
    if (len >= 0x80) {
        size_t digits = len - 0x80;
        if (digits == 0 || digits > 3 || (size_t)(end - p) < digits) return false;
        for (len = 0; digits > 0; digits--) len = len << 8 | *p++;
    }
    if ((size_t)(end - p) < len) return false;
    *inside = p;
    *at = p + len;
    return true;
}

/* Finds the name in a certificate. */
KR_UNUSED static bool kr_tls_root_name(KrTlsRoot* r) {
    static const uint8_t before[] = {0x02, 0x30, 0x30, 0x30}; /* its number, the algorithm, who signed it, the dates */
    const uint8_t* at = r->der;
    const uint8_t* end = r->der + r->len;
    const uint8_t* inside;
    if (!kr_tls_der(&at, end, 0x30, &inside) || at != end) return false;
    at = inside;
    if (!kr_tls_der(&at, end, 0x30, &inside)) return false;
    end = at;
    at = inside;
    if (at < end && *at == 0xa0 && !kr_tls_der(&at, end, 0xa0, &inside)) return false; /* the version */
    for (size_t i = 0; i < sizeof(before); i++) {
        if (!kr_tls_der(&at, end, before[i], &inside)) return false;
    }
    r->name = at;
    if (!kr_tls_der(&at, end, 0x30, &inside)) return false;
    r->name_len = (uint32_t)(at - r->name);
    return true;
}

/* Decodes the base64 at `*from` to `to`, and returns the end of what it has written. After the text there
 * have to be 4 zeros. NULL if it isn't right. The table has 64 or more for what is no digit. */
KR_UNUSED static uint8_t* kr_tls_base64(const uint8_t** from, uint8_t* to, const uint8_t* table) {
    const uint8_t* p = *from;
    uint32_t bits = 0;
    int have = 0;
    for (;;) {
        while (have == 0 && (table[p[0]] | table[p[1]] | table[p[2]] | table[p[3]]) < 64) {
            bits = (uint32_t)table[p[0]] << 18 | (uint32_t)table[p[1]] << 12 | (uint32_t)table[p[2]] << 6 | table[p[3]];
            *to++ = (uint8_t)(bits >> 16);
            *to++ = (uint8_t)(bits >> 8);
            *to++ = (uint8_t)bits;
            p += 4;
        }
        if (table[*p] < 64) {
            bits = (have == 0 ? 0 : bits << 6) | table[*p];
            if (++have == 4) {
                *to++ = (uint8_t)(bits >> 16);
                *to++ = (uint8_t)(bits >> 8);
                *to++ = (uint8_t)bits;
                have = 0;
            }
        } else if (*p != '\n' && *p != '\r' && *p != ' ' && *p != '\t') {
            break;
        }
        p++;
    }
    int missing = 0;
    for (; *p == '=' || *p == '\n' || *p == '\r'; p++) missing += *p == '=';
    if (missing != (have == 0 ? 0 : 4 - have) || have == 1) return NULL;
    if (have == 2) *to++ = (uint8_t)(bits >> 4);
    if (have == 3) {
        *to++ = (uint8_t)(bits >> 10);
        *to++ = (uint8_t)(bits >> 2);
    }
    *from = p;
    return to;
}

/* All of a file, with 4 zeros after it. NULL if it can't be read. */
KR_UNUSED static uint8_t* kr_tls_file(const char* name, size_t* size) {
    int fd;
    do fd = open(name, O_RDONLY | O_CLOEXEC);
    while (fd < 0 && errno == EINTR);
    if (fd < 0) return NULL;
    struct stat s;
    uint8_t* text = NULL;
    if (fstat(fd, &s) == 0 && S_ISREG(s.st_mode) && s.st_size > 0 && s.st_size < 1 << 30) {
        *size = (size_t)s.st_size + 4;
        text = (uint8_t*)kr_xmalloc(*size);
        size_t len = 0;
        ssize_t n;
        while (len < *size - 4 && (n = kr_sys_read(fd, text + len, *size - 4 - len)) > 0) len += (size_t)n;
        memset(text + len, 0, *size - len);
    }
    close(fd);
    return text;
}

/* Whether a line ends here, or the text. */
KR_UNUSED static bool kr_tls_line_ends(const char* at) {
    return *at == '\n' || *at == 0 || (*at == '\r' && at[1] == '\n');
}

/* The names in a list. NULL if there is something else in it than certificates, or something is wrong.
 * Then AWS-LC reads it, which knows more forms and all errors. */
KR_UNUSED static KrTlsRoots* kr_tls_roots_read(const char* file) {
    static const char begin[] = "-----BEGIN ";
    static const char kind[] = "CERTIFICATE-----";
    static const char end[] = "-----END CERTIFICATE-----";
    static const char digits[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    size_t size;
    uint8_t* text = kr_tls_file(file, &size);
    if (text == NULL) return NULL;
    size_t count = 0;
    const char* at = (const char*)text;
    while ((at = strstr(at, begin)) != NULL) at += sizeof(begin) - 1, count++;
    KrTlsRoots* r = (KrTlsRoots*)kr_xmalloc(kr_tls_roots_size(count));
    kr_mutex_start(&r->lock);
    r->count = r->left = count;
    r->bytes_size = size / 4 * 3 + 3;
    r->bytes = (uint8_t*)kr_xmalloc(r->bytes_size);
    uint8_t table[256];
    memset(table, 0xff, sizeof(table));
    for (int i = 0; i < 64; i++) table[(uint8_t)digits[i]] = (uint8_t)i;
    uint8_t* to = r->bytes;
    /* With a zero in it, `strstr` has not seen everything. */
    bool good = count > 0 && strlen((const char*)text) == size - 4;
    at = (const char*)text;
    for (size_t i = 0; i < count && good; i++) {
        KrTlsRoot* one = &r->all[i];
        at = strstr(at, begin);
        /* It has to be a line of its own. People switch a certificate off with a `#` before it. */
        good = at == (const char*)text || at[-1] == '\n';
        at += sizeof(begin) - 1;
        good = good && strncmp(at, kind, sizeof(kind) - 1) == 0 && kr_tls_line_ends(at + sizeof(kind) - 1);
        if (!good) break;
        const uint8_t* from = (const uint8_t*)at + sizeof(kind) - 1;
        one->der = to;
        to = kr_tls_base64(&from, to, table);
        good = to != NULL && from[-1] == '\n' && strncmp((const char*)from, end, sizeof(end) - 1) == 0
               && kr_tls_line_ends((const char*)from + sizeof(end) - 1);
        if (!good) break;
        one->len = (uint32_t)(to - one->der);
        one->ready = false;
        good = kr_tls_root_name(one);
        at = (const char*)from;
    }
    kr_free(text, size);
    if (good) return r;
    kr_tls_roots_drop(r);
    return NULL;
}

/* Makes the certificates with this name ready, or all of them if it is NULL. */
KR_UNUSED static void kr_tls_roots_ready(KrTlsTrust* t, const uint8_t* name, size_t len) {
    KrTlsRoots* r = t->roots;
    kr_sys_lock(&r->lock);
    for (size_t i = 0; i < r->count && r->left > 0; i++) {
        KrTlsRoot* one = &r->all[i];
        if (one->ready || (name != NULL && (one->name_len != len || memcmp(one->name, name, len) != 0))) continue;
        one->ready = true;
        r->left--;
        const uint8_t* der = one->der;
        X509* x = d2i_X509(NULL, &der, (long)one->len);
        ERR_clear_error();
        if (x == NULL) continue; /* A damaged one can't have signed anything. */
        if (X509_STORE_add_cert(SSL_CTX_get_cert_store(t->settings), x) != 1) kr_fatal("out of memory");
        X509_free(x);
    }
    kr_sys_unlock(&r->lock);
}

KR_UNUSED static void kr_tls_roots_ready_for(KrTlsTrust* t, X509_NAME* name) {
    const uint8_t* der;
    size_t len;
    if (name != NULL && X509_NAME_get0_der(name, &der, &len) == 1) kr_tls_roots_ready(t, der, len);
}

/* AWS-LC calls this instead of its own check, `X509_verify_cert`. */
KR_UNUSED static int kr_tls_check_chain(X509_STORE_CTX* check, void* trust) {
    KrTlsTrust* t = (KrTlsTrust*)trust;
    struct stack_st_X509* sent = X509_STORE_CTX_get0_untrusted(check);
    size_t count = sent == NULL ? 0 : OPENSSL_sk_num((const OPENSSL_STACK*)sent);
    for (size_t i = 0; i < count; i++) {
        const X509* x = (const X509*)OPENSSL_sk_value((const OPENSSL_STACK*)sent, i);
        /* A server can also have a certificate that is on the list itself. */
        kr_tls_roots_ready_for(t, X509_get_subject_name(x));
        kr_tls_roots_ready_for(t, X509_get_issuer_name(x));
    }
    /* Another connection can make them ready while this check runs. It has only seen all if they were ready before. */
    kr_sys_lock(&t->roots->lock);
    bool sees_all = t->roots->left == 0;
    kr_sys_unlock(&t->roots->lock);
    if (X509_verify_cert(check) == 1) return 1;
    if (sees_all) return 0;
    /* Two names can also be the same if they are not written the same way. */
    kr_tls_roots_ready(t, NULL, 0);
    X509_STORE_CTX* again = (X509_STORE_CTX*)kr_tls_need(X509_STORE_CTX_new());
    X509_STORE* store = SSL_CTX_get_cert_store(t->settings);
    if (X509_STORE_CTX_init(again, store, X509_STORE_CTX_get0_cert(check), sent) != 1) kr_fatal("out of memory");
    /* The host, and what else counts. */
    X509_VERIFY_PARAM* rules = X509_STORE_CTX_get0_param(check);
    if (X509_VERIFY_PARAM_set1(X509_STORE_CTX_get0_param(again), rules) != 1) kr_fatal("out of memory");
    int good = X509_verify_cert(again) == 1;
    X509_STORE_CTX_set_error(check, X509_STORE_CTX_get_error(again));
    X509_STORE_CTX_free(again);
    return good;
}

/* Trusts the certificates in this file too. */
KR_UNUSED static bool kr_tls_trust_file(KrTlsTrust* t, const char* file) {
    t->roots = kr_tls_roots_read(file);
    if (t->roots == NULL) return X509_STORE_load_locations(SSL_CTX_get_cert_store(t->settings), file, NULL) == 1;
    SSL_CTX_set_cert_verify_callback(t->settings, kr_tls_check_chain, t);
    return true;
}

/* SSL_CERT_FILE and SSL_CERT_DIR say where the list is, as for other programs. Without them it
 * is at one of these places. */
KR_UNUSED static int kr_tls_trust_list(KrTlsTrust* t) {
    static const char* const places[] = {
        "/etc/ssl/certs/ca-certificates.crt",                /* Debian, Ubuntu, Alpine, Arch */
        "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem", /* Fedora, Red Hat */
        "/etc/pki/tls/certs/ca-bundle.crt",                  /* older ones */
        "/etc/ssl/ca-bundle.pem",                            /* SUSE */
        "/etc/ssl/cert.pem",
    };
    X509_STORE* store = SSL_CTX_get_cert_store(t->settings);
    const char* file = getenv("SSL_CERT_FILE");
    const char* folder = getenv("SSL_CERT_DIR");
    if (file != NULL && file[0] == 0) file = NULL;
    if (folder != NULL && folder[0] == 0) folder = NULL;
    bool found = false;
    if (file != NULL || folder != NULL) {
        struct stat s;
        if (file != NULL && stat(file, &s) != 0) return KR_ERR_TLS_NO_LIST;
        found = (file == NULL || kr_tls_trust_file(t, file))
                && (folder == NULL || X509_STORE_load_locations(store, NULL, folder) == 1);
        ERR_clear_error();
        return found ? 0 : KR_ERR_TLS_BAD_LIST;
    }
    for (size_t i = 0; i < sizeof(places) / sizeof(places[0]) && !found; i++) {
        found = kr_tls_trust_file(t, places[i]);
    }
    ERR_clear_error();
    return found ? 0 : KR_ERR_TLS_NO_LIST;
}
#endif

#if defined(KR_TLS_SYSTEM)
/* Trusts whom this computer trusts. The list is read once, when somebody needs it. */
KR_UNUSED static int kr_tls_trust_system(KrTlsTrust** out) {
    static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
    static _Atomic(KrTlsTrust*) kept;
    KrTlsTrust* t = atomic_load(&kept);
    int err = 0;
    if (t == NULL) {
        pthread_mutex_lock(&lock);
        t = atomic_load(&kept);
        if (t == NULL) {
            t = kr_tls_trust_new();
            kr_tls_enter();
            err = kr_tls_trust_list(t);
            kr_tls_leave();
            if (err == 0) atomic_store(&kept, t);
            else kr_tls_trust_drop(&t);
        }
        pthread_mutex_unlock(&lock);
    }
    *out = t == NULL ? NULL : kr_tls_trust_share(t);
    return err;
}
#endif

/* ---- Who a server is ---- */

/* One certificate of a server. Both are text, as in `.pem` files. */
typedef struct KrTlsCert {
    KrStrView chain; /* its own certificate first, then the ones that signed it, without the root */
    KrStrView key;
} KrTlsCert;

/* A host such as "kraken.dev" or "*.kraken.dev", in small letters. */
typedef struct KrTlsName {
    KrStr host;
    size_t cert;
} KrTlsName;

/* Many connections use it at once, so it never changes. */
typedef struct KrTlsCerts {
    atomic_int users;
    KrStr alpn;
    KrTlsName* names; /* of all certificates, in order, so that finding one is fast */
    size_t names_len;
    size_t count;
    SSL_CTX* settings[]; /* one for each certificate */
} KrTlsCerts;

typedef struct KrTlsServer {
    atomic_int users;
    pthread_mutex_t lock; /* for `now` */
    KrTlsCerts* now;
} KrTlsServer;

KR_UNUSED static KrTlsCerts* kr_tls_certs_share(KrTlsCerts* c) {
    atomic_fetch_add_explicit(&c->users, 1, memory_order_relaxed);
    return c;
}

KR_UNUSED static void kr_tls_certs_drop(KrTlsCerts* c) {
    if (c == NULL || atomic_fetch_sub(&c->users, 1) != 1) return;
    kr_tls_enter();
    for (size_t i = 0; i < c->count; i++) SSL_CTX_free(c->settings[i]);
    kr_tls_leave();
    for (size_t i = 0; i < c->names_len; i++) kr_str_drop(&c->names[i].host);
    if (c->names != NULL) kr_free(c->names, c->names_len * sizeof(KrTlsName));
    kr_str_drop(&c->alpn);
    kr_free(c, sizeof(*c) + c->count * sizeof(SSL_CTX*));
}

KR_UNUSED static int kr_tls_name_compare(const KrTlsName* a, const uint8_t* host, size_t len) {
    int order = memcmp(a->host.ptr, host, a->host.len < len ? a->host.len : len);
    return order != 0 ? order : (a->host.len > len) - (a->host.len < len);
}

KR_UNUSED static int kr_tls_name_order(const void* a, const void* b) {
    const KrTlsName* x = (const KrTlsName*)a;
    const KrTlsName* y = (const KrTlsName*)b;
    int order = kr_tls_name_compare(x, y->host.ptr, y->host.len);
    return order != 0 ? order : (x->cert > y->cert) - (x->cert < y->cert);
}

KR_UNUSED static void kr_tls_small_letters(uint8_t* text, size_t len) {
    for (size_t i = 0; i < len; i++) {
        if (text[i] >= 'A' && text[i] <= 'Z') text[i] += 'a' - 'A';
    }
}

/* Puts the hosts of certificate number `cert` into `to`, unless that is NULL. Returns how many
 * there are. */
KR_UNUSED static size_t kr_tls_names(const SSL_CTX* settings, size_t cert, KrTlsName* to) {
    X509* x = SSL_CTX_get0_certificate(settings);
    void* list = X509_get_ext_d2i(x, KR_NID_subject_alt_name, NULL, NULL);
    size_t count = 0;
    if (list == NULL) return 0;
    for (size_t i = 0; i < OPENSSL_sk_num((const OPENSSL_STACK*)list); i++) {
        int kind;
        const GENERAL_NAME* one = (const GENERAL_NAME*)OPENSSL_sk_value((const OPENSSL_STACK*)list, i);
        const ASN1_STRING* host = (const ASN1_STRING*)GENERAL_NAME_get0_value(one, &kind);
        if (kind != KR_GEN_DNS || ASN1_STRING_length(host) <= 0) continue;
        if (to != NULL) {
            KrTlsName* n = &to[count];
            *n = (KrTlsName){{NULL, 0, 0}, cert};
            kr_text_add(&n->host, (KrStrView){ASN1_STRING_get0_data(host), (size_t)ASN1_STRING_length(host)});
            kr_tls_small_letters(n->host.ptr, n->host.len);
        }
        count++;
    }
    GENERAL_NAMES_free((struct stack_st_GENERAL_NAME*)list);
    return count;
}

/* Returns the first certificate with this name, or NULL. */
KR_UNUSED static SSL_CTX* kr_tls_find(const KrTlsCerts* c, const uint8_t* host, size_t len) {
    size_t from = 0;
    size_t to = c->names_len;
    while (from < to) {
        size_t middle = from + (to - from) / 2;
        if (kr_tls_name_compare(&c->names[middle], host, len) < 0) from = middle + 1;
        else to = middle;
    }
    bool found = from < c->names_len && kr_tls_name_compare(&c->names[from], host, len) == 0;
    return found ? c->settings[c->names[from].cert] : NULL;
}

/* AWS-LC calls this when a visitor has said which host it wants. */
KR_UNUSED static int kr_tls_on_host(SSL* ssl, int* alert, void* arg) {
    const KrTlsCerts* c = (const KrTlsCerts*)arg;
    const char* wanted = SSL_get_servername(ssl, KR_TLSEXT_NAMETYPE_host_name);
    uint8_t host[256];
    (void)alert;
    if (wanted == NULL || c->count == 1) return KR_SSL_TLSEXT_ERR_OK;
    size_t len = strlen(wanted);
    if (len == 0 || len > sizeof(host)) return KR_SSL_TLSEXT_ERR_OK;
    memcpy(host, wanted, len);
    kr_tls_small_letters(host, len);
    SSL_CTX* found = kr_tls_find(c, host, len);
    const uint8_t* dot = (const uint8_t*)memchr(host, '.', len);
    if (found == NULL && dot != NULL && dot > host) {
        /* "docs.kraken.dev" also belongs to "*.kraken.dev". */
        size_t star = (size_t)(dot - host) - 1;
        host[star] = '*';
        found = kr_tls_find(c, host + star, len - star);
    }
    /* Without one, the visitor gets the first certificate, and decides. */
    if (found != NULL) kr_tls_need(SSL_set_SSL_CTX(ssl, found));
    return KR_SSL_TLSEXT_ERR_OK;
}

/* AWS-LC calls this when a visitor has said what it can speak inside. `offers` is a list of
 * lengths and names. */
KR_UNUSED static int kr_tls_on_alpn(SSL* ssl, const uint8_t** out, uint8_t* out_len, const uint8_t* offers,
                                    unsigned len, void* arg) {
    const KrStr* ours = &((const KrTlsCerts*)arg)->alpn;
    (void)ssl;
    for (unsigned i = 0; i < len; i += 1u + offers[i]) {
        if (offers[i] != ours->len || i + 1 + ours->len > len) continue;
        if (memcmp(offers + i + 1, ours->ptr, ours->len) != 0) continue;
        *out = offers + i + 1;
        *out_len = offers[i];
        return KR_SSL_TLSEXT_ERR_OK;
    }
    return KR_SSL_TLSEXT_ERR_ALERT_FATAL;
}

/* A server cannot stop and ask somebody. */
KR_UNUSED static int kr_tls_no_password(char* to, int most, int twice, void* arg) {
    (void)to;
    (void)most;
    (void)twice;
    (void)arg;
    return -1;
}

KR_UNUSED static int kr_tls_use_cert(SSL_CTX* settings, KrTlsCert cert) {
    if (cert.chain.len == 0) return KR_ERR_TLS_BAD_CERT;
    if (cert.key.len == 0) return KR_ERR_TLS_BAD_KEY;
    BIO* from = (BIO*)kr_tls_need(BIO_new_mem_buf(cert.chain.ptr, (ptrdiff_t)cert.chain.len));
    size_t count = 0;
    bool damaged = false;
    bool good = true;
    for (X509* x; good && (x = kr_tls_next_cert(from, &damaged)) != NULL; count++) {
        good = count == 0 ? SSL_CTX_use_certificate(settings, x) == 1 : SSL_CTX_add0_chain_cert(settings, x) == 1;
        if (count == 0 || !good) X509_free(x);
    }
    BIO_free(from);
    if (!good || damaged || count == 0) return KR_ERR_TLS_BAD_CERT;
    from = (BIO*)kr_tls_need(BIO_new_mem_buf(cert.key.ptr, (ptrdiff_t)cert.key.len));
    EVP_PKEY* key = PEM_read_bio_PrivateKey(from, NULL, kr_tls_no_password, NULL);
    BIO_free(from);
    if (key == NULL) return KR_ERR_TLS_BAD_KEY;
    good = SSL_CTX_use_PrivateKey(settings, key) == 1 && SSL_CTX_check_private_key(settings) == 1;
    EVP_PKEY_free(key);
    return good ? 0 : KR_ERR_TLS_OTHER_KEY;
}

KR_UNUSED static int kr_tls_certs(const KrTlsCert* all, size_t count, KrStrView alpn, KrTlsCerts** out) {
    *out = NULL;
    if (count == 0 || alpn.len > 255) return EINVAL;
    KrTlsCerts* c = (KrTlsCerts*)kr_xmalloc(sizeof(KrTlsCerts) + count * sizeof(SSL_CTX*));
    atomic_init(&c->users, 1);
    c->alpn = (KrStr){NULL, 0, 0};
    kr_text_add(&c->alpn, alpn);
    c->names = NULL;
    c->names_len = 0;
    c->count = count;
    int err = 0;
    size_t hosts = 0;
    kr_tls_enter();
    for (size_t i = 0; i < count; i++) {
        SSL_CTX* settings = c->settings[i] = kr_tls_settings(TLS_server_method());
        if (err != 0) continue;
        err = kr_tls_use_cert(settings, all[i]);
        SSL_CTX_set_tlsext_servername_callback(settings, kr_tls_on_host);
        SSL_CTX_set_tlsext_servername_arg(settings, c);
        if (alpn.len > 0) SSL_CTX_set_alpn_select_cb(settings, kr_tls_on_alpn, c);
        if (err == 0) hosts += kr_tls_names(settings, i, NULL);
    }
    if (err == 0 && hosts > 0) {
        c->names = (KrTlsName*)kr_xmalloc(hosts * sizeof(KrTlsName));
        for (size_t i = 0; i < count; i++) c->names_len += kr_tls_names(c->settings[i], i, c->names + c->names_len);
        qsort(c->names, c->names_len, sizeof(KrTlsName), kr_tls_name_order);
    }
    ERR_clear_error();
    kr_tls_leave();
    if (err != 0) kr_tls_certs_drop(c);
    else *out = c;
    return err;
}

/* A server with one or more certificates. A visitor gets the one for the host that it wants, or
 * the first one. `alpn` names what is spoken inside, such as "http/1.1", or it is empty. A
 * visitor who only speaks something else is refused. */
KR_UNUSED static int kr_tls_server(const KrTlsCert* all, size_t count, KrStrView alpn, KrTlsServer** out) {
    *out = NULL;
    KrTlsCerts* certs;
    int err = kr_tls_certs(all, count, alpn, &certs);
    if (err != 0) return err;
    KrTlsServer* s = (KrTlsServer*)kr_xmalloc(sizeof(KrTlsServer));
    memset(s, 0, sizeof(*s));
    atomic_init(&s->users, 1);
    kr_mutex_start(&s->lock);
    s->now = certs;
    *out = s;
    return 0;
}

KR_UNUSED static KrTlsCerts* kr_tls_server_certs(KrTlsServer* s) {
    kr_sys_lock(&s->lock);
    KrTlsCerts* c = kr_tls_certs_share(s->now);
    kr_sys_unlock(&s->lock);
    return c;
}

/* Replaces all certificates, for example before they expire. Open connections keep the old ones.
 * If one of the new ones is not good, nothing changes. */
KR_UNUSED static int kr_tls_server_change(KrTlsServer* s, const KrTlsCert* all, size_t count) {
    KrTlsCerts* before = kr_tls_server_certs(s);
    KrTlsCerts* next;
    int err = kr_tls_certs(all, count, (KrStrView){before->alpn.ptr, before->alpn.len}, &next);
    kr_tls_certs_drop(before);
    if (err != 0) return err;
    kr_sys_lock(&s->lock);
    before = s->now;
    s->now = next;
    kr_sys_unlock(&s->lock);
    kr_tls_certs_drop(before);
    return 0;
}

KR_UNUSED static KrTlsServer* kr_tls_server_share(KrTlsServer* s) {
    atomic_fetch_add_explicit(&s->users, 1, memory_order_relaxed);
    return s;
}

/* Open connections go on. */
KR_UNUSED static void kr_tls_server_drop(KrTlsServer** at) {
    KrTlsServer* s = *at;
    *at = NULL;
    if (s == NULL || atomic_fetch_sub(&s->users, 1) != 1) return;
    kr_tls_certs_drop(s->now);
    pthread_mutex_destroy(&s->lock);
    kr_free(s, sizeof(*s));
}

/* ---- Connections ---- */

#define KR_TLS_NOT_CHECKED 1

/* One use of AWS-LC, and what happened. */
typedef struct KrTlsTry {
    bool writes;
    size_t gathers; /* what AWS-LC writes waits for `kr_tls_flush`. About so many bytes, or 0. */
    size_t sent;    /* bytes that the system has taken, for `kr_tls_sent` */
    bool must_ask;  /* do not rely on events.h */
    KrNetSeen seen; /* before AWS-LC used the connection */
    bool again;     /* there may be more, so do not wait before the next try */
    bool last;      /* it began after the limit, see `kr_tls_wait` */
    bool ended;     /* the system says that nothing more comes */
    int system;     /* an error of the system, or 0 */
    int what;       /* what AWS-LC says, see `SSL_get_error` */
    int err;        /* why it can never work, or 0 */
} KrTlsTry;

typedef struct KrTls {
    atomic_int users;
    /* For AWS-LC and for everything here that changes. Nobody waits for the other side while
     * holding it. */
    pthread_mutex_t lock;
    KrLock turn; /* for writing. One write has to end before the next one starts */
    SSL* ssl;
    KrTlsTrust* trust; /* of a client */
    KrTlsCerts* certs; /* of a server */
    int fd;            /* stays open until the last owner is gone */
    int failed[2];     /* why reading and writing do not work any more, or 0 */
    bool closed;       /* somebody has closed it for all owners */
    bool stops;        /* `kr_net_stop` ends waiting */
    KrTlsTry* now;     /* while AWS-LC works */

    /* Mostly, AWS-LC asks for as much as it has room for, and gets it from the system itself. If it wants only a few
     * bytes, or files can come with them, we ask the system for more and keep what was too much here. An idle
     * connection has nothing here, and AWS-LC has no buffer for it either. */
    KrStr ahead;
    size_t ahead_used;
    KrStr out; /* messages that still have to be sent, only while somebody writes, or after
                * `kr_tls_write_some` */
    size_t out_used;
    size_t kept; /* so many bytes of a text are in `out`, see there. For the one who has the turn */
    uint64_t kept_hash; /* of these bytes, to notice another text */

    KrStr host;  /* ends in a zero byte */
    int checked; /* what macOS says: 0, an error, or KR_TLS_NOT_CHECKED */
} KrTls;

/* If AWS-LC wants less than this, more is read than that. */
#define KR_TLS_DIRECT 4096

/* AWS-LC calls this to read. */
KR_UNUSED static int kr_tls_receive(BIO* bio, char* to, int most) {
    KrTls* t = (KrTls*)BIO_get_data(bio);
    KrTlsTry* now = t->now;
    BIO_clear_retry_flags(bio);
    if (most <= 0) return 0;
    if (t->ahead_used == t->ahead.len) {
        now->seen = kr_net_seen(t->fd, t->stops);
        bool asks = now->must_ask || !kr_poll_is_empty(now->seen.state[0]);
        now->must_ask = false;
        if (!asks) {
            BIO_set_retry_read(bio);
            return -1;
        }
        /* Only `kr_net_take` takes care of files that come with the bytes. */
        bool direct = most >= KR_TLS_DIRECT && (KR_NET_FILES == 0 || !kr_poll_is_local(t->fd));
        size_t want = direct ? (size_t)most : KR_NET_PART;
        if (want > KR_SYS_MOST) want = KR_SYS_MOST;
        ssize_t n = direct ? kr_sys_read(t->fd, to, want) : kr_net_take(t->fd, &t->ahead, want);
        if (n < 0) {
            if (errno == EINTR) {
                now->again = true;
                BIO_set_retry_read(bio);
                return -1;
            }
            if (errno != EAGAIN && errno != EWOULDBLOCK) {
                now->system = errno;
                return -1;
            }
            kr_poll_has_read(t->fd, now->seen.state[0], SIZE_MAX);
            BIO_set_retry_read(bio);
            return -1;
        }
        if (n == 0) {
            now->ended = true;
            return 0;
        }
        if ((size_t)n < want) {
            kr_poll_has_read(t->fd, now->seen.state[0], (size_t)n);
        } else {
            now->must_ask = true; /* the rest of the message can be there, and events.h may not know about it yet */
            if (direct) SSL_set_default_read_buffer_len(t->ssl, KR_TLS_READ_MORE);
        }
        if (direct) return (int)n;
    }
    size_t n = t->ahead.len - t->ahead_used;
    if (n > (size_t)most) n = (size_t)most;
    memcpy(to, t->ahead.ptr + t->ahead_used, n);
    t->ahead_used += n;
    if (t->ahead_used == t->ahead.len) {
        kr_str_drop(&t->ahead);
        t->ahead = (KrStr){NULL, 0, 0};
        t->ahead_used = 0;
    }
    return (int)n;
}

/* Large answers go to the system in parts of this size, and not one message (16 KB) at a time. */
#define KR_TLS_GATHER ((size_t)131072)

/* Returns how much the system has taken. -1 means that there is no room now, or an error in
 * `now->system`. */
KR_UNUSED static ssize_t kr_tls_send_some(KrTls* t, KrTlsTry* now, const void* data, size_t len) {
#if defined(__linux__)
    const int flags = MSG_NOSIGNAL;
#else
    const int flags = 0;
#endif
    now->seen = kr_net_seen(t->fd, t->stops);
    ssize_t n;
    do n = send(t->fd, data, len < KR_SYS_MOST ? len : KR_SYS_MOST, flags);
    while (n < 0 && errno == EINTR);
    if (n > 0) now->sent += (size_t)n;
    if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK) now->system = errno;
    return n;
}

/* AWS-LC calls this to write. */
KR_UNUSED static int kr_tls_send(BIO* bio, const char* data, int len) {
    KrTls* t = (KrTls*)BIO_get_data(bio);
    BIO_clear_retry_flags(bio);
    if (len <= 0) return 0;
    /* Half a message may have been sent, so nothing can follow it. */
    if (t->failed[1] != 0) return len;
    /* The order has to stay the same. A task that reads can have something to send too. */
    if (t->now->gathers > 0 || t->out.len > 0) {
        /* A little more than the bytes themselves, because each message also has a head and an end. */
        if (t->out.cap == 0) kr_text_reserve(&t->out, t->now->gathers + 1000);
        kr_text_add(&t->out, (KrStrView){(const uint8_t*)data, (size_t)len});
        return len;
    }
    ssize_t n = kr_tls_send_some(t, t->now, data, (size_t)len);
    if (n < 0 && t->now->system == 0) BIO_set_retry_write(bio);
    return (int)n;
}

KR_UNUSED static long kr_tls_control(BIO* bio, int what, long number, void* pointer) {
    (void)bio;
    (void)number;
    (void)pointer;
    return what == KR_BIO_CTRL_FLUSH ? 1 : 0; /* `kr_tls_flush` does that */
}

static BIO_METHOD* kr_tls_method;

KR_UNUSED static void kr_tls_method_start(void) {
    int source = KR_BIO_TYPE_SOURCE_SINK | BIO_get_new_index();
    kr_tls_method = (BIO_METHOD*)kr_tls_need(BIO_meth_new(source, "kraken"));
    BIO_meth_set_read(kr_tls_method, kr_tls_receive);
    BIO_meth_set_write(kr_tls_method, kr_tls_send);
    BIO_meth_set_ctrl(kr_tls_method, kr_tls_control);
}

/* The connection now belongs to it. */
KR_UNUSED static KrTls* kr_tls_new(int* fd, SSL_CTX* settings) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, kr_tls_method_start);
    KrTls* t = (KrTls*)kr_xmalloc(sizeof(KrTls));
    memset(t, 0, sizeof(*t));
    atomic_init(&t->users, 1);
    kr_mutex_start(&t->lock);
    kr_mutex_start(&t->turn.lock);
    kr_tls_enter();
    t->ssl = (SSL*)kr_tls_need(SSL_new(settings));
    t->fd = *fd;
    t->checked = KR_TLS_NOT_CHECKED;
    *fd = -1;
    BIO* bio = (BIO*)kr_tls_need(BIO_new(kr_tls_method));
    BIO_set_data(bio, t);
    BIO_set_init(bio, 1);
    SSL_set_bio(t->ssl, bio, bio);
    kr_tls_leave();
    return t;
}

/* Another owner, for a second task. Each one ends with `kr_tls_finish` or `kr_tls_close`. */
KR_UNUSED static KrTls* kr_tls_share(KrTls* t) {
    atomic_fetch_add_explicit(&t->users, 1, memory_order_relaxed);
    return t;
}

/* The last owner is gone. */
KR_UNUSED static void kr_tls_free(KrTls* t) {
    /* Not `kr_net_close`: if something is still unread, that only sends a reset, and only once. A Mac can ignore it if it has
     * not yet confirmed what we sent before, and then it waits for us until its own limit. This tells it first that we are
     * done, and the system repeats that. It never waits. */
    if (t->fd >= 0) kr_net_finish(&t->fd, 0);
    kr_tls_enter();
    SSL_free(t->ssl);
    kr_tls_leave();
    kr_tls_trust_drop(&t->trust);
    kr_tls_certs_drop(t->certs);
    kr_str_drop(&t->ahead);
    kr_str_drop(&t->out);
    kr_str_drop(&t->host);
    pthread_mutex_destroy(&t->turn.lock);
    pthread_mutex_destroy(&t->lock);
    kr_free(t, sizeof(*t));
}

/* Closes it at once, for all owners. Tasks that still wait for it get EBADF. The other side will
 * take that for a cut. */
KR_UNUSED static void kr_tls_close(KrTls** at) {
    KrTls* t = *at;
    *at = NULL;
    if (t == NULL) return;
    kr_sys_lock(&t->lock);
    t->closed = true;
    t->failed[0] = t->failed[1] = EBADF;
    kr_sys_unlock(&t->lock);
    /* This wakes up the others. The number of the connection stays ours until the last one is
     * gone, so nobody can wait for somebody else's connection. */
    if (atomic_load(&t->users) > 1) shutdown(t->fd, SHUT_RDWR);
    if (atomic_fetch_sub(&t->users, 1) == 1) kr_tls_free(t);
}

/* What a certificate error of AWS-LC means. */
KR_UNUSED static int kr_tls_refusal(long why) {
    switch (why) {
    case KR_X509_V_ERR_CERT_NOT_YET_VALID:
    case KR_X509_V_ERR_CERT_HAS_EXPIRED: return KR_ERR_TLS_EXPIRED;
    case KR_X509_V_ERR_HOSTNAME_MISMATCH:
    case KR_X509_V_ERR_IP_ADDRESS_MISMATCH: return KR_ERR_TLS_HOST;
    case KR_X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT:
    case KR_X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT:
    case KR_X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN:
    case KR_X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY:
    case KR_X509_V_ERR_UNABLE_TO_VERIFY_LEAF_SIGNATURE:
    case KR_X509_V_ERR_CERT_UNTRUSTED: return KR_ERR_TLS_ISSUER;
    default: return KR_ERR_TLS_CERT;
    }
}

/* Why AWS-LC gave up. */
KR_UNUSED static int kr_tls_reason(const KrTls* t, const KrTlsTry* now) {
    int reason = 0;
    /* There can be several, the oldest first. A wrong signature comes before what that means for
     * the connection. This also removes them. */
    for (uint32_t e; (e = ERR_get_error()) != 0;) {
        if (reason == 0 && (e >> 24 & 0xff) == KR_ERR_LIB_SSL) reason = (int)(e & 0xfff);
    }
    if (reason == KR_SSL_R_CERTIFICATE_VERIFY_FAILED) {
        if (!t->trust->by_system) return kr_tls_refusal(SSL_get_verify_result(t->ssl));
        return t->checked == KR_TLS_NOT_CHECKED ? KR_ERR_TLS_CERT : t->checked;
    }
    if (now->system != 0) return now->system;
    if (now->ended) return KR_ERR_TLS_CUT;
    switch (reason) {
    case KR_SSL_R_HTTPS_PROXY_REQUEST:
    case KR_SSL_R_HTTP_REQUEST:
    case KR_SSL_R_WRONG_VERSION_NUMBER: return KR_ERR_TLS_NOT_TLS;
    case KR_SSL_R_NO_APPLICATION_PROTOCOL:
    case KR_SSL_R_TLSV1_ALERT_NO_APPLICATION_PROTOCOL: return KR_ERR_TLS_PROTOCOL;
    case KR_SSL_R_NO_SHARED_CIPHER:
    case KR_SSL_R_NO_COMMON_SIGNATURE_ALGORITHMS:
    case KR_SSL_R_NO_SHARED_GROUP:
    case KR_SSL_R_UNSUPPORTED_PROTOCOL:
    case KR_SSL_R_SSLV3_ALERT_HANDSHAKE_FAILURE:
    case KR_SSL_R_TLSV1_ALERT_PROTOCOL_VERSION:
    case KR_SSL_R_TLSV1_ALERT_INSUFFICIENT_SECURITY: return KR_ERR_TLS_VERSION;
    default: return KR_ERR_TLS_BROKEN;
    }
}

/* Before every use of AWS-LC for a connection. Returns false if it does not work any more. */
KR_UNUSED static bool kr_tls_start(KrTls* t, KrTlsTry* now) {
    kr_sys_lock(&t->lock);
    now->system = 0;
    now->ended = false;
    now->err = t->failed[now->writes];
    if (now->err != 0) {
        kr_sys_unlock(&t->lock);
        return false;
    }
    t->now = now;
    kr_tls_enter();
    ERR_clear_error();
    return true;
}

/* After it. `n` is what AWS-LC has returned. */
KR_UNUSED static void kr_tls_end(KrTls* t, KrTlsTry* now, int n) {
    now->what = SSL_get_error(t->ssl, n);
    switch (now->what) {
    case KR_SSL_ERROR_NONE:
    case KR_SSL_ERROR_WANT_READ:
    case KR_SSL_ERROR_WANT_WRITE:
    case KR_SSL_ERROR_ZERO_RETURN:
    case KR_SSL_ERROR_WANT_CERTIFICATE_VERIFY: break;
    default:
        now->err = t->failed[now->writes] = kr_tls_reason(t, now);
        /* After a failed write there can still be something to read. But if reading fails, nothing
         * more may be written either. */
        if (t->failed[1] == 0) t->failed[1] = now->err;
        break;
    }
    kr_tls_leave();
    t->now = NULL;
    kr_sys_unlock(&t->lock);
}

/* After a try that did not work. If AWS-LC has to wait, this waits, and returns 0. Then the same
 * has to be tried again. */
KR_UNUSED static int kr_tls_wait(KrTls* t, KrTlsTry* now, int64_t limit) {
    if (now->err != 0) return now->err;
    bool reads = now->what == KR_SSL_ERROR_WANT_READ;
    /* Every other answer is the end, such as a goodbye before TLS has started. There is nearly always room to
     * write. So waiting for that would not wait at all, and the same would be tried until the limit. */
    if (!reads && now->what != KR_SSL_ERROR_WANT_WRITE) return KR_ERR_TLS_CUT;
    if (t->stops && kr_net_stopping()) return KR_ERR_STOPPED;
    /* Look at the clock every time, so somebody who sends a little at a time cannot get past the
     * limit. */
    bool late = kr_time_left(limit) == 0;
    if (late && now->last) return ETIMEDOUT;
    int err = 0;
    if (late) err = ETIMEDOUT;
    else if (!now->again) err = kr_net_again(t->fd, reads ? POLLIN : POLLOUT, limit, t->stops, now->seen);
    if (err != 0 && err != ETIMEDOUT) return err;
    /* Something can have arrived since the try, or there can be room, see KrNetPace. So the last try begins after
     * the limit. */
    now->last = err == ETIMEDOUT;
    now->again = false;
    now->must_ask = true;
    return 0;
}

/* ---- macOS decides about certificates ---- */

#if defined(__APPLE__) && defined(KR_TLS_SYSTEM)
/* From the frameworks CoreFoundation and Security. A test compares this too. */
typedef const void* CFTypeRef;
typedef const struct __CFAllocator* CFAllocatorRef;
typedef const struct __CFData* CFDataRef;
typedef const struct __CFString* CFStringRef;
typedef struct __CFArray* CFMutableArrayRef;
typedef struct __CFError* CFErrorRef;
typedef struct __SecCertificate* SecCertificateRef;
typedef struct __SecPolicy* SecPolicyRef;
typedef struct __SecTrust* SecTrustRef;

void CFRelease(CFTypeRef);
CFDataRef CFDataCreate(CFAllocatorRef, const uint8_t*, long);
CFStringRef CFStringCreateWithCString(CFAllocatorRef, const char*, uint32_t);
long CFErrorGetCode(CFErrorRef);
void CFArrayAppendValue(CFMutableArrayRef, const void*);
SecCertificateRef SecCertificateCreateWithData(CFAllocatorRef, CFDataRef);
SecPolicyRef SecPolicyCreateSSL(unsigned char, CFStringRef);
int32_t SecTrustCreateWithCertificates(CFTypeRef, CFTypeRef, SecTrustRef*);
int32_t SecTrustSetNetworkFetchAllowed(SecTrustRef, unsigned char);
__attribute__((warn_unused_result)) bool SecTrustEvaluateWithError(SecTrustRef, CFErrorRef*);
#if !defined(__COREFOUNDATION_CFARRAY__) /* a test has the real ones */
struct KrCFArrayCallBacks;
extern const struct KrCFArrayCallBacks kCFTypeArrayCallBacks;
CFMutableArrayRef CFArrayCreateMutable(CFAllocatorRef, long, const struct KrCFArrayCallBacks*);
#endif

enum {
    KR_CF_UTF8 = 0x08000100,
    KR_SEC_HOST_NAME_MISMATCH = -67602,
    KR_SEC_CERTIFICATE_EXPIRED = -67818,
    KR_SEC_CERTIFICATE_NOT_VALID_YET = -67819,
    KR_SEC_NOT_TRUSTED = -67843,
    KR_SEC_CREATE_CHAIN_FAILED = -25318,
};

/* A question to macOS. It can take a while and has no time limit, so it runs on a thread of its
 * own, like a KrLookup in net.h. */
typedef struct KrTlsCheck {
    atomic_int users;
    pthread_mutex_t lock;
    KrWait* caller; /* NULL if nobody waits any more */
    CFMutableArrayRef chain;
    KrStr host;
    int err;
    bool done;
} KrTlsCheck;

/* More questions than this at once wait for each other. */
#define KR_TLS_CHECKS_MOST 64
static atomic_int kr_tls_checks;

/* Returns 0 if macOS trusts the first certificate of `chain` for this host. */
KR_UNUSED static int kr_tls_check_now(CFMutableArrayRef chain, const char* host) {
    CFStringRef name = CFStringCreateWithCString(NULL, host, KR_CF_UTF8);
    if (name == NULL) return KR_ERR_TLS_HOST;
    SecPolicyRef policy = (SecPolicyRef)kr_tls_need(SecPolicyCreateSSL(1, name));
    CFRelease(name);
    SecTrustRef trust = NULL;
    int32_t status = SecTrustCreateWithCertificates(chain, policy, &trust);
    CFRelease(policy);
    if (status != 0 || trust == NULL) return KR_ERR_TLS_CERT;
    /* Connecting to one server may not make us ask others. */
    SecTrustSetNetworkFetchAllowed(trust, 0);
    CFErrorRef why = NULL;
    bool good = SecTrustEvaluateWithError(trust, &why);
    long code = why != NULL ? CFErrorGetCode(why) : 0;
    if (why != NULL) CFRelease(why);
    CFRelease(trust);
    if (good) return 0;
    switch (code) {
    case KR_SEC_HOST_NAME_MISMATCH: return KR_ERR_TLS_HOST;
    case KR_SEC_CERTIFICATE_EXPIRED:
    case KR_SEC_CERTIFICATE_NOT_VALID_YET: return KR_ERR_TLS_EXPIRED;
    case KR_SEC_NOT_TRUSTED:
    case KR_SEC_CREATE_CHAIN_FAILED: return KR_ERR_TLS_ISSUER;
    default: return KR_ERR_TLS_CERT;
    }
}

KR_UNUSED static void kr_tls_check_release(KrTlsCheck* c) {
    if (atomic_fetch_sub(&c->users, 1) != 1) return;
    CFRelease(c->chain);
    pthread_mutex_destroy(&c->lock);
    kr_str_drop(&c->host);
    kr_free(c, sizeof(*c));
}

KR_UNUSED static void* kr_tls_check_run(void* arg) {
    kr_stack_guard_start();
    KrTlsCheck* c = (KrTlsCheck*)arg;
    int err = kr_tls_check_now(c->chain, (const char*)c->host.ptr);
    atomic_fetch_sub(&kr_tls_checks, 1);
    kr_sys_lock(&c->lock);
    c->err = err;
    c->done = true;
    KrWait* caller = c->caller;
    bool won = caller != NULL && kr_wait_win(caller, 1);
    kr_sys_unlock(&c->lock);
    if (won) kr_wait_wake(caller);
    kr_tls_check_release(c);
    kr_stack_guard_end();
    return NULL;
}

/* The certificates that the other side has sent, the one for the host first. NULL if one of them
 * cannot be read. */
KR_UNUSED static CFMutableArrayRef kr_tls_chain(const SSL* ssl) {
    const OPENSSL_STACK* sent = (const OPENSSL_STACK*)SSL_get0_peer_certificates(ssl);
    CFMutableArrayRef chain =
        (CFMutableArrayRef)kr_tls_need(CFArrayCreateMutable(NULL, 0, &kCFTypeArrayCallBacks));
    size_t count = sent == NULL ? 0 : OPENSSL_sk_num(sent);
    bool good = count > 0;
    for (size_t i = 0; i < count && good; i++) {
        const CRYPTO_BUFFER* one = (const CRYPTO_BUFFER*)OPENSSL_sk_value(sent, i);
        long len = (long)CRYPTO_BUFFER_len(one);
        CFDataRef bytes = CFDataCreate(NULL, CRYPTO_BUFFER_data(one), len);
        if (bytes == NULL) kr_fatal("out of memory");
        SecCertificateRef certificate = SecCertificateCreateWithData(NULL, bytes);
        CFRelease(bytes);
        good = certificate != NULL;
        if (good) CFArrayAppendValue(chain, certificate);
        if (good) CFRelease(certificate);
    }
    if (good) return chain;
    CFRelease(chain);
    return NULL;
}

/* Asks macOS and puts the answer into `t->checked`. Returns an error if there is no answer. */
KR_UNUSED static int kr_tls_check(KrTls* t, int64_t limit) {
    CFMutableArrayRef chain = kr_tls_chain(t->ssl);
    if (chain == NULL) {
        t->checked = KR_ERR_TLS_CERT;
        return 0;
    }
    if (limit == KR_TIME_NEVER && kr_task_here() == NULL) {
        t->checked = kr_tls_check_now(chain, (const char*)t->host.ptr);
        CFRelease(chain);
        return 0;
    }
    while (atomic_fetch_add(&kr_tls_checks, 1) >= KR_TLS_CHECKS_MOST) {
        atomic_fetch_sub(&kr_tls_checks, 1);
        if (kr_time_left(limit) == 0) {
            CFRelease(chain);
            return ETIMEDOUT;
        }
        kr_task_sleep_ms(1);
    }
    KrTlsCheck* c = (KrTlsCheck*)kr_xmalloc(sizeof(KrTlsCheck));
    memset(c, 0, sizeof(*c));
    kr_mutex_start(&c->lock);
    KrWait wait;
    kr_wait_start(&wait);
    c->caller = &wait;
    c->chain = chain;
    kr_sys_name(kr_strview_lit((const char*)t->host.ptr, t->host.len), &c->host);
    atomic_init(&c->users, 2);
    int err = kr_thread_start(kr_tls_check_run, c);
    if (err != 0) {
        atomic_fetch_sub(&kr_tls_checks, 1);
        kr_wait_end(&wait);
        kr_tls_check_release(c);
        kr_tls_check_release(c);
        return err;
    }
    kr_wait(&wait, limit);
    kr_sys_lock(&c->lock);
    c->caller = NULL;
    if (c->done) t->checked = c->err;
    else err = ETIMEDOUT;
    kr_sys_unlock(&c->lock);
    kr_tls_check_release(c);
    return err;
}

/* AWS-LC calls this in the handshake. The first time it stops there, and `kr_tls_handshake` gets
 * the answer. */
KR_UNUSED static enum ssl_verify_result_t kr_tls_ask_system(SSL* ssl, uint8_t* alert) {
    const KrTls* t = (const KrTls*)BIO_get_data(SSL_get_rbio(ssl));
    switch (t->checked) {
    case KR_TLS_NOT_CHECKED: return ssl_verify_retry;
    case 0: return ssl_verify_ok;
    case KR_ERR_TLS_EXPIRED: *alert = KR_SSL_AD_CERTIFICATE_EXPIRED; break;
    case KR_ERR_TLS_ISSUER: *alert = KR_SSL_AD_UNKNOWN_CA; break;
    default: *alert = KR_SSL_AD_CERTIFICATE_UNKNOWN; break;
    }
    return ssl_verify_invalid;
}
#endif

/* ---- Starting ---- */

typedef struct KrTlsHandshake {
    KrTls* t;
    KrTlsTry now;
} KrTlsHandshake;

KR_UNUSED static void kr_tls_handshake_once(void* handshake) {
    KrTlsHandshake* h = (KrTlsHandshake*)handshake;
    if (kr_tls_start(h->t, &h->now)) kr_tls_end(h->t, &h->now, SSL_do_handshake(h->t->ssl));
}

KR_UNUSED static int kr_tls_handshake(KrTls* t, int64_t limit) {
    KrTlsHandshake h = {.t = t};
    for (;;) {
        /* It needs up to 30 KB of the stack, and the connection can be open for hours. */
        kr_task_call_below(kr_tls_handshake_once, &h);
        if (h.now.err == 0 && h.now.what == KR_SSL_ERROR_NONE) return 0;
#if defined(__APPLE__) && defined(KR_TLS_SYSTEM)
        if (h.now.err == 0 && h.now.what == KR_SSL_ERROR_WANT_CERTIFICATE_VERIFY) {
            int err = kr_tls_check(t, limit);
            if (err != 0) return err;
            continue;
        }
#endif
        int err = kr_tls_wait(t, &h.now, limit);
        if (err != 0) return err;
    }
}

/* Who the certificate has to be for. The server also hears the name, because it can have several
 * certificates. */
KR_UNUSED static int kr_tls_set_host(KrTls* t, KrStrView host) {
    /* "kraken.dev." is the full form of "kraken.dev". Certificates have the short one. */
    if (host.len > 1 && host.ptr[host.len - 1] == '.') host.len--;
    int err = kr_sys_name(host, &t->host);
    if (err != 0) return err;
    if (host.len == 0) return KR_ERR_NO_ADDRESS;
    char* name = (char*)t->host.ptr;
    uint8_t ip[16];
    kr_tls_enter();
    X509_VERIFY_PARAM* wanted = SSL_get0_param(t->ssl);
    X509_VERIFY_PARAM_set_hostflags(wanted, KR_X509_CHECK_FLAG_NEVER_CHECK_SUBJECT);
    /* An address is not a name, so only the certificate is compared. "fe80::1%en0" also says which
     * network card to use, which no certificate can know. */
    char* card = strchr(name, '%');
    if (card != NULL && strchr(name, ':') != NULL) {
        *card = 0;
        t->host.len = (size_t)(card - name);
    }
    size_t ip_len = inet_pton(AF_INET, name, ip) == 1 ? 4 : inet_pton(AF_INET6, name, ip) == 1 ? 16 : 0;
    bool good = ip_len > 0 ? X509_VERIFY_PARAM_set1_ip(wanted, ip, ip_len) == 1
                           : SSL_set1_host(t->ssl, name) == 1 && SSL_set_tlsext_host_name(t->ssl, name) == 1;
    ERR_clear_error();
    kr_tls_leave();
    return good ? 0 : KR_ERR_NO_ADDRESS; /* longer than a name can be */
}

/* Offers one protocol for what comes inside, such as "http/1.1". */
KR_UNUSED static int kr_tls_set_alpn(KrTls* t, KrStrView alpn) {
    uint8_t list[256];
    if (alpn.len == 0) return 0;
    if (alpn.len > 255) return EINVAL;
    list[0] = (uint8_t)alpn.len;
    memcpy(list + 1, alpn.ptr, alpn.len);
    kr_tls_enter();
    if (SSL_set_alpn_protos(t->ssl, list, alpn.len + 1) != 0) kr_fatal("out of memory");
    kr_tls_leave();
    return 0;
}

KR_UNUSED static int kr_tls_client_by(int* fd, KrStrView host, KrStrView alpn, KrTlsTrust* trust,
                                      int64_t limit, KrTls** out) {
    KrTls* t = kr_tls_new(fd, trust->settings);
    *out = NULL;
    t->trust = kr_tls_trust_share(trust);
    SSL_set_connect_state(t->ssl);
    int err = kr_tls_set_host(t, host);
    if (err == 0) err = kr_tls_set_alpn(t, alpn);
    if (err == 0) err = kr_tls_handshake(t, limit);
    if (err != 0) {
        kr_tls_close(&t);
        return err;
    }
    *out = t;
    return 0;
}

/* Starts TLS on a connection that is already open. That is also what a database or a mail server
 * needs, where TLS starts later.
 *
 * `host` is who the other side has to be. `alpn` names what will be spoken inside, such as
 * "http/1.1", or it is empty.
 *
 * The connection now belongs to `out`, and `fd` is -1. After an error it is closed. */
KR_UNUSED static int kr_tls_client(int* fd, KrStrView host, KrStrView alpn, KrTlsTrust* trust,
                                   int64_t timeout_ms, KrTls** out) {
    return kr_tls_client_by(fd, host, alpn, trust, kr_time_limit(timeout_ms), out);
}

#if defined(KR_TLS_SYSTEM)
/* The same with whom this computer trusts. */
KR_UNUSED static int kr_tls_client_system(int* fd, KrStrView host, int64_t limit, KrTls** out) {
    KrTlsTrust* trust;
    *out = NULL;
    int err = kr_tls_trust_system(&trust);
    if (err != 0) {
        kr_net_close(fd);
        return err;
    }
    err = kr_tls_client_by(fd, host, (KrStrView){NULL, 0}, trust, limit, out);
    kr_tls_trust_drop(&trust);
    return err;
}
#endif

/* Connects and starts TLS. The limit is for everything together. */
KR_UNUSED static int kr_tls_connect(KrStrView host, uint16_t port, KrStrView alpn, KrTlsTrust* trust,
                                    int64_t timeout_ms, KrTls** out) {
    int fd;
    int64_t limit = kr_time_limit(timeout_ms);
    *out = NULL;
    int err = kr_net_connect_by(host, port, limit, &fd);
    return err != 0 ? err : kr_tls_client_by(&fd, host, alpn, trust, limit, out);
}

#if defined(KR_TLS_SYSTEM)
KR_UNUSED static int kr_tls_connect_system(KrStrView host, uint16_t port, int64_t timeout_ms, KrTls** out) {
    int fd;
    int64_t limit = kr_time_limit(timeout_ms);
    *out = NULL;
    int err = kr_net_connect_by(host, port, limit, &fd);
    return err != 0 ? err : kr_tls_client_system(&fd, host, limit, out);
}
#endif

/* Starts TLS with a visitor that `kr_net_accept` has returned. This can take a while, so do it in
 * the task of the visitor and not where you accept them. `kr_net_stop` ends it with
 * KR_ERR_STOPPED, because the visitor has not asked for anything yet.
 *
 * The connection now belongs to `out`, and `fd` is -1. After an error it is closed. */
KR_UNUSED static int kr_tls_accept(KrTlsServer* s, int* fd, int64_t timeout_ms, KrTls** out) {
    int64_t limit = kr_time_limit(timeout_ms);
    *out = NULL;
    int err = kr_stop_open();
    if (err == 0 && kr_net_stopping()) err = KR_ERR_STOPPED; /* so the visitor gets no answer at all */
    if (err != 0) {
        kr_net_close(fd);
        return err;
    }
    KrTlsCerts* certs = kr_tls_server_certs(s);
    KrTls* t = kr_tls_new(fd, certs->settings[0]);
    t->certs = certs;
    SSL_set_accept_state(t->ssl);
    t->stops = true;
    err = kr_tls_handshake(t, limit);
    t->stops = false;
    if (err != 0) {
        kr_tls_close(&t);
        return err;
    }
    *out = t;
    return 0;
}

/* What the two sides have chosen from `alpn`, or the empty text. */
KR_UNUSED static KrStr kr_tls_alpn(const KrTls* t) {
    const uint8_t* name;
    unsigned len;
    SSL_get0_alpn_selected(t->ssl, &name, &len);
    KrStr out = {NULL, 0, 0};
    kr_text_add(&out, (KrStrView){name, len});
    return out;
}

/* ---- Using a connection ---- */

KR_UNUSED static int kr_tls_take_with(KrTls* t, KrStr* to, size_t most, uint8_t* part, KrTlsTry* now) {
    if (!kr_tls_start(t, now)) return -1;
    /* A program that reads a lot mostly has enough room. Then the bytes don't have to go through `part`. */
    bool has_room = to->cap - to->len >= most;
    int n = SSL_read(t->ssl, has_room ? to->ptr + to->len : part, (int)most);
    if (n > 0 && has_room) to->len += (size_t)n;
    else if (n > 0) kr_text_add(to, (KrStrView){part, (size_t)n});
    kr_tls_end(t, now, n);
    return n;
}

/* For threads that are not workers. */
KR_UNUSED KR_NOINLINE static int kr_tls_take_alone(KrTls* t, KrStr* to, size_t most, KrTlsTry* now) {
    _Alignas(16) uint8_t part[KR_NET_PART];
    return kr_tls_take_with(t, to, most, part, now);
}

KR_UNUSED static int kr_tls_take(KrTls* t, KrStr* to, size_t most, KrTlsTry* now) {
    KrWorker* w = kr_worker_here();
    if (w == NULL) return kr_tls_take_alone(t, to, most, now);
    return kr_tls_take_with(t, to, most, kr_tls_parts[w - kr_workers], now);
}

/* Like `kr_net_read`. `got` is 0 when the other side has said goodbye. */
KR_UNUSED static int kr_tls_read(KrTls* t, KrStr* to, size_t most, int64_t timeout_ms, size_t* got) {
    int64_t limit = kr_time_limit(timeout_ms);
    *got = 0;
    if (most == 0) return EINVAL; /* 0 bytes would look like the end */
    if (most > KR_NET_PART) most = KR_NET_PART;
    KrTlsTry now = {.must_ask = timeout_ms == 0, .last = timeout_ms == 0};
    for (;;) {
        int n = kr_tls_take(t, to, most, &now);
        if (n > 0) {
            *got = (size_t)n;
            return 0;
        }
        if (now.err == 0 && now.what == KR_SSL_ERROR_ZERO_RETURN) return 0;
        int err = kr_tls_wait(t, &now, limit);
        if (err != 0) return err;
    }
}

/* The caller has the lock. */
KR_UNUSED static void kr_tls_out_drop(KrTls* t) {
    kr_str_drop(&t->out);
    t->out = (KrStr){NULL, 0, 0};
    t->out_used = 0;
}

/* Everything has been sent, so an idle connection needs no memory for it. */
KR_UNUSED static void kr_tls_out_done(KrTls* t) {
    kr_sys_lock(&t->lock);
    if (t->out.len == 0) kr_tls_out_drop(t);
    kr_sys_unlock(&t->lock);
}

/* Nothing can be written any more, but reading still works. The caller has the turn. */
KR_UNUSED static void kr_tls_stop_writing(KrTls* t, int err) {
    kr_sys_lock(&t->lock);
    if (t->failed[1] == 0) t->failed[1] = err;
    kr_tls_out_drop(t);
    kr_sys_unlock(&t->lock);
    t->kept = 0;
}

/* `kr_tls_wait` for a write. It also returns 0 when it is time for the early try or when the limit starts
 * again, see KrNetPace. */
KR_UNUSED static int kr_tls_wait_to_write(KrTls* t, KrTlsTry* now, KrNetPace* pace) {
    int64_t until = kr_net_pace_next(pace, t->fd);
    bool ends = until == pace->limit;
    int err = kr_tls_wait(t, now, until);
    if (err == ETIMEDOUT) {
        if (ends && !kr_net_pace_goes_on(pace, t->fd)) return err;
        ends = false;
        now->must_ask = true;
    } else if (err != 0) {
        return err;
    }
    if (!ends) now->last = false;
    return 0;
}

/* Encrypted bytes are a few more than the bytes themselves. That makes no difference here. */
KR_UNUSED static void kr_tls_sent(KrTlsTry* now, KrNetPace* pace) {
    kr_net_pace_sent(pace, now->sent);
    now->sent = 0;
}

/* Sends once what `kr_tls_send` has gathered. Returns how much is left. `full` means that there is no
 * more room. */
KR_UNUSED static size_t kr_tls_flush_once(KrTls* t, KrTlsTry* now, bool* full) {
    kr_sys_lock(&t->lock);
    now->system = 0;
    now->err = t->failed[1];
    *full = false;
    size_t rest = t->out.len - t->out_used;
    if (now->err == 0 && rest > 0) {
        ssize_t n = kr_tls_send_some(t, now, t->out.ptr + t->out_used, rest);
        now->err = now->system;
        now->what = KR_SSL_ERROR_WANT_WRITE;
        *full = n < 0 || (size_t)n < (rest < KR_SYS_MOST ? rest : KR_SYS_MOST);
        if (n > 0) {
            t->out_used += (size_t)n;
            rest -= (size_t)n;
        }
    }
    if (rest == 0) t->out.len = t->out_used = 0;
    kr_sys_unlock(&t->lock);
    return rest;
}

/* Sends everything that `kr_tls_send` has gathered. */
KR_UNUSED static int kr_tls_flush(KrTls* t, KrTlsTry* now, KrNetPace* pace) {
    for (;;) {
        bool full;
        size_t rest = kr_tls_flush_once(t, now, &full);
        if (now->err != 0) return now->err;
        kr_tls_sent(now, pace); /* also after the last bytes, because the caller looks at the limit too */
        if (rest == 0) return 0;
        int err = full ? kr_tls_wait_to_write(t, now, pace) : 0;
        if (err != 0) return err;
    }
}

/* Of `len` bytes of both texts, after the first `from`. It does not matter where `first` ends. */
KR_UNUSED static uint64_t kr_tls_hash(KrStrView first, KrStrView rest, size_t from, size_t len) {
    kr_net_left(&first, &rest, from, len);
    if (first.len == 0) return kr_hash_bytes(rest.ptr, rest.len);
    if (rest.len == 0) return kr_hash_bytes(first.ptr, first.len);
    uint8_t* both = (uint8_t*)kr_xmalloc(len);
    memcpy(both, first.ptr, first.len);
    memcpy(both + first.len, rest.ptr, rest.len);
    uint64_t hash = kr_hash_bytes(both, len);
    kr_free(both, len);
    return hash;
}

/* Whether this text starts with the bytes that `kr_tls_write_some` has encrypted already. With another
 * one, they would be missing, and nobody would know. */
KR_UNUSED static bool kr_tls_goes_on(const KrTls* t, KrStrView first, KrStrView rest) {
    if (t->kept == 0) return true;
    return t->kept <= first.len + rest.len && kr_tls_hash(first, rest, 0, t->kept) == t->kept_hash;
}

/* About as much as the systems keep for a connection. */
#define KR_TLS_LATE ((size_t)4 << 20)

KR_UNUSED static int kr_tls_write_now(KrTls* t, KrStrView first, KrStrView rest, KrNetPace* pace) {
    KrTlsTry now = {.writes = true, .last = pace->timeout_ms == 0};
    const size_t all = first.len + rest.len;
    size_t done = t->kept;
    size_t late = 0; /* so many bytes after the limit */
    if (done > 0) {
        /* `kr_tls_write_some` has encrypted these already. */
        int err = kr_tls_goes_on(t, first, rest) ? kr_tls_flush(t, &now, pace) : EINVAL;
        if (err != 0) {
            kr_tls_stop_writing(t, err);
            return err;
        }
        t->kept = 0;
    }
    if (all > KR_NET_PART || (first.len > 0 && rest.len > 0)) {
        now.gathers = all < KR_TLS_GATHER ? all : KR_TLS_GATHER;
    }
    size_t flushed = done;
    while (done < all) {
        KrStrView a = first;
        KrStrView b = rest;
        kr_net_left(&a, &b, done, KR_NET_PART);
        if (a.len == 0) a = b;
        int n = -1;
        int err = 0;
        if (kr_tls_start(t, &now)) {
            n = SSL_write(t->ssl, a.ptr, (int)a.len);
            kr_tls_end(t, &now, n);
        }
        kr_tls_sent(&now, pace);
        if (n > 0) done += (size_t)n;
        else err = kr_tls_wait_to_write(t, &now, pace);
        if (err == 0 && now.gathers > 0 && (done == all || done - flushed >= KR_TLS_GATHER)) {
            err = kr_tls_flush(t, &now, pace);
            flushed = done;
        }
        /* The last try goes on until there is no more room, or it would only send what was left of the
         * bytes before. With a limit for everything, it also ends for somebody who reads as fast as this writes. */
        if (err == 0 && n > 0 && done < all && pace->part == SIZE_MAX && kr_time_left(pace->limit) == 0) {
            late += (size_t)n;
            if (late > KR_TLS_LATE) err = ETIMEDOUT;
        }
        if (err != 0) {
            /* A part of a message may be on its way, so nothing else can follow. */
            kr_tls_stop_writing(t, err);
            return err;
        }
    }
    kr_tls_out_done(t);
    return 0;
}

/* The most that `kr_tls_write_some` encrypts before it knows whether there is room. */
#define KR_TLS_SOME ((size_t)32768)

KR_UNUSED static int kr_tls_write_some_now(KrTls* t, KrStrView first, KrStrView rest, size_t* sent) {
    KrTlsTry now = {.writes = true};
    const size_t all = first.len + rest.len;
    size_t done = t->kept;
    const size_t before = done;
    if (!kr_tls_goes_on(t, first, rest)) return EINVAL;
    for (;;) {
        bool full = false;
        while (*sent < done && !full) {
            size_t left = kr_tls_flush_once(t, &now, &full);
            if (now.err != 0) return now.err;
            if (left == 0) *sent = done;
        }
        t->kept = done - *sent;
        if (t->kept > 0 && done != before) t->kept_hash = kr_tls_hash(first, rest, *sent, t->kept);
        if (full || done == all) return 0;
        size_t until = all - done < KR_TLS_SOME ? all : done + KR_TLS_SOME;
        now.gathers = until - done;
        while (done < until) {
            KrStrView a = first;
            KrStrView b = rest;
            kr_net_left(&a, &b, done, until - done);
            if (a.len == 0) a = b;
            int n = -1;
            if (kr_tls_start(t, &now)) {
                n = SSL_write(t->ssl, a.ptr, (int)a.len);
                kr_tls_end(t, &now, n);
            }
            if (now.err != 0) return now.err;
            if (n <= 0) return EPROTO; /* it only gathers, so there is nothing to wait for */
            done += (size_t)n;
        }
    }
}

/* Like `kr_net_write_some`. A message that is encrypted has to go out as it is. So if there is no more
 * room, up to KR_TLS_SOME bytes can stay here. They are not in `sent`. What is written next has to
 * start with the byte after `sent`, with this or with `kr_tls_write_parts`. Both leave out what is
 * encrypted already. With another text they return EINVAL, and nothing more can be written.
 *
 * Returns KR_ERR_WRITING if another task is writing. */
KR_UNUSED static int kr_tls_write_some(KrTls* t, KrStrView first, KrStrView rest, size_t* sent) {
    *sent = 0;
    KrMutex turn = {&t->turn};
    if (!kr_mutex_try(turn)) return KR_ERR_WRITING;
    int err = kr_tls_write_some_now(t, first, rest, sent);
    if (err != 0) kr_tls_stop_writing(t, err);
    else if (t->kept == 0) kr_tls_out_done(t);
    kr_mutex_unlock(turn);
    return err;
}

/* Like `kr_net_write_parts`. After an error nothing more can be written, but what the other side
 * has sent can still be read. If another task is writing, this first waits for its end, and the
 * limit starts after that. */
KR_UNUSED static int kr_tls_write_parts(KrTls* t, KrStrView first, KrStrView rest, size_t part,
                                        int64_t timeout_ms) {
    if (part == 0) return EINVAL;
    KrMutex turn = {&t->turn};
    kr_mutex_lock(turn);
    KrNetPace pace = kr_net_pace(part, timeout_ms);
    int err = kr_tls_write_now(t, first, rest, &pace);
    kr_mutex_unlock(turn);
    return err;
}

/* The same for one text, and the limit is for all of it. */
KR_UNUSED static int kr_tls_write(KrTls* t, KrStrView data, int64_t timeout_ms) {
    return kr_tls_write_parts(t, data, (KrStrView){NULL, 0}, SIZE_MAX, timeout_ms);
}

KR_UNUSED static int kr_tls_goodbye(KrTls* t, int64_t limit) {
    KrMutex turn = {&t->turn};
    kr_mutex_lock(turn);
    KrTlsTry now = {.writes = true, .last = kr_time_left(limit) == 0};
    /* In the middle of a text, a goodbye would be wrong. The other side takes this for a cut. */
    int err = t->kept > 0 ? EPIPE : 0;
    while (err == 0) {
        int n = -1;
        if (kr_tls_start(t, &now)) {
            n = SSL_shutdown(t->ssl);
            kr_tls_end(t, &now, n >= 0 ? 1 : n); /* 0 means that the other side has not answered yet */
        }
        if (n >= 0) break;
        err = kr_tls_wait(t, &now, limit);
    }
    kr_tls_stop_writing(t, err != 0 ? err : EPIPE);
    kr_mutex_unlock(turn);
    return err;
}

/* Says goodbye, so the other side knows that nothing more will come. Reading still works. */
KR_UNUSED static int kr_tls_end_writing(KrTls* t, int64_t timeout_ms) {
    return kr_tls_goodbye(t, kr_time_limit(timeout_ms));
}

/* The last owner says goodbye and closes, so that the other side can still read everything, and
 * knows that it was everything. It takes no longer than the limit. Before that, an owner only
 * goes away. */
KR_UNUSED static void kr_tls_finish(KrTls** at, int64_t timeout_ms) {
    KrTls* t = *at;
    *at = NULL;
    if (t == NULL || atomic_fetch_sub(&t->users, 1) != 1) return;
    int64_t limit = kr_time_limit(timeout_ms);
    if (!t->closed) {
        kr_tls_goodbye(t, limit);
        kr_net_finish_by(&t->fd, limit);
    }
    kr_tls_free(t);
}

/* ---- Quiet visitors ---- */

/* What waits for a connection. The arguments for `run` follow. */
typedef struct KrTlsNote {
    int why; /* has to be the first, see `kr_net_park` */
    unsigned what; /* KR_POLL_IN or KR_POLL_OUT */
    KrTls* t;
    int64_t limit;
    void (*run)(void* args);
    size_t size;
    _Alignas(16) uint8_t args[];
} KrTlsNote;

/* Whether reading would give something, find the end, or fail. `must_ask` is for somebody who has waited: outside of a
 * task, the report doesn't get to events.h. */
KR_UNUSED static bool kr_tls_has(KrTls* t, bool must_ask) {
    KrTlsTry now = {.must_ask = must_ask};
    uint8_t first;
    if (!kr_tls_start(t, &now)) return true;
    kr_tls_end(t, &now, SSL_peek(t->ssl, &first, 1));
    return now.err != 0 || now.what != KR_SSL_ERROR_WANT_READ;
}

/* Like `kr_net_wait`. A part of a message, or a message of TLS itself, isn't something to read yet. */
KR_UNUSED static int kr_tls_wait_to_read(KrTls* t, int64_t timeout_ms) {
    int64_t limit = kr_time_limit(timeout_ms);
    /* A limit of 0 is the question whether something is there now. The report in events.h can be a moment old, so this
     * asks the system itself, and only once. */
    bool last = timeout_ms == 0;
    bool waited = last;
    while (!kr_tls_has(t, waited)) {
        if (last) return ETIMEDOUT;
        /* Waiting for something that is already there doesn't look at the clock. The last look begins after the limit. */
        last = waited && kr_time_left(limit) == 0;
        if (last) continue;
        int err = kr_net_wait_by(t->fd, limit, false);
        if (err != 0) return err;
        waited = true;
    }
    return 0;
}

/* Like `kr_net_end`. The other side takes that for a cut. */
KR_UNUSED static void kr_tls_end_all(KrTls* t) { kr_net_end(t->fd); }

KR_UNUSED static void kr_tls_wakes(void* args) {
    KrTlsNote* n = (KrTlsNote*)args;
    KrTls* t = n->t;
    int why = n->why;
    kr_sys_lock(&t->lock);
    bool closed = t->closed;
    kr_sys_unlock(&t->lock);
    if (closed) {
        why = EBADF;
    } else if (why == 0 && n->what == KR_POLL_IN) {
        /* After the limit, events.h can know nothing of what is there, see `kr_note_won`. */
        bool late = kr_time_left(n->limit) == 0;
        if (!kr_tls_has(t, late)) {
            /* That was only a part of a message, or a message of TLS itself. The limit stays the
             * same, so nobody can stay for ever by sending a little at a time.
             *
             * If the system has no room for that, `run` starts now and reading waits instead. */
            if (late) why = ETIMEDOUT;
            else if (kr_net_park_by(t->fd, KR_POLL_IN, n->limit, KR_NOTE_TRIES, kr_tls_wakes, n,
                                    sizeof(*n) + n->size) == 0) return;
        }
    }
    /* Whoever parked it is still an owner. If not, `run` may not use it any more. */
    if (atomic_fetch_sub(&t->users, 1) == 1) {
        kr_tls_free(t);
        why = EBADF;
    }
    memcpy(n->args, &why, sizeof(why));
    n->run(n->args);
}

KR_UNUSED static int kr_tls_park_by(KrTls* t, unsigned what, int64_t timeout_ms, void (*run)(void* args),
                                    const void* args, size_t size) {
    if (size < sizeof(int)) kr_fatal("the arguments have to start with a number");
    if (size > SIZE_MAX - sizeof(KrTlsNote)) kr_fatal("out of memory");
    size_t all = sizeof(KrTlsNote) + size;
    KrTlsNote* n = (KrTlsNote*)kr_xmalloc(all);
    memset(n, 0, sizeof(*n));
    n->what = what;
    n->t = kr_tls_share(t);
    n->limit = kr_time_limit(timeout_ms);
    n->run = run;
    n->size = size;
    memcpy(n->args, args, size);
    KrNoteLooks looks = KR_NOTE_LOOKS;
    /* AWS-LC can already have something that the system does not know about any more. */
    if (what == KR_POLL_IN) looks = kr_tls_has(t, false) ? KR_NOTE_SURE : KR_NOTE_TRIES;
    int err = kr_net_park_by(t->fd, what, n->limit, looks, kr_tls_wakes, n, all);
    if (err != 0) atomic_fetch_sub(&t->users, 1); /* the caller still has one */
    kr_free(n, all);
    return err;
}

/* Like `kr_net_park`, for a connection that may be quiet for a long time: this task should end
 * now, and `run` starts in a new one with a copy of `args`, which begins with an `int` that says
 * why. 0 means that there is something to read, or the end, or an error.
 *
 * A visitor who has connected but not said anything yet can wait too: use `kr_net_park`, and
 * then `kr_tls_accept` in `run`. */
KR_UNUSED static int kr_tls_park(KrTls* t, int64_t timeout_ms, void (*run)(void* args), const void* args,
                                 size_t size) {
    return kr_tls_park_by(t, KR_POLL_IN, timeout_ms, run, args, size);
}

/* Like `kr_net_park_to_write`, after `kr_tls_write_some` found no more room. */
KR_UNUSED static int kr_tls_park_to_write(KrTls* t, int64_t timeout_ms, void (*run)(void* args),
                                          const void* args, size_t size) {
    return kr_tls_park_by(t, KR_POLL_OUT, timeout_ms, run, args, size);
}

#endif /* KR_STD_TLS */
