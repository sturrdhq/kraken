; When two rules match the same word, the later one counts.

(identifier) @variable

; --- types ---

((identifier) @type
  (#match? @type "^[A-Z]"))

((identifier) @constant
  (#match? @constant "^[A-Z][A-Z_][A-Z0-9_]*$"))

(named_type
  name: (identifier) @type)

((identifier) @type.builtin
  (#any-of? @type.builtin
    "int" "i8" "i16" "i32" "i64" "i128" "isize" "u8" "u16" "u32" "u64" "u128" "usize" "float" "f32"
    "f64" "char" "bool" "str" "void"))

(struct
  name: (identifier) @type)

(union
  name: (identifier) @type)

(enum
  name: (identifier) @type)

(trait
  name: (identifier) @type)

(type_parameters
  (identifier) @type)

(variant
  name: (identifier) @variant)

; --- modules ---

(named_type
  module: (identifier) @variable)

(import
  path: (string) @string)

((call
  function: (identifier) @type)
  (#match? @type "^[A-Z]"))

; --- names ---

(parameter
  name: (identifier) @variable.parameter)

; `clicked.data` in a function of C, and in the type of `clicked`
(function_part
  function: (identifier) @variable.parameter
  part: (identifier) @property)

((function_type
  (parameter
    type: (named_type
      module: (identifier) @variable.parameter
      name: (identifier) @property)))
  (#any-of? @property "data" "free"))

(from_path
  .
  (identifier) @variable.parameter)

(field
  name: (identifier) @property)

(variant_field
  name: (identifier) @property)

(named_argument
  name: (identifier) @property)

(from_path
  "."
  (identifier) @property)

((member
  name: (identifier) @property)
  (#match? @property "^[a-z_]"))

; `Status.Ok`, `http.Status.Ok` and `Slot[int].Empty`
((member
  object: [
    (identifier) @type
    (member
      name: (identifier) @type)
    (index
      object: [
        (identifier) @type
        (member
          name: (identifier) @type)
      ])
  ]
  name: (identifier) @variant)
  (#match? @type "^[A-Z]")
  (#match? @variant "^[A-Z]"))

(variant_pattern
  name: (identifier) @variant)

; A constant, as in `ESCAPE { ... }` and `keys.ESCAPE { ... }`. `Method.GET` is a variant.
((variant_pattern
  .
  name: (identifier) @constant)
  (#match? @constant "^[A-Z][A-Z_][A-Z0-9_]*$"))

((variant_pattern
  .
  path: (identifier) @variable
  .
  name: (identifier) @constant)
  (#match? @variable "^[a-z_]")
  (#match? @constant "^[A-Z][A-Z_][A-Z0-9_]*$"))

((variant_pattern
  name: (identifier) @variable.special)
  (#eq? @variable.special "_"))

(constant
  name: (identifier) @constant)

(function
  name: (identifier) @function)

((call
  function: (identifier) @function)
  (#match? @function "^[a-z_]"))

((call
  function: (member
    name: (identifier) @function))
  (#match? @function "^[a-z_]"))

; `largest[int](1, 2)`
((call
  function: (index
    object: (identifier) @function))
  (#match? @function "^[a-z_]"))

((call
  function: (index
    object: (member
      name: (identifier) @function)))
  (#match? @function "^[a-z_]"))

((identifier) @variable.special
  (#eq? @variable.special "self"))

(self_parameter
  "self" @variable.special)

; --- values ---

[
  (string)
  (format_string)
  (character)
] @string

; `{name}` in formatted text is code again.
(format_value) @embedded

(escape_sequence) @string.escape

(number) @number

(boolean) @boolean

(none) @constant.builtin

[
  (line_comment)
  (block_comment)
] @comment

; What the editor shows about a name when the mouse is over it.
((line_comment) @comment.doc
  (#match? @comment.doc "^///"))

; --- words ---

[
  "as"
  "auto"
  "const"
  "else"
  "enum"
  "extern"
  "fail"
  "fails"
  "fn"
  "for"
  "from"
  "if"
  "impl"
  "import"
  "in"
  "let"
  "mut"
  "pub"
  "return"
  "struct"
  "test"
  "trait"
  "try"
  "union"
  "when"
  "while"
  (break)
  (continue)
] @keyword

; --- signs ---

[
  "->"
  ".."
  "..="
  "="
  "+="
  "-="
  "*="
  "/="
  "%="
  "&="
  "|="
  "^="
  "<<="
  ">>="
  "||"
  "&&"
  "=="
  "!="
  "<"
  "<="
  ">"
  ">="
  "|"
  "^"
  "&"
  "<<"
  ">>"
  "+"
  "-"
  "*"
  "/"
  "%"
  "!"
  "~"
  "?"
] @operator

[
  "{"
  "}"
  "["
  "]"
  "("
  ")"
] @punctuation.bracket

[
  "."
  ","
  ":"
  ";"
] @punctuation.delimiter

(format_value
  [
    "{"
    "}"
  ] @punctuation.special)

(format_option) @string.special
