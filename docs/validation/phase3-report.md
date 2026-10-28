# Phase 3 report: AI control via local MCP server

Date: 28/10/2026. PRs #36–#45 (steps É0–É9, ADR 0005).

## Delivered
- `sonder-mcp` stdio server (rmcp), 23 tools and the `sonder-guide` prompt;
  works with any MCP client (tested with Claude Code on the Mac).
- Sessions with JSONL history, snapshots, renders, loudness-matched compare;
  sessions and presets folders fixed at launch, never chosen by the client.
- Extended analysis and objective observations (fixed thresholds, sourced).
- Proposals: propose / apply / reject / revert (bit-exact revert).
- Export: float32, 16 and 24-bit PCM with reproducible TPDF dither; preset
  export readable by the plugin.
- Applied values snapped to what an AU host holds (`host_value`).

## Mac validation (É9)
- Build, auval: OK.
- Agent float export vs `sonder-render` of the source with the preset:
  bit-exact.
- Logic bounce (preset loaded) vs agent export: residual peak −135 dBFS,
  RMS −160 dBFS, no offset. Caused by the host's f32 parameter path;
  inaudible, accepted by Vincent. `check` now uses −120 dBFS for this pair.
- Agent export: −14.55 LUFS, LRA 9.4 LU, true peak −1.00 dBTP.

## Open follow-ups
- Clippy failure seen once by validate-macos.sh on the Mac (log not yet
  reviewed; Linux clippy --all-features is clean).
- Optional É10: Cmd+Z via baseview.
