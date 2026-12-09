//! Ticket search: every word of the query must appear in a ticket's id, title, description or work item key.

use crate::ticket::Ticket;

#[derive(Debug, Clone, Copy)]
pub struct SearchHit<'a> {
    pub ticket: &'a Ticket,
    pub archived: bool,
}

/// Tickets matching the query, best first: an exact id, then an id that starts with it, then a title that has every
/// word, then the rest; board tickets before archived ones. Pass no archived tickets to leave the archive out.
pub fn search<'a>(query: &str, board: &'a [Ticket], archived: &'a [Ticket]) -> Vec<SearchHit<'a>> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let candidates = board.iter().map(|ticket| SearchHit { ticket, archived: false }).chain(archived.iter().map(|ticket| SearchHit { ticket, archived: true }));
    let mut hits: Vec<(u8, SearchHit<'a>)> = candidates.filter_map(|hit| rank(&words, query, hit.ticket).map(|rank| (rank, hit))).collect();
    hits.sort_by(|(a_rank, a), (b_rank, b)| (a_rank, a.archived, &a.ticket.id).cmp(&(b_rank, b.archived, &b.ticket.id)));
    hits.into_iter().map(|(_, hit)| hit).collect()
}

fn rank(words: &[String], query: &str, ticket: &Ticket) -> Option<u8> {
    let id = ticket.id.to_lowercase();
    let title = ticket.title.to_lowercase();
    let text = searchable_text(ticket);
    if !words.iter().all(|word| text.contains(word.as_str())) {
        return None;
    }
    let query = query.trim().to_lowercase();
    Some(match () {
        _ if id == query => 0,
        _ if id.starts_with(&query) => 1,
        _ if words.iter().all(|word| title.contains(word.as_str())) => 2,
        _ => 3,
    })
}

fn searchable_text(ticket: &Ticket) -> String {
    let link = ticket.link.as_ref().map(|l| l.key.as_str()).unwrap_or_default();
    format!("{}\n{}\n{}\n{link}", ticket.id, ticket.title, ticket.description).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::LanesHome;
    use crate::ticket::TicketStore;

    fn ids(hits: &[SearchHit<'_>]) -> Vec<(String, bool)> {
        hits.iter().map(|h| (h.ticket.id.clone(), h.archived)).collect()
    }

    #[test]
    fn matches_every_word_ranks_ids_and_titles_first_and_includes_the_archive_only_when_given() {
        let dir = tempfile::tempdir().unwrap();
        let store = TicketStore::new(LanesHome::new(dir.path()));
        let ticket = |id: &str, title: &str, description: &str| store.create(Some(id), title, description, "backlog").unwrap();
        let board = vec![
            ticket("WEB-12", "Login page times out", "Users on slow links get logged out"),
            ticket("WEB-1", "Dark mode", "Add a theme toggle to the login page"),
            ticket("API-7", "Rate limits", "Nothing about logins"),
        ];
        let archived = vec![ticket("WEB-3", "Old login flow", "")];

        assert_eq!(ids(&search("login page", &board, &[])), [("WEB-12".into(), false), ("WEB-1".into(), false)], "title matches before description matches");
        assert_eq!(ids(&search("web-1", &board, &archived))[0], ("WEB-1".into(), false), "an exact id comes first");
        assert_eq!(
            ids(&search("LOGIN", &board, &archived)),
            [("WEB-12".into(), false), ("WEB-3".into(), true), ("API-7".into(), false), ("WEB-1".into(), false)],
            "titles before descriptions, and archived after the board within a rank"
        );
        assert!(search("login", &board, &[]).iter().all(|h| !h.archived));
        assert!(search("   ", &board, &archived).is_empty());
        assert!(search("login billing", &board, &archived).is_empty(), "every word must match");
    }
}
