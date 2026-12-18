# Rattle-ARM Continuous Development Status

- **Current Branch / HEAD**: `main` (base `d154f14` + Rounds 1–7 verified commits through `2acc2cb`, plus this status commit)
- **Remote Push Status**: Synchronized to `origin/main` after every Coordinator-audited & independently verified round (Rounds 1–2 `dcdc367`, Round 3 `84ae587`, Round 4 `e538719`, Round 5 `eebc888` [CI Run `50377294616` 3-OS PASS], Rounds 6–7 `806484e` [CI Run `50384640037` 3-OS ALL-7-APPS PASS]; workers remain strictly local-only in isolated worktrees)
- **Host Environment**: macOS ARM64 (`arm64-apple-darwin25.6.0`), `Apple clang 21.0.0`, `rustc 1.99.1`, `cargo 1.99.1`, `rustfmt 1.10.0`, `clippy 0.1.99`; Rosetta (`arch -x86_64`) confirmed unavailable locally — Linux x86-64 & Linux ARM64 native execution verified via GitHub Actions 3-OS CI (`ubuntu-latest`, `ubuntu-24.04-arm`, `macos-15`)
- **Swarm Configuration**: Coordinator `Gemini 4 Neon (XHigh)`; Execution workers (`auditor`, `lang-dev`, `soundness-dev`, `apps-dev`) `Gemini Helium (XHigh)`; Stall monitor `Gemini 4 Neon (XHigh)`. (`codex` CLI `0.178.0` unauthenticated — manual line-by-line coordinator diff audit + independent red-team verification applied every round.)

---

## Maturity Evidence Snapshot (After Rounds 6–7 — Production-Grade Verified Toolchain)

- **Cargo Suite (`2acc2cb`)**:
  - `cargo fmt --all -- --check`: PASS (`EXIT=0`)
  - `cargo clippy --all-targets -- -D warnings`: PASS (`EXIT=0`, 0 warnings)
  - `cargo test`: PASS (**43/43**: `tests/e2e.rs` 39/39, `tests/readme_examples.rs` 2/2, `tests/lsp_e2e.rs` 1/1, `tests/cli_e2e.rs` 1/1)
  - `cargo test --release`: PASS (**43/43**)
  - `cargo build --release`: PASS (`EXIT=0`; only pre-existing local macOS `rust-objcopy` `libLLVM.dylib` strip warning)
- **7 Verified Production-Style Rattle Applications** (**8,038 lines across 25 `.rt` modules, 210 functions, 139 contract clauses**; **1,532 total proof obligations**, **39 div-by-zero checks eliminated**, **849/849 differential test checks**, **`user_unsafe_blocks_count = 0`, `trusted_assumptions_count = 0`, `app_ffi = []`, `unsafe=0 assume=0 extern=0` self-audited by `apps/rattle_lint/`**):

| App | Capability Pillar | Proof Obligations | Div Checks Elim. | Suite & Independent Verification |
| --- | --- | ---: | ---: | --- |
| `apps/csv_stats/` | Pillar 1: Unicode, CSV, byte literals | 147 | 2 | `11/11` corpus + `18/18` adversarial + 10k-row stress (`5.1 ms` `-O` vs `48.7 ms` Python); `rattlec fmt --check` clean |
| `apps/json_tool/` | Pillar 1: Strict RFC-8259 JSON, `\uXXXX` surrogates, large files | 200 | 3 | `80/80` corpus + `130/130` adversarial + 25k-value / 462 KiB stress (`13.9 ms` `-O` vs `123.6 ms` Python) |
| `apps/http_server/` | Pillar 2: TCP HTTP/1.1, timeouts, disconnects, resource release | 180 | 12 | `29/29` differential (Python ref vs def vs `-O`) + 1-byte fragmentation, 3x Slowloris timeout, 5x abrupt EOF/`SO_LINGER` RST (`SIGPIPE`-free), 65536/65537 boundary, 100-req burst, clean shutdown |
| `apps/kv_store/` | Pillar 3: Generic containers, binary WAL, CRC32, crash recovery, compaction | 183 | 12 | `182/182` corpus + 51/51 byte truncations + 7-region bit-flips + tail healing + atomic `rename` compaction + 1,700-record scale (`4.7 ms` `-O` vs `23.9 ms` Python) + byte-exact WAL interop with Python `zlib.crc32` |
| `apps/expr_lang/` | Pillar 4: Recursion, enums, 7 modules, `line:col` diagnostics, formatter idempotency | 289 | 5 | `47/47` corpus + `53/53` adversarial (`fmt(fmt(x)) == fmt(x)`, `run(fmt(x)) == run(x)`, recursion/step limits) |
| `apps/text_diff/` | Pillar 1 & 4: Myers $O((N+M)D)$ unified diff, patch round-trip | 312 | 3 | `472/472` corpus + `68/68` adversarial + strict `apply_patch(a, diff) == b` byte-exact round-trip + 1k-line diff (`3.84 ms` `-O` vs `31.11 ms` Python) + `D=2048` cap; `rattlec fmt --check` clean |
| `apps/rattle_lint/` | Pillar 4 (Self-Hosting): Rattle-aware lexer, metrics, safety & style auditor | 221 | 2 | `28/28` adversarial + self-hosting audit of all 25 `.rt` files across all 7 apps (`unsafe=0 assume=0 extern=0`); `rattlec fmt --check` clean |

---

## Rounds 6–7 Summary (Deep Soundness Audit, Language/Stdlib/LSP/CI Maturity & Self-Hosting)

### Accepted Commits on `main`
- **Language, Stdlib & 3-OS CI (`d9f0af5`..`eb088d6`, `3aeb124`)**:
  1. `d9f0af5` — `feat(lang): add u8 byte literals with canonical fmt` (`b'a'`, escapes, `b'\xNN'`, `fmt.rs` `b'"'` comment-scanner fix)
  2. `d5cd824` — `feat(stdlib): complete string, math, env::var, and add std::time` (`str_eq`, `starts_with`, `ends_with`, `find_byte`, `push_usize`, `parse_i64`, `parse_usize`; `#[total]` `checked_add/sub/mul_i64`, `saturating_add/sub_i64`, `checked_add/sub_usize`; `env::var`; 13th module `std::time::{monotonic_ms, sleep_ms}`)
  3. `dededb1` & `3271de3` & `3aeb124` — 3-OS GitHub Actions CI upgraded to run `cargo test --release`, `cargo build --release`, and ALL **7** `apps/*/run_tests.sh` suites natively on `ubuntu-latest`, `ubuntu-24.04-arm`, and `macos-15`
  4. `0cc80a6` & `eb088d6` — Documentation & formatting updates
- **IDE / LSP & CLI Tooling (`ac7d3d6`, `3271de3`, `ebe773d`)**:
  5. `ac7d3d6` / `ebe773d` — `feat(lsp): add go-to-definition and completion providers` (same-file + cross-module `textDocument/definition`, `textDocument/completion` for `std::`, `std::<mod>::`, `.` fields/methods with `last_good_ast` fallback, full JSON-RPC `tests/lsp_e2e.rs`)
  6. `3271de3` — `rattlec test --filter <pattern>` + `tests/cli_e2e.rs`
- **Deep Soundness & Memory-Safety Hardening (`412b9f7`..`ca16417`, `2acc2cb`, 79/79 red-team probes PASS)**:
  7. `412b9f7`, `8937a8a`, `ca16417` — Fixed `S1` & `S2` (verified bounds-check-removed OOB `SIGSEGV` via `&mut arr[i]`/`&mut s.a`/`&mut *p` detached refs, nested `&mut` inside structs/enums/arrays/loops, `&WrapMut`/`WrapMut` call arguments, and direct `[&mut idx]`/`[&mut idx; 1]` array elements)
  8. `d72ab0e` & `2acc2cb` — Fixed `S3` (`&mut *p` reborrow aliasing), `M1` (dangling stack returns through structs/enums/arrays/local `str`), `M3` (aggregate-wrapped borrows in `active_borrows`), and `M2(a)` (`String::as_str()` heap UAF) with lexical NLL last-use release
  9. `0139f59` — Fixed `S4` (`#[total]` Tarjan SCC mutual-recursion termination & `#[total]` callee closure)
  10. `4914dd3` — Fixed `S5` (certificate `schema_version: "1.1"` surfaces `user_unsafe_blocks_count`, per-function `unsafe_blocks`, and unchecked user `extern "C"` `ensures` contracts in `trusted_assumptions`, flipping `status` to `"proved_with_assumptions"`)
- **Apps & Self-Hosting (`e850d93`, `342b648`, `15d5527`)**:
  11. `e850d93` — `apps/text_diff/` verified Myers unified diff CLI with byte-exact patch round-trip tests
  12. `342b648` — Cross-OS portable `apps/*/run_tests.sh` cleanup, SIGPIPE-safe `json_tool` runner, and `b'...'` / `parse_usize` adoption in `csv_stats` & `text_diff`
  13. `15d5527` — Self-hosting `apps/rattle_lint/` auditing all 25 `.rt` files across all 7 apps (`unsafe=0 assume=0 extern=0`)

---

## Platform Verification Matrix
| Target | Assembly (`emit-asm`) | Object (`--obj`, def & `-O`) | Link & Native Run | Notes |
| --- | --- | --- | --- | --- |
| `aarch64-apple-darwin` | Verified | Verified (Mach-O arm64, incl. `--no-main` C link) | Verified locally (`2acc2cb`: 43/43 Cargo + all 7 apps 849/849) & GitHub Actions `macos-15` (Run `50384640037` PASS in 2m27s, all 7 apps) | Host + CI runner |
| `x86_64-unknown-linux-gnu` | Verified (`idivq`, `__rt_exit`, `--no-main`, `std::time`) | Verified (ELF x86-64) | Verified natively via GitHub Actions `ubuntu-latest` (Run `50384640037` PASS in 2m08s: 43/43 Cargo debug+release + all 7 apps 849/849) | Native Linux x86-64 CI |
| `aarch64-unknown-linux-gnu` | Verified | Verified (ELF aarch64) | Verified natively via GitHub Actions `ubuntu-24.04-arm` (Run `50384640037` PASS in 1m47s: 43/43 Cargo debug+release + all 7 apps 849/849) | Native Linux ARM64 CI |
| `x86_64-apple-darwin` | Verified (`idivq`, `___rt_exit`, `--no-main`) | Verified (Mach-O x86_64) | Not run (host has no Rosetta: `Bad CPU type in executable`; GitHub Actions macOS runner is ARM64) | Cross-assembled on ARM64 macOS |

---

## Known Remaining Architecture Backlog (Honest Transparency for v0.5+)
1. **`M2(b)` [Affine Move Semantics / RAII `Drop`]**: Passing owning heap handles (`String`/`Vec`/`HashMapI64`/`StrMap`) by value currently performs a shallow bitwise copy without move invalidation, so manually calling `.free()` on both original and copy causes double-free / UAF (`r4_string_by_value_double_free.rt`). Closing this cleanly requires a dedicated affine move/Copy ownership model (and `Vec::at` returning `&T` / borrowing views).
2. **Verifier Ergonomics (`apps/text_diff/repros/`)**: Two minor completeness conveniences logged during `text_diff` development: repeated wrapping `base + li` emitting separate `narrow#*` temps (`repro_vec_at_repeated_add.rt`) and `invariant { ni == (n as i64) }` uninterpreted `cast_i64` (`repro_invariant_cast_i64.rt`).
3. **LSP `ensures` Span Precision (`T1`)**: Tightening unproved `ensures` diagnostic spans to the `ensures` clause rather than through the function closing `}`.
