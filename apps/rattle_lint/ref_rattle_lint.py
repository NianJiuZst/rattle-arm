#!/usr/bin/env python3
"""Independent Python 3 reference implementation for `apps/rattle_lint`."""

from __future__ import annotations

from dataclasses import dataclass
import sys
from typing import List, Optional, Tuple

MAX_FILE_BYTES = 16 * 1024 * 1024
DEFAULT_MAX_LINE = 120

TOK_IDENT = 1
TOK_STR = 2
TOK_LBRACE = 3
TOK_LBRACKET = 4
TOK_RBRACKET = 5
TOK_HASH = 6


@dataclass(frozen=True)
class Token:
    kind: int
    text: str
    line: int
    col: int


@dataclass
class Metrics:
    lines: int = 0
    code_lines: int = 0
    comment_lines: int = 0
    blank_lines: int = 0
    functions: int = 0
    total_fns: int = 0
    test_fns: int = 0
    contract_clauses: int = 0
    unsafe_blocks: int = 0
    assume_blocks: int = 0
    extern_blocks: int = 0

    def add(self, other: "Metrics") -> None:
        self.lines += other.lines
        self.code_lines += other.code_lines
        self.comment_lines += other.comment_lines
        self.blank_lines += other.blank_lines
        self.functions += other.functions
        self.total_fns += other.total_fns
        self.test_fns += other.test_fns
        self.contract_clauses += other.contract_clauses
        self.unsafe_blocks += other.unsafe_blocks
        self.assume_blocks += other.assume_blocks
        self.extern_blocks += other.extern_blocks


def is_ident_start(b: int) -> bool:
    return (ord("a") <= b <= ord("z")) or (ord("A") <= b <= ord("Z")) or b == ord("_")


def is_ident_cont(b: int) -> bool:
    return is_ident_start(b) or (ord("0") <= b <= ord("9"))


def lex_source(data: bytes) -> Tuple[List[Token], Metrics]:
    tokens: List[Token] = []
    m = Metrics()
    n = len(data)
    if n == 0:
        return tokens, m

    pos = 0
    line = 1
    col = 1
    has_code = False
    has_comment = False

    def finish_line() -> None:
        m.lines += 1
        if has_code:
            m.code_lines += 1
        elif has_comment:
            m.comment_lines += 1
        else:
            m.blank_lines += 1

    while pos < n:
        b = data[pos]
        if b == 10:  # \n
            finish_line()
            has_code = False
            has_comment = False
            pos += 1
            line += 1
            col = 1
        elif b in (32, 9, 13):  # space, \t, \r
            pos += 1
            col += 1
        elif b == ord("/") and pos + 1 < n and data[pos + 1] == ord("/"):
            has_comment = True
            pos += 2
            col += 2
            while pos < n and data[pos] != 10:
                pos += 1
                col += 1
        elif b == ord("/") and pos + 1 < n and data[pos + 1] == ord("*"):
            has_comment = True
            depth = 1
            pos += 2
            col += 2
            while pos < n and depth > 0:
                cb = data[pos]
                if cb == 10:
                    finish_line()
                    has_code = False
                    has_comment = True
                    pos += 1
                    line += 1
                    col = 1
                elif cb == ord("/") and pos + 1 < n and data[pos + 1] == ord("*"):
                    depth += 1
                    pos += 2
                    col += 2
                elif cb == ord("*") and pos + 1 < n and data[pos + 1] == ord("/"):
                    depth -= 1
                    pos += 2
                    col += 2
                else:
                    pos += 1
                    col += 1
        elif b == ord('"'):
            has_code = True
            start, tline, tcol = pos, line, col
            pos += 1
            col += 1
            while pos < n:
                sb = data[pos]
                if sb == ord("\\"):
                    pos += 1
                    col += 1
                    if pos < n:
                        if data[pos] == 10:
                            finish_line()
                            has_code = True
                            has_comment = False
                            pos += 1
                            line += 1
                            col = 1
                        else:
                            pos += 1
                            col += 1
                elif sb == ord('"'):
                    pos += 1
                    col += 1
                    break
                elif sb == 10:
                    finish_line()
                    has_code = True
                    has_comment = False
                    pos += 1
                    line += 1
                    col = 1
                else:
                    pos += 1
                    col += 1
            tokens.append(Token(TOK_STR, "", tline, tcol))
        elif b == ord("b") and pos + 1 < n and data[pos + 1] == ord("'"):
            has_code = True
            pos += 2
            col += 2
            while pos < n:
                bb = data[pos]
                if bb == ord("\\"):
                    pos += 1
                    col += 1
                    if pos < n:
                        if data[pos] == 10:
                            finish_line()
                            has_code = True
                            has_comment = False
                            pos += 1
                            line += 1
                            col = 1
                        else:
                            pos += 1
                            col += 1
                elif bb == ord("'"):
                    pos += 1
                    col += 1
                    break
                elif bb == 10:
                    break
                else:
                    pos += 1
                    col += 1
        elif is_ident_start(b):
            has_code = True
            start, tline, tcol = pos, line, col
            pos += 1
            col += 1
            while pos < n and is_ident_cont(data[pos]):
                pos += 1
                col += 1
            tokens.append(Token(TOK_IDENT, data[start:pos].decode("ascii"), tline, tcol))
        else:
            has_code = True
            if b == ord("{"):
                tokens.append(Token(TOK_LBRACE, "{", line, col))
            elif b == ord("["):
                tokens.append(Token(TOK_LBRACKET, "[", line, col))
            elif b == ord("]"):
                tokens.append(Token(TOK_RBRACKET, "]", line, col))
            elif b == ord("#"):
                tokens.append(Token(TOK_HASH, "#", line, col))
            pos += 1
            col += 1

    if data[-1] != 10:
        finish_line()
    return tokens, m


def collect_style(data: bytes, max_line: int) -> List[Tuple[str, int, int, int]]:
    out: List[Tuple[str, int, int, int]] = []
    if not data:
        return out
    lines = data.split(b"\n")
    if data.endswith(b"\n"):
        lines = lines[:-1]
    for line_idx, raw in enumerate(lines):
        line_num = line_idx + 1
        if raw.endswith(b"\r"):
            raw = raw[:-1]
        if not raw:
            continue
        for i, b in enumerate(raw):
            if b == 9:
                out.append(("tab", line_num, i + 1, 0))
                break
            if b != 32:
                break
        trimmed = len(raw)
        while trimmed > 0 and raw[trimmed - 1] in (32, 9):
            trimmed -= 1
        if trimmed < len(raw):
            out.append(("ws", line_num, trimmed + 1, 0))
        if len(raw) > max_line:
            out.append(("long", line_num, max_line + 1, len(raw)))
    return out


def analyze(data: bytes, max_line: int) -> Tuple[Metrics, List[Tuple[str, int, int]], List[Tuple[str, int, int, int]]]:
    tokens, m = lex_source(data)
    safety: List[Tuple[str, int, int]] = []
    tcount = len(tokens)
    for i, tok in enumerate(tokens):
        if tok.kind == TOK_HASH and i + 3 < tcount:
            t1, t2, t3 = tokens[i + 1], tokens[i + 2], tokens[i + 3]
            if t1.kind == TOK_LBRACKET and t2.kind == TOK_IDENT and t3.kind == TOK_RBRACKET:
                if t2.text == "total":
                    m.total_fns += 1
                elif t2.text == "test":
                    m.test_fns += 1
        elif tok.kind == TOK_IDENT:
            if tok.text == "fn":
                m.functions += 1
            elif tok.text in ("requires", "ensures", "invariant", "decreases"):
                m.contract_clauses += 1
            elif tok.text == "unsafe" and i + 1 < tcount and tokens[i + 1].kind == TOK_LBRACE:
                m.unsafe_blocks += 1
                safety.append(("unsafe", tok.line, tok.col))
            elif tok.text == "assume" and i + 1 < tcount and tokens[i + 1].kind == TOK_LBRACE:
                m.assume_blocks += 1
                safety.append(("assume", tok.line, tok.col))
            elif tok.text == "extern":
                if (i + 1 < tcount and tokens[i + 1].kind == TOK_LBRACE) or (
                    i + 2 < tcount and tokens[i + 1].kind == TOK_STR and tokens[i + 2].kind == TOK_LBRACE
                ):
                    m.extern_blocks += 1
                    safety.append(("extern", tok.line, tok.col))
    return m, safety, collect_style(data, max_line)


def fmt_metrics(m: Metrics) -> str:
    return (
        f"lines={m.lines} code={m.code_lines} comment={m.comment_lines} blank={m.blank_lines} "
        f"fn={m.functions} total={m.total_fns} test={m.test_fns} contracts={m.contract_clauses} "
        f"unsafe={m.unsafe_blocks} assume={m.assume_blocks} extern={m.extern_blocks}\n"
    )


def parse_usize(s: str) -> Optional[int]:
    if not s or any(ch < "0" or ch > "9" for ch in s):
        return None
    v = int(s)
    if v > 18446744073709551615:
        return None
    return v


def fail_usage() -> int:
    sys.stderr.write("error: usage: rattle_lint <audit|check> [--strict-safety] [--max-line <N>] <file.rt>...\n")
    return 2


def main(argv: List[str]) -> int:
    if len(argv) < 3:
        return fail_usage()
    cmd = argv[1]
    if cmd not in ("audit", "check"):
        return fail_usage()
    is_audit = cmd == "audit"
    is_check = cmd == "check"

    strict_safety = False
    max_line = DEFAULT_MAX_LINE
    expect_max = False
    files: List[str] = []

    for arg in argv[2:]:
        if expect_max:
            parsed = parse_usize(arg)
            if parsed is None or parsed == 0:
                sys.stderr.write(f"error: invalid --max-line value: {arg}\n")
                return 2
            max_line = parsed
            expect_max = False
        elif is_check and arg == "--strict-safety":
            strict_safety = True
        elif is_check and arg == "--max-line":
            expect_max = True
        elif arg.startswith("-"):
            sys.stderr.write(f"error: unknown option: {arg}\n")
            return 2
        else:
            files.append(arg)

    if expect_max or not files:
        return fail_usage()

    loaded: List[Tuple[str, bytes]] = []
    for path in files:
        try:
            data = open(path, "rb").read()
        except OSError:
            sys.stderr.write(f"error: failed to read file: {path}\n")
            return 2
        if len(data) > MAX_FILE_BYTES:
            sys.stderr.write(f"error: file exceeds size limit: {path}\n")
            return 2
        loaded.append((path, data))

    out: List[str] = []
    totals = Metrics()
    total_warnings = 0
    total_safety_errs = 0

    for path, data in loaded:
        m, safety, style = analyze(data, max_line)
        totals.add(m)
        if is_audit:
            out.append(f"{path}: {fmt_metrics(m)}")
            for kind, ln, col in safety:
                out.append(f"{path}:{ln}:{col}: safety: {kind} block\n")
        else:
            total_warnings += len(style)
            for kind, ln, col, extra in style:
                if kind == "tab":
                    out.append(f"{path}:{ln}:{col}: warning[tab-indent]: leading tab indentation\n")
                elif kind == "ws":
                    out.append(f"{path}:{ln}:{col}: warning[trailing-whitespace]: trailing whitespace\n")
                else:
                    out.append(f"{path}:{ln}:{col}: warning[line-too-long]: line exceeds {max_line} bytes (got {extra})\n")
            if strict_safety:
                total_safety_errs += len(safety)
                for kind, ln, col in safety:
                    out.append(f"{path}:{ln}:{col}: error[{kind}-block]: {kind} block\n")

    if is_audit:
        out.append(f"TOTAL: files={len(files)} {fmt_metrics(totals)}")
    else:
        out.append(f"checked {len(files)} file(s): {total_warnings} warning(s), {total_safety_errs} safety error(s)\n")

    sys.stdout.buffer.write("".join(out).encode("utf-8"))
    if is_check and (total_warnings > 0 or total_safety_errs > 0):
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
