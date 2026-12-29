/// <reference types="tree-sitter-cli/dsl" />
// The syntax of Kraken, for editors that colour code with Tree-sitter. After a change here, run
// `npx tree-sitter-cli@0.27.3 generate --abi 14` in this folder.
//
// It accepts a little more than the compiler does: colours should stay while someone is typing, and
// the language server reports the mistakes.

// How tightly each operator holds, in the same order as in `src/parser.rs`.
const PREC = {
  closure: 1,
  else: 3,
  ternary: 5,
  range: 7,
  or: 9,
  and: 11,
  compare: 13,
  bit_or: 15,
  bit_xor: 17,
  bit_and: 19,
  shift: 21,
  add: 23,
  multiply: 25,
  cast: 27,
  unary: 29,
  postfix: 35,
};

const list = (rule) => optional(seq(rule, repeat(seq(",", rule)), optional(",")));

module.exports = grammar({
  name: "kraken",

  // These are in `src/scanner.c`, in the same order.
  externals: ($) => [
    $._newline,
    $._line_goes_on,
    $.block_comment,
    $.string_content,
    $._format_content,
    $._long_content,
    $._long_format_content,
    $._missing_quote,
  ],

  extras: ($) => [/\s/, $._line_goes_on, $.line_comment, $.block_comment],

  word: ($) => $.identifier,

  supertypes: ($) => [$._expression, $._type, $._pattern],

  conflicts: ($) => [
    // `a: &int from b, c: int`: only the `:` says that `c` isn't another source.
    [$.from_clause],
    // `if a else b {`: only the end says if the block belongs to the `else` or to the `if`.
    [$._expression, $._handler],
  ],

  rules: {
    source_file: ($) => repeat(choice($.import, $._item, $._separator)),

    _separator: ($) => choice($._newline, ";"),

    // --- imports ---

    import: ($) =>
      seq(
        "import",
        choice(
          seq(field("path", $.string), optional(seq("as", field("alias", $.identifier)))),
          seq(
            choice($.import_name, seq("{", list($.import_name), "}")),
            "from",
            field("path", $.string),
          ),
        ),
      ),

    import_name: ($) =>
      seq(field("name", $.identifier), optional(seq("as", field("alias", $.identifier)))),

    // --- declarations ---

    _item: ($) =>
      choice($.struct, $.enum, $.trait, $.impl, $.function, $.constant, $.test, $.extern),

    struct: ($) =>
      seq(
        optional("pub"),
        "struct",
        field("name", $.identifier),
        optional($.type_parameters),
        "{",
        repeat(choice($.field, $.function, alias($.auto_function, $.function), ",", $._separator)),
        "}",
      ),

    // `trait`, `impl`, `const` and `test` are only words of the language where a declaration can start.
    trait: ($) =>
      seq(
        optional("pub"),
        "trait",
        field("name", $.identifier),
        optional($.type_parameters),
        "{",
        repeat(choice(alias($.trait_function, $.function), $._separator)),
        "}",
      ),

    impl: ($) =>
      seq(
        "impl",
        field("trait", $._type),
        "for",
        field("type", $._type),
        "{",
        repeat(choice($.function, $._separator)),
        "}",
      ),

    constant: ($) =>
      seq(
        optional("pub"),
        "const",
        field("name", $.identifier),
        optional(seq(":", field("type", $._type))),
        "=",
        field("value", $._expression),
      ),

    test: ($) => seq("test", field("name", $.string), field("body", $.block)),

    // `extern "C" from "stdio.h" { ... }`. `extern` and `union` are normal names everywhere else.
    extern: ($) =>
      seq(
        "extern",
        field("language", $.string),
        "from",
        field("header", $.string),
        "{",
        repeat(
          choice(
            alias($.c_struct, $.struct),
            alias($.c_union, $.union),
            alias($.c_function, $.function),
            alias($.c_constant, $.constant),
            $._separator,
          ),
        ),
        "}",
      ),

    c_struct: ($) => seq(optional("pub"), "struct", field("name", $.identifier), optional($._c_fields)),

    c_union: ($) => seq(optional("pub"), "union", field("name", $.identifier), optional($._c_fields)),

    // `..` says that C has more fields.
    _c_fields: ($) =>
      seq("{", repeat(choice(alias($.c_field, $.field), "..", ",", $._separator)), "}"),

    c_field: ($) => seq(field("name", $.identifier), ":", field("type", $._type)),

    c_constant: ($) =>
      seq(optional("pub"), "const", field("name", $.identifier), ":", field("type", $._type)),

    c_function: ($) =>
      seq(
        optional("pub"),
        "fn",
        field("name", $.identifier),
        field("parameters", alias($.c_parameters, $.parameters)),
        optional(seq("->", field("result", $._type))),
      ),

    c_parameters: ($) =>
      seq("(", list(choice(alias($.c_parameter, $.parameter), $.function_part)), ")"),

    c_parameter: ($) => seq(field("name", $.identifier), ":", field("type", $._type)),

    // `clicked.data`: where C gets the data of the function `clicked`. In the type of `clicked`, it is a `named_type`.
    function_part: ($) => seq(field("function", $.identifier), ".", field("part", $.identifier)),

    // `auto` is only a word of the language in front of `fn`.
    _field_name: ($) => choice($.identifier, alias("auto", $.identifier)),

    field: ($) => seq(optional("pub"), field("name", $._field_name), ":", field("type", $._type)),

    enum: ($) =>
      seq(
        optional("pub"),
        "enum",
        field("name", $.identifier),
        optional($.type_parameters),
        "{",
        repeat(choice($.variant, $.function, ",", $._separator)),
        "}",
      ),

    variant: ($) =>
      seq(field("name", $.identifier), optional(seq("(", list($.variant_field), ")"))),

    variant_field: ($) =>
      seq(optional(seq(field("name", $.identifier), ":")), field("type", $._type)),

    function: ($) => seq(optional("pub"), $._function),

    // In a trait, only some have a body.
    trait_function: ($) => prec.right(seq($._signature, optional(field("body", $.block)))),

    // `auto fn close(self)`, which only a struct can have.
    auto_function: ($) => seq(optional("pub"), "auto", $._function),

    _function: ($) => seq($._signature, field("body", $.block)),

    _signature: ($) =>
      prec.right(
        seq(
          "fn",
          field("name", $.identifier),
          optional(alias($._type_parameters_with_defaults, $.type_parameters)),
          field("parameters", $.parameters),
          optional($._results),
        ),
      ),

    _results: ($) =>
      prec.right(
        choice(
          seq($._result, optional($._error)),
          $._error,
        ),
      ),

    _result: ($) => prec.right(seq("->", field("result", $._type), optional($.from_clause))),

    _error: ($) => prec.right(seq("fails", field("error", $._type), optional($.from_clause))),

    type_parameters: ($) => seq("[", list(seq($.identifier, optional($._limits))), "]"),

    // The traits after `T` in `fn total[T: Shape + Debug](...)`.
    _limits: ($) => seq(":", $.named_type, repeat(seq("+", $.named_type))),

    // `fn parse[T = Json]`: only a function can have a type for when nothing else decides it.
    _type_parameters_with_defaults: ($) =>
      seq("[", list(seq($.identifier, optional($._limits), optional(seq("=", field("default", $._type))))), "]"),

    parameters: ($) => seq("(", list(choice($.self_parameter, $.parameter)), ")"),

    self_parameter: ($) => seq(optional(seq("&", optional("mut"))), "self", optional($.from_clause)),

    parameter: ($) =>
      seq(field("name", $.identifier), ":", field("type", $._type), optional($.from_clause)),

    from_clause: ($) => seq("from", $.from_path, repeat(seq(",", $.from_path))),

    from_path: ($) => prec.right(seq($.identifier, repeat(seq(".", $.identifier)))),

    // --- types ---

    _type: ($) => choice($._plain_type, $.optional_type),

    // After `as`, a `?` starts a choice between two values, as in `x as int ? a : b`.
    _plain_type: ($) =>
      choice(
        $.named_type,
        $.reference_type,
        $.pointer_type,
        $.list_type,
        $.array_type,
        $.map_type,
        $.parenthesized_type,
        $.function_type,
      ),

    named_type: ($) =>
      prec.right(
        seq(
          optional(seq(field("module", $.identifier), ".")),
          field("name", $.identifier),
          optional($.type_arguments),
        ),
      ),

    // Only the ones in `impl Shape for Pair[T: Shape]` can have limits.
    type_arguments: ($) =>
      seq("[", list(choice(seq($._type, optional($._limits)), $.fallible_type)), "]"),

    // `sync.Task[int fails str]`
    fallible_type: ($) => seq(field("value", $._type), "fails", field("error", $._type)),

    reference_type: ($) => seq(choice("&", "&&"), optional("mut"), $._plain_type),

    // A pointer of C: `*u8` or `*mut sqlite3`.
    pointer_type: ($) => seq("*", optional("mut"), $._plain_type),

    list_type: ($) => seq("[", $._type, "]"),

    array_type: ($) => seq("[", $._type, ";", $._value, "]"),

    map_type: ($) => seq("[", field("key", $._type), ":", field("value", $._type), "]"),

    parenthesized_type: ($) => seq("(", $._type, ")"),

    optional_type: ($) => seq($._type, "?"),

    // `fn(names: &[str], key: &str) -> &str from names`. What follows belongs to the nearest one.
    function_type: ($) =>
      prec.right(
        seq("fn", "(", list(alias($._type_parameter, $.parameter)), ")", optional($._results)),
      ),

    _type_parameter: ($) =>
      seq(
        optional(seq(field("name", $.identifier), ":")),
        field("type", $._type),
        optional($.from_clause),
      ),

    // --- statements ---

    block: ($) => seq("{", repeat($._statement), optional($._last_statement), "}"),

    _statement: ($) =>
      choice(
        $._separator,
        seq($._simple_statement, $._separator),
        // What ends with a block doesn't need anything after it.
        prec(1, $._block_statement),
      ),

    _last_statement: ($) => $._simple_statement,

    _simple_statement: ($) =>
      choice(
        $.let,
        $.assignment,
        $.return,
        $.fail,
        $.break,
        $.continue,
        alias($._expression, $.expression_statement),
      ),

    _block_statement: ($) =>
      choice(
        $.while,
        $.for,
        alias($._block_expression, $.expression_statement),
        alias($.let_with_block, $.let),
      ),

    _block_expression: ($) =>
      prec(1, choice($.if, $.when, $.block, alias($.else_block, $.else_expression))),

    let: ($) => seq($._let_start, field("value", $._expression)),

    let_with_block: ($) =>
      prec(1, seq($._let_start, field("value", alias($.else_block, $.else_expression)))),

    _let_start: ($) =>
      seq(
        "let",
        optional("mut"),
        field("name", $.identifier),
        optional(seq(":", field("type", $._type))),
        "=",
      ),

    assignment: ($) =>
      seq(
        field("target", $._expression),
        field(
          "operator",
          choice("=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>="),
        ),
        field("value", $._expression),
      ),

    return: ($) => seq("return", optional($._expression)),

    fail: ($) => seq("fail", $._expression),

    break: () => "break",

    continue: () => "continue",

    while: ($) => seq("while", field("condition", $._expression), field("body", $.block)),

    for: ($) =>
      seq(
        "for",
        field("name", $.identifier),
        // The value in `for key, value in &map`.
        optional(seq(",", field("value", $.identifier))),
        "in",
        field("values", $._expression),
        field("body", $.block),
      ),

    // --- expressions ---

    _expression: ($) =>
      choice(
        $.identifier,
        $.number,
        $.string,
        $.format_string,
        $.character,
        $.boolean,
        $.none,
        $.list,
        $.repeated_list,
        $.map,
        $.parenthesized_expression,
        $.unary_expression,
        $.try_expression,
        $.binary_expression,
        $.range,
        $.cast,
        $.ternary_expression,
        $.else_expression,
        $.call,
        $.member,
        $.index,
        $.closure,
        $.if,
        $.when,
        $.block,
        // For a type in brackets, as in `Stack[fn(int) -> int]`.
        $.function_type,
      ),

    parenthesized_expression: ($) => seq("(", $._value, ")"),

    list: ($) => seq("[", list($._value), "]"),

    repeated_list: ($) => seq("[", $._value, ";", $._value, "]"),

    map: ($) => seq("[", choice(":", seq($.entry, repeat(seq(",", $.entry)), optional(","))), "]"),

    entry: ($) => seq(field("key", $._value), ":", field("value", $._value)),

    // `&&` and `*mut` are here for a type in brackets, as in `Stack[&&int]`.
    unary_expression: ($) =>
      prec(
        PREC.unary,
        seq(choice("-", "!", "~", seq(choice("*", "&", "&&"), optional("mut"))), $._expression),
      ),

    try_expression: ($) => prec(PREC.unary, seq("try", $._expression)),

    binary_expression: ($) =>
      choice(
        ...[
          [PREC.or, "||"],
          [PREC.and, "&&"],
          [PREC.compare, choice("==", "!=", "<", "<=", ">", ">=")],
          [PREC.bit_or, "|"],
          [PREC.bit_xor, "^"],
          [PREC.bit_and, "&"],
          [PREC.shift, choice("<<", ">>")],
          [PREC.add, choice("+", "-")],
          [PREC.multiply, choice("*", "/", "%")],
        ].map(([level, operator]) =>
          prec.left(
            level,
            seq(
              field("left", $._expression),
              field("operator", operator),
              field("right", $._expression),
            ),
          ),
        ),
      ),

    range: ($) =>
      prec.left(PREC.range, seq(field("start", $._expression), choice("..", "..="), field("end", $._expression))),

    cast: ($) =>
      prec(PREC.cast, seq(field("value", $._expression), "as", field("type", $._plain_type))),

    ternary_expression: ($) =>
      prec.right(
        PREC.ternary,
        seq(
          field("condition", $._expression),
          "?",
          field("then", $._expression),
          ":",
          field("otherwise", $._expression),
        ),
      ),

    // `value else fallback`, `value else { ... }` or `value else err { ... }`.
    else_expression: ($) =>
      prec.right(
        PREC.else,
        seq(
          field("value", $._expression),
          "else",
          choice(field("fallback", $._expression), $._handler),
        ),
      ),

    // The same, when it is a whole statement that ends with a block.
    else_block: ($) =>
      prec.right(
        PREC.else + 1,
        seq(
          field("value", $._expression),
          "else",
          choice(field("body", $.block), $._handler),
        ),
      ),

    _handler: ($) => seq(field("error", $.identifier), field("body", $.block)),

    call: ($) =>
      prec(PREC.postfix, seq(field("function", $._expression), field("arguments", $.arguments))),

    // `SDL_Event(..)`: with `..`, the other fields of a C struct are zero.
    arguments: ($) => seq("(", list(choice($.named_argument, $._expression, "..")), ")"),

    named_argument: ($) => seq(field("name", $._argument_name), ":", field("value", $._expression)),

    // C can use words of the language as names. These can also start a value.
    _argument_name: ($) =>
      choice(
        $.identifier,
        alias(choice("false", "fn", "if", "none", "true", "try", "when"), $.identifier),
      ),

    // `|x| x * 2`, `|a: int, b| { ... }` or `|| count += 1`.
    closure: ($) =>
      prec.right(
        PREC.closure,
        seq(
          choice("||", seq("|", list(alias($.closure_parameter, $.parameter)), "|")),
          field("body", choice($._expression, $.assignment)),
        ),
      ),

    closure_parameter: ($) =>
      seq(field("name", $.identifier), optional(seq(":", field("type", $._type)))),

    member: ($) =>
      prec(PREC.postfix, seq(field("object", $._expression), ".", field("name", $.identifier))),

    // `rows[i]`, and also `Pair[int, str]`: only the type checker can tell the two apart.
    index: ($) =>
      prec(
        PREC.postfix,
        seq(
          field("object", $._expression),
          "[",
          choice(
            list(choice($._value, alias($.fallible_argument, $.fallible_type))),
            alias($.open_range, $.range),
          ),
          "]",
        ),
      ),

    fallible_argument: ($) => seq(field("value", $._value), "fails", field("error", $._value)),

    // `rows[1..]`, `rows[..3]` and `rows[..]`. Only an index can leave out an end.
    open_range: ($) =>
      prec.left(
        PREC.range,
        choice(
          seq(field("start", $._expression), ".."),
          seq(choice("..", "..="), field("end", $._expression)),
          "..",
        ),
      ),

    // Inside brackets there can also be a type with a `?`, as in `Stack[int?]`.
    _value: ($) => choice($._expression, $.optional_argument),

    optional_argument: ($) =>
      prec(PREC.ternary, seq(choice($._expression, $.optional_argument), "?")),

    // In `if let x = f() { ... } else err { ... }`, `err` is the error of `f`.
    if: ($) =>
      prec.right(
        seq(
          "if",
          choice(
            seq(optional(seq($.let, ";", repeat($._newline))), field("condition", $._expression)),
            field("condition", $.let),
          ),
          field("then", $.block),
          optional(
            seq(
              "else",
              choice(
                field("otherwise", $.if),
                seq(optional(field("error", $.identifier)), field("otherwise", $.block)),
              ),
            ),
          ),
        ),
      ),

    when: ($) =>
      seq("when", field("value", $._expression), "{", repeat(choice($.arm, $._separator)), "}"),

    // `1 | 2 | 3 { ... }` has several patterns.
    arm: ($) =>
      seq(
        field("pattern", $._pattern),
        repeat(seq("|", field("pattern", $._pattern))),
        field("body", $.block),
      ),

    // --- patterns ---

    _pattern: ($) => choice($._pattern_value, $.range_pattern),

    _pattern_value: ($) =>
      choice($.variant_pattern, $.negative_number, $.number, $.string, $.character, $.boolean, $.none),

    // `'0'..='9'`, or `200..300` without its end.
    range_pattern: ($) =>
      seq(field("start", $._pattern_value), choice("..", "..="), field("end", $._pattern_value)),

    negative_number: ($) => seq("-", $.number),

    // `Ok`, `Status.Failed(code)` or `http.Status.Ok`, and `_` for everything else.
    variant_pattern: ($) =>
      seq(
        repeat(seq(field("path", $.identifier), ".")),
        field("name", $.identifier),
        optional(seq("(", list(field("binding", $.identifier)), ")")),
      ),

    // --- words ---

    identifier: () => /[A-Za-z_][A-Za-z0-9_]*/,

    number: () =>
      token(
        choice(
          /0[xXbBoO][0-9A-Za-z_]+/,
          /[0-9][0-9_]*(\.[0-9][0-9_]*)?([eE][+-]?[0-9_]+)?([a-df-z][a-z0-9]*)?/,
        ),
      ),

    boolean: () => choice("true", "false"),

    none: () => "none",

    // `"text"`, or text over several lines between two `"""`.
    string: ($) =>
      choice(
        seq(
          '"',
          repeat(choice($.string_content, $.escape_sequence)),
          choice(token.immediate('"'), $._missing_quote),
        ),
        seq(
          '"""',
          repeat(choice(alias($._long_content, $.string_content), $.escape_sequence)),
          token.immediate('"""'),
        ),
      ),

    // `f"{name} is {age}"`, which can also have three quotes.
    format_string: ($) =>
      choice(
        seq(
          'f"',
          repeat(choice(alias($._format_content, $.string_content), $._format_part)),
          choice(token.immediate('"'), $._missing_quote),
        ),
        seq(
          'f"""',
          repeat(choice(alias($._long_format_content, $.string_content), $._format_part)),
          token.immediate('"""'),
        ),
      ),

    _format_part: ($) =>
      choice(
        $.escape_sequence,
        alias(token.immediate(choice("{{", "}}")), $.escape_sequence),
        $.format_value,
      ),

    format_value: ($) => seq(token.immediate("{"), $._expression, optional($.format_option), "}"),

    // `:.2` in `f"{price:.2}"`
    format_option: () => /:[^}\r\n]+/,

    escape_sequence: () => token.immediate(/\\(u\{[0-9A-Fa-f]*\}|[^\r\n])/),

    character: () => /'([^'\\\r\n]|\\(u\{[0-9A-Fa-f]*\}|[^\r\n]))'/,

    line_comment: () => token(seq("//", /[^\n]*/)),
  },
});
