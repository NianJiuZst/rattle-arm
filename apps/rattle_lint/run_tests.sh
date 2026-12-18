#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1 && [[ -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
    export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RATTLEC="$REPO_ROOT/target/release/rattlec"
BUILD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rattle_lint_test.XXXXXX")"
trap 'rm -rf "$BUILD_DIR"' EXIT

if [[ ! -x "$RATTLEC" ]]; then
    echo "Building rattlec..."
    (cd "$REPO_ROOT" && cargo build --release)
fi

echo "==> Running rattlec fmt --check"
"$RATTLEC" fmt --check "$SCRIPT_DIR"/src/*.rt

echo "==> Running rattlec check"
CHECK_OUT="$("$RATTLEC" check "$SCRIPT_DIR")"
printf '%s\n' "$CHECK_OUT" | head -n 1

echo "==> Running rattlec built-in tests (default)"
"$RATTLEC" test "$SCRIPT_DIR"

echo "==> Running rattlec built-in tests (-O)"
"$RATTLEC" test "$SCRIPT_DIR" -O

BIN_DEF="$BUILD_DIR/rattle_lint_default"
BIN_OPT="$BUILD_DIR/rattle_lint_opt"

echo "==> Building rattle_lint (default)"
BUILD_DEF_OUT="$("$RATTLEC" build "$SCRIPT_DIR" -o "$BIN_DEF")"
printf '%s\n' "$BUILD_DEF_OUT" | head -n 1

echo "==> Building rattle_lint (-O)"
BUILD_OPT_OUT="$("$RATTLEC" build "$SCRIPT_DIR" -O -o "$BIN_OPT")"
printf '%s\n' "$BUILD_OPT_OUT" | head -n 1

python3 - "$SCRIPT_DIR" "$REPO_ROOT" "$BIN_DEF" "$BIN_OPT" "$BUILD_DIR" <<'PYEOF'
import glob
import os
import subprocess
import sys

script_dir, repo_root, bin_def, bin_opt, build_dir = sys.argv[1:6]
ref_py = os.path.join(script_dir, "ref_rattle_lint.py")

passed = 0
failed = 0


def run_tool(cmd, cwd):
    p = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    return p.returncode, p.stdout, p.stderr


def cmp_cmd(label, args, expected_rc=None, cwd=script_dir):
    global passed, failed
    r_rc, r_out, r_err = run_tool([sys.executable, ref_py] + args, cwd)
    d_rc, d_out, d_err = run_tool([bin_def] + args, cwd)
    o_rc, o_out, o_err = run_tool([bin_opt] + args, cwd)

    ok = True
    if not (d_rc == r_rc == o_rc):
        print(f"FAIL [{label}]: exit mismatch ref={r_rc} def={d_rc} opt={o_rc}")
        ok = False
    if expected_rc is not None and r_rc != expected_rc:
        print(f"FAIL [{label}]: expected rc={expected_rc}, got {r_rc}")
        ok = False
    if d_out != r_out:
        print(f"FAIL [{label}]: default stdout != Python ref\n  ref={r_out!r}\n  def={d_out!r}")
        ok = False
    if o_out != r_out:
        print(f"FAIL [{label}]: -O stdout != Python ref\n  ref={r_out!r}\n  opt={o_out!r}")
        ok = False
    if d_err != r_err:
        print(f"FAIL [{label}]: default stderr != Python ref\n  ref={r_err!r}\n  def={d_err!r}")
        ok = False
    if o_err != r_err:
        print(f"FAIL [{label}]: -O stderr != Python ref\n  ref={r_err!r}\n  opt={o_err!r}")
        ok = False

    if ok:
        passed += 1
    else:
        failed += 1
    return r_out


# Create adversarial fixtures in BUILD_DIR (keeps repo fixture-free and tests exact cases).
def write_fx(name, content: bytes) -> str:
    path = os.path.join(build_dir, name)
    open(path, "wb").write(content)
    return path


fx_clean_tricky = write_fx(
    "clean_tricky.rt",
    (
        "// unsafe { assume { extern \"C\" {} } }\n"
        "/* outer /* unsafe {} */ assume {} */\n"
        "// UTF-8 comment: 你好 🚀\n"
        "\n"
        "#[total]\n"
        "fn helper(c: u8) -> u8\n"
        "    requires { c >= b'\\0' }\n"
        "    ensures { result == c }\n"
        "{\n"
        "    let s = \"unsafe { assume { extern \\\"C\\\" {} } } 你好\";\n"
        "    let _q = b'\"'; // comment after double-quote byte lit\n"
        "    let _a = b'\\''; // comment after escaped apostrophe byte lit\n"
        "    let _bs = b'\\\\'; // comment after escaped backslash byte lit\n"
        "    let _hx = b'\\x41';\n"
        "    let unsafe_count = len(s);\n"
        "    let _ = unsafe_count;\n"
        "    c\n"
        "}\n"
        "#[test]\n"
        "fn test_ok() {\n"
        "    assert_eq_bool(helper(b'x') == b'x', true);\n"
        "}\n"
    ).encode("utf-8"),
)

fx_safety = write_fx(
    "has_safety.rt",
    (
        "extern \"C\" {\n"
        "    fn foo();\n"
        "}\n"
        "fn main() {\n"
        "    unsafe {\n"
        "        assume { true };\n"
        "    };\n"
        "}\n"
    ).encode("utf-8"),
)

fx_style = write_fx(
    "has_style.rt",
    (
        "fn bad() {   \n"
        "\tlet x = 1;\t\r\n"
        "    let long_str = \"" + ("a" * 115) + "\";\n"
        "    // trailing space in comment \n"
        "}\n"
    ).encode("utf-8"),
)

fx_empty = write_fx("empty.rt", b"")
fx_no_nl = write_fx("no_nl.rt", b"fn lone() { /* nested /* c */ end */ }")

print("==> Adversarial fixture differential checks")
out_clean = cmp_cmd("audit:clean_tricky", ["audit", fx_clean_tricky], expected_rc=0)
assert b"unsafe=0 assume=0 extern=0" in out_clean, out_clean
cmp_cmd("check:clean_tricky:strict", ["check", "--strict-safety", fx_clean_tricky], expected_rc=0)

out_safety = cmp_cmd("audit:has_safety", ["audit", fx_safety], expected_rc=0)
assert b"unsafe=1 assume=1 extern=1" in out_safety, out_safety
cmp_cmd("check:has_safety:nonstrict", ["check", fx_safety], expected_rc=0)
cmp_cmd("check:has_safety:strict", ["check", "--strict-safety", fx_safety], expected_rc=1)

cmp_cmd("audit:has_style", ["audit", fx_style], expected_rc=0)
cmp_cmd("check:has_style:default120", ["check", fx_style], expected_rc=1)
cmp_cmd("check:has_style:max200", ["check", "--max-line", "200", fx_style], expected_rc=1)
cmp_cmd("check:has_style:max20", ["check", "--max-line", "20", fx_clean_tricky], expected_rc=1)

cmp_cmd("audit:empty", ["audit", fx_empty], expected_rc=0)
cmp_cmd("check:empty", ["check", "--strict-safety", fx_empty], expected_rc=0)
cmp_cmd("audit:no_nl", ["audit", fx_no_nl], expected_rc=0)
cmp_cmd("check:no_nl", ["check", "--strict-safety", fx_no_nl], expected_rc=0)

cmp_cmd("audit:multi", ["audit", fx_clean_tricky, fx_safety, fx_empty, fx_no_nl], expected_rc=0)

print("==> Self-hosting ecosystem audit across ALL 7 verified apps")
all_app_files = sorted(
    glob.glob(os.path.join(repo_root, "apps", "*", "src", "*.rt"))
)
rel_files = [os.path.relpath(p, repo_root) for p in all_app_files]
assert len(rel_files) >= 18, f"expected >= 18 app .rt files, got {len(rel_files)}"

eco_audit = cmp_cmd("eco:audit:all7", ["audit"] + rel_files, expected_rc=0, cwd=repo_root)
print(eco_audit.decode("utf-8").splitlines()[-1])
assert b"unsafe=0 assume=0 extern=0" in eco_audit.splitlines()[-1], eco_audit.splitlines()[-1]

# Strict safety check on rattle_lint itself and all 7 apps (ignore style line-length warnings on older apps).
self_files = sorted(os.path.relpath(p, repo_root) for p in glob.glob(os.path.join(script_dir, "src", "*.rt")))
cmp_cmd("self:check:strict", ["check", "--strict-safety", "--max-line", "200"] + self_files, expected_rc=0, cwd=repo_root)
cmp_cmd("eco:check:strict:max400", ["check", "--strict-safety", "--max-line", "400"] + rel_files, expected_rc=0, cwd=repo_root)

print("==> CLI error handling (exit 2)")
for label, args in [
    ("err:no_args", []),
    ("err:one_arg", ["audit"]),
    ("err:bad_cmd", ["bogus", fx_empty]),
    ("err:no_files_after_flag", ["check", "--strict-safety"]),
    ("err:missing_max_val", ["check", "--max-line"]),
    ("err:max_zero", ["check", "--max-line", "0", fx_empty]),
    ("err:max_neg", ["check", "--max-line", "-10", fx_empty]),
    ("err:max_alpha", ["check", "--max-line", "abc", fx_empty]),
    ("err:unknown_flag", ["check", "--bogus", fx_empty]),
    ("err:flag_in_audit", ["audit", "--strict-safety", fx_empty]),
    ("err:missing_file", ["audit", os.path.join(build_dir, "does_not_exist.rt")]),
]:
    cmp_cmd(label, args, expected_rc=2)

print(f"==> Summary: {passed} passed, {failed} failed")
if failed != 0:
    sys.exit(1)
PYEOF
