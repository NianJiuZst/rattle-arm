# Rattle-ARM Continuous Development Status

- **Current Branch / HEAD**: `main` (base `d154f14` + Round 1 & Round 2 verified commits through `192338f`, plus status commits; authorized to push to `origin/main` by Coordinator after each verified round merge — workers remain local-only)
- **Remote Push Status**: Authorized by user; pushing Round 1 + Round 2 verified commits (`3537ad1..HEAD`) to `origin/main`.
- **Host Environment**: macOS ARM64 (`arm64-apple-darwin25.6.0`), `Apple clang 21.0.0`, `rustc 1.99.1`, `cargo 1.99.1`, `rustfmt 1.10.0`, `clippy 0.1.99`; Rosetta (`arch -x86_64`) confirmed unavailable (`Bad CPU type in executable`)
- **Swarm Configuration**: Coordinator `Gemini 4 Neon (XHigh)`; Execution workers (`app-dev`, `compiler-dev`, `verifier`) `Gemini Helium (XHigh)`; Stall monitor `Gemini 4 Neon (XHigh)`. (`codex` CLI `0.178.0` unauthenticated — manual line-by-line coordinator diff audit + independent verifier adversarial testing applied every round.)

---

## Maturity Evidence Snapshot (After Round 2)
- **Cargo suite**: `fmt`, `clippy -D warnings`, `cargo test` (**24/24** `e2e.rs` + **2/2** `readme_examples.rs`), `cargo test --release` (**24/24** + **2/2**), `cargo build --release` — all PASS.
- **Verified Production-Style Rattle Applications** (ZERO `unsafe`, ZERO `extern "C"`, ZERO `assume`, ZERO `--unproved`, `app_ffi: []`):
  1. **`apps/csv_stats/`** — RFC-4180 CSV statistics CLI (`107` proof obligations discharged; `11/11` corpus + `18/18` adversarial + 10k-row stress test at `5.1 ms` `-O` vs `48.7 ms` Python).
  2. **`apps/json_tool/`** — Strict RFC-8259 JSON validator / formatter / stats / dot-path query CLI (`145` proof obligations discharged, `1` div-check eliminated; `80/80` corpus + `130/130` adversarial RFC-8259 edge cases + 25k-value / 462 KiB stress test at `13.9 ms` `-O` vs `123.6 ms` Python).

---

## Round 2 Summary (Completed, Verified & Closed Loop on Original Apps)

### Accepted Commits on Local `main`
1. `dbe6ff2` — `fix(typeck,verifier): reject impure spec calls and soundly inline pure getters (#D1)`
2. `4c45a5e` — `fix(verifier): make merge_sym_val exhaustive and merge RefParam/RefLocal (#D2)`
3. `4239c63` — `fix(verifier): merge while break states via exit_tag instead of havocing (#D3)`
4. `8a436e2` — `fix(span,module,lib,lsp): track SourceMap and Span.file_id for cross-module diagnostics (#D4)`
5. `6ad11ad` — `feat(stdlib,runtime): add std::process::exit(code: i32) with ensures { false } (#D5)`
6. `94b0c52` — `apps/json_tool: add verified strict RFC-8259 JSON CLI tool and test suite`
7. `192338f` — `refactor(apps): adopt std::process::exit, spec .len(), and break in csv_stats and json_tool`

### Critical Soundness & Compiler Fixes Delivered
- **`#D1` [P0 Soundness + Completeness]**: Closed live soundness bug where `fn false_eq(a: &String, b: &String) ensures { a.len() == b.len() } {}` falsely verified via `__opaque == __opaque`; replaced `Term::Uninterp` with bounded pure single-expression inlining (`MAX_SPEC_CALL_DEPTH = 8`, requiring empty `requires`, no `&mut`, no statements, no wrapping arithmetic/casts/externs), and eliminated silent `__deref`/`__field`/`__arr`/`__len` aliasing.
- **`#D2` [P0 Soundness + Completeness]**: Closed live soundness bug where `fn false_mut_if(p: &mut i64, flag: bool) ensures { *p == 0 } { if flag { *p = 0; } }` falsely verified because `merge_sym_val` fell through to `_ => then_v.clone()`. Made `merge_sym_val` exhaustive across all 10 `SymVal` variants, recursively merging matching `RefParam` targets and cleanly havocing mismatched refs/shapes.
- **`#D3` [High Completeness]**: Replaced unconditional havoc after `while` `break;` with a single `exit_tag` selector (`0..=k`, pruning unreachable normal exit cleanly) so valid loop-exit facts survive while broken-invariant breaks remain rejected.
- **`#D4` [High Diagnostics]**: Added `FileId`, `SourceFile`, `SourceMap`, `Span.file_id`, and `Diagnostic::resolve_in(&SourceMap)` across `span.rs`, `lexer.rs`, `parser.rs`, `module.rs`, `lib.rs`, and `lsp.rs`. Cross-module errors (stderr + `--emit-cert` JSON) now accurately point to defining `.rt` files and `<std::*>` virtual modules.
- **`#D5` [Medium Stdlib]**: Added `std::process::exit(code: i32) ensures { false }` backed by `__rt_exit` in `runtime_c.rs`, eliminating raw `extern "C"` / `unsafe` from CLI apps and proving unreachable post-exit paths (eliminating downstream div-by-zero checks with `0` trusted assumptions).
- **Loop-Closure Verification (`192338f`)**: Returned to `apps/csv_stats/` and `apps/json_tool/`, removed ALL `extern "C" { fn exit }` and `unsafe` blocks, adopted grouped `use`, migrated `.len` -> `.len()` in contracts (`#D1`), restored one-sided `if` mutation (`#D2`) and direct `break;` (`#D3`). Both apps pass `run_tests.sh` (`11/11` and `80/80`) with `status: "proved"` and `app_ffi: []`.

### Round 1 Summary (Historical)
- Commits `3537ad1`, `f897f41`, `bab8ee1`, `4fb83a1`, `69b7a1b`, `0182002`: grouped `use` imports + `tests/readme_examples.rs`; fixed-width two's-complement wrapping overflow soundness across `i64`/`i32`/`usize`/`u32`/`u8` + `while` exit/`decreases` soundness + x86-64 `idivq` `i64::MIN / -1` guard + solver FM connected-component decomposition + certificate `schema_version: "1.1"`; initial `apps/csv_stats/` (which caught a real wraparound lookahead bug in `is_crlf`).

---

## Platform Verification Matrix
| Target | Assembly (`emit-asm`) | Object (`--obj`, def & `-O`) | Link & Native Run | Notes |
| --- | --- | --- | --- | --- |
| `aarch64-apple-darwin` | Verified | Verified (Mach-O arm64) | Verified (def & `-O`, `e2e` 24/24, `readme` 2/2, `csv_stats` 11/11, `json_tool` 80/80) | Host platform |
| `x86_64-apple-darwin` | Verified (`idivq` guard + `___rt_exit`) | Verified (Mach-O x86_64) | Not run (Rosetta unavailable: `Bad CPU type in executable`) | Cross-assembled on ARM64 macOS |
| `aarch64-unknown-linux-gnu` | Verified | Verified (ELF aarch64) | Not run (no Linux ARM64 host/container here) | Cross-assembled on ARM64 macOS |
| `x86_64-unknown-linux-gnu` | Verified (`idivq` guard + `__rt_exit`) | Verified (ELF x86-64) | Not run (no Linux x86-64 host/container here) | Cross-assembled on ARM64 macOS |

---

## Open Defects (Prioritized)
1. **`#D11` [High / Typeck Specs — In Progress in Round 3]** `result.<field>.<method>()` inside `ensures` fails with `error[typeck]: undefined variable 'result'` (`apps/csv_stats/repros/result_field_method_in_ensures.rt`). Blocks migrating the final 3 `result.*.len` lines in `csv_stats`/`json_tool` before `#D10`.
2. **`#D9` [High / Parser — In Progress in Round 3]** Block-ended control-flow statements (`if`/`while`/`match` without `;`) swallow a subsequent `*x = 0;` or `*r` as binary multiplication.
3. **`#D10` [High / Typeck Visibility — In Progress in Round 3]** `FieldDef.is_pub` is parsed but not enforced across module boundaries (must preserve `def_module` across generic monomorphization).
4. **`#D7` [Medium / Codegen & CLI — In Progress in Round 3]** Add `--no-main` for `build`/`emit-asm` so `--obj` files from programs with `fn main()` link cleanly into external C drivers.
5. **`#D8` [Low / CLI UX — In Progress in Round 3]** `rattlec <subcmd> --help` exits `1` instead of printing subcommand help and exiting `0`.
6. **`#D6` [Medium / Tooling — Deferred to Round 4]** `rattlec fmt` strips internal comments and blank lines.
7. **`#D12` [Low / CLI UX]** Piping `rattlec check ... | head -n 5` prints a Rust `Broken pipe` panic.

---

## Round 3 Active Tasks
1. **`compiler-dev`**: Implement `#D9` (parser block statements), stdlib ergonomics (`std::string::str_byte_at`, `String::push_str` memcpy, `Vec::from_raw_parts`, durable `std::fs::{read_bytes, write_bytes, append_bytes, append_string, rename}`), `#D8` (subcommand `--help`), `#D7` (`--no-main` + C-driver link test), `#D11` (`result.<field>.<method>()` in `ensures`), and `#D10` (`FieldDef.is_pub` cross-module visibility enforcement).
2. **`app-dev`**: Build **Pillar 4 (`apps/expr_lang/`)** — a verified multi-module expression & mini-script interpreter + canonical formatter in Rattle (recursion, enums, lexical scopes, `line:col` diagnostics, `fmt` idempotency + semantic preservation, zero `unsafe`/app-FFI, Python reference).
3. **Round 4 queued**:
   - Upgrade final 3 `result.*.len` -> `result.*.len()` in `csv_stats`/`json_tool` and verify `#D10` enforcement + `str_byte_at` cleanup in `json_tool` (`match_literal`).
   - Build **Pillar 3 (`apps/kv_store/`)** — crash-safe binary WAL persistent KV store on top of Round 3's durable `std::fs` binary/append/rename APIs!
   - Build **Pillar 2 (`apps/http_server/`)** — local TCP HTTP/1.1 service testing `std::net`, timeouts, disconnect, and resource release!
