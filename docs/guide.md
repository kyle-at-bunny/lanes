# Getting started with Lanes

Lanes is a kanban board where every ticket gets its own interactive coding agent session (Claude Code, or OpenCode) in each stage it passes through. Stages pass work to each other through small, explicit **artifacts**, never through a shared conversation, so each session starts focused.

`lanes guide` prints this page. It always matches the installed version of Lanes.

## The board

- **Columns are stages.** They come from `board.toml` in the board folder (`~/.lanes` by default). The starter board is Backlog → Plan / Arch → Dev → Review → QA → Done, but the columns are whatever you write.
- **Stage columns** have a `cwd`. Each ticket gets one session per stage column, running in that folder with that column's prompt.
- **Holding lanes** (Backlog, Done) have no `cwd` and never run sessions.
- **Rows** (optional) stack separate sets of columns, e.g. a product pipeline above an R&D lane. Drag tickets between them freely.
- **Column widths** follow their cards: empty columns are slim, and a column with more cards than fit its height goes double width with cards two across (read left to right, top to bottom).
- **Pull** appears on a column whose `source` says where its work comes from (a Jira filter, open PRs). Click it and the board assistant adds a linked ticket for each item, skipping ones already on the board or archived. It never pulls by itself.
- **Tickets** are cards. Create them with **New ticket** (title, description, an optional id and working folder), from the CLI, or by asking the board assistant to import them from your tracker.
- **Moving a ticket:** drag its card onto a column, or onto another card to place it before that one. The ‹ › arrows on a card step it one column.

## A ticket's journey

1. **Plan.** Drag the card to Plan, open it, click **Start session**. Claude starts in the column's folder with the planning prompt and the ticket as context, and waits for your first message. Work together until it has written `plan.md`.
2. **Dev.** Drag the card to Dev and click **Start session** again. This is a *new* session; it sees the plan, not the planning conversation.
3. **Review.** A fresh session again, with the plan and the branch. It writes `review_notes` and an outcome such as OKAY / NOT OKAY.
4. **Back to Dev.** If review found problems, drag the card back. **Resume session** brings back the original Dev conversation, and Lanes tells it which inputs changed (the review notes).
5. **Done.** In the done column, **Finish & clean up** stops the ticket's sessions, runs cleanup commands, removes git worktrees its sessions made (and their branches, if already merged into main), and archives it.

Cards show each session's state: working, needs input, your turn, or exited. They also show context use and the ticket's statuses. The top bar tracks your plan's 5-hour and weekly limits.

## Artifacts and statuses

- **Artifacts are the only hand-off.** A column lists what it `consumes` and `produces`, as `board.toml` defines them:
  - **file:** markdown in the ticket's artifacts folder;
  - **text:** a short value such as a branch line;
  - **html:** a page you open in your browser, for mockups and reports.
- **Each session is told how to write its outputs.** Later stages get them in their brief.
- **Statuses.** An artifact can have one-word statuses (PASSED / FAILED, OKAY / NOT OKAY) that its stage picks from. They show under **Status** on each card, coloured good or bad.
- **Missing outputs.** Lanes warns before you move a ticket on without its required outputs. A trailing `?` in `consumes` / `produces` marks an artifact as optional.
- **The Artifacts tab** shows a ticket's inputs and outputs: who wrote each and when, markdown rendering, inline editing of text artifacts, and pull request state (CI, reviews, unresolved comments) for PR links, via `gh`. The ticket panel lists its PR links with their state under the header, with a **Refresh** button that checks them now; otherwise open PRs are rechecked every minute and merged or closed ones every 10 minutes.

## Sessions

- **Real CLIs.** Every session is the real agent CLI in a terminal inside Lanes (or Windows Terminal tabs, with `terminal = "external"`). You talk to it, approve tools and use slash commands as usual.
- **How a new session starts.** `start = "wait"` (the default) gives it the ticket brief as context and waits for you. `start = "prompt"` sends the brief, so it starts working at once. A column's `message` replaces that first message with your own text, for example a skill: `/code-review {{ artifacts.branch }}`.
- **Buttons on a ticket:**
  - **Request handoff** asks the running session to write its outputs.
  - **Suspend** stops the session; it resumes later.
  - **Hand off to a fresh session**, then **Start fresh from summary**, replaces a long conversation with a new one seeded from a summary.
- **Model and settings.** Each column can set `model`, `effort`, `permission_mode` (e.g. `plan` for read-only stages) and extra CLI arguments.
- **Shared sessions.** Columns with the same `session_group` share one conversation per ticket, so an automated dev column and a manual one can continue the same work. On entering another column of the group, the session gets that column's instructions.

## Automated columns

- **Auto start.** A column with `auto_start = true` starts its session as soon as a ticket arrives, whether it was moved there or created there.
- **Auto handoff.** A column with `auto_handoff = true` moves the ticket on when the session finishes a turn with its outputs written. The ticket goes to the column the status names in `route` (e.g. NOT OKAY → Dev), or else to `next`.
- **Building pipelines.** Combine them into a pipeline that runs by itself, and leave the columns where you want to sign off as manual. `max_loops` stops endless back-and-forth.
- **Missing outputs.** If a turn ends without its outputs, Lanes asks the session once and then stops and tells you.
- **Requirements.** Automation needs the app running and Claude Code sessions. Give unattended columns a `permission_mode` that lets them finish.

## The board assistant

Click **Assistant** for a Claude session that runs in your board folder and knows Lanes. It can:
- create, move and edit tickets, and import them from your tracker when you give it the tracker's MCP server;
- add or change columns, artifacts and statuses, and rewrite prompts;
- set up automated workflows;
- explain anything here.

Its config edits still ask for your approval, and an invalid `board.toml` is rejected without disturbing the running board. **Reset** in its panel starts a fresh conversation; the panel tells you when a newer version of its instructions is available.

## Making it yours

- **`board.toml`** sets the columns, artifacts, prompts (in `prompts/`), models and permission modes. **Edit board.toml** opens it; it reloads when saved. `lanes config docs` is the full reference.
- **Working folders.** A column's `cwd` can be a template such as one git worktree per ticket (`~/worktrees/{{ ticket.id | lower }}`). A ticket can override it for every stage or for one, in **Details & options**.
- **Action buttons** (`[[actions]]`, `[[columns.actions]]`) run templated commands such as "Open in VS Code" or "Create worktree". A column's `cleanup` runs during Finish & clean up.
- **Work item links** put a Jira, Azure DevOps, GitHub, GitLab or Linear link on the card and in every brief.
- **Several workflows on one board.** Give each column an `artifacts` list. Mark where tickets finish with `done = true`.
- **Agents and spend.** `[defaults] agents` lets a ticket pick OpenCode before its first session. `[spend]` offers lean sessions and an A/B test, and `lanes spend` shows what each ticket cost.

## Around the app

- **Ticket panel tabs:**
  - **Session:** the terminal.
  - **Timeline:** moves, sessions, artifact writes and automation.
  - **Transcript:** read any stage's conversation without resuming it.
  - **Artifacts.**
- **Details & options** holds less-used settings: agent, lean, folders, actions and spend.
- **Top bar:**
  - **Search:** find any ticket by id, title, description or work item key, and press Enter or click to open it. Tick **Include archived tickets** to search the archive too; an archived match opens highlighted in the Archive view.
  - **Sessions:** every session Lanes created, with Stop, Forget and Forget all unlinked.
  - **Archive:** restore or delete finished tickets.
  - **Reload config**, **Edit board.toml**, the theme toggle and **Quit**.
- **Closing the window** hides Lanes to the tray; sessions keep running. **Quit** stops them, and each can be resumed later.
- **Your data** is plain files: the board, prompts, tickets and artifacts are under the board folder, and conversations are in the agent's own storage (`~/.claude`).

## Where next

- `lanes --help`, and `lanes <command> --help`, for every command and option.
- `lanes board` shows this board's columns, settings and artifacts.
- `lanes config docs` prints the full configuration reference; `lanes config schema --write` sets up completion in your editor.
- `lanes ticket show <id>` explains a ticket: where it is, its outputs and statuses, and why automation stopped.
