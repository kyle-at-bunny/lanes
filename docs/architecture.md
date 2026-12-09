# Architecture

Lanes is a desktop app that supervises ordinary `claude` CLI sessions. It never talks to the Claude API itself: Claude Code does all model work, and Lanes decides **which session runs where, with what context**.

## Design goals

- **Fresh context per stage.** Planning, implementation, review and QA each get their own session, so no stage inherits another's exploration.
- **Explicit hand-offs.** Stages communicate only through declared artifacts, a file or a short piece of text. Because a language model reads them, they need no schema.
- **Resumable stages.** A ticket returning to a stage resumes that stage's earlier session instead of starting over.
- **Real interactive sessions.** The user talks to each session directly; nothing is driven headlessly.
- **Plain, inspectable state.** TOML, markdown and JSON files that can be read, versioned and repaired by hand.

## Crates

```
crates/
  lanes-core   config, tickets, artifacts, prompts, session launch/resume, state, work item links, cleanup, CLI   (no UI)
                 agent/      the coding agent CLI behind AgentCli (claude.rs, opencode.rs)
                 platform/   OS-specific processes, opening files, terminals and path rules (Windows, Unix)
                 pr_status/  pull request status behind PrProvider (github.rs, none.rs)
  lanes-app    GPUI desktop app: board, terminal, tray, theme; builds the `lanes` binary
```

`lanes-core` holds all behaviour that can be unit-tested without a window. `lanes-app` renders it and owns processes.

Three interfaces keep Lanes independent of what it runs on and talks to: `AgentCli` for the session CLI (see [agents.md](agents.md)), `Platform` for the operating system, and `PrProvider` for pull request status.

## Session model

Each `(ticket, column)` pair maps to at most one agent session, stored in the ticket's `ticket.toml` with the agent that created it (and the agent's own id, when it differs from Lanes' UUID):

```toml
[sessions.dev]
id = "8f0c…"
cwd = 'C:\projects\my-app'
input_hashes = { plan = "3a9c…" }
agent = "claude"
```

The flags below are Claude Code's, from `agent/claude.rs`. Other agents get the same request in their own form; OpenCode, for example, has no system-prompt flag, so the stage prompt and brief become its first message: typed into its input box unsent in wait columns, sent at launch otherwise.

- **First entry** to a column:
  1. Lanes generates a UUID and builds the *ticket brief*: title, work item link, description and the *Inputs from earlier stages*.
  2. It renders the column's prompt plus a generated *Stage outputs* section into `sessions/<column>.system.md`. With `start = "wait"` (the default), the brief goes in there too.
  3. It launches:

     ```
     claude --session-id <uuid> --append-system-prompt-file <system.md> --settings <per-session.json> [--model …]
     ```

     With `start = "wait"` there is no positional prompt: Claude opens on an empty input box with the ticket already in context, and you send the first message. With `start = "prompt"`, the brief is passed as the first message instead, and Claude starts working immediately. Either way the brief is fixed when the session is created.
- **Re-entry:** Lanes runs `claude --resume <uuid> --settings … [flags]`. It compares the current hashes of the column's inputs with `input_hashes` from the last entry, and prepares a re-entry note only if something changed. In wait mode with the embedded terminal, the note is typed into Claude's input box with no Enter once its UI has settled, so you can edit it before sending. Otherwise it is passed as the prompt.
- **Nothing to resume:** Claude Code only saves a conversation once a message is sent, and deletes old ones after `cleanupPeriodDays`. When the `transcript_path` last reported by a hook doesn't exist, Lanes starts the stage's session again as new, under the same id, instead of running `--resume` into "No conversation found".
- **Rows:** a ticket stores only its column id, so rows exist only in config. Anything about column order (`next_column`, `column_beside`, `is_forward`, `is_done_column`, `first_column`) works within the column's row (`BoardConfig::board_rows`, `row_of`). `column_index` is only a stable sort order across the whole board.
- **Session groups:** `ticket.sessions` is keyed by `BoardConfig::session_key`, which is the column's `session_group` or its id, so grouped columns find one record (`BoardConfig::session_of`). The record notes the column it was last entered in. Entering another column of the group resumes it with `PromptBuilder::stage_change`, which carries that column's prompt and outputs, since the system prompt is fixed at creation. A running process keeps the `LANES_COLUMN` it was launched with, so the CLI and hooks credit writes to the record's last column instead.
- **Flags on every launch:** model, effort, permission mode, extra arguments and settings aren't persisted by Claude Code across `--resume`, so Lanes passes them every time. The appended system prompt *is* kept with the session, which is why a prompt edit affects only new sessions.
- **One process per session:** if a session's process is already running, opening it again focuses the existing terminal.

## Live state

Lanes doesn't scrape the terminal. For Claude Code, each session gets a `--settings` file containing:
- **Hooks** for `SessionStart`, `UserPromptSubmit`, `PostToolUse`, `Notification`, `Stop`, `StopFailure` and `SessionEnd`. Each runs `lanes hook`, which maps the event to *ready / working / needs input / your turn / exited* and writes `state/<uuid>.hook.json`.
- **A status line** that runs `lanes statusline`. It records the context-window percentage and the plan's 5-hour and 7-day limits to `state/<uuid>.status.json`, then prints a status line (or chains to the user's own).

The app polls these small files once a second to update badges, context meters, the usage bar, the tray badge and notifications. Because state comes from the agent itself, it works the same in embedded and external-terminal modes. Agents without hooks (OpenCode today) have no live state: their cards show "running".

## Automated columns

`lanes-core/src/automation.rs` decides; the app's `board_view/automation.rs` acts:
- **Auto start:** each ticket reload compares columns with the previous one, so a move by the app, the assistant or the CLI into an `auto_start` column, or a ticket that wasn't there before, launches its session unfocused. The app's first scan has nothing to compare with, so opening it starts nothing. A new ticket is written once with all its settings (`TicketStore::create_with`), so a session never starts from a half-written ticket.
- **Auto handoff:** the refresh loop notices a session in an `auto_handoff` column going to *your turn* (the `Stop` hook). `automation::decide` then reads the visit's outputs since `last_entered_at`: artifact writes from the timeline and status timestamps. It returns a move (by `route`, else `next`), a nudge (the `handoff` message, recorded as a `handoff_requested` timeline event so it is sent once per visit) or a stop (an `auto_stopped` event and a notification).
- **Loops:** moves made by auto handoff carry `auto = true` in the ticket's history; backward ones since the last manual move count towards `max_loops`.

Only status transitions seen while the app runs count, so a stale "your turn" from before a restart never moves a ticket.

## Spend

`lanes-core/src/spend` measures and reduces token spend:
- **Usage** comes from Claude Code's transcripts (`~/.claude/projects/*/<session>.jsonl` plus `<session>/subagents/`). Each API message is counted once, and cache writes, reads and output are weighted by API price ratios.
- **Ledger:** a ticket's stages add up every session they've had. **Start fresh from summary** retires a session into `retired_sessions` on the ticket rather than dropping it, so its spend still counts.
- **Lean sessions** get `--autocompact`. `lanes hook` prints the ticket brief on `SessionStart` with `source: "compact"`, which Claude Code adds to the compacted conversation.
- **A/B:** with `[spend] mode = "ab"`, a ticket's arm is chosen when its first session starts and stored on the ticket.

## Embedded terminal

- **Process:** each session runs in a pseudo-terminal via `portable-pty` (ConPTY on Windows).
- **Emulation:** output feeds an `alacritty_terminal` grid. A custom GPUI element paints the grid as background quads and shaped text runs, roughly every frame when something changed.
- **Input:** keystrokes are encoded to xterm sequences, honouring application-cursor mode and bracketed paste. Files dropped from Explorer are pasted as their paths; text dropped from a browser (such as an image's URL) is pasted as it is. Lanes replaces GPUI's OLE drop target on Windows (`platform/drop_target.rs`), because GPUI's only accepts files, and sends each drop to the terminal painted under the cursor.
- **Resizing:** follows the element's size.
- **When `claude` exits:** the pseudo-console is closed so its reader thread finishes.

## Hot reload and the board assistant

The app watches `board.toml`'s modification time. When it changes, the file is parsed and validated. A valid file replaces the active config; an invalid one is reported and ignored.

The board assistant is a regular Claude session with:
- a prompt in two parts:
  - the user's editable `prompts/assistant.md` (role and house rules);
  - a built-in reference: the CLI, the config format, recipes (statuses, several workflows, automated workflows), importing work items with tracker tools, and what the user does in the app. It is compiled into Lanes, so a new conversation always gets the installed version's reference; a resumed one keeps the prompt it started with. `assistant.toml` records a hash of that prompt, and the panel offers **Reset** when a new conversation would get a different one;
- the board folder as its working directory;
- `--allowedTools "Bash(<lanes> --home <board>:*)"`, so it can run the CLI without prompting. Its file edits still go through Claude Code's normal approval.

Like a ticket's session, when the assistant's conversation was never saved or has been deleted, the next launch starts it again as new under the same id, with the current prompt, instead of failing to resume.

## Session housekeeping

Lanes never deletes Claude Code's data, which lives in `~/.claude`, expires under Claude Code's own `cleanupPeriodDays` retention, and may be shared with sessions you ran outside Lanes. Housekeeping only changes Lanes' side:

- **The inventory** (`lanes-core/src/sessions.rs`) gathers every session Lanes created. It combines ticket session records (on the board and archived), the assistant's `assistant.toml`, and the per-session settings files in `state/`, which Lanes writes for every launch. A session found only through a settings file is *unlinked*.
- **Forgetting** a session removes its `state/` files and its link from the ticket or `assistant.toml`. The next start in that stage creates a new session.
- **Deleting a ticket** stops its sessions, then removes the ticket folder and its sessions' state files.
- **Worktrees** (`lanes-core/src/worktrees.rs`): the `PostToolUse` hook passes each Bash/PowerShell command to `worktrees::record_from_command`. The command is parsed for `git [-C <dir>] worktree add <path> [-b <branch>]`, following `cd` between commands. A worktree is appended to the ticket's `worktrees.jsonl` (and the timeline) only when `git worktree list --porcelain` in that repository shows it, matched by folder, or by branch when the folder was a variable. **Finish & clean up** runs `git -C <main worktree> worktree remove <path>` for each recorded worktree that still exists. It never passes `--force` and never deletes a branch.

## Window lifecycle

The app owns the session processes:
- **Closing the window** hides it to the notification area. The process, and every session, keeps running.
- **Quitting** terminates every session; each one remains resumable by ID. It asks first only when a session is mid-turn: its hooks report "working" *and* its terminal produced output in the last 10 seconds (Claude's spinner redraws continuously while it works). The output check filters out a stale "working" left by an interrupted turn.
