# std/json

Reads and writes JSON. A struct needs no code for it.

## Example

```kraken
import "std/json"

struct Team { name: str, users: [User] }

struct User { id: int, name: str, role: str? }

fn main() {
    let text = "{\"name\": \"Core\", \"users\": [{\"id\": 7, \"name\": \"Ada\"}]}"
    let team: Team = json.parse(text) else err {
        print(err)
        return
    }
    for user in &team.users { print(user.name, user.role else "guest") }
    print(json.stringify(&team))
}
//> Ada guest
//> {"name":"Core","users":[{"id":7,"name":"Ada","role":null}]}
```

- [`json.parse`](#parse) reads text into the type that is expected, here `Team`.
- [`json.stringify`](#stringify) writes any value, and [`json.pretty`](#pretty) writes it over several lines.
- To read JSON without a struct, use [`Json`](#json-without-a-struct).

## Which types

| Type | In JSON |
| :--- | :--- |
| A struct | An object, with the fields in their order |
| An enum | [Text, or an object](#enums) |
| `[T]`, `[T; 3]` | An array |
| `[str: T]`, `[int: T]` | An object. Its members have no fixed order |
| [`Deque`](std-collections.md#deque), [`Set`](std-collections.md#set) | An array. A `Set` has no fixed order |
| [`BTreeMap`](std-collections.md#btreemap) | An object, in the order of the keys |
| `str`, `char` | Text |
| A number, `bool` | The same |
| `T?` | The value, or `null` |
| `Json` | Anything |

They can be combined in any way. A pointer such as `&str` can be written, but not read.

The names in an object are text. So the key of a map has to be a text, a whole number of up to 64 bits, an enum without values, or a type that is a text in JSON, such as a [`Uuid`](std-uuid.md):

```kraken
import "std/json"

enum Color { Red, Green }

fn main() {
    let stock: [Color: int] = [Color.Green: 2]
    print(json.stringify(&stock))
}
//> {"Green":2}
```

Functions can't have JSON. The compiler says which field is the problem.

## Enums

An enum without values is a text. If one of the variants has values, each variant is an object with a `type`:

```kraken
import "std/json"

enum Light { Red, Green }

enum Shape {
    Circle(r: float)
    Num(int)
    Pair(int, str)
    Empty
}

fn main() {
    print(json.stringify(&[Light.Red, Light.Green]))
    for shape in [Shape.Circle(r: 1.5), Shape.Num(5), Shape.Pair(1, "a"), Shape.Empty] {
        print(json.stringify(&shape))
    }
    let shape: Shape = json.parse("{\"type\": \"Circle\", \"r\": 2}") else err {
        print(err)
        return
    }
    print(shape)
}
//> ["Red","Green"]
//> {"type":"Circle","r":1.5}
//> {"type":"Num","value":5}
//> {"type":"Pair","value":[1,"a"]}
//> {"type":"Empty"}
//> Circle(2)
```

- Values with names are members of the object. Without names, they are in `value`: one as it is, several as an array.
- Reading takes both forms for every enum, `"Empty"` and `{"type": "Empty"}`. So a program can still read its old files when a variant gets its first value.
- `type` can stand anywhere in the object. It is fastest at the beginning, where `stringify` writes it.
- A variant can have [another name](#other-names-and-fields-that-arent-always-written) in JSON: `"Circle": [Field.Name("circle")]`. The values in it always have their own names.
- A value in a variant can't be called `type`. For another form, such as `kind` instead of `type`, write [`encode` and `decode`](#a-form-of-its-own).

## Reading is strict

| In the text | What happens |
| :--- | :--- |
| A field is missing | It gets its [default value](ref-structs.md#default-values). Without one, it is `none` for a `T?`, and an error for everything else |
| A field is `null` | An error. For a `T?`, it is `none` |
| A name that the struct doesn't have | It is skipped |
| The same name twice | An error for a field of the struct, and in a map. A [`Json`](#json-without-a-struct) takes it |
| `7.0` for an `int` | It is 7. For `7.5`, there is an error |
| A number that doesn't fit, such as 300 for a `u8` | An error |

The error says where the mistake is:

```kraken
import "std/json"

struct User { name: str, age: u8 }

fn main() {
    let texts = [
        "[{\"name\": \"Ada\", \"age\": 36}]",
        "[{\"name\": \"Ada\", \"age\": \"x\"}]",
        "[{\"name\": \"Ada\", \"age\": 300}]",
        "[{\"name\": \"Ada\"}]",
        "[{",
    ]
    for text in texts {
        let users: [User] = json.parse(text) else err {
            print(err)
            continue
        }
        print(users)
    }
}
//> [User(name: "Ada", age: 36)]
//> [0].age: expected a number, found "x" (line 1, column 25)
//> [0].age: 300 doesn't fit in a u8, which goes from 0 to 255 (line 1, column 25)
//> [0]: `age` is missing (line 1, column 2)
//> line 1, column 3: expected a name in double quotes, but the text ended
```

## Other names, and fields that aren't always written

An `impl Codable` says what is different. The other fields work as usual:

```kraken
import { Codable, Field } from "std/json"
import "std/json"

struct Member { id: int, name: str, password: str?, nick: str?, tags: [str] }

impl Codable for Member {
    fn fields() -> [&str: [Field]] {
        return [
            "id": [Field.Name("user_id")],
            "password": [Field.Omit],
            "nick": [Field.OmitNone],
            "tags": [Field.OmitEmpty],
        ]
    }
}

fn main() {
    let ada = Member(
        id: 7,
        name: "Ada",
        password: "secret",
        nick: none,
        tags: [],
    )
    print(json.stringify(&ada))
}
//> {"user_id":7,"name":"Ada"}
```

| | Writing | Reading |
| :--- | :--- | :--- |
| `Name("user_id")` | Uses this name | Uses this name only |
| `Omit` | Never | As usual |
| `OmitNone` | Not if it is `none` | If it is missing, it is `none` |
| `OmitEmpty` | Not if it is `none`, or an empty text, list, map, `Set`, `Deque` or `BTreeMap` | If it is missing, it is empty |

- The compiler reads the list, so write it out in one `return`, without variables and calls. It costs nothing at run time.
- A field can have several, as in `[Field.Name("t"), Field.OmitEmpty]`.
- 0 and `false` are always written. `OmitEmpty` for a number is an error, because it would do nothing.
- If a field is missing, `OmitNone` and `OmitEmpty` count more than its [default value](ref-structs.md#default-values). So what wasn't written comes back as it was.
- A field with `Omit` is never written, so its value can't come back. Give it a default value or a `?`. Otherwise, reading the text again is an error.
- If the value of a field with `Omit` is wrong, the error doesn't show the value. So a password doesn't get into a log that way.

With [default values](ref-structs.md#default-values), a file with settings only has to say what is different:

```kraken
import "std/json"

struct Settings {
    host: str
    port: int = 8080
    tags: [str] = ["new"]
}

fn main() {
    let text = "{\"host\": \"a.org\", \"tags\": []}"
    let settings: Settings = json.parse(text) else err {
        print(err)
        return
    }
    print(settings)
    print(json.stringify(&settings))
}
//> Settings(host: "a.org", port: 8080, tags: [])
//> {"host":"a.org","port":8080,"tags":[]}
```

The value in the text always counts, and writing doesn't leave a default value out.

## A form of its own

A type that is something else in JSON has `encode` and `decode` instead of `fields`. This date is a text:

```kraken
import Codable from "std/json"
import "std/json"

struct Date { year: int, month: int, day: int }

impl Codable for Date {
    fn encode(&self) -> str { return f"{self.year}-{self.month:02}-{self.day:02}" }

    fn decode(text: &str) -> Date fails str {
        let parts = text.split("-")
        if parts.len() != 3 { fail f"expected a date, found `{text}`" }
        let year = parts[0].parse_int() else { fail "the year is no number" }
        let month = parts[1].parse_int() else { fail "the month is no number" }
        let day = parts[2].parse_int() else { fail "the day is no number" }
        return Date(year: year, month: month, day: day)
    }
}

struct User { name: str, born: Date }

fn main() {
    for text in [
        "{\"name\": \"Ada\", \"born\": \"1815-12-10\"}",
        "{\"name\": \"Ada\", \"born\": \"soon\"}",
    ] {
        let user: User = json.parse(text) else err {
            print(err)
            continue
        }
        print(user.born.year, json.stringify(&user))
    }
}
//> 1815 {"name":"Ada","born":"1815-12-10"}
//> born: expected a date, found `soon` (line 1, column 25)
```

- `encode` can give anything that has JSON: a text, a number, a list, another struct or a [`Json`](#json).
- `decode` takes the same type, or a `&str` for a text. If it can't go wrong, leave `fails str` out.
- Both count everywhere: in a field, a list, a map and an optional.
- It costs the call of the function, and nothing else.

An enum can have a form of its own too:

```kraken
import Codable from "std/json"
import "std/json"

enum State {
    Open
    Late(days: int)
}

impl Codable for State {
    fn encode(&self) -> str {
        when self {
            Open { return "open" }
            Late(days) { return f"late {days}" }
        }
    }

    fn decode(text: &str) -> State fails str {
        if text == "open" { return State.Open }
        if let rest = text.strip_prefix("late ") {
            let days = rest.parse_int() else { fail "no number after `late`" }
            return State.Late(days)
        }
        fail f"`{text}` is no state"
    }
}

fn main() {
    let states: [State] = json.parse("[\"open\", \"late 3\"]") else err {
        print(err)
        return
    }
    print(states)
    print(json.stringify(&states))
}
//> [Open, Late(3)]
//> ["open","late 3"]
```

For only one direction, write `impl Encodable` with `encode`, or `impl Decodable` with `decode`.

### A type with many values

`encode` can give a [`ListOf`](#listof) anything that a loop can go over, and `decode` can take [`Items`](#items). Then each value goes to its place as soon as it is read, without a list in between:

```kraken
import { Codable, Items, ListOf } from "std/json"
import "std/json"

struct Stack[T] { items: [T] }

impl Codable for Stack[T] {
    fn encode(&self) -> ListOf[&[T]] { return ListOf(&self.items) }

    fn decode(items: Items[T]) -> Stack[T] {
        let mut stack: Stack[T] = Stack(items: [])
        for item in items { stack.items.push(item) }
        return stack
    }
}

fn main() {
    let stack: Stack[int] = json.parse("[1, 2, 3]") else err {
        print(err)
        return
    }
    print(stack.items.len(), json.stringify(&stack))
}
//> 3 [1,2,3]
```

For an object, there are [`ObjectOf`](#objectof) and [`Members`](#members). Each member has a `key` and a `value`.

## Private fields

JSON shows and sets every field. So for a struct with [private](ref-modules.md#pub) fields, it works only in the module of the struct. To allow it everywhere, name each private field in `fields()`. `"email": []` is enough:

```kraken project
// file: main.kr
import User from "users"
import "std/json"

fn main() { print(json.stringify(&User.new("a@example.com"))) }
// file: users.kr
import { Codable, Field } from "std/json"

pub struct User {
    email: str

    pub fn new(email: &str) -> User { return User(email: email.copy()) }
}

impl Codable for User {
    fn fields() -> [&str: [Field]] { return ["email": []] }
}
//> {"email":"a@example.com"}
```

## In generic code

The limit `T: Codable` stands for every type that has JSON, also without an `impl`. If the code only writes, `T: Encodable` is enough, and `T: Decodable` if it only reads:

```kraken
import Codable from "std/json"
import "std/json"

fn load[T: Codable](text: &str) -> T? {
    return json.parse(text) else { return none }
}

fn main() { print(load[int]("5"), load[bool]("5"), load[[int]]("[1, 2]")) }
//> 5 none [1, 2]
```

## JSON without a struct

If you don't know what is in the text, read it into a [`Json`](#json). That is also what `json.parse` gives if no other type is expected.

[`get`](#jsonget) finds a member of an object, and [`at`](#jsonat) an item of an array. The `as_` methods give the value if it has that type, and `none` if not. So a missing member and a wrong type are both `none`:

```kraken
import { Json, parse } from "std/json"

fn port(config: &Json) -> int? {
    let value = config.get("port") else { return none }
    return value.as_int()
}

fn main() {
    for text in ["{\"port\": 80}", "{\"port\": \"x\"}", "{}", "{"] {
        let config = parse(text) else err {
            print(err)
            continue
        }
        print(port(&config))
    }
}
//> 80
//> none
//> none
//> line 1, column 2: expected a name in double quotes, but the text ended
```

If a name is there twice, a `Json` has both, and `get` gives the last one. To refuse such a text, read it into a struct or a map.

To write JSON without a struct, write it as it looks, and say that it is a `Json`. An object is a map, an array is a list, and `none` is null. The values can have different types, and your own structs and enums fit too:

```kraken
import { Json } from "std/json"

struct User { id: int, name: str }

fn main() {
    let user = User(id: 1, name: "Ada")
    let answer: Json = ["ok": true, "sizes": [1, 2.5], "user": user, "note": none]
    print(answer.to_text())
}
//> {"ok":true,"sizes":[1,2.5],"user":{"id":1,"name":"Ada"},"note":null}
```

Without `: Json`, `["ok": true]` is a map. A parameter, a field or a result with the type `Json` says it too.

`items()` gives the values of an array, and `members()` the names and values of an object. For every other kind they give nothing, so a loop needs no check before it. `set`, `push`, `remove` and [`get_mut`](#jsonget_mut) change a value where it is:

```kraken
import { Json } from "std/json"

fn main() {
    let mut config: Json = ["port": 80, "hosts": ["a"]]
    config.set("port", 8080)
    if let hosts = config.get_mut("hosts") { hosts.push("b") }
    for member in config.members() { print(member.name, member.value) }
    print(config)
}
//> port 8080
//> hosts ["a","b"]
//> {"port":8080,"hosts":["a","b"]}
```

`set` and `push` stop the program if the value is of another kind, as an index that is too large does. [`kind`](#jsonkind) says which one it is.

`==` compares two values of this type. The order of the names in an object makes no difference, but the order in an array does.

A whole number in a `Json` keeps all of its digits. It is an `Int`, or a `BigInt` if it doesn't fit in an `int`. All others are a `Num`.

## Reference

Everything in `std/json`:

| Name | What it is |
| :--- | :--- |
| [`parse`](#parse) | Reads JSON into the type that the result goes to, such as a struct, a list or a `Json`. |
| [`stringify`](#stringify) | Writes a value as JSON: a struct, a list, a map, text, a number, or a `Json`. |
| [`pretty`](#pretty) | Writes the same as `stringify`, but over several lines, with two spaces for each level. |
| [`ListOf`](#listof) | What `encode` gives for a type that is a list in JSON: everything that a loop over `values` gives. |
| [`ObjectOf`](#objectof) | The same for a type that is an object in JSON. |
| [`Items`](#items) | The items of a list in JSON, for a `decode` that puts them into its type one after the other. |
| [`Members`](#members) | The members of an object in JSON, for a `decode` that puts them into its type one after the other. |
| [`KeyValue`](#keyvalue) | One of the `Members` of an object. |
| [`Json`](#json) | A JSON value. |
| [`Kind`](#kind) | What a `Json` is, and what is in it. |
| [`BigInt`](#bigint) | A whole number that doesn't fit in an `int`. |
| [`Member`](#member) | A name and its value in an object. |
| [`Codable`](#codable) | How a type becomes JSON, where the names or some of the fields are different from the struct. |
| [`Encodable`](#encodable) | One half of `Codable`: a type that is written with its own `encode`, and that is never read. |
| [`Decodable`](#decodable) | The other half: a type that is read with its own `decode`, and that is never written. |
| [`Field`](#field) | What is different about a field in JSON. |
| [`ParseError`](#parseerror) | What is wrong with a text, and where. |

## Functions

### parse

```api
fn parse[T = Json](text: &str) -> T fails ParseError
```

Reads JSON into the type that the result goes to, such as a struct, a list or a `Json`. Without such a
type, it is a `Json`. The value has to be the whole text.

```api
let team: Team = try json.parse(text)
```

It follows RFC 8259, so there are no comments and no comma after the last value. If a name is there twice, a
`Json` has both, and in a map that is an error. For a struct:
- Names have to be the same as those of the fields. Other names are skipped.
- A field that is missing gets its default value. Without one, it is an error, or `none` for a `T?`. `null` is `none` too.
- A field that is there twice is an error.
- A number has to fit the type of the field. `7.0` is a whole number, and `7.5` is not.

A variant of an enum is `"Red"` or `{"type": "Circle", "r": 1.5}`, with `type` anywhere in the object.

These are refused as well, because no type can hold them or to protect the program:
- more than 128 arrays and objects inside each other
- a number that is too large for a float, such as `1e999`
- an escape such as `\ud800` that is only half of a character

### stringify

```api
fn stringify[T = Json](value: &T) -> str
```

Writes a value as JSON: a struct, a list, a map, text, a number, or a `Json`.

```api
print(json.stringify(&team))        // {"name":"Core","users":[]}
```

The fields come in the order of the struct. An empty optional is `null`, and so is a `nan`, because JSON has
no other word for them. A map has no fixed order, so its members come in another order in each run. A struct
that contains itself can have 5,000 levels, and more is a panic.

Names that are written in the call keep their order, and their values can have different types:

```api
print(json.stringify(&["ok": true, "count": 2]))        // {"ok":true,"count":2}
```

### pretty

```api
fn pretty[T = Json](value: &T) -> str
```

Writes the same as `stringify`, but over several lines, with two spaces for each level.

## ListOf

```api
struct ListOf[I]
```

What `encode` gives for a type that is a list in JSON: everything that a loop over `values` gives.

```api
impl Codable for Queue[T] {
    fn encode(&self) -> ListOf[QueueIter[T]] { return ListOf(self.iter()) }

    fn decode(items: Items[T]) -> Queue[T] {
        let mut queue: Queue[T] = Queue.new()
        for item in items { queue.push(item) }
        return queue
    }
}
```

`values` is a type with a `next`, a pointer to a list, or a pointer to a map. For a map, only the keys are written.

| Field | Meaning |
| :--- | :--- |
| `values: I` | What the loop goes over. |

## ObjectOf

```api
struct ObjectOf[I]
```

The same for a type that is an object in JSON. `values` is a pointer to a map, or a type whose `next` gives a struct
with a `key` and a `value`.

| Field | Meaning |
| :--- | :--- |
| `values: I` | What the loop goes over. |

## Items

```api
struct Items[T]
```

The items of a list in JSON, for a `decode` that puts them into its type one after the other. See `ListOf`.

If one of them is wrong, the loop ends, and so does `json.parse`: what `decode` returns isn't used then.

### Items.next

```api
fn next(&mut self) -> T?
```

The next item, or `none` at the end. A `for` loop calls this.

## Members

```api
struct Members[K, V]
```

The members of an object in JSON, for a `decode` that puts them into its type one after the other. See `Items`.

### Members.next

```api
fn next(&mut self) -> KeyValue[K, V]?
```

The next member, or `none` at the end. A `for` loop calls this.

### Members.refuse_twice

```api
fn refuse_twice(&mut self)
```

Refuses the text, because the last name was there before. The loop ends after it.

## KeyValue

```api
struct KeyValue[K, V]
```

One of the `Members` of an object.

| Field | Meaning |
| :--- | :--- |
| `key: K` | The name. |
| `value: V` | The value. |

## Json

```api
enum Json
```

A JSON value. `parse` reads one from text, and `to_text` and `to_pretty` write it.

An object keeps its members in the order they were read or added, so a value always gives the same
text. `==` doesn't compare that order: two objects are equal if they have the same names with the same
values. Of a name that is there twice, only the last one counts, as in `get`. The order in an array
counts.

A number without a `.` and an `e` is whole, and it always keeps all its digits. It is an `Int`, or a
`BigInt` if it doesn't fit in an `int`. Every other number is a `Num`, and so is `-0`.

`==` compares an `Int` and a `Num` by their exact value, so `5` and `5.0` are equal. A `BigInt` is only
equal to a `BigInt` with the same digits, and never to a `Num`.

`kind()` says what a value is, and gives what is in it:

```api
when data.kind() {
    Object(members) { for member in members { print(member.name, member.value) } }
    Array(items) { print(items.len()) }
    Str(text) { print(text) }
    _ { print("something else") }
}
```

| Variant | Meaning |
| :--- | :--- |
| `Null` | `null` |
| `Bool(value: bool)` | `true` or `false` |
| `Int(value: int)` | A whole number that fits in an `int`. |
| `BigInt(value: BigInt)` | A whole number that doesn't fit in an `int`. |
| `Num(value: float)` | Any other number. |
| `Str(text: str)` | Text. |
| `Array(items: [Json])` | A list of values. |
| `Object(members: [Member])` | Values with names, in order. |

### Json.kind

```api
fn kind(&self) -> Kind
```

Says what this is, and gives what is in it, without a copy. See `Kind`.

### Json.items

```api
fn items(&self) -> &[Json]
```

The values of an array. For anything else, there are none, so a loop over them has no rounds.

### Json.members

```api
fn members(&self) -> &[Member]
```

The names and values of an object. For anything else, there are none, so a loop over them has no rounds.

### Json.len

```api
fn len(&self) -> usize
```

How many values are in an array or an object. Everything else has 0, also a text.

### Json.is_null

```api
fn is_null(&self) -> bool
```

Whether this is `null`.

### Json.as_bool

```api
fn as_bool(&self) -> bool?
```

The value of a `Bool`, or `none`.

### Json.as_num

```api
fn as_num(&self) -> float?
```

Returns any number as a float. That is the nearest one, as a float can't hold all digits of a whole
number above 9007199254740992. If a `BigInt` is too large for a float, this gives `none`.

### Json.as_int

```api
fn as_int(&self) -> int?
```

Returns an `Int`, or a `Num` that is whole and small enough to be exact, up to 9007199254740991. A
`BigInt` doesn't fit in an `int`, so it gives `none`.

### Json.as_str

```api
fn as_str(&self) -> &str?
```

The text of a `Str`, or `none`.

### Json.as_array

```api
fn as_array(&self) -> &[Json]?
```

The items of an `Array`, or `none`.

### Json.as_object

```api
fn as_object(&self) -> &[Member]?
```

The members of an `Object`, or `none`.

### Json.at

```api
fn at(&self, i: usize) -> &Json?
```

Returns a value of an array, or `none` if this isn't an array or it is shorter.

### Json.get

```api
fn get(&self, name: &str) -> &Json? from self
```

Returns the value with this name, or `none` if this isn't an object or it has no such name.

If the name is there more than once, the last one counts, as in most languages. This looks
through the members one by one.

### Json.get_mut

```api
fn get_mut(&mut self, name: &str) -> &mut Json? from self
```

Returns the value with this name to change it, or `none` if this isn't an object or it has no such name. If the
name is there more than once, it is the last one, as in `get`.

### Json.at_mut

```api
fn at_mut(&mut self, i: usize) -> &mut Json?
```

Returns a value of an array to change it, or `none` if this isn't an array or it is shorter.

### Json.set

```api
fn set(&mut self, name: &str, value: Json)
```

Gives a name of an object this value: `data.set("port", 8080)`. A name that is there keeps its place, and a new one
comes to the end. If the name is there more than once, this changes the last one, which is the one that `get` gives.

`null` becomes an object first. **On every other kind of value, the program stops**, as with an index that is too
large. So ask `kind()` first if the value comes from somewhere else.

This looks through the names one by one. `add` doesn't, and is faster for many names that are all new.

### Json.add

```api
fn add(&mut self, name: &str, value: Json)
```

Puts a name and its value at the end of an object, without a look at the names that are there. So each name can only
be added once: the JSON of an object with the same name twice means something else for every program that reads it.

```api
let mut out: Json = [:]
for name in names { out.add(name, 1) }
```

`null` becomes an object first. **On every other kind of value, the program stops**, as with an index that is too
large.

### Json.push

```api
fn push(&mut self, value: Json)
```

Puts a value at the end of an array: `data.push(5)`.

`null` becomes an array first. **On every other kind of value, the program stops**, as with an index that is too
large. So ask `kind()` first if the value comes from somewhere else.

### Json.remove

```api
fn remove(&mut self, name: &str) -> Json?
```

Takes a name out of an object and returns its value, or `none` if this isn't an object or it has no such name. If the
name is there more than once, all of them go, and this returns the last value, which is the one that `get` gives.

### Json.from_digits

```api
fn from_digits(text: &str) -> Json?
```

Reads a whole number of any size, as it can be in JSON. So a program can also write a number that
doesn't fit in an `int`, such as a `u64`: `Json.from_digits(&f"{id}")`.

Gives an `Int` if it fits and a `BigInt` if not, or `none` if the text isn't a whole number.

### Json.to_text

```api
fn to_text(&self) -> str
```

Writes the value on one line, without spaces.

JSON has no `nan` and no `inf`, so they become `null`, as in JavaScript.

### Json.to_pretty

```api
fn to_pretty(&self) -> str
```

Writes the value over several lines, with two spaces for each level.

## Kind

```api
enum Kind
```

What a `Json` is, and what is in it. `Json.kind` gives it. The numbers are copies, and everything else only points into the
`Json`.

| Variant | Meaning |
| :--- | :--- |
| `Null` | `null`. |
| `Bool(value: bool)` | `true` or `false`. |
| `Int(value: int)` | A whole number, such as `3`. |
| `BigInt(digits: &str)` | A whole number that doesn't fit in an `int`, with a `-` if it is below 0. |
| `Num(value: float)` | Any other number, such as `2.5` or `1e3`. |
| `Str(text: &str)` | A text, without its quotes. |
| `Array(items: &[Json])` | The values, in their order. |
| `Object(members: &[Member])` | The names with their values, in the order of the text. A name can be there twice, and then the last one counts. |

## BigInt

```api
struct BigInt
```

A whole number that doesn't fit in an `int`. `parse` and `Json.from_digits` make these.

### BigInt.digits

```api
fn digits(&self) -> &str
```

Returns the number as text, with a `-` if it is below 0.

## Member

```api
struct Member
```

A name and its value in an object.

| Field | Meaning |
| :--- | :--- |
| `name: str` | The name. |
| `value: Json` | The value. |

### Member.new

```api
fn new(name: &str, value: Json) -> Member
```

Makes a member from a name and a value.

## Codable

```api
trait Codable
```

How a type becomes JSON, where the names or some of the fields are different from the struct:

```api
impl Codable for User {
    fn fields() -> [&str: [Field]] {
        return ["id": [Field.Name("user_id")], "password": [Field.Omit]]
    }
}
```

The fields that aren't in the list are read and written as usual. For an enum, the names in the list are the variants,
and `Name` is the only flag: `"Circle": [Field.Name("circle")]`.

A type that is something else in JSON has `encode` and `decode` instead of `fields`:

```api
impl Codable for Date {
    fn encode(&self) -> str { return f"{self.year}-{self.month:02}-{self.day:02}" }

    fn decode(text: &str) -> Date fails str {
        return parse_date(text) else { fail f"expected a date such as 2026-12-26, found `{text}`" }
    }
}
```

`encode` can give anything that has JSON: a text, a number, a list, another struct, a `Json`. `decode` takes the
same type, or a `&str` for a text. Without `fails str`, it can't go wrong. For a type with many values, see `ListOf`
and `Items`.

### Codable.fields

```api
fn fields() -> [&str: [Field]]
```

What is different, by the name of the field. The compiler reads this list, so it is written out in one `return`.

## Encodable

```api
trait Encodable
```

One half of `Codable`: a type that is written with its own `encode`, and that is never read.

## Decodable

```api
trait Decodable
```

The other half: a type that is read with its own `decode`, and that is never written.

## Field

```api
enum Field
```

What is different about a field in JSON.

| Variant | Meaning |
| :--- | :--- |
| `Name(name: &str)` | Another name, for reading and writing. |
| `Omit` | Never written. It is still read. |
| `OmitNone` | Not written if it is `none`. If it is missing in the text, it is read as `none`. |
| `OmitEmpty` | Not written if it is `none`, or an empty text, list or map. If it is missing in the text, it is read as empty. It is also for a struct with `fn new()` and `fn is_empty(&self) -> bool`, such as a `Set`. |

## ParseError

```api
struct ParseError
```

What is wrong with a text, and where. Lines and columns start at 1, and a column is one character.

`path` is the value that doesn't fit its type, such as `users[3].age`. It is empty if the text isn't JSON,
or if the whole value is wrong.

| Field | Meaning |
| :--- | :--- |
| `message: str` | What is wrong. |
| `path: str` | The value that doesn't fit its type, such as `users[3].age`, or empty. |
| `line: int` | The line of the mistake. The first one is 1. |
| `column: int` | The character in the line. The first one is 1. |

### ParseError.to_text

```api
fn to_text(&self) -> str
```

The error as one line of text, with its place.
