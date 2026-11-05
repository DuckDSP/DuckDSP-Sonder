# Phase 6 report: stabilisation, VST3 macOS and Windows, version 1.0.0

Date: 05/11/2026. PRs #97 (VST3 macOS), #98 (VST3 Windows), #99
(robustness) and this PR (report, version 1.0.0).

## Delivered
- **VST3 macOS**: the `vst3` format (already a default feature of
  `mastering-plugin`) is built in CI on an Apple Silicon runner and passes
  pluginval at strictness 10 (44.1/48/96 kHz, blocks 64–1024, state,
  automation, parameter fuzzing and thread safety; GUI tests skipped).
  `scripts/validate-macos.sh` also installs the VST3 and runs pluginval
  when it is in /Applications.
- **VST3 Windows**: CI job on windows-latest: workspace tests (corpus not
  strict: only Linux and macOS hashes are stored), VST3 build (x86_64 and
  arm64), pluginval strictness 10, unsigned Inno Setup installer published
  as the `sonder-windows-installer` artifact.
  - Live mode (`live_*` MCP tools, Unix sockets) is Unix only; on Windows
    the MCP server offers the file mode only.
  - `.gitattributes`: LF everywhere (generated presets are compared byte
    for byte).
  - `cargo truce package --user` is avoided: cargo-truce 6.3.0 then expects
    a `-user` installer that ISCC never writes. The installer asks the
    scope at install time.
- **Robustness**: `mastering-engine/tests/stress.rs`: random settings
  (bounds included) and mid-run automation, blocks of 1 to 2048 samples,
  44.1 to 192 kHz: output always finite; limiter on, sample peak under the
  ceiling once settled. No engine defect found.
- **Version**: workspace version 1.0.0.

## Follow-ups found already done
The phase 5 list was stale: the truce-au comment (phase 2, PR #15), the
`check --skip-ms` option (phase 3) and the AVX2 path without FMA of the
true-peak detector (phase 3) were all in place.

## CPU floor on x86_64
truce builds x86_64 with `-C target-cpu=x86-64-v3` (AVX2 + FMA): Sonder
needs an Intel Haswell (2013) / AMD Excavator (2015) or newer CPU. Kept:
current DAWs already require it.

## Known limits (1.0)
- Not yet tested by hand in a Windows host (one check planned by Vincent
  with the CI installer); installers and bundles are not signed or
  notarized.
- AU codes (`DKDS` / `Sndr`) still provisional until distribution.
- Logic: editor display sometimes late; MCU exposes parameters only up to
  the compressor; window edges inert (ADR 0003); automation up to 31
  samples early (ADR 0002 §3.5); initial state inherited at the start of
  an automated bounce.
- Abandoned by Vincent (04/11): Cmd+Z towards the host, 8× oversampling
  for the exciter.
