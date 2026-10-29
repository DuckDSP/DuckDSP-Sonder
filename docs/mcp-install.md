# Sonder MCP server: installation

`sonder-mcp` is a standard MCP server over stdio. Any client that can start
an MCP server process works; nothing is specific to one client. It works
offline, on WAV files, and never modifies the source.

## Build

```sh
source "$HOME/.cargo/env"
cd ~/AI/mastering/sonder
cargo build --release -p mastering-agent --features mcp --bin sonder-mcp
# → target/release/sonder-mcp
```

Sessions go to `--sessions-dir DIR`, else `$SONDER_SESSIONS_DIR`, else
`~/Library/Application Support/DuckDSP/Sonder/Sessions` on macOS. Presets
exported by the agent go to `--presets-dir DIR`, else `$SONDER_PRESETS_DIR`,
else the plugin's preset folder (`…/DuckDSP/Sonder/Presets`), where Sonder's
preset browser lists them. Masters are written in the session's `exports/`.

## Claude Code

```sh
claude mcp add sonder -- ~/AI/mastering/sonder/target/release/sonder-mcp
```

(add `--scope user` to have it in every project). Check with `claude mcp list`
or `/mcp` inside Claude Code.

## Codex

In `~/.codex/config.toml`:

```toml
[mcp_servers.sonder]
command = "/Users/<you>/AI/mastering/sonder/target/release/sonder-mcp"
args = []
```

## Any other client

Command: the path of `sonder-mcp`; transport: stdio; optional argument
`--sessions-dir DIR`. The MCP inspector also works:
`npx @modelcontextprotocol/inspector target/release/sonder-mcp`.

## A first session

Ask the agent, for instance: "Open ~/Music/song.wav with Sonder, analyze it
and propose a gentle master." The server's instructions make it separate
measurements, hypotheses and matters of taste, compare at equal loudness,
and snapshot before risky steps. Everything it did is in `report.md` in the
session folder.

## Driving the plugin open in Logic (mode B, phase 5)

Each Sonder open in a host announces itself in
`~/Library/Application Support/DuckDSP/Sonder/bridge/`. The `live_*` tools
reach it: `live_list_instances`, `live_connect`, `live_get_parameters`,
`live_get_meters`, `live_analyze` (the last seconds played, output or
input), `live_apply_changes`, `live_get_history`, `live_pull_to_session`,
`live_push_session`.
Reading needs nothing; changing settings needs **Agent control** turned on
in that plugin window (button **AI** in the header; off by default, saved
with the project). Each `live_apply_changes` is a proposal: applied at once
so you hear it, shown in the AI panel with the agent's rationale and every
change before → after. Untick the changes you do not want, compare
**Before / After**, then **Keep** or **Revert**; the agent reads your
decision with `live_get_history`. Optional argument: `--bridge-dir DIR` (or
`$SONDER_BRIDGE_DIR`).

Usage guide (in French: what the agent analyses, when to play, proposals):
[guide-agent.md](guide-agent.md).
