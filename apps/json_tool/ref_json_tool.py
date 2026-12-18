#!/usr/bin/env python3
"""Independent Python 3 reference implementation for apps/json_tool.

Implements the exact RFC-8259 specification documented in apps/json_tool/README.md.
"""

from __future__ import annotations

import sys
from dataclasses import dataclass
from typing import Any, List, Tuple

MAX_DEPTH = 64

VAL_NULL = "null"
VAL_BOOL = "boolean"
VAL_NUMBER = "number"
VAL_STRING = "string"
VAL_ARRAY = "array"
VAL_OBJECT = "object"


class JsonParseError(Exception):
    def __init__(self, line: int, col: int, msg: str) -> None:
        super().__init__(msg)
        self.line = line
        self.col = col
        self.msg = msg


@dataclass
class NumberLexeme:
    raw: bytes


class Parser:
    def __init__(self, data: bytes) -> None:
        self.data = data
        self.n = len(data)
        self.pos = 0
        self.line = 1
        self.col = 1

    def skip_ws(self) -> None:
        d = self.data
        n = self.n
        while self.pos < n:
            b = d[self.pos]
            if b == 0x0D and self.pos + 1 < n and d[self.pos + 1] == 0x0A:
                self.pos += 2
                self.line += 1
                self.col = 1
            elif b == 0x0A:
                self.pos += 1
                self.line += 1
                self.col = 1
            elif b in (0x20, 0x09, 0x0D):
                self.pos += 1
                self.col += 1
            else:
                break

    def parse_hex4(self) -> int:
        if self.pos + 4 > self.n:
            return -1
        val = 0
        for _ in range(4):
            b = self.data[self.pos]
            if 0x30 <= b <= 0x39:
                d = b - 0x30
            elif 0x41 <= b <= 0x46:
                d = b - 0x37
            elif 0x61 <= b <= 0x66:
                d = b - 0x57
            else:
                return -1
            val = val * 16 + d
            self.pos += 1
            self.col += 1
        return val

    def parse_string(self) -> bytes:
        if self.pos >= self.n or self.data[self.pos] != 0x22:
            raise JsonParseError(self.line, self.col, "expected string")
        self.pos += 1
        self.col += 1
        out = bytearray()
        while self.pos < self.n:
            b = self.data[self.pos]
            if b == 0x22:
                self.pos += 1
                self.col += 1
                return bytes(out)
            if b < 0x20:
                raise JsonParseError(self.line, self.col, "unescaped control character in string")
            if b == 0x5C:
                esc_line, esc_col = self.line, self.col
                self.pos += 1
                self.col += 1
                if self.pos >= self.n:
                    raise JsonParseError(esc_line, esc_col, "unclosed escape sequence")
                e = self.data[self.pos]
                self.pos += 1
                self.col += 1
                simple = {
                    0x22: 0x22,
                    0x5C: 0x5C,
                    0x2F: 0x2F,
                    ord("b"): 0x08,
                    ord("f"): 0x0C,
                    ord("n"): 0x0A,
                    ord("r"): 0x0D,
                    ord("t"): 0x09,
                }
                if e in simple:
                    out.append(simple[e])
                elif e == ord("u"):
                    h1 = self.parse_hex4()
                    if h1 < 0:
                        raise JsonParseError(esc_line, esc_col, "invalid unicode escape")
                    if 0xD800 <= h1 <= 0xDBFF:
                        if (
                            self.pos + 1 >= self.n
                            or self.data[self.pos] != 0x5C
                            or self.data[self.pos + 1] != ord("u")
                        ):
                            raise JsonParseError(esc_line, esc_col, "lone high surrogate")
                        self.pos += 2
                        self.col += 2
                        h2 = self.parse_hex4()
                        if not (0xDC00 <= h2 <= 0xDFFF):
                            raise JsonParseError(esc_line, esc_col, "invalid low surrogate")
                        cp = 0x10000 + ((h1 - 0xD800) << 10) + (h2 - 0xDC00)
                        out.extend(chr(cp).encode("utf-8"))
                    elif 0xDC00 <= h1 <= 0xDFFF:
                        raise JsonParseError(esc_line, esc_col, "lone low surrogate")
                    else:
                        out.extend(chr(h1).encode("utf-8"))
                else:
                    raise JsonParseError(esc_line, esc_col, "invalid escape sequence")
            else:
                out.append(b)
                self.pos += 1
                self.col += 1
        raise JsonParseError(self.line, self.col, "unclosed string")

    def parse_number(self) -> NumberLexeme:
        start_pos, start_line, start_col = self.pos, self.line, self.col
        d = self.data
        n = self.n
        if self.pos < n and d[self.pos] == ord("-"):
            self.pos += 1
            self.col += 1
        if self.pos >= n:
            raise JsonParseError(start_line, start_col, "invalid number")
        first = d[self.pos]
        if first == ord("0"):
            self.pos += 1
            self.col += 1
            if self.pos < n and 0x30 <= d[self.pos] <= 0x39:
                raise JsonParseError(start_line, start_col, "leading zero in number")
        elif 0x31 <= first <= 0x39:
            self.pos += 1
            self.col += 1
            while self.pos < n and 0x30 <= d[self.pos] <= 0x39:
                self.pos += 1
                self.col += 1
        else:
            raise JsonParseError(start_line, start_col, "invalid number")
        if self.pos < n and d[self.pos] == ord("."):
            self.pos += 1
            self.col += 1
            if self.pos >= n or not (0x30 <= d[self.pos] <= 0x39):
                raise JsonParseError(self.line, self.col, "expected digit after decimal point")
            while self.pos < n and 0x30 <= d[self.pos] <= 0x39:
                self.pos += 1
                self.col += 1
        if self.pos < n and d[self.pos] in (ord("e"), ord("E")):
            self.pos += 1
            self.col += 1
            if self.pos < n and d[self.pos] in (ord("+"), ord("-")):
                self.pos += 1
                self.col += 1
            if self.pos >= n or not (0x30 <= d[self.pos] <= 0x39):
                raise JsonParseError(self.line, self.col, "expected digit in exponent")
            while self.pos < n and 0x30 <= d[self.pos] <= 0x39:
                self.pos += 1
                self.col += 1
        return NumberLexeme(d[start_pos : self.pos])

    def parse_array(self, depth: int) -> List[Any]:
        if depth >= MAX_DEPTH:
            raise JsonParseError(self.line, self.col, "nesting depth limit exceeded")
        self.pos += 1
        self.col += 1
        self.skip_ws()
        out: List[Any] = []
        if self.pos < self.n and self.data[self.pos] == ord("]"):
            self.pos += 1
            self.col += 1
            return out
        while True:
            out.append(self.parse_value(depth + 1))
            self.skip_ws()
            if self.pos >= self.n:
                raise JsonParseError(self.line, self.col, "unclosed array")
            b = self.data[self.pos]
            if b == ord(","):
                self.pos += 1
                self.col += 1
                self.skip_ws()
                if self.pos < self.n and self.data[self.pos] == ord("]"):
                    raise JsonParseError(self.line, self.col, "trailing comma in array")
            elif b == ord("]"):
                self.pos += 1
                self.col += 1
                return out
            else:
                raise JsonParseError(self.line, self.col, "expected ',' or ']' in array")

    def parse_object(self, depth: int) -> List[Tuple[bytes, Any]]:
        if depth >= MAX_DEPTH:
            raise JsonParseError(self.line, self.col, "nesting depth limit exceeded")
        self.pos += 1
        self.col += 1
        self.skip_ws()
        pairs: List[Tuple[bytes, Any]] = []
        if self.pos < self.n and self.data[self.pos] == ord("}"):
            self.pos += 1
            self.col += 1
            return pairs
        while True:
            if self.pos >= self.n or self.data[self.pos] != 0x22:
                raise JsonParseError(self.line, self.col, "expected string key in object")
            key = self.parse_string()
            self.skip_ws()
            if self.pos >= self.n or self.data[self.pos] != ord(":"):
                raise JsonParseError(self.line, self.col, "expected ':' after object key")
            self.pos += 1
            self.col += 1
            val = self.parse_value(depth + 1)
            pairs.append((key, val))
            self.skip_ws()
            if self.pos >= self.n:
                raise JsonParseError(self.line, self.col, "unclosed object")
            b = self.data[self.pos]
            if b == ord(","):
                self.pos += 1
                self.col += 1
                self.skip_ws()
                if self.pos < self.n and self.data[self.pos] == ord("}"):
                    raise JsonParseError(self.line, self.col, "trailing comma in object")
            elif b == ord("}"):
                self.pos += 1
                self.col += 1
                return pairs
            else:
                raise JsonParseError(self.line, self.col, "expected ',' or '}' in object")

    def parse_value(self, depth: int) -> Any:
        self.skip_ws()
        if self.pos >= self.n:
            raise JsonParseError(self.line, self.col, "unexpected end of input")
        b = self.data[self.pos]
        if b == ord("{"):
            return self.parse_object(depth)
        if b == ord("["):
            return self.parse_array(depth)
        if b == 0x22:
            return self.parse_string()
        if b == ord("-") or 0x30 <= b <= 0x39:
            return self.parse_number()
        if self.data.startswith(b"true", self.pos):
            self.pos += 4
            self.col += 4
            return True
        if self.data.startswith(b"false", self.pos):
            self.pos += 5
            self.col += 5
            return False
        if self.data.startswith(b"null", self.pos):
            self.pos += 4
            self.col += 4
            return None
        if b in (ord("t"), ord("f"), ord("n")):
            raise JsonParseError(self.line, self.col, "invalid token")
        raise JsonParseError(self.line, self.col, "unexpected character")

    def parse(self) -> Any:
        self.skip_ws()
        if self.pos >= self.n:
            raise JsonParseError(self.line, self.col, "empty input")
        root = self.parse_value(0)
        self.skip_ws()
        if self.pos < self.n:
            raise JsonParseError(self.line, self.col, "trailing characters after root value")
        return root


def format_escaped_string(raw: bytes) -> bytes:
    out = bytearray(b'"')
    for b in raw:
        if b == 0x22:
            out.extend(b'\\"')
        elif b == 0x5C:
            out.extend(b"\\\\")
        elif b == 0x08:
            out.extend(b"\\b")
        elif b == 0x0C:
            out.extend(b"\\f")
        elif b == 0x0A:
            out.extend(b"\\n")
        elif b == 0x0D:
            out.extend(b"\\r")
        elif b == 0x09:
            out.extend(b"\\t")
        elif b < 0x20:
            out.extend(f"\\u00{b:02x}".encode("ascii"))
        else:
            out.append(b)
    out.append(0x22)
    return bytes(out)


@dataclass
class JsonObj:
    pairs: List[Tuple[bytes, Any]]


def parse_json_bytes(data: bytes) -> Any:
    class ObjParser(Parser):
        def parse_object(self, depth: int) -> JsonObj:  # type: ignore[override]
            return JsonObj(super().parse_object(depth))

    return ObjParser(data).parse()


def format_val(val: Any) -> bytes:
    if val is None:
        return b"null"
    if isinstance(val, bool):
        return b"true" if val else b"false"
    if isinstance(val, NumberLexeme):
        return val.raw
    if isinstance(val, bytes):
        return format_escaped_string(val)
    if isinstance(val, JsonObj):
        inner = b",".join(format_escaped_string(k) + b":" + format_val(v) for k, v in val.pairs)
        return b"{" + inner + b"}"
    if isinstance(val, list):
        return b"[" + b",".join(format_val(elem) for elem in val) + b"]"
    raise AssertionError(f"unexpected value: {val!r}")


def value_type(val: Any) -> str:
    if val is None:
        return VAL_NULL
    if isinstance(val, bool):
        return VAL_BOOL
    if isinstance(val, NumberLexeme):
        return VAL_NUMBER
    if isinstance(val, bytes):
        return VAL_STRING
    if isinstance(val, JsonObj):
        return VAL_OBJECT
    if isinstance(val, list):
        return VAL_ARRAY
    raise AssertionError(f"unexpected value: {val!r}")


def compute_stats(root: Any) -> bytes:
    counts = {
        "objects": 0,
        "arrays": 0,
        "strings": 0,
        "numbers": 0,
        "booleans": 0,
        "nulls": 0,
    }
    total = 0
    max_depth = 0

    def walk(val: Any, depth: int) -> None:
        nonlocal total, max_depth
        if depth > max_depth:
            max_depth = depth
        total += 1
        if val is None:
            counts["nulls"] += 1
        elif isinstance(val, bool):
            counts["booleans"] += 1
        elif isinstance(val, NumberLexeme):
            counts["numbers"] += 1
        elif isinstance(val, bytes):
            counts["strings"] += 1
        elif isinstance(val, JsonObj):
            counts["objects"] += 1
            for _k, v in val.pairs:
                walk(v, depth + 1)
        elif isinstance(val, list):
            counts["arrays"] += 1
            for elem in val:
                walk(elem, depth + 1)

    walk(root, 0)
    lines = [
        f"top_type: {value_type(root)}",
        f"objects: {counts['objects']}",
        f"arrays: {counts['arrays']}",
        f"strings: {counts['strings']}",
        f"numbers: {counts['numbers']}",
        f"booleans: {counts['booleans']}",
        f"nulls: {counts['nulls']}",
        f"total_values: {total}",
        f"max_depth: {max_depth}",
    ]
    return ("\n".join(lines) + "\n").encode("utf-8")


def parse_array_index(seg: bytes, count: int) -> int:
    if not seg:
        return -1
    if seg == b"0":
        return 0 if count > 0 else -1
    if not (0x31 <= seg[0] <= 0x39):
        return -1
    if not all(0x30 <= b <= 0x39 for b in seg):
        return -1
    val = int(seg.decode("ascii"))
    return val if val < count else -1


def resolve_path(root: Any, path_bytes: bytes) -> Tuple[str, Any]:
    if not path_bytes:
        return "invalid", None
    if path_bytes == b".":
        return "ok", root
    parts = path_bytes.split(b".")
    if any(len(p) == 0 for p in parts):
        return "invalid", None
    cur = root
    for seg in parts:
        if isinstance(cur, JsonObj):
            found = False
            for k, v in reversed(cur.pairs):
                if k == seg:
                    cur = v
                    found = True
                    break
            if not found:
                return "missing", None
        elif isinstance(cur, list):
            idx = parse_array_index(seg, len(cur))
            if idx < 0:
                return "missing", None
            cur = cur[idx]
        else:
            return "missing", None
    return "ok", cur


def usage() -> int:
    sys.stderr.buffer.write(
        b"error: usage: json_tool <validate|stats|format|get> <file.json> [path]\n"
    )
    return 2


def main(argv: List[str]) -> int:
    argc = len(argv)
    if argc < 3 or argc > 4:
        return usage()
    cmd = argv[1]
    if cmd == "get":
        if argc != 4:
            return usage()
    elif cmd in ("validate", "stats", "format"):
        if argc != 3:
            return usage()
    else:
        return usage()

    path = argv[2]
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        sys.stderr.buffer.write(f"error: failed to read file: {path}\n".encode("utf-8"))
        return 1

    try:
        root = parse_json_bytes(data)
    except JsonParseError as e:
        sys.stderr.buffer.write(
            f"error: line {e.line}, col {e.col}: {e.msg}\n".encode("utf-8")
        )
        return 1

    if cmd == "validate":
        sys.stdout.buffer.write(b"OK\n")
    elif cmd == "stats":
        sys.stdout.buffer.write(compute_stats(root))
    elif cmd == "format":
        sys.stdout.buffer.write(format_val(root) + b"\n")
    elif cmd == "get":
        qpath = argv[3]
        status, val = resolve_path(root, qpath.encode("utf-8"))
        if status == "ok":
            sys.stdout.buffer.write(format_val(val) + b"\n")
        elif status == "invalid":
            sys.stderr.buffer.write(f"error: invalid path: {qpath}\n".encode("utf-8"))
            return 1
        else:
            sys.stderr.buffer.write(f"error: path not found: {qpath}\n".encode("utf-8"))
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
