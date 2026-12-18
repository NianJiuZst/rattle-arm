# Rattle-ARM Language & Toolchain Guide (v0.3.0)

This guide is the complete language, generics, FFI, formal verification, standard library, and CLI reference for **Rattle-ARM (`rattlec`)** — a zero-dependency Rust-like verified systems programming language compiling natively to **ARM64 (AArch64)** and **x86-64** on macOS and Linux.

For compiler internals, monomorphization, packed heap layout, C ABI details, and SMT solver architecture, see [ARCHITECTURE.md](ARCHITECTURE.md). For runnable showcases, see [examples/systems_demo.rt](../examples/systems_demo.rt) and [examples/verified_pkg/](../examples/verified_pkg/).

---

## Table of Contents

1. [Lexical Structure](#1-lexical-structure)
2. [Types, Layout, Generics, and Constants](#2-types-layout-generics-and-constants)
3. [Operators and Control Flow](#3-operators-and-control-flow)
4. [Formal Verification Contracts](#4-formal-verification-contracts)
5. [C FFI (`extern "C"`) and Unsafe Heap Intrinsics](#5-c-ffi-extern-c-and-unsafe-heap-intrinsics)
6. [Modules, Packages, and Standard Library](#6-modules-packages-and-standard-library)
7. [Built-in Testing](#7-built-in-testing)
8. [CLI Reference (`rattlec`)](#8-cli-reference-rattlec)

---

## 1. Lexical Structure

- **Source files**: UTF-8 text with the `.rt` extension.
- **Comments**:
  - Line comments: `// ...`
  - Nestable block comments: `/* ... /* nested */ ... */`
- **Integer literals**:
  - Decimal (`42`, `1_000_000`), hexadecimal (`0xFF`, `0x10_00`), and binary (`0b1010_0101`).
  - `_` separators are ignored inside numeric literals.
  - Defaults to `i64` unless contextual type inference expects `usize`, `i32`, `u32`, or `u8` (e.g., array indexing, slice bounds, `for` ranges, or typed bindings/parameters).
- **Floating-point literals (`f64`)**:
  - Decimal (`3.14`, `0.0`, `1_000.25`) and scientific notation (`1e-6`, `2.5E+3`).
  - Always typed as IEEE-754 double-precision `f64`.
- **Boolean literals**: `true`, `false`.
- **String literals**: Double-quoted UTF-8 strings (`"hello\n"`) supporting escapes `\n`, `\r`, `\t`, `\\`, `\"`, and `\0`.
- **Byte literals (`u8`)**: Single-quoted ASCII bytes (`b'a'`, `b'\n'`, `b'\r'`, `b'\t'`, `b'\0'`, `b'\\'`, `b'\''`, `b'"'`, `b'\"'`, and hex escapes `b'\xNN'`). Rejects empty, multi-character, non-ASCII, unescaped control, invalid escape, malformed `\x`, and unterminated literals. Strictly typed as `u8` and valid in `const`, runtime expressions, `match` patterns, `for` ranges, and contracts. `rattlec fmt` emits canonical `b'...'` forms (lowercase `\xNN` for non-printable bytes).
- **Keywords**:
  `fn`, `pub`, `mod`, `use`, `const`, `struct`, `enum`, `impl`, `extern`, `let`, `mut`, `if`, `else`, `match`, `while`, `for`, `in`, `break`, `continue`, `return`, `true`, `false`, `as`, `unsafe`, `requires`, `ensures`, `invariant`, `decreases`, `assert`, `assume`, `old`, `forall`.
- **Attributes**: `#[total]` and `#[test]`. Attributes are placed **before** visibility (`pub`) and `fn`:
  ```rust
  #[total]
  pub fn clamp_positive(x: i64) -> i64 {
      if x < 0 { 0 } else { x }
  }
  ```

---

## 2. Types, Layout, Generics, and Constants

### 2.1 Primitive Types

| Type | Stack Slots (8-byte words) | Heap Element Size (`HeapElemKind`) | Description |
|---|---|---|---|
| `i64` | 1 | 8 bytes (`Slots(1)`) | Signed 64-bit integer |
| `i32` | 1 | 4 bytes (`I32`, sign-extended on read) | Signed 32-bit integer |
| `usize` | 1 | 8 bytes (`Slots(1)`) | Unsigned 64-bit integer (indices, lengths; statically `>= 0`) |
| `u32` | 1 | 4 bytes (`U32`, zero-extended on read) | Unsigned 32-bit integer (`0..=4294967295`) |
| `u8` | 1 | 1 byte (`U8`, zero-extended on read) | Unsigned 8-bit integer (`0..=255`) |
| `f64` | 1 | 8 bytes (`Slots(1)`) | Hardware IEEE-754 double-precision float |
| `bool` | 1 | 8 bytes (`Slots(1)`) | Boolean (`false` = `0`, `true` = `1`) |
| `HeapPtr<T>` | 1 | 8 bytes (`Slots(1)`) | Raw typed heap pointer (packed by `T`'s `HeapElemKind`) |
| `str` | 2 | 16 bytes (`Slots(2)`) | UTF-8 string slice fat pointer `(ptr, len)` |
| `()` | 0 | — | Unit type (zero runtime storage) |

Explicit conversions use `as`:
- Integer-to-integer across `i64`, `i32`, `usize`, `u32`, `u8`, `bool`-to-integer, integer-to-`f64`, and `f64`-to-integer are supported.
- **Verification rule**: casting a **signed** integer (`i64`, `i32`) to an **unsigned** integer (`usize`, `u32`, `u8`) generates a static proof obligation that the source value is non-negative (`x >= 0`).
- **Integer arithmetic & overflow semantics**: All 5 integer types (`i64`, `i32`, `usize`, `u32`, `u8`) use deterministic fixed-width **two's-complement wrapping arithmetic** at runtime across ARM64, x86-64, and `-O` constant folding (including `MIN / -1 == MIN` and `MIN % -1 == 0` for signed types; x86-64 guards `idivq` so it never traps with `SIGFPE`). Shift counts are hardware-masked (`mod 64`).
- **Narrow & 64-bit integer verification**: The verifier tracks exact width bounds for all 5 integer types (`u8`: `0..=255`, `u32`: `0..=4294967295`, `i32`: `-2147483648..=2147483647`, `usize`: `0..=18446744073709551615`, `i64`: `-9223372036854775808..=9223372036854775807`). Runtime arithmetic results (`+`, `-`, `*`, `/`, `%`, unary `-`, shifts) and narrowing/sign-changing casts (`usize -> i64`, `u32 -> i32`, `i64 -> i32/u32/u8`, etc.) preserve exact mathematical terms only when provably in range; otherwise they become fresh width-bounded symbolic values. Consequently, `fn increment(x: i64) -> i64 ensures { result > x } { x + 1 }` is rejected unless an overflow-preventing precondition like `requires { x < 9223372036854775807 }` is supplied.
- **Floating-point division**: IEEE-754 `f64` division does **not** emit integer division-by-zero checks or traps.

### 2.2 Compile-Time Constants (`const`)

Top-level constants support `i64`, `i32`, `usize`, `u32`, `u8`, `f64`, and `bool` types with checked constant arithmetic and references to previously defined constants:

```rust
pub const WINDOW: usize = 6;
const DOUBLE_WINDOW: usize = WINDOW * 2;
const TOLERANCE: f64 = 1e-6;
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

### 2.4 References (`&T`, `&mut T`) and Scope-Aware Borrow Checking

- Immutable reference `&T` and mutable reference `&mut T` occupy 1 slot (64-bit pointer).
- Dereference with `*r`; assign through a mutable reference with `*r = val;`.
- Mutable references (`&mut T`, `&mut [T]`) automatically coerce to immutable references (`&T`, `&[T]`) at call sites.
- **Call-site borrow-aliasing check**: rejects passing conflicting borrows of the same root local to a function or method call (e.g., `swap_i64(&mut x, &mut x)` or mixing `&mut arr` and `&arr` in the same call).
- **Lexical scope-aware borrow tracking**: `let r = &x;` and `let r = &mut x;` record active borrows tied to the holder's declaration scope depth (including `Local` alias copies such as `let r2 = r;` and inner-block rebindings like `if cond { r = &y; }`). Conflicting borrows or direct mutations of `x` are rejected while any alias is active, and borrows are automatically released when the holder's scope exits or when rebound within its own scope.
- **Dangling-reference rejection**: returning references or slices to local variables (via `return` or tail expression, including through `let` aliases, `if`, `match`, blocks, or forwarding calls such as `id(&x)` / `first(&local_arr[..])`) is a compile-time error. Reborrowing or subslicing an **input** reference/slice parameter and returning it is permitted because input borrows outlive the callee frame.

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

Enums support unit variants and single-payload variants (`Variant(T)`), occupying `1 + max(payload_slots)` slots (slot `0` is the variant tag; slots `1..` store the payload):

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

### 2.8 Generics and Turbofish Syntax (`<T>`)

Rattle-ARM supports parameterized `struct`, `enum`, `impl`, and `fn` definitions specialized on demand via AST monomorphization (`src/generics.rs`):

```rust
struct Pair<A, B> {
    first: A,
    second: B,
}

impl<A, B> Pair<A, B> {
    #[total]
    fn new(first: A, second: B) -> Pair<A, B> {
        Pair::<A, B> { first: first, second: second }
    }

    #[total]
    fn first_val(&self) -> A {
        self.first
    }
}

fn identity<T>(v: T) -> T {
    v
}

let p = Pair::<i64, f64>::new(identity::<i64>(25), 9.0);
```

- Use explicit turbofish syntax `::<...>` on generic function calls (`identity::<i64>(x)`), generic struct literals (`Pair::<A, B> { ... }`), generic enum variants (`Option::<i64>::Some(1)`), and generic associated calls (`Vec::<Option<i64>>::new()`).
- Inside `match` arms on generic enums, include the concrete or parameterized type arguments (`Option::<T>::Some(v) => v`, `Option::<Option<i64>>::Some(inner) => ...`).
- Built-in `HeapPtr<T>` and generic heap intrinsics preserve their concrete type arguments through monomorphization so `Vec<u8>`, `Vec<i32>`, and `Vec<Pair<i64, f64>>` automatically use packed element sizes.
- Uninstantiated generic templates are stripped prior to type checking and code generation; runaway recursive instantiation is bounded (`MAX_INSTANTIATIONS = 2048`, `MAX_TYPE_DEPTH = 32`).

### 2.9 Slot Layout Summary

| Type | Slots | Representation |
|---|---|---|
| `()` | `0` | No storage |
| `i64`, `i32`, `usize`, `u32`, `u8`, `f64`, `bool`, `&T`, `&mut T`, `HeapPtr<T>` | `1` | 64-bit word (narrow ints masked/extended as needed) |
| `str`, `&[T]`, `&mut [T]` | `2` | Fat pointer `(ptr, len)` |
| `[T; N]` | `N * slots(T)` | Contiguous ascending slots |
| `struct S` | `sum(slots(field))` | Fields at ascending offsets |
| `enum E` | `1 + max(slots(payload))` | Tag in slot `0`, payload in slots `1..` |

---

## 3. Operators and Control Flow

### 3.1 Bindings and Assignments

- Immutable by default: `let x = 10;` or `let x: i32 = 10;`.
- Mutable binding: `let mut acc: f64 = 0.0;`.
- Simple assignment `place = expr;` and compound assignments:
  `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=` (integers; `+=`, `-=`, `*=`, `/=` also work on `f64`).
  (Integer `/=` and `%=` carry the same non-zero divisor verification requirement as `/` and `%`.)

### 3.2 Operator Precedence (Lowest to Highest)

1. `==>` — logical implication (right-associative; **contracts/assertions only**)
2. `||` — short-circuit logical OR
3. `&&` — short-circuit logical AND
4. `==`, `!=`, `<`, `<=`, `>`, `>=` — comparisons (`==`/`!=` on numerics and `bool`; ordering on integers and IEEE-754 `f64`)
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

`match` supports `enum`, `bool`, and integer (`i64`, `i32`, `usize`, `u32`, `u8`) scrutinees, and enforces **compile-time exhaustiveness**:

- **Enums**: must cover every variant (or include a `_` wildcard); duplicate variant arms are rejected. Payload variants must bind their payload (`Grade::Pass(s)` or `OptionUsize::Some(_v)`).
- **`bool`**: must cover both `true` and `false` (or include `_`).
- **Integers**: supports integer patterns (including negative literals like `-1` for signed types) and requires a `_` wildcard arm.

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

Additional invariants may be attached for stronger post-loop proofs (such as quantified array properties):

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
- **`decreases { M }`**: Integer termination measure, proved non-negative (`M >= 0`) on entry and strictly smaller (`0 <= M_call < M_entry`) at every self-recursive call.
- **Numeric invariants & contract arithmetic (`Z`)**:
  - Runtime integer types carry exact width bounds in the verifier: `u8` (`0..=255`), `u32` (`0..=4294967295`), `i32` (`-2147483648..=2147483647`), `usize` (`0..=18446744073709551615`), and `i64` (`-9223372036854775808..=9223372036854775807`).
  - **Specification expressions** (`requires`, `ensures`, `invariant`, `decreases`, `assert`, `assume`) evaluate integer arithmetic and implicit mixed-integer comparisons in **unbounded mathematical integers `Z`**. Explicit `as` casts inside specs wrap when not provably in range. To reason about wrapping runtime arithmetic (e.g., `x + 1`), bind it in code (`let y = x + 1; assert { y > x };`) rather than writing `assert { x + 1 > x };` directly in `Z`.
  - Casting signed (`i64`, `i32`) to unsigned (`usize`, `u32`, `u8`) requires proving `>= 0`; narrowing/sign-changing casts (`usize -> i64`, `u32 -> i32`, etc.) preserve exact values only when provably in the target range.
  - Concrete IEEE-754 `f64` literals fold in arithmetic, negation, and comparisons (e.g., `sqrt(16.0)` satisfies `requires { x >= 0.0 }`); symbolic `f64` comparisons use NaN-safe predicates (`fcmp_<op>(lhs, rhs) != 0`), and `f64` division requires no integer div-by-zero proof.
- **Specification conveniences**:
  - `==>` (logical implication) is available in all contract clauses, `assert`, and `assume`.
  - Runtime I/O and test builtins (`print_*`, `runtime_assert`, `assert_eq_*`, `assert_approx_f64`) are forbidden inside contracts.

### 4.2 Total Functions (`#[total]`)

Marking a function `#[total]` certifies guaranteed termination and absence of traps:
- Every `while` loop inside a `#[total]` function must declare a `decreases { ... }` measure (`for` loops provide one automatically).
- Every self-recursive `#[total]` function must declare a function-level `decreases { ... }` measure.
- All array/slice accesses, sub-slice ranges, integer divisions/remainders, and signed-to-unsigned casts must be statically proved safe.

### 4.3 Static Assertions (`assert { ... };`)

```rust
let tag: u8 = 200;
assert { tag <= 255 };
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
- Every `assume` is printed explicitly in the `rattlec check` / `rattlec build` verification report and recorded in `--emit-cert` JSON certificates (`trusted_assumptions`) for security auditing.

### 4.6 Zero-Overhead Verified Codegen vs. `--unproved`

- **Default (verified) mode**: every statically proved array index, sub-slice range, and integer division/remainder is tagged `proved` in MIR so CFG lowering omits the runtime check completely.
- **`--unproved` mode**: skips the SMT verifier for rapid prototyping. Because checks are not marked proved, CFG lowering inserts runtime bounds checks and slice-range checks (exiting with status code `101` on violation) and integer div-by-zero traps (exiting with status code `102` on violation).

---

## 5. C FFI (`extern "C"`) and Unsafe Heap Intrinsics

### 5.1 Declaring and Calling `extern "C"` Functions

External C functions are declared inside `extern "C" { ... }` blocks:

```rust
extern "C" {
    fn sqrt(x: f64) -> f64;
    fn abs(x: i32) -> i32;
    pub fn my_c_helper(buf: HeapPtr<u8>, len: usize) -> i64
        requires { len > 0 }
        ensures { result >= 0 };
}

fn main() {
    let root = unsafe { sqrt(9.0) };
    let mag: i32 = unsafe { abs(-42) };
    assert_approx_f64(root, 3.0, 1e-6);
    assert_eq_i64(mag as i64, 42);
}
```

Rules:
- Only the `"C"` ABI is supported.
- Place `pub` on individual declarations inside the block, not on `extern "C"` itself.
- `decreases` is forbidden on `extern "C"` declarations; `requires` and `ensures` (with `result` and `old(...)`) are supported.
- **Supported C parameter types (`CArgKind`)**: `i64`, `i32`, `usize`, `u32`, `u8`, `bool`, `f64`, `&T`, `&mut T`, `HeapPtr<T>`. (Pass `str` as two arguments: `str_ptr(s)` and `len(s)`. String literals are emitted with a trailing NUL byte, so `str_ptr("...")` is also safe for C APIs like `strlen`, `puts`, and `strcmp`.)
- **Supported C return types (`CRetKind`)**: `()`, `i64`, `i32`, `usize`, `u32`, `u8`, `bool`, `f64`, `&T`, `&mut T`, `HeapPtr<T>`.
- **Automatic math library linking**: on Linux, `rattlec` links executables with `-lm` automatically (matching macOS `libSystem`), so C `libm` calls such as `sqrt` and `fabs` link out of the box.
- **Mandatory `unsafe`**: calling an `extern "C"` function outside an `unsafe { ... }` block is a compile-time error.
- **Transparent auditing**: at every call site the verifier proves `requires`, havocs any `&mut` reference arguments, assumes `ensures`, and records the deduplicated function name in `VerificationReport` (`! FFI call (extern "C", trusted ABI): <name>`), LSP hover diagnostics, and JSON verification certificates (`summary.ffi_calls_count` and per-function `ffi_calls`).

### 5.2 Unsafe Heap & Raw String Intrinsics

These 9 intrinsics power `std::vec`, `std::string`, `std::map`, `std::env`, `std::io`, `std::fs`, and `std::net`, and are **strictly gated inside `unsafe { ... }` blocks**:

| Intrinsic | Signature | Notes |
|---|---|---|
| `heap_alloc::<T>(count)` | `(usize) -> HeapPtr<T>` | Explicit type arg required; allocates `count * size(T)` bytes (zero-initialized via `calloc`; exits `104` on OOM) |
| `heap_realloc::<T>(ptr, new_count)` | `(HeapPtr<T>, usize) -> HeapPtr<T>` | Type arg optional if inferred from `ptr`; reallocates buffer (exits `104` on OOM) |
| `heap_free::<T>(ptr)` | `(HeapPtr<T>) -> ()` | Type arg optional if inferred from `ptr`; releases allocation |
| `heap_read::<T>(ptr, index)` | `(HeapPtr<T>, usize) -> T` | Type arg optional; reads packed element at `ptr + index * size(T)` |
| `heap_write::<T>(ptr, index, val)` | `(HeapPtr<T>, usize, T) -> ()` | Type arg optional; writes packed element at `ptr + index * size(T)` |
| `heap_null::<T>()` | `() -> HeapPtr<T>` | Explicit type arg required; returns null pointer (`0`) |
| `heap_is_null::<T>(ptr)` | `(HeapPtr<T>) -> bool` | Type arg optional; returns `ptr == 0` |
| `str_ptr(s)` | `(str) -> HeapPtr<u8>` | Extracts data pointer from a `str` fat pointer (string literals include a trailing NUL byte in `.rodata` / `__TEXT,__const`, keeping `len(s)` unchanged) |
| `str_from_raw(ptr, len)` | `(HeapPtr<u8>, usize) -> str` | Constructs a `str` fat pointer `(ptr, len)` |

---

## 6. Modules, Packages, and Standard Library

### 6.1 Module Declarations (`mod`) and Visibility (`pub`)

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

### 6.2 Imports (`use`)

```rust
use algo::*;                       // wildcard import of all `pub` items in `algo`
use std::option::{Option, Result}; // selective item imports
use std::math::clamp_i64 as clamp; // aliased import
use std::mem;                      // module import (call as `mem::swap_i64(...)`)
```

### 6.3 Package Manifest (`rattle.toml`)

A Rattle-ARM package places a `rattle.toml` manifest at the project root:

```toml
[package]
name = "verified_pkg"
version = "0.3.0"
entry = "src/main.rt"
opt = true
```

- `name`: package name (default binary output name for `rattlec build`).
- `version`: semantic version string.
- `entry`: path to the root `.rt` entry file, relative to `rattle.toml`.
- `opt`: when `true`, enables CFG MIR optimizations automatically without passing `--opt`.

When you run `rattlec check`, `rattlec build`, `rattlec run`, `rattlec test`, or `rattlec fmt` with no file argument (or pass a directory path containing `rattle.toml`), `rattlec` automatically discovers `rattle.toml` in the current or ancestor directory.

### 6.4 Embedded Standard Library (`std::*` — All 13 Modules)

Rattle-ARM bundles 13 embedded standard library modules written in `.rt` itself—every imported `std::*` module is parsed, monomorphized, type-checked, and verified alongside your program.

#### `std::option`
- `pub enum OptionI64 { None, Some(i64) }` — `is_some(&self) -> bool`, `unwrap_or(&self, fallback: i64) -> i64`
- `pub enum OptionUsize { None, Some(usize) }` — `is_some(&self) -> bool`, `unwrap_or(&self, fallback: usize) -> usize`
- `pub enum Option<T> { None, Some(T) }` — `is_some(&self) -> bool`, `is_none(&self) -> bool`, `unwrap_or(&self, fallback: T) -> T`
- `pub enum Result<T, E> { Ok(T), Err(E) }` — `is_ok(&self) -> bool`, `is_err(&self) -> bool`, `unwrap_or(&self, fallback: T) -> T`

#### `std::math`
| Function | Signature & Contracts |
|---|---|
| `abs_i64` | `#[total] pub fn abs_i64(x: i64) -> i64` — `requires { x > -9223372036854775808 }`, `ensures { result >= 0 }`, `ensures { x >= 0 ==> result == x }`, `ensures { x < 0 ==> result == -x }` |
| `min_i64` | `#[total] pub fn min_i64(a: i64, b: i64) -> i64` — `ensures { result <= a && result <= b }`, `ensures { result == a \|\| result == b }` |
| `max_i64` | `#[total] pub fn max_i64(a: i64, b: i64) -> i64` — `ensures { result >= a && result >= b }`, `ensures { result == a \|\| result == b }` |
| `clamp_i64` | `#[total] pub fn clamp_i64(x: i64, lo: i64, hi: i64) -> i64` — `requires { lo <= hi }`, `ensures { result >= lo && result <= hi }` |
| `min_usize` | `#[total] pub fn min_usize(a: usize, b: usize) -> usize` — `ensures { result <= a && result <= b }` |
| `max_usize` | `#[total] pub fn max_usize(a: usize, b: usize) -> usize` — `ensures { result >= a && result >= b }` |
| `checked_div_i64` | `#[total] pub fn checked_div_i64(a: i64, b: i64) -> OptionI64` — returns `OptionI64::None` when `b == 0` or `(a == -9223372036854775808 && b == -1)` |
| `checked_add_i64` | `#[total] pub fn checked_add_i64(a: i64, b: i64) -> OptionI64` — exact `ensures` over `i64` range |
| `checked_sub_i64` | `#[total] pub fn checked_sub_i64(a: i64, b: i64) -> OptionI64` — exact `ensures` over `i64` range |
| `checked_mul_i64` | `#[total] pub fn checked_mul_i64(a: i64, b: i64) -> OptionI64` — overflow-checked across all sign quadrants (including `i64::MIN * -1`), `ensures` for zero operands |
| `saturating_add_i64` | `#[total] pub fn saturating_add_i64(a: i64, b: i64) -> i64` — clamps to `[i64::MIN, i64::MAX]` with exact `ensures` |
| `saturating_sub_i64` | `#[total] pub fn saturating_sub_i64(a: i64, b: i64) -> i64` — clamps to `[i64::MIN, i64::MAX]` with exact `ensures` |
| `checked_add_usize` | `#[total] pub fn checked_add_usize(a: usize, b: usize) -> OptionUsize` — exact `ensures` over `u64` range |
| `checked_sub_usize` | `#[total] pub fn checked_sub_usize(a: usize, b: usize) -> OptionUsize` — exact `ensures` (`None` when `a < b`) |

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

> **Tip**: Both `std::math` and `std::slice` export `min_i64` and `max_i64`. Use selective imports or module-qualified calls (`math::min_i64`) when using both modules together.

#### `std::vec`
Growable heap array `pub struct Vec<T>` with proved length contracts (explicit manual release via `.free()`):
- `Vec::<T>::new() -> Vec<T>` — `ensures { result.len == 0 }`
- `Vec::<T>::with_capacity(cap: usize) -> Vec<T>` — `ensures { result.len == 0 }`
- `#[total] len(&self) -> usize` — `ensures { result == self.len }`
- `#[total] cap(&self) -> usize` — `ensures { result == self.cap }`
- `#[total] is_empty(&self) -> bool` — `ensures { result == (self.len == 0) }`
- `push(&mut self, val: T)` — `ensures { old(self.len) < 18446744073709551615 ==> self.len == old(self.len) + 1 }`
- `pop(&mut self) -> Option<T>` — `ensures { (old(self.len) == 0 ==> self.len == 0) && (old(self.len) > 0 ==> self.len == old(self.len) - 1) }`
- `#[total] at(&self, index: usize) -> T` — `requires { index < self.len }`
- `#[total] set(&mut self, index: usize, val: T)` — `requires { index < self.len }`, `ensures { self.len == old(self.len) }`
- `#[total] clear(&mut self)` — `ensures { self.len == 0 }`
- `free(&mut self)` — `ensures { self.len == 0 }`
- `Vec::from_raw_parts(ptr: HeapPtr<T>, len: usize, cap: usize) -> Vec<T>` — `requires { len <= cap }`, `ensures { result.len == len && result.cap == cap }`
- `#[total] as_ptr(&self) -> HeapPtr<T>`

#### `std::string`
Growable UTF-8 buffer `pub struct String` with proved length contracts (explicit manual release via `.free()`):
- `String::new() -> String` — `ensures { result.len == 0 }`
- `String::with_capacity(cap: usize) -> String` — `ensures { result.len == 0 }`
- `String::from_raw_parts(ptr: HeapPtr<u8>, len: usize, cap: usize) -> String` — `ensures { result.len == len }`
- `String::from_str(s: str) -> String` — `ensures { result.len == len(s) }`
- `#[total] len(&self) -> usize` — `ensures { result == self.len }`
- `#[total] is_empty(&self) -> bool` — `ensures { result == (self.len == 0) }`
- `push_byte(&mut self, b: u8)` — `ensures { old(self.len) < 18446744073709551615 ==> self.len == old(self.len) + 1 }`
- `push_str(&mut self, s: str)` — `ensures { old(self.len) <= 18446744073709551615 - len(s) ==> self.len == old(self.len) + len(s) }`
- `push_i64(&mut self, v: i64)`
- `push_usize(&mut self, v: usize)`
- `#[total] byte_at(&self, i: usize) -> u8` — `requires { i < self.len }`
- `as_str(&self) -> str`, `eq_str(&self, other: str) -> bool`, `hash(&self) -> usize` (FNV-1a)
- `#[total] starts_with(&self, prefix: str) -> bool`, `#[total] ends_with(&self, suffix: str) -> bool`, `#[total] find_byte(&self, b: u8) -> OptionUsize`
- `#[total] clear(&mut self)` — `ensures { self.len == 0 }`
- `free(&mut self)` — `ensures { self.len == 0 }`
- `#[total] str_byte_at(s: str, i: usize) -> u8` — `requires { i < len(s) }` (safe byte indexing into `str`)
- `str_eq(a: str, b: str) -> bool`
- `#[total] parse_i64(s: str) -> OptionI64` — optional leading `+`/`-`, rejects empty/whitespace/non-digits/overflow outside `[i64::MIN, i64::MAX]`
- `#[total] parse_usize(s: str) -> OptionUsize` — strict ASCII digits only (rejects empty/whitespace/`+`/`-`/overflow above `u64::MAX`)

#### `std::map`
Open-addressing hash tables with tombstone reuse, automatic rehashing, and proved length contracts (explicit manual release via `.free()`):
- `pub struct HashMapI64<V>` (bijective SplitMix64 hash, handles `i64::MIN`):
  - `new() -> HashMapI64<V>` (`ensures { result.len == 0 }`)
  - `#[total] len(&self) -> usize` (`ensures { result == self.len }`), `#[total] is_empty(&self) -> bool` (`ensures { result == (self.len == 0) }`)
  - `insert(&mut self, key: i64, val: V)`, `get(&self, key: i64) -> Option<V>`, `contains(&self, key: i64) -> bool`, `remove(&mut self, key: i64) -> bool`
  - `free(&mut self)` (`ensures { self.len == 0 }`)
- `pub struct StrMap<V>` (owned `String` keys, freed automatically on `remove` and `free`):
  - `new() -> StrMap<V>` (`ensures { result.len == 0 }`)
  - `#[total] len(&self) -> usize` (`ensures { result == self.len }`), `#[total] is_empty(&self) -> bool` (`ensures { result == (self.len == 0) }`)
  - `insert(&mut self, key: str, val: V)`, `get(&self, key: str) -> Option<V>`, `contains(&self, key: str) -> bool`, `remove(&mut self, key: str) -> bool`
  - `free(&mut self)` (`ensures { self.len == 0 }`)

#### `std::env`
Process CLI arguments (initialized via `__rt_init_args(argc, argv)` in C `main` on all 4 targets) and environment variables:
- `args_count() -> usize`
- `arg_at(i: usize) -> String`
- `get_var(key: str) -> Option<String>` / `var(name: str) -> Option<String>` (distinguishes unset `None` vs. empty `Some("")`)

#### `std::io`
- `eprint_str(s: str)` — writes UTF-8 bytes to `stderr`
- `eprintln_str(s: str)` — writes UTF-8 bytes + newline to `stderr`
- `read_line() -> String` — reads one line from `stdin` in 4096-byte chunks (strips trailing `\n` / `\r\n`)

#### `std::fs`
Durable POSIX file operations (`write_*` and `append_*` verify `fwrite`, `fflush`, `fsync`, and `fclose`; empty writes create/truncate safely):
- `write_string(path: str, content: str) -> bool`
- `append_string(path: str, content: str) -> bool`
- `write_bytes(path: str, data: &Vec<u8>) -> bool`
- `append_bytes(path: str, data: &Vec<u8>) -> bool`
- `read_to_string(path: str) -> Option<String>` (zero-copy ownership transfer into `String::from_raw_parts`)
- `read_bytes(path: str) -> Option<Vec<u8>>` (zero-copy ownership transfer into `Vec::from_raw_parts`; returns `Some(empty Vec)` for existing 0-byte files and `None` when missing)
- `exists(path: str) -> bool`
- `remove_file(path: str) -> bool`
- `rename(from: str, to: str) -> bool` (atomic POSIX `rename(2)`)

#### `std::net`
POSIX IPv4 TCP networking (`"localhost"` maps to `"127.0.0.1"`; `SO_NOSIGPIPE` on macOS / `MSG_NOSIGNAL` on Linux):
- `pub struct TcpListener`:
  - `TcpListener::bind(host: str, port: i64) -> Option<TcpListener>` (pass `port = 0` for an ephemeral port; `listen` backlog `128`)
  - `local_port(&self) -> i64`
  - `set_accept_timeout_ms(&mut self, ms: i64) -> bool` (POSIX `poll(2)` before `accept`; `0` clears, `< 0` returns `false`)
  - `accept(&self) -> Option<TcpStream>` (returns `None` on error or accept timeout)
  - `close(&mut self)` (idempotent)
- `pub struct TcpStream`:
  - `TcpStream::connect(host: str, port: i64) -> Option<TcpStream>`
  - `set_read_timeout_ms(&self, ms: i64) -> bool` / `set_write_timeout_ms(&self, ms: i64) -> bool`
  - `write_str(&self, data: str) -> i64` / `write_bytes(&self, data: &Vec<u8>) -> i64` (bytes written, or `-1` on error)
  - `read_string(&self, max_bytes: usize) -> String`
  - `read_bytes(&self, max_bytes: usize) -> Option<Vec<u8>>` (`Some(empty Vec)` on clean EOF or `max_bytes == 0`; `None` on timeout or error)
  - `close(&mut self)` (idempotent)

#### `std::process`
- `exit(code: i32)` (terminates the process immediately with `code`; carries `ensures { false }` so callers can rely on unreachable paths after `exit(...)` during verification)

#### `std::time`
- `monotonic_ms() -> i64` — monotonic timestamp in milliseconds (`clock_gettime(CLOCK_MONOTONIC, ...)`)
- `sleep_ms(ms: i64)` — sleeps at least `ms` milliseconds (`nanosleep` with `EINTR` retry; safe no-op for `ms <= 0`)

### 6.5 Built-in I/O and Container Intrinsics

Always available in every module without `use`:
- `len(container) -> usize` (arrays, `&[T; N]`, slices, `str`)
- `print_i64(x: i64)`, `println_i64(x: i64)`
- `print_usize(x: usize)`, `println_usize(x: usize)`
- `print_f64(x: f64)`, `println_f64(x: f64)` (formatted via `%.6g`)
- `print_bool(x: bool)`, `println_bool(x: bool)`
- `print_str(s: str)`, `println_str(s: str)`

### 6.6 Runtime Exit Codes

| Exit Code | Meaning |
|---|---|
| `0` | Normal termination |
| `101` | Runtime bounds check or slice-range check panic (in `--unproved` mode) |
| `102` | Runtime integer division/remainder-by-zero panic (in `--unproved` mode) |
| `103` | Runtime test/assertion failure (`runtime_assert`, `assert_eq_*`, `assert_approx_f64`) |
| `104` | Out-of-memory panic in `__rt_alloc` / `__rt_realloc` |

---

## 7. Built-in Testing

Rattle-ARM includes a native test runner built directly into `rattlec`.

### 7.1 Writing Tests (`#[test]`)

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
    assert_approx_f64(3.0, 3.0000001, 1e-5);
}
```

### 7.2 Runtime Test Assertions vs. Static `assert`

| Construct | Checked When | Purpose |
|---|---|---|
| `assert { P };` | **Compile time** (SMT verifier) | Formally proves property `P` for all inputs; emits zero runtime code |
| `runtime_assert(cond)` | **Runtime** (exit `103` on `false`) | Asserts concrete runtime boolean condition |
| `assert_eq_i64(a, b)` | **Runtime** (exit `103` if `a != b`) | Asserts equality of two `i64` values |
| `assert_eq_usize(a, b)` | **Runtime** (exit `103` if `a != b`) | Asserts equality of two `usize` values |
| `assert_eq_bool(a, b)` | **Runtime** (exit `103` if `a != b`) | Asserts equality of two `bool` values |
| `assert_approx_f64(a, b, eps)` | **Runtime** (exit `103` if `!(a - b <= eps && b - a <= eps)`) | Asserts approximate equality of IEEE-754 `f64` values within `eps` |

### 7.3 Running Tests (`rattlec test`)

```bash
# Run all #[test] functions in a package (discovers rattle.toml)
rattlec test examples/verified_pkg

# Run with optimization and verbose verification report
rattlec test examples/verified_pkg --opt --verbose

# Run tests matching a substring filter
rattlec test examples/verified_pkg --filter binary_search

# Run tests inside a single module file directly
rattlec test examples/verified_pkg/src/algo.rt
```

---

## 8. CLI Reference (`rattlec`)

### 8.1 Subcommands

| Command | Synopsis | Description |
|---|---|---|
| `new` | `rattlec new <name>` | Scaffold a new package (`rattle.toml` + `src/main.rt` + starter `#[test]`) |
| `check` | `rattlec check [<file.rt\|dir>] [--unproved] [--emit-cert <json>]` | Resolve modules, monomorphize, type-check, and run formal verification without codegen |
| `build` | `rattlec build [<file.rt\|dir>] [-o <out>] [--target <triple>] [--obj] [--no-main] [-O\|--opt\|--release] [--unproved] [--emit-cert <json>]` | Verify, lower to CFG, emit native assembly, and link an executable with the C99 runtime (or `.o` with `--obj`) |
| `run` | `rattlec run [<file.rt\|dir>] [-O\|--opt\|--release] [--unproved] [-v\|--verbose]` | Compile to a temporary native executable for the host and run it |
| `test` | `rattlec test [<file.rt\|dir>] [--filter <pattern>] [-O\|--opt\|--release] [--unproved] [-v\|--verbose]` | Verify and run `#[test]` functions natively (optionally filtered by substring) |
| `fmt` | `rattlec fmt [<files.rt>...] [--check]` | Format `.rt` source files in place (or verify formatting in CI with `--check`, exiting `1` if unformatted). Discovers `src/**/*.rt` automatically inside a `rattle.toml` project |
| `lsp` | `rattlec lsp` | Start the Language Server Protocol server over stdio (JSON-RPC) for live editor diagnostics, hover (with FFI counts), document symbols, cross-module go-to-definition, and context-aware completions (`.`, `::`, keywords, `std::*`) |
| `emit-mir` | `rattlec emit-mir [<file.rt\|dir>] [-O\|--opt] [--unproved]` | Print lowered (and optionally optimized) linear CFG MIR to stdout |
| `emit-asm` | `rattlec emit-asm [<file.rt\|dir>] [--target <triple>] [-O\|--opt] [--unproved]` | Print generated ARM64 or x86-64 assembly to stdout |
| `targets` | `rattlec targets` | Print the detected host target and all supported target triples |
| `version` | `rattlec --version` / `-V` / `version` | Print `rattlec` version |
| `help` | `rattlec --help` / `-h` / `help` | Print CLI usage summary |

### 8.2 Key Flags

- **`-O` / `--opt` / `--release`**: Enables CFG MIR optimization passes (constant folding, copy/dead-code elimination, CFG cleanup) prior to assembly emission. Automatically enabled when `opt = true` is set in `rattle.toml`.
- **`--emit-cert <path.json>`**: Writes a machine-readable JSON verification certificate (`schema_version: "1.1"`) on `check` or `build`, recording `source_fnv1a64`, `target`, `verification_mode` (`"verified"` | `"unproved"`), `arithmetic_semantics` (`"wrapping"`), `verified`, `status` (`"proved"` | `"proved_with_assumptions"` | `"runtime_checked"` | `"unprovable"`), `summary` (`obligations_proved`, `bounds_checks_eliminated`, `div_checks_eliminated`, `trusted_assumptions_count`, `user_unsafe_blocks_count`, `ffi_calls_count`), and per-function `status`, `unsafe_blocks`, `trusted_assumptions`, and `ffi_calls` arrays. Non-`std::*` `unsafe` blocks and unchecked `extern "C"` `ensures` contracts report `"proved_with_assumptions"`. Failed verification still exits `1` and writes `status: "unprovable"` with `error`.
- **`--target <triple>`**: Selects the output architecture/OS ABI for `build` and `emit-asm`:
  - `aarch64-apple-darwin` — macOS ARM64 (Apple Silicon, Mach-O)
  - `aarch64-unknown-linux-gnu` — Linux ARM64 (ELF)
  - `x86_64-apple-darwin` — macOS x86-64 (Mach-O)
  - `x86_64-unknown-linux-gnu` — Linux x86-64 (ELF)
- **`--obj`**: With `build`, assembles an object file (`.o`) instead of linking an executable (ideal for cross-compiling across architectures/OSes).
- **`--no-main`**: With `build --obj` or `emit-asm`, omits emitting C `main` and `__rt_init_args` so the object links cleanly into an external C driver (Rattle functions are exported as `rt_fn_<name>`).
- **`--unproved`**: Skips the formal verifier and retains runtime bounds, slice-range, and integer division-by-zero traps.
- **`-o` / `--output <path>`**: Sets the output executable or object file path for `build`.
- **`-v` / `--verbose`**: Prints the full verification summary (including any audited `unsafe { assume }` and `extern "C"` FFI calls) to stderr during `run` and `test`.
- **`--check`**: With `fmt`, checks formatting without modifying files (returns exit code `1` if any file needs formatting).

### 8.3 Common Workflows

```bash
# 1. Run the flagship v0.3.0 systems demo and emit its JSON verification certificate
rattlec run --verbose -O examples/systems_demo.rt
rattlec check examples/systems_demo.rt --emit-cert systems_demo.cert.json

# 2. Create and test a brand-new verified project
rattlec new my_app && cd my_app
rattlec test
rattlec run --verbose

# 3. Build an optimized native binary
rattlec build examples/verified_pkg --opt -o verified_pkg

# 4. Inspect optimized MIR or cross-target ARM64/x86-64 assembly
rattlec emit-mir examples/verified_pkg --opt
rattlec emit-asm examples/systems_demo.rt --opt --target x86_64-unknown-linux-gnu

# 5. Check formatting in CI
rattlec fmt --check examples/systems_demo.rt examples/verified_pkg/src/algo.rt examples/verified_pkg/src/main.rt
```
