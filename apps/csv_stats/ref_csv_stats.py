#!/usr/bin/env python3
"""Independent Python reference implementation for apps/csv_stats.

Implements the exact specification documented in apps/csv_stats/README.md.
"""

from __future__ import annotations

import sys
from dataclasses import dataclass
from typing import List, Tuple

BYTE_LF = 0x0A
BYTE_CR = 0x0D
BYTE_QUOTE = 0x22
BYTE_COMMA = 0x2C

RECORD_OK = 0
RECORD_UNCLOSED_QUOTE = 1
RECORD_STRAY_QUOTE = 2
RECORD_TRAILING_AFTER_QUOTE = 3

REASON_TEXT = {
    RECORD_UNCLOSED_QUOTE: "unclosed_quote: reached EOF inside quoted field",
    RECORD_STRAY_QUOTE: "malformed_quote: unexpected quote in unquoted field",
    RECORD_TRAILING_AFTER_QUOTE: "malformed_quote: unexpected character after closing quote",
}


@dataclass
class Anomaly:
    record_num: int
    start_line: int
    reason: str


def is_crlf(data: bytes, pos: int) -> bool:
    return pos + 1 < len(data) and data[pos] == BYTE_CR and data[pos + 1] == BYTE_LF


def skip_to_next_line(data: bytes, pos: int, line: int) -> Tuple[int, int]:
    n = len(data)
    while pos < n:
        if is_crlf(data, pos):
            return pos + 2, line + 1
        if data[pos] == BYTE_LF:
            return pos + 1, line + 1
        pos += 1
    return pos, line


def parse_record(data: bytes, pos: int, line: int) -> Tuple[int, int, int, List[bytes]]:
    n = len(data)
    fields: List[bytes] = []
    more_fields = True
    while more_fields:
        more_fields = False
        buf = bytearray()
        if pos < n and data[pos] == BYTE_QUOTE:
            pos += 1
            closed = False
            while pos < n:
                b = data[pos]
                if b == BYTE_QUOTE:
                    if pos + 1 < n and data[pos + 1] == BYTE_QUOTE:
                        buf.append(BYTE_QUOTE)
                        pos += 2
                    else:
                        pos += 1
                        closed = True
                        break
                elif is_crlf(data, pos):
                    buf.extend(b"\r\n")
                    pos += 2
                    line += 1
                elif b == BYTE_LF:
                    buf.append(BYTE_LF)
                    pos += 1
                    line += 1
                else:
                    buf.append(b)
                    pos += 1
            if not closed:
                return pos, line, RECORD_UNCLOSED_QUOTE, fields
            fields.append(bytes(buf))
            if pos < n:
                nxt = data[pos]
                if nxt == BYTE_COMMA:
                    pos += 1
                    more_fields = True
                elif is_crlf(data, pos):
                    pos += 2
                    line += 1
                elif nxt == BYTE_LF:
                    pos += 1
                    line += 1
                else:
                    pos, line = skip_to_next_line(data, pos, line)
                    return pos, line, RECORD_TRAILING_AFTER_QUOTE, fields
        else:
            while pos < n:
                b = data[pos]
                if b == BYTE_COMMA:
                    pos += 1
                    more_fields = True
                    break
                elif is_crlf(data, pos):
                    pos += 2
                    line += 1
                    break
                elif b == BYTE_LF:
                    pos += 1
                    line += 1
                    break
                elif b == BYTE_QUOTE:
                    pos, line = skip_to_next_line(data, pos, line)
                    return pos, line, RECORD_STRAY_QUOTE, fields
                else:
                    buf.append(b)
                    pos += 1
            fields.append(bytes(buf))
    return pos, line, RECORD_OK, fields


def analyze(path: str, data: bytes) -> bytes:
    headers: List[bytes] = []
    empty_counts: List[int] = []
    anomalies: List[Anomaly] = []
    total_rows = 0
    valid_rows = 0
    anomalous_rows = 0

    n = len(data)
    if n > 0:
        pos = 0
        line = 1
        hdr_start = line
        pos, line, status, hdr_fields = parse_record(data, pos, line)
        if status != RECORD_OK:
            anomalies.append(Anomaly(0, hdr_start, REASON_TEXT[status]))
        else:
            headers = hdr_fields
            col_count = len(headers)
            empty_counts = [0] * col_count
            record_num = 0
            while pos < n:
                record_num += 1
                total_rows += 1
                start_line = line
                pos, line, status, fields = parse_record(data, pos, line)
                if status != RECORD_OK:
                    anomalous_rows += 1
                    anomalies.append(Anomaly(record_num, start_line, REASON_TEXT[status]))
                    if status == RECORD_UNCLOSED_QUOTE:
                        break
                elif len(fields) != col_count:
                    anomalous_rows += 1
                    anomalies.append(
                        Anomaly(
                            record_num,
                            start_line,
                            f"wrong column count (got {len(fields)}, expected {col_count})",
                        )
                    )
                else:
                    valid_rows += 1
                    for idx, val in enumerate(fields):
                        if len(val) == 0:
                            empty_counts[idx] += 1

    out = bytearray()
    out.extend(f"file: {path}\n".encode("utf-8"))
    out.extend(f"columns: {len(headers)}\n".encode("utf-8"))
    out.extend(b"headers:\n")
    for idx, h in enumerate(headers):
        out.extend(f"  [{idx}] ".encode("utf-8"))
        out.extend(h)
        out.extend(b"\n")
    out.extend(f"total_rows: {total_rows}\n".encode("utf-8"))
    out.extend(f"valid_rows: {valid_rows}\n".encode("utf-8"))
    out.extend(f"anomalous_rows: {anomalous_rows}\n".encode("utf-8"))
    out.extend(b"empty_counts:\n")
    for idx, h in enumerate(headers):
        out.extend(f"  [{idx}] ".encode("utf-8"))
        out.extend(h)
        out.extend(f": {empty_counts[idx]}\n".encode("utf-8"))
    out.extend(f"anomalies: {len(anomalies)}\n".encode("utf-8"))
    for a in anomalies:
        out.extend(f"  - record {a.record_num} (line {a.start_line}): {a.reason}\n".encode("utf-8"))
    return bytes(out)


def main(argv: List[str]) -> int:
    if len(argv) != 2:
        sys.stderr.buffer.write(b"error: usage: csv_stats <file.csv>\n")
        return 2
    path = argv[1]
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        sys.stderr.buffer.write(f"error: failed to read file: {path}\n".encode("utf-8"))
        return 1
    sys.stdout.buffer.write(analyze(path, data))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
