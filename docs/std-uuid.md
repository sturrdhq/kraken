# std/uuid

Ids that are different on all computers, without asking anybody for the next one.

## Example

```kraken
import "std/uuid"

fn main() {
    let id = uuid.v7()
    let text = f"{id}"
    print(text.len())

    let same = uuid.parse(&text) else err {
        print(err)
        return
    }
    print(same == id)
}
//> 36
//> true
```

An id looks like `0193f0c1-8d2a-7b14-a0c3-5e9d1f7b2c46`. It has 16 bytes, and follows RFC 9562.

- [`v7`](#v7) begins with the time, so newer ids come later. Take it for the keys of a database, which can add and find them faster.
- [`v4`](#v4) is random. Take it if nobody should see when the id was made, because everybody can read that from a `v7`.
- [`parse`](#parse) reads the usual form with hyphens, with large or small letters. Everything else is an error, also `{` and `}` around it or a space in front of it.

The random part comes from the system, as with [`os.random_bytes`](std-os.md#random_bytes), so nobody can guess the next id.

## In a map

A struct can't be the key of a [map](ref-maps.md), so use the number of the id. [`Uuid.from_number`](#uuidfrom_number) makes the id again:

```kraken
import "std/uuid"
import { Uuid } from "std/uuid"

struct User { id: Uuid, name: str }

fn main() {
    let ada = User(id: uuid.v7(), name: str("Ada"))
    let id = ada.id.copy()

    let mut users: [u128: User] = [:]
    users[ada.id.number()] = ada

    let found = users.get(id.number()) else { return }
    print(found.name)

    for number, user in &users { print(Uuid.from_number(number) == user.id) }
}
//> Ada
//> true
```

Like every struct, an id [moves](ref-ownership.md) when it is given away. `.copy()` makes a second one.

## The order

```kraken
import "std/uuid"

fn main() {
    let first = uuid.v7()
    let second = uuid.v7()
    let mut ids = [second.copy(), first.copy()]
    ids.sort_by(|a, b| a.is_before(b))
    print(ids[0] == first)
}
//> true
```

All ids that one program makes with `v7` are in the right order, also within the same millisecond and from several tasks. If the clock of the computer goes back, they count on from the last one until the clock is there again.

Two programs can make ids in the same millisecond. Their order can then be wrong, but 62 random bits keep them different.

## In JSON

An id is a text in [JSON](std-json.md), for reading and writing. A wrong one is an error that names the field:

```kraken
import "std/json"
import { Uuid } from "std/uuid"

struct User { id: Uuid, name: str }

fn main() {
    let text = "{\"id\": \"017F22E2-79B0-7CC3-98C4-DC0C0C07398F\", \"name\": \"Ada\"}"
    let user: User = json.parse(text) else { return }
    print(json.stringify(&user))

    let short = "{\"id\": \"017f\", \"name\": \"Ada\"}"
    let wrong: User = json.parse(short) else err {
        print(err)
        return
    }
    print(wrong.name)
}
//> {"id":"017f22e2-79b0-7cc3-98c4-dc0c0c07398f","name":"Ada"}
//> id: a UUID has 36 characters, and this text has 4 (line 1, column 8)
```

## Reference

Everything in `std/uuid`:

| Name | What it is |
| :--- | :--- |
| [`v4`](#v4) | A random id. |
| [`v7`](#v7) | An id that begins with the time, so that newer ones come later. |
| [`parse`](#parse) | Reads the usual form: 32 hexadecimal digits, with a hyphen after 8, 12, 16 and 20 of them. |
| [`Uuid`](#uuid) | An id with 16 bytes. |

## Functions

### v4

```api
fn v4() -> Uuid
```

A random id. All but 6 of its 128 bits are random.

### v7

```api
fn v7() -> Uuid
```

An id that begins with the time, so that newer ones come later.

All ids that one program makes are in the right order, also within the same millisecond and from several tasks. If the
clock of the computer goes back, they count on from the last one until the clock is there again. Two programs can make
ids in the same millisecond. Their order is then by chance, but 62 random bits keep them different.

There is room for 4,096 ids in a millisecond. A program that makes more of them runs ahead of the clock: 2,000,000 ids
from 4 tasks took 0.3 seconds on Linux, and the time in the last one was 0.2 seconds too late.

Everybody who sees the id can read when it was made. Use `v4` where that is a problem.

### parse

```api
fn parse(text: &str) -> Uuid fails str
```

Reads the usual form: 32 hexadecimal digits, with a hyphen after 8, 12, 16 and 20 of them.

Large and small letters are fine. Everything else is refused: no hyphens, `{` and `}` around it, `urn:uuid:` or a space
in front of it. All versions can be read, also an id with only zeros.

## Uuid

```api
struct Uuid
```

An id with 16 bytes. `v4`, `v7` and `parse` make one.

### Uuid.bytes

```api
fn bytes(&self) -> [u8; 16]
```

All 16 bytes, in the order in which the text shows them.

### Uuid.from_bytes

```api
fn from_bytes(bytes: &[u8; 16]) -> Uuid
```

The id with these bytes. All of them are fine, also if they say another version than 4 or 7.

### Uuid.number

```api
fn number(&self) -> u128
```

The id as one number, for the key of a map. A larger number is an id that comes later.

### Uuid.from_number

```api
fn from_number(number: u128) -> Uuid
```

The id with this `number`.

### Uuid.is_before

```api
fn is_before(&self, other: &Uuid) -> bool
```

Whether this id comes first: `ids.sort_by(|a, b| a.is_before(b))`. The order is the same as for the texts.
