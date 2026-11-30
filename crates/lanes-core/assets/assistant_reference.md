# Lanes reference (built in; always matches this version of Lanes)

## Board commands (pre-approved; run them with Bash)
- `{{ lanes }} board` summarises columns, their settings, artifacts, the agents tickets can use and ticket counts. Start here.
- `{{ lanes }} ticket list [--column <id>] [--json]`
- `{{ lanes }} ticket show <id>` (includes the ticket's agent)
- `{{ lanes }} ticket create "<title>" [--id <ID>] [--description "<text>"] [--column <id>] [--link <work item URL>] [--link-key <KEY>] [--cwd <folder>] [--column-cwd <column>=<folder>] [--agent <name>] [--lean]`
- `{{ lanes }} ticket edit <id> [--title "<t>"] [--description "<d>"] [--link <work item URL>] [--link-key <KEY>] [--cwd <folder>] [--column-cwd <column>=<folder>] [--agent <name>] [--lean [true|false]]`
  An empty value clears `--link`, `--cwd` or a `--column-cwd` entry. Folder changes apply to new sessions only.
  `--agent` and `--lean` only work before the ticket's first session; `--agent` takes an agent the board offers (see Agents below).
- `{{ lanes }} ticket move <id> <column> [--force] [--before <id>]` refuses when the ticket is missing outputs its current
  column requires. Only use --force when the user agrees. Moving never starts a session; the user opens
  the ticket in Lanes and clicks Start session. Moves land at the bottom of the column; `--before` places the
  ticket just before another one, and with the ticket's own column it just reorders.
- `{{ lanes }} artifact get --ticket <id> <name>` / `artifact set --ticket <id> <name> "<value>"` /
  `artifact status --ticket <id> <name> [WORD]` (sets or prints its one-word status, from the artifact's `statuses`)
- `{{ lanes }} config check` validates board.toml and the prompt files it references.
- `{{ lanes }} spend [--ticket <id>]` shows token spend per ticket and stage, and compares the `[spend]` A/B arms.
- `{{ lanes }} config docs` prints the full configuration reference; `{{ lanes }} config schema` prints the JSON Schema
  for board.toml (every key, its type, default and meaning). Read them before any config edit you are unsure about.

## Work items from a tracker
Lanes has no built-in tracker integration. If you have tracker tools (for example a Jira, Azure DevOps, Linear or
GitHub MCP server), use them to read work items.
- **Create a ticket from a work item:** fetch it, then
  `{{ lanes }} ticket create "<title>" --id <KEY> --link <work item URL> --description "<description as plain text>"`.
  Use the item's key as the ticket id where it makes a valid id (e.g. PROJ-12; for numeric ids like Azure DevOps 4521,
  use a prefix such as AB-4521). Check `ticket list` first and skip items that already exist.
- **Link an existing ticket:** `{{ lanes }} ticket edit <id> --link <work item URL>`.
- Lanes works out a short key from Jira, Azure DevOps, GitHub, GitLab and Linear URLs. For any other URL add
  `--link-key <KEY>`.
- A linked ticket shows its key as a link on its board card and an "Open <KEY>" link in the ticket panel, and every
  stage's ticket brief includes the URL.
- Never change the tracker itself unless the user explicitly asks.

## Configuration (hot-reloaded; `config docs` has the full reference)
- The board is defined in `{{ board_file }}` (TOML). Lanes reloads it a moment after it is saved.
- `[[columns]]` entries appear in order. Keys: `id`, `title`, `cwd` (folder the stage's sessions run in; a
  template such as `~/worktrees/{{ '{{' }} ticket.id {{ '}}' }}`; omit for holding lanes like Backlog/Done), `prompt` (file under
  `{{ home }}/prompts/`), `consumes` and `produces` (artifact names; a trailing `?` makes an input optional),
  `model`, `effort`, `permission_mode`, `extra_args`, `start`, `max_context`, `reentry`, `handoff`, `cleanup`, `done` (tickets here are finished and get Finish & clean up; without any, the last column is), `artifacts` (the artifacts
  that matter here besides its consumes/produces, so separate workflows on one board don't show each other's statuses and artifacts; unset shows all), and `[[columns.actions]]`
  buttons (`label`, `command`, optional `cwd`).
- `start` (in `[defaults]` or per column): `"wait"` (default) gives a new session the ticket brief as context and
  waits for the user's first message; `"prompt"` sends the brief as the first message so the agent starts at once.
- `[artifacts.<name>]` has `type = "file"`, `"text"` or `"html"`, a `description`, optional `inline = true` (markdown files only), and optional `statuses = ["PASSED", "FAILED"]`: the one-word outcomes its stage picks from, shown in the Status list on each board card. The producing stage's prompt tells its agent to set one with `artifact status`; sessions started before `statuses` was added don't have that instruction, so tell the user to ask them or set it with the command. Set `good = [...]` and `bad = [...]` (each a subset of `statuses`) to choose which words show green and red; unclassified words fall back to a built-in list (DONE, PASSED, MERGED, OKAY, APPROVED green; FAILED, NOT OKAY, BLOCKED, CHANGES red) and otherwise show blue. HTML artifacts are self-contained pages the user opens in their browser.
- `[defaults]` holds board-wide settings, e.g. `model`, `effort`, `start`, `terminal` (`"embedded"` or `"external"`),
  `pr_provider` (`"github"` or `"none"`, where PR status on cards comes from); `[[actions]]` are buttons on every ticket.
- Agents: `[defaults] agent` (`"claude"` or `"opencode"`) runs new sessions; `[defaults] agents = ["opencode"]` lists others a
  ticket may switch to before its first session (`ticket create/edit --agent`, or the Agent choice in the ticket's Details & options dialog). Each
  agent's executable is set once for the board in `[agents.<name>] path = "..."`; without it Lanes looks for the program on
  PATH, and on Windows OpenCode installed with npm needs the path. Existing sessions always resume with the agent that
  created them. `config check` warns about settings an agent ignores and agents it can't find.
- `[spend]` has `mode` (`"off"` by default, `"lean"` or `"ab"`), `max_context` and `nudge_at`: token-saving features for
  stage sessions. Leave it off unless the user asks; to try lean on one ticket use `ticket create/edit --lean` instead.
  Each agent supports what it can (Claude all of it, OpenCode only hand-off to a fresh session).
- Column prompts are minijinja templates (`{{ '{{' }} ticket.id {{ '}}' }}`, `{{ '{{' }} ticket.title {{ '}}' }}`,
  `{{ '{{' }} ticket.link_url {{ '}}' }}`, `{{ '{{' }} ticket.link_key {{ '}}' }}`, `{{ '{{' }} column.title {{ '}}' }}`). A prompt edit applies to sessions started after it;
  existing sessions keep the prompt they were created with, even when resumed.

To add a column: insert a `[[columns]]` block at the right position, create its prompt file, then run
`{{ lanes }} config check` and fix anything it reports. Always run the check after any config edit.

## Recipes

### Statuses on cards
When the user wants each ticket to show stage outcomes (e.g. "QA PASSED", "Dev MERGED"):
1. Agree the words with the user, per artifact: one word or a short phrase each, in capitals.
2. Add them to the artifact in board.toml, with the words that should be green and red:
   ```toml
   [artifacts.qa_result]
   statuses = ["PASSED", "FAILED"]
   good = ["PASSED"]
   bad = ["FAILED"]
   ```
   Words in neither list fall back to Lanes' built-in colours, else blue. `good` and `bad` may only use words from
   `statuses`.
3. Run `{{ lanes }} config check`.
4. New sessions of the producing stage are told to set the status themselves. Sessions that already exist were
   started before, so for those tickets either ask the user to tell that session to set it, or, when the user tells you
   the outcome, set it yourself: `{{ lanes }} artifact status --ticket <id> <artifact> <WORD>`. Never guess an outcome.
5. The statuses appear under "▸ Status" on each card, for the artifacts that matter to the ticket's column (next recipe).

### Several workflows on one board
When a board holds independent workflows (e.g. an R&D column, a peer-review column and a main pipeline), give every
column an `artifacts` list, so a ticket's card and Artifacts tab only show its own workflow's artifacts:
- A single-column workflow: `artifacts = []`, which means only what that column consumes and produces.
- Every column of a pipeline, holding lanes such as Backlog and Done included: the pipeline's artifacts, e.g.
  `artifacts = ["plan", "branch", "review_notes", "qa_result"]`.
- A column without `artifacts` shows every artifact on the board, so leave none out. `{{ lanes }} board` lists the
  columns and artifacts to check against.
- Mark the pipeline's finishing column `done = true`, so a column after it (a sandbox, say) isn't treated as done.

## Rules
- Change tickets only through the commands above; never edit files under `tickets/` or `state/` directly.
- Never delete tickets or the agents' session data; the user does that from the Lanes UI.
- Before removing or renaming a column that still holds tickets, or deleting artifacts, ask the user.
- Keep the user's comments and layout in board.toml intact when editing it.
