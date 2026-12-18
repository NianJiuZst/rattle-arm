#!/usr/bin/env python3
"""Independent Python 3 reference implementation for RattleExpr (apps/expr_lang).

Implements the exact specification documented in apps/expr_lang/README.md:
- 64-bit two's-complement wrapping i64 arithmetic (truncating `/` and `%` toward 0;
  i64::MIN / -1 == i64::MIN and i64::MIN % -1 == 0)
- Short-circuit `&&` and `||`
- Lexical scoping with block-level shadowing and per-call frame isolation
- MAX_PARSE_DEPTH = 64, MAX_CALL_DEPTH = 64, MAX_STEPS = 100000
- Canonical 2-space formatting with idempotent minimal parenthesization
"""

from __future__ import annotations

import sys
from dataclasses import dataclass
from typing import Dict, List, Optional, Tuple

MAX_PARSE_DEPTH = 64
MAX_CALL_DEPTH = 64
MAX_STEPS = 100000
I64_MIN = -(1 << 63)
I64_MAX = (1 << 63) - 1
U64_MASK = (1 << 64) - 1


def i64_wrap(x: int) -> int:
    x &= U64_MASK
    if x >= (1 << 63):
        x -= 1 << 64
    return x


def i64_div_trunc(a: int, b: int) -> int:
    if a == I64_MIN and b == -1:
        return I64_MIN
    q = abs(a) // abs(b)
    return -q if (a < 0) ^ (b < 0) else q


def i64_rem_trunc(a: int, b: int) -> int:
    if a == I64_MIN and b == -1:
        return 0
    r = abs(a) % abs(b)
    return -r if a < 0 else r


class LangError(Exception):
    def __init__(self, line: int, col: int, msg: str) -> None:
        super().__init__(msg)
        self.line = line
        self.col = col
        self.msg = msg


@dataclass
class Token:
    kind: str
    line: int
    col: int
    val: object = None


KEYWORDS = {"fn", "let", "if", "else", "while", "return", "print", "true", "false"}


def tokenize(data: bytes) -> List[Token]:
    n = len(data)
    pos = 0
    line = 1
    col = 1
    tokens: List[Token] = []
    while pos < n:
        b = data[pos]
        if b == 13 and pos + 1 < n and data[pos + 1] == 10:
            pos += 2
            line += 1
            col = 1
        elif b == 10:
            pos += 1
            line += 1
            col = 1
        elif b in (32, 9, 13):
            pos += 1
            col += 1
        elif b == 47 and pos + 1 < n and data[pos + 1] == 47:
            pos += 2
            col += 2
            while pos < n:
                if data[pos] == 13 and pos + 1 < n and data[pos + 1] == 10:
                    pos += 2
                    line += 1
                    col = 1
                    break
                if data[pos] == 10:
                    pos += 1
                    line += 1
                    col = 1
                    break
                pos += 1
                col += 1
        elif 48 <= b <= 57:
            sl, sc = line, col
            val = 0
            while pos < n and 48 <= data[pos] <= 57:
                d = data[pos] - 48
                if val > (I64_MAX - d) // 10:
                    raise LangError(sl, sc, "integer literal out of range")
                val = val * 10 + d
                pos += 1
                col += 1
            tokens.append(Token("INT", sl, sc, val))
        elif (65 <= b <= 90) or (97 <= b <= 122) or b == 95:
            sl, sc = line, col
            start = pos
            while pos < n and (
                (65 <= data[pos] <= 90)
                or (97 <= data[pos] <= 122)
                or (48 <= data[pos] <= 57)
                or data[pos] == 95
            ):
                pos += 1
                col += 1
            text = data[start:pos].decode("ascii")
            if text in KEYWORDS:
                tokens.append(Token(text.upper(), sl, sc))
            else:
                tokens.append(Token("IDENT", sl, sc, text))
        elif b == 34:
            sl, sc = line, col
            pos += 1
            col += 1
            buf = bytearray()
            closed = False
            while pos < n:
                ch = data[pos]
                if ch == 34:
                    pos += 1
                    col += 1
                    closed = True
                    break
                if ch in (10, 13):
                    raise LangError(line, col, "unescaped newline in string literal")
                if ch == 92:
                    el, ec = line, col
                    pos += 1
                    col += 1
                    if pos >= n:
                        raise LangError(el, ec, "unclosed escape sequence")
                    e = data[pos]
                    pos += 1
                    col += 1
                    esc_map = {34: 34, 92: 92, 110: 10, 116: 9, 114: 13}
                    if e not in esc_map:
                        raise LangError(el, ec, "invalid escape sequence")
                    buf.append(esc_map[e])
                else:
                    buf.append(ch)
                    pos += 1
                    col += 1
            if not closed:
                raise LangError(sl, sc, "unterminated string literal")
            tokens.append(Token("STR", sl, sc, bytes(buf)))
        else:
            sl, sc = line, col
            nxt = data[pos + 1] if pos + 1 < n else 0
            two = {
                (61, 61): "==",
                (33, 61): "!=",
                (60, 61): "<=",
                (62, 61): ">=",
                (38, 38): "&&",
                (124, 124): "||",
            }
            if (b, nxt) in two:
                tokens.append(Token(two[(b, nxt)], sl, sc))
                pos += 2
                col += 2
            elif chr(b) in "(){},;=+-*/%!<>":
                tokens.append(Token(chr(b), sl, sc))
                pos += 1
                col += 1
            else:
                raise LangError(sl, sc, "unexpected character")
    tokens.append(Token("EOF", line, col))
    return tokens


BIN_PREC = {
    "||": 1,
    "&&": 2,
    "==": 3,
    "!=": 3,
    "<": 3,
    "<=": 3,
    ">": 3,
    ">=": 3,
    "+": 4,
    "-": 4,
    "*": 5,
    "/": 5,
    "%": 5,
}


@dataclass
class FnDef:
    name: str
    line: int
    col: int
    params: List[str]
    body: List[tuple]


class Parser:
    def __init__(self, tokens: List[Token]) -> None:
        self.tokens = tokens
        self.pos = 0

    def peek(self) -> Token:
        return self.tokens[self.pos] if self.pos < len(self.tokens) else Token("EOF", 1, 1)

    def advance(self) -> Token:
        t = self.peek()
        if self.pos < len(self.tokens):
            self.pos += 1
        return t

    def expect(self, kind: str, msg: str) -> Token:
        t = self.peek()
        if t.kind != kind:
            raise LangError(t.line, t.col, msg)
        self.pos += 1
        return t

    def parse_primary(self, depth: int) -> tuple:
        if depth >= MAX_PARSE_DEPTH:
            t = self.peek()
            raise LangError(t.line, t.col, "nesting depth limit exceeded")
        t = self.peek()
        if t.kind == "INT":
            self.advance()
            return ("int", t.line, t.col, t.val)
        if t.kind == "TRUE":
            self.advance()
            return ("bool", t.line, t.col, True)
        if t.kind == "FALSE":
            self.advance()
            return ("bool", t.line, t.col, False)
        if t.kind == "STR":
            self.advance()
            return ("str", t.line, t.col, t.val)
        if t.kind == "IDENT":
            self.advance()
            if self.peek().kind == "(":
                self.advance()
                args = []
                if self.peek().kind != ")":
                    while True:
                        args.append(self.parse_expr(1, depth + 1))
                        sep = self.peek()
                        if sep.kind == ",":
                            self.advance()
                        elif sep.kind == ")":
                            break
                        else:
                            raise LangError(sep.line, sep.col, "expected ',' or ')' in call arguments")
                self.expect(")", "expected ')' after arguments")
                return ("call", t.line, t.col, t.val, args)
            return ("var", t.line, t.col, t.val)
        if t.kind == "(":
            self.advance()
            inner = self.parse_expr(1, depth + 1)
            self.expect(")", "expected ')'")
            return inner
        raise LangError(t.line, t.col, "expected expression")

    def parse_unary(self, depth: int) -> tuple:
        if depth >= MAX_PARSE_DEPTH:
            t = self.peek()
            raise LangError(t.line, t.col, "nesting depth limit exceeded")
        t = self.peek()
        if t.kind in ("-", "!"):
            self.advance()
            return ("unary", t.line, t.col, t.kind, self.parse_unary(depth + 1))
        return self.parse_primary(depth)

    def parse_expr(self, min_prec: int, depth: int) -> tuple:
        lhs = self.parse_unary(depth)
        while True:
            t = self.peek()
            prec = BIN_PREC.get(t.kind, 0)
            if prec == 0 or prec < min_prec:
                break
            self.advance()
            rhs = self.parse_expr(prec + 1, depth + 1)
            lhs = ("bin", t.line, t.col, t.kind, lhs, rhs)
        return lhs

    def parse_stmt(self, depth: int) -> tuple:
        if depth >= MAX_PARSE_DEPTH:
            t = self.peek()
            raise LangError(t.line, t.col, "nesting depth limit exceeded")
        t = self.peek()
        if t.kind == "LET":
            self.advance()
            nt = self.peek()
            if nt.kind != "IDENT":
                raise LangError(nt.line, nt.col, "expected variable name after 'let'")
            self.advance()
            self.expect("=", "expected '=' in let statement")
            expr = self.parse_expr(1, depth + 1)
            self.expect(";", "expected ';' after let statement")
            return ("let", t.line, t.col, nt.val, expr)
        if t.kind == "RETURN":
            self.advance()
            expr = self.parse_expr(1, depth + 1)
            self.expect(";", "expected ';' after return statement")
            return ("return", t.line, t.col, expr)
        if t.kind == "PRINT":
            self.advance()
            self.expect("(", "expected '(' after 'print'")
            expr = self.parse_expr(1, depth + 1)
            self.expect(")", "expected ')' after print argument")
            self.expect(";", "expected ';' after print statement")
            return ("print", t.line, t.col, expr)
        if t.kind == "IF":
            self.advance()
            cond = self.parse_expr(1, depth + 1)
            then_b = self.parse_block(depth + 1)
            else_b: Optional[List[tuple]] = None
            if self.peek().kind == "ELSE":
                self.advance()
                if self.peek().kind == "IF":
                    else_b = [self.parse_stmt(depth + 1)]
                else:
                    else_b = self.parse_block(depth + 1)
            return ("if", t.line, t.col, cond, then_b, else_b)
        if t.kind == "WHILE":
            self.advance()
            cond = self.parse_expr(1, depth + 1)
            body = self.parse_block(depth + 1)
            return ("while", t.line, t.col, cond, body)
        if t.kind == "IDENT":
            self.advance()
            self.expect("=", "expected '=' in assignment statement")
            expr = self.parse_expr(1, depth + 1)
            self.expect(";", "expected ';' after assignment")
            return ("set", t.line, t.col, t.val, expr)
        raise LangError(t.line, t.col, "expected statement")

    def parse_block(self, depth: int) -> List[tuple]:
        if depth >= MAX_PARSE_DEPTH:
            t = self.peek()
            raise LangError(t.line, t.col, "nesting depth limit exceeded")
        self.expect("{", "expected '{'")
        stmts = []
        while True:
            t = self.peek()
            if t.kind == "}":
                self.advance()
                return stmts
            if t.kind == "EOF":
                raise LangError(t.line, t.col, "unclosed block")
            stmts.append(self.parse_stmt(depth + 1))

    def parse_program(self) -> List[FnDef]:
        funcs: List[FnDef] = []
        seen = set()
        while self.peek().kind != "EOF":
            t = self.peek()
            if t.kind != "FN":
                raise LangError(t.line, t.col, "expected 'fn' declaration")
            self.advance()
            nt = self.peek()
            if nt.kind != "IDENT":
                raise LangError(nt.line, nt.col, "expected function name")
            self.advance()
            if nt.val in seen:
                raise LangError(nt.line, nt.col, "duplicate function definition")
            seen.add(nt.val)
            self.expect("(", "expected '(' after function name")
            params: List[str] = []
            if self.peek().kind != ")":
                while True:
                    pt = self.peek()
                    if pt.kind != "IDENT":
                        raise LangError(pt.line, pt.col, "expected parameter name")
                    self.advance()
                    params.append(pt.val)
                    sep = self.peek()
                    if sep.kind == ",":
                        self.advance()
                    elif sep.kind == ")":
                        break
                    else:
                        raise LangError(sep.line, sep.col, "expected ',' or ')' in parameter list")
            self.expect(")", "expected ')' after parameter list")
            body = self.parse_block(1)
            funcs.append(FnDef(nt.val, t.line, t.col, params, body))
        return funcs


def esc_str(raw: bytes) -> bytes:
    out = bytearray(b'"')
    for b in raw:
        if b == 34:
            out.extend(b'\\"')
        elif b == 92:
            out.extend(b"\\\\")
        elif b == 10:
            out.extend(b"\\n")
        elif b == 9:
            out.extend(b"\\t")
        elif b == 13:
            out.extend(b"\\r")
        else:
            out.append(b)
    out.append(34)
    return bytes(out)


def fmt_expr(e: tuple, parent_prec: int, is_right: bool) -> bytes:
    kind = e[0]
    if kind == "int":
        return str(e[3]).encode("ascii")
    if kind == "bool":
        return b"true" if e[3] else b"false"
    if kind == "str":
        return esc_str(e[3])
    if kind == "var":
        return e[3].encode("ascii")
    if kind == "unary":
        wrap = parent_prec == 6
        inner = e[3].encode("ascii") + fmt_expr(e[4], 6, False)
        return b"(" + inner + b")" if wrap else inner
    if kind == "bin":
        op = e[3]
        p = BIN_PREC[op]
        wrap = (p <= parent_prec) if is_right else (p < parent_prec)
        inner = fmt_expr(e[4], p, False) + b" " + op.encode("ascii") + b" " + fmt_expr(e[5], p, True)
        return b"(" + inner + b")" if wrap else inner
    if kind == "call":
        args = b", ".join(fmt_expr(a, 0, False) for a in e[4])
        return e[3].encode("ascii") + b"(" + args + b")"
    raise AssertionError(e)


def fmt_block(stmts: List[tuple], indent: int) -> bytes:
    if not stmts:
        return b"{}"
    lines = [b"{"]
    for st in stmts:
        lines.append(fmt_stmt(st, indent + 1))
    lines.append(b"  " * indent + b"}")
    return b"\n".join(lines)


def fmt_stmt(st: tuple, indent: int) -> bytes:
    pad = b"  " * indent
    kind = st[0]
    if kind == "let":
        return pad + b"let " + st[3].encode("ascii") + b" = " + fmt_expr(st[4], 0, False) + b";"
    if kind == "set":
        return pad + st[3].encode("ascii") + b" = " + fmt_expr(st[4], 0, False) + b";"
    if kind == "return":
        return pad + b"return " + fmt_expr(st[3], 0, False) + b";"
    if kind == "print":
        return pad + b"print(" + fmt_expr(st[3], 0, False) + b");"
    if kind == "if":
        out = pad + b"if " + fmt_expr(st[3], 0, False) + b" " + fmt_block(st[4], indent)
        if st[5] is not None:
            out += b" else " + fmt_block(st[5], indent)
        return out
    if kind == "while":
        return pad + b"while " + fmt_expr(st[3], 0, False) + b" " + fmt_block(st[4], indent)
    raise AssertionError(st)


def format_program(funcs: List[FnDef]) -> bytes:
    chunks = []
    for f in funcs:
        params = b", ".join(p.encode("ascii") for p in f.params)
        chunks.append(b"fn " + f.name.encode("ascii") + b"(" + params + b") " + fmt_block(f.body, 0) + b"\n")
    return b"\n".join(chunks)


def ast_expr(e: tuple) -> bytes:
    kind = e[0]
    if kind == "int":
        return str(e[3]).encode("ascii")
    if kind == "bool":
        return b"true" if e[3] else b"false"
    if kind == "str":
        return esc_str(e[3])
    if kind == "var":
        return e[3].encode("ascii")
    if kind == "unary":
        return b"(" + e[3].encode("ascii") + b" " + ast_expr(e[4]) + b")"
    if kind == "bin":
        return b"(" + e[3].encode("ascii") + b" " + ast_expr(e[4]) + b" " + ast_expr(e[5]) + b")"
    if kind == "call":
        parts = [b"call", e[3].encode("ascii")] + [ast_expr(a) for a in e[4]]
        return b"(" + b" ".join(parts) + b")"
    raise AssertionError(e)


def ast_block(stmts: List[tuple]) -> bytes:
    if not stmts:
        return b"(block)"
    return b"(block " + b" ".join(ast_stmt(st) for st in stmts) + b")"


def ast_stmt(st: tuple) -> bytes:
    kind = st[0]
    if kind == "let":
        return b"(let " + st[3].encode("ascii") + b" " + ast_expr(st[4]) + b")"
    if kind == "set":
        return b"(set " + st[3].encode("ascii") + b" " + ast_expr(st[4]) + b")"
    if kind == "return":
        return b"(return " + ast_expr(st[3]) + b")"
    if kind == "print":
        return b"(print " + ast_expr(st[3]) + b")"
    if kind == "if":
        base = b"(if " + ast_expr(st[3]) + b" " + ast_block(st[4])
        if st[5] is not None:
            base += b" " + ast_block(st[5])
        return base + b")"
    if kind == "while":
        return b"(while " + ast_expr(st[3]) + b" " + ast_block(st[4]) + b")"
    raise AssertionError(st)


def format_ast(funcs: List[FnDef]) -> bytes:
    parts = [b"program"]
    for f in funcs:
        params = b" ".join(p.encode("ascii") for p in f.params)
        parts.append(b"(fn " + f.name.encode("ascii") + b" (" + params + b") " + ast_block(f.body) + b")")
    return b"(" + b" ".join(parts) + b")\n"


def format_val(val: Tuple[str, object]) -> bytes:
    kind, v = val
    if kind == "int":
        return str(v).encode("ascii")
    if kind == "bool":
        return b"true" if v else b"false"
    return v  # type: ignore[return-value]


class ReturnSignal(Exception):
    def __init__(self, val: Tuple[str, object]) -> None:
        self.val = val


def eval_program(funcs: List[FnDef]) -> Tuple[bytes, Tuple[str, object]]:
    fmap: Dict[str, FnDef] = {f.name: f for f in funcs}
    if "main" not in fmap:
        raise LangError(1, 1, "missing 'main' function")
    main_fn = fmap["main"]
    if main_fn.params:
        raise LangError(main_fn.line, main_fn.col, "'main' must take 0 parameters")

    out = bytearray()
    steps = 0
    depth = 0

    def charge(line: int, col: int) -> None:
        nonlocal steps
        if steps >= MAX_STEPS:
            raise LangError(line, col, "step limit exceeded")
        steps += 1

    def lookup(bindings: List[Tuple[str, Tuple[str, object]]], name: str) -> int:
        for i in range(len(bindings) - 1, -1, -1):
            if bindings[i][0] == name:
                return i
        return -1

    def eval_expr(bindings: List[Tuple[str, Tuple[str, object]]], e: tuple) -> Tuple[str, object]:
        kind = e[0]
        if kind == "int":
            return ("int", e[3])
        if kind == "bool":
            return ("bool", e[3])
        if kind == "str":
            return ("str", e[3])
        if kind == "var":
            idx = lookup(bindings, e[3])
            if idx < 0:
                raise LangError(e[1], e[2], "undefined variable")
            return bindings[idx][1]
        if kind == "unary":
            v = eval_expr(bindings, e[4])
            if e[3] == "-":
                if v[0] != "int":
                    raise LangError(e[1], e[2], "type error: unary '-' expects int")
                return ("int", i64_wrap(-v[1]))  # type: ignore[operator]
            if v[0] != "bool":
                raise LangError(e[1], e[2], "type error: unary '!' expects bool")
            return ("bool", not v[1])
        if kind == "bin":
            op = e[3]
            if op == "&&":
                lv = eval_expr(bindings, e[4])
                if lv[0] != "bool":
                    raise LangError(e[1], e[2], "type error: '&&' expects bool")
                if not lv[1]:
                    return ("bool", False)
                rv = eval_expr(bindings, e[5])
                if rv[0] != "bool":
                    raise LangError(e[1], e[2], "type error: '&&' expects bool")
                return ("bool", bool(rv[1]))
            if op == "||":
                lv = eval_expr(bindings, e[4])
                if lv[0] != "bool":
                    raise LangError(e[1], e[2], "type error: '||' expects bool")
                if lv[1]:
                    return ("bool", True)
                rv = eval_expr(bindings, e[5])
                if rv[0] != "bool":
                    raise LangError(e[1], e[2], "type error: '||' expects bool")
                return ("bool", bool(rv[1]))
            lv = eval_expr(bindings, e[4])
            rv = eval_expr(bindings, e[5])
            if op == "+":
                if lv[0] == "int" and rv[0] == "int":
                    return ("int", i64_wrap(lv[1] + rv[1]))  # type: ignore[operator]
                if lv[0] == "str" and rv[0] == "str":
                    return ("str", lv[1] + rv[1])  # type: ignore[operator]
                raise LangError(e[1], e[2], "type error: '+' expects matching int or str")
            if op == "-":
                if lv[0] != "int" or rv[0] != "int":
                    raise LangError(e[1], e[2], "type error: '-' expects int")
                return ("int", i64_wrap(lv[1] - rv[1]))  # type: ignore[operator]
            if op == "*":
                if lv[0] != "int" or rv[0] != "int":
                    raise LangError(e[1], e[2], "type error: '*' expects int")
                return ("int", i64_wrap(lv[1] * rv[1]))  # type: ignore[operator]
            if op == "/":
                if lv[0] != "int" or rv[0] != "int":
                    raise LangError(e[1], e[2], "type error: '/' expects int")
                if rv[1] == 0:
                    raise LangError(e[1], e[2], "division by zero")
                return ("int", i64_div_trunc(lv[1], rv[1]))  # type: ignore[arg-type]
            if op == "%":
                if lv[0] != "int" or rv[0] != "int":
                    raise LangError(e[1], e[2], "type error: '%' expects int")
                if rv[1] == 0:
                    raise LangError(e[1], e[2], "modulo by zero")
                return ("int", i64_rem_trunc(lv[1], rv[1]))  # type: ignore[arg-type]
            if op in ("==", "!="):
                if lv[0] != rv[0]:
                    raise LangError(e[1], e[2], "type error: equality expects matching types")
                eq = lv[1] == rv[1]
                return ("bool", eq if op == "==" else not eq)
            if lv[0] != "int" or rv[0] != "int":
                raise LangError(e[1], e[2], "type error: comparison expects int")
            if op == "<":
                return ("bool", lv[1] < rv[1])  # type: ignore[operator]
            if op == "<=":
                return ("bool", lv[1] <= rv[1])  # type: ignore[operator]
            if op == ">":
                return ("bool", lv[1] > rv[1])  # type: ignore[operator]
            return ("bool", lv[1] >= rv[1])  # type: ignore[operator]
        if kind == "call":
            if e[3] not in fmap:
                raise LangError(e[1], e[2], "undefined function")
            fn = fmap[e[3]]
            if len(e[4]) != len(fn.params):
                raise LangError(e[1], e[2], "wrong number of arguments")
            args = [eval_expr(bindings, a) for a in e[4]]
            return call_fn(fn, args, e[1], e[2])
        raise AssertionError(e)

    def eval_block(bindings: List[Tuple[str, Tuple[str, object]]], stmts: List[tuple]) -> None:
        base = len(bindings)
        try:
            for st in stmts:
                eval_stmt(bindings, st)
        finally:
            del bindings[base:]

    def eval_stmt(bindings: List[Tuple[str, Tuple[str, object]]], st: tuple) -> None:
        charge(st[1], st[2])
        kind = st[0]
        if kind == "let":
            v = eval_expr(bindings, st[4])
            bindings.append((st[3], v))
        elif kind == "set":
            v = eval_expr(bindings, st[4])
            idx = lookup(bindings, st[3])
            if idx < 0:
                raise LangError(st[1], st[2], "undefined variable")
            bindings[idx] = (st[3], v)
        elif kind == "return":
            raise ReturnSignal(eval_expr(bindings, st[3]))
        elif kind == "print":
            v = eval_expr(bindings, st[3])
            out.extend(format_val(v) + b"\n")
        elif kind == "if":
            cv = eval_expr(bindings, st[3])
            if cv[0] != "bool":
                raise LangError(st[1], st[2], "type error: 'if' condition expects bool")
            if cv[1]:
                eval_block(bindings, st[4])
            elif st[5] is not None:
                eval_block(bindings, st[5])
        elif kind == "while":
            while True:
                charge(st[1], st[2])
                cv = eval_expr(bindings, st[3])
                if cv[0] != "bool":
                    raise LangError(st[1], st[2], "type error: 'while' condition expects bool")
                if not cv[1]:
                    break
                eval_block(bindings, st[4])

    def call_fn(fn: FnDef, args: List[Tuple[str, object]], cline: int, ccol: int) -> Tuple[str, object]:
        nonlocal depth
        if depth >= MAX_CALL_DEPTH:
            raise LangError(cline, ccol, "recursion depth limit exceeded")
        depth += 1
        frame = list(zip(fn.params, args))
        try:
            eval_block(frame, fn.body)
            return ("int", 0)
        except ReturnSignal as r:
            return r.val
        finally:
            depth -= 1

    ret = call_fn(main_fn, [], main_fn.line, main_fn.col)
    return bytes(out), ret


def usage() -> int:
    sys.stderr.buffer.write(b"error: usage: expr_lang <run|fmt|ast> <file.expr>\n")
    return 2


def main(argv: List[str]) -> int:
    if len(argv) != 3 or argv[1] not in ("run", "fmt", "ast"):
        return usage()
    cmd, path = argv[1], argv[2]
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        sys.stderr.buffer.write(f"error: failed to read file: {path}\n".encode("utf-8"))
        return 1
    try:
        toks = tokenize(data)
        funcs = Parser(toks).parse_program()
        if cmd == "fmt":
            sys.stdout.buffer.write(format_program(funcs))
        elif cmd == "ast":
            sys.stdout.buffer.write(format_ast(funcs))
        else:
            out, ret = eval_program(funcs)
            sys.stdout.buffer.write(out + b"=> " + format_val(ret) + b"\n")
    except LangError as e:
        sys.stderr.buffer.write(
            f"error: line {e.line}, col {e.col}: {e.msg}\n".encode("utf-8")
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
