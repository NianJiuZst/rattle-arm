# Rattle-ARM Development Obstacles Log (`apps/text_diff`)

Encountered while building, verifying, compiling (default and `-O`), formatting, and differentially testing `apps/text_diff` on `eebc888` (macOS ARM64).

---

## 1. Zero Soundness / Codegen / Runtime / Stdlib Bugs

- No compiler crashes, miscompiles, `-O` divergences, runtime bugs, or stdlib bugs were hit while building a multi-module Myers $O((N+M)D)$ unified diff engine with strict byte-exact patch round-tripping.
- Final verification certificate (`rattlec check apps/text_diff --emit-cert`): `schema_version: "1.1"`, `status: "proved"`, **285 proof obligations discharged**, **2 div-by-zero checks eliminated**, `trusted_assumptions_count: 0`, `app_ffi: []`, **0 `unsafe`, 0 `extern "C"`, 0 `assume`, 0 `--unproved`**.

---

## 2. Verifier Ergonomics / Precision Gaps (With Minimal Repros)

### 2.1 Repeated wrapping addition creates un-equated `narrow#*` temps
- **Repro**: `apps/text_diff/repros/repro_vec_at_repeated_add.rt`
- **Observed**: In `get_pair(v, base, li, ri)`, checking `if base + ri < v.len() && base + li < v.len()` and then calling `v.at(base + li)` fails with:
  `unproved goal: (narrow#4 + 1) <= *v.len`
  because each wrapping `base + li` expression introduces a fresh unconstrained `narrow#*` temporary instead of equating identical pure subexpressions.
- **Workaround in `src/diff.rt`**: Bind the sum once (`let pos = base + idx; if pos < trace.len() { trace.at(pos) }`) via `trace_at_checked`.

### 2.2 `as i64` inside loop invariants produces uninterpreted `cast_i64`
- **Repro**: `apps/text_diff/repros/repro_invariant_cast_i64.rt`
- **Observed**: After `let ni: i64 = n as i64;`, writing `invariant { ni == (n as i64) }` fails on loop entry with:
  `unproved goal: narrow#0 == cast_i64(n)`
- **Workaround in `src/diff.rt`**: Avoid `x as i64` equality assertions inside loop invariants; check `ai >= a_lines.len() || bi >= b_lines.len()` inside `follow_snake`.

---

## 3. Minor Observations (Expected Behavior / Ergonomics)

- **Case-split budget on deeply branched loops**:
  - Initially, putting the full Myers search + backtrack inside one monolithic `compute_diff` function hit `formula exceeded case-split budget (unknown)`. Extracting `trace_at_checked`, `myers_choose_down`, `follow_snake`, `find_myers_trace`, and `backtrack_myers` resolved it cleanly and improved readability.
  - Similarly, a 6-branch `if/else if` CLI loop mutating `idx` by `+1` or `+2` hit the case-split budget when checking `invariant { idx <= argc }` / `decreases { argc - idx }`. Switching to an `expect_ctx: bool` flag with a single `idx += 1` at the loop tail proved both cleanly.
- **`assert_eq_usize` in `#[test]` does not refine downstream facts**: Same as observed in `apps/http_server/src/main.rt`; guarding `la.at(5)` behind `if la.len() == 6` after `assert_eq_usize(la.len(), 6)` keeps `#[test]` functions strictly verified without `assume`.
- **Cross-module `ensures { false }`**: Helper `fail_usage()` calling `exit(2)` needed its own `ensures { false }` annotation for callers (`main`) to refine `argc >= 3` afterwards — normal modular verification.
- **Note on `-U 0` start-of-file hunk header across OS `diff` implementations**: `text_diff`, GNU `diff`, `git diff`, and Python `difflib.unified_diff` emit `@@ -0,0 +1,2 @@` (and `@@ -1,2 +0,0 @@`) for zero-count hunks at the start of a non-empty file, whereas Apple/FreeBSD `diff -U 0` uniquely emits `@@ -1,0 +1,2 @@` (and `@@ -1,2 +1,0 @@`). `run_tests.sh` cross-checks those two `-U 0` cases directly against Python `difflib.unified_diff` for macOS/Linux portability.
