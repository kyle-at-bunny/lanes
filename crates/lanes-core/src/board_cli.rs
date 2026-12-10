use std::fmt::Write as _;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};

use crate::board::Board;
use crate::config::BoardConfig;
use crate::config_schema;
use crate::link::{self, TicketLink};
use crate::paths::LanesHome;
use crate::ticket::Ticket;
use crate::workdir;

#[derive(Debug, Subcommand)]
pub enum TicketAction {
    /// List tickets on the board.
    List {
        /// Only tickets in this column (its id).
        #[arg(long)]
        column: Option<String>,
        /// Print full ticket records as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show one ticket: details, sessions, working folders, artifacts with their statuses, and why auto handoff stopped, if it did.
    Show {
        /// The ticket's id, e.g. T-001 or PROJ-12.
        id: String,
    },
    /// Create a ticket (in the first column unless --column is given). In an auto_start column its session starts by itself, while the app runs.
    Create {
        /// The ticket's title, shown on its card.
        title: String,
        /// Its id, e.g. a work item key like PROJ-12 (default: the next T-NNN).
        #[arg(long)]
        id: Option<String>,
        /// Context for the stages: every session's ticket brief includes it.
        #[arg(long, default_value = "")]
        description: String,
        /// The column to create it in (its id; default: the first column).
        #[arg(long)]
        column: Option<String>,
        /// With --link: do nothing when a ticket on the board or in the archive already links to that work item.
        #[arg(long)]
        skip_if_linked: bool,
        #[command(flatten)]
        settings: SettingsArgs,
    },
    /// Move a ticket to another column (to the bottom, or before --before). Refuses when required outputs are missing unless --force. Starts the session only in an auto_start column, while the app runs.
    Move {
        /// The ticket's id.
        id: String,
        /// The column to move it to (its id, as `lanes board` lists them).
        column: String,
        /// Move it even though its current column's required outputs are missing.
        #[arg(long)]
        force: bool,
        /// Place it just before this ticket in the column; also reorders within the ticket's own column.
        #[arg(long)]
        before: Option<String>,
    },
    /// Change a ticket's title, description, work item link, working folders, agent or lean choice.
    Edit {
        /// The ticket's id.
        id: String,
        /// A new title.
        #[arg(long)]
        title: Option<String>,
        /// A new description (replaces the old one; existing sessions keep the brief they started with).
        #[arg(long)]
        description: Option<String>,
        #[command(flatten)]
        settings: SettingsArgs,
    },
}

/// Ticket settings shared by create and edit. Folder changes apply to sessions started afterwards.
#[derive(Debug, Default, Args)]
pub struct SettingsArgs {
    /// Folder for this ticket's new sessions in every stage ("" clears it). Templates like {{ ticket.id }} work.
    #[arg(long)]
    pub cwd: Option<String>,
    /// Folder for one stage, as COLUMN=FOLDER ("COLUMN=" clears it). Repeatable.
    #[arg(long = "column-cwd", value_name = "COLUMN=FOLDER")]
    pub column_cwd: Vec<String>,
    /// Link the ticket to its work item in your tracker: the item's URL ("" removes the link).
    #[arg(long, alias = "jira")]
    pub link: Option<String>,
    /// The short name shown for the link, when it can't be worked out from the URL (e.g. "SUP-12").
    #[arg(long = "link-key")]
    pub link_key: Option<String>,
    /// The agent for this ticket's sessions, from the board's [defaults] agents; only before its first session.
    #[arg(long)]
    pub agent: Option<crate::agent::AgentKind>,
    /// Lean sessions for this ticket whatever [spend] mode says (--lean, or --lean false); only before its first session.
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL")]
    pub lean: Option<bool>,
}

/// Validated settings, checked before anything is written.
struct TicketChanges {
    cwd: Option<String>,
    column_cwd: Vec<(String, String)>,
    link: Option<Option<TicketLink>>,
    agent: Option<crate::agent::AgentKind>,
    lean: Option<bool>,
}

impl TicketChanges {
    fn parse(config: &BoardConfig, settings: &SettingsArgs) -> Result<Self> {
        let mut column_cwd = Vec::new();
        for entry in &settings.column_cwd {
            let (column, folder) = entry.split_once('=').with_context(|| format!("--column-cwd expects COLUMN=FOLDER, got '{entry}'"))?;
            require_column(config, column.trim())?;
            column_cwd.push((column.trim().to_string(), folder.to_string()));
        }
        let link = match settings.link.as_deref().map(str::trim) {
            None => None,
            Some("") => Some(None),
            Some(url) => Some(Some(link::link_from(url, settings.link_key.as_deref())?)),
        };
        if let Some(kind) = settings.agent {
            config.ensure_agent_offered(kind)?;
        }
        Ok(Self { cwd: settings.cwd.clone(), column_cwd, link, agent: settings.agent, lean: settings.lean })
    }

    fn apply(self, config: &BoardConfig, ticket: &mut Ticket) -> Result<()> {
        if let Some(kind) = self.agent {
            config.choose_agent(ticket, kind)?;
        }
        if let Some(lean) = self.lean {
            config.choose_lean(ticket, lean)?;
        }
        if let Some(cwd) = &self.cwd {
            ticket.set_cwd(cwd);
        }
        for (column, folder) in &self.column_cwd {
            ticket.set_column_cwd(column, folder);
        }
        if let Some(link) = self.link {
            ticket.link = link;
        }
        Ok(())
    }

    fn changes_folders(&self) -> bool {
        self.cwd.is_some() || !self.column_cwd.is_empty()
    }
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Validate board.toml and the prompt files it references.
    Check,
    /// Print the JSON Schema for board.toml.
    Schema {
        /// Instead, write board.schema.json next to board.toml and point board.toml at it, for editor completion.
        #[arg(long)]
        write: bool,
    },
    /// Print the configuration reference for this version of Lanes.
    Docs,
}

pub fn ticket(home: &LanesHome, action: &TicketAction) -> Result<()> {
    let board = Board::open(home.clone(), std::env::current_exe()?)?;
    let output = match action {
        TicketAction::List { column, json } => list_tickets(&board, column.as_deref(), *json)?,
        TicketAction::Show { id } => show_ticket(&board, &board.tickets.load(id)?),
        TicketAction::Create { title, id, description, column, skip_if_linked, settings } => {
            create_ticket(&board, title, id.as_deref(), description, column.as_deref(), *skip_if_linked, settings)?
        }
        TicketAction::Move { id, column, force, before } => move_ticket(&board, id, column, *force, before.as_deref())?,
        TicketAction::Edit { id, title, description, settings } => edit_ticket(&board, id, title.as_deref(), description.as_deref(), settings)?,
    };
    println!("{output}");
    Ok(())
}

pub fn board_summary(home: &LanesHome) -> Result<()> {
    let config = BoardConfig::load(home)?;
    let tickets = crate::ticket::TicketStore::new(home.clone()).list()?;
    let mut out = format!("Board config: {}\n", home.board_file().display());
    for (row, columns) in config.board_rows() {
        match row {
            Some(row) => {
                let _ = writeln!(out, "\nRow {} \"{}\", columns in order:", row.id, row.title());
            }
            None => out.push_str("\nColumns (in order):\n"),
        }
        for column in columns {
            describe_column(&mut out, &config, column, &tickets);
        }
    }
    let agents: Vec<String> = config.agent_choices().iter().map(|kind| kind.config_name().to_string()).collect();
    let _ = writeln!(out, "\nAgents: {} (default first; tickets can pick another before their first session)", agents.join(", "));
    out.push_str("\nArtifacts:\n");
    for (name, def) in &config.artifacts {
        let statuses = if def.statuses.is_empty() { String::new() } else { format!(" [statuses: {}]", def.statuses.join(", ")) };
        let _ = writeln!(out, "- {name} ({:?}): {}{statuses}", def.kind, def.description);
    }
    println!("{out}");
    Ok(())
}

fn describe_column(out: &mut String, config: &BoardConfig, column: &crate::config::ColumnDef, tickets: &[Ticket]) {
    let count = tickets.iter().filter(|t| t.column == column.id).count();
    let noun = if count == 1 { "ticket" } else { "tickets" };
    let _ = writeln!(out, "- {} \"{}\" ({count} {noun})", column.id, column.title());
    if let Some(cwd) = &column.cwd {
        let _ = writeln!(out, "    cwd: {cwd}  prompt: {}", column.prompt.as_deref().unwrap_or("(none)"));
    }
    if !column.consumes.is_empty() || !column.produces.is_empty() {
        let _ = writeln!(out, "    consumes: {:?}  produces: {:?}", column.consumes, column.produces);
    }
    if let Some(automation) = crate::automation::describe(config, column) {
        let _ = writeln!(out, "    automation: {automation}");
    }
}

pub fn config(home: &LanesHome, action: &ConfigAction) -> Result<()> {
    match action {
        ConfigAction::Check => {
            let problems = check_config(home);
            if !problems.is_empty() {
                bail!("{}", problems.join("\n"))
            }
            for warning in BoardConfig::load(home).map(|config| config_warnings(&config)).unwrap_or_default() {
                println!("warning: {warning}");
            }
            println!("board.toml is valid");
        }
        ConfigAction::Schema { write: false } => println!("{}", config_schema::board_schema()),
        ConfigAction::Schema { write: true } => println!("{}", describe_install(&config_schema::install_schema(home)?)),
        ConfigAction::Docs => println!("{}", config_schema::CONFIG_DOCS),
    }
    Ok(())
}

fn describe_install(install: &config_schema::SchemaInstall) -> String {
    let directive = if install.directive_added {
        format!("added `{}` to the top of board.toml", config_schema::SCHEMA_DIRECTIVE)
    } else {
        "board.toml already points at a schema".into()
    };
    format!("wrote {}; {directive}. Lanes keeps the file up to date from now on.", install.schema_path.display())
}

pub fn check_config(home: &LanesHome) -> Vec<String> {
    let config = match BoardConfig::load(home) {
        Ok(config) => config,
        Err(err) => return vec![format!("{err:#}")],
    };
    config
        .columns
        .iter()
        .filter_map(|c| c.prompt.as_ref().map(|p| (c, p)))
        .filter(|(_, prompt)| !home.resolve(prompt).is_file())
        .map(|(column, prompt)| format!("column '{}' prompt file {} does not exist", column.id, home.resolve(prompt).display()))
        .collect()
}

/// Settings that are valid but have no effect with one of the board's agents, and agents that can't be found.
pub fn config_warnings(config: &BoardConfig) -> Vec<String> {
    let agents = config.agent_choices().into_iter().flat_map(|kind| agent_warnings(config, kind));
    agents.chain(crate::automation::warnings(config)).collect()
}

fn agent_warnings(config: &BoardConfig, kind: crate::agent::AgentKind) -> Vec<String> {
    let agent = crate::agent::get(kind);
    let missing_program = config.agent_program(kind).err().map(|err| err.to_string());
    let ignored = agent.ignored_settings();
    let defaults = &config.defaults;
    let board_level = [("model", defaults.model.is_some()), ("effort", defaults.effort.is_some())];
    let mut warnings: Vec<String> =
        board_level.iter().filter(|(key, set)| *set && ignored.contains(key)).map(|(key, _)| format!("{} ignores [defaults] {key}", agent.display_name())).collect();
    for column in &config.columns {
        let plan_warning = crate::agent::unenforced_plan_mode(agent, column);
        let set =
            [("model", column.model.is_some()), ("effort", column.effort.is_some()), ("permission_mode", column.permission_mode.is_some() && plan_warning.is_none())];
        warnings.extend(
            set.iter().filter(|(key, set)| *set && ignored.contains(key)).map(|(key, _)| format!("{} ignores {key} in column '{}'", agent.display_name(), column.id)),
        );
        warnings.extend(plan_warning);
    }
    if !agent.capabilities().system_prompt && config.columns.iter().any(|c| c.has_session() && c.start_mode(defaults) == crate::config::StartMode::Wait) {
        let how = match defaults.terminal {
            crate::config::TerminalMode::Embedded => "typed into its input box in \"wait\" columns, for you to send",
            crate::config::TerminalMode::External => "sent as its first message, even in \"wait\" columns (an external terminal can't be typed into)",
        };
        warnings.push(format!("{} has no system prompt, so a new session's stage prompt and brief are {how}", agent.display_name()));
    }
    let lean_features = crate::spend::lean_features(&agent.capabilities());
    if config.spend.mode != crate::spend::SpendMode::Off && lean_features.len() == 1 {
        warnings.push(format!("lean {} sessions only get {}: {} can't cap its context or report its size", agent.display_name(), lean_features[0], agent.display_name()));
    }
    warnings.extend(missing_program);
    warnings
}

fn list_tickets(board: &Board, column: Option<&str>, json: bool) -> Result<String> {
    let tickets: Vec<Ticket> = board.tickets.list()?.into_iter().filter(|t| column.is_none_or(|c| t.column == c)).collect();
    if json {
        return Ok(serde_json::to_string_pretty(&tickets)?);
    }
    if tickets.is_empty() {
        return Ok("no tickets".into());
    }
    let lines: Vec<String> = tickets.iter().map(|t| format!("{}\t[{}]\t{}", t.id, board.column_title(&t.column), t.title)).collect();
    Ok(lines.join("\n"))
}

fn show_ticket(board: &Board, ticket: &Ticket) -> String {
    let mut out = format!("{}: {}\ncolumn: {}\n", ticket.id, ticket.title, board.column_title(&ticket.column));
    let row = board.config.column(&ticket.column).map(|c| board.config.row_of(c)).and_then(|id| board.config.rows.iter().find(|r| r.id == id));
    if let Some(row) = row {
        let _ = writeln!(out, "row: {}", row.title());
    }
    let agent = board.config.ticket_agent(ticket);
    let chosen = if ticket.agent.is_some() { "chosen for this ticket" } else { "board default" };
    let _ = writeln!(out, "agent: {} ({chosen})", agent.config_name());
    if board.config.spend.is_lean(ticket) {
        let why = if ticket.lean { "chosen for this ticket" } else { "from [spend] mode" };
        let features = crate::spend::lean_features(&crate::agent::get(agent).capabilities()).join(", ");
        let _ = writeln!(out, "lean: yes ({why}): {features}");
    }
    if let Some(link) = &ticket.link {
        let _ = writeln!(out, "link: {} {}", link.key, link.url);
    }
    if !ticket.description.is_empty() {
        let _ = writeln!(out, "description:\n{}", ticket.description);
    }
    for (column, record) in &ticket.sessions {
        let _ = writeln!(out, "session[{}]: {} in {}", board.column_title(column), record.id, record.cwd.display());
    }
    if let Some(reason) = crate::automation::stop_reason(&board.home, ticket) {
        let _ = writeln!(out, "auto handoff stopped here: {reason} (move the ticket, or ask its session for the outputs)");
    }
    for column in board.config.columns.iter().filter(|c| c.has_session()) {
        if let (Ok(Some(folder)), Some(source)) = (workdir::resolve(ticket, column), workdir::source(ticket, column)) {
            let _ = writeln!(out, "new {} sessions start in: {} ({})", column.title(), folder.display(), source.describe());
        }
    }
    let store = board.artifacts(&ticket.id);
    let statuses = crate::artifact_status::StatusStore::new(&board.home, &board.config, &ticket.id);
    for name in board.config.artifacts.keys() {
        let presence = if store.read(name).ok().flatten().is_some() { "present" } else { "missing" };
        let status = statuses.get(name).ok().flatten().map(|s| format!(", status {}", s.word)).unwrap_or_default();
        let _ = writeln!(out, "artifact {name}: {presence}{status}");
    }
    out
}

fn move_ticket(board: &Board, id: &str, column: &str, force: bool, before: Option<&str>) -> Result<String> {
    require_column(&board.config, column)?;
    let ticket = board.tickets.load(id)?;
    if let Some(other) = before {
        let other = board.tickets.load(other)?;
        ensure!(other.column == column, "{} is in {}, not {}", other.id, board.column_title(&other.column), board.column_title(column));
    }
    let changes_column = ticket.column != column;
    if changes_column {
        let check = board.check_move(&ticket, column)?;
        if !check.missing_outputs.is_empty() && !force {
            bail!("{id} has no {} yet; pass --force to move it anyway", check.missing_outputs.join(", "));
        }
        board.move_ticket(id, column)?;
    }
    if before.is_some() || !changes_column {
        board.place_ticket(id, before)?;
    }
    let position = before.map(|other| format!(", before {other}")).unwrap_or_default();
    match changes_column {
        true => {
            let session = match board.starts_automatically(column) {
                true => "Lanes starts that stage's session by itself while the app is running",
                false => "open it in Lanes to start or resume that stage's session",
            };
            Ok(format!("moved {id} to {}{position} ({session})", board.column_title(column)))
        }
        false => Ok(format!("reordered {id} in {}{}", board.column_title(column), if before.is_some() { position } else { ", to the bottom".into() })),
    }
}

fn edit_ticket(board: &Board, id: &str, title: Option<&str>, description: Option<&str>, settings: &SettingsArgs) -> Result<String> {
    let mut ticket = board.tickets.load(id)?;
    let changes = TicketChanges::parse(&board.config, settings)?;
    let note = if changes.changes_folders() { " (folder changes apply to sessions started from now on)" } else { "" };
    if let Some(title) = title {
        ticket.title = title.trim().to_string();
    }
    if let Some(description) = description {
        ticket.description = description.trim().to_string();
    }
    changes.apply(&board.config, &mut ticket)?;
    board.tickets.save(&ticket)?;
    Ok(format!("updated {id}{note}"))
}

fn create_ticket(board: &Board, title: &str, id: Option<&str>, description: &str, column: Option<&str>, skip_if_linked: bool, settings: &SettingsArgs) -> Result<String> {
    let column = column.map_or_else(|| board.config.first_column().id.clone(), str::to_string);
    require_column(&board.config, &column)?;
    let changes = TicketChanges::parse(&board.config, settings)?;
    if skip_if_linked && let Some(existing) = already_linked(board, settings.link.as_deref())? {
        return Ok(existing);
    }
    let ticket = board.tickets.create_with(id, title, description, &column, |ticket| changes.apply(&board.config, ticket))?;
    Ok(format!("created {} in {}", ticket.id, board.column_title(&column)))
}

/// Why a ticket for this link isn't created: one already links to it.
fn already_linked(board: &Board, url: Option<&str>) -> Result<Option<String>> {
    let Some(url) = url.map(str::trim).filter(|url| !url.is_empty()) else { bail!("--skip-if-linked needs --link") };
    Ok(board.tickets.find_linked(url)?.map(|(ticket, archived)| {
        let place = if archived { "the archive".to_string() } else { board.column_title(&ticket.column).to_string() };
        format!("skipped: {} already links to {url} ({place})", ticket.id)
    }))
}

fn require_column(config: &BoardConfig, column: &str) -> Result<()> {
    let known: Vec<&str> = config.columns.iter().map(|c| c.id.as_str()).collect();
    config.column(column).map(|_| ()).with_context(|| format!("unknown column '{column}'; columns are {}", known.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn move_reorders_with_before_and_puts_moves_at_the_bottom() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(
            home.board_file(),
            "[[columns]]
id = \"backlog\"
[[columns]]
id = \"dev\"
",
        )
        .unwrap();
        let board = Board::open(home.clone(), PathBuf::from("lanes")).unwrap();
        for id in ["T-1", "T-2", "T-3"] {
            board.tickets.create(Some(id), "t", "", "backlog").unwrap();
        }
        let order = |column: &str| board.tickets.list().unwrap().into_iter().filter(|t| t.column == column).map(|t| t.id).collect::<Vec<_>>();
        move_ticket(&board, "T-3", "backlog", false, Some("T-1")).unwrap();
        assert_eq!(order("backlog"), ["T-3", "T-1", "T-2"]);
        move_ticket(&board, "T-3", "backlog", false, None).unwrap();
        assert_eq!(order("backlog"), ["T-1", "T-2", "T-3"]);

        board.tickets.create(Some("T-4"), "t", "", "dev").unwrap();
        move_ticket(&board, "T-1", "dev", false, None).unwrap();
        assert_eq!(order("dev"), ["T-4", "T-1"]);
        move_ticket(&board, "T-2", "dev", false, Some("T-4")).unwrap();
        assert_eq!(order("dev"), ["T-2", "T-4", "T-1"]);
        assert!(move_ticket(&board, "T-3", "dev", false, Some("T-3")).is_err(), "T-3 isn't in dev");
    }

    #[test]
    fn edit_picks_an_offered_agent_and_show_reports_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(
            home.board_file(),
            "[defaults]
agents = [\"opencode\"]
[[columns]]
id = \"backlog\"
",
        )
        .unwrap();
        let board = Board::open(home.clone(), PathBuf::from("lanes")).unwrap();
        board.tickets.create(Some("T-1"), "t", "", "backlog").unwrap();
        assert!(show_ticket(&board, &board.tickets.load("T-1").unwrap()).contains("agent: claude (board default)"));
        let pick = |kind| SettingsArgs { agent: Some(kind), ..Default::default() };
        edit_ticket(&board, "T-1", None, None, &pick(crate::agent::AgentKind::OpenCode)).unwrap();
        assert!(show_ticket(&board, &board.tickets.load("T-1").unwrap()).contains("agent: opencode (chosen for this ticket)"));
        edit_ticket(&board, "T-1", None, None, &SettingsArgs { lean: Some(true), ..Default::default() }).unwrap();
        assert!(show_ticket(&board, &board.tickets.load("T-1").unwrap()).contains("lean: yes (chosen for this ticket): hand-off to a fresh session"));

        std::fs::write(
            home.board_file(),
            "[[columns]]
id = \"backlog\"
",
        )
        .unwrap();
        let board = Board::open(home.clone(), PathBuf::from("lanes")).unwrap();
        assert!(edit_ticket(&board, "T-1", None, None, &pick(crate::agent::AgentKind::OpenCode)).is_err());
    }

    #[test]
    fn create_and_edit_set_links_and_bad_links_create_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(home.board_file(), "[[columns]]\nid = \"backlog\"\n").unwrap();
        let board = Board::open(home.clone(), PathBuf::from("lanes")).unwrap();
        let with_link = |value: &str, key: Option<&str>| SettingsArgs { link: Some(value.into()), link_key: key.map(str::to_string), ..Default::default() };

        let changes = TicketChanges::parse(&board.config, &with_link("https://dev.azure.com/org/p/_workitems/edit/45", None)).unwrap();
        let mut ticket = board.tickets.create(Some("T-5"), "t", "", "backlog").unwrap();
        changes.apply(&board.config, &mut ticket).unwrap();
        board.tickets.save(&ticket).unwrap();
        assert_eq!(board.tickets.load("T-5").unwrap().link.unwrap().key, "#45");

        edit_ticket(&board, "T-5", None, None, &with_link("", None)).unwrap();
        assert!(board.tickets.load("T-5").unwrap().link.is_none());
        edit_ticket(&board, "T-5", None, None, &with_link("https://help.example/case/77", Some("SUP-77"))).unwrap();
        assert_eq!(board.tickets.load("T-5").unwrap().link.unwrap().key, "SUP-77");

        assert!(TicketChanges::parse(&board.config, &with_link("PROJ-5", None)).is_err());
        assert_eq!(board.tickets.list().unwrap().len(), 1);
    }

    #[test]
    fn skip_if_linked_creates_each_work_item_once_across_board_and_archive() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(home.board_file(), "[[columns]]\nid = \"backlog\"\ntitle = \"Backlog\"\n[[columns]]\nid = \"todo\"\ntitle = \"To do\"\n").unwrap();
        let board = Board::open(home.clone(), PathBuf::from("lanes")).unwrap();
        let link = |url: &str| SettingsArgs { link: Some(url.into()), ..Default::default() };
        let create = |url: &str| create_ticket(&board, "Fix it", None, "", Some("todo"), true, &link(url)).unwrap();

        assert_eq!(create("https://github.com/o/app/pull/7"), "created T-001 in To do");
        assert_eq!(create("https://github.com/O/app/pull/7/"), "skipped: T-001 already links to https://github.com/O/app/pull/7/ (To do)");
        assert_eq!(create("https://github.com/o/app/pull/8"), "created T-002 in To do");
        board.tickets.archive("T-002").unwrap();
        assert!(create("https://github.com/o/app/pull/8").ends_with("(the archive)"));
        assert_eq!(board.tickets.list().unwrap().len(), 1);

        assert!(create_ticket(&board, "No link", None, "", None, true, &SettingsArgs::default()).is_err(), "--skip-if-linked needs --link");
        assert!(create_ticket(&board, "Again", None, "", None, false, &link("https://github.com/o/app/pull/7")).unwrap().starts_with("created"));
    }

    #[test]
    fn old_jira_links_and_board_sections_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(home.board_file(), "[jira]\nsite = \"https://acme.atlassian.net\"\n[[columns]]\nid = \"backlog\"\n").unwrap();
        let board = Board::open(home.clone(), PathBuf::from("lanes")).unwrap();
        board.tickets.create(Some("T-1"), "t", "", "backlog").unwrap();
        let file = home.ticket_file("T-1");
        let old = std::fs::read_to_string(&file).unwrap() + "\n[jira]\nkey = \"PROJ-1\"\nurl = \"https://acme.atlassian.net/browse/PROJ-1\"\n";
        std::fs::write(&file, old).unwrap();
        let mut ticket = board.tickets.load("T-1").unwrap();
        assert_eq!(ticket.link.as_ref().unwrap().key, "PROJ-1");
        board.tickets.save(&ticket).unwrap();
        ticket = board.tickets.load("T-1").unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("[link]"));
        assert_eq!(ticket.link.unwrap().url, "https://acme.atlassian.net/browse/PROJ-1");
    }

    #[test]
    fn warns_about_settings_the_agent_ignores() {
        let config = BoardConfig::parse(
            "[defaults]
agent = \"opencode\"
model = \"opus\"
[agents.opencode]
path = \"C:/oc/opencode.exe\"
[[columns]]
id = \"dev\"
cwd = \".\"
permission_mode = \"plan\"
",
        )
        .unwrap();
        let warnings = config_warnings(&config);
        assert!(warnings.iter().any(|w| w == "OpenCode ignores [defaults] model"), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.starts_with("OpenCode can't run 'dev' read-only")), "{warnings:?}");
        assert!(!warnings.iter().any(|w| w == "OpenCode ignores permission_mode in column 'dev'"), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("typed into its input box")));
        let lean = BoardConfig::parse(
            "[defaults]
agent = \"opencode\"
[agents.opencode]
path = \"oc.exe\"
[spend]
mode = \"lean\"
[[columns]]
id = \"dev\"
",
        )
        .unwrap();
        assert!(
            config_warnings(&lean).iter().any(|w| w == "lean OpenCode sessions only get hand-off to a fresh session: OpenCode can't cap its context or report its size"),
            "{:?}",
            config_warnings(&lean)
        );
        assert!(
            config_warnings(
                &BoardConfig::parse(
                    "[defaults]
model = \"opus\"
claude_path = \"claude\"
[[columns]]
id = \"dev\"
cwd = \".\"
"
                )
                .unwrap()
            )
            .is_empty()
        );
    }

    #[test]
    fn moves_respect_missing_outputs_and_config_check_finds_missing_prompts() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(
            home.board_file(),
            "[artifacts.plan]\ntype = \"file\"\n[[columns]]\nid = \"plan\"\ncwd = \".\"\nprompt = \"prompts/plan.md\"\nproduces = [\"plan\"]\n[[columns]]\nid = \"dev\"\n",
        )
        .unwrap();
        let board = Board::open(home.clone(), PathBuf::from("lanes")).unwrap();
        board.tickets.create(Some("T-1"), "t", "", "plan").unwrap();

        assert!(move_ticket(&board, "T-1", "dev", false, None).unwrap_err().to_string().contains("--force"));
        assert!(move_ticket(&board, "T-1", "nowhere", true, None).unwrap_err().to_string().contains("columns are plan, dev"));
        move_ticket(&board, "T-1", "dev", true, None).unwrap();
        assert_eq!(board.tickets.load("T-1").unwrap().column, "dev");
        assert!(list_tickets(&board, Some("dev"), false).unwrap().starts_with("T-1\t[dev]"));

        assert_eq!(check_config(&home).len(), 1);
        std::fs::create_dir_all(dir.path().join("prompts")).unwrap();
        std::fs::write(dir.path().join("prompts/plan.md"), "x").unwrap();
        assert!(check_config(&home).is_empty());
    }
}
