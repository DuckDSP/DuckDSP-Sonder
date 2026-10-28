#!/usr/bin/env bash
# Phase 2 validation in Logic (ADR 0004 É8, extended in É12). Logic steps
# are manual: see docs/phase2-logic-checklist.md.
#
#   scripts/phase2-validation.sh prepare   build the tools, write the test
#                                          signal and the offline references
#   scripts/phase2-validation.sh check     compare Logic's bounces with the
#                                          references, measure the true peak
#   scripts/phase2-validation.sh check --skip-ms N
#                                          same, but the automation test
#                                          ignores the first N ms of its
#                                          bounce (Logic starts it from the
#                                          last played state: phase 2 report)
#
# Everything goes to validation-logs/phase2/.
set -uo pipefail

cd "$(dirname "$0")/.."
DIR="validation-logs/phase2"
BOUNCES="$DIR/bounces"
BIN="target/release"
STATES="crates/mastering-tests/corpus/states"
PRESETS="crates/mastering-ui/factory-presets"
CEILING=-1.0
# É12 thresholds (coordinator, 28/10): offline bounces bit exact, real-time
# bounces within -120 dBFS. Automation is sample accurate to within 31
# samples early (ADR 0002 §3.5), so its bounce is held to -60 dBFS.
EXACT=-200
REALTIME=-120
AUTOMATION=-60
# Comp bypass automated on at bar 4 (6 s at 120 BPM, 48 kHz).
AUTO_FRAME=288000
# check --skip-ms: start of the automation bounce left out (0 = none).
AUTO_SKIP_MS=0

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
    # É12: factory presets as Logic loads them, and an automated bypass.
    "$BIN/sonder-render" "$DIR/noise.wav" "$DIR/ref-loud.wav" \
        --state "$PRESETS/04-loud-modern.json" || exit 1
    "$BIN/sonder-render" "$DIR/noise.wav" "$DIR/ref-glue.wav" \
        --state "$PRESETS/02-gentle-glue.json" || exit 1
    "$BIN/sonder-render" "$DIR/noise.wav" "$DIR/ref-glue-auto.wav" \
        --state "$PRESETS/02-gentle-glue.json" --set "$AUTO_FRAME:comp.bypass=1" || exit 1
    echo "Test signal: $DIR/noise.wav"
    echo "Put Logic's bounces in: $BOUNCES/"
}

# compare NAME A B THRESHOLD [SKIP_MS]: one comparison, logged.
compare() {
    local name="$1" a="$2" b="$3" threshold="$4" skip_ms="${5:-0}"
    echo "== $name"
    for f in "$a" "$b"; do
        if [ ! -f "$f" ]; then
            echo "   MISSING: $f"
            status=1
            return
        fi
    done
    if "$BIN/sonder-compare" "$a" "$b" --threshold "$threshold" --max-lag 4096 \
        --skip-ms "$skip_ms" >"$DIR/$name.log" 2>&1; then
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
    # É12.
    compare loud-offline "$DIR/ref-loud.wav" "$BOUNCES/loud-offline.wav" "$EXACT"
    compare loud-realtime "$DIR/ref-loud.wav" "$BOUNCES/loud-realtime.wav" "$REALTIME"
    compare glue-reopened "$DIR/ref-glue.wav" "$BOUNCES/glue-reopened.wav" "$EXACT"
    compare automation "$DIR/ref-glue-auto.wav" "$BOUNCES/glue-auto.wav" "$AUTOMATION" "$AUTO_SKIP_MS"
    echo "== loudness of the Loud & Modern reference (compare with Logic's Loudness Meter: ±0.1 LU, TP +0.2/-0.4 dB)"
    "$BIN/sonder-measure" "$DIR/ref-loud.wav" | grep -E "integrated|true peak" | sed 's/^/   /'
    return $status
}

mkdir -p "$DIR"
case "${1:-}" in
    prepare) prepare ;;
    check)
        if [ "${2:-}" = "--skip-ms" ]; then
            AUTO_SKIP_MS="${3:?--skip-ms needs a duration in ms}"
        elif [ -n "${2:-}" ]; then
            echo "usage: $0 check [--skip-ms N]"
            exit 2
        fi
        check
        ;;
    *) echo "usage: $0 prepare|check [--skip-ms N]"; exit 2 ;;
esac
