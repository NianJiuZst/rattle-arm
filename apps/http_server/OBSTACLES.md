# `apps/http_server` — Obstacles & Verification Log

Tested on Rattle-ARM `rattlec 0.3.0` (base `0e0cbd1` + `apps/expr_lang` `#D13` loop-closure `3761179`), macOS ARM64 (`aarch64-apple-darwin`).

## Summary

- **New compiler / verifier / optimizer / stdlib bugs hit**: **0**.
- **Workarounds / `unsafe` / `extern "C"` / `assume` / `--unproved`**: **0** (`app_ffi`: none; all 46 FFI calls in the verification certificate are `std::*`).
- **Pre-existing open issue avoided**: `#D6` (`rattlec fmt` strips internal comments — pending Round 5 in `@compiler-dev`). Did not run `rattlec fmt` in place on `apps/http_server/src/*.rt`.

## Positive Validation of Round 4 Capabilities

1. **`ensures { false }` propagation through user wrappers**: `fail_usage()` calls `std::process::exit(2)` with `ensures { false }`, allowing the verifier to discharge `max_requests as usize` in `main()` without dummy guards.
2. **`std::net` timeouts & `SIGPIPE` resistance**: `TcpListener::set_accept_timeout_ms` (`poll(2)` on macOS), `TcpStream::set_read_timeout_ms` / `set_write_timeout_ms`, `read_bytes`, and `write_bytes` handled Slowloris partial headers, 2-byte fragmented delivery, 0-byte EOF, mid-body disconnect, and immediate `SO_LINGER=(1,0)` RST cleanly with zero crashes or hangs in both default and `-O` modes.
3. **Pure stdlib & grouped `use`**: `std::net`, `std::fs`, `std::process::exit`, `std::map::StrMap`, `std::vec::Vec`, and `std::string::{String, str_byte_at}` composed cleanly across `http.rt` and `main.rt`.

## Spec/Invariant Adjustments Made During Authoring (Not Compiler Bugs)

1. `http.rt` (`parse_content_length`): Added `invariant { hi <= blen && buf.len() == blen }` to both whitespace-trim `while` loops so `buf.at(hi - 1)` is provably in bounds.
2. `http.rt` (`parse_headers`): Tightened the `find_crlf` post-check to `if next_end < pos || next_end > blen` so loop progress bounds hold on entry.
3. `http.rt` (`decode_percent_suffix`): Kept `invariant { target.len() == n }` without `i <= n` because `start` is unconstrained at function entry.
4. `http.rt` (`hex_val`): Added `ensures { result >= -1 && result <= 15 }` so `((h1 * 16) + h2) as u8` is provably non-negative.
5. `main.rt` (`test_http_parse_and_route`): Added an explicit `if hend <= 0 { ... runtime_assert(false); return; }` guard after `assert_eq_bool(hend > 0, true)` because runtime assertion helpers do not refine verifier facts for `hend as usize`.

## Differential Harness Bug Caught & Fixed

- `ref_http_server.py` initially let `OSError` from `conn.sendall(...)` propagate to `return 0` for `400`/`413`/`431` error responses, whereas `route_request` responses ignored `OSError` and returned `1` (matching `main.rt`). Fixed `ref_http_server.py` to match the documented rule consistently, added `err_431_no_crlf` to cover the streaming `header_too_large` loop branch, and split `after_eof_half` (deterministic exact `requests:24` parity) from `after_rst` (where TCP loopback scheduling determines whether `SO_LINGER=(1,0)` RST aborts `recv` or races with `write_bytes`, asserting valid `200 OK` JSON with `requests` in `{25, 26}`).
