(_ "{" "}" @end) @indent
(_ "[" "]" @end) @indent
(_ "(" ")" @end) @indent

; A statement that goes on in the next line.
[
  (assignment)
  (binary_expression)
  (constant)
  (let)
  (member)
  (ternary_expression)
] @indent
