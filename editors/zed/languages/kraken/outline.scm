(struct
  "pub"? @context
  "struct" @context
  name: (identifier) @name) @item

(extern
  "extern" @context
  header: (string) @name) @item

(union
  "pub"? @context
  "union" @context
  name: (identifier) @name) @item

(enum
  "pub"? @context
  "enum" @context
  name: (identifier) @name) @item

(trait
  "pub"? @context
  "trait" @context
  name: (identifier) @name) @item

(impl
  "impl" @context
  trait: (_) @name
  "for" @context
  type: (_) @name) @item

(function
  "pub"? @context
  "auto"? @context
  "fn" @context
  name: (identifier) @name) @item

(constant
  "pub"? @context
  "const" @context
  name: (identifier) @name) @item

(test
  "test" @context
  name: (string) @name) @item

(field
  "pub"? @context
  name: (identifier) @name) @item

(variant
  name: (identifier) @name) @item

(line_comment) @annotation
