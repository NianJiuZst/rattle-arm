# `http_server` — Verified Local TCP HTTP/1.1 Server in Rattle

A pure, safe, verified local TCP HTTP/1.1 server written in Rattle v0.3.0 (`opt = false`, `0` `unsafe`, `0` `extern "C"`, `0` `assume`, `0` `--unproved`, `0` app-level FFI).

## Layout

- `rattle.toml` — package manifest (`name = "http_server"`, `version = "0.1.0"`, `entry = "src/main.rt"`, `opt = false`).
- `src/http.rt` — pure HTTP/1.1 parser, percent-decoder, leak-free `MemKv` store, response builder, and router (zero networking calls).
- `src/main.rt` — CLI parsing, `std::net` listener/connection loop, timeouts, graceful shutdown, and built-in `#[test]`.
- `ref_http_server.py` — independent Python 3 reference server implementing the exact same protocol and lifecycle.
- `test_http.py` — differential TCP test suite comparing Python reference vs Rattle default vs Rattle `-O`.
- `run_tests.sh` — runs `rattlec check`, `rattlec test` (default and `-O`), builds (default and `-O`), and `test_http.py`.
- `OBSTACLES.md` / `repros/README.md` — compiler/verifier/stdlib notes from building `http_server`.

## CLI & Exit Codes

```text
http_server <port> <port_file> <read_timeout_ms> <accept_timeout_ms> <max_requests>
```

- `port`: `0..=65535`. `0` binds an ephemeral OS port on `127.0.0.1`.
- `port_file`: path where `<bound_port>\n` is written once bound and listening.
- `read_timeout_ms`: `1..=600000` (applied to client read and write timeouts).
- `accept_timeout_ms`: `0..=600000` (`0` disables accept timeout).
- `max_requests`: `0..=100000000` (`0` serves until `POST /shutdown`).

Exit codes:
- `0`: exited cleanly after `POST /shutdown` or after serving `max_requests` complete requests.
- `1`: failed to bind listener, query bound port, or write `port_file`.
- `2`: invalid CLI argument count or out-of-range/non-numeric argument.

## Protocol & Limits

- `HTTP/1.1`, single request per connection (`Connection: close` on every response).
- `MAX_HEADER_BYTES = 8192`:
  - Headers exceeding `8192` bytes (either in a single read with `\r\n\r\n` or while streaming without `\r\n\r\n`) return `431 Request Header Fields Too Large`.
- `MAX_BODY_BYTES = 65536`:
  - `Content-Length > 65536` returns `413 Payload Too Large`.
- Strict request-line and header parsing:
  - Request line must be `METHOD SP TARGET SP HTTP/1.1` with `TARGET` starting with `/`.
  - Header names are matched case-insensitively (`Content-Length`) and must contain valid visible ASCII token bytes (`33..=126`, no spaces/control chars).
  - Duplicate `Content-Length` headers, non-decimal values, or empty values return `400 Bad Request`.
- Percent-decoding (`%XX`) is applied to `/echo/<text>` and `/kv/<key>` suffixes; truncated or non-hex escapes return `400 Bad Request`, and empty `/kv/` keys return `400 Bad Request`.
- Request counting:
  - `GET /health` reports a **1-based** `requests` count including the current request (`{"status":"ok","requests":<count>}`).
  - Only complete framed HTTP requests (including `400`/`404`/`405`/`413`/`431` responses) increment `handled` and count toward `max_requests`. Bare 0-byte EOF, mid-body disconnects, and header read timeouts (Slowloris) do **not** increment `handled`.
  - Write failures on abrupt peer disconnect/RST (e.g., `EPIPE`/`ECONNRESET`) are ignored without crashing (`SIGPIPE`-resistant); once a request is framed and handled, a failed write still counts as handled.

## Routes

| Method | Path | Response |
| --- | --- | --- |
| `GET` | `/health` | `200 OK`, `application/json`, `{"status":"ok","requests":<n>}` |
| `POST` | `/shutdown` | `200 OK`, `text/plain; charset=utf-8`, `BYE` (then exits `0`) |
| `GET` | `/echo/<text>` | `200 OK`, `text/plain; charset=utf-8`, percent-decoded `<text>` (supports UTF-8) |
| `POST` | `/kv/<key>` | `201 Created`, `text/plain; charset=utf-8`, `OK` (stores/overwrites body) |
| `GET` | `/kv/<key>` | `200 OK` with stored value, or `404 Not Found` |
| `DELETE` | `/kv/<key>` | `200 OK` with `DELETED`, or `404 Not Found` |
| Wrong method on known route | — | `405 Method Not Allowed` |
| Unknown route | — | `404 Not Found` |

## Memory Management

`MemKv` tracks `vals: Vec<String>`, `live: Vec<u8>`, and `index: StrMap<usize>` so overwrites and deletes immediately free superseded `String` allocations, and `MemKv::free()` releases every slot before shutdown.

## Build & Test

```bash
export PATH="/Users/maqianli/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
./target/release/rattlec check apps/http_server
./target/release/rattlec test apps/http_server
./target/release/rattlec test apps/http_server -O
./target/release/rattlec build apps/http_server -o /tmp/http_server
./apps/http_server/run_tests.sh
```

`run_tests.sh` verifies:
- `rattlec check` (145 proof obligations discharged, 10 div-by-zero checks eliminated)
- Built-in `#[test]` in default and `-O` modes
- Differential byte-for-byte parity across `ref_http_server.py`, default build, and `-O` build covering:
  - `/health`, UTF-8 Chinese `/echo/`, full `/kv/` CRUD (miss, create, get, overwrite, delete, double-delete)
  - `400` (bad line, non-numeric `Content-Length`, duplicate `Content-Length`, bad `%ZZ`), `404`, `405`, `413`, `431` (both with and without `\r\n\r\n`)
  - Fragmented 2-byte TCP delivery with mixed-case `cOnTeNt-LeNgTh`
  - Slowloris partial-header read timeout recovery (verified not to increment `requests`)
  - Abrupt disconnects: 0-byte EOF, mid-body close (verified not to increment `requests`), and valid request followed by immediate `SO_LINGER=(1,0)` RST
  - 100-request sequential burst
  - `POST /shutdown` exit `0`, `max_requests=2` exit `0`, and invalid CLI args exit `2`
