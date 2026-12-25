(struct
  "pub"? @context
  "struct" @context
  name: (identifier) @name) @item

(enum
  "pub"? @context
  "enum" @context
  name: (identifier) @name) @item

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
