//! Types with their own `encode` and `decode`: which signatures are right, who can use them, and the types of
//! `std/collections`. `stdlib/test_json_own.kr` has what they read and write.

mod json_folder;

use json_folder::Folder;

const IMPORTS: &str = "import \"std/json\"\nimport { Codable, Decodable, Encodable, Field, Items, ListOf, Members, ObjectOf } from \"std/json\"\n";

/// The errors for `Date` with this code behind it.
fn errors(code: &str) -> Vec<String> {
    let main = if code.contains("fn main()") { "" } else { "fn main() {}\n" };
    let src = format!("{IMPORTS}struct Date {{ y: int }}\n{code}\n{main}");
    Folder::new(&[("main.kr", &src)]).errors()
}

#[test]
fn signatures() {
    let decode = "help: write it like this: `fn decode(text: &str) -> Date fails str { ... }`";
    let encode = "help: write it like this: `fn encode(&self) -> str { ... }`";
    let wrong = [
        ("fn encode(&self) -> str fails str { return str(\"\") }", "`encode` can't fail", encode),
        ("fn encode(&mut self) -> int { return 1 }", "`encode` only looks at the value, so it takes `&self`", encode),
        ("fn encode(self) -> int { return 1 }", "`encode` only looks at the value, so it takes `&self`", encode),
        ("fn encode(&self, a: int) -> int { return 1 }", "`encode` takes nothing but `&self`", encode),
        ("fn encode(&self) {}", "`encode` has to give the value that is written", encode),
        ("fn encode() -> int { return 1 }", "`encode` has to take `&self`", encode),
        ("fn decode(&self) -> Date { return Date(y: 1) }", "`decode` makes a new `Date`, so it takes no `self`", decode),
        ("fn decode(n: &int) -> Date { return Date(y: 1) }", "`decode` takes the value itself, so there is no `&` before its type", decode),
        ("fn decode(n: &mut str) -> Date { return Date(y: 1) }", "`decode` takes the value itself, so there is no `&` before its type", decode),
        ("fn decode(n: str) -> Date { return Date(y: 1) }", "`decode` takes a text as `&str`", decode),
        ("fn decode(n: int) -> int { return n }", "`decode` has to give the type `Date`", decode),
        ("fn decode(n: int) -> Date? { return none }", "`decode` has to give the type `Date`", decode),
        ("fn decode(n: int) { }", "`decode` has to give the type `Date`", decode),
        ("fn decode(n: int) -> Date fails int { return Date(y: 1) }", "`decode` can only fail with a `str`", decode),
        ("fn decode() -> Date { return Date(y: 1) }", "`decode` has to take the value from the JSON", decode),
        ("fn decode(a: int, b: int) -> Date { return Date(y: 1) }", "`decode` takes only the value from the JSON", decode),
        (
            "fn encode(&self) -> Items[int] { return self.encode() }",
            "`encode` can't give `Items`",
            "help: it can give `ListOf` or `ObjectOf`",
        ),
        (
            "fn decode(a: ListOf[&[int]]) -> Date { return Date(y: 1) }",
            "`decode` can't take `ListOf`",
            "help: it can take `Items` or `Members`",
        ),
        (
            "fn encode(&self) -> ListOf[int] { return ListOf(1) }",
            "these values can't be written as a list",
            "help: `ListOf` needs a list, a map, or a type with `fn next(&mut self) -> T?`",
        ),
        (
            "fn encode(&self) -> ObjectOf[[int]] { return ObjectOf([1]) }",
            "these values can't be written as an object",
            "help: `ObjectOf` needs a map, or a type whose `next` gives a struct with a `key` and a `value`",
        ),
    ];
    for (code, message, help) in wrong {
        let half = if code.contains("encode") { "Encodable" } else { "Decodable" };
        assert_eq!(errors(&format!("impl {half} for Date {{\n    {code}\n}}")), [format!("{message} | {help}")], "{code}");
    }
}

#[test]
fn halves() {
    let encode = "    fn encode(&self) -> int { return self.y }\n";
    let decode = "    fn decode(y: int) -> Date { return Date(y: y) }\n";
    let text = "    fn decode(text: &str) -> Date { return Date(y: 1) }\n";
    let only = "    fn encode(&self) -> str { return str(\"\") }\n";
    let fields = "    fn fields() -> [&str: [Field]] { return [\"y\": [Field.Omit]] }\n";
    let two = |does: &str| {
        format!(
            "two `impl`s say how `Date` is {does} | the other one is here | help: remove one of the two: `Codable` is `Encodable` and `Decodable` together"
        )
    };
    let cases = [
        (
            format!("impl Codable for Date {{\n{encode}}}"),
            "`decode` of the trait `std/json.Codable` is missing in this `impl` | help: write `fn decode(...) -> Date` in it, or `impl Encodable` if a `Date` is never read".to_string(),
        ),
        (
            format!("impl Codable for Date {{\n{decode}}}"),
            "`encode` of the trait `std/json.Codable` is missing in this `impl` | help: write `fn encode(&self) -> ...` in it, or `impl Decodable` if a `Date` is never written".to_string(),
        ),
        (
            "impl Encodable for Date {}".to_string(),
            "`encode` of the trait `std/json.Encodable` is missing in this `impl` | help: write `fn encode(&self) -> ... { ... }` in it".to_string(),
        ),
        (
            format!("impl Decodable for Date {{\n{encode}{decode}}}"),
            "the trait `std/json.Decodable` has no function `encode`".to_string(),
        ),
        (
            format!("impl Codable for Date {{\n{encode}{text}}}"),
            "`decode` has to take what `encode` gives | `encode` gives this | help: it takes the value itself, without a `&`".to_string(),
        ),
        (
            format!("impl Codable for Date {{\n{only}{decode}}}"),
            "`decode` has to take what `encode` gives | `encode` gives this | help: for a text, it takes a `&str`".to_string(),
        ),
        (format!("impl Codable for Date {{\n{encode}{decode}}}\nimpl Encodable for Date {{\n{encode}}}"), two("written as JSON")),
        (format!("impl Decodable for Date {{\n{decode}}}\nimpl Codable for Date {{\n{encode}{decode}}}"), two("read from JSON")),
        (format!("impl Codable for Date {{\n{fields}}}\nimpl Encodable for Date {{\n{encode}}}"), two("written as JSON")),
        (
            format!("impl Codable for Date {{\n{fields}{encode}{decode}}}"),
            "`fields` does nothing next to `encode` and `decode`".to_string(),
        ),
        (
            "impl Codable for int {\n    fn encode(&self) -> bool { return true }\n    fn decode(b: bool) -> int { return 1 }\n}".to_string(),
            "`int` has its own JSON already | help: write the `impl` for a struct with this value in it".to_string(),
        ),
    ];
    for (code, want) in cases {
        assert_eq!(errors(&code), [want], "{code}");
    }
    // The two halves can also be two `impl`s, with something else in each direction.
    let apart = format!("impl Encodable for Date {{\n{encode}}}\nimpl Decodable for Date {{\n{text}}}");
    assert_eq!(errors(&apart), [""; 0]);
    // Pointers are the same in JSON as what they point at.
    for (gives, takes) in [("[&str]", "[str]"), ("&[str: [&int; 2]]", "[str: [int; 2]]"), ("ListOf[&[int]]", "Items[int]"), ("&[str: int]", "Members[str, int]")] {
        let both = "    fn encode(&self) -> GIVES { return self.encode() }\n    fn decode(all: TAKES) -> Date { return Date(y: 1) }\n";
        let both = both.replace("GIVES", gives).replace("TAKES", takes);
        assert_eq!(errors(&format!("impl Codable for Date {{\n{both}}}")), [""; 0], "{gives}");
    }
}

/// A type that ends in itself has no JSON, a tree has.
#[test]
fn circles() {
    let other = "struct Other { y: int }\n";
    let to_other = "    fn encode(&self) -> Other { return Other(y: 1) }\n    fn decode(o: Other) -> Date { return Date(y: 1) }\n";
    let to_date = "    fn encode(&self) -> Date { return Date(y: 1) }\n    fn decode(d: Date) -> Other { return Other(y: 1) }\n";
    assert_eq!(
        errors(&format!("{other}impl Codable for Date {{\n{to_other}}}\nimpl Codable for Other {{\n{to_date}}}")),
        ["`Date` is written as `Other`, which is written as `Date` again", "`Date` is read from `Other`, which is read from `Date` again"]
    );
    assert_eq!(
        errors("impl Encodable for Date {\n    fn encode(&self) -> &Date { return self }\n}"),
        ["`Date` is written as `Date` again"]
    );
    assert_eq!(
        errors("impl Decodable for Date {\n    fn decode(d: Date?) -> Date { return Date(y: 1) }\n}"),
        ["`Date` is read from `Date` again"]
    );
    let tree = "struct Tree { all: [Tree] }\nimpl Codable for Tree {\n    fn encode(&self) -> &[Tree] { return &self.all }\n    fn decode(all: [Tree]) -> Tree { return Tree(all: all) }\n}";
    assert_eq!(errors(tree), [""; 0]);
    // `Self` is the type itself.
    assert_eq!(errors(&tree.replace("[Tree])", "[Self])").replace("&[Tree]", "&[Self]").replace("-> Tree", "-> Self")), [""; 0]);
    assert_eq!(
        errors("impl Codable for Date {\n    fn encode(&self) -> &Self { return self }\n    fn decode(d: Self) -> Self { return d }\n}"),
        ["`Date` is written as `Date` again", "`Date` is read from `Date` again"]
    );
}

/// The circle can go through a generic type, through an array, and through a field that is always there.
#[test]
fn circles_through_other_types() {
    let only = "struct Only[T] { v: T }\nimpl Codable for Only[T] {\n    fn encode(&self) -> &T { return &self.v }\n    fn decode(v: T) -> Only[T] { return Only(v: v) }\n}\n";
    let read = |from: &str| format!("impl Decodable for Date {{\n    fn decode(it: {from}) -> Date {{ return Date(y: 1) }}\n}}");
    let row = "struct Row[T] { n: int, last: T }\n";
    for (from, want) in [
        ("Only[Date]", "`Only[Date]`, which is read from `Date` again"),
        ("Only[Only[Date?]]", "`Only[Only[Date?]]`, which is read from `Only[Date?]`, which is read from `Date` again"),
        ("[Date; 2]", "`Date` again"),
        ("[Only[Date]; 1]", "`Only[Date]`, which is read from `Date` again"),
        ("Row[Date]", "`Row[Date]`, whose field `last` is `Date` again"),
        ("Row[Only[[Date; 3]]]", "`Row[Only[[Date; 3]]]`, whose field `last` is `Only[[Date; 3]]`, which is read from `Date` again"),
    ] {
        assert_eq!(errors(&format!("{only}{row}{}", read(from))), [format!("`Date` is read from {want}")]);
    }
    // These have an end.
    for from in ["[Date]", "[Date?; 2]", "Row[Date?]", "Row[[Date]]", "Only[[Date]]", "[str: Date]", "Only[Only[int]]"] {
        assert_eq!(errors(&format!("{only}{row}{}", read(from))), [""; 0], "{from}");
    }
    let omit = |flag: &str| {
        format!("{row}impl Codable for Row[T] {{\n    fn fields() -> [&str: [Field]] {{ return [\"last\": [Field.{flag}]] }}\n}}\n")
    };
    let written = "impl Encodable for Date {\n    fn encode(&self) -> Row[Date] { return Row(n: 1, last: Date(y: 1)) }\n}";
    assert_eq!(errors(&format!("{}{written}", omit("Omit"))), [""; 0]);
    assert_eq!(
        errors(&format!("{}{}", omit("Omit"), read("Row[Date]"))),
        ["`Date` is read from `Row[Date]`, whose field `last` is `Date` again"]
    );
    // Each one is another type here, and that never ends either.
    let grows = "struct More[T] { v: [T] }\nimpl Decodable for More[T] {\n    fn decode(v: More[[T]]) -> More[T] { return More(v: []) }\n}\n";
    let main = "\nfn main() { let d: Date = json.parse(\"1\") else { return } }";
    assert_eq!(errors(&format!("{grows}{}{main}", read("More[int]"))), ["`More` is read from `More` again"]);
    // The circle needs an `int` for the `T`, and it is in every version.
    let certain = "struct Some[T] { v: [T] }\nimpl Decodable for Some[T] {\n    fn decode(v: Only[Some[int]]) -> Some[T] { return Some(v: []) }\n}\n";
    assert_eq!(errors(&format!("{only}{certain}")), ["`Some` is read from `Only[Some[int]]`, which is read from `Some` again"]);
}

/// Another trait can have an `encode` too, also one with a body. JSON never takes that one.
#[test]
fn an_encode_of_another_trait() {
    let coded = "trait Coded {\n    fn encode(&self) -> str { return str(\"other\") }\n}\nimpl Coded for Date {}\n";
    assert_eq!(
        errors(&format!("{coded}impl Encodable for Date {{}}")),
        ["`encode` of the trait `std/json.Encodable` is missing in this `impl` | help: write `fn encode(&self) -> ... { ... }` in it"]
    );
    assert_eq!(errors(&format!("{coded}impl Encodable for Date {{\n    fn encode(&self) -> int {{ return self.y }}\n}}")), [""; 0]);
}

#[test]
fn types_that_cannot_be_used() {
    let view = "struct Name { text: &str }\nimpl Codable for Name {\n    fn encode(&self) -> &str { return self.text }\n    fn decode(text: &str) -> Name { return Name(text: text) }\n}";
    assert_eq!(
        errors(view),
        [
            "`decode` can't make a `Name`, because it has a pointer in it | help: use `str` and values without a `&` in it, or `impl Encodable` if it is only written"
        ]
    );
    let call = "impl Encodable for Date {\n    fn encode(&self) -> fn(int) -> int { return same }\n}\nfn same(n: int) -> int { return n }";
    assert_eq!(errors(call), ["JSON has nothing for a `fn(i64) -> i64`, so it can't be written as JSON"]);

    let written = "impl Encodable for Date {\n    fn encode(&self) -> int { return self.y }\n}\nstruct Row { d: [Date] }\n";
    let read = "impl Decodable for Date {\n    fn decode(y: int) -> Date { return Date(y: y) }\n}\nstruct Row { d: [Date] }\n";
    let load = "fn load[T: Decodable](text: &str) -> T? { return none }\n";
    let save = "fn save[T: Encodable](value: &T) -> str { return json.stringify(value) }\n";
    let both = "help: write an `impl Codable` with both";
    let only_written = "a `Date` is only written: it has an `encode` and no `decode`";
    let only_read = "a `Date` is only read: it has a `decode` and no `encode`";
    for (code, main, want) in [
        (
            written,
            "    let row: Row = json.parse(\"\") else { return }",
            format!("`Row` can't be read from JSON because of its field `d` | {only_written} | {both}"),
        ),
        (
            read,
            "    print(json.stringify(&Row(d: [])))",
            format!("`Row` can't be written as JSON because of its field `d` | {only_read} | {both}"),
        ),
        (written, "    let d: Date? = load(\"\")", format!("`Date` doesn't have the trait `std/json.Decodable` | `load` needs it for `T` | {both}")),
        (read, "    print(save(&Date(y: 1)))", format!("`Date` doesn't have the trait `std/json.Encodable` | `save` needs it for `T` | {both}")),
        (written, "    let d: Date = json.parse(\"\") else { return }", format!("{only_written}, so it can't be read from JSON | {both}")),
    ] {
        assert_eq!(errors(&format!("{code}{load}{save}fn main() {{\n{main}\n}}")), [want], "{main}");
    }
    let no_limit = "no limit says that a `T` has JSON, so it can't be written as JSON | help: add it to the limits: `T: ";
    assert_eq!(errors("fn save[T: Decodable](value: &T) -> str { return json.stringify(value) }"), [format!("{no_limit}Decodable + Encodable`")]);
    assert_eq!(
        errors("trait Named { fn name(&self) -> str }\nfn save[T: Named](value: &T) -> str { return json.stringify(value) }"),
        [format!("{no_limit}Named + Codable`")]
    );
}

/// `OmitEmpty` for a struct needs a `new()` for a missing field, and an `is_empty()`.
#[test]
fn empty_structs() {
    let row = "struct Row { d: Bag }\nimpl Codable for Row {\n    fn fields() -> [&str: [Field]] { return [\"d\": [Field.OmitEmpty]] }\n}";
    let bag = |functions: &str| format!("struct Bag {{\n    n: int\n    {functions}\n}}\n{row}");
    let new = "fn new() -> Bag { return Bag(n: 0) }";
    let is_empty = "fn is_empty(&self) -> bool { return self.n == 0 }";
    assert_eq!(errors(&bag(&format!("{new}\n    {is_empty}"))), [""; 0]);
    for functions in [
        String::new(),
        new.to_string(),
        is_empty.to_string(),
        format!("fn new(n: int) -> Bag {{ return Bag(n: n) }}\n    {is_empty}"),
        format!("{new}\n    fn is_empty(self) -> bool {{ return true }}"),
        format!("{new}\n    fn is_empty(&self) -> int {{ return 0 }}"),
    ] {
        assert_eq!(errors(&bag(&functions)), ["this `OmitEmpty` does nothing | the field is here | `d` is never empty"], "{functions}");
    }
}

const SHOP: &str = "import { Codable } from \"std/json\"
/// Money in cents, in JSON a text such as \"12.50\".
pub struct Money {
    cents: int
    pub fn of(cents: int) -> Money { return Money(cents: cents) }
}
impl Codable for Money {
    fn encode(&self) -> str { return f\"{self.cents / 100}.{self.cents % 100:02}\" }
    fn decode(text: &str) -> Money fails str {
        let dot = text.find(\".\") else { fail f\"expected an amount, found `{text}`\" }
        return Money(cents: text[dot + 1..].parse_int() else { fail str(\"no cents\") })
    }
}
struct Item { name: str, price: Money }
pub struct Cart {
    items: [Item]
    pub fn new() -> Cart { return Cart(items: [Item(name: str(\"pen\"), price: Money.of(1250))]) }
}
impl Codable for Cart {
    fn encode(&self) -> &[Item] { return &self.items }
    fn decode(items: [Item]) -> Cart { return Cart(items: items) }
}
pub struct Hidden {
    cents: int
    pub fn new() -> Hidden { return Hidden(cents: 1) }
}
";

/// An `encode` opens the private fields of what it writes, so JSON in another module works.
#[test]
fn private_fields() {
    let program = |main: &str| {
        let main = format!("import \"std/json\"\nimport {{ Encodable }} from \"std/json\"\nimport \"shop\"\n{main}");
        Folder::new(&[("main.kr", &main), ("shop/shop.kr", SHOP)])
    };
    let right = program(
        "struct Order { id: int, cart: shop.Cart }
fn main() {
    let text = json.stringify(&Order(id: 1, cart: shop.Cart.new()))
    print(text)
    let again: Order = json.parse(&text) else err { print(err.to_text()); return }
    print(json.stringify(&again))
    let wrong: Order = json.parse(&text.replace(\".\", \"\")) else err { print(err.to_text()); return }
}
",
    );
    let want = "{\"id\":1,\"cart\":[{\"name\":\"pen\",\"price\":\"12.50\"}]}
{\"id\":1,\"cart\":[{\"name\":\"pen\",\"price\":\"0.50\"}]}
cart[0].price: expected an amount, found `1250` (line 1, column 39)\n";
    assert_eq!(right.output("--debug"), (want.to_string(), String::new()));

    // But nobody can open the fields of another module with an `encode` of their own.
    let foreign = "struct Mine { h: shop.Hidden }
impl Encodable for Mine {
    fn encode(&self) -> &shop.Hidden { return &self.h }
}
fn main() { print(json.stringify(&Mine(h: shop.Hidden.new()))) }
";
    assert_eq!(program(foreign).errors(), ["`shop.Hidden` can't be written as JSON here | `cents` is private"]);
}

/// It opens only the types that its module names itself, not the one that stands for its `T`.
#[test]
fn private_fields_behind_a_type_parameter() {
    let vault = "import { Encodable } from \"std/json\"
pub struct Secret {
    key: int
    pub fn new() -> Secret { return Secret(key: 7) }
}
pub struct Holder[T] { pub v: T }
impl Encodable for Holder[T] { fn encode(&self) -> &T { return &self.v } }
pub struct Around[T] { pub v: Holder[T] }
impl Encodable for Around[T] { fn encode(&self) -> &Holder[T] { return &self.v } }
struct Pack[T] { name: str, v: T }
pub struct Named[T] { pub v: [T] }
impl Encodable for Named[T] { fn encode(&self) -> Pack[&[T]] { return Pack(name: str(\"n\"), v: &self.v) } }
pub struct Count[T] { pub all: [T] }
impl Encodable for Count[T] { fn encode(&self) -> usize { return self.all.len() } }
pub struct Safe { pub inside: Holder[Secret] }
impl Encodable for Safe { fn encode(&self) -> &Holder[Secret] { return &self.inside } }
";
    let program = |value: &str| {
        let main = format!("import \"std/json\"\nimport {{ Holder, Around, Named, Count, Safe, Secret }} from \"vault\"\nfn main() {{ print(json.stringify(&{value})) }}\n");
        Folder::new(&[("main.kr", &main), ("vault/vault.kr", vault)])
    };
    for (value, want) in [
        ("Holder(v: 5)", "5"),
        ("Safe(inside: Holder(v: Secret.new()))", "{\"key\":7}"),
        ("Holder(v: Safe(inside: Holder(v: Secret.new())))", "{\"key\":7}"),
        ("Named(v: [1])", "{\"name\":\"n\",\"v\":[1]}"),
        ("Count(all: [Secret.new()])", "1"),
    ] {
        assert_eq!(program(value).output("--debug"), (format!("{want}\n"), String::new()), "{value}");
    }
    let refused = "`vault.Secret` can't be written as JSON here | `key` is private";
    for value in [
        "Holder(v: Secret.new())",
        "[Holder(v: [Secret.new()])]",
        "Around(v: Holder(v: Secret.new()))",
        "Named(v: [Secret.new()])",
    ] {
        assert_eq!(program(value).errors(), [refused], "{value}");
    }
}

/// `OmitEmpty` only calls the functions of a type that its module can call.
#[test]
fn empty_structs_of_another_module() {
    let program = |new: &str, is_empty: &str, code: &str| {
        let main = format!("{IMPORTS}import \"shop\"\n{code}");
        let shop = format!(
            "pub struct Bag {{\n    pub n: int\n    {new}fn new() -> Bag {{ return Bag(n: 0) }}\n    {is_empty}fn is_empty(&self) -> bool {{ return self.n == 0 }}\n}}\n"
        );
        Folder::new(&[("main.kr", &main), ("shop/shop.kr", &shop)])
    };
    let fields = "{ fn fields() -> [&str: [Field]] { return [\"d\": [Field.OmitEmpty]] } }";
    let show = "fn main() { print(json.stringify(&Row(d: shop.Bag(n: 0)))) }\n";
    let direct = format!("struct Row {{ d: shop.Bag }}\nimpl Codable for Row {fields}\n{show}");
    let by_param = format!("struct Row[T] {{ d: T }}\nimpl Codable for Row[T] {fields}\n{show}");
    for code in [&direct, &by_param] {
        assert_eq!(program("pub ", "pub ", code).output("--debug"), ("{}\n".to_string(), String::new()));
    }
    for (new, is_empty) in [("", ""), ("pub ", ""), ("", "pub ")] {
        assert_eq!(
            program(new, is_empty, &direct).errors(),
            ["this `OmitEmpty` does nothing | the field is here | this module can't call `new` and `is_empty` of the type | help: write `pub` before `new` and `is_empty` of `Bag`"]
        );
        // `T` can also be a type that is never empty.
        assert_eq!(program(new, is_empty, &by_param).output("--debug"), ("{\"d\":{\"n\":0}}\n".to_string(), String::new()));
    }
}

/// The type can have other names for the types in its brackets than the `impl`, and the functions stand in the type.
#[test]
fn other_names_in_the_brackets() {
    let two = |functions: &str, header: &str| format!("struct Two[A, B] {{\n    a: A\n    b: B\n{functions}}}\n{header} {{}}\n");
    let encode = "    fn encode(&self) -> &A { return &self.a }\n";
    let main = "fn main() { print(json.stringify(&Two(a: 1, b: \"x\")), json.stringify(&Two(a: \"x\", b: 1))) }\n";
    for names in ["A, B", "X, Y", "B, A", "B, C"] {
        let program = format!("{IMPORTS}{}{main}", two(encode, &format!("impl Encodable for Two[{names}]")));
        let folder = Folder::new(&[("main.kr", &program)]);
        assert_eq!(folder.output("--debug"), ("1 \"x\"\n".to_string(), String::new()), "{names}");
    }
    let both = "    fn encode(&self) -> Row[&A, &B] { return Row(x: &self.a, y: &self.b) }\n    fn decode(r: Row[A, B]) -> Two[A, B] { return Two(a: r.x, b: r.y) }\n";
    let row = "struct Row[B, A] { x: B, y: A }\n";
    let main = "fn main() {\n    let t: Two[int, str] = json.parse(\"{\\\"x\\\":1,\\\"y\\\":\\\"b\\\"}\") else err { print(err.to_text()); return }\n    print(json.stringify(&t))\n}\n";
    let program = format!("{IMPORTS}{row}{}{main}", two(both, "impl Codable for Two[B, X]"));
    let folder = Folder::new(&[("main.kr", &program)]);
    assert_eq!(folder.output("--debug"), ("{\"x\":1,\"y\":\"b\"}\n".to_string(), String::new()));

    let swapped = "    fn decode(a: A) -> Two[B, A] { return Two(a: a, b: a) }\n";
    assert_eq!(
        errors(&two(swapped, "impl Decodable for Two[X, Y]")),
        ["`decode` has to give the type `Two[A, B]` | help: write it like this: `fn decode(text: &str) -> Two[A, B] fails str { ... }`"]
    );
}

/// The code that is written for a type with a mistake in its `impl` says nothing more.
#[test]
fn one_mistake_is_one_error() {
    let main = "fn main() {\n    let k: Keep = json.parse(\"[1]\") else { return }\n    print(json.stringify(&k))\n}";
    let keep = "struct Keep { items: Items[int] }\nimpl Codable for Keep {\n    fn encode(&self) -> [int] { return [] }\n    fn decode(items: Items[int]) -> Keep { return Keep(items: items) }\n}\n";
    assert_eq!(
        errors(&format!("{keep}{main}")),
        ["`decode` can't make a `Keep`, because it has a pointer in it | help: use `str` and values without a `&` in it, or `impl Encodable` if it is only written"]
    );
}

/// With each type of a chain in its own module, every type is still looked at once.
#[test]
fn a_long_chain_of_modules() {
    const COUNT: usize = 30;
    let mut files = vec![(
        "main.kr".to_string(),
        "import \"std/json\"\nimport \"m0\"\nfn main() {\n    let t: m0.T0 = json.parse(\"{\\\"n\\\":1,\\\"next\\\":[],\\\"last\\\":[]}\") else { return }\n    print(json.stringify(&t))\n}\n".to_string(),
    )];
    for i in 0..COUNT {
        let other = |by: usize| (i + by < COUNT).then(|| format!("m{0}.T{0}", i + by));
        let (next, last) = (other(1).unwrap_or("int".into()), other(2).unwrap_or("int".into()));
        let import = |by: usize| if i + by < COUNT { format!("import \"m{}\"\n", i + by) } else { String::new() };
        files.push((
            format!("m{i}/m{i}.kr"),
            format!(
                "import {{ Codable }} from \"std/json\"\n{}{}pub struct T{i} {{ n: int, next: [{next}], last: [{last}] }}\nstruct S{i} {{ n: int, next: [{next}], last: [{last}] }}\nimpl Codable for T{i} {{\n    fn encode(&self) -> S{i} {{ return S{i}(n: self.n, next: [], last: []) }}\n    fn decode(s: S{i}) -> T{i} {{ return T{i}(n: s.n, next: s.next, last: s.last) }}\n}}\n",
                import(1),
                import(2),
            ),
        ));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();
    assert_eq!(Folder::new(&files).errors(), [""; 0]);
}

/// The JSON for `std/collections` is there in every program that uses both modules, whoever imports them first.
#[test]
fn collections_in_any_order() {
    let json = "import \"std/json\"\n";
    let set = "import { Set } from \"std/collections\"\n";
    let made = "pub fn made() -> Set[int] {\n    let mut s: Set[int] = Set.new()\n    s.insert(3)\n    return s\n}\n";
    let made_here = made.replace("pub ", "");
    let other = "import \"other\"\n";
    let show = "fn main() { print(json.stringify(&other.made())) }\n";
    let show_here = "fn main() { print(json.stringify(&made())) }\n";
    let save = "pub fn save[T](value: &T) -> str { return json.stringify(value) }\n";
    let saved = "fn main() { print(other.save(&made())) }\n";
    for (main, in_other) in [
        (format!("{json}{set}{made_here}{show_here}"), String::new()),
        (format!("{set}{json}{made_here}{show_here}"), String::new()),
        (format!("{json}{other}{show}"), format!("{set}{made}")),
        (format!("{other}{json}{show}"), format!("{set}{made}")),
        (format!("{set}{other}{made_here}{saved}"), format!("{json}{save}")),
        (format!("{other}{set}{made_here}{saved}"), format!("{json}{save}")),
    ] {
        let folder = Folder::new(&[("main.kr", &main), ("other/other.kr", &in_other)]);
        assert_eq!(folder.output("--debug"), ("[3]\n".to_string(), String::new()), "{main}");
    }
}
