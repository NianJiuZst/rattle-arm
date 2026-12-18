# Changelog

All notable changes to **Rattle-ARM (`rattlec`)** are documented in this file.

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
