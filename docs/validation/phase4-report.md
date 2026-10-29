# Phase 4 report: advanced modules

Date: 29/10/2026. PRs #46–#57 (steps É0–É11, ADR 0006), validation É12 on
Vincent's Mac (Apple Silicon, Logic Pro).

## Delivered
- Reorderable chain: six slots `chain.slot1..6` (EQ, dynamic EQ,
  compressor, multiband, exciter, imager), then limiter and output gain;
  migration of schema 3 projects from `chain.order`.
- EQ: per-band Stereo / Mid / Side.
- Dynamic EQ (4 bands), multiband compressor (LR4, 3 or 4 bands), imager
  (4 bands, mono bass, correlation and mono-loss meters), exciter (Tape,
  Tube, Warm Clip, Hard Clip; zero-latency IIR oversampling 1×/2×/4×).
- Editor: chain of 7 cards with drag to reorder (one host gesture), panels
  for the four new modules.
- Reference analysis (`compare_reference`, MCP `analyze_reference`,
  `sonder-measure --reference`), new observations, updated `sonder-guide`.
- Factory presets: 8 (De-ess & Tame, Wide & Solid, Multiband Sheen added).

## Mac validation (É12, commit 76e5f8b)
- `cargo test --workspace --all-features`: 410 passed, 0 failed, 1 ignored
  (the frame bench). Clippy `-D warnings --all-features`: clean.
- Corpus `--check --strict`: the 169 earlier cases pass unchanged on macOS;
  the 35 new cases blessed for macos-aarch64 (this PR), then 204/204.
  34 of them hash the same as on Linux.
- AU installed with `cargo truce install --au2 --user`; `auval -strict -v
  aufx Sndr DKDS`: AU VALIDATION SUCCEEDED (plus 2 quiet repeats).
- Logic, phase 3 project reopened with the phase 4 AU, bars 1–92 bounced:
  bit-exact with the phase 3 bounce (8 026 200 frames, lag 0).
- Agent preset "P4 All Modules" (all six modules on, exciter before the
  compressor, limiter at −1 dBTP): agent float export = `sonder-render`
  bit-exact; Logic bounce = agent export, bit-exact over the bounced range
  (threshold −120 dBFS; phase 3 had a −135 dBFS residual).
- CPU (corrected 29/10 by Vincent): the first reading had a single
  instance on the master, not one per track. With one instance per track
  plus the master, the preset playing, Logic's performance meter shows
  the busiest thread at about 17 % and the others at about 5 % (read from
  the meter, not a measured figure).
- Editor frame cost on the Mac (release): 62–102 µs per page (multiband
  the highest, 0.6 % of a core at 60 fps).

## Known limits
- The chain order is not automatable (ADR 0006 §1, by design); changing
  it dips the level for 10 ms.
- Exciter aliasing at high drive (24 dB, 4×): −71 dB Tape, −54 dB Hard
  Clip; accepted for v1 (journal, É6).
- Phase 3 limits still hold: Cmd+Z / Cmd+Shift+Z do not reach Logic
  (Vincent chose not to patch baseview in É12); state inherited at the
  start of an automated bounce.
- Driving Logic's bounce dialog by tool failed on this Mac; the bounces
  were made by hand.
- `cargo truce install` without `--au2` does not update the AU: use the
  command of `scripts/validate-macos.sh`.

## Follow-ups
- `loud-master/imager-automation` is the only new corpus case whose hash
  differs between Linux and macOS: find which computation is
  platform-dependent (the other imager cases match).
- Automation of one parameter per new module in Logic not exercised (the
  corpus covers sample-accurate automation of each module).
- 8× oversampling or softened clippers for the exciter; Cmd+Z via
  baseview; AVX2 without FMA; 8× detection near the ceiling.
- Restart the `sonder` MCP server in Claude Code to expose the phase 4
  catalogue.
