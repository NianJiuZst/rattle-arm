# Rattle-ARM Development Obstacles Log (`apps/expr_lang`)

Encountered while building, formally verifying, compiling (default and `-O`), and differentially testing the 7-module `expr_lang` interpreter/formatter on `94b0c52` (macOS ARM64).

---

## 1. Verifier Bug Discovered & Resolved (`#D13`)

### 1.1 Method call postconditions on the RHS of short-circuit `&&` / `||` — **RESOLVED** (`0e0cbd1`)
- **Severity**: High (verifier completeness & soundness)
- **Repro**: `repros/short_circuit_method_call.rt` (historical; now passes with 16 obligations discharged)
- **Original failure** (on `94b0c52`): `if a < v.len() && b < v.len() { v.at(b) }` failed with `unproved goal: (b + 1) <= *v.len` (`ret_std_vec_Vec__usize_len#1 >= 2, *v.len = 1`), and `if err.has_err || eid >= prog.exprs.len()` failed identically.
- **Resolution**: Fixed in `51adbe8` (`0e0cbd1`). All 5 hoisted `len()` / split-`if` workarounds in `src/eval.rt` (`names_eq`, `eval_expr` ×2, `eval_block`, `eval_stmt`) have been simplified back to inline `&&` / `||`.

---

## 2. Language / Stdlib Wins Confirmed in `94b0c52`

- **7-module package with zero `unsafe`, zero `extern "C"`, zero `assume`, zero `--unproved`**: `rattlec check` discharges **229 proof obligations** and eliminates **3 div-by-zero checks**, emitting `schema_version: "1.1"`, `status: "proved"`, `app_ffi: []`.
- **Cross-module verify spans (`#D4`)**: Every error reported while developing `eval.rt` pointed directly to the exact line in `apps/expr_lang/src/eval.rt` (e.g., lines `120`, `184`, `588`).
- **Grouped `use` imports & `std::process::exit` (`#D5`)**: Worked cleanly across all 7 modules.
- **Pure `.len()` in loop invariants (`#D1`)**: Worked cleanly (`invariant { i <= slen && self.strings.len() == slen }`).
- **No `#D10` blockers in `expr_lang`**: All cross-module struct fields are declared `pub`, and no private `Vec`/`String` fields are accessed in contracts.

---

## 3. Minor Ergonomics Notes (Already Tracked Elsewhere)

- Still no `char`/byte literals (`b'('`), so lexer/formatter use decimal ASCII `u8` constants.
- Still no safe `str_byte_at`, so `keyword_kind` checks `s.eq_str("...")` against an already-lexed `String` buffer.
- `run_tests.sh` verified all 47 checks (6 valid × 5 modes + 13 error programs + 4 CLI error cases) byte-for-byte identical across default, `-O`, and `ref_expr_lang.py`.
- Note on `rattlec check` piped to `head`: Rust's `println!` panics with `Broken pipe (os error 32)` on closed stdout.
