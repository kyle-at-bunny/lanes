use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::Value;

use crate::agent::{self, AgentKind};
use crate::artifacts::ArtifactStore;
use crate::board::Board;
use crate::board_cli::{self, ConfigAction, TicketAction};
use crate::config::BoardConfig;
use crate::paths::{COLUMN_ENV, LanesHome, TICKET_ENV};
use crate::session::LaunchSpec;
use crate::spend;
use crate::state::StateStore;

/// The getting-started guide, compiled in so it always matches the installed version.
pub const GUIDE: &str = include_str!("../../../docs/guide.md");

#[derive(Debug, Parser)]
#[command(
    name = "lanes",
    about = "Kanban board for interactive coding agent sessions",
    after_help = "New to Lanes? `lanes guide` walks through the board, sessions, artifacts, automation and the app."
)]
pub struct Cli {
    /// Board directory (defaults to $LANES_HOME or ~/.lanes).
    #[arg(long, global = true)]
    pub home: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Record an agent hook event (the agent's hook JSON on stdin).
    Hook {
        /// Which agent sent it.
        #[arg(long, value_enum, default_value_t = AgentKind::Claude)]
        agent: AgentKind,
    },
    /// Status line command for agents that have one (status JSON on stdin).
    Statusline {
        /// Which agent sent it.
        #[arg(long, value_enum, default_value_t = AgentKind::Claude)]
        agent: AgentKind,
    },
    /// Read or write a ticket artifact.
    Artifact {
        #[command(subcommand)]
        action: ArtifactAction,
    },
    /// Run a prepared session in this console (used by external terminal tabs).
    Launch {
        /// The session to run, as Lanes prepared it in state/.
        session_id: uuid::Uuid,
    },
    /// List, show, create, move or edit tickets.
    Ticket {
        #[command(subcommand)]
        action: TicketAction,
    },
    /// Summarise the board: columns, their settings (automation included), artifacts and ticket counts.
    Board,
    /// Show token spend per ticket and stage, and compare the arms of a `[spend] mode = "ab"` test.
    Spend {
        /// Only this ticket.
        #[arg(long)]
        ticket: Option<String>,
    },
    /// Check board.toml, or print its JSON Schema or the configuration reference.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// A getting-started guide to Lanes: the board, a ticket's journey, artifacts, sessions, automation and the app.
    Guide,
}

#[derive(Debug, Subcommand)]
pub enum ArtifactAction {
    /// Set an artifact; pass "-" or omit the value to read it from stdin.
    Set {
        /// The artifact, as named in board.toml's [artifacts.<name>].
        name: String,
        /// The content: text for text artifacts, the file's markdown or HTML for file artifacts; "-" or none reads stdin.
        value: Option<String>,
        /// The ticket (default: $LANES_TICKET, which Lanes sets in every session).
        #[arg(long)]
        ticket: Option<String>,
    },
    /// Print an artifact's current content.
    Get {
        /// The artifact, as named in board.toml's [artifacts.<name>].
        name: String,
        /// The ticket (default: $LANES_TICKET, which Lanes sets in every session).
        #[arg(long)]
        ticket: Option<String>,
    },
    /// Set an artifact's one-word status (one of its `statuses`), or print it when no word is given.
    Status {
        /// The artifact, as named in board.toml's [artifacts.<name>].
        name: String,
        /// One of the artifact's `statuses`, in any case; omit it to print the current status.
        word: Option<String>,
        /// The ticket (default: $LANES_TICKET, which Lanes sets in every session).
        #[arg(long)]
        ticket: Option<String>,
    },
}

impl Cli {
    pub fn lanes_home(&self) -> Result<LanesHome> {
        match &self.home {
            Some(root) => Ok(LanesHome::new(root)),
            None => LanesHome::from_env(),
        }
    }
}

/// Runs a subcommand. Hook and status line failures never surface to Claude Code, since a failing hook can block it.
pub fn run(cli: &Cli, command: &Command) -> Result<()> {
    let home = cli.lanes_home()?;
    match command {
        Command::Hook { agent } => {
            if let Err(err) = record_hook(&home, *agent) {
                eprintln!("lanes hook: {err:#}");
            }
            Ok(())
        }
        Command::Statusline { agent } => {
            if let Err(err) = status_line(&home, *agent) {
                eprintln!("lanes statusline: {err:#}");
            }
            Ok(())
        }
        Command::Artifact { action } => artifact(&home, action),
        Command::Launch { session_id } => std::process::exit(LaunchSpec::load(&home, session_id)?.run_attached()?),
        Command::Ticket { action } => board_cli::ticket(&home, action),
        Command::Board => board_cli::board_summary(&home),
        Command::Spend { ticket } => spend::report::run(&home, ticket.as_deref()),
        Command::Config { action } => board_cli::config(&home, action),
        Command::Guide => {
            println!("{GUIDE}");
            Ok(())
        }
    }
}

fn record_hook(home: &LanesHome, kind: AgentKind) -> Result<()> {
    let input = read_stdin_json()?;
    let agent = agent::get(kind);
    record_artifact_edit(home, agent.edited_file(&input))?;
    record_worktrees(home, agent.shell_command(&input))?;
    if agent.is_compaction_start(&input) {
        print_compaction_reminder(home)?;
    }
    let Some((session_id, state)) = agent.parse_hook(&input) else {
        return Ok(());
    };
    StateStore::new(home.clone()).write_hook(&session_id, &state)
}

/// SessionStart hook output becomes context, so this puts the ticket brief back after compaction.
fn print_compaction_reminder(home: &LanesHome) -> Result<()> {
    let (Ok(ticket), Some(column)) = (std::env::var(TICKET_ENV), session_column(home)) else {
        return Ok(());
    };
    let board = Board::open(home.clone(), std::env::current_exe()?)?;
    if let Some(reminder) = board.compaction_reminder(&ticket, &column)? {
        print!("{reminder}");
    }
    Ok(())
}

/// Attributes a session's direct edit of an artifact file to its stage.
fn record_artifact_edit(home: &LanesHome, edited: Option<&str>) -> Result<()> {
    let (Some(path), Ok(ticket)) = (edited, std::env::var(TICKET_ENV)) else {
        return Ok(());
    };
    let config = BoardConfig::load(home)?;
    let column = session_column(home);
    ArtifactStore::new(home, &config, &ticket).record_file_write(Path::new(path), column.as_deref())?;
    Ok(())
}

/// Records git worktrees a ticket's session created, so cleanup can remove them.
fn record_worktrees(home: &LanesHome, command: Option<(&str, &str)>) -> Result<()> {
    let (Some((command, cwd)), Ok(ticket)) = (command, std::env::var(TICKET_ENV)) else {
        return Ok(());
    };
    let column = session_column(home);
    crate::worktrees::record_from_command(home, &ticket, column.as_deref(), command, Path::new(cwd))
}

fn status_line(home: &LanesHome, kind: AgentKind) -> Result<()> {
    let raw = read_stdin()?;
    let agent = agent::get(kind);
    let Some((session_id, snapshot)) = agent.parse_status_line(&serde_json::from_str(&raw)?) else {
        return Ok(());
    };
    StateStore::new(home.clone()).write_status(&session_id, &snapshot)?;
    print!("{}", agent.status_line_text(&raw, &snapshot));
    Ok(())
}

pub fn format_duration(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, (seconds % 3600) / 60);
    if hours > 0 { format!("{hours}h{minutes:02}m") } else { format!("{minutes}m") }
}

fn artifact(home: &LanesHome, action: &ArtifactAction) -> Result<()> {
    let config = BoardConfig::load(home)?;
    match action {
        ArtifactAction::Set { name, value, ticket } => {
            let ticket = resolve_ticket(ticket.as_deref())?;
            let value = match value.as_deref() {
                None | Some("-") => read_stdin()?,
                Some(value) => value.to_string(),
            };
            let column = session_column(home);
            ArtifactStore::new(home, &config, &ticket).write_by(name, &value, column.as_deref())?;
            println!("saved artifact '{name}' for ticket {ticket}");
        }
        ArtifactAction::Get { name, ticket } => {
            let ticket = resolve_ticket(ticket.as_deref())?;
            match ArtifactStore::new(home, &config, &ticket).read(name)? {
                Some(content) => println!("{content}"),
                None => bail!("artifact '{name}' has not been produced for ticket {ticket}"),
            }
        }
        ArtifactAction::Status { name, word, ticket } => {
            let ticket = resolve_ticket(ticket.as_deref())?;
            let store = crate::artifact_status::StatusStore::new(home, &config, &ticket);
            match word {
                Some(word) => {
                    let column = session_column(home);
                    let word = store.set(name, word, column.as_deref())?;
                    println!("set {name} status to {word} for ticket {ticket}");
                }
                None => println!("{}", store.get(name)?.map_or_else(|| "not set".to_string(), |s| s.word)),
            }
        }
    }
    Ok(())
}

/// The stage the calling session is working in: its `LANES_COLUMN`, or for a session shared by a `session_group`,
/// the column it was last entered in, since a running process keeps the column it was launched from.
fn session_column(home: &LanesHome) -> Option<String> {
    let launched = std::env::var(COLUMN_ENV).ok()?;
    let entered = || -> Option<String> {
        let config = BoardConfig::load(home).ok()?;
        config.column(&launched)?.session_group.as_ref()?;
        let ticket = crate::ticket::TicketStore::new(home.clone()).load(&std::env::var(TICKET_ENV).ok()?).ok()?;
        config.session_of(&ticket, &launched)?.column.clone()
    };
    entered().or(Some(launched))
}

fn resolve_ticket(explicit: Option<&str>) -> Result<String> {
    explicit.map(str::to_string).or_else(|| std::env::var(TICKET_ENV).ok()).context("no ticket given: pass --ticket or set LANES_TICKET")
}

fn read_stdin() -> Result<String> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    Ok(text)
}

fn read_stdin_json() -> Result<Value> {
    Ok(serde_json::from_str(&read_stdin()?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_artifact_set_with_global_home() {
        let cli = Cli::try_parse_from(["lanes", "--home", "C:/b", "artifact", "set", "--ticket", "T-1", "branch", "feat/x"]).unwrap();
        assert_eq!(cli.home, Some(PathBuf::from("C:/b")));
        assert!(matches!(
            cli.command,
            Some(Command::Artifact { action: ArtifactAction::Set { ref name, ref value, ref ticket } })
                if name == "branch" && value.as_deref() == Some("feat/x") && ticket.as_deref() == Some("T-1")
        ));
    }

    #[test]
    fn every_command_and_argument_has_help() {
        use clap::CommandFactory;
        fn undocumented(command: &clap::Command, path: &str, found: &mut Vec<String>) {
            let path = format!("{path} {}", command.get_name());
            if command.get_about().is_none() {
                found.push(path.clone());
            }
            for arg in command.get_arguments().filter(|a| !matches!(a.get_id().as_str(), "help" | "version")) {
                if arg.get_help().is_none() && arg.get_long_help().is_none() {
                    found.push(format!("{path} <{}>", arg.get_id()));
                }
            }
            for sub in command.get_subcommands().filter(|s| s.get_name() != "help") {
                undocumented(sub, &path, found);
            }
        }
        let mut found = Vec::new();
        undocumented(&Cli::command(), "", &mut found);
        assert!(found.is_empty(), "add a doc comment to: {found:?}");
    }

    #[test]
    fn the_guide_is_a_subcommand_and_covers_the_essentials() {
        assert!(matches!(Cli::try_parse_from(["lanes", "guide"]).unwrap().command, Some(Command::Guide)));
        for topic in ["## A ticket's journey", "## Artifacts and statuses", "## Automated columns", "## The board assistant", "## Where next"] {
            assert!(GUIDE.contains(topic), "guide lost '{topic}'");
        }
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(7_500), "2h05m");
        assert_eq!(format_duration(59), "0m");
    }
}
