#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1 && [[ -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
    export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RATTLEC="$REPO_ROOT/target/release/rattlec"
BUILD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rattle_json_tool_test.XXXXXX")"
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

BIN_DEF="$BUILD_DIR/json_tool_default"
BIN_OPT="$BUILD_DIR/json_tool_opt"

echo "==> Building json_tool (default)"
BUILD_DEF_OUT="$("$RATTLEC" build "$SCRIPT_DIR" -o "$BIN_DEF")"
printf '%s\n' "$BUILD_DEF_OUT" | head -n 1

echo "==> Building json_tool (-O)"
BUILD_OPT_OUT="$("$RATTLEC" build "$SCRIPT_DIR" -O -o "$BIN_OPT")"
printf '%s\n' "$BUILD_OPT_OUT" | head -n 1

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
    (cd "$SCRIPT_DIR" && python3 "$SCRIPT_DIR/ref_json_tool.py" "$@") >"$ref_out" 2>"$ref_err" || ref_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_DEF" "$@") >"$def_out" 2>"$def_err" || def_rc=$?
    (cd "$SCRIPT_DIR" && "$BIN_OPT" "$@") >"$opt_out" 2>"$opt_err" || opt_rc=$?

    local ok=1
    if [[ "$def_rc" -ne "$ref_rc" || "$opt_rc" -ne "$ref_rc" ]]; then
        echo "FAIL [$label]: exit mismatch (ref=$ref_rc, def=$def_rc, opt=$opt_rc)"
        ok=0
    fi
    if ! cmp -s "$ref_out" "$def_out"; then
        echo "FAIL [$label]: default stdout differs from Python ref"
        diff -u "$ref_out" "$def_out" | head -n 30 || true
        ok=0
    fi
    if ! cmp -s "$ref_out" "$opt_out"; then
        echo "FAIL [$label]: -O stdout differs from Python ref"
        diff -u "$ref_out" "$opt_out" | head -n 30 || true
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

echo "==> Valid samples: validate / stats / format / format idempotency"
for sample in "$SCRIPT_DIR"/samples/valid/*.json; do
    rel="samples/valid/$(basename "$sample")"
    name="$(basename "$sample" .json)"
    cmp_cmd "validate:$name" validate "$rel"
    cmp_cmd "stats:$name" stats "$rel"
    cmp_cmd "format:$name" format "$rel"

    # Format idempotency check: format(format(x)) == format(x)
    fmt1="$BUILD_DIR/fmt1_${name}.json"
    fmt2_def="$BUILD_DIR/fmt2_def_${name}.json"
    fmt2_opt="$BUILD_DIR/fmt2_opt_${name}.json"
    (cd "$SCRIPT_DIR" && "$BIN_DEF" format "$rel") >"$fmt1"
    "$BIN_DEF" format "$fmt1" >"$fmt2_def"
    "$BIN_OPT" format "$fmt1" >"$fmt2_opt"
    if cmp -s "$fmt1" "$fmt2_def" && cmp -s "$fmt1" "$fmt2_opt"; then
        PASS=$((PASS + 1))
    else
        echo "FAIL [idempotent:$name]: format(format(x)) != format(x)"
        FAIL=$((FAIL + 1))
    fi
done

echo "==> get subcommand tests"
cmp_cmd "get:root" get samples/valid/nested.json .
cmp_cmd "get:user0_name" get samples/valid/nested.json users.0.name
cmp_cmd "get:user1_score0" get samples/valid/nested.json users.1.scores.0
cmp_cmd "get:dup_last_wins" get samples/valid/nested.json dup
cmp_cmd "get:empty_obj" get samples/valid/nested.json empty
cmp_cmd "get:utf8_surrogate" get samples/valid/utf8_unicode.json surrogate
cmp_cmd "get:nul_escape" get samples/valid/escapes.json nul
cmp_cmd "get:large_last_name" get samples/valid/large_600.json items.599.name
cmp_cmd "get:large_nested" get samples/valid/large_600.json items.1.meta.rank
cmp_cmd "get:missing_key" get samples/valid/nested.json users.0.missing
cmp_cmd "get:oob_index" get samples/valid/nested.json users.5
cmp_cmd "get:leading_zero_index" get samples/valid/nested.json users.00.name
cmp_cmd "get:into_primitive" get samples/valid/nested.json users.0.name.x
cmp_cmd "get:invalid_empty" get samples/valid/nested.json ""
cmp_cmd "get:invalid_leading_dot" get samples/valid/nested.json .users
cmp_cmd "get:invalid_trailing_dot" get samples/valid/nested.json users.
cmp_cmd "get:invalid_double_dot" get samples/valid/nested.json users..name

echo "==> Invalid samples"
for sample in "$SCRIPT_DIR"/samples/invalid/*.json; do
    rel="samples/invalid/$(basename "$sample")"
    name="$(basename "$sample" .json)"
    cmp_cmd "invalid:validate:$name" validate "$rel"
done
cmp_cmd "invalid:stats" stats samples/invalid/trailing_comma_array.json
cmp_cmd "invalid:format" format samples/invalid/lone_high_surrogate.json
cmp_cmd "invalid:get" get samples/invalid/leading_zero.json .

echo "==> CLI error handling"
cmp_cmd "err:no_args"
cmp_cmd "err:unknown_cmd" bogus samples/valid/nested.json
cmp_cmd "err:get_missing_path" get samples/valid/nested.json
cmp_cmd "err:validate_extra_arg" validate samples/valid/nested.json extra
cmp_cmd "err:missing_file" validate samples/valid/does_not_exist.json

echo "==> Summary: $PASS passed, $FAIL failed"
if [[ "$FAIL" -ne 0 ]]; then
    exit 1
fi
