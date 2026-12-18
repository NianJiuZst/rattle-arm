# `text_diff` — Verified Unified Text Diff CLI Tool

A multi-module verified Rattle-ARM application implementing a POSIX-style unified text diff tool using Myers $O((N+M)D)$ shortest-edit-script diffing, with **0 `unsafe`**, **0 `extern "C"`**, **0 `assume`**, **0 `--unproved`**, and **`app_ffi: []`**.

## Package Structure

- `rattle.toml` — package manifest (`opt = false`, entry `src/main.rt`)
- `src/lines.rt` — LF-delimited line splitting with trailing-newline metadata, CR preservation, FNV-1a fast-reject hashes, and exact byte comparison
- `src/diff.rt` — common prefix/suffix trimming, forward Myers $O((N+M)D)$ shortest-edit-script search with dense $d^2$-indexed trace storage, backtracking, delete-before-insert canonicalization, and summary stats
- `src/unified.rt` — hunk grouping/merging, standard unified hunk range headers, `\ No newline at end of file` emission, and `--stat` formatting
- `src/main.rt` — CLI flag parsing (`-U`, `--stat`), file loading and bounds checks, POSIX exit codes (`0`/`1`/`2`), and built-in `#[test]` suite
- `ref_text_diff.py` — independent Python 3 reference implementation plus strict unified patch applier (`apply_unified_diff`)
- `run_tests.sh` — portable (macOS & Linux) verification, build (default & `-O`), differential, POSIX `diff -U` cross-check, Python `difflib` cross-check, and byte-exact patch round-trip suite
- `samples/` — 23 sample pairs covering ASCII, UTF-8/emoji, empty files, start/middle/end inserts & deletes, hunk separation vs merging, missing trailing newlines, CRLF vs LF, repeated lines, and a 420-line code diff
- `OBSTACLES.md` & `repros/` — verifier/solver ergonomics notes and minimal `.rt` repros

## CLI Usage & Exit Codes

```text
text_diff [-U <context>] [--stat] <file_a> <file_b>
```

| Mode | Behavior |
|---|---|
| `text_diff <file_a> <file_b>` | Emit standard unified diff with default context `3` (empty stdout when identical) |
| `text_diff -U <context> <file_a> <file_b>` | Emit unified diff with custom non-negative integer context (leading zeros accepted; huge values clamped to file length) |
| `text_diff --stat <file_a> <file_b>` | Print deterministic `key: value` stats (`identical`, `lines_a`, `lines_b`, `insertions`, `deletions`, `unchanged`, `hunks`); respects `-U` for `hunks` |

| Exit Code | Meaning |
|---|---|
| `0` | Inputs are byte-for-byte identical |
| `1` | Inputs differ |
| `2` | Usage error, unknown option, invalid `-U` value, unreadable file, or safety/complexity limit exceeded |

## Exact Specification

### Line Splitting & Line Equality
- Inputs are read as raw bytes (`std::fs::read_bytes`) and split on LF (`0x0A`).
- CR (`0x0D`) is **preserved verbatim** as the last byte of line content, so CRLF vs LF differences are reported cleanly and patch application restores exact bytes.
- An empty file has `0` lines.
- Each line stores `(start, len, has_nl, hash)` where `has_nl` records whether the line ended with `\n`.
- Two lines are equal iff they have identical `has_nl`, identical `len`, and identical bytes. (A 64-bit FNV-1a hash is used strictly as a fast negative filter before exact byte comparison.)

### Diff Algorithm & Tie-Breaking Rules
1. Trim the longest **common prefix** first.
2. Trim the longest **common suffix** from the remaining slices.
3. On the remaining middle slices `(n_mid, m_mid)`, run forward Myers $O((N+M)D)$ shortest-edit-script search using diagonal tie-break:
   `down = (k == -d) || (k != d && V[k - 1] < V[k + 1])`.
   (Per-step layer `d` of size `2*d + 1` is stored densely at flat offset `d * d`, avoiding a separate offset table.)
4. Within each contiguous run of non-`EQUAL` operations between `EQUAL` lines, reorder all `DELETE` operations before all `INSERT` operations while preserving their relative order.

### Unified Diff Format
- Header: `--- <file_a>\n+++ <file_b>\n` (omitted when identical).
- Hunk merging: adjacent change runs are merged into one hunk when the number of intervening `EQUAL` lines is `<= 2 * context`.
- Hunk header: `@@ -<old_range> +<new_range> @@\n`, matching POSIX `diff -u` and Python `difflib`:
  - `count == 0` → `<0-based-pos>,0` (e.g. `-0,0`, `-1,0`, `+0,0`; matches GNU `diff`, `git diff`, and Python `difflib`, whereas Apple/FreeBSD `diff -U 0` uniquely emits `-1,0`/`+1,0` for zero-count hunks at the start of a non-empty file)
  - `count == 1` → `<1-based-start>` (omits `,1`, e.g. `-1`, `+4`)
  - `count >= 2` → `<1-based-start>,<count>` (e.g. `-1,3`, `+2,4`)
- Prefixes: ` ` (context), `-` (deletion), `+` (insertion).
- Any emitted line with `has_nl == false` is immediately followed by `\ No newline at end of file\n`.

### Safety & Memory Bounds
- `MAX_FILE_BYTES = 16,777,216` (16 MiB per file)
- `MAX_LINES = 65,536` (lines per file)
- `MAX_EDIT_DIST = 2,048` (trace table capped at `(2048 + 1)^2 = 4,198,401` `i64` entries ≈ 32 MiB)
- `MAX_CONTEXT = 1,000,000,000` (clamped further to `ops.len()` inside `collect_hunks`)

Exceeding file size, line count, or edit-distance limits exits with status `2` and an explicit error on stderr.

## Building & Testing

```bash
rattlec check apps/text_diff --emit-cert /tmp/text_diff_cert.json
rattlec test apps/text_diff
rattlec test apps/text_diff -O
./apps/text_diff/run_tests.sh
```
