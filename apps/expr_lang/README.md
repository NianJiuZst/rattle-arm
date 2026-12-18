# `expr_lang` — Verified Mini-Language Interpreter & Formatter (RattleExpr)

A 7-module, statically verified Rattle-ARM package (`apps/expr_lang/`) implementing **RattleExpr**: a lexically scoped, recursive expression & mini-script language with a byte-level lexer, precedence-climbing parser, canonical idempotent formatter, S-expression AST printer, and tree-walking interpreter.

Built with grouped `use` imports, `std::process::exit`, **zero `unsafe`**, **zero `extern "C"`**, **zero `assume`**, and **zero `--unproved`** across the entire package.

## Project Layout

- `rattle.toml` — package manifest (`opt = false`, so default builds omit `-O`)
- `src/token.rt` — token kinds, `Token`, and shared 1-based `ErrState`
- `src/ast.rt` — flat arena AST (`Program`, `ExprNode`, `StmtNode`, `BlockNode`, `FnNode`) with deterministic `.free()`
- `src/lexer.rt` — byte-level tokenizer (`//` comments, `i64` literals with overflow check, escapes `\" \\ \n \t \r`, 1-based byte `line:col`)
- `src/parser.rt` — precedence-climbing parser (`MAX_PARSE_DEPTH = 64`, duplicate-function rejection)
- `src/fmt.rt` — canonical 2-space source formatter and S-expression AST printer
- `src/eval.rt` — tree-walking interpreter (wrapping `i64`, short-circuit `&&`/`||`, block shadowing, frame isolation, `MAX_CALL_DEPTH = 64`, `MAX_STEPS = 100000`)
- `src/main.rt` — CLI dispatch (`run`, `fmt`, `ast`) and built-in `#[test]`
- `ref_expr_lang.py` — independent Python 3 reference implementing this exact specification
- `samples/valid/` — 6 valid programs (precedence/associativity, short-circuit, recursion, loops/shadowing, UTF-8 Chinese strings/escapes, ugly formatting + `i64::MAX`/`i64::MIN` wrapping)
- `samples/error/` — 13 error programs (lex, parse, runtime, recursion/step limits)
- `run_tests.sh` — runs `rattlec check`, `rattlec test` (default & `-O`), builds default & `-O`, and verifies byte-for-byte parity across `run`, `fmt`, `ast`, `fmt(fmt(x)) == fmt(x)`, `run(fmt(x)) == run(x)`, and all error paths
- `OBSTACLES.md` & `repros/` — compiler/verifier obstacles and minimal standalone repro

## CLI Usage & Exit Codes

```text
expr_lang run <file.expr>
expr_lang fmt <file.expr>
expr_lang ast <file.expr>
```

| Exit Code | Meaning | Output |
|---|---|---|
| `0` | Success | `run`: buffered `print(...)` lines + `=> <value>\n`; `fmt`: formatted source; `ast`: S-expression |
| `1` | Unreadable file, lex error, parse error, or runtime error | `error: line L, col C: <msg>\n` (or file read error) on `stderr`; `stdout` empty |
| `2` | Invalid CLI args or unknown subcommand | `error: usage: expr_lang <run\|fmt\|ast> <file.expr>\n` on `stderr` |

## Language Specification (RattleExpr)

### Grammar
- Top-level: zero or more `fn name(p1, p2) { stmts... }` definitions (`run` requires a 0-parameter `main` function; duplicate function names are rejected).
- Statements: `let x = expr;`, `x = expr;`, `if cond { ... } [else if cond { ... } | else { ... }]`, `while cond { ... }`, `return expr;`, `print(expr);`. Falling off the end of a function returns `0`.
- Precedence (lowest to highest):
  1. `||` (left-assoc, short-circuit)
  2. `&&` (left-assoc, short-circuit)
  3. `==`, `!=`, `<`, `<=`, `>`, `>=` (left-assoc)
  4. `+`, `-` (left-assoc)
  5. `*`, `/`, `%` (left-assoc)
  6. Unary `-`, `!` (right-assoc)
  7. Primary: `i64` literals (`0..=9223372036854775807`), `true`/`false`, UTF-8 `"..."` (`\" \\ \n \t \r`), identifiers, calls `f(a, b)`, `(expr)`.
- Line comments: `// ...` (skipped by lexer, not preserved by `fmt`).

### Value, Arithmetic & Scoping Semantics
- Value types: `i64`, `bool`, UTF-8 `str`.
- **Arithmetic**: 64-bit two's-complement wrapping `i64` (`+`, `-`, `*`, unary `-`), truncating `/` and `%` toward zero, `i64::MIN / -1 == i64::MIN`, `i64::MIN % -1 == 0`. Division or modulo by `0` fails cleanly at the operator's `line:col`.
- **Strings**: `+` concatenates `str + str`; mixing types (e.g., `1 + true`, `1 + "a"`) raises a runtime `type error`.
- **Equality & comparisons**: `==`/`!=` require matching types; `<`/`<=`/`>`/`>=` require `i64`.
- **Short-circuit logic**: `&&` and `||` require `bool` operands and skip evaluating the RHS when the LHS decides the result (`false && (1 / 0 == 0)` evaluates to `false`).
- **Scoping**: lexical block scoping with `let` shadowing; assignments update the innermost visible binding in the current function frame; functions cannot access callers' locals.
- **Safety limits**: `MAX_PARSE_DEPTH = 64`, `MAX_CALL_DEPTH = 64`, `MAX_STEPS = 100000`.
- **Canonical formatting**: 2-space indentation, blank line between functions, `else if` canonicalized to `else { if ... }`, left binary child wrapped iff `child_prec < parent_prec`, right binary child wrapped iff `child_prec <= parent_prec`, unary child wrapped iff unary/binary (`--x` -> `-(-x)`). Guarantees `fmt(fmt(src)) == fmt(src)` and `run(fmt(src)) == run(src)`.
- **Diagnostics**: 1-based `line` (increments on `\n`, `\r\n` counts once) and 1-based byte `col`.

## Build & Test

```bash
./target/release/rattlec check apps/expr_lang
./target/release/rattlec test apps/expr_lang
./apps/expr_lang/run_tests.sh
```
