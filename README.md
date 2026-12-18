# Rattle-ARM (`rattlec`)

[中文文档](README.zh-CN.md) | [Language Guide](docs/LANGUAGE_GUIDE.md) | [Architecture](docs/ARCHITECTURE.md)

**Rattle-ARM** is a zero-dependency, Rust-implemented verified systems programming language and complete developer toolchain inspired by [anthropics/rattle](https://github.com/anthropics/rattle), engineered for **native ARM64 (AArch64) and x86-64** on **macOS** and **Linux**.

Unlike the original `anthropics/rattle` research preview (which requires a 32 GiB x86-64 Linux host and a 4–6 hour 5-stage bootstrap), **Rattle-ARM builds in under a second on Apple Silicon (macOS ARM64), Linux ARM64, and x86-64**, with zero external crate dependencies.

---

## Highlights (v0.2.0)

- **Complete Systems Surface Language (`.rt`)**:
  - `struct`, tagged-union `enum` with **exhaustive `match`**, `impl` methods (`self` / `&self` / `&mut self`), `const` compile-time constants (usable in `[T; CONST]`).
  - Fixed-size arrays `[T; N]`, fat-pointer slices `&[T]` / `&mut [T]`, verified sub-slicing `&arr[lo..hi]`, compound assignments (`+=`, `-=`, etc.), `break` / `continue`, and **auto-verified `for i in lo..hi` loops** (automatically proves range invariants & termination).
  - Multi-file **module system** (`mod`, `use`, `pub`, `rattle.toml`) and **embedded verified standard library** (`std::option`, `std::math`, `std::mem`, `std::slice`).
- **MIR Static Formal Verification + Quantifiers**:
  - `requires`, `ensures` (with `result` and `old(...)`), `invariant`, `decreases`, `#[total]`, `assert`, bounded universal quantifiers **`forall(k in lo..hi => P)`**, and explicitly audited **`unsafe { assume { ... } }`**.
  - Built-in linear integer & array SMT solver (Fourier-Motzkin with GCD tightening, McCarthy select-over-store, Skolemization & trigger instantiation, exact Euclidean division bounds, and readable counterexamples).
  - Eliminates proved array/slice bounds checks and division-by-zero checks in both ARM64 and x86-64 backends (`--unproved` keeps runtime traps for fast prototyping).
- **Optimizer & Symmetric Native Backends**:
  - `-O` / `--opt` / `--release` CFG optimizer (constant folding, algebraic simplification, copy propagation, dead pure temp elimination, unreachable block compaction).
  - Symmetric native assembly emitters for `aarch64-apple-darwin`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`, and `x86_64-unknown-linux-gnu`.
- **Full Developer Toolchain**:
  - `rattlec new <name>` — project scaffolding (`rattle.toml`, modules, and `#[test]` suite)
  - `rattlec test` — built-in native test runner for `#[test]` functions
  - `rattlec fmt [--check]` — canonical AST formatter
  - `rattlec lsp` — stdio JSON-RPC Language Server (live verification diagnostics, hover, document symbols)
  - `--emit-cert <file.json>` — machine-readable JSON verification certificate for CI & AI agents

---

## Quick Example

```rust
use std::option::OptionUsize;
use std::slice::{binary_search, fill_i64};

const N: usize = 6;

#[total]
fn init_and_check(val: i64) -> i64
    ensures { result == val }
{
    let mut buf: [i64; N] = [0; N];
    fill_i64(&mut buf, val);
    assert { buf[0] == val && buf[5] == val }; // Proved via `forall` postcondition!
    buf[3]                                     // Zero runtime bounds check
}

#[test]
fn test_search() {
    let sorted: [i64; 5] = [2, 4, 8, 16, 32];
    match binary_search(&sorted, 16) {
        OptionUsize::Some(idx) => assert_eq_usize(idx, 3),
        OptionUsize::None => runtime_assert(false),
    }
}
```

---

## Quick Start

### Prerequisites
- Rust toolchain (`rustc` / `cargo`)
- System `clang` (for assembling & linking native binaries)

### Build & Try Everything
```bash
cargo build --release

# 1. Run standalone verified examples natively
./target/release/rattlec run --verbose examples/vec_at.rt
./target/release/rattlec run --verbose examples/binary_search.rt
./target/release/rattlec run --verbose examples/stats_slice.rt
./target/release/rattlec run --verbose examples/fib_total.rt

# 2. Run & test the multi-file verified package (with rattle.toml + std::* + #[test])
(cd examples/verified_pkg && ../../target/release/rattlec test --verbose)
(cd examples/verified_pkg && ../../target/release/rattlec run --verbose)

# 3. Scaffold a brand-new project
./target/release/rattlec new my_app

# 4. Export a machine-readable JSON verification certificate
./target/release/rattlec check examples/binary_search.rt --emit-cert cert.json

# 5. Format source files or verify formatting in CI
./target/release/rattlec fmt --check examples/verified_pkg/src/main.rt

# 6. Cross-target optimized assembly & object files (ARM64 & x86-64, macOS & Linux)
./target/release/rattlec emit-asm -O --target aarch64-unknown-linux-gnu examples/vec_at.rt
./target/release/rattlec build --obj -O --target x86_64-unknown-linux-gnu examples/binary_search.rt -o bsearch_x86.o

# 7. Start the Language Server Protocol daemon (stdio JSON-RPC)
./target/release/rattlec lsp
```

### Run Full End-to-End Test Suite
```bash
cargo test
```

---

## Documentation

- [Language & Toolchain Guide](docs/LANGUAGE_GUIDE.md)
- [Compiler & Verifier Architecture](docs/ARCHITECTURE.md)
- [Changelog](CHANGELOG.md)

## License

Licensed under the [Apache License 2.0](LICENSE). Inspired by [anthropics/rattle](https://github.com/anthropics/rattle).
