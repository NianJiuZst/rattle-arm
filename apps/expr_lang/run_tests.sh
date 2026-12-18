#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1 && [[ -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
    export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RATTLEC="$REPO_ROOT/target/release/rattlec"
BUILD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rattle_expr_lang_test.XXXXXX")"
trap 'rm -rf "$BUILD_DIR"' EXIT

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

BIN_DEF="$BUILD_DIR/expr_lang_default"
BIN_OPT="$BUILD_DIR/expr_lang_opt"

echo "==> Building expr_lang (default)"
"$RATTLEC" build "$SCRIPT_DIR" -o "$BIN_DEF" | grep -E "^(Verification|Built)"

echo "==> Building expr_lang (-O)"
"$RATTLEC" build "$SCRIPT_DIR" -O -o "$BIN_OPT" | grep -E "^(Verification|Built)"

PASS=0
FAIL=0

cmp_cmd() {
    local label="$1"
    shift
    local ref_out="$BUILD_DIR/ref.out"
    local ref_err="$BUILD_DIR/ref.err"
    local def_out="$BUILD_DIR/def.out"
    local def_err="$BUILD_DIR/def.err"
    local opt_out="$BUILD_DIR/opt.out"
    local opt_err="$BUILD_DIR/opt.err"

    local ref_rc=0 def_rc=0 opt_rc=0
    (cd "$SCRIPT_DIR" && python3 "$SCRIPT_DIR/ref_expr_lang.py" "$@") >"$ref_out" 2>"$ref_err" || ref_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_DEF" "$@") >"$def_out" 2>"$def_err" || def_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_OPT" "$@") >"$opt_out" 2>"$opt_err" || opt_rc=$?

    local ok=1
    if [[ "$def_rc" -ne "$ref_rc" || "$opt_rc" -ne "$ref_rc" ]]; then
        echo "FAIL [$label]: exit mismatch (ref=$ref_rc, def=$def_rc, opt=$opt_rc)"
        ok=0
    fi
    if ! cmp -s "$ref_out" "$def_out"; then
        echo "FAIL [$label]: default stdout differs from Python ref"
        diff -u "$ref_out" "$def_out" || true
        ok=0
    fi
    if ! cmp -s "$ref_out" "$opt_out"; then
        echo "FAIL [$label]: -O stdout differs from Python ref"
        diff -u "$ref_out" "$opt_out" || true
        ok=0
    fi
    if ! cmp -s "$ref_err" "$def_err"; then
        echo "FAIL [$label]: default stderr differs from Python ref"
        diff -u "$ref_err" "$def_err" || true
        ok=0
    fi
    if ! cmp -s "$ref_err" "$opt_err"; then
        echo "FAIL [$label]: -O stderr differs from Python ref"
        diff -u "$ref_err" "$opt_err" || true
        ok=0
    fi

    if [[ "$ok" -eq 1 ]]; then
        PASS=$((PASS + 1))
    else
        FAIL=$((FAIL + 1))
    fi
}

echo "==> Valid samples: run / fmt / ast / fmt-idempotency / run(fmt)==run"
for sample in "$SCRIPT_DIR"/samples/valid/*.expr; do
    rel="samples/valid/$(basename "$sample")"
    name="$(basename "$sample" .expr)"
    cmp_cmd "run:$name" run "$rel"
    cmp_cmd "fmt:$name" fmt "$rel"
    cmp_cmd "ast:$name" ast "$rel"

    fmt1="$BUILD_DIR/fmt1_${name}.expr"
    fmt2_def="$BUILD_DIR/fmt2_def_${name}.expr"
    fmt2_opt="$BUILD_DIR/fmt2_opt_${name}.expr"
    run_orig="$BUILD_DIR/run_orig_${name}.out"
    run_fmt_def="$BUILD_DIR/run_fmt_def_${name}.out"
    run_fmt_opt="$BUILD_DIR/run_fmt_opt_${name}.out"

    (cd "$SCRIPT_DIR" && "$BIN_DEF" fmt "$rel") >"$fmt1"
    "$BIN_DEF" fmt "$fmt1" >"$fmt2_def"
    "$BIN_OPT" fmt "$fmt1" >"$fmt2_opt"
    if cmp -s "$fmt1" "$fmt2_def" && cmp -s "$fmt1" "$fmt2_opt"; then
        PASS=$((PASS + 1))
    else
        echo "FAIL [fmt_idempotent:$name]"
        FAIL=$((FAIL + 1))
    fi

    (cd "$SCRIPT_DIR" && "$BIN_DEF" run "$rel") >"$run_orig"
    "$BIN_DEF" run "$fmt1" >"$run_fmt_def"
    "$BIN_OPT" run "$fmt1" >"$run_fmt_opt"
    if cmp -s "$run_orig" "$run_fmt_def" && cmp -s "$run_orig" "$run_fmt_opt"; then
        PASS=$((PASS + 1))
    else
        echo "FAIL [fmt_semantics:$name]"
        diff -u "$run_orig" "$run_fmt_def" || true
        FAIL=$((FAIL + 1))
    fi
done

echo "==> Error samples"
for sample in "$SCRIPT_DIR"/samples/error/*.expr; do
    rel="samples/error/$(basename "$sample")"
    name="$(basename "$sample" .expr)"
    cmp_cmd "err:$name" run "$rel"
done

echo "==> CLI error handling"
cmp_cmd "cli:no_args"
cmp_cmd "cli:bad_cmd" bogus samples/valid/short_circuit.expr
cmp_cmd "cli:extra_arg" run samples/valid/short_circuit.expr extra
cmp_cmd "cli:missing_file" run samples/valid/does_not_exist.expr

echo "==> Summary: $PASS passed, $FAIL failed"
if [[ "$FAIL" -ne 0 ]]; then
    exit 1
fi
