#!/bin/bash
# usage: scripts/callgrind-editor.sh <checkout>
# Instructions per editor frame on the EQ page, under callgrind: the
# difference between runs of 11 and 1 batches of 100 frames, so setup
# cancels out. Needs valgrind.
S=${TMPDIR:-/tmp}
cd "$1" && BIN=$(CARGO_TARGET_DIR=${CARGO_TARGET_BASE:-target}/cg-$(basename $1) cargo test --release -p mastering-ui --test ui --no-run 2>&1 | grep -o "[^ (]*/release/deps/ui-[0-9a-f]*" | tail -1)
tot() { SONDER_BENCH_PAGE=Eq SONDER_BENCH_BATCHES=$1 valgrind --tool=callgrind --callgrind-out-file=$2 "$BIN" editor_frame_cost --ignored --exact --test-threads=1 >/dev/null 2>&1; callgrind_annotate $2 2>/dev/null | grep "PROGRAM TOTALS" | awk '{gsub(",","",$1); print $1}'; }
a=$(tot 1 $S/cg1.out); b=$(tot 11 $S/cg-$(basename $1).out)
echo "$(basename $1): $(( (b - a) / 1000 )) Ir/frame"
