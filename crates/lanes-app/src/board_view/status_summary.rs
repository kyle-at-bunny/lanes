use std::time::Duration;

use gpui_kit::component::{ActiveTheme, Theme, h_flex, v_flex};
use gpui_kit::*;
use lanes_core::artifact_status::{StatusLine, StatusStore, Tone, tone};
use lanes_core::ticket::Ticket;

use super::pr_status::tinted_tag;
use super::{DetailTab, LanesApp};

impl LanesApp {
    /// Re-reads every ticket's artifact statuses; called with each ticket reload.
    pub(super) fn reload_statuses(&mut self) {
        let (home, config) = (&self.board.home, &self.board.config);
        self.statuses = self.tickets.iter().map(|t| (t.id.clone(), StatusStore::new(home, config, &t.id).summary().unwrap_or_default())).collect();
    }

    /// The card's Status list: a "▸ Status 2/4" toggle, closed until opened, whose rows open that artifact.
    pub(super) fn render_card_status(&self, ticket: &Ticket, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lines = self.statuses.get(&ticket.id).filter(|lines| !lines.is_empty())?;
        let open = self.ui_prefs.is_status_card_open(&ticket.id);
        let set = lines.iter().filter(|line| line.status.is_some()).count();
        let theme = cx.theme().clone();
        let toggle_id = ticket.id.clone();
        let toggle = div()
            .id(SharedString::from(format!("status-toggle-{}", ticket.id)))
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(|style| style.text_color(theme.foreground))
            .child(format!("{} Status {set}/{}", if open { "▾" } else { "▸" }, lines.len()))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_status_card(&toggle_id, cx)
            }));
        let rows: Vec<AnyElement> = match open {
            true => lines.iter().map(|line| self.render_status_row(&ticket.id, line, &theme, cx)).collect(),
            false => Vec::new(),
        };
        Some(v_flex().gap_0p5().text_xs().child(toggle).children(rows).into_any_element())
    }

    fn render_status_row(&self, ticket_id: &str, line: &StatusLine, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (ticket_id, artifact) = (ticket_id.to_string(), line.artifact.clone());
        h_flex()
            .id(SharedString::from(format!("status-row-{ticket_id}-{}", line.artifact)))
            .pl_3()
            .gap_2()
            .items_center()
            .cursor_pointer()
            .hover(|style| style.bg(theme.accent.opacity(0.4)))
            .rounded_sm()
            .child(div().text_color(theme.muted_foreground).child(line.label.clone()))
            .child(status_word(line, theme))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_artifact(&ticket_id, &artifact, window, cx)
            }))
            .into_any_element()
    }

    fn toggle_status_card(&mut self, ticket_id: &str, cx: &mut Context<Self>) {
        self.ui_prefs.toggle_status_card(ticket_id);
        let _ = self.ui_prefs.save(&self.board.home);
        cx.notify();
    }

    /// Opens the ticket on its Artifacts tab with this artifact expanded, highlighted and scrolled into view.
    fn open_artifact(&mut self, ticket_id: &str, artifact: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select(ticket_id.to_string(), window, cx);
        self.detail_tab = DetailTab::Artifacts;
        self.focused_artifact = Some((ticket_id.to_string(), artifact.to_string()));
        if !self.is_stage_artifact(ticket_id, artifact) {
            self.show_other_artifacts = true;
        }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            // The card has to be laid out once before its position is known.
            cx.background_executor().timer(Duration::from_millis(60)).await;
            let _ = this.update_in(cx, |app, window, cx| app.artifact_anchor.scroll_to(window, cx));
        })
        .detach();
    }

    /// Whether the artifact is an input or output of the ticket's current column, rather than under "Other".
    fn is_stage_artifact(&self, ticket_id: &str, artifact: &str) -> bool {
        let column = self.ticket(ticket_id).and_then(|t| self.board.config.column(&t.column));
        column.is_some_and(|c| c.consumed().chain(c.produced()).any(|a| a.name == artifact))
    }
}

fn status_word(line: &StatusLine, theme: &Theme) -> AnyElement {
    let Some(status) = &line.status else {
        return div().text_color(theme.muted_foreground).child("not set").into_any_element();
    };
    let color = match tone(&status.word) {
        Tone::Good => theme.success,
        Tone::Bad => theme.danger,
        Tone::Neutral => theme.info,
    };
    tinted_tag(status.word.clone(), color)
}
