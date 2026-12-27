if exists("b:current_syntax")
  finish
endif

syntax keyword krakenConditional if else when
syntax keyword krakenRepeat for while break continue in
syntax keyword krakenStatement return fail try
syntax keyword krakenKeyword fn let as
syntax keyword krakenStructure struct enum
syntax keyword krakenStorage pub mut fails
syntax keyword krakenInclude import
syntax keyword krakenConstant true false none
syntax keyword krakenType int i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize
syntax keyword krakenType float f32 f64 char bool str void
syntax match krakenStorage /\<from\ze\s\+\(\(as\|in\|else\)\>\)\@!\h/
syntax match krakenStorage /\<auto\ze\s\+fn\>/
syntax match krakenInclude /\<from\ze\s*"/
" `0..self.count` ends with `self`, but in `a.self` it would be a field.
syntax match krakenSelf /\%(\.\.\|\.\@1<!\)\@2<=\<self\>/
syntax match krakenKeyword /\<const\ze\s\+\h\w*\s*\%(:\|==\@!\)/
syntax match krakenKeyword /^\s*\zs\<test\ze\s*"/
syntax match krakenKeyword /^\s*\zs\<extern\ze\s*"/
" In a block of C. `for union in rows` has a variable with this name.
syntax match krakenStructure /\<union\ze\s\+\%(\%(as\|in\|else\)\>\)\@!\h\w*\s*\%([{};]\|\/[/*]\|$\)/
syntax match krakenStructure /\%(^\s*\%(pub\s\+\)\?\)\@<=\<trait\ze\s\+\h\w*\s*\%([[{]\|$\)/
syntax match krakenStructure /^\s*\zs\<impl\ze\s\+\h[^:=(]*\<for\>/
syntax match krakenUserType /\<[A-Z]\w*\>/
syntax match krakenUserType /\%(\<\%(struct\|union\|enum\)\s\+\)\@20<=\<\h\w*/
syntax match krakenConstantName /\%(\<\%(struct\|union\|enum\|trait\)\s\+\)\@<!\<[A-Z][A-Z_][A-Z0-9_]*\>\%(\s*(\)\@!/
syntax match krakenConstantName /\%(\<const\s\+\)\@<=\h\w*\ze\s*\%(:\|==\@!\)/
syntax match krakenFunction /\<[a-z_]\w*\ze\%(\[\%([^][()]\|\[\%([^][()]\|\[[^][()]*\]\)*\]\)*\]\)\?\s*(/
syntax match krakenFunction /\%(\<fn\s\+\)\@20<=\<\h\w*/
" C can use words of the language as names: `event.in` and `wide(in: 1)`. A keyword comes before a match that starts
" at the same place, so these start one character earlier.
syntax match krakenName /[0-9A-Za-z_)\]]\@1<=\.\%(as\|else\|enum\|fail\|fails\|fn\|for\|if\|import\|in\|let\|mut\|pub\|struct\|try\|when\|while\|break\|continue\|false\|none\|return\|true\)\>/
syntax match krakenName /[(,[:space:]]\%(as\|else\|enum\|fail\|fails\|fn\|for\|if\|import\|in\|let\|mut\|pub\|struct\|try\|when\|while\)\ze\s*:/
syntax match krakenNumber /\<\d[0-9_]*\(\.\d[0-9_]*\)\?\([eE][+-]\?\d[0-9_]*\)\?\(_\?[iuf]\w*\)\?\>/
syntax match krakenNumber /\<0[xbo][0-9A-Za-z_]*\>/
syntax match krakenEscape /\\\([nrt0\\"']\|u{\x\{1,6}}\)/ contained
syntax region krakenString start=/"/ skip=/\\./ end=/"/ oneline contains=krakenEscape
syntax region krakenBraces start=/{/ end=/}/ oneline transparent contains=TOP
" The end can have an option, like `:.2` in `f"{price:.2}"`.
syntax region krakenValue matchgroup=krakenEscape start=/{/ end=/\(:\(\.\d\+\|0\d\+[xX]\?\|[xX]\)\)\?}/ contained oneline contains=TOP,krakenLongText
syntax match krakenDoubled /{{\|}}/ contained
syntax region krakenString matchgroup=krakenString start=/\<f"/ skip=/\\./ end=/"/ oneline contains=krakenEscape,krakenDoubled,krakenValue
" Text over several lines. A value in formatted text ends on its line, so there is none in it.
syntax region krakenLongText start=/"""/ skip=/\\./ end=/"""/ contains=krakenEscape
syntax region krakenLongText matchgroup=krakenLongText start=/\<f"""/ skip=/\\./ end=/"""/ contains=krakenEscape,krakenDoubled,krakenValue
syntax match krakenChar /'\(\\u{\x\{1,6}}\|\\.\|[^'\\]\)'/ contains=krakenEscape
syntax match krakenComment /\/\/.*$/ contains=@Spell
syntax match krakenDocComment /\/\/\/.*$/ contains=@Spell
syntax region krakenComment start=/\/\*/ end=/\*\// contains=krakenComment,@Spell

" A long comment or text can start above the screen, and a text ends with the same `"""`.
syntax sync fromstart

highlight default link krakenConditional Conditional
highlight default link krakenRepeat Repeat
highlight default link krakenStatement Statement
highlight default link krakenKeyword Keyword
highlight default link krakenStructure Structure
highlight default link krakenStorage StorageClass
highlight default link krakenInclude Include
highlight default link krakenConstant Constant
highlight default link krakenConstantName Constant
" The language server's name for a constant.
highlight default link @lsp.typemod.variable.readonly.kraken Constant
" And for `:.2` in f"{price:.2}".
highlight default link @lsp.type.formatSpecifier.kraken SpecialChar
highlight default link krakenSelf Identifier
highlight default link krakenType Type
highlight default link krakenUserType Type
highlight default link krakenFunction Function
highlight default link krakenNumber Number
highlight default link krakenEscape SpecialChar
highlight default link krakenDoubled SpecialChar
highlight default link krakenString String
highlight default link krakenLongText String
highlight default link krakenChar Character
highlight default link krakenComment Comment
highlight default link krakenDocComment SpecialComment

let b:current_syntax = "kraken"
