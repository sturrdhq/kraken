# std/crypto

Encryption, signatures, passwords and keys. For a plain SHA-256, see [`std/hash`](std-hash.md).

## What to use

| Task | Function |
| :--- | :--- |
| Store a password | [`argon2id`](#argon2id) |
| Encrypt something with a key | [`chacha20_poly1305_seal`](#chacha20_poly1305_seal) |
| Agree on a key with somebody else | [`x25519_checked`](#x25519_checked) |
| Sign, so that anybody can check it | [`ed25519_sign`](#ed25519_sign) |
| Sign with a secret that both sides know | [`hmac_sha256`](#hmac_sha256) |
| Make keys out of another key | [`hkdf_sha256`](#hkdf_sha256) |
| Compare a secret | [`constant_time_eq`](#constant_time_eq) |

Random bytes for keys come from [`os.random_bytes`](std-os.md#random_bytes).

## Encrypt

A nonce is a number that must never be used twice with the same key. It isn't secret, and it is sent together with the result.

```kraken
import "std/crypto"
import "std/os"

fn main() fails str {
    let mut key = [0u8; 32]
    let mut nonce = [0u8; 12]
    let random = os.random_bytes(44)
    for i in 0..32 { key[i] = random[i] }
    for i in 0..12 { nonce[i] = random[32 + i] }

    let secret = crypto.chacha20_poly1305_seal(&key, &nonce, "".bytes(), "hello".bytes())
    let bytes = try crypto.chacha20_poly1305_open(&key, &nonce, "".bytes(), &secret)
    print(str.from_utf8(&bytes) else str(""))
}
//> hello
```

If anybody changed a byte, `chacha20_poly1305_open` fails.

## Passwords

Never store a password itself, and not its SHA-256 either. `argon2id` is slow on purpose, so that guessing takes long. Store the salt together with the result.

```kraken
import "std/crypto"
import "std/os"

fn main() fails str {
    let salt = os.random_bytes(16)
    let stored = try crypto.argon2id("secret".bytes(), &salt, 2, 19456, 1, 32)
    let again = try crypto.argon2id("secret".bytes(), &salt, 2, 19456, 1, 32)
    print(crypto.constant_time_eq(&stored, &again))
}
//> true
```

## Reference

Everything in `std/crypto`:

| Name | What it is |
| :--- | :--- |
| [`argon2id`](#argon2id) | Derives `out_len` bytes using RFC 9106 Argon2id (version 0x13). |
| [`chacha20_poly1305_seal`](#chacha20_poly1305_seal) | Encrypts and authenticates `plaintext` with RFC 8439 ChaCha20-Poly1305 AEAD. |
| [`chacha20_poly1305_open`](#chacha20_poly1305_open) | Verifies and decrypts an RFC 8439 ChaCha20-Poly1305 ciphertext-and-tag buffer. |
| [`constant_time_eq`](#constant_time_eq) | Compares two byte slices in constant time with respect to their contents. |
| [`x25519`](#x25519) | Computes the RFC 7748 X25519 scalar multiplication `scalar * point` on Curve25519. |
| [`x25519_public_key`](#x25519_public_key) | Derives the 32-byte RFC 7748 X25519 public key from a 32-byte secret key. |
| [`x25519_checked`](#x25519_checked) | Computes RFC 7748 X25519 Diffie-Hellman and fails if the resulting shared secret is all zeros. |
| [`ed25519_public_key`](#ed25519_public_key) | Derives the 32-byte RFC 8032 Ed25519 public key corresponding to a 32-byte secret `seed`. |
| [`ed25519_sign`](#ed25519_sign) | Signs `msg` with the 32-byte secret `seed` according to RFC 8032 pure Ed25519, returning a 64-byte signature `(R \|\| S)`. |
| [`ed25519_verify`](#ed25519_verify) | Verifies an RFC 8032 pure Ed25519 `signature` over `msg` against `public_key`. |
| [`hmac_sha256`](#hmac_sha256) | Computes the RFC 2104 / RFC 4231 HMAC-SHA256 authentication tag for `data` under `key`. |
| [`hmac_sha256_verify`](#hmac_sha256_verify) | Verifies an HMAC-SHA256 `tag` against `key` and `data` in constant time. |
| [`hmac_sha512`](#hmac_sha512) | Computes the RFC 2104 / RFC 4231 HMAC-SHA512 authentication tag for `data` under `key`. |
| [`hmac_sha512_verify`](#hmac_sha512_verify) | Verifies an HMAC-SHA512 `tag` against `key` and `data` in constant time. |
| [`hkdf_sha256_extract`](#hkdf_sha256_extract) | Performs the RFC 5869 HKDF-Extract step using HMAC-SHA256, returning a 32-byte pseudorandom key. |
| [`hkdf_sha256_expand`](#hkdf_sha256_expand) | Performs the RFC 5869 HKDF-Expand step using HMAC-SHA256 to derive `len` bytes of keying material from `prk` and context `info`. |
| [`hkdf_sha256`](#hkdf_sha256) | Runs RFC 5869 HKDF-SHA256 (extract followed by expand) to derive `len` bytes of key material. |
| [`pbkdf2_hmac_sha256`](#pbkdf2_hmac_sha256) | Derives `out_len` bytes using RFC 2898 / RFC 8018 PBKDF2-HMAC-SHA256. |
| [`sha512`](#sha512) | Computes the FIPS 180-4 SHA-512 digest of `data`. |
| [`sha512_hex`](#sha512_hex) | Computes the FIPS 180-4 SHA-512 digest of `data` formatted as 128 lowercase hexadecimal digits. |
| [`Sha512`](#sha512-1) | Incremental FIPS 180-4 SHA-512 hasher. |

## Functions

### argon2id

```api
fn argon2id(password: &[u8], salt: &[u8], time_cost: u32, memory_kib: u32, parallelism: u32, out_len: usize) -> [u8] fails str
```

Derives `out_len` bytes using RFC 9106 Argon2id (version 0x13).

Validates all parameters before allocating memory:
- `time_cost >= 1`
- `parallelism >= 1` (and at most 16777215)
- `memory_kib >= 8 * parallelism`
- `out_len >= 4`
- `salt.len() >= 8`

Recommended OWASP baseline for password hashing: `time_cost = 2`, `memory_kib = 19456` (19 MiB),
`parallelism = 1`, `out_len = 32`.

### chacha20_poly1305_seal

```api
fn chacha20_poly1305_seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> [u8]
```

Encrypts and authenticates `plaintext` with RFC 8439 ChaCha20-Poly1305 AEAD.

Returns the ciphertext concatenated with the 16-byte Poly1305 authentication tag.
Never reuse the same `(key, nonce)` pair for different messages.

### chacha20_poly1305_open

```api
fn chacha20_poly1305_open(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], ciphertext_and_tag: &[u8]) -> [u8] fails str
```

Verifies and decrypts an RFC 8439 ChaCha20-Poly1305 ciphertext-and-tag buffer.

Verifies the trailing 16-byte Poly1305 tag in constant time before decrypting. Fails without
returning any plaintext if the input is shorter than 16 bytes or the tag does not match.

### constant_time_eq

```api
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool
```

Compares two byte slices in constant time with respect to their contents.

Returns `false` immediately if the slices have different lengths. When the lengths match, every
byte is inspected without early exit so timing does not reveal the position of the first
differing byte.

### x25519

```api
fn x25519(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32]
```

Computes the RFC 7748 X25519 scalar multiplication `scalar * point` on Curve25519.

Applies RFC 7748 scalar clamping and masks bit 255 of `point` before running a constant-time
Montgomery ladder. Callers performing Diffie-Hellman key agreement should use `x25519_checked`
or verify that the output is not all zeros (which indicates a contributory low-order point).

### x25519_public_key

```api
fn x25519_public_key(secret: &[u8; 32]) -> [u8; 32]
```

Derives the 32-byte RFC 7748 X25519 public key from a 32-byte secret key.

### x25519_checked

```api
fn x25519_checked(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] fails str
```

Computes RFC 7748 X25519 Diffie-Hellman and fails if the resulting shared secret is all zeros.

An all-zero result indicates that `point` is a low-order Curve25519 point and must be rejected
during key agreement per RFC 7748 Section 6.1.

### ed25519_public_key

```api
fn ed25519_public_key(seed: &[u8; 32]) -> [u8; 32]
```

Derives the 32-byte RFC 8032 Ed25519 public key corresponding to a 32-byte secret `seed`.

### ed25519_sign

```api
fn ed25519_sign(seed: &[u8; 32], msg: &[u8]) -> [u8; 64]
```

Signs `msg` with the 32-byte secret `seed` according to RFC 8032 pure Ed25519, returning a
64-byte signature `(R || S)`.

### ed25519_verify

```api
fn ed25519_verify(public_key: &[u8; 32], msg: &[u8], signature: &[u8; 64]) -> bool
```

Verifies an RFC 8032 pure Ed25519 `signature` over `msg` against `public_key`.

Rejects non-canonical `S >= L`, non-canonical encoded point coordinates (`y >= p` or `x == 0`
with negative sign bit), and encodings that do not lie on the Ed25519 curve.

### hmac_sha256

```api
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32]
```

Computes the RFC 2104 / RFC 4231 HMAC-SHA256 authentication tag for `data` under `key`.

### hmac_sha256_verify

```api
fn hmac_sha256_verify(key: &[u8], data: &[u8], tag: &[u8]) -> bool
```

Verifies an HMAC-SHA256 `tag` against `key` and `data` in constant time.

### hmac_sha512

```api
fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; 64]
```

Computes the RFC 2104 / RFC 4231 HMAC-SHA512 authentication tag for `data` under `key`.

### hmac_sha512_verify

```api
fn hmac_sha512_verify(key: &[u8], data: &[u8], tag: &[u8]) -> bool
```

Verifies an HMAC-SHA512 `tag` against `key` and `data` in constant time.

### hkdf_sha256_extract

```api
fn hkdf_sha256_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32]
```

Performs the RFC 5869 HKDF-Extract step using HMAC-SHA256, returning a 32-byte pseudorandom key.

An empty `salt` is equivalent to 32 zero bytes as specified by RFC 5869.

### hkdf_sha256_expand

```api
fn hkdf_sha256_expand(prk: &[u8; 32], info: &[u8], len: usize) -> [u8] fails str
```

Performs the RFC 5869 HKDF-Expand step using HMAC-SHA256 to derive `len` bytes of keying
material from `prk` and context `info`.

Fails if `len > 255 * 32` (8160 bytes).

### hkdf_sha256

```api
fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[u8], len: usize) -> [u8] fails str
```

Runs RFC 5869 HKDF-SHA256 (extract followed by expand) to derive `len` bytes of key material.

Fails if `len > 255 * 32` (8160 bytes).

### pbkdf2_hmac_sha256

```api
fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32, out_len: usize) -> [u8] fails str
```

Derives `out_len` bytes using RFC 2898 / RFC 8018 PBKDF2-HMAC-SHA256.

Fails if `iterations == 0`, `out_len == 0`, or `out_len` exceeds `(2^32 - 1) * 32`.

### sha512

```api
fn sha512(data: &[u8]) -> [u8; 64]
```

Computes the FIPS 180-4 SHA-512 digest of `data`.

### sha512_hex

```api
fn sha512_hex(data: &[u8]) -> str
```

Computes the FIPS 180-4 SHA-512 digest of `data` formatted as 128 lowercase hexadecimal digits.

## Sha512

```api
struct Sha512
```

Incremental FIPS 180-4 SHA-512 hasher.

Feed arbitrarily chunked input with `update` and obtain the 64-byte digest with `finish`.
Calling `finish` does not alter the hasher state, so it can be called more than once or
followed by further `update` calls.

### Sha512.new

```api
fn new() -> Sha512
```

Creates a new SHA-512 hasher initialized with the FIPS 180-4 initial hash values.

### Sha512.update

```api
fn update(&mut self, data: &[u8])
```

Absorbs `data` into the running SHA-512 hash.

### Sha512.finish

```api
fn finish(&self) -> [u8; 64]
```

Returns the 64-byte SHA-512 digest of all bytes absorbed so far without mutating `self`.
