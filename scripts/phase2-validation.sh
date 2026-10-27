#!/usr/bin/env bash
# Phase 2 validation in Logic (ADR 0004 É8). Logic steps are manual: see
# docs/phase2-logic-checklist.md.
#
#   scripts/phase2-validation.sh prepare   build the tools, write the test
#                                          signal and the offline references
#   scripts/phase2-validation.sh check     compare Logic's bounces with the
#                                          references, measure the true peak
#
# Everything goes to validation-logs/phase2/.
set -uo pipefail

cd "$(dirname "$0")/.."
DIR="validation-logs/phase2"
BOUNCES="$DIR/bounces"
BIN="target/release"
STATES="crates/mastering-tests/corpus/states"
CEILING=-1.0

build() {
    cargo build --release -p mastering-renderer --bins >"$DIR/build.log" 2>&1 || {
        echo "build FAILED (see $DIR/build.log)"
        exit 1
    }
}

prepare() {
    mkdir -p "$BOUNCES"
    build
    # The same signal as phase 1 (deterministic): the phase 1 project
    # plays it already.
    "$BIN/sonder-signal" "$DIR/noise.wav" noise --seconds 12 --rate 48000 --peak -12 || exit 1
    "$BIN/sonder-render" "$DIR/noise.wav" "$DIR/ref-phase1.wav" \
        --state "$STATES/phase1-reference.json" || exit 1
    "$BIN/sonder-render" "$DIR/noise.wav" "$DIR/ref-limiter.wav" \
        --state "$STATES/logic-limiter.json" || exit 1
    echo "Test signal: $DIR/noise.wav"
    echo "Put Logic's bounces in: $BOUNCES/"
}

# compare NAME A B THRESHOLD: one comparison, logged.
compare() {
    local name="$1" a="$2" b="$3" threshold="$4"
    echo "== $name"
    for f in "$a" "$b"; do
        if [ ! -f "$f" ]; then
            echo "   MISSING: $f"
            status=1
            return
        fi
    done
    if "$BIN/sonder-compare" "$a" "$b" --threshold "$threshold" --max-lag 4096 \
        >"$DIR/$name.log" 2>&1; then
        echo "   PASS"
    else
        echo "   FAIL"
        status=1
    fi
    sed 's/^/   /' "$DIR/$name.log"
}

# true_peak FILE: the bounce's true peak (4x, É3) against the ceiling.
true_peak() {
    local f="$1"
    echo "== true-peak"
    if [ ! -f "$f" ]; then
        echo "   MISSING: $f"
        status=1
        return
    fi
    "$BIN/sonder-measure" "$f" >"$DIR/true-peak.log" 2>&1
    # Full precision from the JSON report (the text rounds to 0.01 dB).
    local tp
    tp="$("$BIN/sonder-measure" "$f" --json |
        awk -F': ' '/"max_true_peak_dbtp"/ {gsub(/,/, "", $2); print $2}')"
    if awk -v tp="$tp" -v c="$CEILING" 'BEGIN { exit !(tp != "" && tp + 0 <= c) }'; then
        echo "   PASS ($tp dBTP, ceiling $CEILING)"
    else
        echo "   FAIL ($tp dBTP, ceiling $CEILING)"
        status=1
    fi
    sed 's/^/   /' "$DIR/true-peak.log" | head -9
}

check() {
    build
    status=0
    # Sample-aligned (a lag would fail the residual) and within -90 dBFS:
    # Logic compensates the 2 ms latency exactly.
    compare phase1-reopened "$DIR/ref-phase1.wav" "$BOUNCES/phase1-reopened.wav" -90
    compare limiter "$DIR/ref-limiter.wav" "$BOUNCES/logic-limiter.wav" -90
    true_peak "$BOUNCES/logic-limiter.wav"
    return $status
}

mkdir -p "$DIR"
case "${1:-}" in
    prepare) prepare ;;
    check) check ;;
    *) echo "usage: $0 prepare|check"; exit 2 ;;
esac
