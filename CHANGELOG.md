# Changelog

All notable changes to **Rattle-ARM (`rattlec`)** are documented in this file.

## [0.1.0] - 2026-12-19

### Added
- **Frontend & Type System**: Lexer, recursive-descent/Pratt parser, and type checker supporting `i64`, `usize`, `bool`, `str`, `()`, structs, `impl` methods (`self`/`&self`/`&mut self`), fixed-size arrays, `&[T]`/`&mut [T]` slices, sub-slicing `&arr[lo..hi]`, `unsafe` blocks, and mutable borrow aliasing checks.
- **MIR & CFG Lowering**: Structured MIR for Hoare-logic verification paired with a linear basic-block CFG representation shared identically by all backends (`rattlec emit-mir`).
- **Static Formal Verifier & Built-in SMT Solver**:
  - `requires`, `ensures` (with `result` and `old(...)`), `assert`, audited `unsafe { assume }`, `invariant`, `decreases`, and `#[total]` termination verification.
  - Linear integer arithmetic solver with GCD tightening, unit equality elimination, McCarthy select-over-store array axioms, exact Euclidean division bounds, and counterexample reporting.
  - Compile-time elimination of proved array/slice bounds checks and division-by-zero checks.
- **Native ARM64 & x86-64 Backends**:
  - Symmetric code generators for `aarch64-apple-darwin`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`, and `x86_64-unknown-linux-gnu`.
  - Support for large stack frames (> 4096 bytes), multi-word `sret` struct returns, stack overflow arguments (> 8 words on ARM64 / > 6 words on x86-64), and built-in pure-assembly I/O & panic stubs.
- **CLI, Examples, and CI**:
  - `rattlec` subcommands: `check`, `build`, `run`, `emit-mir`, `emit-asm`, and `targets`.
  - Verified examples (`vec_at.rt`, `binary_search.rt`, `stats_slice.rt`, `fib_total.rt`) and negative counterexample (`fail_bounds.rt`).
  - End-to-end native execution and 4-target cross-assembly test suite (`tests/e2e.rs`) plus GitHub Actions CI for macOS ARM64 and Linux x86-64.
