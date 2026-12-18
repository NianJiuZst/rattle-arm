# Rattle-ARM Architecture (v0.3.0)

## Compilation Pipeline

```text
  .rt Source (+ rattle.toml, mod/use, embedded std::*)
      │
      ▼
  [lexer.rs / parser.rs]     Recursive-descent + Pratt parser -> AST
      │                      (generics, float literals, extern "C", contracts)
      ▼
  [module.rs]                Multi-file resolution, pub visibility, cycle checks,
      │                      embedded std::* loading (11 modules)
      ▼
  [generics.rs]              Demand-driven worklist AST monomorphization
      │                      (mangles concrete types; keeps HeapPtr<T> & heap intrinsics)
      ▼
  [typeck.rs]                Types (u8/i32/u32/i64/usize/f64/HeapPtr<T>), extern "C" ABI checks,
      │                      scope-aware borrow & dangling-ref checks, #[total] -> Structured MIR
      ▼
  [verifier.rs + solver.rs]  Hoare-logic VCGen + Mini-SMT solver (skipped if --unproved)
      │                      Width invariants, signed->unsigned cast proofs, forall quantifiers,
      │                      ExternCall contract checks & ffi_calls auditing
      ▼
  [mir.rs :: lower_to_cfg]   Lowers MIR to linear BasicBlock CFG;
      │                      omits runtime checks where `*_proved == true`,
      │                      lowers f64 / NarrowInt / Cast / Heap* / ExternCall / AssertApproxF64
      ▼
  [opt.rs]                   Optional (-O / --opt / --release) CFG optimizer:
      │                      const fold, copy prop, dead pure temp DCE, block compaction
      ▼
  [codegen/aarch64.rs]       Native ARM64 (Mach-O & ELF) assembly
  [codegen/x86_64.rs]        Native x86-64 (Mach-O & ELF) assembly
      │
      ▼
  [codegen/linker.rs]        System `clang -std=c99` assembles/links assembly with
   + [codegen/runtime_c.rs]  embedded minimal C99 POSIX runtime (or .o with --obj)
```

Supporting developer toolchain modules: `project.rs` (`rattle.toml` discovery & `new` scaffolding), `fmt.rs` (canonical AST formatter), `cert.rs` (JSON verification certificate renderer), and `lsp.rs` (zero-dependency stdio JSON-RPC Language Server).

---

## Monomorphization Pass (`src/generics.rs`)

Runs immediately after `module::resolve_program` and before `typeck::check_and_lower`:
- Programs with no user-defined generic items short-circuit and bypass rewriting.
- Uses a demand-driven worklist fixed-point loop to specialize generic `struct`, `enum`, `impl`, and `fn` definitions into concrete AST items, stripping all uninstantiated generic templates from the output `Program`.
- Deterministic name mangling via `mangle_name` / `mangle_type`:
  - `Option<i64>` -> `Option__i64`
  - `Pair<i64, bool>` -> `Pair__i64__bool`
  - `Vec<Option<i64>>` -> `Vec__Option__i64`
  - `HeapPtr<u8>` -> `heapptr_u8`
- Preserves built-in `HeapPtr<T>` and the 7 generic heap intrinsics (`heap_alloc`, `heap_realloc`, `heap_free`, `heap_read`, `heap_write`, `heap_null`, `heap_is_null`) with monomorphized type arguments for downstream lowering.
- Guards against runaway recursion with `MAX_INSTANTIATIONS = 2048` and `MAX_TYPE_DEPTH = 32`.

---

## Slot-Based Stack Layout & Packed Heap Layout (`HeapElemKind`)

### Stack Frame Layout (8-byte Slots)

All stack/register values occupy an exact integer number of 8-byte aligned **slots**:

| Type | Slots | Representation |
|---|---|---|
| `()` | `0` | No storage |
| `i64`, `i32`, `usize`, `u32`, `u8`, `f64`, `bool`, `&T`, `&mut T`, `HeapPtr<T>` | `1` | 64-bit word (narrow ints truncated/extended via `NarrowInt`) |
| `&[T]`, `&mut [T]`, `str` | `2` | Fat pointer `(ptr, len)` |
| `[T; N]` | `N * slots(T)` | Contiguous ascending memory slots |
| `struct S` | `sum(slots(field))` | Fields laid out at ascending offsets |
| `enum E` | `1 + max(slots(payload))` | Tag in slot `0`, payload in slots `1..` |

Within every function stack frame, slot `s` lives at `fp - frame_bytes + s * 8` (ascending address order), ensuring `&arr[0]` points to slot `0` and `&arr[i]` is always `base + i * elem_slots * 8`.

### Packed Heap Element Layout (`HeapElemKind`)

Heap buffers managed through `HeapPtr<T>` use compact C-compatible element strides rather than always padding to 8 bytes:

| `HeapElemKind` | Element Size | Load Extension | Use Case |
|---|---|---|---|
| `U8` | `1` byte | Zero-extended | `String`, byte buffers, `str` interop (`uint8_t*`), map state arrays |
| `I32` | `4` bytes | Sign-extended | Packed `int32_t*` arrays & C FFI |
| `U32` | `4` bytes | Zero-extended | Packed `uint32_t*` arrays & C FFI |
| `Slots(n)` | `n * 8` bytes | 8-byte word copies | `i64`, `usize`, `f64`, `bool`, pointers, structs, enums (e.g., `Vec<Option<i64>>`) |

`HeapAlloc`/`HeapRealloc`/`HeapFree` call `__rt_alloc`/`__rt_realloc`/`__rt_free` with `count * elem.byte_size()`. `HeapNull` lowers to `ConstU64(0)`, `HeapIsNull` to `Binary(Eq, ptr, 0)`, `StrPtr` to `SlicePtr`, and `StrFromRaw` to `MakeSlice`.

---

## Scope-Aware Borrow & Dangling-Reference Checking (`src/typeck.rs`)

- **Dangling-reference rejection**: `check_no_dangling_return` rejects returning references or slices rooted in local variables (via `return` or tail expression, including through `let` aliases, `if`, `match`, blocks, and `Ref`/`SliceRef` arguments passed through `Call` / `ExternCall`). Input reference/slice parameters carry an empty origin marker indicating they outlive the callee frame and may be safely reborrowed or subsliced and returned.
- **Lexical active borrows**: `let r = &x;` and `let r = &mut x;` push active borrows tagged with the holder's declaration scope depth (tracking `Local` alias copies such as `let r2 = r;`). Conflicting borrows or assignments to `x` are rejected while active; exiting a block drops borrows at `scope_depth >= depth`, and rebinding `r = &y;` updates `r`'s active borrows when performed in `r`'s own scope (while keeping inner-block rebinds alive until `r` exits scope).
- **Call-site aliasing**: Rejects passing conflicting borrows of the same root local to a single call (e.g., two `&mut x` or `&mut arr` + `&arr`).

---

## Hardware IEEE-754 `f64`, Numeric Widths & CFG Optimizer

### MIR & Codegen Lowering
- **`ConstF64 { dst, val_bits: u64 }`**: Stores raw IEEE-754 bit pattern in a 1-slot local without placing it into integer constant tables.
- **`BinaryF64` / `UnaryF64`**:
  - **ARM64**: `fadd`/`fsub`/`fmul`/`fdiv`, `fneg`, `fcmp` + condition flags (`eq`, `ne`, `mi`, `ls`, `gt`, `ge`).
  - **x86-64**: SSE2 scalar double ops, sign-bit XOR for negation, `ucomisd` with explicit parity-flag (`PF`) handling for `==`/`!=` (NaN-safe) and operand-swapped `seta`/`setae` for `<`/`<=`.
- **`Cast { dst, src, from: NumKind, to: NumKind }`**:
  - **ARM64**: `scvtf`, `ucvtf`, `fcvtzs`, `fcvtzu`.
  - **x86-64**: full-range `u64 <-> f64` conversion branches (including NaN and negative floats converting to `0`).
- **`NarrowInt { dst, src, bits: u8, signed: bool }`**: Truncates and sign- or zero-extends after narrow integer binary/unary ops (`u8`, `i32`, `u32`).
- **`AssertApproxF64`**: Already lowered in `lower_to_cfg` to `(a - b <= eps) && (b - a <= eps)` followed by `AssertTrap` with exact source line numbers; backends only emit `__rt_print_f64(double v, int64_t nl)` for `PrintF64`/`PrintlnF64`.

### Optimizer (`src/opt.rs`)
- Keeps `ConstF64` bits strictly separate from integer `known_const` tracking.
- Folds identity `Cast` to `Copy` and folds constant non-float `Cast` and `NarrowInt`.
- Treats `ExternCall`, `HeapAlloc`, `HeapRealloc`, `HeapFree`, and `HeapWrite` as side-effecting (clears block state, never dead-code-eliminated); keeps `HeapRead` non-DCE and accurately tracks multi-slot reads/writes.

---

## Verification Semantics & Auditing (`src/verifier.rs`, `src/solver.rs`, `src/cert.rs`)

- **Preconditions (`requires`)**: Assumed on function entry; proved by callers at every call site.
- **Postconditions (`ensures`)**: Proved on every reachable return path; assumed by callers after the call. `old(expr)` evaluates `expr` in the entry snapshot.
- **Loops (`while` / `for`)**: Verified inductively via Hoare logic (prove entry invariant, havoc modified locals preserving type bounds, assume `invariant && cond`, verify body, preserve invariant, strictly decrease `decreases >= 0`). `for i in lo..hi` injects range invariant and `decreases { hi - i }` automatically.
- **Recursion (`#[total]`)**: Rejects calling non-`#[total]` functions and computes Tarjan SCCs over the executable call graph; every function in any self- or mutually recursive SCC containing a `#[total]` function must declare matching-arity `decreases` measures, and every in-SCC call edge proves `0 <= callee_decreases < caller_decreases`.
- **Quantifiers (`forall`)**: Bounded universal quantifiers over `lo..hi` discharged via Skolemization and trigger instantiation on concrete array/slice accesses.
- **Integer width invariants, wrapping semantics & casts**: All 5 integer types use deterministic two's-complement wrapping semantics at runtime (ARM64 `sdiv`/`msub` and guarded x86-64 `idivq` both return `MIN` / `0` on `i64::MIN / -1` and `% -1`; `opt.rs` folds identically). Injects deduplicated width bounds for `U8` (`0..=255`), `U32` (`0..=4294967295`), `I32` (`-2147483648..=2147483647`), `Usize` (`0..=18446744073709551615`), and `I64` (`-9223372036854775808..=9223372036854775807`) into fresh symbolic values, type invariants, and array/slice element reads (`term_to_symval`). Enforces `>= 0` on signed (`i64`/`i32`) to unsigned (`usize`/`u32`/`u8`) casts. `narrow_int_result` preserves exact terms across all 5 integer widths only when provably in range and otherwise allocates a fresh width-bounded term. Specification expressions evaluate in mathematical `Z` (implicit mixed-int promotions in `typeck.rs` do not emit truncating `Cast` nodes; explicit `as` casts in specs wrap via `Uninterp` when not provably in range). `Term::{add,sub,neg,mul,div,rem}` in `solver.rs` use checked `i128` folding to prevent silent saturation.
- **Floats & heap pointers**: Represented as `SymVal::Float(String)` and `SymVal::HeapPtr(Term)`. Concrete `f64` arithmetic, negation, and IEEE-754 comparisons constant-fold directly; symbolic comparisons emit NaN-safe `fcmp_<op>(lhs, rhs) != 0` guards; branch-merged floats allocate distinct `f64_ite_<hash>` symbols. Skips integer div-by-zero checks on `f64`. `StrFromRaw` preserves length symbolically.
- **`ExternCall` verification & auditing**: Proves `requires` (with `Local(i)` referencing 0-based parameter `i`), havocs `&mut` reference args, assumes `ensures` (supporting `ResultVal` and `old(...)`), records unchecked non-`std::*` `ensures` contracts in `FnVerifySummary::trusted_assumptions`, records deduplicated callee names in `FnVerifySummary::ffi_calls`, and prints `! FFI call (extern "C", trusted ABI): <name>` in `VerificationReport::render()`.
- **Trusted assumptions (`unsafe { assume { P }; }`) & `unsafe` block auditing**: Only accepted inside `unsafe` blocks, listed verbatim in `VerificationReport`, and every function counts `unsafe_blocks` (non-`std::*` `unsafe` blocks are flagged in `VerificationReport` and downgrade certificate status to `"proved_with_assumptions"`).
- **JSON Verification Certificates (`src/cert.rs`)**: `--emit-cert <path.json>` emits `schema_version: "1.1"` containing `source_fnv1a64`, `target`, `verification_mode` (`"verified"` | `"unproved"`), `arithmetic_semantics` (`"wrapping"`), `verified`, `status` (`"proved"` | `"proved_with_assumptions"` | `"runtime_checked"` | `"unprovable"`), `summary` (`obligations_proved`, `bounds_checks_eliminated`, `div_checks_eliminated`, `trusted_assumptions_count`, `user_unsafe_blocks_count`, `ffi_calls_count`), and per-function `status`, `unsafe_blocks`, `trusted_assumptions`, and `ffi_calls` arrays. Non-`std::*` `unsafe` blocks or unchecked `extern "C"` `ensures` contracts yield `"proved_with_assumptions"`. On verifier failure it still exits `1` while emitting `status: "unprovable"` and `error`.

---

## Calling Conventions

### Internal Functions (Slot-Based)
- **Return values**:
  - `0` slots: none
  - `1` slot: `x0` (ARM64) / `%rax` (x86-64)
  - `2` slots: `(x0, x1)` (ARM64) / `(%rax, %rdx)` (x86-64)
  - `> 2` slots: caller passes destination buffer pointer as hidden first parameter (`sret`)
- **Arguments** (flattened into 64-bit words, prefixed by `sret` if applicable):
  - **ARM64**: words `0..8` in `x0..x7`, overflow words at `[sp + k*8]` (read at `[x29 + 16 + k*8]` in callee)
  - **x86-64**: words `0..6` in `%rdi, %rsi, %rdx, %rcx, %r8, %r9`, overflow words at `[%rsp + k*8]` (read at `16 + k*8(%rbp)` in callee)
- **Large ARM64 frames**: Stack offsets exceeding `ldur`/`stur` (`255`) or `sub` (`4095`) immediate limits fall back to `movz`/`movk` into scratch register `x16`.

### `extern "C"` Functions (AAPCS64 & SysV AMD64)
`CfgInst::ExternCall` routes integer/pointer (`CArgKind::Int`) and floating-point (`CArgKind::F64`) arguments independently while maintaining **16-byte stack alignment** before every `bl`/`call`:
- **AAPCS64 (ARM64 macOS & Linux)**:
  - Integer/pointer args in `x0..x7`; `f64` args in `d0..d7`; overflow args placed at ascending 8-byte slots `[sp + k*8]` inside a 16-byte aligned stack allocation.
  - Returns: `Int`/`I32`/`U32`/`U8`/`Bool` in `x0` (with sign/zero extension and `_Bool` low-byte test); `F64` in `d0`.
- **SysV AMD64 (x86-64 macOS & Linux)**:
  - Integer/pointer args in `%rdi, %rsi, %rdx, %rcx, %r8, %r9`; `f64` args in `%xmm0..%xmm7` with `%eax = used_xmm` for varargs ABI compliance; overflow args placed at ascending 8-byte slots `[%rsp + k*8]` inside a 16-byte aligned stack allocation.
  - Returns: `Int`/`I32`/`U32`/`U8`/`Bool` in `%rax` (with sign/zero extension and `_Bool` low-byte test); `F64` in `%xmm0`.
- **Note on `extern` symbol naming**: Declarations are keyed in `typeck.rs` by module-qualified name while preserving the raw C `c_symbol` (`link_name`), so multiple `std::*` modules can declare the same `__rt_*` helper without colliding.

### Process Entry (`emit_c_main`)
On all 4 targets (`aarch64-apple-darwin`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`), the generated C `main` forwards `(argc, argv)` directly from `(x0, x1)` / `(%rdi, %rsi)` to `__rt_init_args` before invoking the Rattle-ARM entry function.

---

## Embedded C99 POSIX Runtime (`src/codegen/runtime_c.rs`)

When linking an executable (`rattlec build`, `run`, or `test`), `src/codegen/linker.rs` writes `RT_RUNTIME_C` to a temporary `.c` file (cleaned up via RAII `TempFileGuard`) and links it with `clang -std=c99` (appending `-lm` automatically when `target.os == Os::Linux` to match macOS `libSystem`). All exported runtime symbols use bare C names so `clang` prefixes `_` on macOS Mach-O and leaves bare names on Linux ELF, matching `Target::sym(...)`. Both ARM64 and x86-64 backends append a trailing NUL byte (`0`) to every emitted `rt_str_{i}` string literal in `.rodata` / `__TEXT,__const` (keeping `str` fat-pointer `len` unchanged as `s.len()`), so `str_ptr("...")` works safely with C string functions.

Runtime responsibilities:
- **Process (`std::process`)**: `__rt_exit` (terminates with the given `i32` exit status).
- **Args & Env**: `__rt_init_args`, `__rt_args_count`, `__rt_arg_ptr`, `__rt_arg_len`, `__rt_getenv_found`, `__rt_getenv_ptr`, `__rt_getenv_len`.
- **Heap & Strings**: `__rt_alloc` (`calloc`, exits `104` on OOM), `__rt_realloc` (exits `104` on OOM), `__rt_free`, `__rt_memcpy` (`memmove`), `__rt_memcpy_at` (overflow-checked offset `memmove`), `__rt_str_eq`, `__rt_str_hash` (FNV-1a), `__rt_i64_format`, `__rt_usize_format`.
- **I/O & Floats**: `__rt_print_f64` (`%.6g`), `__rt_eprint_str`, `__rt_stdin_read_line` (handles `EINTR`, strips `\r\n`).
- **Filesystem (`std::fs`)**: `__rt_fs_write`, `__rt_fs_append` (both `fflush` + `fsync` + `fclose`), `__rt_fs_read_alloc`, `__rt_fs_exists`, `__rt_fs_remove`, `__rt_fs_rename`.
- **IPv4 TCP (`std::net`)**: `__rt_tcp_listen` (`SO_REUSEADDR`, backlog `128`), `__rt_tcp_local_port`, `__rt_tcp_accept` / `__rt_tcp_accept_timeout` (`poll(2)`), `__rt_tcp_connect`, `__rt_tcp_write`, `__rt_tcp_read`, `__rt_tcp_close`, `__rt_tcp_set_timeout_ms` (`SO_RCVTIMEO`/`SO_SNDTIMEO`, uses `SO_NOSIGPIPE` on macOS and `MSG_NOSIGNAL` on Linux, retries on `EINTR`).
- **Time (`std::time`)**: `__rt_monotonic_ms` (`clock_gettime(CLOCK_MONOTONIC, ...)`), `__rt_sleep_ms` (`nanosleep` with `EINTR` retry; no-op for `ms <= 0`).

---

## Embedded Standard Library Modules (`src/stdlib.rs`)

All 13 modules exposed by `get_std_module(name)` are pure `.rt` sources verified on import:
1. `std::option` — `OptionI64`, `OptionUsize`, generic `Option<T>`, generic `Result<T, E>`
2. `std::math` — `abs_i64`, `min_i64`, `max_i64`, `clamp_i64`, `min_usize`, `max_usize`, `checked_div_i64`, `checked_add_i64`, `checked_sub_i64`, `checked_mul_i64`, `saturating_add_i64`, `saturating_sub_i64`, `checked_add_usize`, `checked_sub_usize`
3. `std::mem` — `swap_i64`, `swap_usize`
4. `std::slice` — `sum_i64`, `min_i64`, `max_i64`, `find_i64`, `binary_search`, `fill_i64`, `swap_at`, `reverse_i64`, `is_sorted_i64`
5. `std::vec` — generic `Vec<T>` backed by packed `HeapPtr<T>` (with proved `ensures` length contracts)
6. `std::string` — growable UTF-8 `String` (with proved `ensures` length contracts), `str_byte_at`, `str_eq`, `parse_i64`, `parse_usize`, `starts_with`, `ends_with`, `find_byte`, `push_usize`
7. `std::map` — open-addressing `HashMapI64<V>` (SplitMix64) and `StrMap<V>` (owned `String` keys, FNV-1a), with proved `ensures` length contracts on `new`/`len`/`is_empty`/`free`
8. `std::env` — `args_count`, `arg_at`, `get_var`, `var`
9. `std::io` — `eprint_str`, `eprintln_str`, `read_line`
10. `std::fs` — `write_string`, `read_to_string`, `exists`, `remove_file`
11. `std::net` — IPv4 TCP `TcpListener` and `TcpStream`
12. `std::process` — `exit(code: i32)` (with `ensures { false }`)
13. `std::time` — `monotonic_ms() -> i64`, `sleep_ms(ms: i64)`
