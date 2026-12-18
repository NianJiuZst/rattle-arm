# `kv_store` — Crash-Safe Persistent Binary WAL Key-Value Store in Rattle-ARM

A multi-module, statically verified persistent key-value store (`apps/kv_store/`) built on Rattle-ARM's durable binary `std::fs::{read_bytes, write_bytes, append_bytes, rename, exists, remove_file}`, `StrMap`, `Vec`, grouped `use`, and `std::process::exit` — with **zero `unsafe`**, **zero `extern "C"`**, **zero `assume`**, and **zero `--unproved`**.

## Project Layout

- `rattle.toml` — package manifest (`opt = false`)
- `src/wal.rt` — binary WAL framing (`RKV1`), pure-Rattle IEEE 802.3 CRC32, little-endian `u32` helpers, `encode_record`, `has_valid_magic`
- `src/store.rt` — `KvStore` (`StrMap<usize>` + owned `Vec<KvEntry>`), `replay_wal_bytes`, crash/torn-write recovery, atomic tail healing, Shell-sort UTF-8 byte-order listing, and atomic compaction
- `src/main.rt` — CLI dispatch (`put`, `get`, `del`, `list`, `compact`, `stats`) and built-in `#[test]`
- `ref_kv_store.py` — independent Python 3 reference using stdlib `zlib.crc32`
- `run_tests.sh` — builds default & `-O`, runs built-in tests, and runs 182 assertions covering persistence, cross-interop (def ↔ `-O` ↔ Python), UTF-8, empty values, embedded newlines/tabs/quotes, 6 crash/corruption scenarios + tail healing, compaction, 340-record bulk stress test, and CLI errors
- `OBSTACLES.md` & `repros/README.md` — development notes

## Binary WAL Format (`RKV1`)

Each record is a contiguous binary frame (`17 + key_len + val_len` bytes, all integers **little-endian**):

| Offset | Size | Field | Description |
|---|---|---|---|
| `0` | `4` | `magic` | ASCII `"RKV1"` (`0x52 0x4B 0x56 0x31`) |
| `4` | `1` | `op` | `1` = `PUT`, `2` = `DEL` (`DEL` requires `val_len == 0`) |
| `5` | `4` | `key_len` | `u32` LE byte length of UTF-8 key |
| `9` | `4` | `val_len` | `u32` LE byte length of UTF-8 value (`0` for `DEL`) |
| `13` | `key_len` | `key` | raw UTF-8 key bytes |
| `13 + key_len` | `val_len` | `val` | raw UTF-8 value bytes |
| `end - 4` | `4` | `crc32` | `u32` LE IEEE 802.3 CRC32 over bytes `[0..end-4]` |

- **Checksum**: standard IEEE 802.3 CRC32 (reflected polynomial `0xEDB88320`, init `0xFFFFFFFF`, final XOR `0xFFFFFFFF`), matching Python `zlib.crc32(data) & 0xFFFFFFFF`.
  - Check vector: `crc32("123456789") == 0xCBF43926` (verified in `#[test] fn test_crc32_and_wal_recovery`).

## Crash Recovery, Tail Healing & Atomic Compaction

- **Replay & recovery**: replays sequentially from byte `0`. On any truncated header/payload, bad magic, unknown op, `DEL` with `val_len != 0`, length exceeding `remaining - 17`, or CRC32 mismatch, replay stops at the last intact record boundary (`valid_end`), recovers the committed prefix, and sets `corrupt_tail_bytes = file_len - valid_end`.
- **Tail healing on write**:
  - Clean tail (`corrupt_tail_bytes == 0`): durably appends via `std::fs::append_bytes` (`"ab"` + `fwrite` + `fflush` + `fsync` + `fclose`).
  - Corrupt tail (`corrupt_tail_bytes > 0`): atomically writes `raw[0..valid_end] + new_frame` to `<db>.tmp` via `std::fs::write_bytes` and swaps via `std::fs::rename` so new writes are never hidden behind a corrupt tail.
- **Atomic compaction (`compact`)**: replays live keys, sorts them in unsigned UTF-8 byte order, encodes live `PUT` frames only, writes to `<db>.compact.tmp`, and atomically swaps via `std::fs::rename` (healing any corrupt tail in the process). On a nonexistent `<db>`, prints all zeros without creating an empty file.

## CLI Usage & Exit Codes

```text
kv_store put     <db> <key> <value>   # prints OK (exit 0)
kv_store get     <db> <key>           # prints <value>\n (exit 0) or stderr not found (exit 1)
kv_store del     <db> <key>           # prints OK (exit 0)
kv_store list    <db>                 # prints sorted live keys, one per line (exit 0)
kv_store compact <db>                 # compacts atomically, prints report (exit 0)
kv_store stats   <db>                 # prints file/record/live/corrupt stats (exit 0)
```

- Exit `0`: success (including `list`/`stats`/`compact` on nonexistent DB).
- Exit `1`: key not found on `get`, or database read/write/compact I/O failure.
- Exit `2`: wrong argument count or unknown subcommand (`error: usage: kv_store <put|get|del|list|compact|stats> <db> [key] [value]`).

## Output Formats

`stats`:
```text
file_bytes: <N>
total_records: <T>
put_records: <P>
del_records: <D>
live_keys: <K>
corrupt_tail_bytes: <C>
```

`compact`:
```text
before_bytes: <N>
after_bytes: <M>
before_records: <R1>
after_records: <R2>
live_keys: <K>
healed_tail_bytes: <C>
```

## Build & Test

```bash
./target/release/rattlec check apps/kv_store
./target/release/rattlec test apps/kv_store
./apps/kv_store/run_tests.sh
```
