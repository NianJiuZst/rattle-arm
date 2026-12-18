#!/usr/bin/env python3
"""Independent Python 3 reference implementation for `apps/text_diff`.

Matches the exact documented specification:
  - Split bytes on LF (0x0A); preserve CR (0x0D) inside line content.
  - Line equality requires identical bytes AND identical trailing-LF flag.
  - Longest common prefix trimmed first, then longest common suffix.
  - Forward Myers O((N+M)D) shortest-edit-script with
    `down = (k == -d) or (k != d and V[k - 1] < V[k + 1])`.
  - Within each contiguous non-equal run between EQUAL lines, emit DELETE ops
    before INSERT ops while preserving relative order.
  - Standard POSIX/GNU unified diff format with `\\ No newline at end of file`.
  - Exit codes: 0 (identical), 1 (different), 2 (error).
"""

from __future__ import annotations

from dataclasses import dataclass
import os
import re
import sys
from typing import List, Optional, Tuple

MAX_FILE_BYTES = 16 * 1024 * 1024
MAX_LINES = 65536
MAX_EDIT_DIST = 2048
MAX_CONTEXT = 1_000_000_000

OP_EQUAL = 0
OP_DELETE = 1
OP_INSERT = 2

HUNK_RE = re.compile(rb"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@\n$")


@dataclass(frozen=True)
class Line:
    content: bytes
    has_nl: bool


def split_lines(data: bytes) -> List[Line]:
    if not data:
        return []
    out: List[Line] = []
    start = 0
    total = len(data)
    while start < total:
        nl = data.find(b"\n", start)
        if nl == -1:
            out.append(Line(content=data[start:], has_nl=False))
            break
        out.append(Line(content=data[start:nl], has_nl=True))
        start = nl + 1
    return out


def canonicalize_mid(rev_mid: List[Tuple[int, int, int]]) -> List[Tuple[int, int, int]]:
    out: List[Tuple[int, int, int]] = []
    dels: List[Tuple[int, int, int]] = []
    inss: List[Tuple[int, int, int]] = []
    for op in reversed(rev_mid):
        kind = op[0]
        if kind == OP_EQUAL:
            out.extend(dels)
            out.extend(inss)
            dels.clear()
            inss.clear()
            out.append(op)
        elif kind == OP_DELETE:
            dels.append(op)
        else:
            inss.append(op)
    out.extend(dels)
    out.extend(inss)
    return out


def compute_diff(
    a_lines: List[Line],
    b_lines: List[Line],
    max_d_limit: int = MAX_EDIT_DIST,
) -> Optional[List[Tuple[int, int, int]]]:
    total_a = len(a_lines)
    total_b = len(b_lines)

    prefix = 0
    while prefix < total_a and prefix < total_b and a_lines[prefix] == b_lines[prefix]:
        prefix += 1

    n_mid = total_a - prefix
    m_mid = total_b - prefix
    suffix = 0
    while n_mid > 0 and m_mid > 0 and a_lines[prefix + n_mid - 1] == b_lines[prefix + m_mid - 1]:
        n_mid -= 1
        m_mid -= 1
        suffix += 1

    ops: List[Tuple[int, int, int]] = [(OP_EQUAL, i, i) for i in range(prefix)]

    if n_mid == 0:
        for bi in range(m_mid):
            ops.append((OP_INSERT, prefix, prefix + bi))
    elif m_mid == 0:
        for ai in range(n_mid):
            ops.append((OP_DELETE, prefix + ai, prefix))
    else:
        limit = min(max_d_limit, MAX_EDIT_DIST)
        max_sum = min(n_mid + m_mid, limit)
        # Store V[k] for each step d as a dict keyed by k (independent representation).
        trace: List[dict[int, int]] = [{0: 0}]
        found_d = -1
        for d in range(1, max_sum + 1):
            prev = trace[d - 1]
            cur: dict[int, int] = {}
            for k in range(-d, d + 1, 2):
                if k == -d or (k != d and prev[k - 1] < prev[k + 1]):
                    x = prev[k + 1]
                else:
                    x = prev[k - 1] + 1
                y = x - k
                while x < n_mid and y < m_mid and a_lines[prefix + x] == b_lines[prefix + y]:
                    x += 1
                    y += 1
                cur[k] = x
                if x == n_mid and y == m_mid:
                    found_d = d
                    break
            trace.append(cur)
            if found_d != -1:
                break
        if found_d == -1:
            return None

        rev_mid: List[Tuple[int, int, int]] = []
        bx, by = n_mid, m_mid
        for cur_d in range(found_d, 0, -1):
            prev = trace[cur_d - 1]
            k = bx - by
            down = k == -cur_d or (k != cur_d and prev[k - 1] < prev[k + 1])
            prev_k = k + 1 if down else k - 1
            prev_x = prev[prev_k]
            prev_y = prev_x - prev_k
            while bx > prev_x and by > prev_y:
                bx -= 1
                by -= 1
                rev_mid.append((OP_EQUAL, prefix + bx, prefix + by))
            if down:
                by -= 1
                rev_mid.append((OP_INSERT, prefix + bx, prefix + by))
            else:
                bx -= 1
                rev_mid.append((OP_DELETE, prefix + bx, prefix + by))
        while bx > 0 and by > 0:
            bx -= 1
            by -= 1
            rev_mid.append((OP_EQUAL, prefix + bx, prefix + by))

        ops.extend(canonicalize_mid(rev_mid))

    for si in range(suffix):
        ops.append((OP_EQUAL, prefix + n_mid + si, prefix + m_mid + si))
    return ops


@dataclass(frozen=True)
class Hunk:
    start_op: int
    end_op: int
    old_pos: int
    new_pos: int
    old_count: int
    new_count: int


def collect_hunks(ops: List[Tuple[int, int, int]], raw_ctx: int) -> List[Hunk]:
    n = len(ops)
    if n == 0:
        return []
    ctx = min(raw_ctx, n)
    merge_gap = ctx * 2
    spans: List[Tuple[int, int]] = []
    first = -1
    last = -1
    for i, (kind, _, _) in enumerate(ops):
        if kind != OP_EQUAL:
            if first == -1:
                first = i
                last = i
            elif i - last - 1 <= merge_gap:
                last = i
            else:
                spans.append((max(0, first - ctx), min(n, last + 1 + ctx)))
                first = i
                last = i
    if first != -1:
        spans.append((max(0, first - ctx), min(n, last + 1 + ctx)))

    hunks: List[Hunk] = []
    for start_op, end_op in spans:
        old_pos = sum(1 for k, _, _ in ops[:start_op] if k in (OP_EQUAL, OP_DELETE))
        new_pos = sum(1 for k, _, _ in ops[:start_op] if k in (OP_EQUAL, OP_INSERT))
        old_count = sum(1 for k, _, _ in ops[start_op:end_op] if k in (OP_EQUAL, OP_DELETE))
        new_count = sum(1 for k, _, _ in ops[start_op:end_op] if k in (OP_EQUAL, OP_INSERT))
        hunks.append(Hunk(start_op, end_op, old_pos, new_pos, old_count, new_count))
    return hunks


def fmt_range(pos: int, count: int) -> bytes:
    if count == 0:
        return f"{pos},0".encode("ascii")
    if count == 1:
        return f"{pos + 1}".encode("ascii")
    return f"{pos + 1},{count}".encode("ascii")


def emit_line(prefix: bytes, line: Line) -> bytes:
    out = prefix + line.content + b"\n"
    if not line.has_nl:
        out += b"\\ No newline at end of file\n"
    return out


def format_unified_diff(
    path_a: str,
    path_b: str,
    a_lines: List[Line],
    b_lines: List[Line],
    ops: List[Tuple[int, int, int]],
    hunks: List[Hunk],
) -> bytes:
    if not hunks:
        return b""
    chunks: List[bytes] = [
        f"--- {path_a}\n".encode("utf-8", errors="surrogateescape"),
        f"+++ {path_b}\n".encode("utf-8", errors="surrogateescape"),
    ]
    for h in hunks:
        chunks.append(
            b"@@ -"
            + fmt_range(h.old_pos, h.old_count)
            + b" +"
            + fmt_range(h.new_pos, h.new_count)
            + b" @@\n"
        )
        for kind, ai, bi in ops[h.start_op:h.end_op]:
            if kind == OP_EQUAL:
                chunks.append(emit_line(b" ", a_lines[ai]))
            elif kind == OP_DELETE:
                chunks.append(emit_line(b"-", a_lines[ai]))
            else:
                chunks.append(emit_line(b"+", b_lines[bi]))
    return b"".join(chunks)


def format_stats(
    lines_a: int,
    lines_b: int,
    ops: List[Tuple[int, int, int]],
    hunk_count: int,
) -> bytes:
    ins = sum(1 for k, _, _ in ops if k == OP_INSERT)
    dels = sum(1 for k, _, _ in ops if k == OP_DELETE)
    unch = sum(1 for k, _, _ in ops if k == OP_EQUAL)
    identical = "true" if (ins == 0 and dels == 0) else "false"
    return (
        f"identical: {identical}\n"
        f"lines_a: {lines_a}\n"
        f"lines_b: {lines_b}\n"
        f"insertions: {ins}\n"
        f"deletions: {dels}\n"
        f"unchanged: {unch}\n"
        f"hunks: {hunk_count}\n"
    ).encode("ascii")


def apply_unified_diff(bytes_a: bytes, diff_bytes: bytes) -> bytes:
    """Strictly apply a unified diff (with no-newline markers) to `bytes_a`."""
    if not diff_bytes:
        return bytes_a

    src_lines = split_lines(bytes_a)
    patch_raw = diff_bytes.splitlines(keepends=True)
    if len(patch_raw) < 3:
        raise ValueError(f"patch too short ({len(patch_raw)} lines)")
    if not patch_raw[0].startswith(b"--- ") or not patch_raw[0].endswith(b"\n"):
        raise ValueError(f"bad --- header: {patch_raw[0]!r}")
    if not patch_raw[1].startswith(b"+++ ") or not patch_raw[1].endswith(b"\n"):
        raise ValueError(f"bad +++ header: {patch_raw[1]!r}")

    out: List[Line] = []
    src_pos = 0
    pi = 2
    n_patch = len(patch_raw)

    while pi < n_patch:
        header = patch_raw[pi]
        m = HUNK_RE.match(header)
        if not m:
            raise ValueError(f"invalid hunk header at patch line {pi + 1}: {header!r}")
        old_start = int(m.group(1))
        old_count = int(m.group(2)) if m.group(2) is not None else 1
        new_start = int(m.group(3))
        new_count = int(m.group(4)) if m.group(4) is not None else 1
        pi += 1

        target_old_pos = old_start if old_count == 0 else old_start - 1
        target_new_pos = new_start if new_count == 0 else new_start - 1
        if target_old_pos < src_pos or target_old_pos > len(src_lines):
            raise ValueError(
                f"hunk old start out of range: target={target_old_pos}, src_pos={src_pos}, len={len(src_lines)}"
            )

        # Copy untouched prefix lines verbatim before this hunk.
        while src_pos < target_old_pos:
            out.append(src_lines[src_pos])
            src_pos += 1

        if len(out) != target_new_pos:
            raise ValueError(
                f"hunk new start mismatch: expected={target_new_pos}, actual_out={len(out)}"
            )

        seen_old = 0
        seen_new = 0
        while seen_old < old_count or seen_new < new_count:
            if pi >= n_patch:
                raise ValueError("unexpected EOF inside hunk body")
            raw_line = patch_raw[pi]
            if not raw_line.endswith(b"\n"):
                raise ValueError(f"patch line missing LF: {raw_line!r}")
            tag = raw_line[:1]
            payload = raw_line[1:-1]
            pi += 1

            has_nl = True
            if pi < n_patch and patch_raw[pi] == b"\\ No newline at end of file\n":
                has_nl = False
                pi += 1

            expected_line = Line(content=payload, has_nl=has_nl)
            if tag == b" ":
                if src_pos >= len(src_lines) or src_lines[src_pos] != expected_line:
                    actual = src_lines[src_pos] if src_pos < len(src_lines) else None
                    raise ValueError(
                        f"context mismatch at old line {src_pos + 1}: expected {expected_line!r}, got {actual!r}"
                    )
                out.append(expected_line)
                src_pos += 1
                seen_old += 1
                seen_new += 1
            elif tag == b"-":
                if src_pos >= len(src_lines) or src_lines[src_pos] != expected_line:
                    actual = src_lines[src_pos] if src_pos < len(src_lines) else None
                    raise ValueError(
                        f"delete mismatch at old line {src_pos + 1}: expected {expected_line!r}, got {actual!r}"
                    )
                src_pos += 1
                seen_old += 1
            elif tag == b"+":
                out.append(expected_line)
                seen_new += 1
            else:
                raise ValueError(f"unexpected hunk line prefix: {raw_line!r}")

        if seen_old != old_count or seen_new != new_count:
            raise ValueError(
                f"hunk count mismatch: old {seen_old}/{old_count}, new {seen_new}/{new_count}"
            )
        if pi < n_patch and patch_raw[pi] == b"\\ No newline at end of file\n":
            raise ValueError("stray no-newline marker after hunk end")

    while src_pos < len(src_lines):
        out.append(src_lines[src_pos])
        src_pos += 1

    return b"".join(line.content + (b"\n" if line.has_nl else b"") for line in out)


def parse_context(s: str) -> Optional[int]:
    if not s:
        return None
    val = 0
    for ch in s:
        if ch < "0" or ch > "9":
            return None
        digit = ord(ch) - ord("0")
        if val < MAX_CONTEXT:
            if val <= (MAX_CONTEXT - digit) // 10:
                val = val * 10 + digit
            else:
                val = MAX_CONTEXT
    return val


def fail_usage() -> int:
    sys.stderr.write("error: usage: text_diff [-U <context>] [--stat] <file_a> <file_b>\n")
    return 2


def main(argv: List[str]) -> int:
    if len(argv) < 3:
        return fail_usage()
    ctx = 3
    stat_mode = False
    has_a = False
    has_b = False
    path_a = ""
    path_b = ""
    expect_ctx = False

    for arg in argv[1:]:
        if expect_ctx:
            parsed = parse_context(arg)
            if parsed is None:
                sys.stderr.write(f"error: invalid context value: {arg}\n")
                return 2
            ctx = parsed
            expect_ctx = False
        elif not has_a and arg == "-U":
            expect_ctx = True
        elif not has_a and arg == "--stat":
            stat_mode = True
        elif not has_a and arg.startswith("-"):
            sys.stderr.write(f"error: unknown option: {arg}\n")
            return 2
        elif not has_a:
            path_a = arg
            has_a = True
        elif not has_b:
            path_b = arg
            has_b = True
        else:
            return fail_usage()

    if expect_ctx or not has_a or not has_b:
        return fail_usage()

    try:
        with open(path_a, "rb") as f:
            bytes_a = f.read()
    except OSError:
        sys.stderr.write(f"error: failed to read file: {path_a}\n")
        return 2

    try:
        with open(path_b, "rb") as f:
            bytes_b = f.read()
    except OSError:
        sys.stderr.write(f"error: failed to read file: {path_b}\n")
        return 2

    if len(bytes_a) > MAX_FILE_BYTES:
        sys.stderr.write(f"error: file exceeds size limit: {path_a}\n")
        return 2
    if len(bytes_b) > MAX_FILE_BYTES:
        sys.stderr.write(f"error: file exceeds size limit: {path_b}\n")
        return 2

    a_lines = split_lines(bytes_a)
    b_lines = split_lines(bytes_b)
    if len(a_lines) > MAX_LINES or len(b_lines) > MAX_LINES:
        sys.stderr.write("error: file exceeds maximum line count (65536)\n")
        return 2

    ops = compute_diff(a_lines, b_lines, MAX_EDIT_DIST)
    if ops is None:
        sys.stderr.write("error: diff exceeds complexity limit (edit distance > 2048)\n")
        return 2

    hunks = collect_hunks(ops, ctx)
    differs = len(hunks) > 0
    if stat_mode:
        sys.stdout.buffer.write(format_stats(len(a_lines), len(b_lines), ops, len(hunks)))
    elif differs:
        sys.stdout.buffer.write(format_unified_diff(path_a, path_b, a_lines, b_lines, ops, hunks))
    return 1 if differs else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
