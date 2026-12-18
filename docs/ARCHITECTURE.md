# Rattle-ARM Architecture

## Compilation Pipeline

```text
  .rt Source
      │
      ▼
  [lexer.rs / parser.rs]     Recursive-descent + Pratt parser -> AST
      │
      ▼
  [typeck.rs]                Type checking, mutability, call-site borrow aliasing,
      │                      #[total] contract checks -> Structured MIR
      ▼
  [verifier.rs + solver.rs]  Hoare-logic VCGen + Mini-SMT solver (skipped if --unproved)
      │                      Marks proved index/slice/div checks in MIR
      ▼
  [mir.rs :: lower_to_cfg]   Lowers MIR to linear BasicBlock CFG;
      │                      omits runtime checks where `*_proved == true`
      ▼
  [codegen/aarch64.rs]       Native ARM64 (Mach-O & ELF) assembly + runtime stubs
  [codegen/x86_64.rs]        Native x86-64 (Mach-O & ELF) assembly + runtime stubs
      │
      ▼
  [codegen/linker.rs]        System `clang` assembles/links to native binary or .o
```

## Slot-Based Data Layout

All runtime values occupy an exact integer number of 8-byte aligned **slots**:

| Type | Slots | Representation |
|---|---|---|
| `()` | 0 | No storage |
| `i64`, `usize`, `bool`, `&T`, `&mut T` | 1 | 64-bit word |
| `&[T]`, `&mut [T]`, `str` | 2 | Fat pointer `(ptr, len)` |
| `[T; N]` | `N * slots(T)` | Contiguous ascending memory slots |
| `struct S` | `sum(slots(field))` | Fields laid out at ascending offsets |

Within every function stack frame, slot `s` lives at `fp - frame_bytes + s * 8` (ascending address order), ensuring `&arr[0]` points to slot `0` and `&arr[i]` is always `base + i * elem_slots * 8`.

## Verification Semantics

- **Preconditions (`requires`)**: Assumed on function entry; proved by callers at every call site.
- **Postconditions (`ensures`)**: Proved on every reachable return path; assumed by callers after the call. `old(expr)` evaluates `expr` in the entry snapshot.
- **Loops (`while`)**: Verified inductively via Hoare logic:
  1. Prove `invariant` holds before loop entry.
  2. Havoc modified locals (preserving type bounds such as `usize >= 0` and container lengths).
  3. Assume `invariant && cond`, verify loop body, prove `invariant` is preserved, and prove `decreases` strictly drops while remaining `>= 0`.
  4. Continue after the loop assuming `invariant && !cond`.
- **Recursion (`#[total]`)**: Self-recursive calls prove `0 <= callee_decreases < entry_decreases`.
- **Trusted Assumptions (`unsafe { assume { P }; }`)**: Only accepted inside `unsafe` blocks and recorded verbatim in `VerificationReport`.

## Calling Convention (Internal Functions)

- **Return values**:
  - 0 slots: none
  - 1 slot: `x0` (ARM64) / `%rax` (x86-64)
  - 2 slots: `(x0, x1)` (ARM64) / `(%rax, %rdx)` (x86-64)
  - `> 2` slots: caller passes destination buffer pointer as hidden first parameter (`sret`)
- **Arguments** (flattened into 64-bit words, prefixed by `sret` if applicable):
  - ARM64: words `0..8` in `x0..x7`, overflow words at `[sp + k*8]` (read at `[x29 + 16 + k*8]` in callee)
  - x86-64: words `0..6` in `%rdi, %rsi, %rdx, %rcx, %r8, %r9`, overflow words at `[%rsp + k*8]` (read at `16 + k*8(%rbp)` in callee)
- **Large ARM64 Frame Support**: Stack offsets exceeding `ldur`/`stur` (`255`) or `sub` (`4095`) immediate limits automatically fall back to `movz`/`movk` into scratch register `x16`.
