# Contributing to Lanes

Thanks for your interest! Bug reports, ideas and pull requests are all welcome.

## Building

You need stable Rust (MSVC toolchain on Windows) and the Visual Studio C++ build tools with a Windows SDK.

```powershell
cargo build -p lanes-app          # debug build: target\debug\lanes.exe
cargo test --workspace            # unit tests for both crates
```

Run against a throwaway board so you don't touch your real one:

```powershell
.\target\debug\lanes.exe --home C:\temp\lanes-dev
```

## Project layout

| Path | What it is |
| --- | --- |
| `crates/lanes-core` | Everything that isn't UI: board config, tickets, artifacts, prompt building, session launch/resume, hook and status-line state, Jira, cleanup, and the `lanes` CLI. Fully unit-tested, with no GPUI dependency. |
| `crates/lanes-core/assets` | The starter `board.toml` and default prompts written on first run. |
| `crates/lanes-app` | The GPUI desktop app: board view, embedded ConPTY terminal, tray, theme. Builds the `lanes` binary, which also serves the CLI. |
| `docs/` | User and architecture docs, plus README screenshots. |

## Guidelines

- **Keep logic in `lanes-core`** with tests; keep `lanes-app` to rendering and wiring.
- **Structure code readably.** Entry points read as a short sequence of well-named calls, and each function can be understood on its own.
- **Comments** are one line, and only when the *why* isn't obvious from the code.
- **Before opening a PR,** run `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`. CI runs all three.
- **For UI changes,** include a screenshot in the PR description.

## Help wanted

Two areas where help would make the biggest difference, because the author can't test them day to day:

### macOS and Linux

Lanes is developed and used on Windows. macOS and Linux build in CI, but nobody has run them in earnest. Everything OS-specific sits behind two platform modules, each with a Windows implementation and a best-effort `unix.rs`:

- `crates/lanes-core/src/platform`: processes, opening files and folders, external terminals, path rules.
- `crates/lanes-app/src/platform`: console handling, hiding the window to the tray, the terminal font, clipboard keys, and drops. On Windows, files and text (such as an image's URL from a browser) can be dropped on a terminal; elsewhere only GPUI's file drops work.

Useful contributions, smallest first:
- **Try it and report back:** run a ticket through a couple of stages, use the embedded terminal, the tray and the board assistant, and open an issue saying what worked and what didn't, with your OS and desktop environment.
- **Fix what's broken** behind the platform modules, without adding `cfg` checks elsewhere (see [AGENTS.md](AGENTS.md#platform-notes)).
- **Fill the gaps:** a tray on Linux (closing the window quits there today), text drops outside Windows, and external terminals for your platform.

### Other agent CLIs

Every session is a real, interactive agent CLI behind the `AgentCli` trait. Claude Code and OpenCode are supported today. [docs/agents.md](docs/agents.md) explains what an adapter needs and what's optional, and walks through Codex as an unimplemented example. Adapters for Codex CLI, Gemini CLI, Aider or others are welcome. Before opening a PR for one, test it end to end on a real board:
- starting a session, resuming it after the ticket comes back, and typing drafts into its input box;
- whatever live status, usage and transcripts it can provide, and that Lanes falls back sensibly for the rest;
- `lanes config check` warning about settings the agent ignores.

Mark what the agent can't do in its `Capabilities` rather than faking it, and say in the PR which OS and agent version you tested with.

## Reporting bugs

Please include:
- your OS version;
- your Claude Code version (`claude --version`);
- what you expected and what happened;
- the relevant part of your `board.toml` if config is involved.

Never paste API tokens.

## Releasing

Bump `version` in the root `Cargo.toml`, commit, then push a matching tag (e.g. `git tag v0.2.0 && git push origin v0.2.0`). The release workflow runs the tests, builds `lanes.exe` and attaches it to a new GitHub release with generated notes. It fails if the tag doesn't match the version.
