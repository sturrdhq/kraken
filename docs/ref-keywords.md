# Keywords

Kraken has 23 keywords. They can't be used as names.

## All keywords

| Keyword | What it does |
| :--- | :--- |
| `as` | [Converts](ref-conversions.md) a number or character: `x as int`. In an import, gives [another name](ref-modules.md#imports) |
| `break` | Ends a [loop](ref-loops.md#break-and-continue) |
| `continue` | Goes to the next round of a [loop](ref-loops.md#break-and-continue) |
| `else` | The other side of an [`if`](ref-if.md), and what happens for [`none`](ref-optionals.md#else) or an [error](ref-errors.md#else) |
| `enum` | Declares a type with [variants](ref-enums.md) |
| `fail` | Ends a function with an [error](ref-errors.md#fail) |
| `fails` | Says in a signature which [error](ref-errors.md) a function can give |
| `false` | One of the two [`bool`](ref-bool-and-char.md#bool) values |
| `fn` | Declares a [function](ref-functions.md) or a [method](ref-methods.md). In a type, a [function value](ref-function-types.md) |
| `for` | [Loops](ref-loops.md#for) over a range, a collection or an iterator |
| `if` | Runs code only when something is [true](ref-if.md) |
| `import` | Uses another [module](ref-modules.md#imports) |
| `in` | Stands between the variable and the collection of a [`for`](ref-loops.md#for) |
| `let` | Makes a [variable](ref-variables.md) |
| `mut` | Allows changes: [`let mut`](ref-variables.md#let-mut) and [`&mut`](ref-borrowing.md#mut-t) |
| `none` | [No value](ref-optionals.md) |
| `pub` | Makes something visible to other [modules](ref-modules.md#pub) |
| `return` | Ends a [function](ref-functions.md#return), with or without a result |
| `struct` | Declares a type with [fields](ref-structs.md) |
| `true` | One of the two [`bool`](ref-bool-and-char.md#bool) values |
| `try` | Passes an error on to the [caller](ref-errors.md#try) |
| `when` | [Matches](ref-when.md) a value against several patterns |
| `while` | [Loops](ref-loops.md#while) as long as something is true |

## Words with a meaning in some places

These are ordinary names everywhere else, so a variable can be called `test` or `from`.

| Word | Where | What it does |
| :--- | :--- | :--- |
| `const` | top level | Declares a [constant](ref-variables.md#const) |
| `test` | top level, before a name in quotes | Declares a [test](ref-tests.md) |
| `trait` | top level, before a name | Declares a [trait](ref-traits.md) |
| `impl` | top level, before a name | Has the code of a [trait](ref-traits.md) for one type |
| `extern` | top level, before `"C"` | Declares functions of [C](ref-c.md) |
| `auto` | before `fn close(self)` | [Closes](ref-closing.md) a value by itself |
| `self` | first parameter of a method | The [value](ref-methods.md#self) that the method is called on |
| `from` | in a signature, an import and `extern "C"` | Says [where a borrow comes from](ref-from.md), or which [module](ref-modules.md#imports) something is in |

## Names of types

`int`, `float`, `bool`, `char`, `str`, `void` and the [number types](ref-integers.md) such as `u8` are not keywords, but nothing else at the top level can have these names.
