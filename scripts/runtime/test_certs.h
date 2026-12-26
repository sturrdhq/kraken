/* Certificates for tests, made when the test runs. Needs `CHECK`. */
#include <openssl/rsa.h>
#include <openssl/x509v3.h>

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

static void add_extension(X509* x, int nid, const char* value) {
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
    add_extension(x, NID_basic_constraints, hosts == NULL ? "critical,CA:TRUE" : "critical,CA:FALSE");
    if (hosts != NULL) add_extension(x, NID_subject_alt_name, hosts);
    CHECK(X509_sign(x, by_key != NULL ? by_key : key, EVP_sha256()) > 0, "signature");
    return x;
}
