#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1 && [[ -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
    export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RATTLEC="$REPO_ROOT/target/release/rattlec"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rattle_kv_store_test.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

if [[ ! -x "$RATTLEC" ]]; then
    echo "Building rattlec..."
    (cd "$REPO_ROOT" && cargo build --release)
fi

echo "==> Running rattlec check"
"$RATTLEC" check "$SCRIPT_DIR" | grep -E "^Verification"

echo "==> Running rattlec built-in tests (default)"
"$RATTLEC" test "$SCRIPT_DIR"

echo "==> Running rattlec built-in tests (-O)"
"$RATTLEC" test "$SCRIPT_DIR" -O

BIN_DEF="$WORK_DIR/kv_store_default"
BIN_OPT="$WORK_DIR/kv_store_opt"
PY_REF="$SCRIPT_DIR/ref_kv_store.py"

echo "==> Building kv_store (default)"
"$RATTLEC" build "$SCRIPT_DIR" -o "$BIN_DEF" | grep -E "^(Verification|Built)"

echo "==> Building kv_store (-O)"
"$RATTLEC" build "$SCRIPT_DIR" -O -o "$BIN_OPT" | grep -E "^(Verification|Built)"

python3 - "$BIN_DEF" "$BIN_OPT" "$PY_REF" "$WORK_DIR" <<'PY'
import os
import struct
import subprocess
import sys
import zlib
from pathlib import Path

bin_def, bin_opt, py_ref, work = sys.argv[1:5]
work_p = Path(work)

ENGINES = [
    ("def", [bin_def]),
    ("opt", [bin_opt]),
    ("ref", ["python3", py_ref]),
]

passed = 0

def run_e(cmd_prefix, *args):
    p = subprocess.run(cmd_prefix + list(args), capture_output=True)
    return p.returncode, p.stdout, p.stderr

def assert_same(label, *args):
    global passed
    results = [(name, run_e(pref, *args)) for name, pref in ENGINES]
    base_name, base_res = results[0]
    for name, res in results[1:]:
        if res != base_res:
            print(f"FAIL [{label}]: {base_name}={base_res!r} != {name}={res!r}")
            sys.exit(1)
    passed += 1
    return base_res

def assert_eq(label, got, want):
    global passed
    if got != want:
        print(f"FAIL [{label}]: got={got!r} != want={want!r}")
        sys.exit(1)
    passed += 1

# 1. Nonexistent DB behavior & CLI errors
missing_db = str(work_p / "does_not_exist.wal")
rc, out, err = assert_same("missing:stats", "stats", missing_db)
assert_eq("missing:stats:rc", rc, 0)
assert_eq("missing:list", assert_same("missing:list:cmd", "list", missing_db), (0, b"", b""))
rc, out, err = assert_same("missing:get", "get", missing_db, "nope")
assert_eq("missing:get:rc", rc, 1)
assert_eq("missing:compact", assert_same("missing:compact:cmd", "compact", missing_db), (
    0,
    b"before_bytes: 0\nafter_bytes: 0\nbefore_records: 0\nafter_records: 0\nlive_keys: 0\nhealed_tail_bytes: 0\n",
    b"",
))
assert_eq("missing:compact:not_created", os.path.exists(missing_db), False)
assert_eq("cli:no_args", assert_same("cli:no_args:cmd")[0], 2)
assert_eq("cli:bad_cmd", assert_same("cli:bad_cmd:cmd", "bogus", missing_db)[0], 2)
assert_eq("cli:put_bad_argc", assert_same("cli:put_bad_argc:cmd", "put", missing_db, "k")[0], 2)
assert_eq("cli:get_bad_argc", assert_same("cli:get_bad_argc:cmd", "get", missing_db)[0], 2)
assert_eq("cli:list_extra", assert_same("cli:list_extra:cmd", "list", missing_db, "x")[0], 2)

# 2. Independent parallel WAL build + byte-for-byte file equality across def/opt/ref
ops = [
    ("put", "alpha", "1"),
    ("put", "beta", "two"),
    ("put", "empty", ""),
    ("put", "中文键", "你好，世界\n第二行\t\"quoted\""),
    ("put", "alpha", "1_updated"),
    ("del", "beta"),
    ("put", "gamma", "3"),
    ("del", "missing_key"),
    ("put", "beta", "resurrected"),
    ("put", "zebra", "last"),
]
dbs = {}
for name, pref in ENGINES:
    p = str(work_p / f"seq_{name}.wal")
    dbs[name] = p
    for op in ops:
        rc, out, err = run_e(pref, op[0], p, *op[1:])
        assert_eq(f"seq:{name}:{op[0]}:{op[1]}", (rc, out, err), (0, b"OK\n", b""))

raw_def = Path(dbs["def"]).read_bytes()
raw_opt = Path(dbs["opt"]).read_bytes()
raw_ref = Path(dbs["ref"]).read_bytes()
assert_eq("wal:byte_identical_def_opt", raw_def, raw_opt)
assert_eq("wal:byte_identical_def_ref", raw_def, raw_ref)

# Cross-interoperability: every engine reads every other engine's DB identically
for writer_name, db_path in dbs.items():
    assert_same(f"interop:list:{writer_name}", "list", db_path)
    assert_same(f"interop:stats:{writer_name}", "stats", db_path)
    for k in ("alpha", "beta", "empty", "中文键", "gamma", "zebra", "missing_key"):
        assert_same(f"interop:get:{writer_name}:{k}", "get", db_path, k)

# Verify exact expected values & sorted order
rc, out, err = run_e([bin_def], "list", dbs["ref"])
assert_eq("interop:list_exact", out.decode("utf-8").splitlines(), ["alpha", "beta", "empty", "gamma", "zebra", "中文键"])
assert_eq("interop:get_empty", run_e([bin_opt], "get", dbs["def"], "empty"), (0, b"\n", b""))
assert_eq("interop:get_cn", run_e([bin_opt], "get", dbs["ref"], "中文键"), (0, "你好，世界\n第二行\t\"quoted\"\n".encode("utf-8"), b""))
assert_eq("interop:get_alpha", run_e([bin_def], "get", dbs["ref"], "alpha"), (0, b"1_updated\n", b""))
assert_eq("interop:get_beta", run_e([bin_def], "get", dbs["ref"], "beta"), (0, b"resurrected\n", b""))

# 3. Crash / torn-write recovery + tail healing
def clone_db(tag, suffix_bytes):
    out_map = {}
    for name, _ in ENGINES:
        dst = work_p / f"crash_{tag}_{name}.wal"
        dst.write_bytes(raw_ref + suffix_bytes)
        out_map[name] = str(dst)
    return out_map

def test_crash_scenario(tag, corrupt_bytes, expected_corrupt_len):
    cdbs = clone_db(tag, corrupt_bytes)
    # All engines report identical stats (with exact corrupt_tail_bytes) and recover prefix
    for name, pref in ENGINES:
        rc, out, err = run_e(pref, "stats", cdbs[name])
        assert_eq(f"crash:{tag}:{name}:stats_rc", rc, 0)
        assert f"corrupt_tail_bytes: {expected_corrupt_len}\n".encode() in out, (tag, name, out)
        assert b"live_keys: 6\n" in out, (tag, name, out)
        assert_eq(f"crash:{tag}:{name}:get_alpha", run_e(pref, "get", cdbs[name], "alpha"), (0, b"1_updated\n", b""))
        # Write heals corrupt tail atomically so new key is visible on restart
        assert_eq(f"crash:{tag}:{name}:heal_put", run_e(pref, "put", cdbs[name], "after_crash", "ok"), (0, b"OK\n", b""))
        rc2, out2, _ = run_e(pref, "stats", cdbs[name])
        assert b"corrupt_tail_bytes: 0\n" in out2, (tag, name, out2)
        assert b"live_keys: 7\n" in out2, (tag, name, out2)
        assert_eq(f"crash:{tag}:{name}:get_healed", run_e(pref, "get", cdbs[name], "after_crash"), (0, b"ok\n", b""))
    assert_eq(f"crash:{tag}:healed_def_opt", Path(cdbs["def"]).read_bytes(), Path(cdbs["opt"]).read_bytes())
    assert_eq(f"crash:{tag}:healed_def_ref", Path(cdbs["def"]).read_bytes(), Path(cdbs["ref"]).read_bytes())

# 3a. Mid-header truncation
test_crash_scenario("mid_header", b"RKV1\x01\x03\x00", 7)
# 3b. Mid-payload truncation
test_crash_scenario("mid_payload", b"RKV1\x01" + struct.pack("<II", 5, 10) + b"abc", 16)
# 3c. Flipped checksum byte on a valid record
good_extra = b"RKV1\x01" + struct.pack("<II", 3, 3) + b"badval"
good_extra += struct.pack("<I", zlib.crc32(good_extra) & 0xFFFFFFFF)
flipped = bytearray(good_extra)
flipped[-1] ^= 0xFF
test_crash_scenario("bad_crc", bytes(flipped), len(flipped))
# 3d. Bad magic bytes
test_crash_scenario("bad_magic", b"NOPE123456789012345", 19)
# 3e. DEL record with non-zero val_len (must be rejected as corrupt)
bad_del = b"RKV1\x02" + struct.pack("<II", 1, 1) + b"kx"
bad_del += struct.pack("<I", zlib.crc32(bad_del) & 0xFFFFFFFF)
test_crash_scenario("bad_del_val", bad_del, len(bad_del))
# 3f. Huge bogus key_len (0xFFFFFFFF) must not overflow or allocate
huge_len = b"RKV1\x01" + struct.pack("<II", 0xFFFFFFFF, 0) + b"0000"
test_crash_scenario("huge_len", huge_len, len(huge_len))

# 4. Compaction shrinks file, heals corrupt tail, and stays byte-identical across engines
comp_dbs = clone_db("compact", b"GARBAGE")
comp_outputs = []
for name, pref in ENGINES:
    rc, out, err = run_e(pref, "compact", comp_dbs[name])
    assert_eq(f"compact:{name}:rc", rc, 0)
    assert b"healed_tail_bytes: 7\n" in out, (name, out)
    comp_outputs.append((name, out))
assert_eq("compact:out_def_opt", comp_outputs[0][1], comp_outputs[1][1])
assert_eq("compact:out_def_ref", comp_outputs[0][1], comp_outputs[2][1])
assert_eq("compact:wal_def_opt", Path(comp_dbs["def"]).read_bytes(), Path(comp_dbs["opt"]).read_bytes())
assert_eq("compact:wal_def_ref", Path(comp_dbs["def"]).read_bytes(), Path(comp_dbs["ref"]).read_bytes())
assert len(Path(comp_dbs["def"]).read_bytes()) < len(raw_ref) + 7, "compaction did not shrink WAL"

# 5. Bulk stress test: 320 puts/overwrites/deletes + compact + cross-verify
stress_dbs = {name: str(work_p / f"stress_{name}.wal") for name, _ in ENGINES}
# Use Python ref to drive bulk operations quickly into a shared DB, plus Rattle def/opt
expected_map = {}
buf = bytearray()
for i in range(200):
    k = f"key_{i:03d}".encode("utf-8")
    v = f"val_{i}_数据".encode("utf-8")
    rec = b"RKV1\x01" + struct.pack("<II", len(k), len(v)) + k + v
    rec += struct.pack("<I", zlib.crc32(rec) & 0xFFFFFFFF)
    buf.extend(rec)
    expected_map[k] = v
for i in range(0, 200, 2):
    k = f"key_{i:03d}".encode("utf-8")
    v = f"v2_{i}".encode("utf-8")
    rec = b"RKV1\x01" + struct.pack("<II", len(k), len(v)) + k + v
    rec += struct.pack("<I", zlib.crc32(rec) & 0xFFFFFFFF)
    buf.extend(rec)
    expected_map[k] = v
for i in range(0, 200, 5):
    k = f"key_{i:03d}".encode("utf-8")
    rec = b"RKV1\x02" + struct.pack("<II", len(k), 0) + k
    rec += struct.pack("<I", zlib.crc32(rec) & 0xFFFFFFFF)
    buf.extend(rec)
    expected_map.pop(k, None)

for name in stress_dbs:
    Path(stress_dbs[name]).write_bytes(bytes(buf))

assert_same("stress:stats_before", "stats", stress_dbs["ref"])
assert_same("stress:list_before", "list", stress_dbs["ref"])
res_def = run_e([bin_def], "compact", stress_dbs["def"])
res_opt = run_e([bin_opt], "compact", stress_dbs["opt"])
res_ref = run_e(["python3", py_ref], "compact", stress_dbs["ref"])
assert_eq("stress:compact_def_opt", res_def, res_opt)
assert_eq("stress:compact_def_ref", res_def, res_ref)
assert_eq("stress:wal_def_opt", Path(stress_dbs["def"]).read_bytes(), Path(stress_dbs["opt"]).read_bytes())
assert_eq("stress:wal_def_ref", Path(stress_dbs["def"]).read_bytes(), Path(stress_dbs["ref"]).read_bytes())
assert_eq("stress:get_surviving", run_e([bin_opt], "get", stress_dbs["def"], "key_198"), (0, b"v2_198\n", b""))
assert_eq("stress:get_deleted", run_e([bin_opt], "get", stress_dbs["def"], "key_195")[0], 1)

print(f"==> Summary: {passed} passed, 0 failed")
PY