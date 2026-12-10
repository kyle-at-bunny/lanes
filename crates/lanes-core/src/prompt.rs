use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use minijinja::{Environment, context};

use crate::artifacts::ArtifactStore;
use crate::config::{ArtifactRef, ArtifactType, BoardConfig, ColumnDef};
use crate::paths::{LanesHome, portable};
use crate::session::lanes_command;
use crate::spend;
use crate::ticket::Ticket;

const DEFAULT_REENTRY: &str = "Ticket {{ ticket.id }} is back in the {{ column.title }} stage{% if from %} (returned from {{ from }}){% endif %}. \
These inputs changed since you last worked on it: {{ changed | join(', ') }}. Re-read them and carry on with the user.";

pub struct PromptBuilder<'a> {
    pub home: &'a LanesHome,
    pub config: &'a BoardConfig,
    pub ticket: &'a Ticket,
    pub column: &'a ColumnDef,
    pub lanes_exe: &'a Path,
}

impl PromptBuilder<'_> {
    pub fn system_prompt(&self) -> Result<String> {
        let mut prompt = self.render_column_prompt()?;
        prompt.push_str(&self.local_only_rule());
        prompt.push_str("\n\n");
        prompt.push_str(&self.outputs_section()?);
        Ok(prompt)
    }

    /// The system prompt for `start = "wait"`: the ticket brief is context, and the user sends the first message.
    pub fn system_prompt_with_brief(&self) -> Result<String> {
        self.system_prompt_with_brief_intro("This is the ticket you are working on. The user will tell you what to do first, so wait for their message.")
    }

    /// The system prompt for a column with a `message`: the brief is context, and that message says what to do.
    pub fn system_prompt_with_brief_for_message(&self) -> Result<String> {
        self.system_prompt_with_brief_intro("This is the ticket you are working on. The first message tells you what to do with it.")
    }

    /// The column's `message` template, rendered for this ticket.
    pub fn message(&self) -> Result<Option<String>> {
        self.column.message.as_deref().map(|template| self.render(template, None, &[])).transpose()
    }

    /// The message an automatic column sends a resumed session whose inputs didn't change: its `message` again, else a nudge to carry on.
    pub fn unchanged_reentry(&self, from: Option<&str>) -> Result<String> {
        if let Some(message) = self.message()? {
            return Ok(message);
        }
        let returned = from.map(|from| format!(" (returned from {from})")).unwrap_or_default();
        Ok(format!(
            "Ticket {} is back in the {} stage{returned}. Do this stage's work again on the current state of the ticket, then update the stage outputs.",
            self.ticket.id,
            self.column.title()
        ))
    }

    fn system_prompt_with_brief_intro(&self, intro: &str) -> Result<String> {
        let mut prompt = self.render_column_prompt()?;
        prompt.push_str(&self.local_only_rule());
        let _ = write!(prompt, "\n\n## Ticket brief\n{intro}\n\n");
        prompt.push_str(&self.kickoff()?);
        prompt.push_str("\n\n");
        prompt.push_str(&self.outputs_section()?);
        Ok(prompt)
    }

    /// Lanes is a private, local tool, so nothing about it may reach code or anything other people see.
    fn local_only_rule(&self) -> String {
        let instead = match &self.ticket.link {
            Some(link) => format!(" Where an id is wanted, use the work item key {} instead.", link.key),
            None => String::new(),
        };
        format!(
            "\n\n## Keep Lanes out of the work\n\
             Lanes, the kanban board running this session, is a private tool on the user's machine; nothing about it means anything to anyone else. \
             Never let any of it into code, comments, branch names, commit messages, PR titles or descriptions, review replies, issue trackers, \
             chat messages or anything else that leaves this machine: not the ticket id `{}`, nor column or stage names, artifact names or contents \
             as such, board paths, `lanes` commands, or that the work came from Lanes at all. Write those things as if this session were an ordinary one.{instead}",
            self.ticket.id
        )
    }

    /// The ticket brief: title, tracker link, description and inputs from earlier stages.
    pub fn kickoff(&self) -> Result<String> {
        let mut text = format!("# Ticket {}: {}\n\n", self.ticket.id, self.ticket.title);
        if let Some(link) = &self.ticket.link {
            let _ = write!(text, "Work item {}: {}\n\n", link.key, link.url);
        }
        if !self.ticket.description.is_empty() {
            let _ = write!(text, "{}\n\n", self.ticket.description);
        }
        let inputs: Vec<_> = self.column.consumed().collect();
        if !inputs.is_empty() {
            text.push_str("## Inputs from earlier stages\n\n");
            text.push_str(&self.inputs_section(&inputs)?);
        }
        if let Some(summary) = self.previous_session_summary() {
            let _ = write!(
                text,
                "## Summary from this stage's previous session\n\nAn earlier session worked on this stage and handed over with this summary. Continue from it.\n\n{}\n",
                summary.trim()
            );
        }
        Ok(text)
    }

    /// Asks a session to hand over to a fresh one by writing a self-contained summary.
    pub fn fresh_handoff(&self) -> String {
        let path = portable(&spend::summary_path(self.home, &self.ticket.id, &self.column.id));
        format!(
            "This conversation has grown large, so the {} stage will continue in a fresh session that starts from your summary instead of this transcript. \
             Write the summary as a markdown file at `{path}`: what is done, decisions and why, the current state of the work, open questions, \
             and the exact next steps with the files involved. Write any stage outputs that are ready too. Then tell me the summary is written.",
            self.column.title()
        )
    }

    fn previous_session_summary(&self) -> Option<String> {
        std::fs::read_to_string(spend::summary_path(self.home, &self.ticket.id, &self.column.id)).ok().filter(|s| !s.trim().is_empty())
    }

    pub fn reentry(&self, from: Option<&str>, changed: &[String]) -> Result<String> {
        let template = self.column.reentry.as_deref().unwrap_or(DEFAULT_REENTRY);
        let mut text = self.render(template, Some(from), changed)?;
        let refs: Vec<_> = changed.iter().map(|name| ArtifactRef { name, optional: true }).collect();
        text.push_str("\n\n");
        text.push_str(&self.inputs_section(&refs)?);
        Ok(text)
    }

    /// For a session shared by a `session_group`, entered from another column of the group: this stage's
    /// instructions and outputs (the system prompt still holds the first stage's), changed inputs, then its `message`.
    pub fn stage_change(&self, previous_stage: &str, from: Option<&str>, changed: &[String]) -> Result<String> {
        let returned = from.map(|from| format!(" (from {from})")).unwrap_or_default();
        let mut text = format!(
            "Ticket {} has moved to the {} stage{returned}. This conversation continues from the {previous_stage} stage; from now on, follow this stage's instructions instead.\n\n",
            self.ticket.id,
            self.column.title()
        );
        let instructions = self.system_prompt()?;
        if !instructions.trim().is_empty() {
            let _ = write!(text, "## {} stage instructions\n\n{}\n\n", self.column.title(), instructions.trim());
        }
        if !changed.is_empty() {
            let refs: Vec<_> = changed.iter().map(|name| ArtifactRef { name, optional: true }).collect();
            let _ = write!(text, "These inputs changed since you last worked on the ticket: {}.\n\n{}", changed.join(", "), self.inputs_section(&refs)?);
        }
        if let Some(message) = self.message()? {
            let _ = writeln!(text, "{message}");
        }
        Ok(text.trim_end().to_string())
    }

    pub fn handoff(&self) -> Result<String> {
        let template =
            self.column.handoff.as_deref().unwrap_or("Please wrap up this stage now: write every stage output listed in your instructions, then tell me they are ready.");
        self.render(template, None, &[])
    }

    fn render_column_prompt(&self) -> Result<String> {
        let Some(relative) = &self.column.prompt else {
            return Ok(String::new());
        };
        let path = self.home.resolve(relative);
        let template = std::fs::read_to_string(&path).with_context(|| format!("reading prompt {}", path.display()))?;
        self.render(&template, None, &[])
    }

    fn render(&self, template: &str, from: Option<Option<&str>>, changed: &[String]) -> Result<String> {
        let env = Environment::new();
        let ctx = context! {
            ticket => context! {
                id => &self.ticket.id,
                title => &self.ticket.title,
                description => &self.ticket.description,
                link_key => self.ticket.link.as_ref().map(|l| l.key.as_str()),
                link_url => self.ticket.link.as_ref().map(|l| l.url.as_str()),
                jira_key => self.ticket.link.as_ref().map(|l| l.key.as_str()),
                jira_url => self.ticket.link.as_ref().map(|l| l.url.as_str()),
            },
            column => context! { id => &self.column.id, title => self.column.title() },
            from => from.flatten(),
            changed => changed.to_vec(),
            artifacts => crate::actions::artifact_values(self.home, self.config, &self.ticket.id)?,
        };
        env.render_str(template, ctx).context("rendering prompt template")
    }

    fn inputs_section(&self, refs: &[ArtifactRef<'_>]) -> Result<String> {
        let store = ArtifactStore::new(self.home, self.config, &self.ticket.id);
        let mut text = String::new();
        for artifact in refs {
            let def = store.def(artifact.name)?;
            let content = store.read(artifact.name)?;
            match (content, def.kind) {
                (None, _) if artifact.optional => {}
                (None, _) => {
                    let _ = writeln!(text, "<artifact name=\"{}\" status=\"missing\">{}</artifact>\n", artifact.name, def.description);
                }
                (Some(_), ArtifactType::Html) => {
                    let path = portable(&store.file_path(artifact.name, def));
                    let _ = writeln!(text, "<artifact name=\"{}\" path=\"{path}\">{} (an HTML page; read the file)</artifact>\n", artifact.name, def.description);
                }
                (Some(_), ArtifactType::File) if !def.inline => {
                    let path = portable(&store.file_path(artifact.name, def));
                    let _ = writeln!(text, "<artifact name=\"{}\" path=\"{path}\">{} (read the file)</artifact>\n", artifact.name, def.description);
                }
                (Some(content), _) => {
                    let _ = writeln!(text, "<artifact name=\"{}\" description=\"{}\">\n{}\n</artifact>\n", artifact.name, def.description, content.trim());
                }
            }
        }
        Ok(text)
    }

    fn outputs_section(&self) -> Result<String> {
        let produced: Vec<_> = self.column.produced().collect();
        if produced.is_empty() {
            return Ok(String::new());
        }
        let store = ArtifactStore::new(self.home, self.config, &self.ticket.id);
        let lanes = format!("{} artifact set --ticket {}", lanes_command(self.lanes_exe, self.home), self.ticket.id);
        let mut text = String::from(
            "## Stage outputs\nThis ticket is tracked on a kanban board. Later stages see ONLY these artifacts, not this conversation, so make them self-contained. Before this stage is finished, produce:\n",
        );
        for artifact in produced {
            let def = store.def(artifact.name)?;
            let _ = writeln!(text, "- `{}`: {}", artifact.name, def.description);
            match def.kind {
                ArtifactType::File => {
                    let _ = writeln!(text, "  Write it as a markdown file at `{}`.", portable(&store.file_path(artifact.name, def)));
                }
                ArtifactType::Html => {
                    let _ = writeln!(
                        text,
                        "  Write it as a single self-contained HTML page at `{}` (inline CSS and scripts, no local assets); the user opens it in their browser.",
                        portable(&store.file_path(artifact.name, def))
                    );
                }
                ArtifactType::Text => {
                    let _ = writeln!(text, "  Save it by running `{lanes} {} \"<value>\"` (pipe multi-line values to `{lanes} {} -`).", artifact.name, artifact.name);
                }
            }
            if !def.statuses.is_empty() {
                let status = format!("{} artifact status --ticket {} {}", lanes_command(self.lanes_exe, self.home), self.ticket.id, artifact.name);
                let _ = writeln!(text, "  Then set its one-word status, one of {}: `{status} <STATUS>`. Update it if the outcome changes.", def.statuses.join(", "));
            }
        }
        text.push_str(match self.column.auto_handoff {
            true => "When your turn ends with these written, the ticket moves on to the next stage by itself, so write them before you finish.\n",
            false => "The user decides when the ticket moves on; tell them when the outputs are ready.\n",
        });
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket::TicketStore;

    const BOARD: &str = r#"
[artifacts.plan]
type = "file"
inline = true
description = "the plan"
[artifacts.spec]
type = "file"
description = "a long spec"
[artifacts.branch]
type = "text"
description = "branch name"
statuses = ["MERGED", "OPEN", "NO PR"]
[artifacts.notes]
type = "file"
description = "review notes"
[artifacts.mockup]
type = "html"
inline = true
description = "a clickable mockup"
[[columns]]
id = "plan"
cwd = "."
prompt = "prompts/plan.md"
produces = ["plan", "branch", "mockup"]
[[columns]]
id = "dev"
cwd = "."
consumes = ["plan", "spec", "branch", "notes?", "mockup?"]
"#;

    fn fixture() -> (tempfile::TempDir, LanesHome, BoardConfig, Ticket) {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        std::fs::create_dir_all(dir.path().join("prompts")).unwrap();
        std::fs::write(dir.path().join("prompts/plan.md"), "Plan {{ ticket.id }} in {{ column.title }}").unwrap();
        let config = BoardConfig::parse(BOARD).unwrap();
        let ticket = TicketStore::new(home.clone()).create(Some("T-9"), "Fix it", "Details here", "plan").unwrap();
        (dir, home, config, ticket)
    }

    #[test]
    fn system_prompt_renders_template_and_outputs() {
        let (_dir, home, config, ticket) = fixture();
        let builder = PromptBuilder { home: &home, config: &config, ticket: &ticket, column: config.column("plan").unwrap(), lanes_exe: Path::new("C:/bin/lanes.exe") };
        let prompt = builder.system_prompt().unwrap();
        assert!(prompt.starts_with("Plan T-9 in plan"));
        assert!(prompt.contains("artifacts/plan.md"));
        assert!(prompt.contains("C:/bin/lanes.exe --home"));
        assert!(prompt.contains("artifact set --ticket T-9 branch"));
        assert!(prompt.contains("one of MERGED, OPEN, NO PR: `C:/bin/lanes.exe"));
        assert!(prompt.contains("artifact status --ticket T-9 branch <STATUS>`"));
        assert_eq!(prompt.matches("artifact status").count(), 1, "only artifacts with statuses get the instruction");
    }

    #[test]
    fn system_prompt_with_brief_holds_ticket_and_inputs() {
        let (_dir, home, config, ticket) = fixture();
        ArtifactStore::new(&home, &config, "T-9").write("plan", "Step one").unwrap();
        let builder = PromptBuilder { home: &home, config: &config, ticket: &ticket, column: config.column("dev").unwrap(), lanes_exe: Path::new("lanes") };
        let prompt = builder.system_prompt_with_brief().unwrap();
        assert!(prompt.contains("## Ticket brief"));
        assert!(prompt.contains("# Ticket T-9: Fix it"));
        assert!(prompt.contains("Details here"));
        assert!(prompt.contains("Step one"));
        assert!(!builder.system_prompt().unwrap().contains("Details here"));
    }

    #[test]
    fn every_system_prompt_keeps_lanes_out_of_the_work() {
        let (_dir, home, config, ticket) = fixture();
        let builder = PromptBuilder { home: &home, config: &config, ticket: &ticket, column: config.column("dev").unwrap(), lanes_exe: Path::new("lanes") };
        for prompt in [builder.system_prompt().unwrap(), builder.system_prompt_with_brief().unwrap(), builder.system_prompt_with_brief_for_message().unwrap()] {
            assert!(prompt.contains("## Keep Lanes out of the work"), "{prompt}");
            assert!(prompt.contains("not the ticket id `T-9`"), "{prompt}");
            assert!(!prompt.contains("work item key"), "no key to suggest without a link");
        }
        let linked = Ticket { link: Some(crate::link::TicketLink { key: "CORE-12".into(), url: "https://example.com/CORE-12".into() }), ..ticket.clone() };
        let prompt = PromptBuilder { ticket: &linked, ..builder }.system_prompt().unwrap();
        assert!(prompt.contains("use the work item key CORE-12 instead"), "{prompt}");
    }

    #[test]
    fn html_artifacts_are_written_as_pages_and_passed_by_path() {
        let (_dir, home, config, ticket) = fixture();
        let plan = PromptBuilder { home: &home, config: &config, ticket: &ticket, column: config.column("plan").unwrap(), lanes_exe: Path::new("lanes") };
        let outputs = plan.system_prompt().unwrap();
        assert!(outputs.contains("self-contained HTML page at `"), "{outputs}");
        assert!(outputs.contains("artifacts/mockup.html`"), "{outputs}");

        ArtifactStore::new(&home, &config, "T-9").write("mockup", "<html><body>big page</body></html>").unwrap();
        let dev = PromptBuilder { column: config.column("dev").unwrap(), ..plan };
        let kickoff = dev.kickoff().unwrap();
        assert!(kickoff.contains("mockup.html\">a clickable mockup (an HTML page; read the file)"), "{kickoff}");
        assert!(!kickoff.contains("big page"), "inline is ignored for HTML");
    }

    #[test]
    fn kickoff_inlines_links_and_flags_missing() {
        let (_dir, home, config, ticket) = fixture();
        let store = ArtifactStore::new(&home, &config, "T-9");
        store.write("plan", "Step one").unwrap();
        store.write("spec", "huge").unwrap();
        let builder = PromptBuilder { home: &home, config: &config, ticket: &ticket, column: config.column("dev").unwrap(), lanes_exe: Path::new("lanes") };
        let kickoff = builder.kickoff().unwrap();
        assert!(kickoff.contains("# Ticket T-9: Fix it"));
        assert!(!kickoff.contains("Work item"));

        let mut linked = ticket.clone();
        linked.link = Some(crate::link::TicketLink { key: "PROJ-1".into(), url: "https://x/browse/PROJ-1".into() });
        let linked_builder = PromptBuilder { ticket: &linked, ..builder };
        assert!(linked_builder.kickoff().unwrap().contains("# Ticket T-9: Fix it\n\nWork item PROJ-1: https://x/browse/PROJ-1\n\n"));
        assert!(kickoff.contains("Step one"));
        assert!(kickoff.contains("spec.md\">a long spec (read the file)"));
        assert!(kickoff.contains("name=\"branch\" status=\"missing\""));
        assert!(!kickoff.contains("notes"));
    }

    #[test]
    fn reentry_lists_changed_inputs() {
        let (_dir, home, config, ticket) = fixture();
        ArtifactStore::new(&home, &config, "T-9").write("notes", "fix the bug").unwrap();
        let builder = PromptBuilder { home: &home, config: &config, ticket: &ticket, column: config.column("dev").unwrap(), lanes_exe: Path::new("lanes") };
        let text = builder.reentry(Some("review"), &["notes".into()]).unwrap();
        assert!(text.contains("returned from review"));
        assert!(text.contains("changed since you last worked on it: notes"));
        assert!(text.contains("artifacts/notes.md\">review notes (read the file)"));
    }
}
