use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::actions::{self, PreparedAction};
use crate::artifacts::ArtifactStore;
use crate::automation::{self, Handoff};
use crate::config::{ActionDef, BoardConfig};
use crate::config_schema;
use crate::paths::LanesHome;
use crate::session::{LaunchSpec, SessionLauncher};
use crate::spend::ledger::{self, TicketSpend};
use crate::spend::{self, SpendMode};
use crate::state::StateStore;
use crate::ticket::{Ticket, TicketStore};
use crate::timeline::{self, EventKind};

/// What the user should know before a move; moving is never blocked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveCheck {
    pub forward: bool,
    pub missing_outputs: Vec<String>,
}

pub struct Board {
    pub home: LanesHome,
    pub config: BoardConfig,
    pub tickets: TicketStore,
    pub states: StateStore,
    pub lanes_exe: PathBuf,
}

impl Board {
    pub fn open(home: LanesHome, lanes_exe: PathBuf) -> Result<Self> {
        let config = BoardConfig::load_or_init(&home)?;
        // A stale or unwritable schema only costs editor completion, so it never blocks opening the board.
        let _ = config_schema::refresh_installed_schema(&home);
        Ok(Self { tickets: TicketStore::new(home.clone()), states: StateStore::new(home.clone()), home, config, lanes_exe })
    }

    pub fn reload_config(&mut self) -> Result<()> {
        self.config = BoardConfig::load(&self.home)?;
        Ok(())
    }

    pub fn artifacts<'a>(&'a self, ticket_id: &'a str) -> ArtifactStore<'a> {
        ArtifactStore::new(&self.home, &self.config, ticket_id)
    }

    pub fn check_move(&self, ticket: &Ticket, to: &str) -> Result<MoveCheck> {
        let from_index = self.config.column_index(&ticket.column);
        let to_index = self.config.column_index(to).with_context(|| format!("unknown column '{to}'"))?;
        let forward = from_index.is_some_and(|from| to_index > from);
        let missing_outputs = match self.config.column(&ticket.column) {
            Some(from) if forward => {
                let required = from.produced().filter(|a| !a.optional).map(|a| a.name);
                self.artifacts(&ticket.id).missing(required)?
            }
            _ => Vec::new(),
        };
        Ok(MoveCheck { forward, missing_outputs })
    }

    /// Sets which agent runs the ticket's sessions, before its first one.
    pub fn choose_agent(&self, ticket_id: &str, kind: crate::agent::AgentKind) -> Result<()> {
        let mut ticket = self.tickets.load(ticket_id)?;
        self.config.choose_agent(&mut ticket, kind)?;
        self.tickets.save(&ticket)
    }

    /// Turns lean sessions on or off for one ticket, before its first session.
    pub fn choose_lean(&self, ticket_id: &str, lean: bool) -> Result<()> {
        let mut ticket = self.tickets.load(ticket_id)?;
        self.config.choose_lean(&mut ticket, lean)?;
        self.tickets.save(&ticket)
    }

    /// Puts the ticket just before `before` in its column, or last when `before` is None.
    pub fn place_ticket(&self, ticket_id: &str, before: Option<&str>) -> Result<()> {
        let column = self.tickets.load(ticket_id)?.column;
        let tickets = self.tickets.list()?;
        let ordered: Vec<&Ticket> = tickets.iter().filter(|t| t.column == column).collect();
        for (id, rank) in crate::ordering::placement(&ordered, ticket_id, before) {
            let mut ticket = self.tickets.load(&id)?;
            ticket.rank = Some(rank);
            self.tickets.save(&ticket)?;
        }
        Ok(())
    }

    /// Moves the ticket to the bottom of another column.
    pub fn move_ticket(&self, ticket_id: &str, to: &str) -> Result<Ticket> {
        let mut ticket = self.tickets.load(ticket_id)?;
        let from = self.column_title(&ticket.column);
        ticket.move_to(to);
        self.tickets.save(&ticket)?;
        self.place_ticket(ticket_id, None)?;
        timeline::record(&self.home, ticket_id, EventKind::Moved, format!("{from} → {}", self.column_title(to)))?;
        self.tickets.load(ticket_id)
    }

    /// What auto handoff does now that the session in the ticket's column finished a turn; None for columns without it.
    pub fn auto_handoff(&self, ticket: &Ticket) -> Result<Option<Handoff>> {
        automation::decide(&self.home, &self.config, ticket)
    }

    /// Moves the ticket on as auto handoff, so the move counts towards the loop limit.
    pub fn auto_move_ticket(&self, ticket_id: &str, to: &str) -> Result<Ticket> {
        let mut ticket = self.tickets.load(ticket_id)?;
        let from = self.column_title(&ticket.column);
        ticket.auto_move_to(to);
        self.tickets.save(&ticket)?;
        self.place_ticket(ticket_id, None)?;
        timeline::record(&self.home, ticket_id, EventKind::Moved, format!("{from} → {} (auto handoff)", self.column_title(to)))?;
        self.tickets.load(ticket_id)
    }

    /// The handoff message to send for a nudge, recorded so the next idle turn stops instead of asking again.
    pub fn auto_nudge_message(&self, ticket: &Ticket) -> Result<String> {
        let message = self.handoff_message(ticket)?;
        automation::record_nudge(&self.home, ticket)?;
        Ok(message)
    }

    pub fn record_auto_stop(&self, ticket: &Ticket, reason: &str) -> Result<()> {
        automation::record_stop(&self.home, ticket, reason)
    }

    /// The message for the ticket's stage session that is still running as the ticket returns, with the entry saved.
    pub fn reenter_running_session(&self, ticket_id: &str) -> Result<Option<String>> {
        let mut ticket = self.tickets.load(ticket_id)?;
        let column = ticket.column.clone();
        let message = self.launcher().reenter_running(&mut ticket, &column)?;
        self.tickets.save(&ticket)?;
        Ok(message)
    }

    /// Whether the ticket's session, shared through a `session_group`, was last entered in another column than the ticket's.
    pub fn changed_stage_in_session(&self, ticket: &Ticket) -> bool {
        let entered = self.config.session_of(ticket, &ticket.column).and_then(|record| record.column.as_deref());
        entered.is_some_and(|column| column != ticket.column)
    }

    /// Whether messages for this column's sessions are typed in for the user to send, rather than sent.
    pub fn drafts_messages(&self, column_id: &str) -> bool {
        self.config.column(column_id).is_some_and(|column| self.launcher().can_draft(column))
    }

    /// Whether tickets arriving in this column start their session by themselves.
    pub fn starts_automatically(&self, column_id: &str) -> bool {
        self.config.column(column_id).is_some_and(|c| c.auto_start)
    }

    pub fn prepare_action(&self, ticket: &Ticket, action: &ActionDef) -> Result<PreparedAction> {
        actions::prepare(&self.home, &self.config, ticket, action)
    }

    pub fn record_action(&self, ticket_id: &str, label: &str, success: bool) -> Result<()> {
        let result = if success { "ok" } else { "failed" };
        timeline::record(&self.home, ticket_id, EventKind::ActionRun, format!("{label} ({result})"))
    }

    pub fn column_title(&self, column_id: &str) -> String {
        self.config.column(column_id).map(|c| c.title().to_string()).unwrap_or_else(|| column_id.to_string())
    }

    /// Prepares the session for the ticket's current column and persists the session record.
    pub fn prepare_session(&self, ticket_id: &str) -> Result<LaunchSpec> {
        let mut ticket = self.tickets.load(ticket_id)?;
        let column = ticket.column.clone();
        self.assign_spend_variant(&mut ticket)?;
        let spec = self.launcher().prepare(&mut ticket, &column)?;
        self.tickets.save(&ticket)?;
        Ok(spec)
    }

    /// Replaces the current stage's session with a fresh one seeded from its summary.
    pub fn start_fresh_session(&self, ticket_id: &str) -> Result<LaunchSpec> {
        let mut ticket = self.tickets.load(ticket_id)?;
        let column = ticket.column.clone();
        let spec = self.launcher().start_fresh(&mut ticket, &column)?;
        self.tickets.save(&ticket)?;
        Ok(spec)
    }

    pub fn handoff_message(&self, ticket: &Ticket) -> Result<String> {
        self.launcher().handoff_message(ticket, &ticket.column)
    }

    pub fn fresh_handoff_message(&self, ticket: &Ticket) -> Result<String> {
        self.launcher().fresh_handoff_message(ticket, &ticket.column)
    }

    /// Whether the stage's session has written the summary a fresh session would start from, since `since`.
    pub fn has_fresh_summary(&self, ticket: &Ticket, since: u64) -> bool {
        let path = spend::summary_path(&self.home, &ticket.id, &ticket.column);
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        modified.and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|m| m.as_secs() >= since)
    }

    pub fn compaction_reminder(&self, ticket_id: &str, column: &str) -> Result<Option<String>> {
        self.launcher().compaction_reminder(&self.tickets.load(ticket_id)?, column)
    }

    pub fn ticket_spend(&self, ticket: &Ticket, finished: bool) -> TicketSpend {
        ledger::ticket_spend(ticket, &self.config, finished, |id| ledger::agent_usage(ticket, id))
    }

    fn assign_spend_variant(&self, ticket: &mut Ticket) -> Result<()> {
        if ticket.spend_variant.is_none() && self.config.spend.mode == SpendMode::Ab {
            let mut others = self.tickets.list()?;
            others.extend(self.tickets.list_archived()?);
            self.config.spend.assign_variant(ticket, &others);
        }
        Ok(())
    }

    fn launcher(&self) -> SessionLauncher<'_> {
        SessionLauncher { home: &self.home, config: &self.config, lanes_exe: &self.lanes_exe }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_moves_warn_about_missing_required_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::write(
            home.board_file(),
            r#"
[artifacts.plan]
type = "file"
[artifacts.extra]
type = "text"
[[columns]]
id = "plan"
produces = ["plan", "extra?"]
[[columns]]
id = "dev"
"#,
        )
        .unwrap();
        let board = Board::open(home, PathBuf::from("lanes")).unwrap();
        let ticket = board.tickets.create(None, "x", "", "plan").unwrap();

        let check = board.check_move(&ticket, "dev").unwrap();
        assert_eq!(check, MoveCheck { forward: true, missing_outputs: vec!["plan".into()] });

        board.artifacts(&ticket.id).write("plan", "done").unwrap();
        assert!(board.check_move(&ticket, "dev").unwrap().missing_outputs.is_empty());

        let moved = board.move_ticket(&ticket.id, "dev").unwrap();
        assert_eq!(board.check_move(&moved, "plan").unwrap(), MoveCheck::default());
    }
}
