# Grammar

The whole syntax on one page. The other pages explain what it means.

## How to read it

`'word'` stands for itself. `a?` is optional, `a*` is any number of times, `a+` is at least once, `a | b` is one of two, and `list(a)` is `a` several times with commas between them, where a last comma is allowed.

`TEXT` is a text in quotes. `LITERAL` is a number, a character, `true`, `false` or a text: `"..."`, `f"..."`, or one [over several lines](ref-text.md#over-several-lines).

## File

```api
file        = import* item*
import      = 'import' TEXT ('as' NAME)?
            | 'import' name_as 'from' TEXT
            | 'import' '{' list(name_as) '}' 'from' TEXT
name_as     = NAME ('as' NAME)?

item        = 'pub'? (const | struct | enum | trait | function)
            | impl | test | extern
const       = 'const' NAME (':' type)? '=' value
test        = 'test' TEXT block
extern      = 'extern' '"C"' 'from' TEXT '{' ('pub'? (c_struct | c_const | c_function))* '}'
c_struct    = ('struct' | 'union') NAME ('{' (NAME ':' type)* '..'? '}')?
c_const     = 'const' NAME ':' type
c_function  = 'fn' NAME '(' list(NAME ':' type | c_data | c_free) ')' ('->' type)?
c_data      = NAME '.' 'data'
c_free      = NAME '.' 'free'
```

A new value of a [struct or union of C](ref-c-structs.md#only-some-fields) can end with `..`: `tm(tm_year: 100, ..)`. In a `c_function`, `c_data` can also stand in the type of a function: `f: &fn(f.data, i32)`. See [C Calls Kraken](ref-c-callbacks.md#a-closure-with-variables).

## Types and functions

```api
struct      = 'struct' NAME types? '{' field* method* '}'
field       = 'pub'? NAME ':' type ('=' value)?
enum        = 'enum' NAME types? '{' variant* method* '}'
variant     = NAME ('(' list((NAME ':')? type) ')')?
types       = '[' list(NAME limits? ('=' type)?) ']'
limits      = ':' trait_name ('+' trait_name)*
trait_name  = NAME ('.' NAME)?

trait       = 'trait' NAME '{' (signature block?)* '}'
impl        = 'impl' trait_name 'for' type '{' function* '}'

function    = signature block
signature   = 'fn' NAME types? '(' list(param) ')' result?
method      = 'pub'? 'auto'? function
param       = NAME ':' type from? ('=' value)?
            | ('&' 'mut'?)? 'self' from?
result      = ('->' type from?)? ('fails' type from?)?
from        = 'from' list(NAME ('.' NAME)*)
```

Fields and variants end at the end of the line or with a comma. Only a function can have a type after the `=` in `types`. In the type of an `impl`, a type parameter can have `limits`, as in `Pair[T: Shape]`. In a trait and an `impl`, `Self` is a type.

## Type

```api
type        = NAME ('.' NAME)? ('[' list(type) ']')?
            | '[' type ']'                          list
            | '[' type ';' value ']'                fixed array
            | '[' type ':' type ']'                 map
            | '&' 'mut'? type                       pointer
            | '*' 'mut'? type                       pointer of C
            | 'fn' '(' list((NAME ':')? type) ')' result?
            | type '?'                              optional
            | '(' type ')'
```

`&T?` is an optional pointer. A pointer to an optional is `&(T?)`.

## Statements

```api
block       = '{' statement* '}'
statement   = 'let' 'mut'? NAME (':' type)? '=' value
            | place ('=' | '+=' | '-=' | '*=' | '/=' | '%=' | '&=' | '|=' | '^=' | '<<=' | '>>=') value
            | 'return' value?
            | 'fail' value
            | 'break' | 'continue'
            | 'while' value block
            | 'for' NAME (',' NAME)? 'in' value block
            | value
```

A statement ends at the end of the line or with `;`.

## Values

```api
value       = LITERAL | NAME
            | value '(' list((NAME ':')? value) ')'     call
            | value '.' NAME                            field or method
            | value '[' value ']'                       index
            | value '[' value? ('..' | '..=') value? ']'  part
            | ('-' | '!' | '~' | '*' | '&' 'mut'? | 'try') value
            | value 'as' type
            | value OPERATOR value
            | value '?' value ':' value
            | value 'else' value
            | value 'else' NAME? block
            | '[' list(value) ']'                       list
            | '[' value ';' value ']'                   repeated value
            | '[' list(value ':' value) ']' | '[:]'     map
            | if | when | block | '(' value ')'

if          = 'if' condition block ('else' (if | block))?
condition   = value
            | 'let' 'mut'? NAME (':' type)? '=' value (';' value)?
when        = 'when' value '{' arm* '}'
arm         = pattern ('|' pattern)* block
pattern     = end | end ('..' | '..=') end | '_' | NAME ('.' NAME)* ('(' list(NAME) ')')?
end         = '-'? LITERAL | NAME ('.' NAME)*
```

Which operator goes first is on the page about [operators](ref-operators.md#which-goes-first). The words in [Keywords](ref-keywords.md) can't be a `NAME`.
