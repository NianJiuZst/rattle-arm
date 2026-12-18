# Rattle-ARM Development Obstacles Log (`apps/expr_lang`)

Encountered while building, formally verifying, compiling (default and `-O`), and differentially testing the 7-module `expr_lang` interpreter/formatter on `94b0c52` (macOS ARM64).

---

## 1. New Verifier Bug Discovered (with Minimal Repro)

### 1.1 Method call postconditions on the RHS of short-circuit `&&` / `||` are lost
- **Severity**: High (verifier completeness)
- **Repro**: `repros/short_circuit_method_call.rt`
- **Command**: `./target/release/rattlec check apps/expr_lang/repros/short_circuit_method_call.rt`
- **Expected**: Verification succeeds; `a < v.len() && b < v.len()` implies `b < *v.len`.
- **Actual**: Fails with `unproved goal: (b + 1) <= *v.len`, counterexample `ret_std_vec_Vec__usize_len#0 in [1, 18446744073709551615], ret_std_vec_Vec__usize_len#1 >= 2, *v.len = 1`. The RHS call's `ensures { result == self.len }` is not linked to `*v.len` inside the branch.
- **Same behavior with `||`**: in `eval_expr`, `eval_block`, and `eval_stmt`, `if err.has_err || eid >= prog.exprs.len()` failed to prove `eid < *prog.exprs.len`.
- **Workaround**: Hoist `let slen = prog.strings.len();` before `&&` or split `if err.has_err { return; }` and `if eid >= prog.exprs.len() { return; }` into separate guards.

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
