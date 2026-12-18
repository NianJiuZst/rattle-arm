# Rattle-ARM Development Obstacles Log (`apps/rattle_lint`)

Encountered while building, verifying, formatting, and differentially testing `apps/rattle_lint` on `e850d93` (macOS ARM64).

---

## 1. Zero Soundness / Codegen / Runtime / Stdlib Bugs

- Byte literals (`b'...'`), `std::string::parse_usize`, `String::push_usize`, and `rattlec fmt` all worked seamlessly on the first try.
- Zero `unsafe`, zero `extern "C"`, zero `assume`, zero `--unproved`, and `app_ffi: []`.

---

## 2. Verifier Ergonomics Notes

- **Case-split budget on multi-branch lexer/CLI loops**:
  - Keeping all 8 lexer branches in one `lex_source` loop with `decreases { n - pos }` hit `formula exceeded case-split budget (unknown)`. Extracting `advance_newline`, `scan_line_comment`, `scan_block_comment`, `scan_string`, `scan_byte_lit`, and `scan_ident` solved it cleanly.
  - Inside `main`'s file loop, passing `&mut files` to a helper `fail_file(...) ensures { false }` still left `out_files#*.len` inside the SSA merge expression when checking `invariant { fi <= fcount && files.len() == fcount }`, hitting `case-split depth limit reached`. Breaking out with `(err_kind, err_idx)` and freeing/exiting after the loop kept the invariant trivial and clean.
- **Wrapping lookahead addition (`i + 3 < tcount`)**: Writing `let rem = tcount - i; if rem > 3` avoids wrapping-add counterexamples cleanly for `lex.tokens.at(i + 1..3)`.
