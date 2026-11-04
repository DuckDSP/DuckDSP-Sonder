#!/usr/bin/env bash
# Phase 0 validation on the target Mac (Apple Silicon).
# Builds the AUv2, installs it for the current user, runs auval and the
# test suite. Every step's output goes to validation-logs/<timestamp>/.
# Logic Pro checks are manual: see docs/phase0-logic-checklist.md.
set -uo pipefail

cd "$(dirname "$0")/.."
LOG="validation-logs/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$LOG"
status=0

step() {
    local name="$1"; shift
    echo "== $name"
    if "$@" >"$LOG/$name.log" 2>&1; then
        echo "   OK"
    else
        echo "   FAILED (see $LOG/$name.log)"
        status=1
    fi
}

{
    sw_vers; uname -m; xcodebuild -version; rustc --version; cargo --version
} >"$LOG/environment.log" 2>&1
cat "$LOG/environment.log"

step install-cargo-truce cargo install cargo-truce --version =6.3.0 --locked
# --all-features: includes rt-paranoid, au and the protocol serde tests.
step unit-tests cargo test --workspace --all-features
step corpus cargo run --release -q -p mastering-tests --bin sonder-corpus -- --strict
step clippy cargo clippy --workspace --all-features --all-targets -- -D warnings
step build-au2 cargo truce install --au2 --user
COMPONENT="$(ls -d "$HOME/Library/Audio/Plug-Ins/Components/"Sonder.component 2>/dev/null | head -1)"
echo "Component: ${COMPONENT:-not found}"
step arch-check bash -c "file \"$COMPONENT\"/Contents/MacOS/* && lipo -archs \"$COMPONENT\"/Contents/MacOS/*"
step codesign-check codesign -dv --verbose=2 "$COMPONENT"
# Restart the AU registry so it picks up the new build. No `auval -a`:
# listing every installed plugin is slow, and `auval -v` below already
# fails ("didn't find the component") when Sonder is not registered.
killall -9 AudioComponentRegistrar >/dev/null 2>&1 || true
step auval auval -strict -v aufx Sndr DKDS
step auval-repeat bash -c 'for i in 1 2; do auval -q -v aufx Sndr DKDS || exit 1; done'

# VST3: same build installed in ~/Library/Audio/Plug-Ins/VST3, then
# pluginval (Tracktion's open-source validator) when it is installed.
step build-vst3 cargo truce install --vst3 --user
PLUGINVAL="/Applications/pluginval.app/Contents/MacOS/pluginval"
if [ -x "$PLUGINVAL" ]; then
    step pluginval "$PLUGINVAL" --strictness-level 10 --skip-gui-tests \
        --validate "$HOME/Library/Audio/Plug-Ins/VST3/Sonder.vst3"
else
    echo "== pluginval not installed, VST3 validation skipped"
fi

grep -E "AU VALIDATION SUCCEEDED|FAILED" "$LOG/auval.log" || true
echo "Logs: $LOG"
exit $status
