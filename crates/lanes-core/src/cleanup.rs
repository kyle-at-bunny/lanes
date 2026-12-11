use std::path::PathBuf;

use anyhow::Result;
use uuid::Uuid;

use crate::actions::{self, ActionOutcome, PreparedAction};
use crate::config::{ActionDef, BoardConfig};
use crate::paths::LanesHome;
use crate::sessions;
use crate::ticket::{Ticket, TicketStore};
use crate::timeline::{self, EventKind};
use crate::worktrees::{self, Worktree};

/// Everything cleanup will touch, computed up front so the user can confirm it.
#[derive(Debug, Clone)]
pub struct CleanupPlan {
    pub ticket_id: String,
    pub session_ids: Vec<Uuid>,
    /// Who keeps the conversations Lanes leaves behind, e.g. "Claude".
    pub agent_names: String,
    pub state_files: Vec<PathBuf>,
    pub commands: Vec<PreparedAction>,
    /// Git worktrees the ticket's sessions created that still exist, removed after `commands` run.
    pub worktrees: Vec<Worktree>,
}

#[derive(Debug, Clone, Default)]
pub struct CleanupReport {
    pub removed_files: usize,
    pub command_results: Vec<(String, ActionOutcome)>,
}

impl CleanupReport {
    pub fn failures(&self) -> impl Iterator<Item = &(String, ActionOutcome)> {
        self.command_results.iter().filter(|(_, outcome)| !outcome.success)
    }
}

pub fn plan(home: &LanesHome, config: &BoardConfig, ticket: &Ticket) -> Result<CleanupPlan> {
    let session_ids: Vec<Uuid> = ticket.sessions.values().map(|r| r.id).collect();
    let state_files = session_ids.iter().flat_map(|id| sessions::state_files(home, id)).filter(|p| p.exists()).collect();
    let agent_names = crate::agent::names(ticket.agents());
    let worktrees = worktrees::recorded(home, &ticket.id).into_iter().filter(|w| w.path.is_dir()).collect();
    Ok(CleanupPlan { ticket_id: ticket.id.clone(), session_ids, agent_names, state_files, commands: cleanup_commands(home, config, ticket)?, worktrees })
}

/// Runs cleanup after the caller has stopped the ticket's processes, then archives the ticket.
pub fn execute(home: &LanesHome, plan: &CleanupPlan) -> Result<CleanupReport> {
    let mut report = CleanupReport::default();
    for command in &plan.commands {
        let outcome = actions::run(command).unwrap_or_else(|err| ActionOutcome { success: false, output: format!("{err:#}") });
        timeline::record(home, &plan.ticket_id, EventKind::CleanupRun, format!("{} ({})", command.label, if outcome.success { "ok" } else { "failed" }))?;
        report.command_results.push((command.label.clone(), outcome));
    }
    remove_worktrees(home, plan, &mut report)?;
    for file in &plan.state_files {
        if std::fs::remove_file(file).is_ok() {
            report.removed_files += 1;
        }
    }
    TicketStore::new(home.clone()).archive(&plan.ticket_id)?;
    Ok(report)
}

/// Skips worktrees a column's cleanup command already removed; git refuses ones with uncommitted changes, which are
/// reported. A removed worktree's branch goes too once main or master has all of its work.
fn remove_worktrees(home: &LanesHome, plan: &CleanupPlan, report: &mut CleanupReport) -> Result<()> {
    for worktree in plan.worktrees.iter().filter(|w| w.path.is_dir()) {
        let removed = record(home, plan, report, format!("Remove worktree {}", worktree.path.display()), worktrees::remove(worktree))?;
        if removed {
            delete_merged_branch(home, plan, report, worktree)?;
        }
    }
    Ok(())
}

fn delete_merged_branch(home: &LanesHome, plan: &CleanupPlan, report: &mut CleanupReport, worktree: &Worktree) -> Result<()> {
    let branch = worktree.branch.as_deref().unwrap_or_default();
    match worktrees::delete_branch_if_merged(worktree) {
        Ok(None) => Ok(()),
        result => record(home, plan, report, format!("Delete merged branch {branch}"), result.map(|_| String::new())).map(drop),
    }
}

/// Adds a step's outcome to the report and the ticket's timeline, returning whether it succeeded.
fn record(home: &LanesHome, plan: &CleanupPlan, report: &mut CleanupReport, label: String, result: Result<String>) -> Result<bool> {
    let outcome = match result {
        Ok(output) => ActionOutcome { success: true, output },
        Err(err) => ActionOutcome { success: false, output: format!("{err:#}") },
    };
    timeline::record(home, &plan.ticket_id, EventKind::CleanupRun, format!("{label} ({})", if outcome.success { "ok" } else { "failed" }))?;
    let success = outcome.success;
    report.command_results.push((label, outcome));
    Ok(success)
}

/// One cleanup command per column the ticket had a session in, run in that session's folder; columns sharing a
/// session through a `session_group` run the same command once.
fn cleanup_commands(home: &LanesHome, config: &BoardConfig, ticket: &Ticket) -> Result<Vec<PreparedAction>> {
    let mut commands = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for column in &config.columns {
        let (Some(command), Some(record)) = (&column.cleanup, config.session_of(ticket, &column.id)) else { continue };
        if !seen.insert((record.id, command.clone())) {
            continue;
        }
        let action = ActionDef { label: format!("{} cleanup", column.title()), command: command.clone(), cwd: Some(record.cwd.to_string_lossy().into_owned()) };
        let mut as_column = ticket.clone();
        as_column.column = column.id.clone();
        commands.push(actions::prepare(home, config, &as_column, &action)?);
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::portable;
    use crate::session::SessionLauncher;
    use std::path::Path;

    #[test]
    fn plans_and_executes_cleanup_then_archives() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        let cwd = portable(dir.path());
        let config = BoardConfig::parse(&format!(
            r#"
[defaults]
claude_path = "claude"
[[columns]]
id = "dev"
cwd = "{cwd}"
cleanup = "echo cleaning {{{{ ticket.id }}}}"
[[columns]]
id = "done"
"#
        ))
        .unwrap();
        let store = TicketStore::new(home.clone());
        let mut ticket = store.create(Some("T-5"), "t", "", "dev").unwrap();
        let spec = SessionLauncher { home: &home, config: &config, lanes_exe: Path::new("lanes") }.prepare(&mut ticket, "dev").unwrap();
        store.save(&ticket).unwrap();
        assert!(home.session_settings_file(&spec.session_id).exists());

        let plan = plan(&home, &config, &ticket).unwrap();
        assert_eq!(plan.session_ids, [spec.session_id]);
        assert_eq!(plan.state_files.len(), 1);
        assert_eq!(plan.commands[0].command, "echo cleaning T-5");

        let report = execute(&home, &plan).unwrap();
        assert_eq!(report.removed_files, 1);
        assert_eq!(report.failures().count(), 0);
        assert_eq!(report.command_results[0].1.output.trim(), "cleaning T-5");
        assert!(!home.session_settings_file(&spec.session_id).exists());
        assert!(store.list().unwrap().is_empty());
        assert_eq!(store.list_archived().unwrap()[0].id, "T-5");
    }

    #[test]
    fn removes_worktrees_the_tickets_sessions_created() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap().status.success(), "git {args:?}");
        git(&["init", "-q"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        git(&["worktree", "add", "-q", "../clean", "-b", "clean"]);
        git(&["worktree", "add", "-q", "../dirty", "-b", "dirty"]);
        std::fs::write(dir.path().join("dirty").join("wip.txt"), "unsaved").unwrap();

        let home = LanesHome::new(dir.path().join("board"));
        let config = BoardConfig::parse("[[columns]]\nid = \"dev\"\n").unwrap();
        let ticket = TicketStore::new(home.clone()).create(Some("T-6"), "t", "", "dev").unwrap();
        let command = "git worktree add ../clean -b clean && git worktree add ../dirty -b dirty && git worktree add ../gone -b gone";
        worktrees::record_from_command(&home, "T-6", Some("dev"), command, &repo).unwrap();

        let plan = plan(&home, &config, &ticket).unwrap();
        assert_eq!(plan.worktrees.iter().map(|w| w.branch.as_deref().unwrap()).collect::<Vec<_>>(), ["clean", "dirty"]);
        let report = execute(&home, &plan).unwrap();
        assert!(!dir.path().join("clean").exists());
        assert!(dir.path().join("dirty").join("wip.txt").exists(), "uncommitted work is never removed");
        assert_eq!(report.failures().count(), 1);
        assert!(report.command_results.iter().any(|(label, o)| label == "Delete merged branch clean" && o.success), "nothing on clean is unmerged");
        git(&["rev-parse", "--verify", "-q", "refs/heads/dirty"]);
    }
}
