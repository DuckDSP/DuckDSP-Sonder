# Phase 5 report: Logic bridge, AI panel, reference in the editor

Date: 29/10/2026. PRs #59–#68 (steps É0–É9, ADR 0007) and the É10
corrections PR, validated on Vincent's Mac (Apple Silicon, Logic Pro).

## Delivered
- Bridge: one Unix socket per instance, one JSON line per message
  (`mastering_protocol::bridge`); agent writes refused unless the user
  ticks "Agent control" in the editor (saved with the project).
- Live MCP tools (`live_*`): list and connect instances, read parameters
  and meters, analyse what the host played, apply changes with a
  rationale, history, reference (`live_get_reference`,
  `live_set_reference`).
- AI panel: each proposal is applied so the user hears it, listed change
  by change (one checkbox each), Before/After, Keep or Revert; history.
- Reference panel: load a track (WAV, AIFF, FLAC, MP3, M4A), spectra at
  equal loudness, MIX − REFERENCE per band, figures side by side,
  level-matched listening in place of the mix (20 ms crossfade),
  timeline with click to move and drag to loop a passage, sharing with
  the agent.
- DSP math through the pure-Rust `libm` (É9): renders are the same bit for
  bit on Linux and macOS.

## Mac validation (É10)
- `cargo test --workspace --all-features --release`: all pass (1 ignored,
  the frame bench). `auval -strict -v aufx Sndr DKDS`: AU VALIDATION
  SUCCEEDED.
- Corpus `--check --strict` after `--bless` on macOS: the 204 macOS hashes
  equal the Linux ones (0 different). Recorded in this PR.
- Logic, project with 20 instances: the AI panel opens; agent control and
  the connection show; a proposal appears with the history (reverted,
  kept, trying); Revert and Keep apply.
- Hand-drawn Logic automation of one parameter per phase 4 module (dyn EQ
  band 1 range, multiband band 1 threshold, exciter drive, imager band 3
  width): the plugin follows the curves during playback.
- Reference: Load opens the system panel, MP3 and WAV load, Mix/Ref heard
  level-matched, the timeline moves and loops (Vincent: "la fonction loop
  est top").

## Fixed during É10
- Load did nothing: the plugin runs in the AU hosting service, where an
  `osascript` dialog exits at once, Finder answers -600 and a modal
  `NSOpenPanel` gets no clicks. The panel now opens on the main queue
  after the editor's frame, with a completion handler (as Vincent's Knock
  plugin does).
- A proposal that changes nothing (-4 → -4) is no longer journaled.
- A failed load is shown while the previous reference stays loaded.

## Known limits and follow-ups
- Editor display sometimes lags a value changed by the agent or the host
  (seen twice: -3 shown for -4, 2:1 for 1:1); it catches up later. Cause
  not found: the editor reads the plugin's own parameter values.
- Cmd+Z does not reach Logic (since phase 2); the editor's Undo works.
- Logic's control surface (MCU) exposes Sonder's parameters only up to the
  compressor; an automation written through it hit the wrong parameter.
  Drawn automation works.
- The MCP server on the Mac must be restarted to expose the phase 5 tools
  (the old server sent no rationale: "No reasons given").
- Name instances with the AU ContextName (track name).
