#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1 && [[ -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
    export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RATTLEC="$REPO_ROOT/target/release/rattlec"
BUILD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rattle_csv_stats_test.XXXXXX")"
trap 'rm -rf "$BUILD_DIR"' EXIT

if [[ ! -x "$RATTLEC" ]]; then
    echo "Building rattlec..."
    (cd "$REPO_ROOT" && cargo build --release)
fi

echo "==> Running rattlec built-in tests (default)"
"$RATTLEC" test "$SCRIPT_DIR"

echo "==> Running rattlec built-in tests (-O)"
"$RATTLEC" test "$SCRIPT_DIR" -O

BIN_DEFAULT="$BUILD_DIR/csv_stats_default"
BIN_OPT="$BUILD_DIR/csv_stats_opt"

echo "==> Building csv_stats (default)"
"$RATTLEC" build "$SCRIPT_DIR" -o "$BIN_DEFAULT"

echo "==> Building csv_stats (-O)"
"$RATTLEC" build "$SCRIPT_DIR" -O -o "$BIN_OPT"

PASS=0
FAIL=0

run_case() {
    local sample_rel="$1"
    local name
    name="$(basename "$sample_rel" .csv)"
    local expected_file="$SCRIPT_DIR/expected/${name}.txt"

    local ref_out="$BUILD_DIR/${name}.ref.out"
    local ref_err="$BUILD_DIR/${name}.ref.err"
    local def_out="$BUILD_DIR/${name}.def.out"
    local def_err="$BUILD_DIR/${name}.def.err"
    local opt_out="$BUILD_DIR/${name}.opt.out"
    local opt_err="$BUILD_DIR/${name}.opt.err"

    local ref_rc=0 def_rc=0 opt_rc=0
    (cd "$SCRIPT_DIR" && python3 "$SCRIPT_DIR/ref_csv_stats.py" "$sample_rel") >"$ref_out" 2>"$ref_err" || ref_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_DEFAULT" "$sample_rel") >"$def_out" 2>"$def_err" || def_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_OPT" "$sample_rel") >"$opt_out" 2>"$opt_err" || opt_rc=$?

    local ok=1
    if [[ "$def_rc" -ne "$ref_rc" || "$opt_rc" -ne "$ref_rc" ]]; then
        echo "FAIL [$name]: exit code mismatch (ref=$ref_rc, default=$def_rc, opt=$opt_rc)"
        ok=0
    fi
    if ! cmp -s "$ref_out" "$def_out"; then
        echo "FAIL [$name]: default stdout differs from Python reference"
        diff -u "$ref_out" "$def_out" || true
        ok=0
    fi
    if ! cmp -s "$ref_out" "$opt_out"; then
        echo "FAIL [$name]: -O stdout differs from Python reference"
        diff -u "$ref_out" "$opt_out" || true
        ok=0
    fi
    if ! cmp -s "$ref_err" "$def_err"; then
        echo "FAIL [$name]: default stderr differs from Python reference"
        diff -u "$ref_err" "$def_err" || true
        ok=0
    fi
    if ! cmp -s "$ref_err" "$opt_err"; then
        echo "FAIL [$name]: -O stderr differs from Python reference"
        diff -u "$ref_err" "$opt_err" || true
        ok=0
    fi
    if [[ -f "$expected_file" ]]; then
        if ! cmp -s "$expected_file" "$ref_out"; then
            echo "FAIL [$name]: ref stdout differs from expected/$name.txt"
            diff -u "$expected_file" "$ref_out" || true
            ok=0
        fi
    else
        echo "FAIL [$name]: missing expected file $expected_file"
        ok=0
    fi

    if [[ "$ok" -eq 1 ]]; then
        echo "PASS [$name] (rc=$ref_rc, bytes=$(wc -c <"$ref_out" | tr -d ' '))"
        PASS=$((PASS + 1))
    else
        FAIL=$((FAIL + 1))
    fi
}

echo "==> Running sample corpus"
for sample in "$SCRIPT_DIR"/samples/*.csv; do
    run_case "samples/$(basename "$sample")"
done

echo "==> Running error handling checks"
check_err_case() {
    local label="$1"
    shift
    local ref_out="$BUILD_DIR/${label}.ref.out"
    local ref_err="$BUILD_DIR/${label}.ref.err"
    local def_out="$BUILD_DIR/${label}.def.out"
    local def_err="$BUILD_DIR/${label}.def.err"
    local opt_out="$BUILD_DIR/${label}.opt.out"
    local opt_err="$BUILD_DIR/${label}.opt.err"

    local ref_rc=0 def_rc=0 opt_rc=0
    (cd "$SCRIPT_DIR" && python3 "$SCRIPT_DIR/ref_csv_stats.py" "$@") >"$ref_out" 2>"$ref_err" || ref_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_DEFAULT" "$@") >"$def_out" 2>"$def_err" || def_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_OPT" "$@") >"$opt_out" 2>"$opt_err" || opt_rc=$?

    local ok=1
    if [[ "$ref_rc" -eq 0 || "$def_rc" -ne "$ref_rc" || "$opt_rc" -ne "$ref_rc" ]]; then
        echo "FAIL [$label]: exit code mismatch (ref=$ref_rc, default=$def_rc, opt=$opt_rc)"
        ok=0
    fi
    if ! cmp -s "$ref_out" "$def_out" || ! cmp -s "$ref_out" "$opt_out"; then
        echo "FAIL [$label]: stdout mismatch"
        ok=0
    fi
    if ! cmp -s "$ref_err" "$def_err" || ! cmp -s "$ref_err" "$opt_err"; then
        echo "FAIL [$label]: stderr mismatch"
        diff -u "$ref_err" "$def_err" || true
        diff -u "$ref_err" "$opt_err" || true
        ok=0
    fi
    if [[ "$ok" -eq 1 ]]; then
        echo "PASS [$label] (rc=$ref_rc, stderr='$(cat "$ref_err")')"
        PASS=$((PASS + 1))
    else
        FAIL=$((FAIL + 1))
    fi
}

check_err_case "nonexistent_file" "samples/does_not_exist.csv"
check_err_case "missing_arg"
check_err_case "too_many_args" "samples/empty.csv" "samples/basic.csv"

echo "==> Summary: $PASS passed, $FAIL failed"
if [[ "$FAIL" -ne 0 ]]; then
    exit 1
fi
