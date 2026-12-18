#!/usr/bin/env python3
"""Differential TCP/HTTP/1.1 client test suite for apps/http_server."""

from __future__ import annotations

import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.parse
from pathlib import Path
from typing import Dict, List, Tuple


def wait_port(port_file: Path, proc: subprocess.Popen[bytes], timeout: float = 5.0) -> int:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            out, err = proc.communicate()
            raise RuntimeError(f"server exited early rc={proc.returncode} err={err!r}")
        if port_file.exists():
            txt = port_file.read_text(encoding="utf-8").strip()
            if txt.isdigit():
                return int(txt)
        time.sleep(0.01)
    raise RuntimeError("timed out waiting for port_file")


def raw_exchange(port: int, payload: bytes, chunk_size: int = 0, delay_s: float = 0.0) -> bytes:
    with socket.create_connection(("127.0.0.1", port), timeout=5.0) as s:
        if chunk_size > 0:
            for i in range(0, len(payload), chunk_size):
                s.sendall(payload[i : i + chunk_size])
                if delay_s > 0:
                    time.sleep(delay_s)
        else:
            s.sendall(payload)
        chunks = []
        while True:
            data = s.recv(4096)
            if not data:
                break
            chunks.append(data)
        return b"".join(chunks)


def http_req(
    method: str,
    target: str,
    body: bytes = b"",
    extra_headers: List[Tuple[str, str]] | None = None,
) -> bytes:
    lines = [f"{method} {target} HTTP/1.1", "Host: 127.0.0.1"]
    if extra_headers:
        for k, v in extra_headers:
            lines.append(f"{k}: {v}")
    elif body:
        lines.append(f"Content-Length: {len(body)}")
    return ("\r\n".join(lines) + "\r\n\r\n").encode("ascii") + body


def run_suite_against(name: str, cmd_prefix: List[str]) -> Dict[str, bytes]:
    results: Dict[str, bytes] = {}
    with tempfile.TemporaryDirectory() as td:
        port_file = Path(td) / "port.txt"
        proc = subprocess.Popen(
            cmd_prefix + ["0", str(port_file), "150", "100", "0"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:
            port = wait_port(port_file, proc)

            # 1. Basic routes
            results["health_1"] = raw_exchange(port, http_req("GET", "/health"))
            cn_enc = urllib.parse.quote("你好,Rattle!", safe="")
            results["echo_utf8"] = raw_exchange(port, http_req("GET", f"/echo/{cn_enc}"))
            results["kv_get_miss"] = raw_exchange(port, http_req("GET", "/kv/k1"))
            results["kv_post"] = raw_exchange(port, http_req("POST", "/kv/k1", b"hello-v1"))
            results["kv_get_1"] = raw_exchange(port, http_req("GET", "/kv/k1"))
            results["kv_overwrite"] = raw_exchange(port, http_req("POST", "/kv/k1", "更新后-值".encode("utf-8")))
            results["kv_get_2"] = raw_exchange(port, http_req("GET", "/kv/k1"))
            results["kv_del_ok"] = raw_exchange(port, http_req("DELETE", "/kv/k1"))
            results["kv_del_miss"] = raw_exchange(port, http_req("DELETE", "/kv/k1"))
            results["kv_get_after_del"] = raw_exchange(port, http_req("GET", "/kv/k1"))

            # 2. Error status codes
            results["err_404"] = raw_exchange(port, http_req("GET", "/nope"))
            results["err_405_health"] = raw_exchange(port, http_req("POST", "/health"))
            results["err_405_shutdown"] = raw_exchange(port, http_req("GET", "/shutdown"))
            results["err_400_bad_line"] = raw_exchange(port, b"BADREQUEST\r\n\r\n")
            results["err_400_bad_cl"] = raw_exchange(
                port, http_req("POST", "/kv/x", extra_headers=[("Content-Length", "abc")])
            )
            results["err_400_dup_cl"] = raw_exchange(
                port,
                http_req(
                    "POST",
                    "/kv/x",
                    extra_headers=[("Content-Length", "0"), ("content-length", "0")],
                ),
            )
            results["err_400_bad_pct"] = raw_exchange(port, http_req("GET", "/echo/%ZZ"))
            results["err_413"] = raw_exchange(
                port, http_req("POST", "/kv/big", extra_headers=[("Content-Length", "65537")])
            )
            big_hdr = http_req(
                "GET", "/health", extra_headers=[("X-Pad", "A" * 9000)]
            )
            results["err_431"] = raw_exchange(port, big_hdr)
            results["err_431_no_crlf"] = raw_exchange(
                port, b"GET /health HTTP/1.1\r\nX-Pad: " + b"A" * 9000
            )

            # 3. Fragmented TCP delivery (2-byte chunks)
            frag_req = http_req(
                "POST",
                "/kv/frag",
                b"chunked-body-12345",
                extra_headers=[("cOnTeNt-LeNgTh", " 18 ")],
            )
            results["frag_post"] = raw_exchange(port, frag_req, chunk_size=2, delay_s=0.001)
            results["frag_get"] = raw_exchange(port, http_req("GET", "/kv/frag"))

            # 4. Slowloris / read timeout (must time out cleanly and NOT wedge server!)
            with socket.create_connection(("127.0.0.1", port), timeout=5.0) as s:
                s.sendall(b"GET /he")
                time.sleep(0.30)  # > read_timeout_ms (150 ms)
            results["after_slowloris"] = raw_exchange(port, http_req("GET", "/health"))

            # 5. Abrupt client disconnects / SIGPIPE resistance
            # 5a. Connect and immediately close (0-byte EOF)
            with socket.create_connection(("127.0.0.1", port), timeout=5.0):
                pass
            # 5b. Send header promising 100 bytes, send 10 bytes, close mid-body
            with socket.create_connection(("127.0.0.1", port), timeout=5.0) as s:
                s.sendall(
                    b"POST /kv/half HTTP/1.1\r\nContent-Length: 100\r\n\r\n0123456789"
                )
            results["after_eof_half"] = raw_exchange(port, http_req("GET", "/health"))
            # 5c. Send valid request then RST immediately before reading response.
            # Depending on loopback scheduling, RST may abort recv (uncounted) or
            # race with send/write_bytes (counted, testing EPIPE/SIGPIPE resistance).
            with socket.create_connection(("127.0.0.1", port), timeout=5.0) as s:
                s.setsockopt(
                    socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0)
                )
                s.sendall(http_req("GET", "/echo/" + "Z" * 4000))
            time.sleep(0.05)
            results["after_rst"] = raw_exchange(port, http_req("GET", "/health"))

            # 6. Burst of 100 sequential requests
            burst_ok = 0
            for i in range(100):
                r = raw_exchange(port, http_req("POST", f"/kv/b{i}", f"v{i}".encode("ascii")))
                if r.startswith(b"HTTP/1.1 201 Created\r\n"):
                    burst_ok += 1
            results["burst_count"] = str(burst_ok).encode("ascii")
            results["burst_check"] = raw_exchange(port, http_req("GET", "/kv/b99"))

            # 7. Clean POST /shutdown
            results["shutdown"] = raw_exchange(port, http_req("POST", "/shutdown"))
            rc = proc.wait(timeout=5.0)
            if rc != 0:
                raise RuntimeError(f"[{name}] expected exit 0 on shutdown, got {rc}")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=2.0)

    # 8. Also test max_requests exit lifecycle (exits 0 after 2 requests without /shutdown)
    with tempfile.TemporaryDirectory() as td:
        port_file = Path(td) / "port2.txt"
        proc = subprocess.Popen(
            cmd_prefix + ["0", str(port_file), "200", "100", "2"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:
            port = wait_port(port_file, proc)
            r1 = raw_exchange(port, http_req("GET", "/health"))
            r2 = raw_exchange(port, http_req("GET", "/health"))
            rc = proc.wait(timeout=5.0)
            if rc != 0 or b'"requests":1' not in r1 or b'"requests":2' not in r2:
                raise RuntimeError(f"[{name}] max_requests failed rc={rc} r1={r1!r} r2={r2!r}")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=2.0)

    # 9. CLI usage error check
    bad = subprocess.run(cmd_prefix + ["bad"], capture_output=True)
    if bad.returncode != 2:
        raise RuntimeError(f"[{name}] expected exit 2 on bad CLI args, got {bad.returncode}")
    results["cli_err_stderr"] = bad.stderr

    return results


def main(argv: List[str]) -> int:
    if len(argv) != 4:
        print("usage: test_http.py <bin_def> <bin_opt> <ref_py>", file=sys.stderr)
        return 2
    bin_def, bin_opt, ref_py = argv[1:4]
    ref_res = run_suite_against("ref", ["python3", ref_py])
    def_res = run_suite_against("def", [bin_def])
    opt_res = run_suite_against("opt", [bin_opt])

    passed = 0
    failed = 0
    for key in sorted(ref_res.keys()):
        if key == "after_rst":
            # Verify every server survived the abrupt RST and returned a valid
            # /health JSON response with requests in {25, 26} (RST may arrive
            # before read completes or during write).
            ok = True
            for tag, res in (("ref", ref_res), ("def", def_res), ("opt", opt_res)):
                raw = res[key]
                valid = raw in (
                    b'HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 29\r\nConnection: close\r\n\r\n{"status":"ok","requests":25}',
                    b'HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 29\r\nConnection: close\r\n\r\n{"status":"ok","requests":26}',
                )
                if not valid:
                    print(f"FAIL [{key}] ({tag}): unexpected {raw!r}")
                    ok = False
            if ok:
                passed += 1
            else:
                failed += 1
            continue
        if ref_res[key] == def_res[key] == opt_res[key]:
            passed += 1
        else:
            print(f"FAIL [{key}]:")
            print(f"  ref={ref_res[key]!r}")
            print(f"  def={def_res[key]!r}")
            print(f"  opt={opt_res[key]!r}")
            failed += 1

    # Spot-check key invariants directly
    assert b'"requests":1' in ref_res["health_1"], ref_res["health_1"]
    assert ref_res["echo_utf8"].endswith("你好,Rattle!".encode("utf-8")), ref_res["echo_utf8"]
    assert ref_res["kv_post"].startswith(b"HTTP/1.1 201 Created"), ref_res["kv_post"]
    assert ref_res["kv_get_2"].endswith("更新后-值".encode("utf-8")), ref_res["kv_get_2"]
    assert ref_res["err_413"].startswith(b"HTTP/1.1 413 Payload Too Large"), ref_res["err_413"]
    assert ref_res["err_431"].startswith(b"HTTP/1.1 431 Request Header Fields Too Large"), ref_res["err_431"]
    assert ref_res["err_431_no_crlf"].startswith(b"HTTP/1.1 431 Request Header Fields Too Large"), ref_res["err_431_no_crlf"]
    assert ref_res["frag_get"].endswith(b"chunked-body-12345"), ref_res["frag_get"]
    assert ref_res["burst_count"] == b"100", ref_res["burst_count"]
    assert ref_res["shutdown"].endswith(b"BYE"), ref_res["shutdown"]
    assert b'"requests":23' in ref_res["after_slowloris"], ref_res["after_slowloris"]
    assert b'"requests":24' in ref_res["after_eof_half"], ref_res["after_eof_half"]

    print(f"==> Summary: {passed} passed, {failed} failed (across ref, def, opt; + max_requests & 100-req burst)")
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
