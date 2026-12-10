//! A column's work source: a prompt saying where its work comes from (a Jira filter, open GitHub PRs, ...), which
//! the column's Pull button sends to the board assistant to turn into linked tickets. It never runs by itself.

use std::path::Path;

use anyhow::{Context, Result};
use minijinja::{Environment, context};

use crate::config::ColumnDef;
use crate::paths::LanesHome;
use crate::session::lanes_command;

/// The message for the board assistant: the column's `source`, then how to add what it finds without duplicates.
/// None when the column has no source.
pub fn pull_request(column: &ColumnDef, home: &LanesHome, lanes_exe: &Path) -> Result<Option<String>> {
    let Some(template) = column.source.as_deref().filter(|s| !s.trim().is_empty()) else { return Ok(None) };
    let source = render(template, column)?;
    let lanes = lanes_command(lanes_exe, home);
    let (id, title) = (&column.id, column.title());
    Ok(Some(format!(
        "Pull work into the {title} column (id `{id}`). Find every item described here:\n\n{source}\n\n\
         For each item, create a ticket in that column linked to it, with exactly this command:\n\
         `{lanes} ticket create \"<item title>\" --column {id} --link \"<item URL>\" --skip-if-linked`\n\
         Add `--description \"...\"` with a short summary when the title alone isn't enough. Every ticket must have the item's own URL as its link; \
         skip items you can't find a URL for and say which. `--skip-if-linked` makes Lanes skip items a ticket on the board or in the archive \
         already links to, so run it for every item rather than checking yourself. Don't move, edit or archive existing tickets, and don't start \
         sessions. Finish with a short list of what was created and what was skipped."
    )))
}

fn render(template: &str, column: &ColumnDef) -> Result<String> {
    let env = Environment::new();
    let rendered = env.render_str(template, context! { column => context! { id => &column.id, title => column.title() } });
    rendered.with_context(|| format!("rendering the source of column '{}'", column.id)).map(|text| text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BoardConfig;

    #[test]
    fn a_columns_source_becomes_a_request_to_add_linked_tickets_without_duplicates() {
        let config = BoardConfig::parse(
            "[[columns]]\nid = \"todo\"\ntitle = \"To do\"\nsource = \"Open PRs labelled {{ column.id }} on o/app\"\n[[columns]]\nid = \"dev\"\nsource = \" \"\n",
        )
        .unwrap();
        let home = LanesHome::new(Path::new("C:/board"));
        let request = pull_request(config.column("todo").unwrap(), &home, Path::new("C:/bin/lanes.exe")).unwrap().unwrap();
        assert!(request.starts_with("Pull work into the To do column (id `todo`)"), "{request}");
        assert!(request.contains("\n\nOpen PRs labelled todo on o/app\n\n"), "{request}");
        assert!(request.contains("C:/bin/lanes.exe --home C:/board ticket create \"<item title>\" --column todo --link \"<item URL>\" --skip-if-linked"), "{request}");
        assert_eq!(pull_request(config.column("dev").unwrap(), &home, Path::new("lanes")).unwrap(), None);
    }
}
