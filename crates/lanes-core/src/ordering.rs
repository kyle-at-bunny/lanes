//! Ordering tickets within a column: ranks that place one ticket before another, renumbering when ranks run out of room.

use crate::ticket::Ticket;

/// Below this gap between neighbouring ranks a midpoint can't be told apart reliably, so the column is renumbered.
const MIN_GAP: f64 = 1e-6;

/// New ranks that put `moving` just before `before` (or last, when `before` is None) in a column's tickets, given in
/// their current order. Usually only `moving` changes; when its neighbours leave no room, every ticket gets a new rank.
pub fn placement(ordered: &[&Ticket], moving: &str, before: Option<&str>) -> Vec<(String, f64)> {
    let others: Vec<&Ticket> = ordered.iter().copied().filter(|t| t.id != moving).collect();
    let index = before.and_then(|id| others.iter().position(|t| t.id == id)).unwrap_or(others.len());
    let previous = index.checked_sub(1).map(|i| others[i].order_key());
    let next = others.get(index).map(|t| t.order_key());
    match (previous, next) {
        (None, None) => vec![(moving.to_string(), 0.0)],
        (None, Some(next)) => vec![(moving.to_string(), next - 1.0)],
        (Some(previous), None) => vec![(moving.to_string(), previous + 1.0)],
        (Some(previous), Some(next)) if next - previous > MIN_GAP => vec![(moving.to_string(), previous + (next - previous) / 2.0)],
        _ => renumbered(&others, moving, index),
    }
}

fn renumbered(others: &[&Ticket], moving: &str, index: usize) -> Vec<(String, f64)> {
    let mut ids: Vec<String> = others.iter().map(|t| t.id.clone()).collect();
    ids.insert(index, moving.to_string());
    ids.into_iter().enumerate().map(|(i, id)| (id, i as f64)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::LanesHome;
    use crate::ticket::TicketStore;

    fn column(ranks: &[Option<f64>]) -> (tempfile::TempDir, Vec<Ticket>) {
        let dir = tempfile::tempdir().unwrap();
        let store = TicketStore::new(LanesHome::new(dir.path()));
        let tickets = ranks
            .iter()
            .enumerate()
            .map(|(i, rank)| Ticket { rank: *rank, created_at: 1000 + i as u64, ..store.create(Some(&format!("T-{i}")), "t", "", "dev").unwrap() })
            .collect();
        (dir, tickets)
    }

    fn place(tickets: &[Ticket], moving: &str, before: Option<&str>) -> Vec<(String, f64)> {
        placement(&tickets.iter().collect::<Vec<_>>(), moving, before)
    }

    #[test]
    fn places_between_neighbours_at_the_ends_and_by_creation_when_unranked() {
        let (_dir, tickets) = column(&[None, None, None]);
        assert_eq!(place(&tickets, "T-2", Some("T-1")), [("T-2".to_string(), 1000.5)]);
        assert_eq!(place(&tickets, "T-2", Some("T-0")), [("T-2".to_string(), 999.0)]);
        assert_eq!(place(&tickets, "T-0", None), [("T-0".to_string(), 1003.0)]);
        assert_eq!(place(&tickets, "T-0", Some("missing")), [("T-0".to_string(), 1003.0)]);
    }

    #[test]
    fn renumbers_the_column_when_neighbours_leave_no_room() {
        let (_dir, tickets) = column(&[Some(5.0), Some(5.0), None]);
        let ids = |ranks: Vec<(String, f64)>| ranks.into_iter().map(|(id, rank)| format!("{id}={rank}")).collect::<Vec<_>>();
        assert_eq!(ids(place(&tickets, "T-2", Some("T-1"))), ["T-0=0", "T-2=1", "T-1=2"]);
    }
}
