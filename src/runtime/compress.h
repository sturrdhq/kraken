/* ============================================================================
 * std/compress: gzip and its relatives
 *
 * Needs KRAKEN_RUNTIME_H, text.h and sys.h before it. The program has to be linked with
 * libdeflate (see libdeflate.rs).
 *
 * - It works on whole texts, not on streams.
 * - A call never waits, so in a task it keeps the thread. At level 6, 1 MB takes about 7 ms.
 * - Several tasks and threads can use it at the same time.
 * - If an answer has a secret in it, and also something that the visitor has chosen, do not pack
 *   it. Its size then tells something about the secret, even with TLS.
 *
 * A function that can fail returns an `int` like the ones in sys.h. Ask `kr_pack_err_kind` and
 * `kr_pack_err_text` about it, which also know the others.
 * ============================================================================ */
#ifndef KR_STD_COMPRESS
#define KR_STD_COMPRESS

#include <stdatomic.h>

/* ---- From libdeflate.h ----
 *
 * Only what this file uses. A test compares it with the real one. The last function is not in
 * libdeflate.h, but in its own lib/deflate_compress.h. */

struct libdeflate_compressor;
struct libdeflate_decompressor;

enum { KR_DEFLATE_OK = 0, KR_DEFLATE_NO_ROOM = 3 };

typedef size_t KrPackMost(struct libdeflate_compressor*, size_t);
typedef size_t KrPackBy(struct libdeflate_compressor*, const void*, size_t, void*, size_t);
/* These return an enum in libdeflate. So do not call them through a pointer: UBSan refuses that. */
typedef unsigned int KrUnpackBy(struct libdeflate_decompressor*, const void*, size_t, void*, size_t, size_t*,
                                size_t*);

KrPackMost libdeflate_gzip_compress_bound, libdeflate_zlib_compress_bound, libdeflate_deflate_compress_bound;
KrPackBy libdeflate_gzip_compress, libdeflate_zlib_compress, libdeflate_deflate_compress;
KrUnpackBy libdeflate_gzip_decompress_ex, libdeflate_zlib_decompress_ex, libdeflate_deflate_decompress_ex;

struct libdeflate_compressor* libdeflate_alloc_compressor(int);
void libdeflate_free_compressor(struct libdeflate_compressor*);
struct libdeflate_decompressor* libdeflate_alloc_decompressor(void);
void libdeflate_free_decompressor(struct libdeflate_decompressor*);
unsigned int libdeflate_get_compression_level(struct libdeflate_compressor*);

/* ---- Errors ---- */

#define KR_ERR_PACKED_BROKEN (-701) /* this is not packed like that, or a part is missing or wrong */

KR_UNUSED static KrErrKind kr_pack_err_kind(int err) { return kr_err_kind(err); }

KR_UNUSED static KrStr kr_pack_err_text(int err) {
    if (err != KR_ERR_PACKED_BROKEN) return kr_err_text(err);
    const char* text = "The packed data is damaged";
    return kr_str_from_view(kr_strview_lit(text, strlen(text)));
}

/* ---- Packing ---- */

typedef enum KrPacked {
    KR_PACKED_GZIP = 0,
    KR_PACKED_ZLIB,    /* HTTP calls this "deflate" */
    KR_PACKED_DEFLATE, /* only the packed bytes, without a check. Zip files have this inside. */
} KrPacked;

/* Packing needs 200 to 850 KB of memory for its work. Setting that up takes longer than packing a
 * small text. So a few stay for the next call. From level 10 it is 9 MB, and those do not stay. */
#define KR_PACKERS_KEPT 2u
#define KR_PACKERS_KEPT_LEVEL 9u

static _Atomic(struct libdeflate_compressor*) kr_packers[KR_PACKERS_KEPT];

KR_UNUSED static struct libdeflate_compressor* kr_packer_get(int level) {
    for (size_t i = 0; i < KR_PACKERS_KEPT; i++) {
        struct libdeflate_compressor* c = atomic_exchange(&kr_packers[i], NULL);
        if (c == NULL) continue;
        if (libdeflate_get_compression_level(c) == (unsigned int)level) return c;
        /* Put it back. Meanwhile somebody else may have put another one there. */
        libdeflate_free_compressor(atomic_exchange(&kr_packers[i], c));
    }
    struct libdeflate_compressor* c = libdeflate_alloc_compressor(level);
    if (c == NULL) kr_fatal("out of memory");
    return c;
}

/* The newest one comes first, and the oldest one has to go. The program may use other levels now. */
KR_UNUSED static void kr_packer_give(struct libdeflate_compressor* c) {
    if (libdeflate_get_compression_level(c) <= KR_PACKERS_KEPT_LEVEL) {
        for (size_t i = 0; i < KR_PACKERS_KEPT && c != NULL; i++) c = atomic_exchange(&kr_packers[i], c);
    }
    libdeflate_free_compressor(c);
}

/* Adds `data` to the end of `to`, packed. `data` must not point into `to`.
 *
 * `level` goes from 1 (fast) to 12 (small). 6 is a good one for most things. With 0 it does not
 * become smaller. Returns 0, or EINVAL if there is no such level. */
KR_UNUSED static int kr_pack(KrPacked as, int level, KrStrView data, KrStr* to) {
    if (level < 0 || level > 12) return EINVAL;
    static KrPackMost* const mosts[] = {
        libdeflate_gzip_compress_bound,
        libdeflate_zlib_compress_bound,
        libdeflate_deflate_compress_bound,
    };
    static KrPackBy* const packs[] = {
        libdeflate_gzip_compress,
        libdeflate_zlib_compress,
        libdeflate_deflate_compress,
    };
    struct libdeflate_compressor* c = kr_packer_get(level);
    kr_text_reserve(to, mosts[as](c, data.len));
    const void* in = data.len > 0 ? (const void*)data.ptr : "";
    size_t n = packs[as](c, in, data.len, to->ptr + to->len, to->cap - to->len);
    kr_packer_give(c);
    if (n == 0) kr_fatal("packing needs more room than libdeflate has said");
    to->len += n;
    return 0;
}

/* ---- Unpacking ---- */

/* 1 byte can become at most so many. */
#define KR_UNPACK_RATIO 1032u

/* How much could come out. This only decides how much room to try first. */
KR_UNUSED static size_t kr_unpack_guess(KrPacked as, KrStrView data) {
    size_t most = data.len < SIZE_MAX / KR_UNPACK_RATIO ? data.len * KR_UNPACK_RATIO : SIZE_MAX;
    size_t guess = data.len < most / 4u ? data.len * 4u : most;
    if (as == KR_PACKED_GZIP && data.len >= 4) {
        /* The last 4 bytes say it, if there is only one part. But that can be a lie. */
        const uint8_t* end = data.ptr + data.len - 4;
        guess = (size_t)end[0] | (size_t)end[1] << 8 | (size_t)end[2] << 16 | (size_t)end[3] << 24;
    }
    return guess < most ? guess : most;
}

/* Unpacks one part, and takes it away from `data` and from `most`. */
KR_UNUSED static int kr_unpack_part(struct libdeflate_decompressor* d, KrPacked as, KrStrView* data,
                                    size_t* most, KrStr* to) {
    const void* in = data->len > 0 ? (const void*)data->ptr : "";
    size_t want = kr_unpack_guess(as, *data);
    for (;;) {
        kr_text_reserve(to, want < *most ? want : *most);
        uint8_t nothing;
        uint8_t* out = to->ptr != NULL ? to->ptr + to->len : &nothing;
        size_t room = to->cap - to->len;
        if (room > *most) room = *most;
        size_t used = 0;
        size_t made = 0;
        unsigned int result;
        if (as == KR_PACKED_GZIP) {
            result = libdeflate_gzip_decompress_ex(d, in, data->len, out, room, &used, &made);
        } else if (as == KR_PACKED_ZLIB) {
            result = libdeflate_zlib_decompress_ex(d, in, data->len, out, room, &used, &made);
        } else {
            result = libdeflate_deflate_decompress_ex(d, in, data->len, out, room, &used, &made);
        }
        if (result == KR_DEFLATE_OK) {
            to->len += made;
            *most -= made;
            data->ptr += used;
            data->len -= used;
            return 0;
        }
        if (result != KR_DEFLATE_NO_ROOM) return KR_ERR_PACKED_BROKEN;
        if (room == *most) return KR_ERR_TOO_LARGE;
        /* It starts again with twice the room. So all tries together cost at most about three times
         * as much as one. */
        want = room < 32u ? 64u : room <= SIZE_MAX / 2u ? room * 2u : SIZE_MAX;
    }
}

/* Adds what is packed in `data` to the end of `to`, but at most `most` bytes. A few KB can become
 * many MB, so think about `most`. `data` must not point into `to`.
 *
 * With gzip there can be several parts, one after the other. All of them count for `most`. Anything
 * else after the end is an error.
 *
 * Returns 0, KR_ERR_PACKED_BROKEN or KR_ERR_TOO_LARGE. After an error, `to` has the same text as
 * before. */
KR_UNUSED static int kr_unpack(KrPacked as, KrStrView data, size_t most, KrStr* to) {
    struct libdeflate_decompressor* d = libdeflate_alloc_decompressor();
    if (d == NULL) kr_fatal("out of memory");
    size_t before = to->len;
    int err;
    do err = kr_unpack_part(d, as, &data, &most, to);
    while (err == 0 && data.len > 0 && as == KR_PACKED_GZIP);
    libdeflate_free_decompressor(d);
    if (err == 0 && data.len > 0) err = KR_ERR_PACKED_BROKEN;
    if (err != 0) to->len = before;
    return err;
}

#endif
