#!/usr/bin/env python3
"""Independent Python 3 reference implementation for apps/kv_store.

Implements the exact binary WAL format and CLI spec in apps/kv_store/README.md.
Uses standard library `zlib.crc32` (IEEE 802.3 CRC32) to independently validate
Rattle's pure-Rattle CRC32 implementation.
"""

from __future__ import annotations

import os
import struct
import sys
import zlib
from dataclasses import dataclass
from typing import Dict, List, Tuple

MAGIC = b"RKV1"
OP_PUT = 1
OP_DEL = 2
HEADER_BYTES = 13
FRAME_OVERHEAD = 17


def ieee_crc32(data: bytes) -> int:
    return zlib.crc32(data) & 0xFFFFFFFF


def encode_record(op: int, key: bytes, val: bytes) -> bytes:
    if len(key) > 0xFFFFFFFF or len(val) > 0xFFFFFFFF:
        raise ValueError("record too large")
    if op == OP_DEL and len(val) != 0:
        raise ValueError("DEL record must have empty value")
    header = MAGIC + struct.pack("<BII", op, len(key), len(val)) + key + val
    return header + struct.pack("<I", ieee_crc32(header))


@dataclass
class WalState:
    live: Dict[bytes, bytes]
    file_bytes: int = 0
    valid_end: int = 0
    total_records: int = 0
    put_records: int = 0
    del_records: int = 0
    corrupt_tail_bytes: int = 0


def replay_wal(raw: bytes) -> WalState:
    st = WalState(live={}, file_bytes=len(raw))
    pos = 0
    n = len(raw)
    while pos < n:
        rem = n - pos
        if rem < FRAME_OVERHEAD:
            break
        if raw[pos : pos + 4] != MAGIC:
            break
        op, klen, vlen = struct.unpack_from("<BII", raw, pos + 4)
        max_payload = rem - FRAME_OVERHEAD
        if (op not in (OP_PUT, OP_DEL)) or (op == OP_DEL and vlen != 0):
            break
        if klen > max_payload or vlen > max_payload - klen:
            break
        payload_len = HEADER_BYTES + klen + vlen
        expected_crc = ieee_crc32(raw[pos : pos + payload_len])
        (actual_crc,) = struct.unpack_from("<I", raw, pos + payload_len)
        if expected_crc != actual_crc:
            break
        key = raw[pos + HEADER_BYTES : pos + HEADER_BYTES + klen]
        val = raw[pos + HEADER_BYTES + klen : pos + payload_len]
        if op == OP_PUT:
            st.live[key] = val
            st.put_records += 1
        else:
            st.live.pop(key, None)
            st.del_records += 1
        st.total_records += 1
        pos += payload_len + 4
    st.valid_end = pos
    st.corrupt_tail_bytes = n - pos
    return st


def load_db(db_path: str) -> Tuple[WalState, bytes]:
    if not os.path.exists(db_path):
        return WalState(live={}), b""
    with open(db_path, "rb") as f:
        raw = f.read()
    return replay_wal(raw), raw


def write_durable(path: str, data: bytes) -> None:
    with open(path, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())


def append_durable(path: str, data: bytes) -> None:
    with open(path, "ab") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())


def persist_record(db_path: str, op: int, key: bytes, val: bytes) -> None:
    frame = encode_record(op, key, val)
    if not os.path.exists(db_path):
        append_durable(db_path, frame)
        return
    st, raw = load_db(db_path)
    if st.corrupt_tail_bytes == 0:
        append_durable(db_path, frame)
    else:
        tmp = db_path + ".tmp"
        write_durable(tmp, raw[: st.valid_end] + frame)
        os.replace(tmp, db_path)


def usage() -> int:
    sys.stderr.buffer.write(
        b"error: usage: kv_store <put|get|del|list|compact|stats> <db> [key] [value]\n"
    )
    return 2


def main(argv: List[str]) -> int:
    argc = len(argv)
    if argc < 3:
        return usage()
    cmd = argv[1]
    db = argv[2]

    if cmd == "put":
        if argc != 5:
            return usage()
        try:
            persist_record(db, OP_PUT, argv[3].encode("utf-8"), argv[4].encode("utf-8"))
        except OSError:
            sys.stderr.buffer.write(f"error: failed to write database: {db}\n".encode("utf-8"))
            return 1
        sys.stdout.buffer.write(b"OK\n")
    elif cmd == "del":
        if argc != 4:
            return usage()
        try:
            persist_record(db, OP_DEL, argv[3].encode("utf-8"), b"")
        except OSError:
            sys.stderr.buffer.write(f"error: failed to write database: {db}\n".encode("utf-8"))
            return 1
        sys.stdout.buffer.write(b"OK\n")
    elif cmd == "get":
        if argc != 4:
            return usage()
        try:
            st, _ = load_db(db)
        except OSError:
            sys.stderr.buffer.write(f"error: failed to read database: {db}\n".encode("utf-8"))
            return 1
        key = argv[3].encode("utf-8")
        if key not in st.live:
            sys.stderr.buffer.write(f"error: key not found: {argv[3]}\n".encode("utf-8"))
            return 1
        sys.stdout.buffer.write(st.live[key] + b"\n")
    elif cmd == "list":
        if argc != 3:
            return usage()
        try:
            st, _ = load_db(db)
        except OSError:
            sys.stderr.buffer.write(f"error: failed to read database: {db}\n".encode("utf-8"))
            return 1
        for k in sorted(st.live.keys()):
            sys.stdout.buffer.write(k + b"\n")
    elif cmd == "stats":
        if argc != 3:
            return usage()
        try:
            st, _ = load_db(db)
        except OSError:
            sys.stderr.buffer.write(f"error: failed to read database: {db}\n".encode("utf-8"))
            return 1
        out = (
            f"file_bytes: {st.file_bytes}\n"
            f"total_records: {st.total_records}\n"
            f"put_records: {st.put_records}\n"
            f"del_records: {st.del_records}\n"
            f"live_keys: {len(st.live)}\n"
            f"corrupt_tail_bytes: {st.corrupt_tail_bytes}\n"
        )
        sys.stdout.buffer.write(out.encode("utf-8"))
    elif cmd == "compact":
        if argc != 3:
            return usage()
        if not os.path.exists(db):
            out = (
                "before_bytes: 0\n"
                "after_bytes: 0\n"
                "before_records: 0\n"
                "after_records: 0\n"
                "live_keys: 0\n"
                "healed_tail_bytes: 0\n"
            )
            sys.stdout.buffer.write(out.encode("utf-8"))
            return 0
        try:
            st, _ = load_db(db)
            buf = bytearray()
            keys = sorted(st.live.keys())
            for k in keys:
                buf.extend(encode_record(OP_PUT, k, st.live[k]))
            tmp = db + ".compact.tmp"
            write_durable(tmp, bytes(buf))
            os.replace(tmp, db)
        except OSError:
            sys.stderr.buffer.write(f"error: failed to compact database: {db}\n".encode("utf-8"))
            return 1
        out = (
            f"before_bytes: {st.file_bytes}\n"
            f"after_bytes: {len(buf)}\n"
            f"before_records: {st.total_records}\n"
            f"after_records: {len(keys)}\n"
            f"live_keys: {len(keys)}\n"
            f"healed_tail_bytes: {st.corrupt_tail_bytes}\n"
        )
        sys.stdout.buffer.write(out.encode("utf-8"))
    else:
        return usage()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
