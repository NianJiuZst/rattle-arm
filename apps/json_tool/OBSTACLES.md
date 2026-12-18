# Rattle-ARM Development Obstacles Log (`apps/json_tool`)

Encountered while implementing, formally verifying, compiling (default and `-O`), and differentially testing `apps/json_tool` against integrated Round 1 `main` (`0182002`, macOS ARM64).

---

## 1. Round 1 Improvements Confirmed Working

- **Grouped `use` imports**: Worked cleanly across `src/parser.rt`, `src/format.rt`, and `src/main.rt` (`use value::{...};`, `use std::env::{arg_at, args_count};`, `use std::io::{eprint_str, eprintln_str};`).
- **Sound overflow verification & solver scaling (`489800a` + `840a8d3`)**: `rattlec check apps/json_tool` discharges **145 proof obligations** and eliminates **1 div-by-zero check** (`(count - 1 - d) / 10`), emitting a `schema_version: "1.1"`, `status: "proved"`, `arithmetic_semantics: "wrapping"` certificate with zero false positives.
- **Performance**: On `samples/valid/large_600.json` (133 KB, 6,362 values), `-O` `stats` runs in **6.1 ms** and `format` in **6.2 ms**, ~9x faster than `ref_json_tool.py` (`55.2 ms`). (Note: the first execution of a freshly linked ad-hoc-signed binary on macOS incurred ~50 ms OS startup overhead.)
- **Embedded `\0` in `String` / `println_str`**: `\u0000` parses to raw byte `0x00`, survives arena storage and `format_node`, and prints escaped as `\u0000` identically to Python.
- **Zero `unsafe` in core modules**: `src/value.rt`, `src/parser.rt`, and `src/format.rt` have zero `unsafe`, zero `assume`, and zero `--unproved`.

---

## 2. Known Compiler / Verifier Issues Still Observed in `0182002`

(Already tracked with minimal repros under `apps/csv_stats/repros/` — no duplicate repros added.)

- **Cross-module verify error spans (`#D4`)**: **RESOLVED** in `94b0c52` — diagnostics in `value::JsonDoc::push_string` and `parser::parse_array` now report `src/value.rt` and `src/parser.rt` directly.
- **Method calls in contracts (`#D1` & `#D11`) + Field visibility (`#D10`)**: **RESOLVED** in `b685b0e` — `result.nodes.len()` / `result.items.len()` / `result.members.len()` / `result.strings.len()` now verify cleanly in `JsonDoc::new`, and `FieldDef.is_pub` is enforced across modules.
- **No `std::process::exit` (`#D5`)**: **RESOLVED** in `94b0c52` — `src/main.rt` now uses `use std::process::exit;`. The entire `apps/json_tool/` package has **0 `unsafe`**, **0 app-level FFI**, and **0 `assume`**.

---

## 3. Stdlib & Language Ergonomics Notes (Updated on `b685b0e`)

### 3.1 `std::string::str_byte_at` — **RESOLVED**
- `parser::match_literal` now uses safe, zero-allocation `std::string::str_byte_at(lit, i)` instead of allocating a temporary `String::from_str(lit)` per keyword.

### 3.2 `std::string::String::push_str` memcpy — **RESOLVED**
- `String::push_str` now uses overflow-checked `__rt_memcpy_at` instead of a byte-by-byte loop (`b685b0e`).

### 3.3 No `char` or byte literals (`b'"'`, `b'{'`)
- Byte constants (`B_QUOTE = 34`, `B_LBRACE = 123`, surrogate bounds `55296..=56319`, etc.) are expressed as decimal `u8`/`usize` integers.

### 3.4 `Vec::push` conditional postcondition (doc accurately updated)
- `JsonDoc::push_string` initially declared unconditional `ensures { result == old(self.strings.len) && self.strings.len == old(self.strings.len) + 1 }`, which the Round 1 sound verifier correctly rejected at `u64::MAX` because `Vec::push` now ensures `old(self.len) < 18446744073709551615 ==> self.len == old(self.len) + 1` (matching `docs/LANGUAGE_GUIDE.md:571`). Dropping the unneeded postcondition on `JsonDoc::push_string`/`push_node` resolved it cleanly.
