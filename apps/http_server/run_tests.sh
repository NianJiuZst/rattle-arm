#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1 && [[ -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
    export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RATTLEC="$REPO_ROOT/target/release/rattlec"
BUILD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rattle_http_server_test.XXXXXX")"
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

BIN_DEF="$BUILD_DIR/http_server_default"
BIN_OPT="$BUILD_DIR/http_server_opt"

echo "==> Building http_server (default)"
"$RATTLEC" build "$SCRIPT_DIR" -o "$BIN_DEF" | grep -E "^(Verification|Built)"

echo "==> Building http_server (-O)"
"$RATTLEC" build "$SCRIPT_DIR" -O -o "$BIN_OPT" | grep -E "^(Verification|Built)"

echo "==> Running differential HTTP/TCP test suite (ref vs default vs -O)"
python3 "$SCRIPT_DIR/test_http.py" "$BIN_DEF" "$BIN_OPT" "$SCRIPT_DIR/ref_http_server.py"
