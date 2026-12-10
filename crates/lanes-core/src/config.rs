use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::agent::AgentKind;
use crate::defaults;
use crate::paths::{LanesHome, write_atomic};
pub use crate::spend::{SpendConfig, SpendMode};
use crate::ticket::{SessionRecord, Ticket};

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
/// A Lanes board: board.toml in the board folder (~/.lanes by default).
pub struct BoardConfig {
    /// Settings that apply to every column unless a column overrides them.
    #[serde(default)]
    pub defaults: Defaults,
    /// Artifacts that stages produce and consume, keyed by name.
    #[serde(default)]
    pub artifacts: BTreeMap<String, ArtifactDef>,
    /// The board's columns, left to right within their row.
    pub columns: Vec<ColumnDef>,
    /// The board's rows, top to bottom, each with its own columns (a column's `row`); omit for a single row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<RowDef>,
    /// Actions shown on every ticket, in addition to its column's own.
    #[serde(default)]
    pub actions: Vec<ActionDef>,
    /// Per-agent settings, e.g. [agents.claude] path = "claude".
    #[serde(default)]
    pub agents: AgentsConfig,
    /// Token-saving features for stage sessions, and an A/B test that measures them.
    #[serde(default)]
    pub spend: SpendConfig,
}

/// A row of the board with its own columns; it only organises the board, and tickets move between rows freely.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct RowDef {
    /// Unique identifier that columns name in their `row`.
    pub id: String,
    /// Display name (defaults to `id`).
    pub title: Option<String>,
}

impl RowDef {
    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct AgentsConfig {
    pub claude: AgentConfig,
    pub opencode: AgentConfig,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct AgentConfig {
    /// The executable; a bare name is looked up on PATH (and ~/.local/bin).
    pub path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct Defaults {
    /// Which agent CLI runs new sessions. Existing sessions keep the agent that created them.
    pub agent: crate::agent::AgentKind,
    /// More agents a ticket can be switched to before its first session, e.g. ["opencode"]; `agent` is always one of the choices.
    pub agents: Vec<crate::agent::AgentKind>,
    /// Claude Code executable; same as [agents.claude] path, which wins when both are set. Unset: `claude` is looked up on PATH.
    pub claude_path: Option<String>,
    /// Default --model for every session, e.g. "opus" or "sonnet".
    pub model: Option<String>,
    /// Default --effort for every session.
    pub effort: Option<String>,
    /// Where sessions run: inside Lanes, or in an external terminal (Windows Terminal tabs on Windows).
    pub terminal: TerminalMode,
    /// With start = "prompt", briefs longer than this many characters are written to a file for the agent to read.
    pub kickoff_inline_limit: usize,
    /// App colour scheme; the top-bar button updates this.
    pub theme: ThemeSetting,
    /// Terminal colour scheme.
    pub terminal_theme: TerminalTheme,
    /// Offer "Finish & clean up" automatically when a ticket lands in the last column.
    pub cleanup_on_done: bool,
    /// Whether new sessions wait for the user or start working on the brief straight away.
    pub start: StartMode,
    /// Where pull request status for links in artifacts comes from: "github" (the gh CLI) or "none".
    pub pr_provider: crate::pr_status::PrProviderKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StartMode {
    /// The brief goes into the system prompt and the session opens on an empty input box.
    #[default]
    Wait,
    /// The brief is sent as the first message, so the agent starts working immediately.
    Prompt,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ThemeSetting {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeSetting {
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TerminalTheme {
    /// Follow the app's light/dark mode.
    #[default]
    Match,
    /// Keep the terminal dark even when the app is light.
    Dark,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            agent: crate::agent::AgentKind::Claude,
            agents: Vec::new(),
            claude_path: None,
            model: None,
            effort: None,
            terminal: TerminalMode::Embedded,
            kickoff_inline_limit: 6000,
            theme: ThemeSetting::System,
            terminal_theme: TerminalTheme::Match,
            cleanup_on_done: false,
            start: StartMode::Wait,
            pr_provider: crate::pr_status::PrProviderKind::Github,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TerminalMode {
    /// Run sessions inside Lanes.
    Embedded,
    /// Open each session in an external terminal: a Windows Terminal tab, Terminal.app on macOS, or $TERMINAL on Linux.
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactType {
    /// A markdown file in the ticket's artifacts folder.
    File,
    /// A short value saved with `lanes artifact set`.
    Text,
    /// A self-contained HTML page in the ticket's artifacts folder, opened in the default browser.
    Html,
}

impl ArtifactType {
    /// Whether the artifact lives in a file (markdown or HTML) rather than as a stored value.
    pub fn is_file(self) -> bool {
        matches!(self, Self::File | Self::Html)
    }
}

/// Something one stage produces and later stages consume.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ArtifactDef {
    /// "file", "text" or "html".
    #[serde(rename = "type")]
    pub kind: ArtifactType,
    /// Shown to both sides: the producing stage is told what to write, the consuming stage what it is reading.
    #[serde(default)]
    pub description: String,
    /// Markdown files only: paste the content into the next stage's brief instead of just giving its path.
    #[serde(default)]
    pub inline: bool,
    /// File and HTML artifacts: name inside the ticket's artifacts folder (default "<name>.md", or "<name>.html").
    #[serde(default, rename = "path")]
    pub file_name: Option<String>,
    /// One-word statuses the producing stage picks from, e.g. ["PASSED", "FAILED"]; shown in the ticket's Status summary.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<String>,
    /// What the artifact's row in the Status summary is called; defaults to the title of the first column that produces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Statuses shown green, e.g. ["PASSED"]; each must be one of `statuses`. Unclassified words fall back to Lanes' built-in list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub good: Vec<String>,
    /// Statuses shown red, e.g. ["FAILED"]; each must be one of `statuses`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bad: Vec<String>,
}

impl ArtifactDef {
    pub fn file_name_for(&self, name: &str) -> String {
        let extension = if self.kind == ArtifactType::Html { "html" } else { "md" };
        self.file_name.clone().unwrap_or_else(|| format!("{name}.{extension}"))
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
/// A board column; columns with a `cwd` run an agent session per ticket.
pub struct ColumnDef {
    /// Unique identifier used in ticket files and the CLI; changing it orphans tickets in the column.
    pub id: String,
    /// Display name (defaults to `id`).
    pub title: Option<String>,
    /// Folder the stage's sessions run in (template, `~` expanded); omit for holding lanes like Backlog and Done.
    pub cwd: Option<String>,
    /// Prompt template relative to the board folder, appended to the agent's system prompt (or sent as its first message) when a session is created.
    pub prompt: Option<String>,
    /// Artifact names this stage reads; a trailing `?` marks one as optional.
    #[serde(default)]
    pub consumes: Vec<String>,
    /// Artifact names this stage writes; a trailing `?` marks one as optional.
    #[serde(default)]
    pub produces: Vec<String>,
    /// Overrides `[defaults] model` for this stage.
    pub model: Option<String>,
    /// Overrides `[defaults] effort` for this stage.
    pub effort: Option<String>,
    /// Permission mode for this stage, e.g. "plan" or "acceptEdits" (Claude Code only).
    pub permission_mode: Option<String>,
    /// Extra agent CLI arguments, e.g. ["--add-dir", "~/projects/shared"].
    #[serde(default)]
    pub extra_args: Vec<String>,
    /// Template for the message used when a ticket returns to this stage with changed inputs.
    pub reentry: Option<String>,
    /// Template for the message the Request handoff button sends, asking the session to write its outputs.
    pub handoff: Option<String>,
    /// Action buttons shown on tickets in this column.
    #[serde(default)]
    pub actions: Vec<ActionDef>,
    /// Command run during cleanup in this column's session folder, e.g. removing a worktree.
    pub cleanup: Option<String>,
    /// Overrides `[spend] max_context` for this column's lean sessions.
    pub max_context: Option<u32>,
    /// Overrides `[defaults] start` for this column.
    pub start: Option<StartMode>,
    /// Tickets here are finished: the panel offers Finish & clean up, and spend counts them as done. Without any, the last column is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    /// The artifacts that matter to tickets here, besides those it consumes and produces; others are hidden from its cards' Status list and the Artifacts tab. Unset: all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<Vec<String>>,
    /// Where this column's work comes from, e.g. "Every Jira issue in the current sprint assigned to me with status To Do". The column's
    /// Pull button sends it to the board assistant, which creates a linked ticket here per item and skips ones already on the board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Template for a new session's first message, e.g. a skill: "/code-review {{ artifacts.branch }}". The brief then goes in the system prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Start the session as soon as a ticket arrives here, and send its messages instead of leaving drafts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_start: bool,
    /// When the session's turn ends with its outputs written, move the ticket on by itself (to `next`, or the column `route` gives).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_handoff: bool,
    /// Where auto handoff moves tickets; defaults to the next column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Status word of an output → column to move to instead of `next`, e.g. { "NOT OKAY" = "dev" }.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub route: BTreeMap<String, String>,
    /// How many times auto handoff may send a ticket back to an earlier column before stopping for a person (default 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_loops: Option<u32>,
    /// Columns with the same group share one session per ticket: a ticket arriving in another column of the group resumes that conversation, with this column's instructions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_group: Option<String>,
    /// The `[[rows]]` entry this column sits in (default: the first row).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
}

/// A user-triggered command button; `command` and `cwd` are minijinja templates.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct ActionDef {
    /// Button label.
    pub label: String,
    /// Command run through the system shell, cmd.exe on Windows and sh elsewhere (template); `~` isn't expanded in it.
    pub command: String,
    /// Folder to run it in (template, `~` expanded); defaults to the ticket's session folder.
    pub cwd: Option<String>,
}

impl ColumnDef {
    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.id)
    }

    /// Columns without a working directory (backlog, done) never get a session.
    pub fn has_session(&self) -> bool {
        self.cwd.is_some()
    }

    /// Automatic columns always prompt, since nobody is there to send a waiting session its first message.
    pub fn start_mode(&self, defaults: &Defaults) -> StartMode {
        if self.auto_start {
            return StartMode::Prompt;
        }
        self.start.unwrap_or(defaults.start)
    }

    pub fn max_loops(&self) -> u32 {
        self.max_loops.unwrap_or(3)
    }

    pub fn consumed(&self) -> impl Iterator<Item = ArtifactRef<'_>> {
        self.consumes.iter().map(|raw| ArtifactRef::parse(raw))
    }

    pub fn produced(&self) -> impl Iterator<Item = ArtifactRef<'_>> {
        self.produces.iter().map(|raw| ArtifactRef::parse(raw))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtifactRef<'a> {
    pub name: &'a str,
    pub optional: bool,
}

impl<'a> ArtifactRef<'a> {
    pub fn parse(raw: &'a str) -> Self {
        match raw.strip_suffix('?') {
            Some(name) => Self { name, optional: true },
            None => Self { name: raw, optional: false },
        }
    }
}

impl BoardConfig {
    /// The program that runs `kind` sessions: the configured path if set, else the agent's program found on PATH.
    /// The agents a ticket can use: the board's default first, then the rest of `[defaults] agents`.
    pub fn agent_choices(&self) -> Vec<AgentKind> {
        let mut choices = vec![self.defaults.agent];
        for kind in &self.defaults.agents {
            if !choices.contains(kind) {
                choices.push(*kind);
            }
        }
        choices
    }

    /// The agent for the ticket's new sessions: its own choice while the board still offers it, else the board's.
    pub fn ticket_agent(&self, ticket: &crate::ticket::Ticket) -> AgentKind {
        ticket.agent.filter(|kind| self.agent_choices().contains(kind)).unwrap_or(self.defaults.agent)
    }

    /// Sets the agent for the ticket's sessions; only one of the board's choices, and only before its first session.
    pub fn choose_agent(&self, ticket: &mut crate::ticket::Ticket, kind: AgentKind) -> Result<()> {
        self.ensure_agent_offered(kind)?;
        ensure!(!ticket.has_had_session(), "{} already has sessions, and its agent can only change before the first one", ticket.id);
        ticket.agent = (kind != self.defaults.agent).then_some(kind);
        Ok(())
    }

    /// Makes the ticket's sessions lean (or not) on its own; only before its first session, like the agent.
    pub fn choose_lean(&self, ticket: &mut crate::ticket::Ticket, lean: bool) -> Result<()> {
        ensure!(!ticket.has_had_session(), "{} already has sessions, and lean can only change before the first one", ticket.id);
        ticket.lean = lean;
        Ok(())
    }

    pub fn ensure_agent_offered(&self, kind: AgentKind) -> Result<()> {
        let choices = self.agent_choices();
        let names: Vec<&str> = choices.iter().map(|k| k.config_name()).collect();
        ensure!(choices.contains(&kind), "{} isn't one of this board's agents ({}); add it to [defaults] agents", kind.config_name(), names.join(", "));
        Ok(())
    }

    pub fn agent_program(&self, kind: crate::agent::AgentKind) -> Result<String> {
        self.agent_program_with(kind, |name| crate::platform::current().find_on_path(name))
    }

    fn agent_program_with(&self, kind: crate::agent::AgentKind, find_on_path: impl Fn(&str) -> Option<std::path::PathBuf>) -> Result<String> {
        if let Some(path) = self.configured_agent_path(kind) {
            return Ok(path);
        }
        let agent = crate::agent::get(kind);
        match find_on_path(agent.default_program()) {
            Some(found) => Ok(found.to_string_lossy().into_owned()),
            None => bail!("{} isn't on PATH; set [agents.{}] path to its executable", agent.default_program(), kind.config_name()),
        }
    }

    fn configured_agent_path(&self, kind: crate::agent::AgentKind) -> Option<String> {
        let configured = match kind {
            crate::agent::AgentKind::Claude => self.agents.claude.path.clone().or_else(|| self.defaults.claude_path.clone()),
            crate::agent::AgentKind::OpenCode => self.agents.opencode.path.clone(),
        };
        configured.filter(|p| !p.trim().is_empty())
    }

    pub fn load_or_init(home: &LanesHome) -> Result<Self> {
        if !home.board_file().exists() {
            defaults::write_starter_board(home)?;
        }
        Self::load(home)
    }

    pub fn load(home: &LanesHome) -> Result<Self> {
        let path = home.board_file();
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let config = Self::parse(&text).with_context(|| format!("in {}", path.display()))?;
        Ok(config)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    /// Persists the theme by editing only `defaults.theme`, so the user's comments and layout survive.
    pub fn save_theme(&mut self, home: &LanesHome, theme: ThemeSetting) -> Result<()> {
        let path = home.board_file();
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let mut document: toml_edit::DocumentMut = text.parse().with_context(|| format!("parsing {}", path.display()))?;
        let defaults = document.entry("defaults").or_insert_with(toml_edit::table);
        let defaults = defaults.as_table_like_mut().context("[defaults] in board.toml is not a table")?;
        defaults.insert("theme", toml_edit::value(theme.as_str()));
        write_atomic(&path, document.to_string().as_bytes())?;
        self.defaults.theme = theme;
        Ok(())
    }

    pub fn column(&self, id: &str) -> Option<&ColumnDef> {
        self.columns.iter().find(|c| c.id == id)
    }

    pub fn column_index(&self, id: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.id == id)
    }

    /// Whether an artifact matters to tickets in this column: listed in its `artifacts`, consumed or produced by it, or anything when it has no list.
    pub fn is_relevant_artifact(&self, column_id: &str, artifact: &str) -> bool {
        let Some(column) = self.column(column_id) else { return true };
        let Some(listed) = &column.artifacts else { return true };
        listed.iter().any(|name| name == artifact) || column.consumed().chain(column.produced()).any(|a| a.name == artifact)
    }

    /// Whether tickets in this column are finished: a column with `done = true`, or the last column of its row when
    /// no column in the row has it.
    pub fn is_done_column(&self, id: &str) -> bool {
        let Some((row, _)) = self.row_position(id) else { return false };
        match row.iter().any(|c| c.done) {
            true => self.column(id).is_some_and(|c| c.done),
            false => row.last().is_some_and(|c| c.id == id),
        }
    }

    /// Where auto handoff sends a ticket from this column when no `route` applies: its `next`, else the column to its right.
    pub fn next_column(&self, id: &str) -> Option<&ColumnDef> {
        match &self.column(id)?.next {
            Some(next) => self.column(next),
            None => self.column_beside(id, 1),
        }
    }

    /// The column `step` places along from this one in its row (negative is to the left).
    pub fn column_beside(&self, id: &str, step: isize) -> Option<&ColumnDef> {
        let (row, index) = self.row_position(id)?;
        row.get(index.checked_add_signed(step)?).copied()
    }

    /// Whether `to` is to the right of `from` in the same row; moves between rows go neither way.
    pub fn is_forward(&self, from: &str, to: &str) -> bool {
        let (Some(from_column), Some(to_column)) = (self.column(from), self.column(to)) else { return false };
        self.row_of(from_column) == self.row_of(to_column) && self.column_index(to) > self.column_index(from)
    }

    /// The rows top to bottom, each with its columns left to right; a board without `[[rows]]` is one untitled row.
    pub fn board_rows(&self) -> Vec<(Option<&RowDef>, Vec<&ColumnDef>)> {
        if self.rows.is_empty() {
            return vec![(None, self.columns.iter().collect())];
        }
        self.rows.iter().map(|row| (Some(row), self.columns.iter().filter(|c| self.row_of(c) == row.id).collect())).collect()
    }

    /// The row a column sits in: its `row`, else the first row; empty on a board without rows.
    pub fn row_of<'a>(&'a self, column: &'a ColumnDef) -> &'a str {
        column.row.as_deref().or(self.rows.first().map(|r| r.id.as_str())).unwrap_or("")
    }

    fn row_position(&self, id: &str) -> Option<(Vec<&ColumnDef>, usize)> {
        let row = self.row_of(self.column(id)?);
        let columns: Vec<&ColumnDef> = self.columns.iter().filter(|c| self.row_of(c) == row).collect();
        let index = columns.iter().position(|c| c.id == id)?;
        Some((columns, index))
    }

    /// Where a ticket's session for this column is kept: its `session_group`, else the column's own id.
    pub fn session_key<'a>(&'a self, column_id: &'a str) -> &'a str {
        self.column(column_id).and_then(|c| c.session_group.as_deref()).unwrap_or(column_id)
    }

    /// The ticket's session for this column, shared with the rest of its session group. A session the column had
    /// before it joined a group is still found.
    pub fn session_of<'t>(&self, ticket: &'t Ticket, column_id: &str) -> Option<&'t SessionRecord> {
        ticket.session(self.session_key(column_id)).or_else(|| ticket.session(column_id))
    }

    /// Where new tickets go by default: the first column of the top row.
    pub fn first_column(&self) -> &ColumnDef {
        self.board_rows().into_iter().find_map(|(_, columns)| columns.first().copied()).unwrap_or(&self.columns[0])
    }

    pub fn actions_for<'a>(&'a self, column_id: &str) -> Vec<&'a ActionDef> {
        let own = self.column(column_id).map(|c| c.actions.iter()).into_iter().flatten();
        own.chain(self.actions.iter()).collect()
    }

    pub fn validate(&self) -> Result<()> {
        let mut problems = Vec::new();
        self.check_columns(&mut problems);
        self.check_artifact_refs(&mut problems);
        self.check_artifact_statuses(&mut problems);
        self.check_automation(&mut problems);
        self.check_session_groups(&mut problems);
        self.check_rows(&mut problems);
        if problems.is_empty() {
            return Ok(());
        }
        bail!("invalid board config:\n  - {}", problems.join("\n  - "))
    }

    fn check_columns(&self, problems: &mut Vec<String>) {
        if self.columns.is_empty() {
            problems.push("at least one [[columns]] entry is required".into());
        }
        let mut seen = HashSet::new();
        for column in &self.columns {
            if column.id.trim().is_empty() {
                problems.push("a column has an empty id".into());
            } else if !seen.insert(column.id.as_str()) {
                problems.push(format!("duplicate column id '{}'", column.id));
            }
        }
    }

    fn check_artifact_statuses(&self, problems: &mut Vec<String>) {
        for (name, def) in &self.artifacts {
            let mut seen = HashSet::new();
            for word in &def.statuses {
                if word.trim().is_empty() {
                    problems.push(format!("artifact '{name}' has an empty status"));
                } else if !seen.insert(word.trim().to_ascii_uppercase()) {
                    problems.push(format!("artifact '{name}' lists status '{word}' twice"));
                }
            }
            let classified = def.good.iter().map(|w| ("good", w)).chain(def.bad.iter().map(|w| ("bad", w)));
            for (list, word) in classified {
                if !seen.contains(&word.trim().to_ascii_uppercase()) {
                    problems.push(format!("artifact '{name}' has '{word}' in {list} but not in statuses"));
                }
            }
        }
    }

    fn check_automation(&self, problems: &mut Vec<String>) {
        for column in &self.columns {
            let id = &column.id;
            if (column.auto_start || column.auto_handoff) && !column.has_session() {
                problems.push(format!("column '{id}' has auto_start or auto_handoff but no cwd, so it runs no session"));
            }
            for target in column.next.iter().chain(column.route.values()) {
                if self.column(target).is_none() {
                    problems.push(format!("column '{id}' sends tickets to unknown column '{target}'"));
                }
            }
            if column.auto_handoff && column.next.is_none() && self.column_beside(id, 1).is_none() {
                problems.push(format!("column '{id}' has auto_handoff but is the last column in its row; set `next`"));
            }
            for word in column.route.keys() {
                if !self.produced_statuses(column).any(|status| status.eq_ignore_ascii_case(word)) {
                    problems.push(format!("column '{id}' routes on '{word}', which isn't a status of anything it produces"));
                }
            }
        }
    }

    fn check_rows(&self, problems: &mut Vec<String>) {
        let mut seen = HashSet::new();
        for row in &self.rows {
            if row.id.trim().is_empty() {
                problems.push("a row has an empty id".into());
            } else if !seen.insert(row.id.as_str()) {
                problems.push(format!("duplicate row id '{}'", row.id));
            } else if !self.columns.iter().any(|c| self.row_of(c) == row.id) {
                problems.push(format!("row '{}' has no columns; give some a `row = \"{}\"`", row.id, row.id));
            }
        }
        for column in &self.columns {
            if let Some(row) = column.row.as_deref().filter(|row| !self.rows.iter().any(|r| r.id == *row)) {
                problems.push(format!("column '{}' is in row '{row}', which no [[rows]] entry defines", column.id));
            }
        }
    }

    fn check_session_groups(&self, problems: &mut Vec<String>) {
        for column in &self.columns {
            let Some(group) = &column.session_group else { continue };
            let id = &column.id;
            if group.trim().is_empty() {
                problems.push(format!("column '{id}' has an empty session_group"));
            } else if !column.has_session() {
                problems.push(format!("column '{id}' has a session_group but no cwd, so it runs no session"));
            } else if self.column(group).is_some_and(|other| other.session_group.as_ref() != Some(group)) {
                problems.push(format!("column '{id}' has session_group '{group}', which is the id of a column outside the group; pick another name"));
            }
        }
    }

    fn produced_statuses<'c>(&'c self, column: &'c ColumnDef) -> impl Iterator<Item = &'c str> {
        column.produced().filter_map(|a| self.artifacts.get(a.name)).flat_map(|def| def.statuses.iter().map(String::as_str))
    }

    fn check_artifact_refs(&self, problems: &mut Vec<String>) {
        for column in &self.columns {
            let listed = column.artifacts.iter().flatten().map(String::as_str);
            for name in column.consumed().chain(column.produced()).map(|a| a.name).chain(listed) {
                if !self.artifacts.contains_key(name) {
                    problems.push(format!("column '{}' references unknown artifact '{}'", column.id, name));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: &str = r#"
[artifacts.plan]
type = "file"
description = "the plan"
inline = true

[artifacts.branch]
type = "text"

[[columns]]
id = "backlog"

[[columns]]
id = "plan"
cwd = "~/work"
produces = ["plan"]

[[columns]]
id = "dev"
cwd = "~/work"
consumes = ["plan", "notes?"]
produces = ["branch"]

[artifacts.notes]
type = "file"
path = "review-notes.md"
"#;

    #[test]
    fn agent_program_uses_a_configured_path_else_finds_the_agent_on_path() {
        use crate::agent::AgentKind::{Claude, OpenCode};
        use std::path::PathBuf;
        let base = "[[columns]]\nid = \"a\"\n";
        let found = |name: &str| Some(PathBuf::from(format!("/bin/{name}")));
        let missing = |_: &str| None;
        let plain = BoardConfig::parse(base).unwrap();
        assert_eq!(plain.agent_program_with(Claude, found).unwrap(), "/bin/claude");
        assert_eq!(plain.agent_program_with(OpenCode, found).unwrap(), "/bin/opencode");
        let err = plain.agent_program_with(OpenCode, missing).unwrap_err().to_string();
        assert_eq!(err, "opencode isn't on PATH; set [agents.opencode] path to its executable");

        let legacy = BoardConfig::parse(&format!("[defaults]\nclaude_path = \"C:/bin/claude.exe\"\n{base}")).unwrap();
        assert_eq!(legacy.agent_program_with(Claude, missing).unwrap(), "C:/bin/claude.exe");
        let both =
            BoardConfig::parse(&format!("[defaults]\nclaude_path = \"old\"\n[agents.claude]\npath = \"new\"\n[agents.opencode]\npath = \"C:/oc/opencode.exe\"\n{base}"))
                .unwrap();
        assert_eq!(both.agent_program_with(Claude, found).unwrap(), "new");
        assert_eq!(both.agent_program_with(OpenCode, found).unwrap(), "C:/oc/opencode.exe");
        assert_eq!(both.defaults.agent, Claude);
    }

    #[test]
    fn columns_can_limit_the_artifacts_that_matter_to_them() {
        let board = "[artifacts.plan]\ntype = \"file\"\n[artifacts.branch]\ntype = \"text\"\n[artifacts.research]\ntype = \"file\"\n\
[[columns]]\nid = \"dev\"\nartifacts = [\"plan\"]\nproduces = [\"branch\"]\n[[columns]]\nid = \"rnd\"\nartifacts = [\"research\"]\n[[columns]]\nid = \"misc\"\n";
        let config = BoardConfig::parse(board).unwrap();
        let relevant = |column: &str, names: &[&'static str]| names.iter().filter(|n| config.is_relevant_artifact(column, n)).copied().collect::<Vec<&'static str>>();
        let all = ["plan", "branch", "research"];
        assert_eq!(relevant("dev", &all), ["plan", "branch"]);
        assert_eq!(relevant("rnd", &all), ["research"]);
        assert_eq!(relevant("misc", &all), all);
        let unknown = BoardConfig::parse("[[columns]]\nid = \"a\"\nartifacts = [\"nope\"]\n").unwrap_err();
        assert!(format!("{unknown:#}").contains("column 'a' references unknown artifact 'nope'"));
    }

    #[test]
    fn done_columns_are_marked_or_else_the_last_one() {
        let unmarked = BoardConfig::parse("[[columns]]\nid = \"dev\"\n[[columns]]\nid = \"done\"\n").unwrap();
        assert!(unmarked.is_done_column("done") && !unmarked.is_done_column("dev"));
        let marked = BoardConfig::parse("[[columns]]\nid = \"dev\"\n[[columns]]\nid = \"done\"\ndone = true\n[[columns]]\nid = \"sandbox\"\n").unwrap();
        assert!(marked.is_done_column("done"));
        assert!(!marked.is_done_column("sandbox") && !marked.is_done_column("dev") && !marked.is_done_column("nope"));
    }

    #[test]
    fn tickets_choose_from_the_boards_agents_until_their_first_session() {
        use crate::agent::AgentKind::{Claude, OpenCode};
        let only_claude = BoardConfig::parse("[[columns]]\nid = \"a\"\n").unwrap();
        let both = BoardConfig::parse("[defaults]\nagents = [\"opencode\"]\n[[columns]]\nid = \"a\"\n").unwrap();
        assert_eq!(only_claude.agent_choices(), [Claude]);
        assert_eq!(both.agent_choices(), [Claude, OpenCode]);

        let dir = tempfile::tempdir().unwrap();
        let mut ticket = crate::ticket::TicketStore::new(LanesHome::new(dir.path())).create(Some("T-1"), "t", "", "a").unwrap();
        assert!(only_claude.choose_agent(&mut ticket, OpenCode).unwrap_err().to_string().contains("isn't one of this board's agents (claude)"));
        both.choose_agent(&mut ticket, OpenCode).unwrap();
        assert_eq!((ticket.agent, both.ticket_agent(&ticket), only_claude.ticket_agent(&ticket)), (Some(OpenCode), OpenCode, Claude));
        both.choose_agent(&mut ticket, Claude).unwrap();
        assert_eq!(ticket.agent, None, "the board's default is stored as no choice");

        ticket.retired_sessions.push(crate::ticket::RetiredSession {
            column: "a".into(),
            id: uuid::Uuid::new_v4(),
            retired_at: 0,
            agent: Claude,
            agent_session_id: None,
        });
        assert!(both.choose_agent(&mut ticket, OpenCode).unwrap_err().to_string().contains("before the first one"));
    }
    #[test]
    fn parses_columns_and_artifacts() {
        let config = BoardConfig::parse(BOARD).unwrap();
        assert_eq!(config.columns.len(), 3);
        assert!(!config.column("backlog").unwrap().has_session());
        assert_eq!(config.artifacts["notes"].file_name_for("notes"), "review-notes.md");
        assert_eq!(config.artifacts["plan"].file_name_for("plan"), "plan.md");
        let html = BoardConfig::parse("[artifacts.mockup]\ntype = \"html\"\n[[columns]]\nid = \"a\"\n").unwrap();
        assert_eq!(html.artifacts["mockup"].file_name_for("mockup"), "mockup.html");
        assert!(ArtifactType::Html.is_file() && ArtifactType::File.is_file() && !ArtifactType::Text.is_file());
        let consumed: Vec<_> = config.column("dev").unwrap().consumed().collect();
        assert_eq!(consumed[1], ArtifactRef { name: "notes", optional: true });
    }

    #[test]
    fn rejects_unknown_artifact_and_duplicate_column() {
        let text = r#"
[[columns]]
id = "a"
consumes = ["ghost"]
[[columns]]
id = "a"
"#;
        let err = BoardConfig::parse(text).unwrap_err().to_string();
        assert!(err.contains("unknown artifact 'ghost'"), "{err}");
        assert!(err.contains("duplicate column id 'a'"), "{err}");
    }

    #[test]
    fn saving_theme_preserves_comments_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(home.board_file(), "# my board\n[defaults]\nmodel = \"opus\" # keep me\n\n[[columns]]\nid = \"a\"\n").unwrap();
        let mut config = BoardConfig::load(&home).unwrap();
        assert_eq!(config.defaults.theme, ThemeSetting::System);

        config.save_theme(&home, ThemeSetting::Dark).unwrap();
        let text = std::fs::read_to_string(home.board_file()).unwrap();
        assert!(text.contains("# my board") && text.contains("# keep me"), "{text}");
        assert_eq!(BoardConfig::load(&home).unwrap().defaults.theme, ThemeSetting::Dark);
        assert_eq!(ThemeSetting::Dark.next(), ThemeSetting::System);
    }

    #[test]
    fn start_mode_defaults_to_wait_and_columns_override_it() {
        let config = BoardConfig::parse("[[columns]]\nid = \"a\"\n[[columns]]\nid = \"qa\"\nstart = \"prompt\"\n").unwrap();
        assert_eq!(config.column("a").unwrap().start_mode(&config.defaults), StartMode::Wait);
        assert_eq!(config.column("qa").unwrap().start_mode(&config.defaults), StartMode::Prompt);
        let prompting = BoardConfig::parse("[defaults]\nstart = \"prompt\"\n[[columns]]\nid = \"a\"\n").unwrap();
        assert_eq!(prompting.column("a").unwrap().start_mode(&prompting.defaults), StartMode::Prompt);
    }

    const ROWS: &str = "[[rows]]\nid = \"product\"\ntitle = \"Product\"\n[[rows]]\nid = \"rnd\"\n\
[[columns]]\nid = \"research\"\nrow = \"rnd\"\n[[columns]]\nid = \"backlog\"\n[[columns]]\nid = \"dev\"\nrow = \"product\"\n\
[[columns]]\nid = \"write-up\"\nrow = \"rnd\"\n[[columns]]\nid = \"shipped\"\nrow = \"product\"\n";

    #[test]
    fn rows_have_their_own_columns_and_order() {
        let config = BoardConfig::parse(ROWS).unwrap();
        let rows: Vec<(String, Vec<&str>)> =
            config.board_rows().into_iter().map(|(row, columns)| (row.unwrap().title().to_string(), columns.iter().map(|c| c.id.as_str()).collect())).collect();
        assert_eq!(rows, [("Product".to_string(), vec!["backlog", "dev", "shipped"]), ("rnd".to_string(), vec!["research", "write-up"])]);
        assert_eq!(config.first_column().id, "backlog", "unassigned columns join the first row");
        assert_eq!(config.next_column("dev").map(|c| c.id.as_str()), Some("shipped"));
        assert_eq!(config.next_column("shipped").map(|c| c.id.as_str()), None, "next stays in the row");
        assert_eq!(config.column_beside("write-up", -1).map(|c| c.id.as_str()), Some("research"));
        assert!(config.is_forward("backlog", "shipped") && !config.is_forward("shipped", "backlog"));
        assert!(!config.is_forward("backlog", "write-up") && !config.is_forward("write-up", "backlog"), "moves between rows go neither way");
        assert!(config.is_done_column("shipped") && config.is_done_column("write-up") && !config.is_done_column("research"), "each row's last column");

        let single = BoardConfig::parse("[[columns]]\nid = \"a\"\n[[columns]]\nid = \"b\"\n").unwrap();
        assert!(matches!(single.board_rows().as_slice(), [(None, columns)] if columns.len() == 2));
    }

    #[test]
    fn rows_are_checked() {
        let problems = |extra: &str| format!("{:#}", BoardConfig::parse(&format!("{ROWS}{extra}")).unwrap_err());
        assert!(problems("[[columns]]\nid = \"x\"\nrow = \"ops\"\n").contains("column 'x' is in row 'ops', which no [[rows]] entry defines"));
        assert!(problems("[[rows]]\nid = \"empty\"\n").contains("row 'empty' has no columns"));
        assert!(problems("[[rows]]\nid = \"rnd\"\n").contains("duplicate row id 'rnd'"));
    }

    #[test]
    fn session_groups_share_a_key_and_are_checked() {
        let board = |auto: &str, manual: &str| {
            format!("[[columns]]\nid = \"auto-dev\"\ncwd = \"~\"\n{auto}\n[[columns]]\nid = \"review\"\ncwd = \"~\"\n[[columns]]\nid = \"manual-dev\"\n{manual}\n")
        };
        let config = BoardConfig::parse(&board("session_group = \"dev\"", "cwd = \"~\"\nsession_group = \"dev\"")).unwrap();
        assert_eq!((config.session_key("auto-dev"), config.session_key("manual-dev"), config.session_key("review")), ("dev", "dev", "review"));

        let problems = |auto: &str, manual: &str| format!("{:#}", BoardConfig::parse(&board(auto, manual)).unwrap_err());
        assert!(problems("session_group = \"dev\"", "session_group = \"dev\"").contains("'manual-dev' has a session_group but no cwd"));
        assert!(problems("session_group = \"review\"", "cwd = \"~\"").contains("which is the id of a column outside the group"));
        assert!(problems("session_group = \" \"", "cwd = \"~\"").contains("empty session_group"));
    }

    #[test]
    fn automation_settings_are_checked_and_pick_the_next_column() {
        let board = |review: &str| {
            format!(
                "[artifacts.notes]\ntype = \"file\"\nstatuses = [\"OKAY\", \"NOT OKAY\"]\n\
[[columns]]\nid = \"dev\"\ncwd = \"~\"\n[[columns]]\nid = \"review\"\ncwd = \"~\"\nproduces = [\"notes\"]\n{review}\n[[columns]]\nid = \"qa\"\ncwd = \"~\"\n"
            )
        };
        let config = BoardConfig::parse(&board("auto_start = true\nauto_handoff = true\nroute = { \"not okay\" = \"dev\" }")).unwrap();
        assert_eq!(config.next_column("review").map(|c| c.id.as_str()), Some("qa"));
        assert_eq!(config.next_column("qa").map(|c| c.id.as_str()), None);
        assert_eq!(config.column("review").unwrap().start_mode(&config.defaults), StartMode::Prompt);
        assert_eq!(config.column("review").unwrap().max_loops(), 3);
        let skipping = BoardConfig::parse(&board("next = \"dev\"")).unwrap();
        assert_eq!(skipping.next_column("review").map(|c| c.id.as_str()), Some("dev"));

        let err = format!("{:#}", BoardConfig::parse(&board("next = \"ghost\"\nroute = { MAYBE = \"qa\" }")).unwrap_err());
        assert!(err.contains("sends tickets to unknown column 'ghost'") && err.contains("routes on 'MAYBE'"), "{err}");
        let last =
            format!("{:#}", BoardConfig::parse("[[columns]]\nid = \"a\"\ncwd = \"~\"\nauto_handoff = true\n[[columns]]\nid = \"b\"\nauto_start = true\n").unwrap_err());
        assert!(last.contains("'b' has auto_start or auto_handoff but no cwd"), "{last}");
        let only = format!("{:#}", BoardConfig::parse("[[columns]]\nid = \"a\"\ncwd = \"~\"\nauto_handoff = true\n").unwrap_err());
        assert!(only.contains("is the last column"), "{only}");
    }

    #[test]
    fn starter_board_is_valid() {
        BoardConfig::parse(defaults::STARTER_BOARD).unwrap();
    }
}
