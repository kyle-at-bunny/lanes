use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Sizable, Theme, h_flex, v_flex};
use gpui_kit::*;
use lanes_core::agent;
use lanes_core::ticket::Ticket;

use super::LanesApp;

impl LanesApp {
    pub(super) fn open_details(&mut self, ticket_id: &str, cx: &mut Context<Self>) {
        self.details_ticket = Some(ticket_id.to_string());
        cx.notify();
    }

    fn close_details(&mut self, cx: &mut Context<Self>) {
        self.details_ticket = None;
        self.folder_edit = None;
        cx.notify();
    }

    /// "Details & options" for the open ticket: the less-used settings kept out of the ticket panel, over a dimmed board.
    pub(super) fn render_details_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ticket = self.details_ticket.as_deref().and_then(|id| self.ticket(id))?.clone();
        let theme = cx.theme().clone();
        let close = Button::new("close-details").label("Close").ghost().xsmall().on_click(cx.listener(|this, _, _, cx| this.close_details(cx)));
        let title =
            h_flex().gap_2().child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} · Details & options", ticket.id))).child(div().flex_1()).child(close);
        let card = v_flex()
            .id("details-dialog")
            .w(relative(0.5))
            .min_w(px(420.))
            .max_h(relative(0.85))
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(title)
            .child(section("Agent", self.render_agent_options(&ticket, cx), &theme))
            .child(section("Working folder", self.render_folder_row(&ticket, cx).unwrap_or_else(|| muted("This column has no sessions.", &theme)), &theme))
            .child(section(
                "Actions",
                self.render_column_actions(&ticket, cx).map(IntoElement::into_any_element).unwrap_or_else(|| muted("No actions for this column.", &theme)),
                &theme,
            ))
            .child(section(
                "Spend",
                self.render_spend_row(&ticket, cx).map(IntoElement::into_any_element).unwrap_or_else(|| muted("No spend recorded yet.", &theme)),
                &theme,
            ));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.45))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_details(cx)))
                .child(card)
                .into_any_element(),
        )
    }

    /// The agent and lean choices while they can still change, else what the ticket is fixed to.
    fn render_agent_options(&self, ticket: &Ticket, cx: &mut Context<Self>) -> AnyElement {
        let choices: Vec<AnyElement> = [self.render_agent_choice(ticket, cx), self.render_lean_choice(ticket, cx)].into_iter().flatten().collect();
        if !choices.is_empty() {
            return v_flex().gap_2().children(choices).into_any_element();
        }
        let kind = self.board.config.session_of(ticket, &ticket.column).map(|r| r.agent).unwrap_or_else(|| self.board.config.ticket_agent(ticket));
        let lean = if self.board.config.spend.is_lean(ticket) { ", lean sessions" } else { "" };
        let reason = if ticket.has_had_session() { " (fixed once the first session started)" } else { "" };
        muted(&format!("{}{lean}{reason}", agent::get(kind).display_name()), cx.theme())
    }
}

fn section(title: &str, body: AnyElement, theme: &Theme) -> AnyElement {
    v_flex().gap_1().child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(title.to_string())).child(body).into_any_element()
}

fn muted(text: &str, theme: &Theme) -> AnyElement {
    div().text_xs().text_color(theme.muted_foreground).child(text.to_string()).into_any_element()
}
