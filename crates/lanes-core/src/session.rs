use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use uuid::Uuid;

use crate::agent::{self, AgentCli, AgentKind, LaunchRequest};
use crate::artifacts::ArtifactStore;
use crate::config::{BoardConfig, ColumnDef, StartMode, TerminalMode};
use crate::paths::{COLUMN_ENV, HOME_ENV, LanesHome, TICKET_ENV, expand_tilde, now_unix, portable, write_atomic};
use crate::prompt::PromptBuilder;
use crate::state::StateStore;
use crate::ticket::{SessionRecord, Ticket};
use crate::timeline::{self, EventKind};
use crate::workdir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LaunchKind {
    New,
    Resume,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LaunchSpec {
    pub session_id: Uuid,
    pub kind: LaunchKind,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub title: String,
    /// Text to type into the agent's input box without sending it, once the session is ready.
    #[serde(default)]
    pub draft: Option<String>,
    #[serde(default)]
    pub agent: AgentKind,
    /// The agent's own id for the session, when it differs from `session_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
}

pub struct SessionLauncher<'a> {
    pub home: &'a LanesHome,
    pub config: &'a BoardConfig,
    pub lanes_exe: &'a Path,
}

impl SessionLauncher<'_> {
    /// Builds the command for the (ticket, column) session: a new one on first entry, a resume afterwards.
    /// Records the entry on the ticket; the caller saves it.
    pub fn prepare(&self, ticket: &mut Ticket, column_id: &str) -> Result<LaunchSpec> {
        let column = self.config.column(column_id).with_context(|| format!("unknown column '{column_id}'"))?;
        ensure!(column.has_session(), "column '{column_id}' has no cwd, so it does not run sessions");
        self.adopt_ungrouped_session(ticket, column);
        let spec = match self.config.session_of(ticket, column_id).cloned() {
            Some(record) if self.conversation_lost(&record) => self.restart_spec(ticket, column, &record)?,
            Some(record) => self.resume_spec(ticket, column, &record)?,
            None => self.new_spec(ticket, column)?,
        };
        self.record_entry(ticket, column, &spec)?;
        let kind = if spec.kind == LaunchKind::New { EventKind::SessionStarted } else { EventKind::SessionResumed };
        timeline::record(self.home, &ticket.id, kind, column.title())?;
        Ok(spec)
    }

    pub fn handoff_message(&self, ticket: &Ticket, column_id: &str) -> Result<String> {
        let column = self.config.column(column_id).with_context(|| format!("unknown column '{column_id}'"))?;
        self.prompts(ticket, column).handoff()
    }

    /// Asks the running session to write the summary its fresh successor will start from.
    pub fn fresh_handoff_message(&self, ticket: &Ticket, column_id: &str) -> Result<String> {
        let column = self.config.column(column_id).with_context(|| format!("unknown column '{column_id}'"))?;
        Ok(self.prompts(ticket, column).fresh_handoff())
    }

    /// Replaces the stage's session with a new one whose brief includes the previous session's summary.
    pub fn start_fresh(&self, ticket: &mut Ticket, column_id: &str) -> Result<LaunchSpec> {
        let retired = ticket.retire_session(self.config.session_key(column_id)).with_context(|| format!("{} has no session in '{column_id}' to replace", ticket.id))?;
        timeline::record(
            self.home,
            &ticket.id,
            EventKind::SessionReplaced,
            format!("{} session {retired} replaced", self.config.column(column_id).map_or(column_id, ColumnDef::title)),
        )?;
        self.prepare(ticket, column_id)
    }

    /// Context for Claude Code to add after it compacts a lean session: the brief and current inputs, which compaction may have dropped.
    pub fn compaction_reminder(&self, ticket: &Ticket, column_id: &str) -> Result<Option<String>> {
        let Some(column) = self.config.column(column_id) else { return Ok(None) };
        if !self.config.spend.is_lean(ticket) {
            return Ok(None);
        }
        let brief = self.prompts(ticket, column).kickoff()?;
        Ok(Some(format!("Your conversation was just compacted. This is the ticket you are working on, with the current inputs from earlier stages:\n\n{brief}")))
    }

    fn new_spec(&self, ticket: &Ticket, column: &ColumnDef) -> Result<LaunchSpec> {
        let agent = agent::get(self.config.ticket_agent(ticket));
        let session_id = Uuid::new_v4();
        let agent_session_id = agent.new_session_id(session_id);
        let cwd = self.new_session_cwd(ticket, column)?;
        self.fresh_spec(ticket, column, agent, session_id, agent_session_id, cwd)
    }

    fn conversation_lost(&self, record: &SessionRecord) -> bool {
        StateStore::new(self.home.clone()).conversation_lost(&record.id)
    }

    /// Starts the stage's session over under its existing ids, since there is no conversation to resume.
    fn restart_spec(&self, ticket: &Ticket, column: &ColumnDef, record: &SessionRecord) -> Result<LaunchSpec> {
        self.fresh_spec(ticket, column, agent::get(record.agent), record.id, record.agent_session_id(), record.cwd.clone())
    }

    fn fresh_spec(&self, ticket: &Ticket, column: &ColumnDef, agent: &dyn AgentCli, session_id: Uuid, agent_session_id: String, cwd: PathBuf) -> Result<LaunchSpec> {
        let has_system_prompt = agent.capabilities().system_prompt;
        let mode = if has_system_prompt { column.start_mode(&self.config.defaults) } else { StartMode::Prompt };
        let system_prompt = self.new_system_prompt(ticket, column, mode)?;
        let system_file = self.write_session_file(ticket, column, "system.md", &system_prompt)?;
        let (initial_prompt, draft) = self.opening(ticket, column, has_system_prompt, &system_prompt)?;
        let request = self.request(ticket, column, session_id, &agent_session_id, false, has_system_prompt.then_some(system_file.as_path()), initial_prompt);
        let args = agent.launch_args(&request)?;
        let mut spec = self.spec(ticket, column, agent, session_id, agent_session_id, LaunchKind::New, args, cwd)?;
        spec.draft = draft;
        Ok(spec)
    }

    /// A new session's first message, as (sent at launch, typed in unsent). Agents without a system prompt get the
    /// instructions and brief as that message, left as a draft in wait columns so the agent doesn't start on its own.
    fn opening(&self, ticket: &Ticket, column: &ColumnDef, has_system_prompt: bool, system_prompt: &str) -> Result<(Option<String>, Option<String>)> {
        if let Some(message) = self.prompts(ticket, column).message()?.filter(|_| has_system_prompt) {
            return Ok(if self.can_draft(column) { (None, Some(message)) } else { (Some(message), None) });
        }
        if has_system_prompt {
            let send = (column.start_mode(&self.config.defaults) == StartMode::Prompt).then(|| self.kickoff_argument(ticket, column)).transpose()?;
            return Ok((send, None));
        }
        let message = self.first_message_with_instructions(ticket, column, system_prompt)?;
        Ok(if self.can_draft(column) { (None, Some(message)) } else { (Some(message), None) })
    }

    fn new_session_cwd(&self, ticket: &Ticket, column: &ColumnDef) -> Result<PathBuf> {
        let cwd = workdir::resolve(ticket, column)?.unwrap_or_else(|| expand_tilde("~"));
        ensure!(
            cwd.is_dir(),
            "working folder {} for {} in '{}' does not exist; create it, or change the folder on the ticket or column",
            cwd.display(),
            ticket.id,
            column.title()
        );
        Ok(cwd)
    }

    fn new_system_prompt(&self, ticket: &Ticket, column: &ColumnDef, mode: StartMode) -> Result<String> {
        let prompts = self.prompts(ticket, column);
        match (column.message.is_some(), mode) {
            (true, _) => prompts.system_prompt_with_brief_for_message(),
            (false, StartMode::Wait) => prompts.system_prompt_with_brief(),
            (false, StartMode::Prompt) => prompts.system_prompt(),
        }
    }

    fn resume_spec(&self, ticket: &Ticket, column: &ColumnDef, record: &SessionRecord) -> Result<LaunchSpec> {
        let agent = agent::get(record.agent);
        let agent_session_id = record.agent_session_id();
        let (draft, initial_prompt) = match self.reentry_message(ticket, column, record)? {
            Some(message) if self.can_draft(column) => (Some(message), None),
            message => (None, message),
        };
        let request = self.request(ticket, column, record.id, &agent_session_id, true, None, initial_prompt);
        let args = agent.launch_args(&request)?;
        let mut spec = self.spec(ticket, column, agent, record.id, agent_session_id, LaunchKind::Resume, args, record.cwd.clone())?;
        spec.draft = draft;
        Ok(spec)
    }

    fn reentry_message(&self, ticket: &Ticket, column: &ColumnDef, record: &SessionRecord) -> Result<Option<String>> {
        let changed = self.changed_inputs(ticket, column, record)?;
        let prompts = self.prompts(ticket, column);
        if let Some(previous) = record.column.as_deref().filter(|previous| *previous != column.id) {
            let previous = self.config.column(previous).map_or(previous, ColumnDef::title);
            return Ok(Some(prompts.stage_change(previous, ticket.last_arrival_from(), &changed)?));
        }
        if !changed.is_empty() {
            return Ok(Some(prompts.reentry(ticket.last_arrival_from(), &changed)?));
        }
        let rerun = column.auto_start && ticket.arrived_after(record.last_entered_at);
        rerun.then(|| prompts.unchanged_reentry(ticket.last_arrival_from())).transpose()
    }

    /// Wait mode leaves a message as an editable draft; an external terminal can't be typed into, so it is sent instead.
    pub fn can_draft(&self, column: &ColumnDef) -> bool {
        self.config.defaults.terminal == TerminalMode::Embedded && column.start_mode(&self.config.defaults) == StartMode::Wait
    }

    /// Stage settings are passed on every launch, since agents don't all keep them with a resumed session.
    #[allow(clippy::too_many_arguments)]
    fn request<'r>(
        &'r self,
        ticket: &Ticket,
        column: &'r ColumnDef,
        session_id: Uuid,
        agent_session_id: &'r str,
        resume: bool,
        system_prompt_file: Option<&'r Path>,
        initial_prompt: Option<String>,
    ) -> LaunchRequest<'r> {
        let defaults = &self.config.defaults;
        LaunchRequest {
            home: self.home,
            lanes_exe: self.lanes_exe,
            session_id,
            agent_session_id,
            resume,
            system_prompt_file,
            initial_prompt,
            model: column.model.as_deref().or(defaults.model.as_deref()),
            effort: column.effort.as_deref().or(defaults.effort.as_deref()),
            permission_mode: column.permission_mode.as_deref(),
            extra_args: &column.extra_args,
            max_context: self.config.spend.is_lean(ticket).then(|| self.config.spend.max_context(column)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spec(
        &self,
        ticket: &Ticket,
        column: &ColumnDef,
        agent: &dyn AgentCli,
        session_id: Uuid,
        agent_session_id: String,
        kind: LaunchKind,
        args: Vec<String>,
        cwd: PathBuf,
    ) -> Result<LaunchSpec> {
        Ok(LaunchSpec {
            session_id,
            kind,
            program: self.config.agent_program(agent.kind())?,
            args,
            cwd,
            env: vec![(HOME_ENV.into(), self.home.root().to_string_lossy().into_owned()), (TICKET_ENV.into(), ticket.id.clone()), (COLUMN_ENV.into(), column.id.clone())],
            title: format!("{} · {}", ticket.id, column.title()),
            draft: None,
            agent: agent.kind(),
            agent_session_id: (agent_session_id != session_id.to_string()).then_some(agent_session_id),
        })
    }

    /// For agents without a system prompt: the stage instructions and the brief together, by reference when long.
    fn first_message_with_instructions(&self, ticket: &Ticket, column: &ColumnDef, instructions: &str) -> Result<String> {
        let prompts = self.prompts(ticket, column);
        let task = match prompts.message()? {
            Some(message) => message,
            None => prompts.kickoff()?,
        };
        let message = format!("{}\n\n{}", instructions.trim(), task.trim()).trim().to_string();
        let file = self.write_session_file(ticket, column, "brief.md", &message)?;
        if message.len() <= self.config.defaults.kickoff_inline_limit {
            return Ok(message);
        }
        Ok(format!("Your instructions and ticket brief are in `{}`. Read it in full, then begin.", portable(&file)))
    }

    fn kickoff_argument(&self, ticket: &Ticket, column: &ColumnDef) -> Result<String> {
        let kickoff = self.prompts(ticket, column).kickoff()?;
        let kickoff_file = self.write_session_file(ticket, column, "kickoff.md", &kickoff)?;
        if kickoff.len() <= self.config.defaults.kickoff_inline_limit {
            return Ok(kickoff);
        }
        Ok(format!("Your ticket brief is in `{}`. Read it in full, then begin.", portable(&kickoff_file)))
    }

    fn changed_inputs(&self, ticket: &Ticket, column: &ColumnDef, record: &SessionRecord) -> Result<Vec<String>> {
        let store = ArtifactStore::new(self.home, self.config, &ticket.id);
        let mut changed = Vec::new();
        for artifact in column.consumed() {
            let current = store.hash(artifact.name)?;
            if current.is_some() && current.as_ref() != record.input_hashes.get(artifact.name) {
                changed.push(artifact.name.to_string());
            }
        }
        Ok(changed)
    }

    /// For a stage session still running when its ticket comes back: the message to send it, recorded as an entry like a resume.
    pub fn reenter_running(&self, ticket: &mut Ticket, column_id: &str) -> Result<Option<String>> {
        let column = self.config.column(column_id).with_context(|| format!("unknown column '{column_id}'"))?;
        self.adopt_ungrouped_session(ticket, column);
        let record = self.config.session_of(ticket, column_id).cloned().with_context(|| format!("{} has no session in '{column_id}'", ticket.id))?;
        let message = self.reentry_message(ticket, column, &record)?;
        self.refresh_entry(ticket, column)?;
        timeline::record(self.home, &ticket.id, EventKind::SessionResumed, column.title())?;
        Ok(message)
    }

    fn record_entry(&self, ticket: &mut Ticket, column: &ColumnDef, spec: &LaunchSpec) -> Result<()> {
        let now = now_unix();
        ticket.sessions.entry(self.config.session_key(&column.id).to_string()).or_insert_with(|| SessionRecord {
            id: spec.session_id,
            cwd: spec.cwd.clone(),
            created_at: now,
            last_entered_at: now,
            input_hashes: Default::default(),
            agent: spec.agent,
            agent_session_id: spec.agent_session_id.clone(),
            column: None,
        });
        self.refresh_entry(ticket, column)
    }

    /// Files a session the column had before it joined a `session_group` under the group, so the group shares it.
    fn adopt_ungrouped_session(&self, ticket: &mut Ticket, column: &ColumnDef) {
        let key = self.config.session_key(&column.id);
        if key == column.id || ticket.sessions.contains_key(key) {
            return;
        }
        if let Some(record) = ticket.sessions.remove(&column.id) {
            ticket.sessions.insert(key.to_string(), record);
        }
    }

    /// Marks the stage's session as entered now, with the inputs it sees, so re-entry and auto handoff compare against this visit.
    fn refresh_entry(&self, ticket: &mut Ticket, column: &ColumnDef) -> Result<()> {
        let input_hashes = ArtifactStore::new(self.home, self.config, &ticket.id).snapshot(column.consumed().map(|a| a.name))?;
        if let Some(record) = ticket.sessions.get_mut(self.config.session_key(&column.id)) {
            record.last_entered_at = now_unix();
            record.input_hashes = input_hashes;
            record.column = Some(column.id.clone());
        }
        Ok(())
    }

    fn prompts<'b>(&'b self, ticket: &'b Ticket, column: &'b ColumnDef) -> PromptBuilder<'b> {
        PromptBuilder { home: self.home, config: self.config, ticket, column, lanes_exe: self.lanes_exe }
    }

    fn write_session_file(&self, ticket: &Ticket, column: &ColumnDef, suffix: &str, contents: &str) -> Result<PathBuf> {
        let path = self.home.sessions_dir(&ticket.id).join(format!("{}.{suffix}", column.id));
        write_atomic(&path, contents.as_bytes())?;
        Ok(path)
    }
}

pub fn lanes_command(lanes_exe: &Path, home: &LanesHome) -> String {
    format!("{} --home {}", shell_quote(&portable(lanes_exe)), shell_quote(&portable(home.root())))
}

fn shell_quote(value: &str) -> String {
    if value.contains(' ') { format!("\"{value}\"") } else { value.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket::TicketStore;

    fn fixture() -> (tempfile::TempDir, LanesHome, BoardConfig) {
        fixture_with("start = \"prompt\"")
    }

    fn fixture_with(extra_defaults: &str) -> (tempfile::TempDir, LanesHome, BoardConfig) {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        let cwd = portable(dir.path());
        let board = format!(
            r#"
[defaults]
model = "opus"
claude_path = "claude"
{extra_defaults}
[artifacts.plan]
type = "file"
inline = true
[artifacts.notes]
type = "file"
[[columns]]
id = "backlog"
[[columns]]
id = "plan"
cwd = "{cwd}"
produces = ["plan"]
permission_mode = "plan"
[[columns]]
id = "dev"
cwd = "{cwd}"
consumes = ["plan", "notes?"]
"#
        );
        (dir, home.clone(), BoardConfig::parse(&board).unwrap())
    }

    fn grouped(config: &mut BoardConfig, columns: &[&str]) {
        config.columns.iter_mut().filter(|c| columns.contains(&c.id.as_str())).for_each(|c| c.session_group = Some("work".into()));
    }

    #[test]
    fn a_session_group_shares_one_session_and_tells_it_about_each_new_stage() {
        let (_dir, home, mut config) = fixture();
        grouped(&mut config, &["plan", "dev"]);
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-20"), "Shared", "", "plan").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        let plan = launcher.prepare(&mut ticket, "plan").unwrap();
        assert!(ticket.session("plan").is_none() && ticket.session("work").is_some_and(|r| r.column.as_deref() == Some("plan")));

        ticket.move_to("dev");
        let dev = launcher.prepare(&mut ticket, "dev").unwrap();
        assert_eq!((dev.kind, dev.session_id), (LaunchKind::Resume, plan.session_id));
        assert!(!dev.args.iter().any(|a| a == "plan"), "dev's own permission mode, not plan's: {:?}", dev.args);
        let note = dev.args.last().unwrap();
        assert!(note.contains("has moved to the dev stage (from plan)") && note.contains("continues from the plan stage"), "{note}");
        assert_eq!(config.session_of(&ticket, "dev").unwrap().column.as_deref(), Some("dev"));

        let again = launcher.prepare(&mut ticket, "dev").unwrap();
        assert!(!again.args.last().unwrap().contains("has moved to"), "same stage again is an ordinary resume");
    }

    #[test]
    fn a_column_joining_a_session_group_keeps_its_session() {
        let (_dir, home, mut config) = fixture();
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-21"), "Before groups", "", "dev").unwrap();
        let before = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") }.prepare(&mut ticket, "dev").unwrap();

        grouped(&mut config, &["plan", "dev"]);
        let after = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") }.prepare(&mut ticket, "dev").unwrap();
        assert_eq!((after.kind, after.session_id), (LaunchKind::Resume, before.session_id));
        assert!(ticket.session("dev").is_none() && ticket.session("work").is_some());
    }

    #[test]
    fn first_entry_creates_session_and_reentry_resumes_it() {
        let (_dir, home, config) = fixture();
        let tickets = TicketStore::new(home.clone());
        let mut ticket = tickets.create(Some("T-1"), "Title", "", "plan").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("C:/bin/lanes.exe") };

        let plan = launcher.prepare(&mut ticket, "plan").unwrap();
        assert_eq!(plan.kind, LaunchKind::New);
        assert_eq!(plan.args[0], "--session-id");
        assert!(plan.args.windows(2).any(|w| w == ["--permission-mode", "plan"]));
        assert!(plan.args.windows(2).any(|w| w == ["--model", "opus"]));
        assert!(plan.args.last().unwrap().starts_with("# Ticket T-1: Title"));
        assert!(home.session_settings_file(&plan.session_id).exists());

        ArtifactStore::new(&home, &config, "T-1").write("plan", "the plan").unwrap();
        ticket.move_to("dev");
        let dev = launcher.prepare(&mut ticket, "dev").unwrap();
        assert_eq!(dev.kind, LaunchKind::New);
        assert_ne!(dev.session_id, plan.session_id);
        assert!(dev.args.last().unwrap().contains("the plan"));

        ticket.move_to("plan");
        let back = launcher.prepare(&mut ticket, "plan").unwrap();
        assert_eq!(back.kind, LaunchKind::Resume);
        assert_eq!(back.session_id, plan.session_id);
        assert_eq!(&back.args[..2], ["--resume".to_string(), plan.session_id.to_string()]);
    }

    #[test]
    fn reentry_starts_over_under_the_same_id_when_the_conversation_was_never_saved() {
        let (dir, home, config) = fixture();
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-10"), "Never spoken to", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        let first = launcher.prepare(&mut ticket, "dev").unwrap();
        let transcript = dir.path().join(format!("{}.jsonl", first.session_id));
        let state = |status| crate::state::HookState { status, at: 1, detail: None, transcript_path: Some(transcript.to_string_lossy().into_owned()) };
        StateStore::new(home.clone()).write_hook(&first.session_id, &state(crate::state::AgentStatus::Exited)).unwrap();

        let again = launcher.prepare(&mut ticket, "dev").unwrap();
        assert_eq!((again.kind, again.session_id), (LaunchKind::New, first.session_id));
        assert_eq!(&again.args[..2], ["--session-id".to_string(), first.session_id.to_string()]);
        assert!(again.args.last().unwrap().contains("# Ticket T-10: Never spoken to"));

        std::fs::write(&transcript, "{}").unwrap();
        assert_eq!(launcher.prepare(&mut ticket, "dev").unwrap().kind, LaunchKind::Resume);
    }

    #[test]
    fn resume_sends_reentry_only_when_inputs_changed() {
        let (_dir, home, config) = fixture();
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-2"), "T", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        ArtifactStore::new(&home, &config, "T-2").write("plan", "v1").unwrap();
        launcher.prepare(&mut ticket, "dev").unwrap();

        let unchanged = launcher.prepare(&mut ticket, "dev").unwrap();
        assert!(unchanged.args.iter().all(|a| !a.contains("changed since")));

        ArtifactStore::new(&home, &config, "T-2").write("notes", "fix x").unwrap();
        let changed = launcher.prepare(&mut ticket, "dev").unwrap();
        assert!(changed.args.last().unwrap().contains("changed since you last worked on it: notes"));
    }

    #[test]
    fn wait_mode_puts_brief_in_system_prompt_and_drafts_reentry() {
        let (_dir, home, config) = fixture_with("");
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-4"), "Wait here", "Some details", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        ArtifactStore::new(&home, &config, "T-4").write("plan", "the plan").unwrap();

        let new = launcher.prepare(&mut ticket, "dev").unwrap();
        assert!(new.args.iter().all(|a| !a.contains("# Ticket")), "{:?}", new.args);
        assert_eq!(new.args.last().unwrap(), "opus");
        let system = std::fs::read_to_string(home.sessions_dir("T-4").join("dev.system.md")).unwrap();
        assert!(system.contains("# Ticket T-4: Wait here") && system.contains("Some details") && system.contains("the plan"));
        assert!(new.draft.is_none());

        ArtifactStore::new(&home, &config, "T-4").write("notes", "fix x").unwrap();
        let resumed = launcher.prepare(&mut ticket, "dev").unwrap();
        assert!(resumed.draft.as_deref().unwrap().contains("changed since you last worked on it: notes"));
        assert!(resumed.args.iter().all(|a| !a.contains("changed since")));
    }

    #[test]
    fn external_terminal_sends_reentry_even_in_wait_mode() {
        let (_dir, home, config) = fixture_with("terminal = \"external\"");
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-5"), "T", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        launcher.prepare(&mut ticket, "dev").unwrap();
        ArtifactStore::new(&home, &config, "T-5").write("notes", "fix x").unwrap();
        let resumed = launcher.prepare(&mut ticket, "dev").unwrap();
        assert!(resumed.draft.is_none());
        assert!(resumed.args.last().unwrap().contains("changed since"));
    }

    #[test]
    fn a_ticket_can_run_a_different_agent_from_the_board() {
        let (_dir, home, config) = fixture_with(
            "agents = [\"opencode\"]
[agents.opencode]
path = \"C:/oc/opencode.exe\"",
        );
        let store = TicketStore::new(home.clone());
        let mut picked = store.create(Some("T-6"), "Picked", "", "dev").unwrap();
        config.choose_agent(&mut picked, AgentKind::OpenCode).unwrap();
        let mut plain = store.create(Some("T-7"), "Plain", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };

        let spec = launcher.prepare(&mut picked, "dev").unwrap();
        assert_eq!((spec.program.as_str(), spec.agent), ("C:/oc/opencode.exe", AgentKind::OpenCode));
        assert_eq!(launcher.prepare(&mut plain, "dev").unwrap().agent, AgentKind::Claude);
        assert!(config.choose_agent(&mut picked, AgentKind::Claude).is_err(), "too late once a session exists");
    }

    #[test]
    fn opencode_sessions_send_instructions_first_and_resume_by_their_own_id() {
        let (_dir, home, config) = fixture_with("agent = \"opencode\"\nstart = \"prompt\"\n[agents.opencode]\npath = \"C:/oc/opencode.exe\"");
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-6"), "Open it", "Details", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        ArtifactStore::new(&home, &config, "T-6").write("plan", "the plan").unwrap();

        let new = launcher.prepare(&mut ticket, "dev").unwrap();
        assert_eq!(new.program, "C:/oc/opencode.exe");
        assert_eq!(new.args[0], "--session");
        assert!(new.args[1].starts_with("ses_"));
        assert_eq!(new.args[2], "--prompt");
        assert!(new.args[3].contains("# Ticket T-6: Open it") && new.args[3].contains("the plan"), "{:?}", new.args);
        assert!(new.args.iter().all(|a| a != "--model"), "OpenCode ignores model");
        let record = ticket.session("dev").unwrap();
        assert_eq!((record.agent, record.agent_session_id.as_deref()), (AgentKind::OpenCode, Some(new.args[1].as_str())));

        let resumed = launcher.prepare(&mut ticket, "dev").unwrap();
        assert_eq!(resumed.args, ["--session", new.args[1].as_str()]);
        assert_eq!(resumed.session_id, new.session_id);
    }

    #[test]
    fn opencode_waits_with_its_brief_typed_in_unless_the_terminal_is_external() {
        let opencode = "agent = \"opencode\"\n[agents.opencode]\npath = \"oc.exe\"";
        let (_dir, home, config) = fixture_with(opencode);
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-6"), "Open it", "Details", "dev").unwrap();
        let spec = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") }.prepare(&mut ticket, "dev").unwrap();
        assert_eq!(spec.args.len(), 2, "nothing sent: {:?}", spec.args);
        assert!(spec.draft.as_deref().is_some_and(|d| d.contains("# Ticket T-6: Open it")));

        let (_dir, home, config) = fixture_with(&format!("terminal = \"external\"\n{opencode}"));
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-7"), "Open it", "Details", "dev").unwrap();
        let spec = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") }.prepare(&mut ticket, "dev").unwrap();
        assert_eq!((spec.args[2].as_str(), spec.draft), ("--prompt", None));
    }

    #[test]
    fn lean_tickets_cap_context_on_every_launch() {
        let (_dir, home, mut config) = fixture();
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-6"), "T", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        assert!(!launcher.prepare(&mut ticket, "dev").unwrap().args.contains(&"--autocompact".to_string()));

        config.spend.mode = crate::spend::SpendMode::Lean;
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        let resumed = launcher.prepare(&mut ticket, "dev").unwrap();
        assert!(resumed.args.windows(2).any(|w| w == ["--autocompact", "300000"]), "{:?}", resumed.args);
    }

    #[test]
    fn start_fresh_retires_the_session_and_seeds_the_summary() {
        let (_dir, home, config) = fixture();
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-7"), "T", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        let first = launcher.prepare(&mut ticket, "dev").unwrap();
        let summary_path = crate::spend::summary_path(&home, "T-7", "dev");
        assert!(launcher.fresh_handoff_message(&ticket, "dev").unwrap().contains(&portable(&summary_path)));
        std::fs::write(&summary_path, "Done: parser. Next: wire the CLI.").unwrap();

        let fresh = launcher.start_fresh(&mut ticket, "dev").unwrap();
        assert_eq!(fresh.kind, LaunchKind::New);
        assert_ne!(fresh.session_id, first.session_id);
        assert!(fresh.args.last().unwrap().contains("Next: wire the CLI."));
        assert_eq!(ticket.stage_session_ids("dev"), [first.session_id, fresh.session_id]);
        assert!(launcher.start_fresh(&mut TicketStore::new(home.clone()).create(Some("T-8"), "T", "", "dev").unwrap(), "dev").is_err());
    }

    #[test]
    fn compaction_reminder_is_only_for_lean_tickets() {
        let (_dir, home, mut config) = fixture();
        let ticket = TicketStore::new(home.clone()).create(Some("T-9"), "Remember me", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        assert_eq!(launcher.compaction_reminder(&ticket, "dev").unwrap(), None);
        config.spend.mode = crate::spend::SpendMode::Lean;
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        assert!(launcher.compaction_reminder(&ticket, "dev").unwrap().unwrap().contains("# Ticket T-9: Remember me"));
    }

    #[test]
    fn a_column_message_is_the_first_message_and_automatic_columns_resend_it_on_return() {
        let (_dir, home, mut config) = fixture_with("");
        let dev = config.columns.iter_mut().find(|c| c.id == "dev").unwrap();
        dev.message = Some("/code-review {{ ticket.id }} {{ artifacts.plan }}".into());
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-11"), "Skill", "Body", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };

        let waiting = launcher.prepare(&mut ticket, "dev").unwrap();
        let draft = waiting.draft.unwrap();
        assert!(draft.starts_with("/code-review T-11 ") && draft.ends_with("plan.md"), "wait columns draft it: {draft}");
        let system = std::fs::read_to_string(home.sessions_dir("T-11").join("dev.system.md")).unwrap();
        assert!(system.contains("The first message tells you what to do") && system.contains("# Ticket T-11: Skill"));

        config.columns.iter_mut().find(|c| c.id == "dev").unwrap().auto_start = true;
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        let mut fresh = TicketStore::new(home.clone()).create(Some("T-12"), "Skill", "", "dev").unwrap();
        assert!(launcher.prepare(&mut fresh, "dev").unwrap().args.last().unwrap().starts_with("/code-review T-12 "));

        let parked = launcher.prepare(&mut fresh, "dev").unwrap();
        assert!(parked.args.iter().all(|a| !a.starts_with("/code-review")), "reopening without a move sends nothing: {:?}", parked.args);
        fresh.sessions.get_mut("dev").unwrap().last_entered_at = 0;
        fresh.history.last_mut().unwrap().at = 1;
        let returned = launcher.prepare(&mut fresh, "dev").unwrap();
        assert_eq!(returned.kind, LaunchKind::Resume);
        assert!(returned.args.last().unwrap().starts_with("/code-review T-12 "));
    }

    #[test]
    fn a_running_session_is_reentered_without_a_launch() {
        let (_dir, home, mut config) = fixture();
        config.columns.iter_mut().find(|c| c.id == "dev").unwrap().auto_start = true;
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-13"), "Again", "", "dev").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        launcher.prepare(&mut ticket, "dev").unwrap();
        assert_eq!(launcher.reenter_running(&mut ticket, "dev").unwrap(), None, "still in the same visit");

        ticket.sessions.get_mut("dev").unwrap().last_entered_at = 0;
        ticket.history.last_mut().unwrap().at = 1;
        let message = launcher.reenter_running(&mut ticket, "dev").unwrap().unwrap();
        assert!(message.contains("Ticket T-13 is back in the dev stage"), "{message}");
        assert!(ticket.session("dev").unwrap().last_entered_at > 1, "the visit starts now");
        assert!(launcher.reenter_running(&mut TicketStore::new(home.clone()).create(Some("T-14"), "No", "", "dev").unwrap(), "dev").is_err());
    }

    #[test]
    fn columns_without_cwd_have_no_session() {
        let (_dir, home, config) = fixture();
        let mut ticket = TicketStore::new(home.clone()).create(Some("T-3"), "T", "", "backlog").unwrap();
        let launcher = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") };
        assert!(launcher.prepare(&mut ticket, "backlog").is_err());
    }
}
