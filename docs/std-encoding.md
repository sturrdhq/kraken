# std/encoding

Bytes as text, in hexadecimal or base64.

## Example

```kraken
import {
    decode_base64,
    decode_base64_url,
    decode_hex,
    encode_base64,
    encode_base64_url,
    encode_hex,
} from "std/encoding"
import { to_bytes, to_text } from "std/http"

fn main() {
    let raw = to_bytes("fo")
    let hex = encode_hex(&raw)
    let b64 = encode_base64(&raw)
    let b64_url = encode_base64_url(&raw)
    print(hex, b64, b64_url)

    let from_hex = decode_hex("666F") else []
    let from_b64 = decode_base64(&b64) else []
    let from_url = decode_base64_url(&b64_url) else []
    print(
        to_text(&from_hex) else str(""),
        to_text(&from_b64) else str(""),
        to_text(&from_url) else str(""),
    )

    // Strict canonical decoding rejects bad lengths, wrong padding, and non-zero trailing bits
    print(
        decode_hex("66f").is_none(),
        decode_base64("Zm8").is_none(),
        decode_base64("Zh==").is_none(),
        decode_base64_url("Zm8=").is_none(),
    )
}
//> 666f Zm8= Zm8
//> fo fo fo
//> true true true true
```

Every `decode` function gives `none` for a text with a mistake in it.

## Reference

Everything in `std/encoding`:

| Name | What it is |
| :--- | :--- |
| [`encode_hex`](#encode_hex) | Returns two hexadecimal digits for each byte, with small letters. |
| [`decode_hex`](#decode_hex) | Returns the bytes that these hexadecimal digits stand for. |
| [`encode_base64`](#encode_base64) | Returns the bytes as base64 text, with `=` at the end if it is needed. |
| [`encode_base64_url`](#encode_base64_url) | Returns the bytes as base64 text for addresses and names of files. |
| [`decode_base64`](#decode_base64) | Returns the bytes that a text from `encode_base64` stands for. |
| [`decode_base64_url`](#decode_base64_url) | Returns the bytes that a text from `encode_base64_url` stands for. |

## Functions

### encode_hex

```api
fn encode_hex(bytes: &[u8]) -> str
```

Returns two hexadecimal digits for each byte, with small letters.

### decode_hex

```api
fn decode_hex(text: &str) -> [u8]?
```

Returns the bytes that these hexadecimal digits stand for. Small and capital letters are both fine.
It is `none` if there is a digit without a second one, or anything else in the text, also a space.

### encode_base64

```api
fn encode_base64(bytes: &[u8]) -> str
```

Returns the bytes as base64 text, with `=` at the end if it is needed. This is the usual kind, for
example for an `Authorization` header or a picture in a page.

### encode_base64_url

```api
fn encode_base64_url(bytes: &[u8]) -> str
```

Returns the bytes as base64 text for addresses and names of files. It has `-` and `_` in the place of
`+` and `/`, and no `=`.

### decode_base64

```api
fn decode_base64(text: &str) -> [u8]?
```

Returns the bytes that a text from `encode_base64` stands for.

Each list of bytes has exactly one text, and everything else is `none`: spaces and line ends, a
missing `=`, the signs `-` and `_`, and a last letter with bits that are in no byte. So nobody can
write a signature or a token in a second way.

### decode_base64_url

```api
fn decode_base64_url(text: &str) -> [u8]?
```

Returns the bytes that a text from `encode_base64_url` stands for. It is as strict as
`decode_base64`, and a `=` at the end is `none` too.
