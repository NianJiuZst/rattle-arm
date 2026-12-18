# Rattle-ARM Continuous Development Status

- **Current Branch / HEAD**: `main` (base `d154f14` + Round 1 commits through `69b7a1b`, plus this status commit; local only, not pushed)
- **Host Environment**: macOS ARM64 (`arm64-apple-darwin25.6.0`), `Apple clang 21.0.0`, `rustc 1.99.1`, `cargo 1.99.1`, `rustfmt 1.10.0`, `clippy 0.1.99`
- **Swarm Configuration**: Coordinator `Gemini 4 Neon (XHigh)`; Execution workers (`app-dev`, `compiler-dev`, `verifier`) `Gemini Helium (XHigh)`; Stall monitor `Gemini 4 Neon (XHigh)`. (`codex` CLI is installed at `0.178.0` but unauthenticated — manual line-by-line coordinator diff audit + independent verifier adversarial testing used.)

---

## Round 1 Summary (Completed & Accepted)

### Accepted Commits on Local `main`
1. `3537ad1` — `feat(parser,module,fmt): support grouped use imports and test README examples`
2. `f897f41` — `fix(verifier,solver,x86_64,cert): close integer overflow soundness gap`
3. `bab8ee1` — `fix(verifier,solver): evaluate while conditions with wrapping semantics and decompose FM components`
4. `4fb83a1` — `apps/csv_stats: add verified Rattle-ARM CSV statistics tool, tests, and compiler obstacle repros`
5. `69b7a1b` — `apps/csv_stats: avoid wrapping pos + 1 < n lookahead in parser`

### Verified Application Capabilities
- **`apps/csv_stats/`** — Multi-module verified RFC-4180 CSV statistics CLI (`rattle.toml`, `src/parser.rt`, `src/main.rt`, `ref_csv_stats.py`, `run_tests.sh`, 8 samples + 3 CLI error tests):
  - Covers empty file, header-only, basic ASCII, UTF-8 Chinese & 4-byte emoji, commas & escaped quotes (`""`) inside quotes, LF/CRLF inside quotes, CRLF & bare CR line endings, wrong column counts, unclosed quotes, stray quotes, trailing chars after closing quotes, malformed headers.
  - Static verification: **107 proof obligations discharged**, **0 `assume` blocks**, **0 `--unproved`**, **0 `unsafe` in `parser.rt`**.
  - Remaining temporary FFI: `extern "C" { fn exit(code: i32); }` in `src/main.rt` solely for exit codes `1`/`2` (scheduled for removal in Round 2 once `std::process::exit` is added).
  - Independent verification (`verifier`): `run_tests.sh` 11/11 PASS + 18/18 adversarial edge cases PASS + 10,000-row stress test PASS (byte-identical stdout/stderr/exit code across Python ref `48.7 ms`, Rattle default `6.2 ms`, Rattle `-O` `5.1 ms`).
  - **Real bug caught by new verifier**: `f897f41` caught a genuine wrapping OOB lookahead bug (`if pos + 1 < n`) in `apps/csv_stats/src/parser.rt:94`, fixed in `69b7a1b`.

### Compiler, Verifier, Solver & Toolchain Fixes
1. **Integer Overflow Soundness (`f897f41`, `bab8ee1`)**:
   - Formalized fixed-width two's-complement wrapping runtime semantics for all 5 integer types (`i64`, `i32`, `usize`, `u32`, `u8`) with specification expressions evaluated in mathematical `Z`.
   - Extended `int_width_bounds`, `wrap_int_const`, `push_int_bounds`, and `term_to_symval` to `i64` and `usize` (and slice/str lengths `<= u64::MAX`); added sound symbolic cast narrowing in `eval_spec_val`; kept mixed-int spec ops and `usize` negation uncast in `Z`.
   - Fixed `while`-loop exit condition and `verify_loop_step_end` (`decreases`) to evaluate runtime loop conditions via `verify_expr` (closing a blocker caught by independent verification where `while x + 1 > x { return 0; } 1` falsely proved `ensures { result == 0 }` across `i64`/`i32`/`u8`/`usize`).
   - Replaced `i128::saturating_*` in `solver.rs` with `checked_*` and `wrapping_neg()` in `typeck.rs::eval_const_expr` with `checked_neg()` (plus missing `i32`/`u32`/`u8`/`f64`/`bool` binary const ops).
   - Guarded x86-64 signed `idivq` against `i64::MIN / -1` and `% -1` (`i64::MIN` and `0`, matching ARM64 `sdiv`/`msub` and `opt.rs`).
   - Fixed genuine unsound contracts/wraparounds in `std::math::{abs_i64, checked_div_i64}`, `Vec::push`, `String::{push_byte, push_str}`, `HashMapI64`/`StrMap::maybe_grow`, `rattlec new`'s `bounded_add`, `examples/{binary_search,fib_total,vec_at}.rt`, and `examples/verified_pkg/src/algo.rt`.
   - Upgraded JSON certificates to `schema_version: "1.1"` with `verification_mode`, `arithmetic_semantics`, and explicit `status` (`proved`, `proved_with_assumptions`, `runtime_checked`, `unprovable`), plus emitting `unprovable` certificates on verification failure and `runtime_checked` on `--unproved`.
2. **Solver Scalability (`bab8ee1`)**:
   - Fixed a real-world solver regression uncovered by `apps/csv_stats/src/parser.rt:197` where 52+ unrelated `u64::MAX`-bounded variables exhausted Fourier-Motzkin `MAX_ELIM_STEPS = 48`. Added connected-component decomposition (`split_ineq_components`) and a sound conjunctive-core fast path in `prove_goal`, also cutting `cargo test` `tests/e2e.rs` runtime from ~29.5s to ~16.0s.
3. **Grouped `use` Imports & README Automation (`3537ad1`)**:
   - Implemented `use prefix::{A, B as C, *};` across `ast.rs`, `parser.rs`, `module.rs`, and `fmt.rs` (preserving grouped syntax idempotently in `rattlec fmt`).
   - Added `tests/readme_examples.rs` to automatically extract, verify, and run all fenced Rattle examples in both `README.md` and `README.zh-CN.md` (default & `-O`).
   - Fixed `docs/LANGUAGE_GUIDE.md` div-by-zero exit code (`101` -> `102`).

### Test Results (Pre-Merge Independent Verification on `840a8d3` + `cab7d72`)
- `cargo fmt --all -- --check`: PASS (`EXIT=0`)
- `cargo clippy --all-targets -- -D warnings`: PASS (`EXIT=0`, 0 warnings)
- `cargo test`: PASS (`tests/e2e.rs`: 19/19, `tests/readme_examples.rs`: 2/2)
- `cargo test --release`: PASS (`tests/e2e.rs`: 19/19, `tests/readme_examples.rs`: 2/2)
- `cargo build --release`: PASS (`EXIT=0`; note pre-existing host `rust-objcopy` `libLLVM.dylib` debug-strip warning only)
- `apps/csv_stats/run_tests.sh`: PASS (11/11 + 10/10 adversarial & 10,000-row stress cases)
- Post-merge full check on integrated `main`: scheduled immediately with `verifier`.

### Platform Verification Matrix
| Target | Assembly (`emit-asm`) | Object (`--obj`, def & `-O`) | Link & Native Run | Notes |
| --- | --- | --- | --- | --- |
| `aarch64-apple-darwin` | Verified | Verified (Mach-O arm64) | Verified (def & `-O`, full suite + `csv_stats`) | Host platform |
| `x86_64-apple-darwin` | Verified (`idivq` guard inspected) | Verified (Mach-O x86_64) | Not run (no Rosetta/x86-64 test run yet; `--obj` C-link blocked by `#D7`) | Cross-assembled on ARM64 macOS |
| `aarch64-unknown-linux-gnu` | Verified | Verified (ELF aarch64) | Not run (no Linux ARM64 host/container here) | Cross-assembled on ARM64 macOS |
| `x86_64-unknown-linux-gnu` | Verified (`idivq` guard inspected) | Verified (ELF x86-64) | Not run (no Linux x86-64 host/container here) | Cross-assembled on ARM64 macOS |

---

## Newly Discovered Open Defects (Prioritized by Impact)

1. **`#D1` [High / Soundness & UX] Method calls in `requires`/`ensures` silently ignored + private field visibility bypass in specs**
   - Repro: `apps/csv_stats/repros/method_call_in_requires.rt`
   - `requires { n <= s.len() }` parses and typechecks without error, yet the verifier silently ignores it (leaving `n <= *s.len` unassumed); meanwhile private `.len` on `String`/`Vec` is accessible in contracts outside defining modules.
2. **`#D2` [High / Verifier Completeness] `&mut` call inside one-sided `if` in loop drops postcondition on merge**
   - Repro: `apps/csv_stats/repros/mut_ref_in_if_loses_postcondition.rt`
   - Calling `b.set(...)` inside a one-sided `if` loses `out_self.len == n` after branch merge, breaking loop invariant preservation.
3. **`#D3` [High / Verifier Completeness] `break;` inside `while` drops loop invariant / post-call facts on `&mut` struct arg**
   - Repro: `apps/csv_stats/repros/break_drops_loop_invariant.rt`
   - Adding `break;` inside a `while` loop causes post-loop facts on `&mut` struct fields (`s.a.len == s.b.len`) to be lost, whereas replacing `break;` with a boolean flag verifies cleanly.
4. **`#D4` [High / Diagnostics] Cross-module verification span reports entry file (`main.rt`) instead of defining module**
   - Repro: `apps/csv_stats/repros/cross_module_verify_span/`
   - Verification errors inside `helper.rt` or `std::*` render source path/line from `main.rt`.
5. **`#D5` [Medium / Stdlib] Missing `std::process::exit(code: i32)`**
   - Forces apps like `apps/csv_stats/src/main.rt` to declare `extern "C" { fn exit(code: i32); }` + `unsafe { exit(...); }`.
6. **`#D6` [Medium / Tooling] `rattlec fmt` strips internal comments and blank lines**
   - Prevents using `rattlec fmt` on documented application source files.
7. **`#D7` [Medium / Linker] `rattlec build --obj` unconditionally emits `_main` and references `___rt_init_args`**
   - Prevents linking `--obj` artifacts into external C test drivers (duplicate `_main` + undefined `___rt_init_args`).
8. **`#D8` [Low / CLI UX] `rattlec <subcmd> --help` exits `1` with `unknown option '--help'`**

---

## Audit Conclusion (Round 1)
- **Verdict**: **ACCEPTED & MERGED LOCALLY**. Every Round 1 requirement is met with raw reproducible evidence, independent verification caught and prevented a real `while`-loop soundness bug prior to merge, and cross-testing against `apps/csv_stats/` caught both a genuine app wraparound bug and a real solver scalability regression.

---

## Round 2 Next Executable Tasks
1. **Post-merge verification (`verifier`)**: Run all 5 Section 5 Cargo checks + `apps/csv_stats/run_tests.sh` on integrated `main` HEAD.
2. **Compiler & Stdlib (`compiler-dev`)**: Investigate and fix `#D1` (method calls in specs — reject explicitly or evaluate soundly, never silently drop!), `#D2` (`&mut` in one-sided `if` merge), `#D3` (`break;` in `while` on `&mut` struct), `#D4` (cross-module diagnostic spans), and `#D5` (add `std::process::exit` so apps need zero raw `extern "C"` for exit codes).
3. **Application Development (`app-dev`)**:
   - Develop a strict RFC-8259 **JSON Validator / Formatter / Stats / Query CLI** (`apps/json_tool/`) in Rattle (testing recursion, enums, Unicode/`\uXXXX` surrogate pairs, `f64`, precise `line:col` error diagnostics, generic containers `Vec`/`StrMap`, memory cleanup, and large files), verified against Python `json`.
   - Once Round 2 compiler/stdlib fixes land, return to **`apps/csv_stats/`** to remove `extern "C" { fn exit }` / `unsafe` via `std::process::exit`, adopt grouped `use`, and verify `#D1`–`#D5` improvements directly on the original app.
