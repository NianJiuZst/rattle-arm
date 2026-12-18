# Rattle-ARM Language & Toolchain Guide (v0.2.0)

This guide is the complete language, verification, standard library, and CLI reference for **Rattle-ARM (`rattlec`)** — a Rust-like verified systems programming language compiling natively to **ARM64 (AArch64)** and **x86-64** on macOS and Linux.

For compiler internals, slot-based ABI details, and SMT solver architecture, see [ARCHITECTURE.md](ARCHITECTURE.md). For a complete multi-file package walkthrough, see [examples/verified_pkg/](../examples/verified_pkg/).

---

## Table of Contents

1. [Lexical Structure](#1-lexical-structure)
2. [Types, Layout, and Constants](#2-types-layout-and-constants)
3. [Operators and Control Flow](#3-operators-and-control-flow)
4. [Formal Verification Contracts](#4-formal-verification-contracts)
5. [Modules, Packages, and Standard Library](#5-modules-packages-and-standard-library)
6. [Built-in Testing](#6-built-in-testing)
7. [CLI Reference (`rattlec`)](#7-cli-reference-rattlec)

---

## 1. Lexical Structure

- **Source files**: UTF-8 text with the `.rt` extension.
- **Comments**:
  - Line comments: `// ...`
  - Nestable block comments: `/* ... /* nested */ ... */`
- **Integer literals**:
  - Decimal (`42`, `1_000_000`), hexadecimal (`0xFF`, `0x10_00`), and binary (`0b1010_0101`).
  - `_` separators are ignored inside numeric literals.
  - Type defaults to `i64` unless contextual type inference expects `usize` (e.g., array indexing, slice bounds, `for` ranges, or `usize`-typed bindings/parameters).
- **Boolean literals**: `true`, `false`.
- **String literals**: Double-quoted UTF-8 strings (`"hello\n"`) supporting escapes `\n`, `\r`, `\t`, `\\`, `\"`, and `\0`.
- **Keywords**:
  `fn`, `pub`, `mod`, `use`, `const`, `struct`, `enum`, `impl`, `let`, `mut`, `if`, `else`, `match`, `while`, `for`, `in`, `break`, `continue`, `return`, `true`, `false`, `as`, `unsafe`, `requires`, `ensures`, `invariant`, `decreases`, `assert`, `assume`, `old`, `forall`.
- **Attributes**: `#[total]` and `#[test]`. Attributes are placed **before** visibility (`pub`) and `fn`:
  ```rust
  #[total]
  pub fn clamp_positive(x: i64) -> i64 {
      if x < 0 { 0 } else { x }
  }
  ```

---

## 2. Types, Layout, and Constants

### 2.1 Primitive Types

| Type | Slots (8-byte words) | Description |
|---|---|---|
| `i64` | 1 | Signed 64-bit integer |
| `usize` | 1 | Unsigned 64-bit integer (indices, lengths; statically known `>= 0`) |
| `bool` | 1 | Boolean (`false` = `0`, `true` = `1`) |
| `str` | 2 | UTF-8 string slice fat pointer `(ptr, len)` |
| `()` | 0 | Unit type (zero runtime storage) |

Explicit conversions use `as`:
- Integer-to-integer (`i64 as usize`, `usize as i64`) and `bool` to integer (`flag as i64`, `flag as usize`) are supported.
- **Verification rule**: casting `i64` to `usize` generates a static proof obligation that the value is non-negative (`x >= 0`).

### 2.2 Compile-Time Constants (`const`)

Top-level constants support `i64`, `usize`, and `bool` types with checked constant arithmetic (`+`, `-`, `*`, `/`, `%`, unary `-`, unary `!`) and references to previously defined constants:

```rust
pub const WINDOW: usize = 6;
const DOUBLE_WINDOW: usize = WINDOW * 2;
const ENABLED: bool = !false;
```

Positive `usize` / `i64` constants can be used directly as fixed-size array lengths in both types (`[i64; WINDOW]`) and repeat expressions (`[0; WINDOW]`).

### 2.3 Fixed-Size Arrays (`[T; N]`)

Arrays hold `N` contiguous elements (`N > 0`, integer literal or constant name) on the stack:

```rust
let a: [i64; 4] = [10, 20, 30, 40];
let mut zeros: [i64; WINDOW] = [0; WINDOW];
let n: usize = len(zeros); // statically known to equal WINDOW (6)
```

Empty array literals (`[]`) and zero-length array types (`[T; 0]`) are rejected at compile time.

### 2.4 References (`&T`, `&mut T`) and Borrow Aliasing

- Immutable reference `&T` and mutable reference `&mut T` occupy 1 slot (64-bit pointer).
- Dereference with `*r`; assign through a mutable reference with `*r = val;`.
- Mutable references (`&mut T`, `&mut [T]`) automatically coerce to immutable references (`&T`, `&[T]`) at call sites.
- **Call-site borrow-aliasing check**: the type checker rejects passing conflicting borrows of the same root local to a function or method call (e.g., `swap_i64(&mut x, &mut x)` or mixing `&mut arr` and `&arr` in the same call).

### 2.5 Slices (`&[T]`, `&mut [T]`)

Slices are 2-slot fat pointers `(ptr, len)` supporting:

- **Array-to-slice coercion**: passing `&arr` or `&mut arr` where `&[T]` or `&mut [T]` is expected.
- **Sub-slicing**: `&arr[lo..hi]`, `&arr[..hi]`, `&arr[lo..]`, `&arr[..]`, and mutable `&mut arr[lo..hi]` (from arrays or slices). Every sub-slice requires proving `0 <= lo <= hi <= len(base)`.
- **Length query**: `len(x)` returns `usize` for arrays, `&[T; N]`, slices, and `str`.

### 2.6 Structs and `impl` Blocks

Structs lay out fields sequentially in ascending slot order:

```rust
pub struct Counter {
    pub value: i64,
    pub limit: i64,
}

impl Counter {
    #[total]
    pub fn remaining(&self) -> i64
        requires { self.value <= self.limit }
        ensures { result >= 0 }
    {
        self.limit - self.value
    }

    #[total]
    pub fn bump(&mut self)
        requires { self.value < self.limit }
        ensures { self.value == old(self.value) + 1 }
    {
        self.value += 1;
    }
}
```

- Field access auto-dereferences through `&S` and `&mut S` (`self.value`).
- Methods may take `&self`, `&mut self`, or by-value `self`, or omit `self` to define an associated function (`Type::func(...)`).
- When invoking a `&self` or `&mut self` method on an owned `struct` or `enum` value, bind the receiver to a local variable first so it is an addressable place (`let c = ...; c.remaining()`).

### 2.7 Enums (Algebraic Data Types)

Enums support unit variants and single-payload variants (`Variant(T)`), occupying `1 + max(payload_slots)` slots (slot `0` is the variant tag; slot `1..` stores the payload):

```rust
pub enum Grade {
    Fail,
    Pass(i64),
    Honors(i64),
}

impl Grade {
    #[total]
    pub fn points(&self) -> i64 {
        match *self {
            Grade::Fail => 0,
            Grade::Pass(score) => score,
            Grade::Honors(score) => score + 10,
        }
    }
}
```

Unit variants are constructed as `Grade::Fail`; payload variants are constructed as `Grade::Pass(85)`. Recursive value-containing structs/enums with infinite size are rejected during layout analysis.

### 2.8 Slot Layout Summary

| Type | Slots | Representation |
|---|---|---|
| `()` | `0` | No storage |
| `i64`, `usize`, `bool`, `&T`, `&mut T` | `1` | 64-bit word |
| `str`, `&[T]`, `&mut [T]` | `2` | Fat pointer `(ptr, len)` |
| `[T; N]` | `N * slots(T)` | Contiguous ascending slots |
| `struct S` | `sum(slots(field))` | Fields at ascending offsets |
| `enum E` | `1 + max(slots(payload))` | Tag in slot `0`, payload in slots `1..` |

---

## 3. Operators and Control Flow

### 3.1 Bindings and Assignments

- Immutable by default: `let x = 10;` or `let x: i64 = 10;`.
- Mutable binding: `let mut acc: i64 = 0;`.
- Simple assignment `place = expr;` and integer compound assignments:
  `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`.
  (`/=` and `%=` carry the same non-zero divisor verification requirement as `/` and `%`.)

### 3.2 Operator Precedence (Lowest to Highest)

1. `==>` — logical implication (right-associative; **contracts/assertions only**)
2. `||` — short-circuit logical OR
3. `&&` — short-circuit logical AND
4. `==`, `!=`, `<`, `<=`, `>`, `>=` — comparisons (`==`/`!=` on integers and `bool`; ordering on integers)
5. `|` — bitwise OR
6. `^` — bitwise XOR
7. `&` — bitwise AND
8. `<<`, `>>` — bit shifts
9. `as` — explicit type cast
10. `+`, `-` — addition, subtraction
11. `*`, `/`, `%` — multiplication, division, remainder
12. Unary `-`, `!`, `*`, `&`, `&mut`
13. Postfix field access `.f`, method call `.m(...)`, indexing `[i]`, slicing `[lo..hi]`

### 3.3 `if` / `else`

`if` is an expression (returns `()` when `else` is omitted, or a common value type when both branches yield a value):

```rust
let sign: i64 = if x < 0 {
    -1
} else if x > 0 {
    1
} else {
    0
};
```

### 3.4 `match` with Static Exhaustiveness

`match` supports `enum`, `bool`, `i64`, and `usize` scrutinees, and enforces **compile-time exhaustiveness**:

- **Enums**: must cover every variant (or include a `_` wildcard); duplicate variant arms are rejected. Payload variants must bind their payload (`Grade::Pass(s)` or `OptionUsize::Some(_v)`).
- **`bool`**: must cover both `true` and `false` (or include `_`).
- **`i64` / `usize`**: supports integer patterns (including negative literals like `-1` for `i64`) and requires a `_` wildcard arm.

```rust
let idx: usize = match found {
    OptionUsize::Some(i) => i,
    OptionUsize::None => 0,
};
```

### 3.5 `while` Loops

`while` loops are verified inductively via Hoare logic using `invariant { ... }` and (mandatory inside `#[total]`) `decreases { ... }`:

```rust
let mut i: usize = 0;
while i < len(arr)
    invariant { i <= len(arr) }
    decreases { len(arr) - i }
{
    arr[i] = 0;
    i += 1;
}
```

### 3.6 `for` Loops (Automatic Verification)

Half-open range loops `for var in lo..hi` iterate `var` from `lo` up to (excluding) `hi` (skipping cleanly if `lo >= hi`):

```rust
#[total]
pub fn normalize_and_sum(scores: &mut [i64]) -> i64 {
    let mut total: i64 = 0;
    for i in 0..len(scores) {
        let clamped = clamp_i64(scores[i], 0, 100);
        scores[i] = clamped;
        total += clamped;
    }
    total
}
```

Under the hood, `for var in lo..hi` automatically:
1. Evaluates `lo` and `hi` once (defaulting integer literals to `usize`).
2. Guards entry with `lo < hi` so empty or inverted ranges do not execute.
3. Injects the built-in range invariant `lo <= var && var <= hi`.
4. Injects the built-in termination measure `decreases { hi - var }`.
5. Executes the increment `var = var + 1` on both normal fallthrough and `continue`.

Consequently, standard `for i in 0..len(arr)` loops satisfy `#[total]` and discharge array bounds checks with **zero manual invariants**. Additional invariants may still be attached when needed for stronger post-loop proofs (such as quantified array properties):

```rust
for i in 0..len(arr)
    invariant { forall(k in 0..i => arr[k] == val) }
{
    arr[i] = val;
}
```

### 3.7 `break` and `continue`

- `break;` exits the innermost enclosing `while` or `for` loop.
- `continue;` jumps to the next iteration (for `for` loops, running the automatic `var = var + 1` step before re-checking the condition).

---

## 4. Formal Verification Contracts

Rattle-ARM performs static MIR-level verification using Hoare-logic verification condition generation (VCGen) and a built-in zero-dependency SMT solver (Linear Integer Arithmetic + McCarthy array select-over-store + bounded quantifier reasoning).

### 4.1 Function Contracts (`requires`, `ensures`, `decreases`)

Clauses appear between the function signature and body:

```rust
#[total]
pub fn swap_at(arr: &mut [i64], i: usize, j: usize)
    requires { i < len(arr) && j < len(arr) }
    ensures { arr[i] == old(arr[j]) && arr[j] == old(arr[i]) }
{
    let tmp = arr[i];
    arr[i] = arr[j];
    arr[j] = tmp;
}
```

- **`requires { P }`**: Precondition assumed on function entry and **proved at every call site**.
- **`ensures { Q }`**: Postcondition **proved on every reachable return path** and assumed by callers after the call.
  - `result` refers to the function's return value (valid only in `ensures`).
  - `old(expr)` evaluates `expr` in the function's entry state (valid only in `ensures`).
- **`decreases { M }`**: Integer termination measure (`i64` or `usize`), proved non-negative (`M >= 0`) on entry and strictly smaller (`0 <= M_call < M_entry`) at every self-recursive call.
- **Specification conveniences**:
  - `==>` (logical implication) is available in all contract clauses, `assert`, and `assume`.
  - Mixed `i64` and `usize` integer comparisons/arithmetic are promoted automatically inside specifications.
  - Runtime I/O and test builtins (`print_*`, `runtime_assert`, `assert_eq_*`) are forbidden inside contracts.

### 4.2 Total Functions (`#[total]`)

Marking a function `#[total]` certifies guaranteed termination and absence of panics:
- Every `while` loop inside a `#[total]` function must declare a `decreases { ... }` measure (`for` loops provide one automatically).
- Every self-recursive `#[total]` function must declare a function-level `decreases { ... }` measure.
- All array/slice accesses, sub-slice ranges, divisions/remainders, and `i64 as usize` casts must be statically proved safe.

### 4.3 Static Assertions (`assert { ... };`)

```rust
init_buffer(&mut buf, 7);
assert { buf[0] == 7 && buf[5] == 7 };
```

`assert { P };` is discharged entirely at **compile time**. It emits zero runtime instructions and records `P` as a proved fact for the rest of the path. If the solver cannot prove `P`, compilation fails with a diagnostic and counterexample.

### 4.4 Bounded Universal Quantifiers (`forall`)

`forall(k in lo..hi => P)` expresses a universally quantified predicate over integer range `[lo, hi)`:

```rust
#[total]
pub fn init_buffer(buf: &mut [i64], val: i64)
    ensures { forall(k in 0..len(buf) => buf[k] == val) }
{
    fill_i64(buf, val);
}
```

`forall` is valid in `requires`, `ensures`, `invariant`, `assert`, and `assume` (not executable expressions). When a quantified postcondition holds in the current state, concrete array reads such as `buf[0]` and `buf[5]` automatically instantiate the quantifier to discharge downstream assertions and preconditions.

### 4.5 Audited `unsafe { assume { ... }; }`

When interfacing with facts outside the solver's decidable fragment, `assume { P };` introduces a trusted assumption—**strictly gated inside `unsafe { ... }` blocks**:

```rust
unsafe {
    assume { x * x >= 0 };
}
```

- Using `assume` outside an `unsafe` block is a compile-time error.
- Every `assume` is printed explicitly in the `rattlec check` / `rattlec build` verification report and recorded in `--emit-cert` JSON certificates for security auditing.

### 4.6 Zero-Overhead Verified Codegen vs. `--unproved`

- **Default (verified) mode**: every statically proved array index, sub-slice range, and division/remainder is tagged `proved` in MIR so CFG lowering omits the runtime check completely.
- **`--unproved` mode**: skips the SMT verifier for rapid prototyping. Because checks are not marked proved, CFG lowering automatically inserts runtime bounds checks, slice-range checks, and div-by-zero traps (exiting with status code `101` on violation).

---

## 5. Modules, Packages, and Standard Library

### 5.1 Module Declarations (`mod`) and Visibility (`pub`)

External file modules:
```rust
mod algo; // resolves `./algo.rt` or `./algo/mod.rt` relative to the current file
```

Inline modules:
```rust
pub mod helpers {
    pub const SCALE: i64 = 10;

    #[total]
    pub fn scale(x: i64) -> i64 {
        x * SCALE
    }
}
```

- Items (`mod`, `const`, `struct`, `enum`, `fn`) are **private** to their defining module unless marked `pub`.
- Importing or referencing a private item from another module is rejected at compile time.
- Cyclic module dependencies are rejected.

### 5.2 Imports (`use`)

```rust
use algo::*;                       // wildcard import of all `pub` items in `algo`
use std::option::OptionUsize;      // selective item import
use std::math::clamp_i64 as clamp; // aliased import
use std::mem;                      // module import (call as `mem::swap_i64(...)`)
```

### 5.3 Package Manifest (`rattle.toml`)

A Rattle-ARM package places a `rattle.toml` manifest at the project root:

```toml
[package]
name = "verified_pkg"
version = "0.2.0"
entry = "src/main.rt"
opt = true
```

- `name`: package name (also used as the default binary output name for `rattlec build`).
- `version`: semantic version string.
- `entry`: path to the root `.rt` entry file, relative to `rattle.toml`.
- `opt`: when `true`, enables CFG MIR optimizations automatically without passing `--opt`.

When you run `rattlec check`, `rattlec build`, `rattlec run`, `rattlec test`, or `rattlec fmt` with no file argument (or pass a directory path containing `rattle.toml`), `rattlec` automatically discovers `rattle.toml` in the current or ancestor directory.

### 5.4 Embedded Verified Standard Library (`std::*`)

Rattle-ARM bundles an embedded standard library written in `.rt` itself—every imported `std::*` module is type-checked and formally verified alongside your program.

#### `std::option`

- `pub enum OptionI64 { None, Some(i64) }`
  - `#[total] pub fn is_some(&self) -> bool`
  - `#[total] pub fn unwrap_or(&self, fallback: i64) -> i64`
- `pub enum OptionUsize { None, Some(usize) }`
  - `#[total] pub fn is_some(&self) -> bool`
  - `#[total] pub fn unwrap_or(&self, fallback: usize) -> usize`

#### `std::math`

| Function | Signature & Contracts |
|---|---|
| `abs_i64` | `#[total] pub fn abs_i64(x: i64) -> i64` — `ensures { result >= 0 }`, `ensures { x >= 0 ==> result == x }`, `ensures { x < 0 ==> result == -x }` |
| `min_i64` | `#[total] pub fn min_i64(a: i64, b: i64) -> i64` — `ensures { result <= a && result <= b }`, `ensures { result == a \|\| result == b }` |
| `max_i64` | `#[total] pub fn max_i64(a: i64, b: i64) -> i64` — `ensures { result >= a && result >= b }`, `ensures { result == a \|\| result == b }` |
| `clamp_i64` | `#[total] pub fn clamp_i64(x: i64, lo: i64, hi: i64) -> i64` — `requires { lo <= hi }`, `ensures { result >= lo && result <= hi }` |
| `min_usize` | `#[total] pub fn min_usize(a: usize, b: usize) -> usize` — `ensures { result <= a && result <= b }` |
| `max_usize` | `#[total] pub fn max_usize(a: usize, b: usize) -> usize` — `ensures { result >= a && result >= b }` |
| `checked_div_i64` | `#[total] pub fn checked_div_i64(a: i64, b: i64) -> OptionI64` — returns `OptionI64::None` when `b == 0` |

#### `std::mem`

| Function | Signature & Contracts |
|---|---|
| `swap_i64` | `#[total] pub fn swap_i64(a: &mut i64, b: &mut i64)` — `ensures { *a == old(*b) && *b == old(*a) }` |
| `swap_usize` | `#[total] pub fn swap_usize(a: &mut usize, b: &mut usize)` — `ensures { *a == old(*b) && *b == old(*a) }` |

#### `std::slice`

| Function | Signature & Contracts |
|---|---|
| `sum_i64` | `#[total] pub fn sum_i64(arr: &[i64]) -> i64` |
| `min_i64` | `#[total] pub fn min_i64(arr: &[i64]) -> i64` — `requires { len(arr) > 0 }` |
| `max_i64` | `#[total] pub fn max_i64(arr: &[i64]) -> i64` — `requires { len(arr) > 0 }` |
| `find_i64` | `#[total] pub fn find_i64(arr: &[i64], target: i64) -> OptionUsize` |
| `binary_search` | `#[total] pub fn binary_search(arr: &[i64], target: i64) -> OptionUsize` |
| `fill_i64` | `#[total] pub fn fill_i64(arr: &mut [i64], val: i64)` — `ensures { forall(k in 0..len(arr) => arr[k] == val) }` |
| `swap_at` | `#[total] pub fn swap_at(arr: &mut [i64], i: usize, j: usize)` — `requires { i < len(arr) && j < len(arr) }`, `ensures { arr[i] == old(arr[j]) && arr[j] == old(arr[i]) }` |
| `reverse_i64` | `#[total] pub fn reverse_i64(arr: &mut [i64])` |
| `is_sorted_i64` | `#[total] pub fn is_sorted_i64(arr: &[i64]) -> bool` |

> **Tip**: Both `std::math` and `std::slice` export `min_i64` and `max_i64`. Use selective imports (e.g., `use std::math::clamp_i64; use std::slice::*;`) or module-qualified calls (`math::min_i64`) when using both modules together.

### 5.5 Built-in I/O and Container Intrinsics

Always available in every module without `use`:
- `len(container) -> usize` (arrays, `&[T; N]`, slices, `str`)
- `print_i64(x: i64)`, `println_i64(x: i64)`
- `print_usize(x: usize)`, `println_usize(x: usize)`
- `print_bool(x: bool)`, `println_bool(x: bool)`
- `print_str(s: str)`, `println_str(s: str)`

---

## 6. Built-in Testing

Rattle-ARM includes a native test runner built directly into `rattlec`.

### 6.1 Writing Tests (`#[test]`)

Mark any zero-parameter function returning `()` with `#[test]`:

```rust
#[test]
fn test_clamp_and_search() {
    let mut sorted: [i64; 4] = [10, 20, 30, 40];
    assert_eq_bool(is_sorted_i64(&sorted), true);

    let hit = binary_search(&sorted, 30);
    assert_eq_bool(hit.is_some(), true);
    assert_eq_usize(hit.unwrap_or(99), 2);

    reverse_i64(&mut sorted);
    assert_eq_i64(sorted[0], 40);
    runtime_assert(sorted[0] > sorted[3]);
}
```

### 6.2 Runtime Test Assertions vs. Static `assert`

| Construct | Checked When | Purpose |
|---|---|---|
| `assert { P };` | **Compile time** (SMT verifier) | Formally proves property `P` for all inputs; emits zero runtime code |
| `runtime_assert(cond)` | **Runtime** (traps on `false`) | Asserts concrete runtime boolean condition |
| `assert_eq_i64(a, b)` | **Runtime** (traps if `a != b`) | Asserts equality of two `i64` values |
| `assert_eq_usize(a, b)` | **Runtime** (traps if `a != b`) | Asserts equality of two `usize` values |
| `assert_eq_bool(a, b)` | **Runtime** (traps if `a != b`) | Asserts equality of two `bool` values |

### 6.3 Running Tests (`rattlec test`)

```bash
# Run all #[test] functions in a package (discovers rattle.toml)
rattlec test examples/verified_pkg

# Run with optimization and verbose verification report
rattlec test examples/verified_pkg --opt --verbose

# Run tests inside a single module file directly
rattlec test examples/verified_pkg/src/algo.rt
```

`rattlec test` resolves all imported modules, verifies every function (including every `#[test]` function unless `--unproved` is passed), synthesizes a native test harness binary, and runs every discovered `#[test]` function across the root file and all loaded `mod` submodules:

```text
running 3 test(s)
test algo::test_classify_and_normalize ... ok
test algo::test_buffer_and_slice_algorithms ... ok
test test_end_to_end_pipeline ... ok

test result: ok. 3 passed; 0 failed
```

---

## 7. CLI Reference (`rattlec`)

### 7.1 Subcommands

| Command | Synopsis | Description |
|---|---|---|
| `new` | `rattlec new <name>` | Scaffold a new package (`rattle.toml` + `src/main.rt` + starter `#[test]`) |
| `check` | `rattlec check [<file.rt\|dir>] [--unproved] [--emit-cert <json>]` | Resolve modules, type-check, and run formal verification without codegen |
| `build` | `rattlec build [<file.rt\|dir>] [-o <out>] [--target <triple>] [--obj] [-O\|--opt\|--release] [--unproved] [--emit-cert <json>]` | Verify, lower to CFG, emit native assembly, and link an executable (or `.o` with `--obj`) |
| `run` | `rattlec run [<file.rt\|dir>] [-O\|--opt\|--release] [--unproved] [-v\|--verbose]` | Compile to a temporary native executable for the host and run it |
| `test` | `rattlec test [<file.rt\|dir>] [-O\|--opt\|--release] [--unproved] [-v\|--verbose]` | Verify and run all `#[test]` functions natively |
| `fmt` | `rattlec fmt [<files.rt>...] [--check]` | Format `.rt` source files in place (or verify formatting in CI with `--check`, exiting `1` if unformatted). Discovers `src/**/*.rt` automatically inside a `rattle.toml` project |
| `lsp` | `rattlec lsp` | Start the Language Server Protocol server over stdio (JSON-RPC) for live editor diagnostics and verification feedback |
| `emit-mir` | `rattlec emit-mir [<file.rt\|dir>] [-O\|--opt] [--unproved]` | Print lowered (and optionally optimized) linear CFG MIR to stdout |
| `emit-asm` | `rattlec emit-asm [<file.rt\|dir>] [--target <triple>] [-O\|--opt] [--unproved]` | Print generated ARM64 or x86-64 assembly to stdout |
| `targets` | `rattlec targets` | Print the detected host target and all supported target triples |
| `version` | `rattlec --version` / `-V` / `version` | Print `rattlec` version |
| `help` | `rattlec --help` / `-h` / `help` | Print CLI usage summary |

### 7.2 Key Flags

- **`-O` / `--opt` / `--release`**: Enables CFG MIR optimization passes (constant folding, copy/dead-code elimination, CFG cleanup) prior to assembly emission. Automatically enabled when `opt = true` is set in `rattle.toml`.
- **`--emit-cert <path.json>`**: Writes a machine-readable JSON verification certificate on successful `check` or `build`, recording the source digest, target triple, total proved obligations, eliminated bounds/division checks, per-function proof counts, and any audited `unsafe { assume { ... } }` assumptions.
- **`--target <triple>`**: Selects the output architecture/OS ABI for `build` and `emit-asm`. Supported triples:
  - `aarch64-apple-darwin` — macOS ARM64 (Apple Silicon, Mach-O)
  - `aarch64-unknown-linux-gnu` — Linux ARM64 (ELF)
  - `x86_64-apple-darwin` — macOS x86-64 (Mach-O)
  - `x86_64-unknown-linux-gnu` — Linux x86-64 (ELF)
- **`--obj`**: With `build`, assembles an object file (`.o`) instead of linking an executable (ideal for cross-compiling across architectures/OSes).
- **`--unproved`**: Skips the formal verifier and retains runtime bounds, slice-range, and division-by-zero traps.
- **`-o` / `--output <path>`**: Sets the output executable or object file path for `build`.
- **`-v` / `--verbose`**: Prints the full verification summary to stderr during `run` and `test`.
- **`--check`**: With `fmt`, checks formatting without modifying files (returns exit code `1` if any file needs formatting).

### 7.3 Common Workflows

```bash
# 1. Create and run a brand-new verified project
rattlec new my_app
cd my_app
rattlec test
rattlec run --verbose

# 2. Verify a package and emit an auditable proof certificate
rattlec check examples/verified_pkg --emit-cert verified_pkg.cert.json

# 3. Build an optimized native binary
rattlec build examples/verified_pkg --opt -o verified_pkg

# 4. Inspect optimized MIR or cross-target ARM64/x86-64 assembly
rattlec emit-mir examples/verified_pkg --opt
rattlec emit-asm examples/verified_pkg --opt --target aarch64-unknown-linux-gnu

# 5. Check formatting in CI
rattlec fmt --check examples/verified_pkg/src/algo.rt examples/verified_pkg/src/main.rt
```
