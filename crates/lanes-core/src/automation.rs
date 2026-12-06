//! Auto handoff: what happens when a session in an `auto_handoff` column finishes a turn.

use std::collections::HashMap;

use anyhow::Result;

use crate::artifact_status::StatusStore;
use crate::artifacts::ArtifactStore;
use crate::config::{BoardConfig, ColumnDef};
use crate::paths::LanesHome;
use crate::ticket::Ticket;
use crate::timeline::{self, EventKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    /// The stage's outputs are written: move the ticket to this column.
    Move { to: String },
    /// Outputs are missing: ask the session to write them, once per visit.
    Nudge { missing: Vec<String> },
    /// Leave the ticket for a person, and say why.
    Stop { reason: String },
}

/// What auto handoff does for the ticket now, or None when its column doesn't hand off automatically or has no session.
pub fn decide(home: &LanesHome, config: &BoardConfig, ticket: &Ticket) -> Result<Option<Handoff>> {
    let Some(column) = config.column(&ticket.column).filter(|c| c.auto_handoff) else { return Ok(None) };
    let Some(record) = config.session_of(ticket, &column.id) else { return Ok(None) };
    let visit = Visit { home, config, ticket, column, since: record.last_entered_at };
    let missing = visit.missing_outputs()?;
    if !missing.is_empty() {
        return Ok(Some(visit.chase(missing)));
    }
    Ok(Some(visit.destination()?))
}

/// Notes on the ticket's timeline that auto handoff asked its session for the outputs, so it only asks once per visit.
pub fn record_nudge(home: &LanesHome, ticket: &Ticket) -> Result<()> {
    timeline::record_by(home, &ticket.id, EventKind::HandoffRequested, "outputs missing", Some(&ticket.column))
}

pub fn record_stop(home: &LanesHome, ticket: &Ticket, reason: &str) -> Result<()> {
    timeline::record_by(home, &ticket.id, EventKind::AutoStopped, reason, Some(&ticket.column))
}

/// Why auto handoff stopped for the ticket in its current column, if it has since it arrived.
pub fn stop_reason(home: &LanesHome, ticket: &Ticket) -> Option<String> {
    let arrived = ticket.history.iter().rev().find(|m| m.to == ticket.column).map_or(0, |m| m.at);
    let events = timeline::read(home, &ticket.id);
    let stop = events.into_iter().rev().take_while(|e| e.at >= arrived).find(|e| e.kind == EventKind::AutoStopped)?;
    Some(stop.detail)
}

/// Tickets that arrived in an `auto_start` column since `previous` (each ticket's column then): moved there, or created
/// there. With no previous scan nothing has arrived, so opening the app doesn't start every waiting ticket.
pub fn arrivals(config: &BoardConfig, previous: Option<&HashMap<String, String>>, tickets: &[Ticket]) -> Vec<String> {
    let Some(previous) = previous else { return Vec::new() };
    let arrived = |ticket: &Ticket| previous.get(&ticket.id).is_none_or(|column| *column != ticket.column);
    let starts = |ticket: &Ticket| config.column(&ticket.column).is_some_and(|c| c.auto_start);
    tickets.iter().filter(|t| arrived(t) && starts(t)).map(|t| t.id.clone()).collect()
}

/// One line describing a column's automation for `lanes board`, or None when it has none.
pub fn describe(config: &BoardConfig, column: &ColumnDef) -> Option<String> {
    let mut parts = Vec::new();
    if column.auto_start {
        parts.push("auto_start".to_string());
    }
    if column.auto_handoff {
        let next = config.next_column(&column.id).map_or("(none)", |c| c.id.as_str());
        let routes: Vec<String> = column.route.iter().map(|(word, to)| format!("{word} → {to}")).collect();
        let routes = if routes.is_empty() { String::new() } else { format!(", route {}", routes.join(", ")) };
        parts.push(format!("auto_handoff → {next}{routes}, max_loops {}", column.max_loops()));
    }
    if let Some(message) = &column.message {
        parts.push(format!("message: {message}"));
    }
    (!parts.is_empty()).then(|| parts.join("  "))
}

/// Valid automation settings that won't work as intended on this board.
pub fn warnings(config: &BoardConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    let handoff_columns: Vec<&ColumnDef> = config.columns.iter().filter(|c| c.auto_handoff).collect();
    for kind in config.agent_choices() {
        let agent = crate::agent::get(kind);
        if !agent.capabilities().live_state && !handoff_columns.is_empty() {
            warnings.push(format!("{} reports no turn endings, so auto_handoff never moves its tickets on; move them by hand", agent.display_name()));
        }
    }
    if config.defaults.terminal == crate::config::TerminalMode::External && !handoff_columns.is_empty() {
        warnings.push("with terminal = \"external\", auto handoff can't ask a session for missing outputs, so it stops for you instead".into());
    }
    for column in &handoff_columns {
        if column.produces.iter().all(|a| a.ends_with('?')) {
            warnings.push(format!("column '{}' has auto_handoff but no required outputs, so every finished turn moves its ticket on", column.id));
        }
        if column.auto_start && column.permission_mode.is_none() {
            warnings.push(format!(
                "column '{}' runs unattended without a permission_mode, so any permission prompt stalls it until you answer (set one, or allow the tools it needs)",
                column.id
            ));
        }
    }
    warnings
}

/// The ticket's current stay in an automatic column, since its session was last started or resumed.
struct Visit<'a> {
    home: &'a LanesHome,
    config: &'a BoardConfig,
    ticket: &'a Ticket,
    column: &'a ColumnDef,
    since: u64,
}

impl Visit<'_> {
    /// Required outputs that don't exist, statuses not set this visit, or everything when nothing was written this visit.
    fn missing_outputs(&self) -> Result<Vec<String>> {
        let artifacts = ArtifactStore::new(self.home, self.config, &self.ticket.id);
        let required: Vec<&str> = self.column.produced().filter(|a| !a.optional).map(|a| a.name).collect();
        let mut missing = artifacts.missing(required.iter().copied())?;
        for name in required {
            if self.has_statuses(name) && self.fresh_status(name)?.is_none() && !missing.iter().any(|m| m == name) {
                missing.push(format!("{name} status"));
            }
        }
        if missing.is_empty() && !self.wrote_anything()? {
            missing.extend(self.column.produced().map(|a| a.name.to_string()));
        }
        Ok(missing)
    }

    fn chase(&self, missing: Vec<String>) -> Handoff {
        if self.nudged() {
            return Handoff::Stop { reason: format!("the session stopped without writing {}", missing.join(", ")) };
        }
        Handoff::Nudge { missing }
    }

    /// The column the first routed status sends the ticket to, else the next column; stops when the ticket keeps bouncing back.
    fn destination(&self) -> Result<Handoff> {
        let to = match self.routed_column()? {
            Some(to) => to,
            None => match self.config.next_column(&self.column.id) {
                Some(next) => next.id.clone(),
                None => return Ok(Handoff::Stop { reason: format!("{} has no next column", self.column.title()) }),
            },
        };
        let bounces = self.bounces();
        if self.is_backward(&self.column.id, &to) && bounces >= self.column.max_loops() {
            let reason = format!("sent back {bounces} times without a person stepping in");
            return Ok(Handoff::Stop { reason });
        }
        Ok(Handoff::Move { to })
    }

    fn routed_column(&self) -> Result<Option<String>> {
        for artifact in self.column.produced() {
            let Some(status) = self.fresh_status(artifact.name)? else { continue };
            let routed = self.column.route.iter().find(|(word, _)| word.eq_ignore_ascii_case(&status));
            if let Some((_, to)) = routed {
                return Ok(Some(to.clone()));
            }
        }
        Ok(None)
    }

    /// Automatic moves back to an earlier column since a person last moved the ticket.
    fn bounces(&self) -> u32 {
        let backward = self.ticket.auto_moves_since_manual().filter(|m| m.from.as_deref().is_some_and(|from| self.is_backward(from, &m.to)));
        backward.count() as u32
    }

    fn is_backward(&self, from: &str, to: &str) -> bool {
        matches!((self.config.column_index(from), self.config.column_index(to)), (Some(from), Some(to)) if to < from)
    }

    fn has_statuses(&self, name: &str) -> bool {
        self.config.artifacts.get(name).is_some_and(|def| !def.statuses.is_empty())
    }

    fn fresh_status(&self, name: &str) -> Result<Option<String>> {
        let status = StatusStore::new(self.home, self.config, &self.ticket.id).get(name)?;
        Ok(status.filter(|s| s.at >= self.since).map(|s| s.word))
    }

    fn wrote_anything(&self) -> Result<bool> {
        let produced: Vec<&str> = self.column.produced().map(|a| a.name).collect();
        let written = self.events_this_visit(EventKind::ArtifactWritten).any(|detail| produced.iter().any(|name| detail == *name));
        Ok(written || produced.iter().any(|name| self.fresh_status(name).is_ok_and(|s| s.is_some())))
    }

    fn nudged(&self) -> bool {
        self.events_this_visit(EventKind::HandoffRequested).next().is_some()
    }

    /// Details of this visit's timeline events of `kind` made by this column.
    fn events_this_visit(&self, kind: EventKind) -> impl Iterator<Item = String> {
        let column = self.column.id.clone();
        let since = self.since;
        timeline::read(self.home, &self.ticket.id)
            .into_iter()
            .filter(move |e| e.kind == kind && e.at >= since && e.by.as_deref().is_none_or(|by| by == column || by == timeline::USER))
            .map(|e| e.detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket::{SessionRecord, TicketStore};

    const BOARD: &str = r#"
[artifacts.branch]
type = "text"
[artifacts.notes]
type = "file"
statuses = ["OKAY", "NOT OKAY"]
[[columns]]
id = "dev"
cwd = "~"
produces = ["branch"]
[[columns]]
id = "review"
cwd = "~"
consumes = ["branch"]
produces = ["notes"]
auto_handoff = true
route = { "NOT OKAY" = "dev" }
max_loops = 2
[[columns]]
id = "qa"
cwd = "~"
"#;

    struct Fixture {
        _dir: tempfile::TempDir,
        home: LanesHome,
        config: BoardConfig,
        tickets: TicketStore,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        Fixture { config: BoardConfig::parse(BOARD).unwrap(), tickets: TicketStore::new(home.clone()), home, _dir: dir }
    }

    impl Fixture {
        fn ticket_in_review(&self, entered_at: u64) -> Ticket {
            let mut ticket = self.tickets.create(Some("T-1"), "t", "", "dev").unwrap();
            ticket.move_to("review");
            self.enter(&mut ticket, entered_at);
            ticket
        }

        fn enter(&self, ticket: &mut Ticket, at: u64) {
            let record = SessionRecord {
                id: uuid::Uuid::new_v4(),
                cwd: ".".into(),
                created_at: at,
                last_entered_at: at,
                input_hashes: Default::default(),
                agent: Default::default(),
                agent_session_id: None,
                column: None,
            };
            ticket.sessions.insert(ticket.column.clone(), record);
        }

        fn review_says(&self, word: &str) {
            ArtifactStore::new(&self.home, &self.config, "T-1").write_by("notes", "findings", Some("review")).unwrap();
            StatusStore::new(&self.home, &self.config, "T-1").set("notes", word, Some("review")).unwrap();
        }

        fn decide(&self, ticket: &Ticket) -> Option<Handoff> {
            decide(&self.home, &self.config, ticket).unwrap()
        }
    }

    #[test]
    fn tickets_moved_or_created_into_an_auto_start_column_arrive() {
        let config = BoardConfig::parse(&BOARD.replace("id = \"qa\"", "id = \"qa\"\nauto_start = true")).unwrap();
        let f = fixture();
        let ticket = |id: &str, column: &str| f.tickets.create(Some(id), "t", "", column).unwrap();
        let tickets = [ticket("MOVED", "qa"), ticket("STAYED", "qa"), ticket("CREATED", "qa"), ticket("ELSEWHERE", "review"), ticket("NEW-DEV", "dev")];
        let previous: HashMap<String, String> = [("MOVED", "review"), ("STAYED", "qa"), ("ELSEWHERE", "dev")].map(|(id, c)| (id.to_string(), c.to_string())).into();

        assert_eq!(arrivals(&config, Some(&previous), &tickets), ["MOVED", "CREATED"]);
        assert!(arrivals(&config, None, &tickets).is_empty(), "the first scan starts nothing");
    }

    #[test]
    fn describes_and_warns_about_automation() {
        let f = fixture();
        assert_eq!(describe(&f.config, f.config.column("dev").unwrap()), None);
        assert_eq!(describe(&f.config, f.config.column("review").unwrap()).as_deref(), Some("auto_handoff → qa, route NOT OKAY → dev, max_loops 2"));
        assert!(warnings(&f.config).is_empty(), "{:?}", warnings(&f.config));

        let risky = BOARD
            .replace("auto_handoff = true", "auto_handoff = true\nauto_start = true\nmessage = \"/review\"")
            .replace("produces = [\"notes\"]", "produces = [\"notes?\"]");
        let risky = BoardConfig::parse(&format!("[defaults]\nterminal = \"external\"\nagents = [\"opencode\"]\n{risky}")).unwrap();
        assert_eq!(
            describe(&risky, risky.column("review").unwrap()).as_deref(),
            Some("auto_start  auto_handoff → qa, route NOT OKAY → dev, max_loops 2  message: /review")
        );
        let found = warnings(&risky).join("\n");
        for expected in ["OpenCode reports no turn endings", "can't ask a session for missing outputs", "no required outputs", "without a permission_mode"] {
            assert!(found.contains(expected), "{expected}: {found}");
        }
    }

    #[test]
    fn the_stop_reason_lasts_until_the_ticket_moves() {
        let f = fixture();
        let mut ticket = f.ticket_in_review(0);
        assert_eq!(stop_reason(&f.home, &ticket), None);
        record_stop(&f.home, &ticket, "sent back 2 times").unwrap();
        assert_eq!(stop_reason(&f.home, &ticket).as_deref(), Some("sent back 2 times"));
        ticket.history.last_mut().unwrap().at = u64::MAX;
        assert_eq!(stop_reason(&f.home, &ticket), None, "a later arrival clears it");
    }

    #[test]
    fn manual_columns_are_left_alone() {
        let f = fixture();
        let mut ticket = f.tickets.create(Some("T-1"), "t", "", "dev").unwrap();
        f.enter(&mut ticket, 0);
        assert_eq!(f.decide(&ticket), None);
        ticket.move_to("review");
        assert_eq!(f.decide(&ticket), None, "no session in review yet");
    }

    #[test]
    fn nudges_once_for_missing_outputs_then_stops() {
        let f = fixture();
        let ticket = f.ticket_in_review(0);
        assert_eq!(f.decide(&ticket), Some(Handoff::Nudge { missing: vec!["notes".into()] }));
        record_nudge(&f.home, &ticket).unwrap();
        let Some(Handoff::Stop { reason }) = f.decide(&ticket) else { panic!("expected a stop") };
        assert_eq!(reason, "the session stopped without writing notes");
    }

    #[test]
    fn a_status_must_be_set_this_visit() {
        let f = fixture();
        let ticket = f.ticket_in_review(0);
        ArtifactStore::new(&f.home, &f.config, "T-1").write("notes", "findings").unwrap();
        assert_eq!(f.decide(&ticket), Some(Handoff::Nudge { missing: vec!["notes status".into()] }));

        f.review_says("OKAY");
        let mut later = ticket.clone();
        later.sessions.get_mut("review").unwrap().last_entered_at = u64::MAX;
        assert_eq!(f.decide(&later), Some(Handoff::Nudge { missing: vec!["notes status".into()] }), "last visit's status doesn't count");
    }

    #[test]
    fn moves_to_the_next_column_or_where_the_status_routes() {
        let f = fixture();
        let ticket = f.ticket_in_review(0);
        f.review_says("okay");
        assert_eq!(f.decide(&ticket), Some(Handoff::Move { to: "qa".into() }));
        f.review_says("NOT OKAY");
        assert_eq!(f.decide(&ticket), Some(Handoff::Move { to: "dev".into() }));
    }

    #[test]
    fn stops_sending_a_ticket_back_after_max_loops_until_a_person_moves_it() {
        let f = fixture();
        let mut ticket = f.ticket_in_review(0);
        f.review_says("NOT OKAY");
        for _ in 0..2 {
            ticket.auto_move_to("dev");
            ticket.auto_move_to("review");
        }
        let Some(Handoff::Stop { reason }) = f.decide(&ticket) else { panic!("expected a stop") };
        assert_eq!(reason, "sent back 2 times without a person stepping in");

        ticket.move_to("dev");
        ticket.move_to("review");
        assert_eq!(f.decide(&ticket), Some(Handoff::Move { to: "dev".into() }));
    }
}
