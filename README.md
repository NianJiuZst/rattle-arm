# Rattle-ARM (`rattlec`)

[![CI](https://github.com/NianJiuZst/rattle-arm/actions/workflows/ci.yml/badge.svg)](https://github.com/NianJiuZst/rattle-arm/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)

[中文文档](README.zh-CN.md) | [Language Guide](docs/LANGUAGE_GUIDE.md) | [Architecture](docs/ARCHITECTURE.md)

**Rattle-ARM** is a zero-dependency, Rust-implemented verified systems programming language and complete developer toolchain inspired by [anthropics/rattle](https://github.com/anthropics/rattle), engineered for **native ARM64 (AArch64) and x86-64** on **macOS** and **Linux**.

Unlike the original `anthropics/rattle` research preview (which requires a 32 GiB x86-64 Linux host and a 4–6 hour 5-stage bootstrap), **Rattle-ARM builds in under a second on Apple Silicon (macOS ARM64), Linux ARM64, and x86-64**, with zero external crate dependencies.

---

## Highlights (v0.3.0)

- **Generics & Monomorphization (`<T>`)**:
  - Generic `struct`, `enum`, `impl`, and `fn` definitions with turbofish syntax (`Pair::<i64, f64>::new(...)`, `identity::<i64>(...)`) and demand-driven AST monomorphization (`src/generics.rs`).
  - Ships generic `std::option::Option<T>` and `std::option::Result<T, E>` alongside v0.2.0's `OptionI64` / `OptionUsize`, plus user-defined types like `Pair<A, B>`.
- **Full Numeric Widths, Byte Literals & Hardware IEEE-754 `f64`**:
  - Sized integer types `u8`, `i32`, `u32`, `i64`, `usize` (with width invariants in the verifier and exact signed/unsigned narrowing & extension in codegen), plus strictly typed `u8` byte literals (`b'a'`, `b'\n'`, `b'\xNN'`).
  - Hardware IEEE-754 `f64` literals (including scientific notation), arithmetic, casts, comparisons, `print_f64` / `println_f64`, and `assert_approx_f64(a, b, eps)`.
- **Heap Containers & Complete POSIX Standard Library (13 `std::*` Modules)**:
  - Verified-interface heap containers backed by packed `HeapPtr<T>`: `std::vec::Vec<T>`, `std::string::String`, and open-addressing `std::map::{HashMapI64<V>, StrMap<V>}`.
  - Full POSIX systems libraries across ARM64 & x86-64 (macOS & Linux): `std::env` (CLI args & env vars), `std::io` (`eprint_str`, `eprintln_str`, `read_line`), `std::fs` (`write_string`, `read_to_string`, `exists`, `remove_file`), IPv4 TCP `std::net` (`TcpListener`, `TcpStream`), `std::process` (`exit`), and `std::time` (`monotonic_ms`, `sleep_ms`).
  - Retains all v0.2.0 modules (`std::option`, `std::math`, `std::mem`, `std::slice`) with full backward compatibility.
- **Scope-Aware Borrow & Dangling-Reference Checker**:
  - Rejects returning references or slices to local variables (directly or through `let` aliases, `if`, `match`, or blocks), while permitting reborrowing/subslicing input parameters.
  - Tracks lexical `let r = &x;` / `let r = &mut x;` borrows per scope depth, prevents conflicting aliasing and mutation while borrowed, and releases borrows on scope exit or rebinding.
- **`extern "C"` C FFI Interoperability with Audited Transparency**:
  - Native C ABI calling convention on both AAPCS64 (`x0..x7` / `d0..d7`) and SysV AMD64 (`%rdi..%r9` / `%xmm0..%xmm7`), with 16-byte stack alignment and stack overflow args.
  - `extern "C"` calls require `unsafe { ... }`, support `requires` / `ensures` contracts, and are transparently audited in `VerificationReport` output, LSP hover info, and `--emit-cert` JSON certificates (`summary.ffi_calls_count` and per-function `ffi_calls`).
- **MIR Static Formal Verification + Quantifiers**:
  - `requires`, `ensures` (with `result` and `old(...)`), `invariant`, `decreases`, `#[total]`, `assert`, bounded universal quantifiers **`forall(k in lo..hi => P)`**, integer width bounds, non-negative signed-to-unsigned cast proofs, and explicitly audited **`unsafe { assume { ... } }`**.
  - Eliminates proved array/slice bounds checks and integer division-by-zero checks in both ARM64 and x86-64 backends (`--unproved` keeps runtime traps for fast prototyping).
- **Optimizer & Symmetric Native Backends**:
  - `-O` / `--opt` / `--release` CFG optimizer (constant folding, algebraic simplification, copy propagation, dead pure temp elimination, unreachable block compaction, aware of `f64`, casts, heap ops, and `extern "C"` side effects).
  - Symmetric native assembly emitters for `aarch64-apple-darwin`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`, and `x86_64-unknown-linux-gnu`, paired with an embedded minimal C99 POSIX runtime (`src/codegen/runtime_c.rs`).
- **Full Developer Toolchain**:
  - `rattlec new <name>` — project scaffolding (`rattle.toml`, modules, and `#[test]` suite)
  - `rattlec test` — built-in native test runner for `#[test]` functions
  - `rattlec fmt [--check]` — canonical AST formatter
  - `rattlec lsp` — stdio JSON-RPC Language Server (live verification diagnostics, hover with FFI counts, document symbols)
  - `--emit-cert <file.json>` — machine-readable JSON verification certificate with `ffi_calls` auditing for CI & AI agents

---

## Quick Example

```rust
use std::option::{Option, Result};
use std::vec::Vec;

extern "C" {
    fn sqrt(x: f64) -> f64;
}

struct Pair<A, B> {
    first: A,
    second: B,
}

fn safe_ratio(num: f64, den: f64) -> Result<f64, i32> {
    if den == 0.0 {
        Result::<f64, i32>::Err(-1)
    } else {
        Result::<f64, i32>::Ok(num / den)
    }
}

fn main() {
    let p = Pair::<i64, f64> { first: 42, second: 9.0 };
    let root = unsafe { sqrt(p.second) }; // Audited as FFI call in report & JSON cert
    assert_approx_f64(root, 3.0, 0.000001);
    println_f64(root);

    let mut items = Vec::<Option<i64>>::new();
    items.push(Option::<i64>::Some(p.first));
    assert_eq_usize(items.len(), 1);
    let first = items.at(0); // `requires { index < self.len }` proved statically
    println_i64(first.unwrap_or(-1));
    items.free();

    let r = safe_ratio(21.0, 4.0);
    assert_approx_f64(r.unwrap_or(0.0), 5.25, 0.000001);
}
```

See [examples/systems_demo.rt](examples/systems_demo.rt) for the full v0.3.0 showcase (generics, `f64`, narrow integers, `Vec<T>`, `String`, `HashMapI64<V>`, `StrMap<V>`, `extern "C"`, `std::fs`, and loopback `std::net`), and [examples/verified_pkg/](examples/verified_pkg/) for a multi-file package with `rattle.toml` and `#[test]` suites.

---

## Quick Start

### Prerequisites
- Rust toolchain (`rustc` / `cargo`)
- System `clang` (for assembling & linking native binaries with the embedded C99 POSIX runtime)

### Build & Try Everything
```bash
cargo build --release

# 1. Run standalone verified examples natively (including the v0.3.0 systems showcase)
./target/release/rattlec run --verbose -O examples/systems_demo.rt
./target/release/rattlec run --verbose examples/vec_at.rt
./target/release/rattlec run --verbose examples/binary_search.rt
./target/release/rattlec run --verbose examples/stats_slice.rt
./target/release/rattlec run --verbose examples/fib_total.rt

# 2. Run & test the multi-file verified package (with rattle.toml + std::* + #[test])
(cd examples/verified_pkg && ../../target/release/rattlec test --verbose)
(cd examples/verified_pkg && ../../target/release/rattlec run --verbose)

# 3. Scaffold a brand-new project
./target/release/rattlec new my_app

# 4. Export a machine-readable JSON verification certificate (includes FFI audit trail)
./target/release/rattlec check examples/systems_demo.rt --emit-cert cert.json

# 5. Format source files or verify formatting in CI
./target/release/rattlec fmt --check examples/systems_demo.rt examples/verified_pkg/src/main.rt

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
- [Changelog](CHANGELOG.md) | [中文变更日志](CHANGELOG.zh-CN.md)

## License

Licensed under the [Apache License 2.0](LICENSE). Inspired by [anthropics/rattle](https://github.com/anthropics/rattle).
