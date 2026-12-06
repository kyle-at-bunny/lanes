//! Auto start (a ticket arriving in an `auto_start` column starts its session) and auto handoff
//! (a finished turn in an `auto_handoff` column moves the ticket on); the decisions live in `lanes_core::automation`.

use std::collections::HashMap;

use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use lanes_core::automation::{self, Handoff};
use lanes_core::state::AgentStatus;
use lanes_core::ticket::Ticket;

use super::LanesApp;
use crate::terminal_view::TerminalView;

impl LanesApp {
    /// Starts the session of every ticket moved or created into an `auto_start` column since the last reload, by anyone;
    /// a session still running there gets its re-entry message instead.
    pub(super) fn start_arrivals(&mut self, previous: Option<&HashMap<String, String>>, window: &mut Window, cx: &mut Context<Self>) {
        for ticket_id in automation::arrivals(&self.board.config, previous, &self.tickets) {
            match self.running_terminal(&ticket_id, cx) {
                Some(terminal) => self.reenter_running(&ticket_id, terminal, window, cx),
                None => self.launch_session(&ticket_id, false, window, cx),
            }
        }
    }

    pub(super) fn running_terminal(&self, ticket_id: &str, cx: &App) -> Option<Entity<TerminalView>> {
        let terminal = self.ticket(ticket_id).and_then(|t| self.live_terminal(t))?;
        (!terminal.read(cx).session.has_exited()).then_some(terminal)
    }

    /// Gives a running session its re-entry message: typed in for the user in wait columns, otherwise sent.
    pub(super) fn reenter_running(&mut self, ticket_id: &str, terminal: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.ticket(ticket_id).is_some_and(|t| self.board.drafts_messages(&t.column));
        match self.board.reenter_running_session(ticket_id) {
            Ok(Some(message)) if draft => terminal.read(cx).type_text(&message),
            Ok(Some(message)) => terminal.read(cx).send_text(&message),
            Ok(None) => {}
            Err(err) => self.notify_error(&err, window, cx),
        }
        self.reload_tickets(window, cx);
    }

    /// Acts on each automatic column's session that has just finished a turn.
    pub(super) fn run_auto_handoffs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for ticket in self.tickets_that_just_finished_a_turn() {
            match self.board.auto_handoff(&ticket) {
                Ok(Some(handoff)) => self.apply_handoff(&ticket, handoff, window, cx),
                Ok(None) => {}
                Err(err) => self.notify_error(&err, window, cx),
            }
        }
    }

    /// Tickets whose current column's session went from anything else to "your turn" since the last check.
    fn tickets_that_just_finished_a_turn(&mut self) -> Vec<Ticket> {
        let mut finished = Vec::new();
        for ticket in &self.tickets {
            let Some(record) = self.board.config.session_of(ticket, &ticket.column) else { continue };
            let Some(state) = self.board.states.hook(&record.id) else { continue };
            let previous = self.auto_seen.insert(record.id, state.status);
            if state.status == AgentStatus::Idle && previous.is_some_and(|p| p != AgentStatus::Idle) {
                finished.push(ticket.clone());
            }
        }
        finished
    }

    fn apply_handoff(&mut self, ticket: &Ticket, handoff: Handoff, window: &mut Window, cx: &mut Context<Self>) {
        match handoff {
            Handoff::Move { to } => self.auto_move(ticket, &to, window, cx),
            Handoff::Nudge { missing } => self.nudge_for_outputs(ticket, &missing, window, cx),
            Handoff::Stop { reason } => self.stop_automation(ticket, &reason, window, cx),
        }
    }

    fn auto_move(&mut self, ticket: &Ticket, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (from, to_title) = (self.board.column_title(&ticket.column), self.board.column_title(to));
        if let Err(err) = self.board.auto_move_ticket(&ticket.id, to) {
            return self.notify_error(&err, window, cx);
        }
        window.push_notification(Notification::info(format!("{} · {from} → {to_title} (auto handoff)", ticket.id)), cx);
        self.reload_tickets(window, cx);
    }

    /// Asks the session to write what's missing; a session in an external terminal can't be typed into, so that stops instead.
    fn nudge_for_outputs(&mut self, ticket: &Ticket, missing: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = self.live_terminal(ticket) else {
            return self.stop_automation(ticket, &format!("the session stopped without writing {}", missing.join(", ")), window, cx);
        };
        match self.board.auto_nudge_message(ticket) {
            Ok(message) => terminal.read(cx).send_text(&message),
            Err(err) => self.notify_error(&err, window, cx),
        }
    }

    fn stop_automation(&mut self, ticket: &Ticket, reason: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = self.board.record_auto_stop(ticket, reason) {
            self.notify_error(&err, window, cx);
        }
        let column = self.board.column_title(&ticket.column);
        window.push_notification(Notification::warning(format!("{} · {column}: auto handoff stopped, {reason}", ticket.id)), cx);
    }
}
