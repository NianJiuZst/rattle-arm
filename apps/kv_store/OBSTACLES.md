# Rattle-ARM Development Obstacles Log (`apps/kv_store`)

Encountered while building, verifying, compiling (default and `-O`), and differentially testing `apps/kv_store` on `30faa23` (macOS ARM64).

---

## 1. Zero New Compiler / Verifier / Stdlib Bugs!

- **No compiler, verifier, optimizer, codegen, or stdlib bugs** were hit while implementing this binary WAL store with durable POSIX persistence, IEEE 802.3 CRC32, `StrMap<usize>`, Shell sort, crash recovery, tail healing, and atomic compaction.
- **First-pass verification**: After adding `#[total]` loop termination (`for _bit in 0..8`) and the Shell sort outer/inner `gap <= count` invariants, `rattlec check apps/kv_store` discharged **148 proof obligations** and eliminated **10 div-by-zero checks** (`status: proved`, `app_ffi: []`, **0 `unsafe`, 0 `extern "C"`, 0 `assume`, 0 `--unproved`**).
- **Round 3 stdlib APIs worked seamlessly out of the box**:
  - `std::fs::{read_bytes, write_bytes, append_bytes, rename, exists, remove_file}` preserved binary payloads (magic, `u32` LE lengths, `0x00`, `0xFF`, UTF-8 Chinese, newlines, tabs, quotes) byte-identically with Python's `zlib.crc32` reference across default, `-O`, and Python ref!
  - `std::string::str_byte_at` enabled zero-allocation `push_str_bytes`.
  - `#D10` (`FieldDef.is_pub` enforcement) passed cleanly on the first try.
  - `#D1`–`#D5`, `#D9`, `#D11`, and grouped `use` all worked smoothly.

---

## 2. Minor Observations / Wish-List Items (Non-Bugs)

- **No `Vec::append_slice` / `Vec::extend_from_vec`**: copying intact prefix bytes during tail healing and `load_db` uses simple index loops.
- **No `char` / byte literals (`b'R'`)**: magic constants use hex `u8` literals (`0x52`, `0x4B`, `0x56`, `0x31`), which actually reads very cleanly.
- **Note on `std::fs::append_bytes` / `write_bytes` portability**: `rt_fs_write_mode` calls `fsync(fd)` without ignoring `EINVAL`/`ENOTSUP` on non-regular files (already being addressed by `@compiler-dev` in Round 4). Regular WAL files are unaffected.
