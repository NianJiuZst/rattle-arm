#!/usr/bin/env python3
"""Independent Python 3 reference server for apps/http_server.

Implements the exact CLI, HTTP/1.1 framing, limits, routes, status codes, and
lifecycle documented in apps/http_server/README.md.
"""

from __future__ import annotations

import os
import signal
import socket
import sys
from typing import Dict, Optional, Tuple

MAX_HEADER_BYTES = 8192
MAX_BODY_BYTES = 65536

REASON = {
    200: "OK",
    201: "Created",
    400: "Bad Request",
    404: "Not Found",
    405: "Method Not Allowed",
    413: "Payload Too Large",
    431: "Request Header Fields Too Large",
}


def build_response(status: int, content_type: str, body: bytes) -> bytes:
    head = (
        f"HTTP/1.1 {status} {REASON.get(status, 'Internal Server Error')}\r\n"
        f"Content-Type: {content_type}\r\n"
        f"Content-Length: {len(body)}\r\n"
        f"Connection: close\r\n\r\n"
    ).encode("ascii")
    return head + body


def build_text(status: int, text: str) -> bytes:
    return build_response(status, "text/plain; charset=utf-8", text.encode("utf-8"))


def decode_percent(raw: bytes) -> Optional[bytes]:
    out = bytearray()
    i = 0
    n = len(raw)
    while i < n:
        b = raw[i]
        if b == 0x25:
            if i + 2 >= n:
                return None
            try:
                val = int(raw[i + 1 : i + 3].decode("ascii"), 16)
            except (UnicodeDecodeError, ValueError):
                return None
            out.append(val)
            i += 3
        else:
            out.append(b)
            i += 1
    return bytes(out)


def parse_headers(buf: bytes, header_end: int) -> Tuple[int, str, bytes, int]:
    if header_end > MAX_HEADER_BYTES:
        return 431, "", b"", 0
    if header_end < 4:
        return 400, "", b"", 0
    lines = buf[: header_end - 2].split(b"\r\n")
    if len(lines) < 2 or lines[-1] != b"":
        return 400, "", b"", 0
    req_line = lines[0]
    parts = req_line.split(b" ")
    if len(parts) != 3:
        return 400, "", b"", 0
    method_b, target_b, ver_b = parts
    if not method_b or not target_b or target_b[0:1] != b"/" or ver_b != b"HTTP/1.1":
        return 400, "", b"", 0

    saw_cl = False
    cl_val = 0
    for hline in lines[1:-1]:
        colon = hline.find(b":")
        if colon <= 0:
            return 400, "", b"", 0
        hname = hline[:colon]
        if any(b <= 32 or b >= 127 for b in hname):
            return 400, "", b"", 0
        if hname.lower() == b"content-length":
            if saw_cl:
                return 400, "", b"", 0
            val_b = hline[colon + 1 :].strip(b" \t")
            if not val_b or any(b < 48 or b > 57 for b in val_b):
                return 400, "", b"", 0
            cl_val = int(val_b.decode("ascii"))
            if cl_val > MAX_BODY_BYTES:
                return 413, "", b"", 0
            saw_cl = True

    return 0, method_b.decode("latin1"), target_b, cl_val


def route_request(
    method: str, target: bytes, body: bytes, kv: Dict[bytes, bytes], req_num: int
) -> Tuple[bytes, bool]:
    if target == b"/health":
        if method != "GET":
            return build_text(405, "Method Not Allowed"), False
        payload = f'{{"status":"ok","requests":{req_num}}}'.encode("utf-8")
        return build_response(200, "application/json", payload), False
    if target == b"/shutdown":
        if method != "POST":
            return build_text(405, "Method Not Allowed"), False
        return build_text(200, "BYE"), True
    if target.startswith(b"/echo/"):
        if method != "GET":
            return build_text(405, "Method Not Allowed"), False
        dec = decode_percent(target[6:])
        if dec is None:
            return build_text(400, "Bad Request"), False
        return build_response(200, "text/plain; charset=utf-8", dec), False
    if target.startswith(b"/kv/"):
        key = decode_percent(target[4:])
        if key is None or len(key) == 0:
            return build_text(400, "Bad Request"), False
        if method == "POST":
            kv[key] = body
            return build_text(201, "OK"), False
        if method == "GET":
            if key in kv:
                return build_response(200, "text/plain; charset=utf-8", kv[key]), False
            return build_text(404, "Not Found"), False
        if method == "DELETE":
            if key in kv:
                del kv[key]
                return build_text(200, "DELETED"), False
            return build_text(404, "Not Found"), False
        return build_text(405, "Method Not Allowed"), False
    return build_text(404, "Not Found"), False


def handle_client(
    conn: socket.socket, kv: Dict[bytes, bytes], next_req_num: int, read_timeout_ms: int
) -> int:
    conn.settimeout(read_timeout_ms / 1000.0)
    buf = bytearray()
    hdr_end = -1
    too_large = False
    try:
        while hdr_end < 0 and not too_large:
            chunk = conn.recv(4096)
            if not chunk:
                return 0
            buf.extend(chunk)
            idx = buf.find(b"\r\n\r\n")
            if idx >= 0:
                hdr_end = idx + 4
            elif len(buf) > MAX_HEADER_BYTES:
                too_large = True
    except OSError:
        return 0

    try:
        if too_large:
            try:
                conn.sendall(build_text(431, "Request Header Fields Too Large"))
            except OSError:
                pass
            return 1
        status, method, target, cl = parse_headers(bytes(buf), hdr_end)
        if status != 0:
            try:
                conn.sendall(build_text(status, REASON[status]))
            except OSError:
                pass
            return 1
        body = bytearray(buf[hdr_end : hdr_end + cl])
        while len(body) < cl:
            remain = cl - len(body)
            chunk = conn.recv(min(4096, remain))
            if not chunk:
                return 0
            body.extend(chunk[:remain])
        resp, shutdown = route_request(method, target, bytes(body), kv, next_req_num)
        try:
            conn.sendall(resp)
        except OSError:
            pass
        return 2 if shutdown else 1
    except OSError:
        return 0
    finally:
        conn.close()


def usage() -> int:
    sys.stderr.buffer.write(
        b"error: usage: http_server <port> <port_file> <read_timeout_ms> <accept_timeout_ms> <max_requests>\n"
    )
    return 2


def parse_nonneg(s: str, max_val: int) -> int:
    if not s or not all("0" <= c <= "9" for c in s):
        return -1
    v = int(s)
    return v if v <= max_val else -1


def main(argv: list[str]) -> int:
    if hasattr(signal, "SIGPIPE"):
        signal.signal(signal.SIGPIPE, signal.SIG_IGN)
    if len(argv) != 6:
        return usage()
    port = parse_nonneg(argv[1], 65535)
    port_file = argv[2]
    read_to = parse_nonneg(argv[3], 600000)
    accept_to = parse_nonneg(argv[4], 600000)
    max_req = parse_nonneg(argv[5], 100000000)
    if port < 0 or read_to <= 0 or accept_to < 0 or max_req < 0:
        return usage()

    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        srv.bind(("127.0.0.1", port))
        srv.listen(128)
    except OSError:
        srv.close()
        sys.stderr.buffer.write(b"error: failed to bind TCP listener\n")
        return 1
    if accept_to > 0:
        srv.settimeout(accept_to / 1000.0)
    bound_port = srv.getsockname()[1]
    try:
        with open(port_file, "w", encoding="utf-8") as f:
            f.write(f"{bound_port}\n")
    except OSError:
        srv.close()
        sys.stderr.buffer.write(b"error: failed to write port file\n")
        return 1

    kv: Dict[bytes, bytes] = {}
    handled = 0
    stop = False
    try:
        while not stop and (max_req == 0 or handled < max_req):
            try:
                conn, _addr = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                continue
            rc = handle_client(conn, kv, handled + 1, read_to)
            if rc == 1:
                handled += 1
            elif rc == 2:
                handled += 1
                stop = True
    finally:
        srv.close()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
