# Rattle-ARM v0.3.0 Development Obstacles Log (`apps/csv_stats`)

Encountered while building, formally verifying, compiling (default and `-O`), and running `apps/csv_stats` against `target/release/rattlec` (commit `d154f14`, macOS ARM64).

---

## 1. Compiler / Verifier / Parser Bugs (with Minimal Repros)

### 1.1 Cross-module verification error spans point to `main.rt` instead of the defining module
- **Severity**: High (UX / debuggability)
- **Repro**: `repros/cross_module_verify_span/main.rt` + `repros/cross_module_verify_span/helper.rt`
- **Command**: `./target/release/rattlec check apps/csv_stats/repros/cross_module_verify_span/main.rt`
- **Expected**: Diagnostic span points to `helper.rt:1-4` (`pub fn bad`).
- **Actual**: Diagnostic names `'helper::bad'` correctly, but renders `--> .../main.rt:3:2` (`fn main() {`). In `apps/csv_stats`, errors in `src/parser.rt` pointed to unrelated lines or EOF (`src/main.rt:148:1` / `src/main.rt:150:1`).
- **Workaround**: Read the function name in the diagnostic header and locate the matching function in `src/parser.rt` manually.

### 1.2 Method calls inside `requires` contracts are silently accepted yet ignored by the verifier (plus private field visibility bypass in contracts)
- **Severity**: High (verifier UX & specification consistency)
- **Repro**: `repros/method_call_in_requires.rt`
- **Command**: `./target/release/rattlec check apps/csv_stats/repros/method_call_in_requires.rt`
- **Expected**: Either use `String::len`'s postcondition (`ensures { result == self.len }`) when evaluating `s.len()` in `requires`, or reject method calls in contracts during parsing/typechecking.
- **Actual**: Parser and typechecker accept `requires { n <= s.len() && pos < n }` with no warning, but verification fails with `unproved goal: (pos + 1) <= *s.len` and counterexample `*s.len >= 0, n >= 1, pos >= 0`.
- **Related observation**: Referencing the **private** field `s.len` of `std::string::String` or `std::vec::Vec` inside `requires`, `ensures`, and `invariant` outside those modules is accepted and works — bypassing field privacy. Without that bypass, callers cannot currently write loop invariants or preconditions relating `Vec`/`String` lengths because `.len()` is ignored.
- **Workaround**: Remove `n` parameter in `is_crlf` / `skip_to_next_line` / `parse_record` and call `let n = data.len();` inside each function; use `.len` directly in `Vec` invariants and contracts (e.g., `stats.empty_counts.len == col_count`).

### 1.3 Mutating a `&mut` argument inside a one-sided `if` branch within a loop drops its postcondition after the merge
- **Severity**: High (verifier completeness / usability)
- **Repro**: `repros/mut_ref_in_if_loses_postcondition.rt`
- **Command**: `./target/release/rattlec check apps/csv_stats/repros/mut_ref_in_if_loses_postcondition.rt`
- **Expected**: Verification succeeds; `assert { b.len == n };` passes inside the `if` branch, and the `else` branch does not modify `b`.
- **Actual**: Fails with `loop invariant is not preserved by loop body`, `unproved goal: (... && out_self#7.len == ret_std_vec_Vec__usize_len#0)`.
- **Related observation in `apps/csv_stats`**: Originally, `parser::analyze_csv` had an inline `while col < col_count` loop inside `while cur.pos < n`, mutating `stats.empty_counts` via `set` inside `if row_empty.at(col) == 1 { ... }`. It failed both after the `if`-merge and even after changing to unconditional `set` while inline in the outer loop (with `unproved goal: (col#46 + 1) <= out_row_empty#36.len`, counterexample `col#46 >= 24`, `out_row_empty#36.len = 24`). Extracting the inner loop into `accumulate_row` with unconditional `set` resolved it cleanly.
- **Workaround**: Replace `if flag == 1 { prev = ...; b.set(col, prev + 1); }` with unconditional `let next = if flag == 1 { prev + 1 } else { prev }; b.set(col, next);` inside `accumulate_row`. Also pass a zero-allocation `dummy_headers` `Vec<String>` when parsing data rows so `stats.headers` is never passed as `&mut` inside the data-row loop.

### 1.4 Exiting a `while` loop via `break;` drops the loop invariant / post-call facts on `&mut` struct arguments
- **Severity**: High (verifier completeness)
- **Repro**: `repros/break_drops_loop_invariant.rt`
- **Command**: `./target/release/rattlec check apps/csv_stats/repros/break_drops_loop_invariant.rt`
- **Expected**: Verification succeeds; `noop(&mut s.a)` ensures `x.len == old(x.len)`, and the loop invariant asserts `s.a.len == n && s.b.len == n`.
- **Actual**: Fails with `postcondition ('ensures') could not be proved`, `unproved goal: *s#7.a.len == *s#7.b.len`, with unconstrained `*s#7.a.len` and `*s#7.b.len`. Replacing `break;` with a boolean flag `stop = true;` and loop condition `while i < n && !stop` passes verification immediately (18 proof obligations discharged).
- **Workaround**: Replace `break;` on `RECORD_UNCLOSED_QUOTE` in `parser::analyze_csv` with `let mut hit_eof_error: bool = false;` and loop condition `while cur.pos < n && !hit_eof_error`.

### 1.5 Grouped `use` syntax documented in `docs/LANGUAGE_GUIDE.md` fails to parse
- **Severity**: Medium (docs/parser mismatch)
- **Repro**: `repros/grouped_use_syntax.rt`
- **Command**: `./target/release/rattlec check apps/csv_stats/repros/grouped_use_syntax.rt`
- **Expected**: Parses per `docs/LANGUAGE_GUIDE.md:496` (`use std::option::{Option, Result};`).
- **Actual**: `error[parse]: expected path segment, found LBrace`.
- **Workaround**: Use one `use` statement per imported item (matching `examples/systems_demo.rt`).

### 1.6 `rattlec fmt` silently deletes comments inside functions/items
- **Severity**: Medium (UX / destructive formatting)
- **Command**: `./target/release/rattlec fmt apps/csv_stats/src/parser.rt` (tested on temporary copies in `/tmp/`)
- **Expected**: Comments are preserved during formatting.
- **Actual**: Comments between top-level items (e.g., the `// Parse outcome for a single record:` doc comment) and inline comments inside function bodies (e.g., `// Quoted field`) are silently stripped, as are blank lines inside functions.
- **Workaround**: Do not run `rattlec fmt` in place on files whose comments must be preserved. Also note `.gitignore` ignores `**/*.out`, so expected outputs are stored as `expected/*.txt` rather than `expected/*.out`.

---

## 2. Standard Library & Language Ergonomics Gaps (Non-Bugs)

### 2.1 No `std::process::exit`
- `main()` always returns `()` and exits `0`. Returning non-zero exit codes on invalid CLI usage (`2`) or unreadable files (`1`) requires a minimal `extern "C" { fn exit(code: i32); }` binding in `src/main.rt`.
- **Removal path**: Replace `extern "C" { fn exit(code: i32); }` and `unsafe { exit(...); }` with `std::process::exit(...)` once added to the stdlib.
- **Safety note**: `std::io::eprintln_str` writes directly to fd `2` via unbuffered POSIX `write(2)`, so no buffered `stderr` output is lost when calling libc `exit`.

### 2.2 Manual heap memory management (no `Drop` / ownership move checking)
- `String` and `Vec<T>` are copied bitwise on assignment/return and require explicit `.free()`.
- Every `String` pushed into `stats.headers` is freed once in `CsvStats::free_headers()` (called both on malformed header error and in `CsvStats::free()`), while `print_report` borrows `stats.headers.at(i)` as a non-owning bitwise copy.

### 2.3 No `char` literals or byte literals (`b','`)
- CSV delimiter constants are expressed as decimal `u8` constants (`BYTE_LF = 10`, `BYTE_CR = 13`, `BYTE_QUOTE = 34`, `BYTE_COMMA = 44`).

### 2.4 Runtime `assert_eq_*` / `runtime_assert` do not feed facts to the static verifier
- In `#[test] fn test_basic_and_empty`, `assert_eq_usize(s1.empty_counts.len(), 3);` does not discharge the static precondition `index < self.len` on `s1.empty_counts.at(0)`. Guarding the reads with `if s1.empty_counts.len() == 3 { ... } else { runtime_assert(false); }` keeps the runtime test strict and satisfies the verifier statically.

### 2.5 Build toolchain warning (host environment)
- `cargo build --release` emits a non-fatal warning from `rust-objcopy` failing to load `@rpath/libLLVM.dylib` while stripping debug info; the resulting `target/release/rattlec` binary works normally.

---

## 3. Verifier Wins Worth Noting

- **Real bug caught in app code**: Adding `ensures { result.empty_counts.len == result.headers.len }` to `analyze_csv` immediately caught a genuine malformed-header bug where partial headers had already been pushed into `stats.headers` before returning early on `hdr_status != RECORD_OK` (with `stats.empty_counts` still empty). Adding `stats.free_headers()` fixed both the invariant and a partial-header leak.
- **No `-O` regressions**: Default and `-O` builds produced byte-for-byte identical outputs and exit codes across all 8 sample CSVs and all 3 CLI error cases.
- **UTF-8, `Vec<String>`, `Vec<Anomaly>` (struct with enum), `std::fs`, and `std::env` all worked cleanly out of the box** with zero compiler crashes or miscompilations.
- **Zero `assume` / zero `--unproved`**: `rattlec check apps/csv_stats` discharges all 107 proof obligations.
- **Follow-up verifier win (wrapping overflow check)**: When cross-tested against compiler commit `489800a`, the sound overflow verifier caught a genuine `usize` wrap-around out-of-bounds bug in `parser::is_crlf` (`if pos + 1 < n` wraps to `0 < n` when `pos == u64::MAX`). Fixed both `is_crlf` and the escaped-quote lookahead in `parse_record` to use `n >= 2 && pos < n - 1`. (Note: after fixing `is_crlf`, `489800a` still falsely rejected `src/parser.rt:197`, which was subsequently resolved in `840a8d3`.)

---

## 4. Round 2 Loop-Closure Status (on `94b0c52`)

- **RESOLVED — `1.1` Cross-module verify spans (`#D4`)**: Verified diagnostics now accurately point to `src/parser.rt` and `src/value.rt`.
- **RESOLVED (partial) — `1.2` Method calls in contracts (`#D1`)**: `.len()` now works in `requires`, `ensures`, and `invariant` for `self`, params, and locals (`self.headers.len()`, `stats.empty_counts.len()`, `row_empty.len()`). **New gap found**: calling a method on a field of `result` inside `ensures` (e.g. `result.v.len()`) fails with `error[typeck]: undefined variable 'result'` — isolated in `repros/result_field_method_in_ensures.rt`.
- **RESOLVED — `1.3` `&mut` call in one-sided `if` inside loop (`#D2`)**: `accumulate_row` now uses `if row_empty.at(col) == 1 { ... empty_counts.set(...); }` directly.
- **RESOLVED — `1.4` `break;` drops loop invariant (`#D3`)**: `analyze_csv` now uses direct `break;` on `RECORD_UNCLOSED_QUOTE` instead of `hit_eof_error`.
- **RESOLVED — `1.5` Grouped `use` syntax**: Adopted in `src/main.rt` (`use parser::{...};`, `use std::env::{...};`, `use std::io::{...};`).
- **RESOLVED — `2.1` No `std::process::exit` (`#D5`)**: Removed `extern "C" { fn exit(code: i32); }` and all `unsafe` blocks; `apps/csv_stats/src/` now has **0 `unsafe`**, **0 app-level FFI**, and **0 `assume`**.
