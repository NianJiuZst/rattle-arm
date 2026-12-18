# Rattle-ARM (`rattlec`)

[中文文档](README.zh-CN.md)

**Rattle-ARM** is an independent, zero-dependency, Rust-implemented systems programming language and static contract verifier inspired by [anthropics/rattle](https://github.com/anthropics/rattle), built from day one for **native ARM64 (AArch64) and x86-64** across **macOS** and **Linux**.

Unlike the original `anthropics/rattle` research preview (which requires a 32 GiB x86-64 Linux host and a 4–6 hour 5-stage bootstrap), **Rattle-ARM compiles in milliseconds on Apple Silicon (macOS ARM64), Linux ARM64, and x86-64** with zero external Rust crate dependencies.

---

## Highlights

- **Rust-like Surface Language (`.rt`)**: `struct`, `impl` methods (`&self` / `&mut self`), fixed-size arrays `[T; N]`, fat-pointer slices `&[T]` / `&mut [T]`, sub-slicing `&arr[lo..hi]`, explicit `unsafe` blocks, and borrow-aliasing checks.
- **Static Formal Verification at MIR Level**:
  - Function contracts: `requires { ... }`, `ensures { ... }` (with `result` and `old(...)`), and `decreases { ... }`.
  - Total functions (`#[total]`): enforces termination via loop & recursive `decreases` measures and statically rules out panics.
  - Loop verification via **Hoare-logic induction** (`invariant { ... }` + `decreases { ... }`), not unsound bounded unrolling.
  - Built-in **SMT-style Linear Integer Arithmetic & Array solver** (Fourier-Motzkin with GCD integer tightening, congruence closure, McCarthy select-over-store axioms, exact Euclidean division bounds, and readable counterexamples).
  - **Audited `unsafe { assume { ... } }`**: `assume` is forbidden outside `unsafe` and every trusted assumption is printed explicitly in the verification report.
- **Zero-Overhead Verified Indexing**: Every array/slice index and division proved safe at compile time has its runtime check eliminated in both ARM64 and x86-64 assembly (`// [VERIFIED] bounds check eliminated`). Use `--unproved` to skip proofs during fast prototyping (runtime bounds & div-by-zero checks are automatically inserted for safety).
- **Symmetric Native ARM64 & x86-64 Backends**:
  - `aarch64-apple-darwin` (Apple Silicon macOS, Mach-O)
  - `aarch64-unknown-linux-gnu` (Linux ARM64, ELF)
  - `x86_64-apple-darwin` (Intel macOS, Mach-O)
  - `x86_64-unknown-linux-gnu` (Linux x86-64, ELF)

---

## Quick Example

```rust
struct SliceView {
    data: &[i64],
}

impl SliceView {
    #[total]
    fn at(&self, index: usize) -> i64
        requires { index < len(self.data) }
        ensures { result == self.data[index] }
    {
        self.data[index] // Zero runtime bounds check in generated ARM64/x86-64 code
    }
}
```

See also [examples/binary_search.rt](examples/binary_search.rt), which statically proves `mid = lo + (hi - lo) / 2` is always in bounds, non-div-by-zero, and strictly terminates under `#[total]`.

---

## Quick Start

### Prerequisites
- Rust toolchain (`rustc` / `cargo`)
- System `clang` (for assembling & linking native binaries)

### Build & Run
```bash
cargo build --release

# Verify and execute natively on your host (e.g., Apple Silicon ARM64 or Linux x86-64)
./target/release/rattlec run --verbose examples/vec_at.rt
./target/release/rattlec run --verbose examples/binary_search.rt
./target/release/rattlec run --verbose examples/stats_slice.rt
./target/release/rattlec run --verbose examples/fib_total.rt

# Inspect a static verification failure & counterexample
./target/release/rattlec check examples/fail_bounds.rt

# Run unproved mode with automatic runtime bounds panic (exit code 101)
./target/release/rattlec run --unproved examples/fail_bounds.rt

# Emit MIR or native assembly for any supported target
./target/release/rattlec emit-mir examples/binary_search.rt
./target/release/rattlec emit-asm --target aarch64-apple-darwin examples/vec_at.rt
./target/release/rattlec emit-asm --target x86_64-unknown-linux-gnu examples/vec_at.rt

# Cross-assemble an object file for another architecture/OS
./target/release/rattlec build --obj --target aarch64-unknown-linux-gnu examples/binary_search.rt -o bsearch_arm64.o
```

### Run End-to-End Tests
```bash
cargo test
```

---

## Comparison with `anthropics/rattle`

| Dimension | `anthropics/rattle` | `rattle-arm` (`rattlec`) |
|---|---|---|
| Target Architectures | x86-64 Linux (no glibc) only | **ARM64 (AArch64) & x86-64** (macOS & Linux) |
| Compiler Build | 5-stage self-hosting via AnTT (4–6 hours, 32 GiB RAM) | Pure Rust, zero external crates (**< 1 second**) |
| Verification Scope | End-to-end MIR → verified O3 x86 backend → x86 processor model | **MIR-level static Hoare-logic & SMT verification** (contracts, bounds, div-zero, termination) |
| Runtime Backend | Verified self-hosted x86-64 backend | Clean symmetric native ARM64 & x86-64 assembly backends |
| Status | Unmaintained research preview | Active open-source starter implementation |

---

## Architecture

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full compiler pipeline, MIR/CFG representation, SMT solver algorithms, and ARM64 / x86-64 ABI details.

## License

Licensed under the [Apache License 2.0](LICENSE). Inspired by [anthropics/rattle](https://github.com/anthropics/rattle).
