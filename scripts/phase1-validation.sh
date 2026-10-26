#!/usr/bin/env bash
# Phase 1 validation helpers (ADR 0002 É8). Logic steps are manual: see
# docs/phase1-logic-checklist.md.
#
#   scripts/phase1-validation.sh prepare   build the tools, write the test
#                                          signal and the offline references
#   scripts/phase1-validation.sh check     compare Logic's bounces with the
#                                          references and with each other
#   scripts/phase1-validation.sh bench     first CPU measurement
#
# Everything goes to validation-logs/phase1/.
set -uo pipefail

cd "$(dirname "$0")/.."
DIR="validation-logs/phase1"
BOUNCES="$DIR/bounces"
BIN="target/release"
REFERENCE="docs/validation/phase1-reference.json"
# Bar 3 at 120 BPM in 4/4 and 48 kHz: 2 bars x 2 s x 48000.
AUTOMATION_FRAME=192000

build() {
    cargo build --release -p mastering-renderer --bins >"$DIR/build.log" 2>&1 || {
        echo "build FAILED (see $DIR/build.log)"
        exit 1
    }
}

prepare() {
    mkdir -p "$BOUNCES"
    build
    "$BIN/sonder-signal" "$DIR/noise.wav" noise --seconds 12 --rate 48000 --peak -12 || exit 1
    "$BIN/sonder-render" "$DIR/noise.wav" "$DIR/ref-static.wav" --state "$REFERENCE" || exit 1
    "$BIN/sonder-render" "$DIR/noise.wav" "$DIR/ref-automation.wav" --state "$REFERENCE" \
        --set "$AUTOMATION_FRAME:eq.band2.enabled=0" || exit 1
    echo "Test signal: $DIR/noise.wav"
    echo "Put Logic's bounces in: $BOUNCES/"
}

# compare NAME A B THRESHOLD [info]: one comparison, logged. Missing
# files are reported. With "info", a FAIL does not fail the check.
compare() {
    local name="$1" a="$2" b="$3" threshold="$4" info="${5:-}"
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
    elif [ -n "$info" ]; then
        echo "   MEASURED (differences expected around the change)"
    else
        echo "   FAIL"
        status=1
    fi
    sed 's/^/   /' "$DIR/$name.log"
}

check() {
    build
    status=0
    compare null-test "$DIR/ref-static.wav" "$BOUNCES/logic-offline.wav" -90
    compare offline-vs-realtime "$BOUNCES/logic-offline.wav" "$BOUNCES/logic-realtime.wav" -120
    compare save-restore "$BOUNCES/logic-offline.wav" "$BOUNCES/logic-reopened.wav" -120
    # A measurement, not a pass/fail: the log shows where Logic's change
    # landed against frame $AUTOMATION_FRAME (ADR 0002 §3.5).
    compare automation "$DIR/ref-automation.wav" "$BOUNCES/logic-automation.wav" -90 info
    echo "Change expected at frame $AUTOMATION_FRAME; see 'above ... from' in the automation log."
    return $status
}

bench() {
    build
    {
        sw_vers 2>/dev/null; uname -m
        "$BIN/sonder-bench" --seconds 30 --rate 48000 --block 512
        "$BIN/sonder-bench" --seconds 30 --rate 96000 --block 64
    } 2>&1 | tee "$DIR/bench.log"
}

mkdir -p "$DIR"
case "${1:-}" in
    prepare) prepare ;;
    check) check ;;
    bench) bench ;;
    *) echo "usage: $0 prepare|check|bench"; exit 2 ;;
esac
