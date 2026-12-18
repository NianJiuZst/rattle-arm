#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RATTLEC="$REPO_ROOT/target/release/rattlec"
BUILD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rattle_text_diff_test.XXXXXX")"
trap 'rm -rf "$BUILD_DIR"' EXIT

if [[ ! -x "$RATTLEC" ]]; then
    echo "Building rattlec..."
    (cd "$REPO_ROOT" && cargo build --release)
fi

echo "==> Running rattlec check"
CHECK_OUT="$("$RATTLEC" check "$SCRIPT_DIR")"
printf '%s\n' "$CHECK_OUT" | head -n 1

echo "==> Running rattlec built-in tests (default)"
"$RATTLEC" test "$SCRIPT_DIR"

echo "==> Running rattlec built-in tests (-O)"
"$RATTLEC" test "$SCRIPT_DIR" -O

BIN_DEF="$BUILD_DIR/text_diff_default"
BIN_OPT="$BUILD_DIR/text_diff_opt"

echo "==> Building text_diff (default)"
BUILD_DEF_OUT="$("$RATTLEC" build "$SCRIPT_DIR" -o "$BIN_DEF")"
printf '%s\n' "$BUILD_DEF_OUT" | head -n 1

echo "==> Building text_diff (-O)"
BUILD_OPT_OUT="$("$RATTLEC" build "$SCRIPT_DIR" -O -o "$BIN_OPT")"
printf '%s\n' "$BUILD_OPT_OUT" | head -n 1

python3 - "$SCRIPT_DIR" "$BIN_DEF" "$BIN_OPT" "$BUILD_DIR" <<'PYEOF'
import difflib
import os
import shutil
import subprocess
import sys

script_dir, bin_def, bin_opt, build_dir = sys.argv[1:5]
ref_py = os.path.join(script_dir, "ref_text_diff.py")
samples_dir = os.path.join(script_dir, "samples")
has_posix_diff = shutil.which("diff") is not None

passed = 0
failed = 0


def run_tool(cmd, cwd):
    proc = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    return proc.returncode, proc.stdout, proc.stderr


def check_cmd(label, args, cwd=script_dir):
    global passed, failed
    ref_rc, ref_out, ref_err = run_tool([sys.executable, ref_py] + args, cwd)
    def_rc, def_out, def_err = run_tool([bin_def] + args, cwd)
    opt_rc, opt_out, opt_err = run_tool([bin_opt] + args, cwd)

    ok = True
    if def_rc != ref_rc or opt_rc != ref_rc:
        print(f"FAIL [{label}]: exit mismatch (ref={ref_rc}, def={def_rc}, opt={opt_rc})")
        ok = False
    if def_out != ref_out:
        print(f"FAIL [{label}]: default stdout differs from Python ref")
        print("  ref:", ref_out[:300])
        print("  def:", def_out[:300])
        ok = False
    if opt_out != ref_out:
        print(f"FAIL [{label}]: -O stdout differs from Python ref")
        print("  ref:", ref_out[:300])
        print("  opt:", opt_out[:300])
        ok = False
    if def_err != ref_err:
        print(f"FAIL [{label}]: default stderr differs from Python ref")
        print("  ref:", ref_err)
        print("  def:", def_err)
        ok = False
    if opt_err != ref_err:
        print(f"FAIL [{label}]: -O stderr differs from Python ref")
        print("  ref:", ref_err)
        print("  opt:", opt_err)
        ok = False

    if ok:
        passed += 1
    else:
        failed += 1
    return ref_rc, ref_out, def_out, opt_out


# Import strict patch applier and stats checker independently from ref_text_diff.py
sys.path.insert(0, script_dir)
import ref_text_diff  # noqa: E402

sample_names = sorted(
    name for name in os.listdir(samples_dir)
    if os.path.isdir(os.path.join(samples_dir, name))
)
if not sample_names:
    print("FAIL: no sample directories found")
    sys.exit(1)

print(f"==> Differential & patch round-trip checks across {len(sample_names)} sample pairs")
for name in sample_names:
    rel_a = os.path.join("samples", name, "a.txt")
    rel_b = os.path.join("samples", name, "b.txt")
    abs_a = os.path.join(script_dir, rel_a)
    abs_b = os.path.join(script_dir, rel_b)
    bytes_a = open(abs_a, "rb").read()
    bytes_b = open(abs_b, "rb").read()
    expected_rc = 0 if bytes_a == bytes_b else 1

    # Default (implicit -U 3), explicit -U 0, -U 1, -U 3, -U 10
    for label_suffix, args in [
        ("default", [rel_a, rel_b]),
        ("U0", ["-U", "0", rel_a, rel_b]),
        ("U1", ["-U", "1", rel_a, rel_b]),
        ("U3", ["-U", "3", rel_a, rel_b]),
        ("U10", ["-U", "10", rel_a, rel_b]),
    ]:
        rc, ref_out, def_out, opt_out = check_cmd(f"{name}:{label_suffix}", args)
        if rc != expected_rc:
            print(f"FAIL [{name}:{label_suffix}]: expected POSIX rc={expected_rc}, got {rc}")
            failed += 1
        elif rc == 0 and (def_out or opt_out):
            print(f"FAIL [{name}:{label_suffix}]: identical files must emit empty stdout")
            failed += 1
        else:
            # Strict mathematical patch-application round-trip on BOTH default & -O!
            ok = True
            for tag, patch_bytes in [("ref", ref_out), ("def", def_out), ("opt", opt_out)]:
                try:
                    rebuilt = ref_text_diff.apply_unified_diff(bytes_a, patch_bytes)
                except Exception as exc:
                    print(f"FAIL [{name}:{label_suffix}:roundtrip:{tag}]: patch apply error: {exc}")
                    ok = False
                    continue
                if rebuilt != bytes_b:
                    print(f"FAIL [{name}:{label_suffix}:roundtrip:{tag}]: reconstructed bytes != file_b")
                    ok = False
            if ok:
                passed += 1
            else:
                failed += 1

    # --stat mode and --stat with -U 0 / -U 1
    for stat_label, stat_args in [
        ("stat", ["--stat", rel_a, rel_b]),
        ("stat:U0", ["-U", "0", "--stat", rel_a, rel_b]),
        ("stat:U1", ["--stat", "-U", "1", rel_a, rel_b]),
    ]:
        rc, ref_out, def_out, opt_out = check_cmd(f"{name}:{stat_label}", stat_args)
        if rc != expected_rc:
            print(f"FAIL [{name}:{stat_label}]: expected POSIX rc={expected_rc}, got {rc}")
            failed += 1
        else:
            kv = {}
            for line in def_out.decode("ascii").splitlines():
                k, v = line.split(": ", 1)
                kv[k] = v
            la = int(kv["lines_a"])
            lb = int(kv["lines_b"])
            ins = int(kv["insertions"])
            dels = int(kv["deletions"])
            unch = int(kv["unchanged"])
            hunks = int(kv["hunks"])
            ident = kv["identical"] == "true"
            if (
                la == unch + dels
                and lb == unch + ins
                and ident == (bytes_a == bytes_b)
                and (not ident or (ins == 0 and dels == 0 and hunks == 0))
            ):
                passed += 1
            else:
                print(f"FAIL [{name}:{stat_label}]: stats invariant violated: {kv}")
                failed += 1

    # Cross-check against POSIX `diff -U 3` when available (byte-for-byte on non-ambiguous cases,
    # and patch-apply round-trip / line-count match on all cases).
    if has_posix_diff:
        p = subprocess.run(
            ["diff", "-U", "3", "--label", rel_a, "--label", rel_b, rel_a, rel_b],
            cwd=script_dir,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        if p.returncode != expected_rc:
            print(f"FAIL [{name}:posix_diff]: rc mismatch posix={p.returncode}, expected={expected_rc}")
            failed += 1
        else:
            # Verify POSIX diff patch also round-trips under our strict patch applier!
            try:
                posix_rebuilt = ref_text_diff.apply_unified_diff(bytes_a, p.stdout)
                if posix_rebuilt == bytes_b:
                    passed += 1
                else:
                    print(f"FAIL [{name}:posix_diff]: strict patch applier mismatch")
                    failed += 1
            except Exception as exc:
                print(f"FAIL [{name}:posix_diff]: patch apply error: {exc}")
                failed += 1

    # Cross-check against Python stdlib difflib.unified_diff on clean LF-terminated UTF-8 files
    if (bytes_a == b"" or bytes_a.endswith(b"\n")) and (bytes_b == b"" or bytes_b.endswith(b"\n")):
        lines_a_u = bytes_a.decode("utf-8").splitlines(keepends=True)
        lines_b_u = bytes_b.decode("utf-8").splitlines(keepends=True)
        du = "".join(difflib.unified_diff(lines_a_u, lines_b_u, rel_a, rel_b, n=3)).encode("utf-8")
        try:
            du_rebuilt = ref_text_diff.apply_unified_diff(bytes_a, du)
            if du_rebuilt == bytes_b:
                passed += 1
            else:
                print(f"FAIL [{name}:difflib]: round-trip mismatch")
                failed += 1
        except Exception as exc:
            print(f"FAIL [{name}:difflib]: patch apply error: {exc}")
            failed += 1

print("==> Explicit exact match check vs POSIX `diff -U 0/1/3` & Python `difflib` on canonical fixtures")
for name in [
    "identical_ascii",
    "empty_empty",
    "empty_to_nonempty",
    "nonempty_to_empty",
    "single_line_edit",
    "insert_start",
    "insert_middle",
    "insert_end",
    "delete_start",
    "delete_middle",
    "delete_end",
    "no_nl_a_only",
    "no_nl_b_only",
    "no_nl_both_same",
    "no_nl_both_diff",
    "crlf_vs_lf",
]:
    rel_a = os.path.join("samples", name, "a.txt")
    rel_b = os.path.join("samples", name, "b.txt")
    abs_a = os.path.join(script_dir, rel_a)
    abs_b = os.path.join(script_dir, rel_b)
    bytes_a = open(abs_a, "rb").read()
    bytes_b = open(abs_b, "rb").read()
    for ctx in ["0", "1", "3"]:
        d_rc, d_out, d_err = run_tool([bin_def, "-U", ctx, rel_a, rel_b], script_dir)
        o_rc, o_out, o_err = run_tool([bin_opt, "-U", ctx, rel_a, rel_b], script_dir)
        # On insert_start/delete_start at -U 0, Apple/FreeBSD diff emits -1,0/+1,0 while
        # GNU diff, git diff, and Python difflib emit canonical -0,0/+0,0. Compare those
        # two cases against Python difflib directly for cross-platform determinism.
        if ctx == "0" and name in ("insert_start", "delete_start"):
            la_u = bytes_a.decode("utf-8").splitlines(keepends=True)
            lb_u = bytes_b.decode("utf-8").splitlines(keepends=True)
            expected = "".join(difflib.unified_diff(la_u, lb_u, rel_a, rel_b, n=0)).encode("utf-8")
            exp_rc = 0 if bytes_a == bytes_b else 1
            if d_rc == exp_rc == o_rc and d_out == expected == o_out and not d_err and not o_err:
                passed += 1
            else:
                print(f"FAIL [difflib_exact:{name}:U0]: differs from Python difflib")
                print("  difflib:", repr(expected[:300]))
                print("  def:    ", repr(d_out[:300]))
                failed += 1
        elif has_posix_diff:
            p = subprocess.run(
                ["diff", "-U", ctx, "--label", rel_a, "--label", rel_b, rel_a, rel_b],
                cwd=script_dir,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            if d_rc == p.returncode == o_rc and d_out == p.stdout == o_out and not d_err and not o_err:
                passed += 1
            else:
                print(f"FAIL [posix_exact:{name}:U{ctx}]: differs from system diff -U {ctx}")
                print("  posix:", repr(p.stdout[:300]))
                print("  def:  ", repr(d_out[:300]))
                failed += 1

print("==> Complexity limit & large context clamping checks")
big_a = os.path.join(build_dir, "big_a.txt")
big_b = os.path.join(build_dir, "big_b.txt")
with open(big_a, "wb") as f:
    f.writelines(f"old_{i}\n".encode("ascii") for i in range(1200))
with open(big_b, "wb") as f:
    f.writelines(f"new_{i}\n".encode("ascii") for i in range(1200))
check_cmd("limit:edit_dist_exceeded", [big_a, big_b])
check_cmd("ctx:huge_clamped", ["-U", "9999999999", "samples/single_line_edit/a.txt", "samples/single_line_edit/b.txt"])
check_cmd("ctx:leading_zeros", ["-U", "001", "samples/multi_hunk_gap/a.txt", "samples/multi_hunk_gap/b.txt"])

print("==> CLI error handling (exit 2)")
error_cases = [
    ("err:no_args", []),
    ("err:one_arg", ["samples/identical_ascii/a.txt"]),
    ("err:three_args", ["samples/identical_ascii/a.txt", "samples/identical_ascii/b.txt", "extra"]),
    ("err:missing_file_a", ["samples/nope_a.txt", "samples/identical_ascii/b.txt"]),
    ("err:missing_file_b", ["samples/identical_ascii/a.txt", "samples/nope_b.txt"]),
    ("err:u_missing_val", ["-U"]),
    ("err:u_missing_files", ["-U", "2", "samples/identical_ascii/a.txt"]),
    ("err:u_negative", ["-U", "-1", "samples/identical_ascii/a.txt", "samples/identical_ascii/b.txt"]),
    ("err:u_alpha", ["-U", "abc", "samples/identical_ascii/a.txt", "samples/identical_ascii/b.txt"]),
    ("err:u_plus", ["-U", "+3", "samples/identical_ascii/a.txt", "samples/identical_ascii/b.txt"]),
    ("err:u_empty", ["-U", "", "samples/identical_ascii/a.txt", "samples/identical_ascii/b.txt"]),
    ("err:unknown_flag", ["--bogus", "samples/identical_ascii/a.txt", "samples/identical_ascii/b.txt"]),
    ("err:short_flag", ["-z", "samples/identical_ascii/a.txt", "samples/identical_ascii/b.txt"]),
]
for label, args in error_cases:
    rc, _, _, _ = check_cmd(label, args)
    if rc != 2:
        print(f"FAIL [{label}]: expected exit 2, got {rc}")
        failed += 1

print(f"==> Summary: {passed} passed, {failed} failed")
if failed != 0:
    sys.exit(1)
PYEOF
