# Configuration reference

A Lanes board is a folder, `~/.lanes` by default. Use `lanes --home <dir>` or set `LANES_HOME` to use another one.

```
~/.lanes/
  board.toml              # columns, artifacts, actions, settings (this document)
  board.schema.json       # JSON Schema for board.toml, for editor completion (managed by Lanes)
  prompts/                # column prompt templates, plus assistant.md
  tickets/<ID>/           # ticket.toml, artifacts/, artifacts.toml, events.jsonl, sessions/
  tickets/_archive/<ID>/  # finished tickets
  state/                  # live session state written by Claude Code hooks (managed by Lanes)
  assistant.toml          # the board assistant's session id
```

Lanes reloads `board.toml` automatically when it changes. If the new file is invalid, the error is shown and the previous config stays active. Run `lanes config check` to validate the file from a terminal, `lanes config schema --write` for completion in your editor (see [CLI](cli.md)), and `lanes config docs` to print this reference.

- [`[defaults]`](#defaults)
- [`[artifacts.<name>]`](#artifacts)
- [`[[columns]]`](#columns)
  - [Automated columns](#automated-columns)
- [Prompt templates](#prompt-templates)
- [Agents](#agents)
- [Actions and cleanup commands](#actions-and-cleanup-commands)
- [`[spend]`](#spend)
- [Work item links](#work-item-links)

## `[defaults]`

| Key | Default | Meaning |
| --- | --- | --- |
| `agent` | `"claude"` | The coding agent CLI that runs new sessions. Sessions that already exist keep the agent that created them. See [Agents](#agents). |
| `agents` | `[]` | More agents a ticket can be switched to before its first session, e.g. `["opencode"]`. `agent` is always one of the choices. |
| `claude_path` | none | Claude Code executable; `[agents.claude] path` does the same and wins when both are set. See [Agents](#agents) for how the program is found when neither is set. |
| `model` | none | Default `--model` for every session (e.g. `"opus"`, `"sonnet"`). |
| `effort` | none | Default `--effort` for every session. |
| `terminal` | `"embedded"` | `"embedded"` runs sessions inside Lanes; `"external"` opens each one in an external terminal: a Windows Terminal tab, Terminal.app on macOS, or `$TERMINAL` (else `x-terminal-emulator`) on Linux. |
| `start` | `"wait"` | How a new session starts. `"wait"` puts the ticket brief (title, description, work item link, inputs from earlier stages) into the system prompt and opens the agent on an empty input box, so you set the first task. `"prompt"` sends the brief as the first message, so the agent starts working straight away. Columns can override it. |
| `kickoff_inline_limit` | `6000` | With `start = "prompt"`, briefs longer than this many characters are written to a file, and Claude is asked to read it. |
| `theme` | `"system"` | `"system"`, `"light"` or `"dark"`. The top-bar button updates this. |
| `terminal_theme` | `"match"` | `"match"` follows the app theme; `"dark"` keeps terminals dark in light mode. |
| `pr_provider` | `"github"` | Where pull request status comes from: `"github"` (the GitHub CLI, `gh`) or `"none"` (PR links stay plain links). See [Pull request status](#in-the-app). |
| `cleanup_on_done` | `false` | Offer **Finish & clean up** automatically when a card lands in a done column (see the column key `done`). |

## Artifacts

Artifacts are the only thing that passes between stages. Each one is a markdown file, a short piece of text, or an HTML page.

```toml
[artifacts.plan]
type = "file"              # "file", "text" or "html"
inline = true              # markdown files only: paste the content into the next stage's first prompt
path = "plan.md"           # file and html only: name inside the ticket's artifacts folder (default "<name>.md" or "<name>.html")
description = "Implementation plan: goal, approach, files to change, risks, and how to verify."

[artifacts.branch]
type = "text"
description = "One line per repository, exactly in this format: `<absolute repo path> | <branch> | <PR URL or \"no PR\">`. No other text."
statuses = ["MERGED", "OPEN", "COMMENTS", "NO PR"]   # optional: one-word statuses the producing stage picks from
good = ["MERGED"]                                    # optional: shown green
bad = ["COMMENTS"]                                   # optional: shown red
label = "Dev"                                        # optional: the Status row's name (default: the producing column's title)

[artifacts.mockup]
type = "html"
description = "A clickable mockup of the new settings page."
```

The `description` is shown to both sides: the producing stage is told what to write, and the consuming stage is told what it is reading.

- **File artifacts** live at `tickets/<ID>/artifacts/<path>`. The producing session is given the absolute path to write.
- **Text artifacts** are saved with `lanes artifact set --ticket <ID> <name> "<value>"`. Claude is given the exact command.
- **HTML artifacts** live at `tickets/<ID>/artifacts/<path>` like file artifacts. The producing session is asked for a single self-contained page (inline CSS and scripts), and later stages are given its path, never its content (`inline` is ignored). Use them for mockups, reports and anything better viewed than read.
- **Optional inputs:** in `consumes`, a trailing `?` (e.g. `"review_notes?"`) marks the input as optional. Missing optional inputs are simply left out of the prompt.
- **Missing outputs:** moving a ticket forward when any non-optional `produces` artifact is missing asks for confirmation. It never blocks.
- **Statuses:** `statuses` lists the one-word outcomes an artifact can have, e.g. `["PASSED", "FAILED"]` for a QA result or `["OKAY", "NOT OKAY"]` for a peer review. The producing stage is told to pick one with `lanes artifact status --ticket <ID> <name> <STATUS>` (any case; anything not in the list is rejected) and to update it if the outcome changes. Statuses are kept in `tickets/<ID>/status.toml`. `good` and `bad` pick which of the words show green and red; each must be one of `statuses`. On cards and in the ticket panel each artifact with statuses gets a row named after the first column that produces it (or "column · artifact" when that column has several), unless `label` names it, which helps when several columns produce the same artifact, as in shared sessions.

### In the app

The ticket panel shows a one-line summary (e.g. "Inputs 2/3 · Outputs 0/1") and flags missing required inputs and outputs.

**Status on cards.** Each board card has **▸ Status 2/4**, which opens a list of the ticket's artifacts that have `statuses`, in column order, with the word its stage set (e.g. "QA PASSED", "Dev MERGED") or "not set". A row is named after its stage, or "stage · artifact" when a stage has more than one status. Only artifacts that matter to the ticket's current column are listed (see the column key `artifacts`). Words in the artifact's `good` list are green and in its `bad` list red. Words it doesn't classify fall back to Lanes' built-in list: DONE, PASSED, MERGED, OK/OKAY, APPROVED, READY, COMPLETE green; FAILED, NOT OK/NOT OKAY, BLOCKED, REJECTED, CHANGES, BROKEN red; anything else blue. Clicking a row opens the ticket on its **Artifacts** tab with that artifact expanded, outlined and scrolled into view. Every card starts closed, and Lanes remembers which ones you leave open (in `ui.toml`).

The **Artifacts** tab shows the artifacts in full, grouped into **Inputs** (consumed by the current column), **Outputs** (produced by it; missing required ones are highlighted) and a collapsed **Other**.

- **Provenance:** each artifact shows who last wrote it and when, e.g. "written by Dev · 5m ago". `lanes artifact set` records the stage it ran in, and a session's own edits to a file artifact are recorded through its hooks. A file changed outside any session shows "updated … ago".
- **Text artifacts** are shown in full, with **Edit** and **Clear**. **File artifacts** are rendered as markdown, with **Open** (the default program for the file type). **HTML artifacts** show their size, with **Open** (the program your OS opens `.html` files with, normally your default browser) and **Open folder**.
- **Repository rows:** a line in the form `<absolute repo path> | <branch> | <PR URL or "no PR">` is shown as a row with an **Open folder** button, a branch chip and a clickable PR link. The starter `branch` artifact asks for exactly this format. Other lines are shown as text.
- **Links:** URLs open in the browser, and local paths (`C:\…` and `\\server\…` on Windows, `/…` elsewhere, and `~/…`) get **Open folder**, plus **Open** for files. Both use whatever program your OS has set for that file type.
- **Pull request status:** with `pr_provider = "github"` (the default), pull request links (`https://<host>/<owner>/<repo>/pull/<n>`) in any artifact are checked with the [GitHub CLI](https://cli.github.com) (`gh pr view`), so `gh` must be installed and logged in. Set `pr_provider = "none"` to turn this off. Each link gets a chip such as "open · checks failing", "draft" or "merged". While a PR is open it also gets its review decision ("review needed", "approved" or "changes requested") and a count of unresolved review comments, fetched with `gh api graphql`. The ticket panel lists every PR under the artifacts line as a short link (e.g. `app#12`) with the same chips. Cards get a row of chips under the title, like "2 PRs · 1 failing", "changes requested", "3 unresolved", which wrap on narrow cards and turn red for failing checks or requested changes, and **Finish & clean up** warns about PRs that are still open. Open PRs are rechecked every minute, merged and closed ones every 10 minutes. If `gh` fails, the link shows "status unavailable".

## Agents

Each session runs a coding agent CLI in a terminal. `[defaults] agent` picks which one runs new sessions; the board assistant uses it too. Changing it doesn't affect existing sessions: a stage that already has a session always resumes it with the agent that created it.

**Per-ticket agents.** List the other agents tickets may use in `[defaults] agents`:

```toml
[defaults]
agent = "claude"        # the board's default
agents = ["opencode"]   # tickets can also pick these
```

Until a ticket's first session starts, in whatever column, its **Details & options** dialog (in the ticket panel header) shows an **Agent** choice, and `lanes ticket create/edit --agent <name>` does the same. Every stage of that ticket then uses the chosen agent. After the first session the choice is fixed, so one ticket's sessions never mix agents. A card whose agent isn't the board default shows the agent's name. If you later remove an agent from `agents`, tickets that picked it go back to the default for new sessions. `lanes config check` checks every listed agent.

| Agent | `agent` | Live status (working / needs input) | Context and plan usage | Transcript tab |
| --- | --- | --- | --- | --- |
| Claude Code | `"claude"` | yes, from hooks | yes, from the status line | yes |
| OpenCode | `"opencode"` | no: cards show "running" | no | yes, via `opencode session export` |

**OpenCode notes.** OpenCode has no system-prompt flag, so a new OpenCode session gets the stage prompt and the ticket brief as its first message. In `start = "wait"` columns Lanes types that message into OpenCode's input box without sending it, so OpenCode waits for you; read it and press Enter. With `start = "prompt"`, or in an external terminal (which Lanes can't type into), it is sent at launch. Long briefs go in a file the message points to. OpenCode ignores `model`, `effort` and `permission_mode`; pick its model in OpenCode's own config.

**OpenCode can't plan read-only.** A column with `permission_mode = "plan"` keeps Claude Code from editing files. OpenCode ignores it, so an OpenCode session in that column can edit files. `lanes config check` warns about this, and the ticket panel shows the warning before such a session starts.

Set an agent's executable under `[agents.<agent>]`:

```toml
[agents.claude]
path = "C:/tools/claude.exe"

[agents.opencode]
path = "C:/Users/you/AppData/Roaming/npm/node_modules/@opencode/cli/bin/opencode.exe"
```

A path set here is always used. Without one, Lanes looks for the agent's program (`claude`, `opencode`) on `PATH` and in `~/.local/bin`. On Windows only a real `.exe` counts; npm's `.cmd` launchers don't, because cmd.exe cuts the brief off at its first line. When nothing is found, starting a session fails with a message asking for the path, and `lanes config check` warns about it.

OpenCode installed with `npm install -g opencode-ai` has only a launcher on `PATH`, so on Windows set its path to the real exe, under `%AppData%\npm\node_modules\@opencode\cli\bin\`.

`model`, `effort`, `permission_mode` and `extra_args` are passed in the agent's own form. [docs/agents.md](agents.md) explains how to add another agent.

## `[[columns]]`

Columns appear on the board in the order they are listed. A column **with** a `cwd` runs an agent session per ticket; a column **without** one (Backlog, Done) is a plain holding lane.

```toml
[[columns]]
id = "review"
title = "Review"
cwd = "~/projects/my-app"
prompt = "prompts/review.md"
consumes = ["plan", "branch"]
produces = ["review_notes"]
model = "opus"
permission_mode = "plan"
```

| Key | Meaning |
| --- | --- |
| `id` | Unique identifier, used in ticket files and the CLI. Changing it orphans tickets in that column. |
| `title` | Display name (defaults to `id`). |
| `cwd` | Folder the stage's sessions run in. `~` is expanded and templates work, e.g. `"~/worktrees/{{ ticket.id \| lower }}"`. Omit for holding lanes. Tickets can override it; see [Working folders](#working-folders). |
| `prompt` | Prompt template, relative to the board folder. Appended to the agent's system prompt when the session is created (OpenCode: sent as its first message). Lanes always adds a rule after it telling the agent to keep everything about Lanes (ticket ids, stage and artifact names, board paths, `lanes` commands) out of code, commits, PRs, comments and anything else that leaves the machine, suggesting the linked work item key where an id is wanted. |
| `consumes` / `produces` | Artifact names; see [Artifacts](#artifacts). |
| `model`, `effort` | Override the defaults for this stage. |
| `permission_mode` | Permission mode for this stage, e.g. `"plan"` or `"acceptEdits"` (Claude Code only). |
| `extra_args` | Extra agent CLI arguments, e.g. `["--add-dir", "~/projects/shared"]`. |
| `start` | `"wait"` or `"prompt"`; overrides `[defaults] start` for this stage (e.g. `"prompt"` for a QA stage that should just run). |
| `max_context` | Overrides `[spend] max_context` for this stage's lean sessions; see [`[spend]`](#spend). |
| `reentry` | Template for the message used when a ticket returns to this stage with changed inputs. With `start = "wait"` it is typed into Claude's input box without being sent, so you can edit it first. In external terminals, and with `"prompt"`, it is sent. |
| `handoff` | Template for the message the **Request handoff** button sends, asking the session to write its outputs. |
| `cleanup` | Command run during **Finish & clean up** in this stage's session folder. |
| `done` | `true` marks the column where tickets are finished: their panel offers **Finish & clean up** (automatically on arrival with `cleanup_on_done`), and `lanes spend` counts them as finished. Several columns can set it. If none does, the last column (of each [row](#rows)) is the done column, so columns after Done (a sandbox, say) need one column marked `done`. |
| `artifacts` | The artifacts that matter to tickets in this column, besides the ones it consumes and produces, e.g. `["research"]`. Others are hidden from its cards' **Status** list and the **Other** group of the Artifacts tab, so separate workflows on one board (an R&D column, a peer-review column, a main pipeline) don't show each other's artifacts. Unset: every artifact shows. |
| `source` | Where the column's work comes from, in plain words for the board assistant, e.g. `"Every Jira issue in the current sprint assigned to me with status To Do"`. Adds a **Pull** button to the column; it never runs by itself. See [Work sources](#work-sources). |
| `message` | Template for a new session's first message, instead of the ticket brief (which then goes in the system prompt). Use it to run a skill or slash command: `"/code-review {{ artifacts.branch }}"`. In wait columns it is typed in unsent; otherwise it is sent. See [Automated columns](#automated-columns). |
| `auto_start` | `true` starts the session as soon as a ticket arrives, whether you, the assistant or the CLI moved it or created it there. Implies `start = "prompt"`, and re-entry messages are sent rather than drafted. |
| `auto_handoff` | `true` moves the ticket on by itself when the session finishes a turn with its outputs written. See [Automated columns](#automated-columns). |
| `next` | Where auto handoff sends tickets; defaults to the column to the right. |
| `route` | Status word → column, overriding `next`, e.g. `{ "NOT OKAY" = "dev" }`. Each word must be a status of something the column produces. |
| `max_loops` | How many times auto handoff may send a ticket back to an earlier column before stopping for a person (default 3). A move you make yourself resets the count. |
| `session_group` | Columns with the same group share one session per ticket. See [Shared sessions](#shared-sessions). |
| `row` | The [row](#rows) this column sits in; defaults to the first row. |
| `[[columns.actions]]` | Action buttons shown on tickets in this column. |

Model, effort, permission mode and extra arguments are passed again on every launch, including resumes. The prompt is fixed when a session is created: editing a column's prompt affects new sessions only.

### Rows

Rows split the board into horizontal bands, each with its own columns, e.g. a product pipeline above an R&D lane. They only organise the board: sessions, artifacts and prompts work exactly as before, and you can drag a ticket into a column of any row.

```toml
[[rows]]
id = "product"
title = "Product"

[[rows]]
id = "rnd"
title = "R&D"

[[columns]]
id = "research"
row = "rnd"
# ...
```

- **Layout.** Rows stack top to bottom in the order of `[[rows]]`. A row's columns appear in their `[[columns]]` order, and each row scrolls sideways on its own, so rows don't need the same number of columns or to line up.
- **Columns without `row`** go in the first row. A board without `[[rows]]` is one row, as before.
- **Within a row:** the column to the right is the one auto handoff moves to by default, and moving a ticket right is what checks its outputs. Moves between rows check nothing.
- **Done columns** are counted per row. A row whose columns don't set `done` treats its last column as done.
- **New tickets** go to the first column of the top row. Use `lanes ticket create --column` or move a ticket to put it anywhere else.
- **Checks:** row ids must be unique, every row needs at least one column, and a column's `row` must name a `[[rows]]` entry.

### Shared sessions

By default each column gets its own session per ticket. Give columns the same `session_group` and they share one: a ticket entering any of them resumes the same conversation, so a later stage keeps everything an earlier one learned.

```toml
[[columns]]
id = "auto-dev"
cwd = "~/projects/my-app"
auto_start = true
auto_handoff = true
session_group = "dev"

[[columns]]
id = "review"
# ...its own session

[[columns]]
id = "manual-dev"
cwd = "~/projects/my-app"
session_group = "dev"           # picks up the auto-dev conversation
```

- **New stage, same conversation.** The system prompt is the one the session started with, so when the ticket enters a different column of the group, the resumed session gets a message with that column's prompt and stage outputs, any inputs that changed, and its `message` if it has one. In wait columns it is typed in unsent; otherwise it is sent. A session still running is told the same way, when the ticket arrives in an `auto_start` column or when you open it.
- **Per-column settings still apply.** Model, effort, permission mode and extra arguments come from the column the ticket is in, on every launch. The folder is the one the session was created in.
- **Outputs and auto handoff** count what the session writes towards the column it was last entered in.
- **Start fresh** replaces the group's session for every column in it. The transcript picker shows the session once, under the group's name.
- The group name can be any word, but not the id of a column outside the group. Every column in a group needs a `cwd`. A column that already had sessions keeps them when it joins a group.

### Automated columns

`auto_start` and `auto_handoff` turn a run of columns into a workflow that runs by itself, with people stepping in only where a column leaves them off:

```toml
[[columns]]
id = "review"
cwd = "~/projects/my-app"
consumes = ["plan", "branch"]
produces = ["review_notes"]     # statuses = ["OKAY", "NOT OKAY"]
message = "/code-review {{ artifacts.branch }}"
auto_start = true
auto_handoff = true
route = { "NOT OKAY" = "dev" }  # OKAY goes on to the next column
```

- **Auto start.** When a ticket arrives, moved or created there, Lanes starts or resumes the column's session without focusing it. This happens while the app is running; tickets already waiting in the column when the app opens are left for you to start. A new session gets `message` (or the brief) as its first message. A resumed one gets the re-entry note if its inputs changed, else `message` again (or a note to redo the stage), so a ticket coming back for another review is reviewed again.
- **Auto handoff.** When the session finishes a turn (Claude Code's `Stop` hook), Lanes checks the outputs: every required one must exist, each with statuses must have one set during this visit, and something must have been written during this visit. If so, the ticket moves to the column the first matching `route` status names, else to `next`. If not, Lanes sends the `handoff` message once; if the next turn still ends without them, it stops, notifies you and notes why on the timeline.
- **Loops.** A ticket sent back more than `max_loops` times in a row by auto handoff stops for you instead.
- **What stops automation.** Permission prompts (pick a `permission_mode` that suits unattended work), sessions in external terminals that need a nudge (Lanes can't type into them), and the app not running: auto handoff happens in the app, so a session that finishes while Lanes is closed waits for you.
- **Seeing what it does.** `lanes board` lists each column's automation, `lanes config check` warns about settings that won't work as intended (OpenCode tickets, external terminals, unattended columns without a `permission_mode`), and `lanes ticket show` says why auto handoff stopped for a ticket. The board assistant knows all of this and can set up a workflow for you.
- **Skills.** `message` is sent as the user's message, so a skill that only runs when the user types it (such as `/steward`) runs. A skill that watches something for days never finishes its turn in the usual sense; leave `auto_handoff` off for that column.

### Work sources

A column can say where its work comes from, and pull it in when you ask:

```toml
[[columns]]
id = "todo"
title = "To do"
source = "Every Jira issue in the current sprint assigned to me with status To Do"

[[columns]]
id = "review_queue"
title = "To review"
source = """Open PRs in BunnyWay/app where I'm a requested reviewer.
Use the PR title as the ticket title."""
```

- **Pull.** A column with a `source` has a **Pull** button in its header. Clicking it opens the board assistant and sends it the source, with instructions to create one ticket in that column per item it finds, each linked to the item's URL. It only happens when you click: nothing pulls on a schedule or when the app starts.
- **No duplicates.** The assistant creates each ticket with `lanes ticket create ... --link <URL> --skip-if-linked`, so an item a ticket already links to, on the board or in the archive, is skipped. Links match whatever their case, a trailing slash or a `#fragment`. Pull as often as you like.
- **Tools.** The assistant reads the tracker with whatever tools its agent has, such as a Jira or Atlassian MCP server or the GitHub CLI. Name the tracker and the filter in the source.
- **Templates.** `{{ column.id }}` and `{{ column.title }}` work in `source`.
- **External terminals** can't be typed into, so there the request is put on the clipboard for you to paste into the assistant.

## Working folders

When a ticket's session for a stage is first created, Lanes picks its folder from the most specific setting that exists:

1. **The ticket's folder for this stage** (`[column_cwd]` in `ticket.toml`).
2. **The ticket's folder for all stages** (`cwd` in `ticket.toml`).
3. **The column's `cwd`** in `board.toml`.

All three are templates, using `ticket.id`, `ticket.title`, `ticket.link_key`, `ticket.link_url`, `column.id` and `column.title`, and `~` is expanded. The folder must exist when the session starts.

Set ticket folders in three places:
- the ticket's **Details & options** dialog ("New sessions start in … **Change**", then **All stages** or **<Stage> only**);
- the **New ticket** form;
- the CLI: `lanes ticket edit <ID> --cwd <folder> --column-cwd qa=<folder>`.

**Use column default** removes a ticket's overrides.

A session keeps the folder it was created in, even when its ticket's folders change later, because Claude Code ties a session's history to its folder. The ticket panel warns when the current stage's existing session runs somewhere other than the folder new sessions would use.

A typical per-ticket worktree setup:

```toml
[[columns]]
id = "dev"
cwd = "~/worktrees/{{ ticket.id | lower }}"
# cd out of the worktree first: Windows won't remove a folder a process is running in
cleanup = "cd /d %USERPROFILE% && git -C %USERPROFILE%/projects/my-app worktree remove --force {{ cwd }}"

[[columns.actions]]
label = "Create worktree"
command = "git -C %USERPROFILE%/projects/my-app worktree add -b {{ ticket.id | lower }} {{ cwd }}"
cwd = "~"
```

Commands run through the system shell: `cmd.exe` on Windows (so use `%USERPROFILE%` rather than `~`), `sh` elsewhere. `~` in `cwd` settings is always expanded.

## Prompt templates

Prompts are [minijinja](https://docs.rs/minijinja) templates. Lanes adds two generated sections of its own:
- **"Stage outputs"** goes into the system prompt. It lists each artifact the stage produces and how to write it.
- **"Inputs from earlier stages"** is part of the ticket brief. It lists each artifact the stage consumes, inlined or by path. With `start = "wait"` the brief goes into the system prompt, under "Ticket brief"; with `"prompt"` it is the first message.

| Variable | Available in | Value |
| --- | --- | --- |
| `ticket.id`, `ticket.title`, `ticket.description` | prompts, `message`, `reentry`, `handoff`, actions | The ticket |
| `ticket.link_url`, `ticket.link_key` | prompts, `message`, `reentry`, `handoff`, actions | The linked work item's URL and key, if any (`ticket.jira_url` and `ticket.jira_key` still work) |
| `column.id`, `column.title` | prompts, `message`, `reentry`, `handoff`, actions | The current column |
| `from` | `reentry` | Title of the column the ticket came back from |
| `changed` | `reentry` | List of input artifact names that changed |
| `cwd` | actions, `cleanup` | The folder the command runs in |
| `artifacts.<name>` | prompts, `message`, `reentry`, `handoff`, actions, `cleanup` | Text artifacts by value, file artifacts by path |

Example `prompts/dev.md`:

```jinja
You are in the DEVELOPMENT stage for ticket {{ ticket.id }}: {{ ticket.title }}.
{% if ticket.link_url %}The work item is {{ ticket.link_url }}.{% endif %}

Implement the agreed plan on a dedicated branch. If review notes are present, address them first.
```

## Actions and cleanup commands

Actions are buttons in the ticket's **Details & options** dialog (opened from the ticket panel header). They run through the system shell (`cmd.exe` on Windows, `sh` elsewhere), without a window, in the ticket's session folder for its current column. A notification shows the result and the last lines of output.

```toml
# Shown on every ticket
[[actions]]
label = "Open in VS Code"
command = "code ."

# Shown on tickets in the dev column (place directly after that [[columns]] entry)
[[columns.actions]]
label = "Git status"
command = "git status --short --branch"
cwd = "{{ cwd }}"          # optional; a template like the command
```

A column's `cleanup` command uses the same templates, and runs during **Finish & clean up** for every column the ticket had a session in:

```toml
[[columns]]
id = "dev"
cwd = "~/projects/my-app"
cleanup = "git worktree remove --force ../wt-{{ ticket.id }}"
```

You don't need a `cleanup` command for worktrees a session makes itself. When a Claude session runs `git worktree add` (Bash or PowerShell), Lanes records the worktree on its ticket once `git worktree list` confirms it exists. The worktree appears on the ticket's timeline, and **Finish & clean up** lists it and runs `git worktree remove` for it after the column cleanup commands. Lanes never passes `--force`, so git refuses a worktree with uncommitted or untracked changes, and the failure is reported. Once a worktree is removed, its branch is deleted too if `main` or `master` (local, or on `origin` after a quick fetch) already has all its work, whether it was merged or squash-merged; a branch with unmerged work is kept. Variables set earlier in the same command (`$repo = "..."` or `repo=...`) and Git Bash paths such as `/c/Users` are followed. A worktree whose folder comes from a variable set anywhere else is matched by its new branch (`-b`); a worktree created any other way isn't recorded.

## `[spend]`

Token-saving features for stage sessions, and an A/B test that measures whether they help. Most of the cost of a long session is re-reading its whole context on every turn, so these features keep stage sessions small. Each agent supports the parts it can (see [What each agent gets](#what-each-agent-gets)); `lanes config check` warns when an agent only gets the hand-off.

```toml
[spend]
mode = "ab"            # "off" (default) | "lean" | "ab"
max_context = 300000   # lean sessions auto-compact at this many tokens
nudge_at = 250000      # lean sessions suggest a fresh session past this many tokens
```

| Key | Default | Meaning |
| --- | --- | --- |
| `mode` | `"off"` | `"off"` runs every session with Claude Code's defaults. `"lean"` turns the features below on for every ticket. `"ab"` turns them on for half of the tickets: each ticket gets an arm (lean or baseline) when its first session starts, balancing the two. Tickets that already had sessions stay out of the test. |
| `max_context` | `300000` | Lean sessions are launched with `--autocompact <max_context>`, so Claude Code compacts them at this size instead of close to the model's full window. The minimum is 100000. Columns can override it with `max_context`. |
| `nudge_at` | `250000` | Once a lean session's context passes this many tokens, its card shows the size and "hand off". |

What a lean ticket gets:
- **A context limit.** The session compacts at `max_context` tokens (Claude Code: `--autocompact <max_context>` on every launch and resume).
- **The brief again after compaction.** Lanes adds the ticket brief and the current inputs from earlier stages back into the conversation right after the agent compacts it.
- **A nudge.** Past `nudge_at` tokens of context, the card shows the size and "hand off".
- **Hand off to a fresh session.** In the ticket panel, **Hand off to a fresh session** asks the running session to write a summary to `tickets/<id>/sessions/<column>.summary.md`. Once it exists, **Start fresh from summary** ends that session and starts a new one for the same stage. The new session's brief includes the summary. The old session is kept on the ticket, so its spend still counts.

**One ticket at a time.** You don't need `mode` to try lean. Before a ticket's first session, its **Details & options** dialog has a **Lean** Off / On choice, and `lanes ticket create/edit --lean` does the same. A ticket set this way is lean whatever `mode` says, shows a "lean" tag on its card, and stays out of the A/B comparison. Like the agent, the choice is fixed once the first session starts.

#### What each agent gets

Lean is the same request for every agent, and each adapter does what its CLI allows. The **Details & options** dialog shows the list next to the **Lean** choice.

| Agent | Context limit | Brief after compaction | Nudge | Hand-off to a fresh session |
| --- | --- | --- | --- | --- |
| Claude Code | yes | yes | yes | yes |
| OpenCode | no | no | no | yes |

**Measuring it.** `lanes spend` reads Claude Code's transcripts for every session each ticket has had. It prints spend per ticket and stage, and a comparison of the two arms using the mean spend of finished tickets. A ticket is finished once it's in a done column or archived. The ticket's **Details & options** dialog shows the same figures for that ticket. Spend is counted in input-token equivalents at API price ratios: a cache read counts 0.1, a cache write 1.25 (5-minute cache) or 2 (1-hour cache), output 5. How a subscription plan weighs these isn't documented, so treat the figures as relative.

## Work item links

A ticket can link to its work item in whatever tracker you use: Jira, Azure DevOps, GitHub or GitLab issues, Linear, or anything else with a URL. Lanes has no tracker integration of its own and never talks to a tracker. It stores the link and shows it:
- the key as a link on the board card, and **Open <key>** in the ticket panel;
- `Work item <key>: <url>` in every stage's ticket brief;
- `ticket.link_url` and `ticket.link_key` in templates.

Set it with `lanes ticket create … --link <url>` or `lanes ticket edit <ID> --link <url>` (`--link ""` removes it). The key is worked out from Jira (`/browse/PROJ-12`), Azure DevOps (`/_workitems/edit/4521` or `?workitem=4521`), GitHub and GitLab (`/issues/12`) and Linear (`/issue/ENG-42`) URLs. For anything else, add `--link-key <KEY>`.

**Importing work items.** Give Claude Code your tracker's MCP server (for example Atlassian's for Jira, or Azure DevOps'), then ask the **Assistant**:
- "import my open work items";
- "create a ticket for PROJ-123";
- "link T-007 to https://dev.azure.com/org/project/_workitems/edit/4521".

It reads the items with its own tools, then runs `lanes ticket create … --link <url>` or `lanes ticket edit … --link <url>`. Lanes needs no token.

Boards and tickets from earlier versions keep working: a `[jira]` section in `board.toml` is ignored, and tickets linked to Jira issues load as work item links.
