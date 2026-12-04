# Sonder — DuckDSP

**Sonder** is a modular mastering plugin written in Rust, published under the
**DuckDSP** name. It aims at a complete mastering chain that you can drive by
hand in your DAW or through an AI assistant over a local MCP server. All
processing is deterministic and stays on your machine.

> **Status:** version 1.0.0, a personal project shared as is. Formats:
> **AU v2** (Logic Pro, macOS Apple Silicon) first, **VST3** on macOS and
> Windows. No signed binaries are published: build it yourself (see below).

## Features

- **Mastering chain**: EQ, dynamic EQ, compressor, multiband compressor,
  exciter, per-band stereo imager, oversampled true-peak limiter, loudness
  metering (LUFS, true peak, spectrum). The order of the modules can be
  changed.
- **Interface** focused on graphs: factory and user presets, global bypass,
  and a **Match** button that brings the output down to the input loudness,
  for a fair comparison.
- **Reference track**: load a song (WAV, AIFF, FLAC, MP3, M4A), compare
  spectra at equal loudness, switch between master and reference at the same
  level, loop a passage.
- **AI panel**: the agent proposes settings with a rationale for each; every
  change can be auditioned, toggled, then kept or reverted.
- **MCP server `sonder-mcp`**: offline analysis and mastering of WAV files,
  and control of the instances open in your DAW (off until you tick
  **Agent control** in the plugin; live mode is macOS/Linux only).
- **Automation** with sample accuracy; the state is saved with the project.

## Building and installing

Requirements: Rust (the version is pinned in `rust-toolchain.toml`), and
macOS on Apple Silicon for the AU. The plugin framework is
[Truce](https://crates.io/crates/truce) 6.3.0, with a patch vendored in
`vendor/truce-au` (see ADR 0003).

```sh
cargo test --workspace --all-features   # tests (Linux or macOS)
cargo truce install --au2 --user        # build and install the AU in ~/Library/Audio/Plug-Ins/Components
auval -strict -v aufx Sndr DKDS         # Apple's validation
```

MCP server: see [`docs/mcp-install.md`](docs/mcp-install.md) and the user
guide [`docs/guide-agent.md`](docs/guide-agent.md).

## Repository layout

| Folder | Role |
|---|---|
| `crates/mastering-protocol` | Parameters, state, presets, plugin ↔ agent protocol (no dependencies) |
| `crates/mastering-dsp` | Real-time DSP modules (no allocation, no framework) |
| `crates/mastering-analysis` | Measurements: loudness, true peak, spectrum |
| `crates/mastering-engine` | The mastering chain |
| `crates/mastering-plugin` | Truce integration (AU / VST3) |
| `crates/mastering-ui` | Editor (egui) |
| `crates/mastering-renderer` | Command-line tools: render, measure, bench |
| `crates/mastering-agent` | MCP server `sonder-mcp` |
| `crates/mastering-tests` | Non-regression corpus (bit-exact hashes, Linux/macOS) |
| `vendor/truce-au` | Patched Truce AU wrapper |
| `docs/` | Architecture, decisions (ADR), validation report for each phase |

More: [`docs/architecture.md`](docs/architecture.md),
[`docs/decisions/`](docs/decisions/), [`docs/validation/`](docs/validation/)
(each phase's report, with its known limits).

## License

Sonder is free software, licensed under the
[GNU General Public License v3.0 or later](LICENSE). You may use, study,
modify and share it; if you distribute a modified version, you must release
its source code under the same license.

The vendored Truce code in `vendor/` keeps its own license (see the
`LICENSE` files in each folder).

## Credits

- [Inter](https://github.com/rsms/inter) 4.1, the interface's label font,
  © The Inter Project Authors, SIL Open Font License 1.1
  (`crates/mastering-ui/assets/Inter-OFL.txt`).
- JetBrains Mono, the value font, provided by `truce-font`
  (SIL Open Font License 1.1).
