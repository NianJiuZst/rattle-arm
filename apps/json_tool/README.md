# `json_tool` — Strict RFC-8259 JSON CLI Tool in Rattle-ARM

A multi-module, statically verified RFC-8259 JSON CLI tool written in Rattle-ARM (`apps/json_tool/`), built with the Round 1 grouped `use` imports and sound two's-complement wrapping overflow verifier (`schema_version: "1.1"`, `status: "proved"`, zero `assume`, zero `--unproved`, zero `unsafe` in core modules).

## Project Layout

- `rattle.toml` — package manifest (`opt = false`, so default builds omit `-O`)
- `src/value.rt` — flat arena-backed AST (`JsonDoc`, `JsonNode`, `JsonMember`, `JsonStats`) with deterministic `.free()`
- `src/parser.rt` — strict RFC-8259 byte-level lexer and recursive-descent parser
- `src/format.rt` — canonical compact formatter, recursive stats calculator, and dot-path `get` resolver
- `src/main.rt` — CLI dispatch (`validate`, `stats`, `format`, `get`), `std::fs::read_to_string`, grouped `use` imports, minimal `extern "C" { fn exit(code: i32); }`, and built-in `#[test]`
- `ref_json_tool.py` — independent Python 3 reference implementing this exact specification
- `samples/valid/` — 9 valid JSON samples (primitives, empty containers, numbers, UTF-8/Chinese/emoji/surrogate pairs, escapes incl. `\u0000`, nested/duplicate keys, depth 64, 600-object 133 KB file)
- `samples/invalid/` — 19 invalid JSON samples covering RFC-8259 syntax/unicode/depth errors
- `run_tests.sh` — runs `rattlec check`, `rattlec test` (default & `-O`), builds default & `-O` native binaries, and verifies byte-for-byte parity across default, `-O`, Python ref, format idempotency, and exit codes
- `OBSTACLES.md` — development obstacles, verifier/stdlib observations, and Round 2 findings
- `repros/README.md` — cross-reference to compiler repros

## CLI Usage & Exit Codes

```text
json_tool validate <file.json>
json_tool stats    <file.json>
json_tool format   <file.json>
json_tool get      <file.json> <path>
```

| Exit Code | Meaning | Output |
|---|---|---|
| `0` | Success | `validate`: `OK\n`; `stats`: stats block; `format`/`get`: canonical compact JSON + `\n` |
| `1` | Unreadable file, parse error, invalid path, or missing path | `error: ...` on `stderr` |
| `2` | Invalid CLI argument count or unknown subcommand | `error: usage: json_tool <validate|stats|format|get> <file.json> [path]\n` on `stderr` |

## RFC-8259 Specification Rules

### Syntax & Whitespace
- Input is parsed as UTF-8 bytes.
- Only RFC-8259 whitespace bytes are accepted outside strings: space (`0x20`), tab (`0x09`), LF (`0x0A`), and CR (`0x0D`). Other control bytes (e.g., `\x0c`, `\x0b`) are rejected.
- Trailing commas in arrays/objects, empty input, whitespace-only input, and trailing tokens after the root value are rejected.

### Numbers (Canonical Formatting Rule)
- Validates strict RFC-8259 number syntax: `-? (0 | [1-9][0-9]*) ('.' [0-9]+)? ([eE] [+-]? [0-9]+)?`.
  - Rejects leading zeros (`01`), trailing decimal dots (`1.`), leading dots (`.5`), and exponents without digits (`1e+`).
- **Canonical formatting**: validated number lexemes are preserved **verbatim** (e.g., `-0`, `3.1400`, `1E-10`, `9007199254740993`). This guarantees exact precision, zero locale/IEEE-754 drift, byte-for-byte parity between Rattle and Python, and trivial idempotency (`format(format(x)) == format(x)`).

### Strings & Unicode Escapes
- Unescaped control bytes (`0x00..=0x1F`) inside strings are rejected.
- Supported escapes: `\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`, and `\uXXXX` (4 ASCII hex digits).
- UTF-16 surrogate pairs (`\uD800..\uDBFF` immediately followed by `\uDC00..\uDFFF`) are decoded to 4-byte UTF-8. Lone high surrogates, high surrogates not followed by a valid low surrogate, and lone low surrogates are rejected.
- `\u0000` is accepted and stored in length-tracked `std::string::String` buffers as byte `0x00`.
- **Canonical escaping (`format`/`get`)**:
  - `"` -> `\"`, `\` -> `\\`, `0x08` -> `\b`, `0x0C` -> `\f`, `0x0A` -> `\n`, `0x0D` -> `\r`, `0x09` -> `\t`.
  - Other `0x00..=0x1F` -> lowercase `\u00xx`.
  - `/` and all UTF-8 bytes `>= 0x80` are emitted verbatim.

### Duplicate Object Keys
- Objects preserve **insertion order** as parsed for `validate`, `stats`, and `format`.
- Every value under duplicate keys is counted in `stats`.
- `get` resolves duplicate keys with **last-write-wins** (reverse member scan).

### Nesting Depth Limit
- `MAX_DEPTH = 64` (0-based: a root primitive, `{}`, or `[]` has depth `0`; direct children have depth `1`).
- 64 nested containers (`[[...1...]]`) succeed with `max_depth: 64`.
- Entering a 65th nested `[` or `{` fails cleanly with `nesting depth limit exceeded`.

### Line & Column Error Reporting
- Format: `error: line <L>, col <C>: <message>\n` on `stderr` (exit `1`).
- `line` is 1-based and increments on `\n` (with `\r\n` counted as a single line break; bare `\r` advances `col` without incrementing `line`).
- `col` is the 1-based **byte** offset on the current line.

### `stats` Output Format
```text
top_type: <null|boolean|number|string|array|object>
objects: <count>
arrays: <count>
strings: <count>
numbers: <count>
booleans: <count>
nulls: <count>
total_values: <count>
max_depth: <depth>
```
Object keys are **not** counted as `strings` values; `total_values` equals the sum of the six type counts.

### `get` Path Syntax
- `.` selects the root value.
- Otherwise split on `.` into non-empty segments (e.g., `users.0.name`, `信息.标题`). Empty path `""`, leading dot `.a`, trailing dot `a.`, and consecutive dots `a..b` fail with `error: invalid path: <path>` (exit `1`).
- Array indices must be canonical non-negative ASCII integers (`"0"` or `[1-9][0-9]*`, no leading zeros or signs) strictly less than the array length.
- Missing keys, type mismatches, or invalid/out-of-bounds indices fail with `error: path not found: <path>` (exit `1`).

## Build & Test

```bash
# Verify and emit JSON certificate
./target/release/rattlec check apps/json_tool --emit-cert /tmp/json_tool.cert.json

# Run built-in tests (default and -O)
./target/release/rattlec test apps/json_tool
./target/release/rattlec test apps/json_tool -O

# Build binaries
./target/release/rattlec build apps/json_tool -o /tmp/json_tool
./target/release/rattlec build apps/json_tool -O -o /tmp/json_tool_opt

# Run full differential test suite (80 checks: default vs -O vs Python ref + idempotency)
./apps/json_tool/run_tests.sh
```

## Safety & Zero-FFI Status

- Upgraded in Round 2 to use `std::process::exit` and pure `.len()` method calls in contracts across `src/value.rt`, `src/parser.rt`, and `src/format.rt`.
- Contains **zero `unsafe`**, **zero `extern "C"`**, **zero `assume`**, and **zero `--unproved`** across the entire package.
- Note: `JsonDoc::new` temporarily keeps `result.*.len` in `ensures` due to `apps/csv_stats/repros/result_field_method_in_ensures.rt` (`result.v.len()` fails with `undefined variable 'result'` in `typeck`).
