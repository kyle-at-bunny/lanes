//! One-word statuses for artifacts (e.g. PASSED / FAILED), picked by the producing stage from the artifact's
//! `statuses` list and shown together in a ticket's Status summary.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::BoardConfig;
use crate::paths::{LanesHome, now_unix, write_atomic};
use crate::timeline::{self, EventKind};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ArtifactStatus {
    pub word: String,
    pub at: u64,
    /// The column whose session set it, or `timeline::USER`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// How a status word reads at a glance, for colouring it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
    Neutral,
}

/// One row of a ticket's Status summary: an artifact that has statuses, in board column order.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusLine {
    pub artifact: String,
    /// What the row is called: the artifact's `label`, else the producing stage when it has only this one status, else "stage · artifact".
    pub label: String,
    /// The title of the column that produces it, when one does.
    pub stage: Option<String>,
    pub status: Option<ArtifactStatus>,
    /// How the current status reads; neutral when none is set.
    pub tone: Tone,
}

pub struct StatusStore<'a> {
    home: &'a LanesHome,
    config: &'a BoardConfig,
    ticket_id: &'a str,
}

impl<'a> StatusStore<'a> {
    pub fn new(home: &'a LanesHome, config: &'a BoardConfig, ticket_id: &'a str) -> Self {
        Self { home, config, ticket_id }
    }

    pub fn get(&self, artifact: &str) -> Result<Option<ArtifactStatus>> {
        Ok(self.read_all()?.remove(artifact))
    }

    /// Sets the artifact's status to one of its configured words (any case); returns the word as configured.
    pub fn set(&self, artifact: &str, word: &str, by: Option<&str>) -> Result<String> {
        let word = self.allowed_word(artifact, word)?;
        if !self.home.ticket_file(self.ticket_id).exists() {
            bail!("ticket '{}' does not exist", self.ticket_id);
        }
        let mut all = self.read_all()?;
        all.insert(artifact.to_string(), ArtifactStatus { word: word.clone(), at: now_unix(), by: by.map(str::to_string) });
        write_atomic(&self.file(), toml::to_string_pretty(&all)?.as_bytes())?;
        timeline::record_by(self.home, self.ticket_id, EventKind::ArtifactWritten, format!("{artifact}: {word}"), by)?;
        Ok(word)
    }

    /// Every artifact with statuses that matters to the ticket's `column`, ordered by the first column that produces it.
    pub fn summary(&self, column: &str) -> Result<Vec<StatusLine>> {
        let mut all = self.read_all()?;
        let mut lines: Vec<(usize, StatusLine)> = self
            .config
            .artifacts
            .iter()
            .filter(|(name, def)| !def.statuses.is_empty() && self.config.is_relevant_artifact(column, name))
            .map(|(name, def)| {
                let producer = self.config.columns.iter().enumerate().find(|(_, c)| c.produced().any(|a| a.name == name.as_str()));
                let stage = producer.map(|(_, c)| c.title().to_string());
                let label = def.label.clone().unwrap_or_else(|| self.label(name, producer.map(|(_, c)| c)));
                let status = all.remove(name);
                let tone = status.as_ref().map_or(Tone::Neutral, |s| tone_for(def, &s.word));
                (producer.map_or(usize::MAX, |(i, _)| i), StatusLine { artifact: name.clone(), label, stage, status, tone })
            })
            .collect();
        lines.sort_by_key(|(order, line)| (*order, line.artifact.clone()));
        Ok(lines.into_iter().map(|(_, line)| line).collect())
    }

    fn label(&self, artifact: &str, producer: Option<&crate::config::ColumnDef>) -> String {
        let Some(column) = producer else { return artifact.to_string() };
        let with_statuses = column.produced().filter(|a| self.config.artifacts.get(a.name).is_some_and(|def| !def.statuses.is_empty())).count();
        if with_statuses == 1 { column.title().to_string() } else { format!("{} · {artifact}", column.title()) }
    }

    fn allowed_word(&self, artifact: &str, word: &str) -> Result<String> {
        let def = self.config.artifacts.get(artifact).with_context(|| format!("unknown artifact '{artifact}'"))?;
        if def.statuses.is_empty() {
            bail!("artifact '{artifact}' has no statuses; add `statuses = [...]` to [artifacts.{artifact}]");
        }
        let found = def.statuses.iter().find(|allowed| allowed.eq_ignore_ascii_case(word.trim()));
        found.cloned().with_context(|| format!("'{}' isn't a status of '{artifact}'; use one of {}", word.trim(), def.statuses.join(", ")))
    }

    fn read_all(&self) -> Result<BTreeMap<String, ArtifactStatus>> {
        let path = self.file();
        if !path.exists() {
            return Ok(BTreeMap::new());
        }
        toml::from_str(&std::fs::read_to_string(&path)?).with_context(|| format!("parsing {}", path.display()))
    }

    fn file(&self) -> std::path::PathBuf {
        self.home.ticket_dir(self.ticket_id).join("status.toml")
    }
}

/// The artifact's own `good` / `bad` lists decide first; words they don't name fall back to the built-in list.
pub fn tone_for(def: &crate::config::ArtifactDef, word: &str) -> Tone {
    let listed = |list: &[String]| list.iter().any(|w| w.trim().eq_ignore_ascii_case(word.trim()));
    match () {
        _ if listed(&def.good) => Tone::Good,
        _ if listed(&def.bad) => Tone::Bad,
        _ => tone(word),
    }
}

/// A colour hint from common words; anything else is neutral.
pub fn tone(word: &str) -> Tone {
    const GOOD: &[&str] = &["DONE", "PASSED", "PASS", "MERGED", "OK", "OKAY", "APPROVED", "READY", "GREEN", "COMPLETE"];
    const BAD: &[&str] = &["FAILED", "FAIL", "NOT OKAY", "NOT OK", "BLOCKED", "REJECTED", "CHANGES", "CHANGES REQUESTED", "RED", "BROKEN"];
    let upper = word.trim().to_ascii_uppercase();
    match () {
        _ if GOOD.contains(&upper.as_str()) => Tone::Good,
        _ if BAD.contains(&upper.as_str()) => Tone::Bad,
        _ => Tone::Neutral,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket::TicketStore;

    const BOARD: &str = r#"
[artifacts.plan]
type = "file"
statuses = ["DONE", "NOT DONE"]
[artifacts.notes]
type = "file"
[artifacts.qa_result]
type = "text"
statuses = ["PASSED", "FAILED"]
[[columns]]
id = "plan"
title = "Plan"
produces = ["plan", "notes"]
[[columns]]
id = "qa"
title = "QA"
produces = ["qa_result"]
"#;

    #[test]
    fn statuses_are_set_from_the_artifacts_list_and_summarised_in_column_order() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        let config = BoardConfig::parse(BOARD).unwrap();
        TicketStore::new(home.clone()).create(Some("T-1"), "t", "", "plan").unwrap();
        let store = StatusStore::new(&home, &config, "T-1");

        assert_eq!(store.set("qa_result", "passed", Some("qa")).unwrap(), "PASSED");
        assert!(store.set("qa_result", "maybe", None).unwrap_err().to_string().contains("use one of PASSED, FAILED"));
        assert!(store.set("notes", "DONE", None).unwrap_err().to_string().contains("has no statuses"));

        let summary = store.summary("plan").unwrap();
        let rows: Vec<_> = summary.iter().map(|l| (l.artifact.as_str(), l.label.as_str(), l.status.as_ref().map(|s| s.word.as_str()))).collect();
        assert_eq!(rows, [("plan", "Plan", None), ("qa_result", "QA", Some("PASSED"))]);
        assert_eq!(store.get("qa_result").unwrap().unwrap().by.as_deref(), Some("qa"));
    }

    #[test]
    fn a_stage_with_several_statuses_names_each_artifact() {
        let board = BOARD.replace("[artifacts.notes]\ntype = \"file\"\n", "[artifacts.notes]\ntype = \"file\"\nstatuses = [\"OK\"]\n");
        let (dir, config) = (tempfile::tempdir().unwrap(), BoardConfig::parse(&board).unwrap());
        let home = LanesHome::new(dir.path());
        let labels: Vec<String> = StatusStore::new(&home, &config, "T-1").summary("plan").unwrap().into_iter().map(|l| l.label).collect();
        assert_eq!(labels, ["Plan · notes", "Plan · plan", "QA"]);
    }

    #[test]
    fn an_artifacts_label_names_its_row_instead_of_the_producing_stage() {
        let board = BOARD.replace("statuses = [\"DONE\", \"NOT DONE\"]\n", "statuses = [\"DONE\", \"NOT DONE\"]\nlabel = \"Planning\"\n");
        let (dir, config) = (tempfile::tempdir().unwrap(), BoardConfig::parse(&board).unwrap());
        let home = LanesHome::new(dir.path());
        let summary = StatusStore::new(&home, &config, "T-1").summary("plan").unwrap();
        let rows: Vec<_> = summary.iter().map(|l| (l.label.as_str(), l.stage.as_deref())).collect();
        assert_eq!(rows, [("Planning", Some("Plan")), ("QA", Some("QA"))]);
    }

    #[test]
    fn the_summary_only_lists_artifacts_that_matter_to_the_column() {
        let board = BOARD.replace("id = \"qa\"\ntitle = \"QA\"\n", "id = \"qa\"\ntitle = \"QA\"\nartifacts = []\n");
        let (dir, config) = (tempfile::tempdir().unwrap(), BoardConfig::parse(&board).unwrap());
        let home = LanesHome::new(dir.path());
        let names = |column: &str| StatusStore::new(&home, &config, "T-1").summary(column).unwrap().into_iter().map(|l| l.artifact).collect::<Vec<_>>();
        assert_eq!(names("qa"), ["qa_result"]);
        assert_eq!(names("plan"), ["plan", "qa_result"]);
    }

    #[test]
    fn an_artifacts_good_and_bad_lists_override_the_built_in_words() {
        let board = "[artifacts.ship]\ntype = \"text\"\nstatuses = [\"SHIPPED\", \"NOT DONE\", \"DONE\", \"OPEN\"]\ngood = [\"shipped\"]\nbad = [\"NOT DONE\", \"DONE\"]\n[[columns]]\nid = \"a\"\n";
        let config = BoardConfig::parse(board).unwrap();
        let def = &config.artifacts["ship"];
        assert_eq!(
            [tone_for(def, "SHIPPED"), tone_for(def, "not done"), tone_for(def, "DONE"), tone_for(def, "OPEN")],
            [Tone::Good, Tone::Bad, Tone::Bad, Tone::Neutral]
        );
        let typo = BoardConfig::parse(&board.replace("good = [\"shipped\"]", "good = [\"SHIPED\"]")).unwrap_err();
        assert!(format!("{typo:#}").contains("artifact 'ship' has 'SHIPED' in good but not in statuses"));
    }

    #[test]
    fn common_words_get_a_tone() {
        assert_eq!((tone("merged"), tone("NOT OKAY"), tone("COMMENTS")), (Tone::Good, Tone::Bad, Tone::Neutral));
    }
}
