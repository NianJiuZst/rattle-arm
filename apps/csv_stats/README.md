# `csv_stats` — Verified CSV Statistics Tool in Rattle-ARM

A multi-module Rattle-ARM package (`apps/csv_stats/`) that parses CSV files at the UTF-8 byte level and prints deterministic statistics, verified statically by `rattlec` with zero `assume` blocks and zero `--unproved` flags.

## Project Layout

- `rattle.toml` — package manifest (`opt = false`, so default builds genuinely omit `-O`)
- `src/parser.rt` — byte-level RFC-4180 CSV parser, data structures (`AnomalyKind`, `Anomaly`, `CsvStats`), and statistics accumulator (`analyze_csv`)
- `src/main.rt` — CLI argument handling, `std::fs::read_to_string`, deterministic report printing, explicit heap cleanup, and built-in `#[test]` suite
- `ref_csv_stats.py` — independent Python 3 reference implementation matching this exact specification
- `samples/` — test corpus covering 8 edge-case scenarios
- `expected/` — expected stdout files for each sample
- `run_tests.sh` — runs `rattlec test` (default and `-O`), builds default and `-O` native binaries, and asserts byte-for-byte identical stdout, stderr, and exit codes across default, `-O`, Python reference, and `expected/*.txt` (including error paths)
- `OBSTACLES.md` — detailed log of compiler, verifier, stdlib, and UX obstacles encountered during development
- `repros/` — minimal standalone `.rt` reproductions for compiler/verifier/docs bugs

## Specification

### CLI Interface & Exit Codes

```text
csv_stats <file.csv>
```

| Exit Code | Condition | Output |
|---|---|---|
| `0` | File read successfully (including 0-byte files and files containing CSV anomalies) | Deterministic report on `stdout` |
| `1` | File cannot be opened or read | `error: failed to read file: <path>\n` on `stderr` |
| `2` | Missing or extra CLI arguments (`argc != 2`) | `error: usage: csv_stats <file.csv>\n` on `stderr` |

### Encoding & Whitespace

- Input is parsed as raw **UTF-8 bytes**. Because UTF-8 is self-synchronizing, ASCII structural bytes (`,`, `"`, `\n`, `\r`) never collide with multi-byte UTF-8 sequences (`0x80..=0xFF`). Multi-byte headers and values (such as Chinese text) are preserved verbatim.
- No whitespace trimming is performed on headers or values.
- A UTF-8 BOM (`EF BB BF`) is not stripped specially; it is treated as literal header bytes if present.

### Header Rule

- A **0-byte file** produces `columns: 0`, empty `headers`, `total_rows: 0`, `valid_rows: 0`, `anomalous_rows: 0`, empty `empty_counts`, and `anomalies: 0`.
- Otherwise, the **first record** (`record 0`, starting at line `1`) is the **header record**.
  - Header column names are unescaped (surrounding quotes removed; `""` collapsed to `"`).
  - `columns` equals the number of header fields.
- If the header record itself contains a quote anomaly (`unclosed_quote` or `malformed_quote`), partially parsed headers are freed and discarded, `columns` is reported as `0`, the anomaly is recorded as `record 0 (line 1): <reason>`, and parsing stops (no expected column count exists for subsequent data rows).

### Newline & Record Boundary Rules

- Unquoted record terminators are **LF** (`\n`) and **CRLF** (`\r\n`).
- Bare **CR** (`\r`) not followed by `\n` is treated as a literal data byte (and does not advance the 1-based physical line counter).
- A trailing newline at EOF (`a,b\n1,2\n`) terminates the final record cleanly and does **not** create a phantom empty row.
- An empty physical line between records (e.g., `\n`) parses as a single empty unquoted field (`got 1` column). For multi-column files (`columns != 1`), it is reported as `wrong column count (got 1, expected N)`.
- A trailing comma before a newline or EOF (e.g., `1,2,\n` or `1,2,`) produces a final empty field (`3` fields total).
- Inside quoted fields, both `\n` and `\r\n` are preserved as literal field bytes and increment the 1-based physical line counter by `1` each.

### Quoting Rules

- **Quoted field** (first byte is `"`):
  - `""` inside quotes decodes to a literal `"`.
  - `,`, `\n`, and `\r\n` inside quotes are literal field content.
  - A closing `"` must be immediately followed by `,`, `\n`, `\r\n`, or EOF. Any other byte reports `malformed_quote: unexpected character after closing quote`, records the anomaly with the record's starting line, and skips to the next unquoted `\n`, `\r\n`, or EOF to resynchronize.
  - Reaching EOF before a closing `"` reports `unclosed_quote: reached EOF inside quoted field` and terminates parsing.
- **Unquoted field** (first byte is not `"`):
  - Ends at `,`, `\n`, `\r\n`, or EOF.
  - Encountering `"` inside an unquoted field reports `malformed_quote: unexpected quote in unquoted field`, records the anomaly with the record's starting line, and skips to the next `\n`, `\r\n`, or EOF to resynchronize.

### Empty-Value Rule

- A field is **empty** if and only if its unescaped byte length is `0` (i.e., an empty unquoted field or `""`).
- Whitespace-only fields (e.g., `" "`, `"   "`, `\t`) have length > 0 and are **non-empty**.
- Per-column `empty_counts` accumulate over **valid data rows only** (`valid_rows`). Anomalous rows are excluded so counts remain aligned with header columns and bounded by `0..=valid_rows`.

### Data Row & Anomaly Counting

- Data records are numbered starting at `1` (excluding the header).
- `total_rows` = total data records encountered (`valid_rows + anomalous_rows`).
- `valid_rows` = data records with no quote error and `got_cols == columns`.
- `anomalous_rows` = data records with either a quote error or `got_cols != columns`.
- A record with a quote error emits exactly **one** anomaly entry (it does not additionally emit a `wrong column count` error for the truncated record).
- Reported anomaly reasons:
  - `wrong column count (got X, expected Y)`
  - `unclosed_quote: reached EOF inside quoted field`
  - `malformed_quote: unexpected quote in unquoted field`
  - `malformed_quote: unexpected character after closing quote`

### Output Format

```text
file: <path>
columns: <N>
headers:
  [0] <header_0>
  ...
total_rows: <total>
valid_rows: <valid>
anomalous_rows: <anomalous>
empty_counts:
  [0] <header_0>: <count_0>
  ...
anomalies: <M>
  - record <rec_num> (line <start_line>): <reason>
  ...
```

## Build & Run

From the repository root (ensure Rust/Cargo is on `PATH` if building `rattlec`):

```bash
# Build rattlec
cargo build --release

# Verify and run built-in Rattle tests
./target/release/rattlec check apps/csv_stats
./target/release/rattlec test apps/csv_stats

# Build default (unoptimized) binary
./target/release/rattlec build apps/csv_stats -o /tmp/csv_stats

# Build optimized (-O) binary
./target/release/rattlec build apps/csv_stats -O -o /tmp/csv_stats_opt

# Run against a sample
(cd apps/csv_stats && /tmp/csv_stats samples/basic.csv)

# Run independent Python reference
(cd apps/csv_stats && python3 ref_csv_stats.py samples/basic.csv)

# Run full differential test suite (default vs -O vs Python reference vs expected/)
./apps/csv_stats/run_tests.sh
```

## Sample Corpus

| Sample | What It Covers |
|---|---|
| `samples/empty.csv` | 0-byte empty file |
| `samples/header_only.csv` | Header row with zero data rows |
| `samples/basic.csv` | Empty fields at start/middle/end, `""`, whitespace-only non-empty fields (`" "`, `\t`), no trailing LF |
| `samples/utf8_chinese.csv` | Multi-byte UTF-8 Chinese headers/values, mixed empty cells, quoted comma in Chinese text |
| `samples/quoted_commas.csv` | Commas inside quotes, escaped `""`, literal quote field `""""`, quoted headers |
| `samples/quoted_newlines.csv` | CRLF row endings plus embedded LF and CRLF newlines inside quoted fields |
| `samples/anomalies.csv` | Too few columns, too many columns, stray quote in unquoted field, trailing chars after closing quote, blank line, unclosed quote spanning lines |
| `samples/header_malformed.csv` | Unclosed quote in the header record (`record 0`, line `1`) |

## Example Output (`samples/anomalies.csv`)

```text
file: samples/anomalies.csv
columns: 3
headers:
  [0] id
  [1] name
  [2] city
total_rows: 8
valid_rows: 2
anomalous_rows: 6
empty_counts:
  [0] id: 0
  [1] name: 1
  [2] city: 0
anomalies: 6
  - record 2 (line 3): wrong column count (got 2, expected 3)
  - record 3 (line 4): wrong column count (got 4, expected 3)
  - record 4 (line 5): malformed_quote: unexpected quote in unquoted field
  - record 5 (line 6): malformed_quote: unexpected character after closing quote
  - record 6 (line 7): wrong column count (got 1, expected 3)
  - record 8 (line 9): unclosed_quote: reached EOF inside quoted field
```

## Safety & Zero-FFI Status

- Upgraded in Round 2 to use `std::process::exit`, grouped `use` imports, pure `.len()` method calls in contracts (`self`, params, locals, and invariants), `if`-branch `Vec::set` inside `accumulate_row` (`#D2`), and direct `break;` in `analyze_csv` (`#D3`).
- Contains **zero `unsafe`**, **zero `extern "C"`**, **zero `assume`**, and **zero `--unproved`** across the entire package.
- Note: `CsvStats::new` and `analyze_csv` temporarily keep `result.*.len` in `ensures` due to `repros/result_field_method_in_ensures.rt` (`result.v.len()` hits `undefined variable 'result'` in `typeck`).
