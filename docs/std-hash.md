# std/hash

SHA-256, and signatures with a secret key. For other hashes, encryption and passwords, see [`std/crypto`](std-crypto.md).

## Hash

```kraken
import { sha256_hex, Sha256 } from "std/hash"
import { encode_hex } from "std/encoding"

fn main() {
    print(sha256_hex("abc".bytes())[0..16])

    let mut pieces = Sha256.new()
    pieces.update("a".bytes())
    pieces.update("bc".bytes())
    let hash = pieces.finish()
    print(encode_hex(&hash)[0..16])
}
//> ba7816bf8f01cfea
//> ba7816bf8f01cfea
```

## Sign a value

A signature proves that a value, such as one in a cookie, hasn't been changed. Compare signatures only with [`constant_time_eq`](#constant_time_eq).

```kraken
import { decode_base64_url, encode_base64_url, encode_hex } from "std/encoding"
import { Sha256, constant_time_eq, hmac_sha256, sha256, sha256_hex } from "std/hash"
import to_bytes from "std/http"

fn to_list(digest: &[u8; 32]) -> [u8] {
    let mut out: [u8] = []
    for byte in digest { out.push(byte) }
    return out
}

fn main() {
    let msg = to_bytes("abc")
    print(sha256_hex(&msg))

    // Streaming Sha256: finish() doesn't mutate the hasher
    let mut h = Sha256.new()
    h.update(&to_bytes("ab"))
    let mid = h.finish()
    h.update(&to_bytes("c"))
    print(mid == sha256(&to_bytes("ab")), h.finish() == sha256(&msg))

    // Sign with HMAC-SHA256, copy [u8; 32] into [u8], and verify in constant time
    let key = to_bytes("a secret key")
    let payload = to_bytes("user=ada")
    let expected = to_list(&hmac_sha256(&key, &payload))
    let token = encode_base64_url(&expected)

    let valid = decode_base64_url(&token) else []
    let mut tampered = valid.copy()
    tampered[0] ^= 1
    print(
        encode_hex(&expected).len(),
        constant_time_eq(&expected, &valid),
        constant_time_eq(&expected, &tampered),
    )
}
//> ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
//> true true
//> 64 true false
```

## Reference

Everything in `std/hash`:

| Name | What it is |
| :--- | :--- |
| [`sha256`](#sha256) | Returns the SHA-256 hash of the bytes. |
| [`sha256_hex`](#sha256_hex) | Returns the SHA-256 hash as 64 hexadecimal digits with small letters, as other programs show it. |
| [`hmac_sha256`](#hmac_sha256) | Returns the HMAC-SHA256 of the data: a signature that only somebody with the key can make or check. |
| [`constant_time_eq`](#constant_time_eq) | Returns whether the bytes are the same. |
| [`Sha256`](#sha256-1) | Works out the SHA-256 hash of bytes that come in pieces, such as a long file. |

## Functions

### sha256

```api
fn sha256(data: &[u8]) -> [u8; 32]
```

Returns the SHA-256 hash of the bytes. The same bytes always have the same hash, and nobody can find
other bytes with that hash.

Don't use it for passwords. It is so fast that somebody who has the hash can try billions of them.

### sha256_hex

```api
fn sha256_hex(data: &[u8]) -> str
```

Returns the SHA-256 hash as 64 hexadecimal digits with small letters, as other programs show it.

### hmac_sha256

```api
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32]
```

Returns the HMAC-SHA256 of the data: a signature that only somebody with the key can make or check.
The key can have any length, and a good one has 32 random bytes.

Compare a signature from somebody else only with `constant_time_eq`, never with `==`.

### constant_time_eq

```api
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool
```

Returns whether the bytes are the same. It always looks at all of them, so the time it takes doesn't
tell how many of the first bytes are right. With `==`, somebody could find out a signature byte by
byte. Lists with different lengths are `false` at once, so the length isn't a secret.

## Sha256

```api
struct Sha256
```

Works out the SHA-256 hash of bytes that come in pieces, such as a long file. It doesn't matter how
the bytes are cut into pieces, and it doesn't keep them.

```api
let mut hash = Sha256.new()
hash.update(&first)
hash.update(&second)
let bytes = hash.finish()
```

### Sha256.new

```api
fn new() -> Sha256
```

Starts a new hash.

### Sha256.update

```api
fn update(&mut self, data: &[u8])
```

Adds these bytes after the ones that came before.

### Sha256.finish

```api
fn finish(&self) -> [u8; 32]
```

Returns the hash of all bytes until now. The hasher itself doesn't change, so more bytes can come
after them.
