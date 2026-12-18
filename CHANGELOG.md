# Changelog

All notable changes to **Rattle-ARM (`rattlec`)** are documented in this file.

## [Unreleased]

### Added
- **LSP Go-to-Definition & Completion (`src/lsp.rs`, `src/stdlib.rs`, `tests/lsp_e2e.rs`)**:
  - Added `definitionProvider: true` (`textDocument/definition`) resolving functions, structs, enums, variants, constants, `impl` methods, modules, and `use` imports (same-file and external `.rt` modules).
  - Added `completionProvider` (`textDocument/completion`, trigger characters `[".", ":"]`) for keywords, primitives, builtins, in-scope items, all 13 `std::*` modules and parsed `pub` exports, enum variants / associated functions, and receiver-typed `.` fields & methods with `last_good_ast` fallback during mid-edit parse errors.
- **`rattlec test --filter <pattern>` & 7-App CI (`src/main.rs`, `src/lib.rs`, `src/mir.rs`, `.github/workflows/ci.yml`, `tests/cli_e2e.rs`)**:
  - Added substring `--filter <pattern>` to `rattlec test` (with backward-compatible `compile_test_runner_filtered` / `build_test_executable_filtered` APIs and clean exit `0` message when 0 tests match).
  - Wired all 7 verified applications (`csv_stats`, `expr_lang`, `http_server`, `json_tool`, `kv_store`, `rattle_lint`, `text_diff`) into `.github/workflows/ci.yml` across `ubuntu-latest`, `ubuntu-24.04-arm`, and `macos-15`.
- **Byte Literals (`u8`) (`src/lexer.rs`, `src/ast.rs`, `src/parser.rs`, `src/module.rs`, `src/generics.rs`, `src/typeck.rs`, `src/fmt.rs`)**:
  - Added strictly typed `u8` byte literals (`b'a'`, `\n`, `\r`, `\t`, `\0`, `\\`, `\'`, `"`, `\"`, and `\xNN` hex escapes) supporting `const`, runtime expressions, `match` patterns, `for`-range inference, and contracts, with canonical `rattlec fmt` formatting and comment-scanner support (`b'"'` followed by comments).
  - Lowered directly to existing `MirExprKind::UsizeLit` / `MirPattern::UsizeLit` (no MIR, verifier, optimizer, or backend changes); rejects empty, multi-character, non-ASCII, unescaped control, bad escape, malformed `\x`, and unterminated literals.
- **Standard Library Completions & `std::time` (`src/stdlib.rs`, `src/codegen/runtime_c.rs`, `src/module.rs`)**:
  - `std::string`: added `str_eq`, `String::{starts_with, ends_with, find_byte, push_usize}` (via `__rt_usize_format`), `parse_i64` (optional leading `+`/`-`, overflow-checked against `i64::MIN`/`i64::MAX`), and strict digits-only `parse_usize` (overflow-checked against `u64::MAX`), preserving existing `String::eq_str`.
  - `std::math`: added `#[total]` verified `checked_add_i64`, `checked_sub_i64`, `checked_mul_i64` (all sign quadrants including `i64::MIN * -1`), `saturating_add_i64`, `saturating_sub_i64`, `checked_add_usize`, and `checked_sub_usize` with zero `assume`.
  - `std::env`: added `var(name: str) -> Option<String>` alias delegating to existing `get_var`.
  - `std::time` (13th module): added `monotonic_ms() -> i64` (`clock_gettime(CLOCK_MONOTONIC, ...)`) and `sleep_ms(ms: i64)` (`nanosleep` with `EINTR` retry; safe no-op for `ms <= 0`).
- **CI Cross-Platform Release & App Test Matrix (`.github/workflows/ci.yml`)**:
  - Added `cargo test --release -- --nocapture`, `cargo build --release`, and native execution of all five verified `apps/*/run_tests.sh` suites across `ubuntu-latest`, `ubuntu-24.04-arm`, and `macos-15`.

### Fixed
- **Deep Soundness, Borrow-Checker, `#[total]`, and Certificate Hardening (`src/verifier.rs`, `src/typeck.rs`, `src/cert.rs`)**:
  - Tracked mutable sub-place references (`SymVal::RefSubPlace`) and transitive nested `&mut` references across loops, `match`, arrays (`ArrayLit`/`ArrayRepeat`), `&WrapMut` / `WrapMut` calls, and `RefParam` aggregates, eliminating verified bounds-check-removed OOB `SIGSEGV` bugs (`S1`, `S2`).
  - Fixed `&mut *p` reborrow aliasing (`S3`), recursively rejected dangling returns through structs, enums, arrays, and local-derived `str` (`M1`), enforced `active_borrows` for aggregate-wrapped borrows (`M3`) and `String::as_str()` heap UAF (`M2(a)`) with lexical NLL last-use release.
  - Enforced Tarjan call-graph SCC termination and `#[total]` callee closure in `typeck.rs` & `verifier.rs`, rejecting mutual recursion without strictly decreasing `decreases` measures and `#[total]` calling non-`#[total]` functions while supporting verified decreasing mutual recursion (`S4`).
  - Surfaced non-`std::*` `unsafe_blocks` (`summary.user_unsafe_blocks_count`, per-function `unsafe_blocks`) and unchecked user `extern "C"` `ensures` contracts in `trusted_assumptions`, setting `status: "proved_with_assumptions"` so bare `unsafe` and FFI assumptions are never hidden as `"proved"` (`S5`).
- **Comment & Blank-Line Preservation in `rattlec fmt` (`src/fmt.rs`)**:
  - Replaced leading-only comment stripping with a span-driven `TriviaCursor` preserving file-header, leading, trailing, contract/pre-body, pre-`else`, `match`-arm, nested `/* ... */` block, empty-block, and EOF comments plus intentional blank lines (collapsing 2+ blank lines to 1) idempotently (`#D6`).
- **Short-Circuit `&&` / `||` RHS State & Flow Soundness (`src/verifier.rs`)**:
  - Factored `verify_short_circuit` so `lhs && rhs` and `lhs || rhs` preserve and guard RHS path facts (fixing `if a < v.len() && b < v.len() { v.at(b) }`), merge RHS local/reference mutations via exhaustive `merge_sym_val` (closing a soundness gap where `if flag && set_one(p) {}` falsely proved `ensures { *p == 0 }`), skip dead RHS branches, adopt `rhs_state` directly when short-circuiting is unreachable, and respect RHS `return`/`break`/`continue` (`#D13`).
- **Linux `fsync` Portability (`src/codegen/runtime_c.rs`)**:
  - Tolerated `EINVAL` and `ENOTSUP` from `fsync(fd)` in `rt_fs_write_mode` so writes to `/dev/null` and pipes succeed while real I/O failures still fail.
- **Clean `BrokenPipe` Exit in CLI (`src/main.rs`)**:
  - Added `write_stdout` ignoring `io::ErrorKind::BrokenPipe` across `check`, `build`, `emit-mir`, `emit-asm`, and help output (`#D12`).
- **Block-Ended Statement Boundaries (`src/parser.rs`)**:
  - Stopped `parse_block` from continuing into binary operators after unparenthesized `if`/`match`/block statements ending in `}`, fixing `if flag { break; } *x = 0;` and `if flag { r = &b; } *r` while keeping `(if c { ... }) * 3` and expression positions intact (`#D9`).
- **Method Calls on `result` Fields & Struct Field Visibility (`src/typeck.rs`, `src/ast.rs`, `src/module.rs`, `src/generics.rs`, `src/mir.rs`)**:
  - Allowed read-only method calls on `result` and `result.<field>` inside `ensures` without requiring an addressable place (`check_method_call`).
  - Tracked `def_module` through module flattening and generic monomorphization and enforced `FieldDef.is_pub` on cross-module field reads, writes, and struct literals (`#D10`).
- **CLI Help & C-Linkable Object Output (`src/main.rs`, `src/lib.rs`)**:
  - Added `--help`/`-h` (exit `0`) across all 10 CLI subcommands (`#D8`).
  - Added `--no-main` on `rattlec build --obj` and `emit-asm` (`compile_source_no_main`, `build_object_no_main`) to omit C `main` and `__rt_init_args` when linking Rattle `rt_fn_<name>` exports into an external C driver (`#D7`).
- **Pure Calls & Soundness in Specifications (`src/typeck.rs`, `src/verifier.rs`)**:
  - Replaced `Term::Uninterp(name, args.as_int())` in `eval_spec_val` (which collapsed non-integer args to `__opaque` and falsely verified `ensures { a.len() == b.len() }` while breaking `requires { n <= s.len() }`) with bounded pure single-expression inlining (`MAX_SPEC_CALL_DEPTH = 8`) requiring no `requires`, no `&mut` params, non-unit return, empty `stmts`, and no wrapping arithmetic.
  - Rejected `&mut` and unit-returning calls in contracts during type checking, handled `MirExprKind::AddrOf` inside specs while dereferencing caller `RefLocal`s before entering callee scope, and eliminated silent placeholder aliasing (`__deref`/`__field`/`__arr`/`__len`).
- **Exhaustive `merge_sym_val` & Reference Merging (`src/verifier.rs`)**:
  - Removed the `_ => then_v.clone()` catch-all in `merge_sym_val` (which dropped `else` for `RefParam`/`RefLocal`, falsely verifying `if flag { *p = 0; } ensures { *p == 0 }` and losing `b.len == n` after one-sided `if`). Now merges matching `RefParam` targets recursively, preserves matching `RefLocal` ids, and havocs/rejects mismatched shapes cleanly across `If`/`Match`.
- **`while` Loop `break` Merging (`src/verifier.rs`)**:
  - Replaced unconditional havoc on differing locals after `break;` with a single `exit_tag` selector (`0..=k`, or `1..=k` when normal exit is unreachable; havoc fallback for `k > 8`), preserving post-call and invariant facts without unsoundly assuming invariants on `break` paths.
- **Cross-Module Diagnostic Spans (`src/span.rs`, `src/lexer.rs`, `src/parser.rs`, `src/module.rs`, `src/lib.rs`, `src/lsp.rs`, `src/generics.rs`)**:
  - Added `SourceMap`, `Span.file_id`, and boxed `Diagnostic.source`, resolving imported `.rt` files and `<std::*>` sources at `module`/`lib` boundaries so CLI errors and `--emit-cert` reports point to the defining module, line, and snippet (and LSP avoids mapping foreign spans onto the open document).
- **Integer Overflow Verification Soundness (`src/verifier.rs`, `src/solver.rs`, `src/typeck.rs`)**:
  - Formally defined deterministic fixed-width two's-complement wrapping arithmetic for all 5 integer types (`i64`, `i32`, `usize`, `u32`, `u8`) at runtime (with specification expressions evaluated in mathematical `Z`).
  - Extended verifier width bounds (`int_width_bounds`, `wrap_int_const`, `push_int_bounds`, `narrow_int_result`, and array-read `term_to_symval`) to cover `i64` and `usize`, closing false proofs such as `fn increment(x: i64) -> i64 ensures { result > x } { x + 1 }`, `x - 1`, `x * 2`, `-x`, `usize` wraparound, and `usize as i64` truncation.
  - Preserved exact mathematical `Z` semantics for implicit mixed-integer comparisons and negation in contracts while soundly handling explicit symbolic casts in `eval_spec_val`.
  - Replaced `i128::saturating_*` in `Term::{add,sub,neg,mul}` (and added checked `div`/`rem` folding) in `src/solver.rs`, and replaced `wrapping_neg()` with checked negation (plus missing `i32`/`u32`/`u8`/`f64`/`bool` binary const ops) in `eval_const_expr` (`src/typeck.rs`).
  - Evaluated `while` loop exit and termination-step conditions with runtime fixed-width wrapping semantics (`verify_expr` + post-condition snapshot) instead of `eval_spec_bool` over unbounded `Z`, closing false exit/decreases proofs across `i64`, `i32`, `u8`, and `usize` while saving/restoring `self.summary` to avoid double-counting.
- **Solver Scalability on Large Verified Functions (`src/solver.rs`)**:
  - Added a sound conjunctive-core fast path in `prove_goal` to avoid multiplying unrelated `Or`/`Implies` assumptions through DNF expansion.
  - Added variable-sharing connected-component decomposition (`split_ineq_components`) in `fourier_motzkin_unsat` so 48+ unrelated type-bounded variables (`0 <= v <= u64::MAX`) cannot exhaust `MAX_ELIM_STEPS`.
- **Cross-Backend Signed Division Parity (`src/codegen/x86_64.rs`, `src/opt.rs`)**:
  - Guarded x86-64 `idivq` against `i64::MIN / -1` and `i64::MIN % -1` (returning `i64::MIN` and `0` instead of trapping with `SIGFPE`), matching ARM64 `sdiv`/`msub` and `-O` constant folding.
- **Standard Library, Scaffold & Example Contracts (`src/stdlib.rs`, `src/project.rs`, `examples/`)**:
  - Added `requires { x > -9223372036854775808 }` to `std::math::abs_i64` and returned `OptionI64::None` on `(i64::MIN, -1)` in `std::math::checked_div_i64`.
  - Guarded `Vec::push`, `String::push_byte`, and `String::push_str` against `usize::MAX` wraparound with sound implication postconditions.
  - Fixed overflow-prone `bounded_add` in `rattlec new`, `safe_average` (`n > i64::MAX`) in `examples/verified_pkg/src/algo.rt`, and unsound postconditions in `examples/vec_at.rt` and `examples/fib_total.rt`.
- **Docs & Div-by-Zero Exit Code (`docs/LANGUAGE_GUIDE.md`, `docs/ARCHITECTURE.md`)**:
  - Corrected documented runtime integer div-by-zero panic exit code from `101` to `102` matching ARM64/x86-64 backends.

### Added
- **`std::net` Timeouts, Binary I/O & Backlog (`src/stdlib.rs`, `src/codegen/runtime_c.rs`)**:
  - Added `TcpListener::set_accept_timeout_ms` (POSIX `poll(2)` so macOS/BSD and Linux both time out reliably), `TcpStream::{set_read_timeout_ms, set_write_timeout_ms, write_bytes, read_bytes}` (`Some(empty Vec)` on clean EOF vs `None` on timeout/error), and raised `listen` backlog from `16` to `128`.
- **Durable Binary `std::fs` & String/Vec Helpers (`src/stdlib.rs`, `src/codegen/runtime_c.rs`)**:
  - Added `std::string::str_byte_at`, overflow-checked `__rt_memcpy_at` backing `String::push_str`, `Vec::from_raw_parts` (`requires { len <= cap }`), `Vec::as_ptr`, and durable `std::fs::{append_string, write_bytes, append_bytes, read_bytes, rename}` (`fflush` + `fsync` + `fclose`, safe 0-byte creates/reads).
- **`std::process::exit(code: i32)` (`src/stdlib.rs`, `src/codegen/runtime_c.rs`, `src/module.rs`)**:
  - Added the 12th standard library module `std::process` backed by `__rt_exit`, carrying `ensures { false }` so callers can exit safely with non-zero status codes without raw `extern "C"` / `unsafe` and rely on dead-path elimination after `exit(...)` during verification.
- **Grouped `use` Imports (`src/ast.rs`, `src/parser.rs`, `src/module.rs`, `src/fmt.rs`)**:
  - Implemented `use path::{A, B as C, *};` (including `use std::{option, math};`, trailing commas, empty/alias validation, and `rattlec fmt` preservation), fixing `README.md`, `README.zh-CN.md`, and `docs/LANGUAGE_GUIDE.md` examples.
  - Added `tests/readme_examples.rs` to extract, verify, and run all fenced Rattle code blocks in `README.md` and `README.zh-CN.md` (default and `-O`).
- **Verification Certificate v1.1 Status Auditing (`src/cert.rs`, `src/verifier.rs`, `src/main.rs`)**:
  - Added `verification_mode`, `arithmetic_semantics`, top-level and per-function `status` (`proved`, `proved_with_assumptions`, `runtime_checked`, `unprovable`), certificate emission for `--unproved` and failed verification (`error`), and per-function `div_checks_eliminated` in `VerificationReport::render()`.

## [0.3.0] - 2026-12-19

### Added
- **Generics & AST Monomorphization (`src/generics.rs`)**:
  - Parameterized `struct`, `enum`, `impl`, and `fn` definitions with turbofish syntax (`Type::<T>::method`, `fn::<T>(...)`).
  - Demand-driven fixed-point worklist monomorphization pass wired between module resolution and type checking (`module::resolve_program` -> `generics::monomorphize` -> `typeck::check_and_lower`), with deterministic symbol mangling (e.g., `Option__i64`, `Pair__i64__bool`) and recursion/instantiation bounds (`MAX_INSTANTIATIONS = 2048`, `MAX_TYPE_DEPTH = 32`).
  - Preserves built-in `HeapPtr<T>` and generic heap intrinsics for type checking and packed lowering.
- **Sized Integer Widths & Hardware IEEE-754 `f64`**:
  - Added `u8`, `i32`, and `u32` alongside `i64` and `usize` across lexer, parser, `const` evaluation, type checker, MIR (`NumKind`, `NarrowInt`, `Cast`), verifier width invariants, and ARM64/x86-64 backends.
  - Added hardware IEEE-754 `f64` type, decimal and scientific-notation float literals, arithmetic/comparison/negation/cast instructions (`ConstF64`, `BinaryF64`, `UnaryF64`, full-range `u64 <-> f64` conversions on x86-64, NaN-aware `ucomisd`/`fcmp`), plus `print_f64`, `println_f64`, and `assert_approx_f64(a, b, eps)` builtins.
  - Verifier enforces non-negative (`>= 0`) proof obligations for signed-to-unsigned casts (`i64`/`i32` -> `usize`/`u32`/`u8`) and skips integer division-by-zero checks on `f64`.
- **Heap Containers & Full POSIX Systems Standard Library (11 Modules in `src/stdlib.rs`)**:
  - Added `HeapPtr<T>` and `unsafe` intrinsics: `heap_alloc::<T>`, `heap_realloc::<T>`, `heap_free::<T>`, `heap_read::<T>`, `heap_write::<T>`, `heap_null::<T>`, `heap_is_null::<T>`, `str_ptr`, and `str_from_raw`, backed by packed `HeapElemKind` (`U8` 1B, `I32`/`U32` 4B, `Slots(n)` `n*8`B).
  - `std::option`: added generic `Option<T>` (`is_some`, `is_none`, `unwrap_or`) and `Result<T, E>` (`is_ok`, `is_err`, `unwrap_or`) while keeping `OptionI64` and `OptionUsize` intact.
  - `std::vec`: generic `Vec<T>` (`new`, `with_capacity`, `len`, `cap`, `is_empty`, `push`, `pop`, `at`, `set`, `clear`, `free`).
  - `std::string`: growable UTF-8 `String` (`new`, `with_capacity`, `from_raw_parts`, `from_str`, `len`, `is_empty`, `push_byte`, `push_str`, `push_i64`, `byte_at`, `as_str`, `eq_str`, `hash`, `clear`, `free`).
  - `std::map`: open-addressing `HashMapI64<V>` (bijective SplitMix64 hash handling `i64::MIN`) and `StrMap<V>` (owned `String` keys via FNV-1a), both with tombstone reuse and rehashing.
  - `std::env`: `args_count`, `arg_at`, `get_var` (distinguishes unset vs. empty values), wired to C `(argc, argv)` via `__rt_init_args` in `emit_c_main` on all 4 targets.
  - `std::io`: `eprint_str`, `eprintln_str`, `read_line`.
  - `std::fs`: `write_string`, `read_to_string`, `exists`, `remove_file`.
  - `std::net`: IPv4 TCP `TcpListener` (`bind`, `local_port`, `accept`, idempotent `close`) and `TcpStream` (`connect`, `write_str`, `read_string`, idempotent `close`).
- **`extern "C"` FFI Interoperability & Transparent Auditing**:
  - `extern "C" { ... }` blocks with C ABI parameter/return validation (`CArgKind`, `CRetKind`), `requires`/`ensures` contracts (`result`, `old(...)`), and mandatory `unsafe { ... }` call sites.
  - Symmetric AAPCS64 (`x0..x7` / `d0..d7`) and SysV AMD64 (`%rdi..%r9` / `%xmm0..%xmm7`, `%eax = used_xmm`) calling conventions with 16-byte stack alignment, stack overflow args, and proper return sign/zero extension (including `_Bool`).
  - Embedded minimal C99 POSIX runtime (`src/codegen/runtime_c.rs`, linked via `clang -std=c99` with `SO_NOSIGPIPE`/`MSG_NOSIGNAL` and exit code `104` on OOM).
  - Records deduplicated `ffi_calls` per function in `VerificationReport`, LSP hover diagnostics, and JSON verification certificates (`summary.ffi_calls_count` and per-function `ffi_calls` in `src/cert.rs`).
- **Scope-Aware Borrow & Dangling-Reference Checker (`src/typeck.rs`)**:
  - Rejects returning references or slices to local variables (through `return`, tail expressions, `let` aliases, `if`, `match`, or blocks) while allowing reborrowing/subslicing input parameters.
  - Tracks lexical `let r = &x;` / `let r = &mut x;` borrows per scope depth, prevents conflicting aliasing and mutations while borrowed, and releases borrows on scope exit or rebinding.
- **Examples & Toolchain**:
  - Added flagship showcase `examples/systems_demo.rt` demonstrating generics, `f64`, narrow integer widths, `Vec<T>`, `String`, `HashMapI64<V>`, `StrMap<V>`, `extern "C"`, `std::fs`, and loopback `std::net`.
  - Updated `src/opt.rs` to safely handle `ConstF64`, `Cast`, `NarrowInt`, `Heap*`, and side-effecting `ExternCall` instructions.
  - Updated `src/lsp.rs` with `Item::ExternBlock` hover/document symbols and `FFI calls (extern "C")` counts.

## [0.2.0] - 2026-12-19

### Added
- **Multi-File Module System & Embedded Verified Standard Library**:
  - `mod`, `use` (item, module, glob `*`, alias `as`), `pub` visibility checking, and cycle detection (`src/module.rs`).
  - Embedded verified `std::option`, `std::math`, `std::mem`, and `std::slice` modules (`src/stdlib.rs`).
- **Expanded Language Expressiveness**:
  - Tagged-union `enum` definitions with `impl` methods and **exhaustive `match`** expressions.
  - Compile-time `const` items usable in `[T; CONST]` array lengths, code, and contracts.
  - Auto-verified `for var in start..end` loops with automatic range invariants and `#[total]` termination proofs.
  - `break`, `continue`, and compound assignments (`+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`).
  - Bounded universal quantifiers **`forall(k in lo..hi => P)`** in contracts, invariants, and assertions, proved via Skolemization and trigger instantiation in `src/solver.rs` and `src/verifier.rs`.
- **CFG Optimizer (`-O` / `--opt` / `--release`)**:
  - Intra-block constant folding, algebraic simplification, copy propagation, dead pure temporary elimination, and unreachable basic-block compaction (`src/opt.rs`).
- **Complete Developer Toolchain**:
  - `rattle.toml` project discovery and `rattlec new <name>` scaffolding (`src/project.rs`).
  - Built-in native test runner `rattlec test` for `#[test]` functions, with `runtime_assert` and `assert_eq_{i64,usize,bool}` intrinsics (exit code 103 on failure across both ARM64 & x86-64).
  - Canonical AST formatter `rattlec fmt [--check]` (`src/fmt.rs`).
  - Zero-dependency stdio JSON-RPC Language Server `rattlec lsp` with live verification diagnostics, hover, and document symbols (`src/lsp.rs`).
  - JSON verification certificate export via `--emit-cert <path.json>` (`src/cert.rs`).
- **Examples & Documentation**:
  - Multi-file verified package example (`examples/verified_pkg/`) and complete Language Guide (`docs/LANGUAGE_GUIDE.md`).

## [0.1.0] - 2026-12-19

### Added
- Initial Rust compiler frontend, type/borrow checker, structured MIR & CFG lowering, linear integer/array SMT verifier, symmetric ARM64 & x86-64 backends (macOS & Linux), examples, bilingual docs, and E2E test suite.
