# Web Services

Load an address, or use the API of another service.

## Load an address

```kraken check
import "std/http"

fn main() {
    let page = http.get("https://example.com") else err {
        print("It didn't work:", err)
        return
    }
    print(page.text())
}
```

[`http.get`](std-http.md#get) waits for the whole [`Answer`](std-http.md#answer):

| | |
| :--- | :--- |
| `page.text()` | The body as text |
| `page.json()` | The body as JSON, in a struct |
| `page.body` | The body as bytes, for example of a picture |
| `page.status` | The number, such as 200 |
| `page.headers.get("etag")` | A header, or `none` |

The address has to start with `https://` or `http://`.

## Send and read JSON

[`Call`](std-http.md#call) is for everything else. Add what the service needs, and send it at the end:

```kraken check
import { Call, CallError } from "std/http"

struct Question { text: str }
struct Reply { text: str }

fn ask(text: &str, key: &str) -> Reply fails CallError {
    let question = Question(text: str(text))
    return try Call.post("https://api.example.com/ask")
        .bearer(key)
        .json(&question)
        .read_json()
}
```

- **`read_json`** sends the call and puts the answer into the struct. If the answer has more fields, they are left out.
- **`send`** gives the whole `Answer` instead.
- **`bearer`** is how most services want their key. For another header, use `.header("x-api-key", key)`.
- **`form`** sends fields like a form on a page, and **`body`** sends any bytes.

A key doesn't belong in the code. [`os.env`](std-os.md#env) reads it from an environment variable.

## Put values into an address

Use `part` and `query` for every value that isn't your own:

```kraken check
import { Answer, Call, CallError } from "std/http"

fn weather(city: &str, day: &str) -> Answer fails CallError {
    return try Call.get("https://api.example.com/weather")
        .part(city)
        .query("day", day)
        .send()
}
```

`weather("New York", "today")` loads `/weather/New%20York?day=today`. With an `f"..."`, somebody could type `../admin` as the city and get to another place.

## If it doesn't work

An answer such as 404 or 500 is an error too. `is_status` finds the one that you expect:

```kraken check
import { Call, CallError } from "std/http"

struct User { name: str }

fn find_user(id: &str) -> User? fails CallError {
    let call = Call.get("https://api.example.com/users").part(id)
    let user: User = call.read_json() else err {
        if err.is_status(404) { return none }
        fail err
    }
    return user
}
```

Printed, an error says what happened: `404 Not Found from https://api.example.com/users/7: no such user`. What comes after the `?` of an address isn't in it, because a key can be there.

To send a call again, look at the [error](std-http.md#callerror) first:

| Error | To send it again |
| :--- | :--- |
| `WrongCall`, `NoSuchHost`, `NotConnected`, `NotTrusted` | Safe, because the service hasn't received it |
| All others | The service may have done it already, so don't send a payment twice |

## Limits

| | Without a word from you | To change it |
| :--- | :--- | :--- |
| Time, for all of it | 60 seconds | `.timeout_ms(5000)` |
| Size of the answer | 10 MB | `.max_bytes(1000000)` |
| Redirects, for `get` and `head` | 10 | `.redirects(0)` |

The certificate of an `https://` address is always checked. For a server of your own with a certificate of its own, use [`.trust(..)`](std-http.md#calltrust).

## Connections

After a call, its connection stays open, and the next call to the same server uses it. That is faster, above all with `https://`, and there is nothing to set up. All of the program shares these connections, also its libraries.

A kept connection is closed by the server, or with the next call after it has waited for 50 seconds. If a server says that it waits less, that counts.

Now and then, a server closes a connection at the very moment when the next call is on its way. Then `get`, `head`, `put` and `delete` are sent again over a new one, and you don't see anything of it. `post` and `patch` aren't, because the server may have done it already. They fail with `CallError.Broken`.

## Several at once

Start a [task](concurrency.md) for each call. Then they take as long as the slowest one:

```kraken check
import "std/http"
import "std/sync"

fn size_of(address: &str) -> usize {
    let page = http.get(address) else _ { return 0 }
    return page.body.len()
}

fn main() {
    let first = sync.spawn(|| size_of("https://example.com"))
    let second = sync.spawn(|| size_of("https://example.org"))
    print(first.wait() + second.wait())
}
```

## See also

- [`std/http`](std-http.md#call): every function of `Call`
- [`std/json`](std-json.md): how structs become JSON
- [Web Apps](building-web-apps.md): a server of your own
