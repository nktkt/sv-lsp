#!/usr/bin/env bash
# End-to-end LSP smoke test:
#   1. initialize → expect serverInfo
#   2. initialized
#   3. didOpen with `module foo; endmodule`
#   4. textDocument/definition at the `foo` token → expect a Location
#
# Portable: no GNU `timeout` required.
set -euo pipefail

BIN="${1:-target/debug/sv-lsp}"
[[ -x "$BIN" ]] || { echo "binary not found: $BIN"; exit 1; }

framed() {
    local body="$1"
    printf 'Content-Length: %d\r\n\r\n%s' "${#body}" "$body"
}

INIT='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{},"rootUri":null,"processId":null}}'
INITIALIZED='{"jsonrpc":"2.0","method":"initialized","params":{}}'
# A document `module foo; endmodule\n`. The `foo` token is at column 7-10
# (0-indexed character 7).
DIDOPEN='{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/x.sv","languageId":"systemverilog","version":1,"text":"module foo;\nendmodule\n"}}}'
DEF='{"jsonrpc":"2.0","id":2,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///tmp/x.sv"},"position":{"line":0,"character":8}}}'

TMP=$(mktemp)
trap 'rm -f "$TMP"' EXIT

{
    framed "$INIT"
    sleep 0.2
    framed "$INITIALIZED"
    framed "$DIDOPEN"
    sleep 0.2
    framed "$DEF"
    sleep 0.5
} | "$BIN" >"$TMP" 2>/dev/null &
PID=$!
sleep 1.5
kill -TERM "$PID" 2>/dev/null || true
wait "$PID" 2>/dev/null || true

RESP=$(cat "$TMP")

ok=true
echo "$RESP" | grep -q '"serverInfo"' || { echo "FAIL: no serverInfo"; ok=false; }
echo "$RESP" | grep -q '"id":2'        || { echo "FAIL: no definition response"; ok=false; }
echo "$RESP" | grep -q 'file:///tmp/x.sv' || { echo "FAIL: definition missing file URI"; ok=false; }

if $ok; then
    echo "OK: initialize + didOpen + definition all responded"
    exit 0
else
    echo "--- response ---"
    printf '%s\n' "$RESP" | head -c 1500
    echo
    exit 1
fi
