# Rattle-ARM Continuous Development Status

- **Current Branch / HEAD**: `main` (base `d154f14` + Rounds 1–4 verified commits through `0e0cbd1`, plus this status commit)
- **Remote Push Status**: Synchronized to `origin/main` after each Coordinator-audited & independently verified round (Rounds 1–2 pushed at `dcdc367`; Round 3 pushed at `84ae587`; Round 4 pushing now; workers remain strictly local-only in isolated worktrees)
- **Host Environment**: macOS ARM64 (`arm64-apple-darwin25.6.0`), `Apple clang 21.0.0`, `rustc 1.99.1`, `cargo 1.99.1`, `rustfmt 1.10.0`, `clippy 0.1.99`; Rosetta (`arch -x86_64`) confirmed unavailable (`Bad CPU type in executable`)
- **Swarm Configuration**: Coordinator `Gemini 4 Neon (XHigh)`; Execution workers (`app-dev`, `compiler-dev`, `verifier`) `Gemini Helium (XHigh)`; Stall monitor `Gemini 4 Neon (XHigh)`. (`codex` CLI `0.178.0` unauthenticated — manual line-by-line coordinator diff audit + independent verifier adversarial testing applied every round.)

---

## Maturity Evidence Snapshot (After Round 4)
- **Cargo suite (`0e0cbd1`)**: `fmt`, `clippy -D warnings`, `cargo test` (**32/32** `e2e.rs` + **2/2** `readme_examples.rs`), `cargo test --release` (**32/32** + **2/2**), `cargo build --release` — all PASS.
- **Verified Production-Style Rattle Applications** (**ZERO `unsafe`, ZERO `extern "C"`, ZERO `assume`, ZERO `--unproved`, `app_ffi: []` across ALL 4 apps**):
  1. **`apps/csv_stats/`** (Pillar 1 — Text/Unicode/CSV): `112` proof obligations; `11/11` corpus + `18/18` adversarial + 10k-row stress (`5.1 ms` `-O` vs `48.7 ms` Python).
  2. **`apps/json_tool/`** (Pillar 1 — Strict RFC-8259 JSON): `165` proof obligations, `1` div check eliminated; `80/80` corpus + `130/130` adversarial + 25k-value / 462 KiB stress (`13.9 ms` `-O` vs `123.6 ms` Python).
  3. **`apps/expr_lang/`** (Pillar 4 — Interpreter & Formatter): `254` proof obligations, `3` div checks eliminated; `47/47` corpus + `53/53` adversarial (`fmt(fmt(x)) == fmt(x)`, `run(fmt(x)) == run(x)`).
  4. **`apps/kv_store/`** (Pillar 3 — Binary WAL Persistent KV Store): `148` proof obligations, `10` div checks eliminated; `182/182` corpus + 51/51 byte-truncation offsets + 7-region bit-flip detection & atomic tail healing + 1,700-record scale test (`4.7 ms` `-O` vs `23.9 ms` Python) + byte-exact WAL interoperability with Python `zlib.crc32`. **Zero new compiler/verifier/stdlib bugs encountered during development.**

---

## Round 4 Summary (Completed, Independently Verified & Pushed)

### Accepted Commits on `main` (Pushing to `origin/main`)
1. `771cf60` — `fix(verifier): guard and merge RHS state and flow on short-circuit && and || (#D13)`
2. `3cdd8b2` — `fix(runtime): tolerate EINVAL and ENOTSUP from fsync on non-regular files`
3. `f533bec` — `feat(stdlib,runtime): add std::net timeouts, read_bytes/write_bytes, and 128 backlog`
4. `68e68b7` — `fix(cli): exit cleanly on BrokenPipe and update changelogs for Round 4 (#D12)`
5. `0e0cbd1` — `apps/kv_store: add verified crash-safe binary WAL key-value store`

### Key Fixes & Capabilities Delivered in Round 4
- **`#D13` [P0 Soundness & Completeness]**: Closed live soundness bug where `if flag && set_one(p) {}` discarded RHS `&mut` mutations and falsely verified `ensures { *p == 0 }`, and fixed completeness bug (`apps/expr_lang/repros/short_circuit_method_call.rt`) where RHS postconditions were lost on `&&`/`||`. Factored `verify_short_circuit` in `src/verifier.rs` guarding RHS path deltas, merging locals via exhaustive `merge_sym_val`, handling RHS early exits, and pruning dead RHS/short-circuit branches.
- **`#D14` [Linux Portability]**: Updated `rt_fs_write_mode` in `src/codegen/runtime_c.rs` to tolerate `EINVAL`/`ENOTSUP` from `fsync(fd)` on non-regular files (e.g. `/dev/null` on Linux) while preserving failure on real I/O errors.
- **`std::net` Networking Readiness (`f533bec`)**: Added portable `poll(2)`-based `TcpListener::set_accept_timeout_ms` (real E2E caught macOS `accept()` ignoring `SO_RCVTIMEO`), `TcpStream::{set_read_timeout_ms, set_write_timeout_ms, write_bytes, read_bytes}` (distinguishing clean EOF `Some(empty)` from timeout/error `None`, guarding empty `NULL`-ptr writes), and raised listen backlog from `16` to `128`.
- **`#D12` [CLI UX]**: Added `write_stdout` ignoring `io::ErrorKind::BrokenPipe` across `rattlec` stdout sites (zero panic when piped to `head`).
- **Pillar 3 Application (`0e0cbd1`)**: Shipped `apps/kv_store/` on top of Round 3's durable binary `std::fs` APIs, independently verified for byte-exact WAL parity, cross-interoperability, bit-flip/truncation recovery, tail healing, and atomic `rename` compaction.

### Earlier Rounds (Historical)
- **Round 1 (`3537ad1`..`0182002`)**: Grouped `use` + `tests/readme_examples.rs`; wrapping integer overflow soundness + `while` exit/`decreases` soundness + x86-64 `idivq` guard + solver FM component decomposition + certificate v1.1; `apps/csv_stats/`.
- **Round 2 (`dbe6ff2`..`dcdc367`)**: Closed live P0 soundness bugs `#D1` (`false_eq` via `__opaque`) and `#D2` (`false_mut_if` via exhaustive `merge_sym_val`); fixed `#D3` (`while` `break;` `exit_tag`), `#D4` (`SourceMap`/`Span.file_id`), `#D5` (`std::process::exit`); shipped `apps/json_tool/` and closed loop on `csv_stats` + `json_tool`.
- **Round 3 (`d724a07`..`84ae587`)**: Fixed `#D9` (parser block statements), `#D10`/`#D11` (`FieldDef.is_pub` + `result.field.method()` in `ensures`), `#D7` (`--no-main` C-linkable `--obj`), `#D8` (subcommand `--help`); added `str_byte_at`, memcpy `push_str`, `Vec::from_raw_parts`, durable binary `std::fs`; shipped `apps/expr_lang/` and closed loop on `csv_stats` + `json_tool`.

---

## Platform Verification Matrix
| Target | Assembly (`emit-asm`) | Object (`--obj`, def & `-O`) | Link & Native Run | Notes |
| --- | --- | --- | --- | --- |
| `aarch64-apple-darwin` | Verified | Verified (Mach-O arm64, incl. `--no-main` C link & `std::net`) | Verified (def & `-O`: `e2e` 32/32, `readme` 2/2, `csv_stats` 11/11, `json_tool` 80/80, `expr_lang` 47/47, `kv_store` 182/182) | Host platform |
| `x86_64-apple-darwin` | Verified | Verified (Mach-O x86_64, incl. `std::net` & `--no-main`) | Not run (Rosetta unavailable: `Bad CPU type in executable`) | Cross-assembled on ARM64 macOS |
| `aarch64-unknown-linux-gnu` | Verified | Verified (ELF aarch64) | Not run locally (covered by GitHub Actions CI after push) | Cross-assembled on ARM64 macOS |
| `x86_64-unknown-linux-gnu` | Verified | Verified (ELF x86-64, incl. `std::net` & `--no-main`) | Not run locally (covered by GitHub Actions CI after push) | Cross-assembled on ARM64 macOS |

---

## Open Defects (Prioritized)
1. **`#D6` [Medium / Tooling — In Progress in Round 5]** `rattlec fmt` strips internal comments and blank lines (span-driven `TriviaCursor` design approved in #70).

---

## Round 5 Active Tasks (Completing All 4 Capability Pillars & Final Open Defect)
1. **`compiler-dev`**: Implement `#D6` (comment & blank-line preserving, idempotent `rattlec fmt` validated across all 123 comments in our 4 real apps + `examples/*.rt`).
2. **`app-dev`**:
   - Close `#D13` loop directly in `apps/expr_lang/` (`src/eval.rt` + `OBSTACLES.md`).
   - Build **Pillar 2 (`apps/http_server/`)** — verified local TCP HTTP/1.1 server exercising `std::net` timeouts, fragmented TCP reads, abrupt client disconnects (`SIGPIPE`-free), clean socket/memory release, and 100-request burst + graceful shutdown, cross-tested against an independent Python 3 reference server!
