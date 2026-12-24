# Kraken Implementation Plan

This plan builds the **Kraken** compiler in Rust step by step inside `/Users/mac/Desktop/pl`. Each stage produces a runnable CLI subcommand, clear error diagnostics, and automated tests before moving on to the next stage.

---

## Repository Layout

```text
/Users/mac/Desktop/pl/
├── DESIGN.md              # Language design specification
├── PLAN.md                # This build plan
├── Cargo.toml             # Rust crate (zero external dependencies for v0.1)
├── examples/              # Sample .kr programs used for testing and demos
├── proofs/                # Formal Lean 4 proofs of the memory-safety rules
├── tests/programs/        # Programs that must run, and programs that must be refused, with the expected result
└── src/
    ├── main.rs            # CLI driver (`lex`, `ast`, `check`, `ir`, `emit-c`, `build`, `run`, `fmt`, `lint`, `lsp`)
    ├── span.rs            # Byte offsets, line/column lookup, diagnostic formatting
    ├── token.rs           # Token definitions (keywords, operators, literals)
    ├── lexer.rs           # Stage 1: Tokenizer with newline & nested comment handling
    ├── ast.rs             # Stage 2: Abstract Syntax Tree definitions
    ├── parser.rs          # Stage 2: Recursive descent + Pratt expression parser
    ├── modules.rs         # Finds and loads the files of a program, following its imports
    ├── names.rs           # Replaces every name by its full name, and checks what is `pub`
    ├── types.rs           # Stage 3: Internal type representation, recursive SCC analysis & block-depth tags
    ├── checker/           # Stage 3: Type, exhaustiveness, borrow-lock, recursive-type & lifetime checker
    ├── ir.rs              # Stage 4: Middle IR (kIR) data structures, lowering, printer
    ├── runtime.rs         # Stage 5: Embedded C runtime header (`kraken_rt.h`) with fast size-class allocator
    └── codegen_c.rs       # Stage 5: kIR -> C11 code generator (iterative recursive drop/copy/eq) + `clang` driver
```

---

## Stage 1: Project Setup + Lexer (Done)

**Deliverables**:
- `Cargo.toml` for the `kraken` binary crate (zero external crates).
- `src/span.rs`: `Span { start, end }`, `SourceFile` line-table lookup, and readable compiler error rendering with source line underline.
- `src/token.rs`: Full token set (23 keywords):
  - Keywords: `struct`, `enum`, `fn`, `let`, `mut`, `in` (used in `for x in iter`), `if`, `else`, `when`, `for`, `while`, `break`, `continue`, `return`, `fails`, `fail`, `try`, `true`, `false`, `none`, `as`, `pub`, `import`
  - Literals: integers (decimal with `_` separators, hex `0x`, binary `0b`, octal `0o`, optional numeric suffix like `255u8`), floats (optional `f32`/`f64` suffix), chars (`'a'`, `'\n'`, `'🦀'`), strings (with `\n`, `\t`, `\"`, `\\` escapes)
  - Operators & punctuation: `->`, `..`, `<<=`, `>>=`, `<<`, `>>`, `==`, `!=`, `<=`, `>=`, `&&`, `||`, `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`, `+`, `-`, `*`, `/`, `%`, `&`, `|`, `^`, `~`, `=`, `!`, `<`, `>`, `?`, `.`, `,`, `:`, `;`, `(`, `)`, `{`, `}`, `[`, `]`
  - Synthetic `Newline` tokens plus optional `;` statement terminators (newlines suppressed inside `()` and `[]`, restored inside nested `{}`)
- `src/lexer.rs`: Handles UTF-8 input (including BOM skip), `//` line comments, nested `/* ... */` block comments, and clean error recovery.
- `kraken lex <file.kr>`.

---

## Stage 2: Parser + AST (Done)

**Deliverables**:
- `src/ast.rs` and `src/parser.rs`: Recursive descent + Pratt expression parser with error recovery, nesting depth limits, leading-dot multiline method chains, fixed-size arrays (`[T; N]` and `[val; N]`), `if`/`when` expressions, ternary `?:`, `try`/`else`, and optional semicolons.
- `kraken ast <file.kr>`.

---

## Stage 3: Type, Ownership & Block-Depth Lifetime Checker (Done)

**Deliverables**:
- `src/types.rs`: Canonical type system (`I8`..`I128`, `U8`..`U128`, `Isize`, `Usize`, `F32`, `F64`, `Char`, `Bool`, `Str`, `StrView`, `Void`, `Struct`, `Enum`, `List`, `Array`, `Map`, `Optional`, `Ref { mutable, inner }`, `Fallible`), Tarjan SCC recursive-type analysis (`is_boxed_optional`, `is_boxed_enum_field`, constructibility check), and linear-time type walks.
- `src/checker.rs`: Multi-pass semantic analyzer enforcing:
  1. Strict numeric types, explicit `as` casts, built-in constants, exhaustive `when`, optional `T?` and `fails E` unwrapping order.
  2. Unified ownership and borrow rules (`T`, `&T`, `&mut T`), non-lexical borrow release at last use, call-site aliasing checks, read-in-place locks for `print` and comparisons, map-key borrow locks, and persistent locks for borrows stored through `&mut` parameters.
  3. Block-depth lifetime checking and type-directed call propagation with zero `'a` annotations.
  4. Automatic recursive types (rejecting unbreakable inline cycles and uninhabited recursive types; allowing `Node?`, recursive enum payloads, `[Tree]`, `[K: MNode]`, `[N?; 2]`) and loop move-then-reassign (`head = Node(v: i, next: head)`).
- `kraken check <file.kr>`.

---

## Stage 4: Middle IR (kIR) (Done)

**Deliverables**:
- `src/ir.rs`: Typed `IrModule`, `IrStruct`, `IrEnum`, `IrFunction`, basic blocks, explicit 1-bit drop flags for conditional moves and temporary scopes, left-to-right operand evaluation copies, single-lookup place mutation for maps, deterministic drops along all exit paths, and bounds-check elision on provably safe `0..len` loops.
- `kraken ir <file.kr>` and IR verifier.

---

## Stage 5: C Codegen, Fast Runtime & Native Execution (Done)

**Deliverables**:
- `src/runtime.rs`: Self-contained C11 runtime header (`kraken_rt.h`) featuring:
  - Fast headerless `_Thread_local` size-class allocator (16-byte-aligned classes up to 512 B on 256 KiB slabs, exact sized `kr_free`/`kr_xrealloc`, plus `-DKR_PLAIN_MALLOC` and `-DKR_CHECK_ALLOC_SIZE` modes).
  - Compact 24-byte `KrStr`, `KrStrView`, bounds-checked slicing, UTF-8 checks, shortest round-trip float printing, saturating float-to-int casts, checked division, `lines()`, and `read_file`.
- `src/codegen_c.rs`:
  - C11 structs, tagged unions for `enum` and `fails`, null-pointer-optimized `&T?` and boxed recursive `T?`, boxed recursive enum payloads, `restrict` parameters for `&mut` borrows.
  - Stack-safe iterative drop (zero-allocation intrusive drop for single-type boxed SCCs, 40-byte worklist engine for general SCCs), iterative destination-passing `.copy()`, and short-circuiting iterative `==` (verified to 1,000,000+ levels deep across all recursive routes).
- CLI commands: `kraken emit-c`, `kraken build`, `kraken run` (plus `fmt`, `lint`, `lsp`).

---

## Stage 6: Language Expansion (In Progress)

Implemented in five verified steps (with Lean 4 proofs in `proofs/`):
1. **Step 1 (Done)**: Remove arenas (`arena`, `arena fn`, `in`, `new`, `.own()`), add automatic recursive types with stack-safe iterative drop/copy/`==`, loop move-then-reassign, and the fast headerless size-class runtime allocator.
2. **Step 2 (Done)**: Separate struct field borrows (`(var, field path)`), `&mut` cursor stepping, finished `if`-condition borrow release, and `xs.swap(i, j)` on lists and fixed arrays.
3. **Step 3 (Done)**: User-defined methods inside `struct`/`enum` (`&self`, `&mut self`, `self`, and type-level functions) and optional `from` clauses on returns, errors, and `&mut` parameters that store a borrow. The formatter, linter, language server and editor files know both. Test programs are in `tests/programs/`.
4. **Step 4 (Done)**: User-defined generics (`[T]`) for structs, enums, functions and methods. Every version that is used is written out as an ordinary declaration (`src/checker/generics.rs`), so the later stages see nothing generic. Test programs are in `tests/programs/generics_run.txt` and `generics_refused.txt`.
5. **Step 5 (Done)**: Folder modules, `pub` visibility, and quoted `import` forms. `src/modules.rs` loads every file of a program, and `src/names.rs` replaces each name by its full name (`net/http::Client`), so the checker and the later stages see one program. The opened file keeps its plain names, so a program in one file gives the same C as before. Test programs are in `tests/programs/modules_run.txt` and `modules_refused.txt`.

### Later Roadmap
- Built-in `soa [T]` (Struct-of-Arrays) layout for SIMD loops.
- Standard library collections (`Pool[T]`, `Graph[T]`, `Deque[T]`, `Set[T]`).
- Interfaces, concurrency (lightweight tasks + ownership-safe channels), direct LLVM/Cranelift backend from kIR, and C/WebAssembly interop.
