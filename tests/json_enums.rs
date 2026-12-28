//! Enums in JSON: which ones have none, what `fields()` can say about variants, and enums with many variants or fields.
//! `stdlib/test_json_enum.kr` has what they read and write.

mod json_folder;

use json_folder::Folder;

fn errors(types: &str, main: &str) -> Vec<String> {
    let src = format!("import \"std/json\"\nimport {{ Codable, Field }} from \"std/json\"\n{types}\nfn main() {{\n{main}\n}}\n");
    Folder::new(&[("main.kr", &src)]).errors()
}

#[test]
fn enums_without_json() {
    let types = "enum Typed { X(type: str), Y }
enum Named { X(int, value: str) }
enum Task { Wait(int), Run(f: fn(int) -> int) }
enum View { Part(&str), All }
struct Plan { steps: [Task] }
enum Deep { One(Plan) }";
    let because = |of: &str, variant: &str, why: &str| {
        let does = |does: &str| format!("`{of}` can't be {does} JSON because of its variant `{variant}` | {why}");
        (does("written as"), does("read from"))
    };
    let another = " | help: give the field another name";
    let run = because("Task", "Run", "JSON has nothing for a `fn(int) -> int`");
    for (ty, (writing, reading)) in [
        ("Typed", because("Typed", "X", &format!("in JSON, `type` already says which variant it is{another}"))),
        ("Named", because("Named", "X", &format!("in JSON, the values without a name are called `value` already{another}"))),
        ("Task", run.clone()),
        ("Plan", run.clone()),
        ("Deep", run),
        ("View", (String::new(), because("View", "Part", "a `&str` only points at a value | help: use `str`").1)),
    ] {
        let write = format!("fn write(x: &{ty}) -> str {{ return json.stringify(x) }}");
        let wanted: Vec<_> = Some(writing).into_iter().filter(|text| !text.is_empty()).collect();
        assert_eq!(errors(&format!("{types}\n{write}"), ""), wanted, "{ty}");
        assert_eq!(errors(types, &format!("let x: {ty} = json.parse(\"\") else {{ return }}")), [reading], "{ty}");
    }
}

/// The enum has its own error, and JSON adds none.
#[test]
fn enums_with_a_mistake() {
    let empty = |name: &str| format!("recursive enum `{name}` has no base case");
    let twice = |what: &str| format!("{what} | ^");
    // Also without JSON.
    let no_key = "`Inner` cannot be used as a map key | help: use the text of each `Inner` instead: `[str: int]`, with `f\"{inner}\"` as the key";
    for (types, wanted) in [
        ("enum Shape {}", vec![empty("Shape")]),
        ("enum Inner {}\nstruct Shape { a: Inner? }", vec![empty("Inner")]),
        ("enum Inner {}\nstruct Shape { a: [Inner: int] }", vec![no_key.to_string(), empty("Inner")]),
        ("enum Inner {}\nstruct Shape { a: [[str: [Inner: int]?]] }", vec![no_key.to_string(), empty("Inner")]),
        ("enum Inner { B, B }\nstruct Shape { a: [Inner: int] }", vec![twice("`Inner` has two variants called `B`"), no_key.to_string()]),
        ("enum Shape { A(x: int, x: int), B }", vec![twice("`Shape.A` has two fields called `x`")]),
        ("enum Shape { A(int), B, B }", vec![twice("`Shape` has two variants called `B`")]),
        ("enum Shape { A, B, B }", vec![twice("`Shape` has two variants called `B`")]),
    ] {
        let read = "let s: Shape = json.parse(\"\") else { return }\nlook(&s)";
        for (types, main) in [
            (format!("{types}\nfn look(s: &Shape) {{}}"), read),
            (format!("{types}\nfn write(s: &Shape) -> str {{ return json.stringify(s) }}"), ""),
            (format!("{types}\nfn write(s: &Shape) -> str {{ return json.pretty(s) }}"), ""),
        ] {
            assert_eq!(errors(&types, main), wanted, "{types} {main}");
        }
    }
}

#[test]
fn what_fields_can_say_about_variants() {
    let types = "enum A { Red, Circle(r: float), Blue, Green }";
    for (list, wanted) in [
        ("[\"Red\": []]", &[][..]),
        ("[\"Red\": [Field.Name(\"Blue\")], \"Blue\": [Field.Name(\"Red\")]]", &[]),
        ("[\"Red\": [Field.Omit]]", &["this `Omit` does nothing | the variant is here | a variant is always written"]),
        ("[\"Red\": [Field.OmitNone]]", &["this `OmitNone` does nothing | the variant is here | a variant is always written"]),
        (
            "[\"Red\": [Field.Name(\"a\"), Field.Name(\"b\")]]",
            &["this `Name` does nothing | the variant is here | `Red` has it already"],
        ),
        (
            "[\"r\": [Field.Name(\"x\")]]",
            &["`A` has no variant `r`"],
        ),
        ("[\"Bleu\": []]", &["`A` has no variant `Bleu` | declared here | help: did you mean `Blue`?"]),
        ("[\"Red\": [], \"Red\": []]", &["the variant `Red` is there twice | ^^^^^"]),
        ("[\"Red\": [Field.Name(\"Blue\")]]", &["two variants of `A` have the name `Blue` in JSON | the other one is here"]),
    ] {
        let code = format!("{types}\nimpl Codable for A {{ fn fields() -> [&str: [Field]] {{ return {list} }} }}");
        assert_eq!(errors(&code, ""), wanted, "{list}");
    }
}

/// A message only names a few of the variants. And a variant can have more fields than one number has bits.
#[test]
fn many_variants_and_fields() {
    let variants: String = (0..200).map(|i| format!("    V{i}{}\n", if i % 2 == 0 { "(int)" } else { "" })).collect();
    let fields: Vec<_> = (0..64).map(|i| format!("f{i}: int")).collect();
    let values: Vec<_> = (0..64).map(|i| format!("f{i}: {i}")).collect();
    let src = format!(
        "import \"std/json\"
enum Many {{
{variants}}}
enum Wide {{ Row({}), Nine, C, D, E, F, G, H, I }}
fn wide(text: &str) {{
    let row: Wide = json.parse(text) else err {{
        print(err.message)
        return
    }}
    print(json.stringify(&row) == text)
}}
fn main() {{
    let all: [Many] = json.parse(\"[{{\\\"type\\\":\\\"V198\\\",\\\"value\\\":7}},\\\"V199\\\"]\") else err {{
        print(err.to_text())
        return
    }}
    print(json.stringify(&all))
    let one: Many = json.parse(\"\\\"V200\\\"\") else err {{
        print(err.message)
        more()
        return
    }}
    print(one)
}}
fn more() {{
    let text = json.stringify(&Wide.Row({}))
    wide(&text)
    wide(&text.replace(\"\\\"Row\\\"\", \"\\\"Row\\\",\\\"type\\\":1\"))
    wide(&text.replace(\"\\\"f63\\\":63\", \"\\\"type\\\":1\"))
    wide(&text.replace(\"\\\"f63\\\":63\", \"\\\"f0\\\":1\"))
    wide(&text.replace(\"\\\"f63\\\"\", \"\\\"g\\\"\"))
    wide(\"\\\"J\\\"\")
}}
",
        fields.join(", "),
        values.join(", ")
    );
    let wanted = "[{\"type\":\"V198\",\"value\":7},{\"type\":\"V199\"}]
expected `V0`, `V1`, `V2`, `V3`, `V4`, `V5`, `V6`, `V7` or one of 192 others, found \"V200\"
true
`type` is there twice
`type` is there twice
`f0` is there twice
`f63` is missing
expected `Row`, `Nine`, `C`, `D`, `E`, `F`, `G`, `H` or `I`, found \"J\"
";
    let folder = Folder::new(&[("main.kr", &src)]);
    assert_eq!(folder.output("--debug"), (wanted.to_string(), String::new()));
}

/// Whatever was read before a mistake closes once, and what was read without one closes at the end.
#[test]
fn values_close_once() {
    let src = "import \"std/json\"
struct Log { name: str
    auto fn close(self) { print(\"close\", self.name) }
}
enum Item { Pair(Log, Log), Named(a: Log, b: Log?), Many(all: [Log]), Boxed(Log, Item?), Empty }
fn read(text: &str) {
    let text = text.replace(\"'\", \"\\\"\")
    let item: Item = json.parse(&text) else err {
        print(err.message)
        return
    }
    print(json.stringify(&item) == text)
}
fn main() {
    read(\"{'type':'Pair','value':[{'name':'a'},{'name':'b'}]}\")
    read(\"{'type':'Pair','value':[{'name':'a'},{'name':5}]}\")
    read(\"{'type':'Pair','value':[{'name':'a'},{'name':'b'},{'name':'c'}]}\")
    read(\"{'b':{'name':'b'},'a':{'name':'a'},'b':{'name':'c'},'type':'Named'}\")
    read(\"{'type':'Named','b':{'name':'b'}}\")
    read(\"{'type':'Many','all':[{'name':'a'},{'name':'b'},{}]}\")
    read(\"{'type':'Boxed','value':[{'name':'a'},{'type':'Boxed','value':[{'name':'b'},{'type':'Pair'}]}]}\")
}
";
    let (out, problems) = Folder::new(&[("main.kr", src)]).output("--debug");
    assert_eq!(problems, "");
    let others: Vec<_> = out.lines().filter(|line| !line.starts_with("close ")).collect();
    let wanted = [
        "true",
        "expected text, found 5",
        "expected a list of exactly 2 values",
        "`b` is there twice",
        "`a` is missing",
        "`name` is missing",
        "`value` is missing",
    ];
    assert_eq!(others, wanted);
    let closes = |name: &str| out.lines().filter(|line| *line == format!("close {name}")).count();
    assert_eq!([closes("a"), closes("b"), closes("c")], [6, 6, 0], "{out}");
}

/// A text can have 128 levels, also for a large enum in a debug build, where every value of every variant has its own place on
/// the stack.
#[test]
fn many_levels_of_a_large_enum() {
    for variants in [6, 60] {
        let fields = |i: usize| format!("a{i}: int, b{i}: str, c{i}: [int], d{i}: float?, e{i}: [str: int]");
        let all: String = (0..variants).map(|i| format!("    V{i}({})\n", fields(i))).collect();
        let src = format!(
            "import \"std/json\"
enum Large {{
{all}    In(Large)
    Out
}}
fn read(levels: int) {{
    let mut text = str(\"\\\"Out\\\"\")
    for _ in 0..levels {{ text = f\"{{{{\\\"value\\\":{{text}},\\\"type\\\":\\\"In\\\"}}}}\" }}
    let one: Large = json.parse(&text) else err {{
        print(err.message)
        return
    }}
    let again: Large = json.parse(&json.pretty(&one)) else err {{
        print(err.message)
        return
    }}
    print(again == one, json.stringify(&one).len())
}}
fn main() {{
    // `Out` is a text here, and written as an object. So 127 around it can be read again.
    read(127)
    read(129)
    let mut one = Large.Out
    for _ in 0..500 {{ one = Large.In(one) }}
    print(json.stringify(&one).len())
}}
"
        );
        let wanted = "true 2808\nmore than 128 arrays and objects inside each other\n11014\n";
        let (out, problems) = Folder::new(&[("main.kr", &src)]).output("--debug");
        assert_eq!((out.as_str(), problems.as_str()), (wanted, ""), "{variants}");
    }
}
