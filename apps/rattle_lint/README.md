# `rattle_lint` — Self-Hosting Rattle Source Linter & Safety Auditor

A multi-module verified Rattle-ARM static analyzer, metrics collector, and style linter written in Rattle itself — using `b'...'` byte literals, `std::string::{parse_usize, String::push_usize}`, `std::fs`, and `std::process::exit`, with **0 `unsafe`**, **0 `extern "C"`**, **0 `assume`**, **0 `--unproved`**, and **`app_ffi: []`**.

## Package Structure

- `rattle.toml` — package manifest (`opt = false`, entry `src/main.rt`)
- `src/lexer.rt` — Rattle-aware byte-level lexer handling `//` line comments, nested `/* ... */` block comments, `"..."` strings with escapes, `b'...'` byte literals with escapes (`b'"'`, `b'\''`, `b'\\'`, `b'\xNN'`), identifiers, delimiters, and exact per-line classification (`code`, `comment`, `blank`)
- `src/analyzer.rt` — token-stream metrics (`fn`, `#[total]`, `#[test]`, contract clauses, `unsafe`/`assume`/`extern` blocks with `file:line:col`) and line style checks (`tab-indent`, `trailing-whitespace`, `line-too-long`)
- `src/main.rt` — CLI flag parsing (`audit` / `check`, `--strict-safety`, `--max-line <N>`), file bounds check (16 MiB), deterministic reporting, exit codes (`0`/`1`/`2`), and built-in `#[test]`
- `ref_rattle_lint.py` — independent Python 3 reference implementation
- `run_tests.sh` — portable (macOS & Linux) formatter check, verification, default & `-O` builds, adversarial differential suite, and self-hosting audit across all 7 verified applications
- `OBSTACLES.md` — concise verification notes

## CLI Usage & Exit Codes

```text
rattle_lint audit <file.rt>...
rattle_lint check [--strict-safety] [--max-line <N>] <file.rt>...
```

- `audit`: prints per-file metrics, safety block locations (if any), and a `TOTAL:` summary line (exit `0`).
- `check`: reports style warnings (`tab-indent`, `trailing-whitespace`, `line-too-long`, default max `120` bytes) and, under `--strict-safety`, `unsafe`/`assume`/`extern` blocks as errors. Exits `0` if zero warnings/errors, else `1`.
- Errors (bad CLI usage, invalid `--max-line`, unknown flags, unreadable file, or file > 16 MiB): prints stderr message and exits `2`.

## Running Tests

```bash
rattlec fmt --check apps/rattle_lint/src/*.rt
rattlec check apps/rattle_lint --emit-cert /tmp/rattle_lint_cert.json
./apps/rattle_lint/run_tests.sh
```
