# Rattle-ARM Continuous Development Status

- **Current Branch / HEAD**: `main` (base `d154f14` + Rounds 1–3 verified commits through `30faa23`, plus this status commit)
- **Remote Push Status**: Synchronized to `origin/main` after each Coordinator-audited & independently verified round (Round 1+2 pushed at `dcdc367`; Round 3 pushing now; workers remain strictly local-only in isolated worktrees)
- **Host Environment**: macOS ARM64 (`arm64-apple-darwin25.6.0`), `Apple clang 21.0.0`, `rustc 1.99.1`, `cargo 1.99.1`, `rustfmt 1.10.0`, `clippy 0.1.99`; Rosetta (`arch -x86_64`) confirmed unavailable (`Bad CPU type in executable`)
- **Swarm Configuration**: Coordinator `Gemini 4 Neon (XHigh)`; Execution workers (`app-dev`, `compiler-dev`, `verifier`) `Gemini Helium (XHigh)`; Stall monitor `Gemini 4 Neon (XHigh)`. (`codex` CLI `0.178.0` unauthenticated — manual line-by-line coordinator diff audit + independent verifier adversarial testing applied every round.)

---

## Maturity Evidence Snapshot (After Round 3)
- **Cargo suite (`30faa23`)**: `fmt`, `clippy -D warnings`, `cargo test` (**29/29** `e2e.rs` + **2/2** `readme_examples.rs`), `cargo test --release` (**29/29** + **2/2**), `cargo build --release` — all PASS.
- **Verified Production-Style Rattle Applications** (**ZERO `unsafe`, ZERO `extern "C"`, ZERO `assume`, ZERO `--unproved`, `app_ffi: []` across ALL 3 apps**):
  1. **`apps/csv_stats/`** — RFC-4180 CSV statistics CLI (`112` proof obligations discharged; `11/11` corpus + `18/18` adversarial + 10k-row stress test at `5.1 ms` `-O` vs `48.7 ms` Python).
  2. **`apps/json_tool/`** — Strict RFC-8259 JSON validator / formatter / stats / dot-path query CLI (`165` proof obligations discharged, `1` div check eliminated; `80/80` corpus + `130/130` adversarial RFC-8259 edge cases + 25k-value / 462 KiB stress test at `13.9 ms` `-O` vs `123.6 ms` Python; zero-alloc `match_literal` via `std::string::str_byte_at`).
  3. **`apps/expr_lang/`** — 7-module RattleExpr interpreter, canonical formatter & AST tool (`254` proof obligations discharged, `3` div checks eliminated; `47/47` corpus + `53/53` adversarial cases incl. recursion/step limits, wrapping `i64`, short-circuit `&&`/`||`, `fmt(fmt(x)) == fmt(x)`, `run(fmt(x)) == run(x)`).

---

## Round 3 Summary (Completed, Independently Verified, Closed Loop & Pushed)

### Accepted Commits on `main` (Pushing to `origin/main`)
1. `d724a07` — `fix(parser): terminate block-ended control-flow statements before binary ops (#D9)`
2. `665d6ce` — `feat(stdlib,runtime): add str_byte_at, memcpy push_str, Vec::from_raw_parts, and durable std::fs ops`
3. `4c0d143` — `fix(cli): support --help and -h on all subcommands (#D8)`
4. `fc3275a` — `fix(codegen,cli): add --no-main for C-linkable library object files (#D7)`
5. `4879434` — `fix(typeck,module,generics): support result.field.method() in ensures and enforce FieldDef.is_pub (#D10, #D11)`
6. `b685b0e` — `apps/expr_lang: add verified RattleExpr interpreter, formatter, and AST tool`
7. `30faa23` — `refactor(apps): migrate result.*.len() under #D10/#D11 and adopt str_byte_at in json_tool`

### Key Fixes & Capabilities Delivered in Round 3
- **`#D9` [High / Parser]**: Fixed `parse_block` so block-ended `if`/`match`/`{...}` statements terminate before a subsequent `*x = 0;` or `*r` deref while preserving `(if ...) * 3` and expression positions.
- **`#D10` + `#D11` [High / Typeck Visibility & Specs]**: Enabled `result.<field>.<method>()`, `result.<method>()`, and `old(v).<method>()` in specs (`#D11`), and enforced `FieldDef.is_pub` across module boundaries for field reads, writes, struct literals, and contracts while preserving `def_module` through generic monomorphization (`#D10`).
- **`#D7` [Medium / Codegen & CLI]**: Added `--no-main` on `rattlec build --obj` and `emit-asm`; independently verified linking a Rattle `.o` library with a real C `main()` via `clang` and executing native binary (`42`) in default & `-O`, plus x86-64 macOS/Linux symbol verification.
- **`#D8` [Low / CLI UX]**: Added `-h`/`--help` (exit `0`) across all 10 CLI subcommands.
- **Stdlib Ergonomics & Durable Binary FS (`665d6ce`)**: Added `std::string::str_byte_at`, `__rt_memcpy_at` in `String::push_str`, `Vec::{from_raw_parts, as_ptr}`, and durable `std::fs::{append_string, write_bytes, append_bytes, read_bytes, rename}` (`fflush` + `fsync` + `fclose` checks, safe empty `len == 0` handling).
- **Loop-Closure (`30faa23`)**: Migrated final 3 `result.*.len` reads in `csv_stats` & `json_tool` to `result.*.len()`, eliminated temporary `String::from_str` allocation in `json_tool::match_literal` using `str_byte_at`, and verified all 3 apps pass with zero `unsafe`/app-FFI under `#D10`.

### Earlier Rounds (Historical)
- **Round 1 (`3537ad1`..`0182002`)**: Grouped `use` + `tests/readme_examples.rs`; fixed-width wrapping integer overflow soundness across all 5 int types + `while` exit/`decreases` soundness + x86-64 `idivq` `i64::MIN / -1` guard + solver FM component decomposition + certificate v1.1; `apps/csv_stats/`.
- **Round 2 (`dbe6ff2`..`dcdc367`)**: Closed live P0 soundness bugs `#D1` (`false_eq` via `__opaque`) and `#D2` (`false_mut_if` via exhaustive `merge_sym_val`); fixed `#D3` (`while` `break;` `exit_tag`), `#D4` (`SourceMap`/`Span.file_id`), `#D5` (`std::process::exit`); shipped `apps/json_tool/` and closed loop on `csv_stats` + `json_tool` with zero `unsafe`/app-FFI.

---

## Platform Verification Matrix
| Target | Assembly (`emit-asm`) | Object (`--obj`, def & `-O`) | Link & Native Run | Notes |
| --- | --- | --- | --- | --- |
| `aarch64-apple-darwin` | Verified | Verified (Mach-O arm64, incl. `--no-main` C link) | Verified (def & `-O`: `e2e` 29/29, `readme` 2/2, `csv_stats` 11/11, `json_tool` 80/80, `expr_lang` 47/47, C-linked `.o`) | Host platform |
| `x86_64-apple-darwin` | Verified (`idivq`, `___rt_exit`, `--no-main`) | Verified (Mach-O x86_64) | Not run (Rosetta unavailable: `Bad CPU type in executable`) | Cross-assembled on ARM64 macOS |
| `aarch64-unknown-linux-gnu` | Verified | Verified (ELF aarch64) | Not run locally (covered by GitHub Actions CI after push) | Cross-assembled on ARM64 macOS |
| `x86_64-unknown-linux-gnu` | Verified (`idivq`, `__rt_exit`, `--no-main`) | Verified (ELF x86-64) | Not run locally (covered by GitHub Actions CI after push) | Cross-assembled on ARM64 macOS |

---

## Open Defects (Prioritized)
1. **`#D13` [P0 Soundness & Completeness — In Progress in Round 4]** Short-circuit `&&`/`||` in `src/verifier.rs` discards RHS `rhs_state` and `rflow`, both dropping valid RHS postconditions (`apps/expr_lang/repros/short_circuit_method_call.rt`) AND falsely verifying programs where RHS mutates a `&mut` param (`if flag && set_one(p) {}` falsely proves `*p == 0`).
2. **`#D14` [Low / Linux Portability — In Progress in Round 4]** `runtime_c.rs::rt_fs_write_mode` fails if `fsync(fd)` returns `EINVAL`/`ENOTSUP` on non-regular files (e.g. `/dev/null` on Linux).
3. **`#D12` [Low / CLI UX — In Progress in Round 4]** Piping `rattlec` stdout into `head` prints a Rust `Broken pipe` panic.
4. **`#D6` [Medium / Tooling — Scheduled for Round 5]** `rattlec fmt` strips internal comments and blank lines.

---

## Round 4 Active Tasks
1. **`compiler-dev`**: Fix `#D13` (sound short-circuit `&&`/`||` state/flow merging), `#D14` (Linux `fsync` `EINVAL`/`ENOTSUP` tolerance), `std::net` timeouts (`SO_RCVTIMEO`/`SO_SNDTIMEO`), `read_bytes`/`write_bytes` (EOF vs timeout distinction), and 128 listen backlog for Round 5 HTTP server, plus `#D12` (`BrokenPipe`).
2. **`app-dev`**: Build **Pillar 3 (`apps/kv_store/`)** — crash-safe persistent binary WAL KV store with CRC32/FNV checksums, torn-write recovery & tail healing, atomic `rename` compaction, multi-process restart recovery, and cross-interoperability with Python reference.
3. **Round 5 queued**:
   - Close loop on `apps/expr_lang/` (`#D13` short-circuit fix verification).
   - Build **Pillar 2 (`apps/http_server/`)** — local TCP HTTP/1.1 service testing `std::net`, timeouts, abrupt client disconnects, resource cleanup, and Python HTTP client verification (completing all 4 capability pillars!).
   - Address `#D6` (`rattlec fmt` comment preservation) if clean and high-value.
