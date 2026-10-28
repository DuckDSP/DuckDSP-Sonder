#!/usr/bin/env bash
# Phase 3 validation on the Mac (ADR 0005 É9). The agent session and the
# Logic steps are manual: see docs/phase3-mac-checklist.md.
#
#   scripts/phase3-validation.sh prepare
#       build sonder-mcp and the tools, print the Claude Code command
#   scripts/phase3-validation.sh check SESSION_DIR PRESET_JSON
#       compare Logic's bounce (preset loaded) with the agent's float
#       export, and both with sonder-render of the source with the preset
#
# Everything goes to validation-logs/phase3/.
set -uo pipefail

cd "$(dirname "$0")/.."
DIR="validation-logs/phase3"
BOUNCES="$DIR/bounces"
BIN="target/release"
# The plugin offline and the offline renderer are the same code: bit exact.
EXACT=-200
# Logic goes through f32 host parameters and its own preset path: a residual
# around -135 dBFS was measured on 28/10 (Vincent: inaudible, accepted).
LOGIC_TOL=-120

build() {
    cargo build --release -p mastering-renderer --bins >"$DIR/build.log" 2>&1 &&
        cargo build --release -p mastering-agent --features mcp --bin sonder-mcp \
            >>"$DIR/build.log" 2>&1 || {
        echo "build FAILED (see $DIR/build.log)"
        exit 1
    }
}

prepare() {
    mkdir -p "$BOUNCES"
    build
    echo "sonder-mcp: $PWD/$BIN/sonder-mcp"
    echo "Add it to Claude Code (once):"
    echo "  claude mcp add --scope user sonder -- \"$PWD/$BIN/sonder-mcp\""
    echo "Put Logic's bounce in: $BOUNCES/agent-preset.wav"
}

# compare NAME A B: one bit-exact comparison, logged.
compare() {
    local name="$1" a="$2" b="$3" thr="${4:-$EXACT}"
    echo "== $name"
    for f in "$a" "$b"; do
        if [ ! -f "$f" ]; then
            echo "   MISSING: $f"
            status=1
            return
        fi
    done
    if "$BIN/sonder-compare" "$a" "$b" --threshold "$thr" --max-lag 4096 \
        >"$DIR/$name.log" 2>&1; then
        echo "   PASS"
    else
        echo "   FAIL"
        status=1
    fi
    sed 's/^/   /' "$DIR/$name.log"
}

check() {
    local session="$1" preset="$2"
    build
    status=0
    local export source
    export="$(ls -t "$session"/exports/*-float.wav 2>/dev/null | head -1)"
    source="$(awk -F'"' '/"path"/ {print $4; exit}' "$session/session.json")"
    if [ -z "$export" ]; then
        echo "no float export in $session/exports: ask the agent for export_master with format float"
        exit 1
    fi
    echo "agent export: $export"
    echo "source:       $source"
    "$BIN/sonder-render" "$source" "$DIR/ref-preset.wav" --state "$preset" >"$DIR/render.log" 2>&1 || {
        echo "sonder-render FAILED (see $DIR/render.log)"
        exit 1
    }
    compare agent-vs-renderer "$DIR/ref-preset.wav" "$export"
    compare logic-vs-agent "$export" "$BOUNCES/agent-preset.wav" "$LOGIC_TOL"
    echo "== measurements of the agent export"
    "$BIN/sonder-measure" "$export" | grep -E "integrated|true peak|range" | sed 's/^/   /'
    echo "== session report: $session/report.md"
    return $status
}

mkdir -p "$DIR"
case "${1:-}" in
    prepare) prepare ;;
    check)
        if [ $# -ne 3 ]; then
            echo "usage: $0 check SESSION_DIR PRESET_JSON"
            exit 2
        fi
        check "$2" "$3"
        ;;
    *) echo "usage: $0 prepare | check SESSION_DIR PRESET_JSON"; exit 2 ;;
esac
