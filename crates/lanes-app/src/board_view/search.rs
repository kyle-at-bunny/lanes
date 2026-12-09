//! Ticket search: a modal from the header that finds tickets on the board, and in the archive when asked.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use lanes_core::search::{SearchHit, search};

use super::LanesApp;

const MAX_HITS: usize = 50;

pub(super) struct TicketSearch {
    query: Entity<InputState>,
    include_archived: bool,
    _query_events: Subscription,
}

impl LanesApp {
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search tickets by id, title, description or work item"));
        query.update(cx, |state, cx| state.focus(window, cx));
        let events = cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.open_first_hit(window, cx),
            _ => cx.notify(),
        });
        self.search = Some(TicketSearch { query, include_archived: false, _query_events: events });
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        cx.notify();
    }

    fn set_include_archived(&mut self, include: bool, window: &mut Window, cx: &mut Context<Self>) {
        if include {
            self.reload_archive(window, cx);
        }
        if let Some(search) = &mut self.search {
            search.include_archived = include;
        }
        cx.notify();
    }

    fn hits(&self, cx: &App) -> Vec<SearchHit<'_>> {
        let Some(state) = &self.search else { return Vec::new() };
        let archived: &[_] = if state.include_archived { &self.archived } else { &[] };
        let query = state.query.read(cx).value().to_string();
        let mut hits = search(&query, &self.tickets, archived);
        hits.truncate(MAX_HITS);
        hits
    }

    fn open_first_hit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(hit) = self.hits(cx).first() {
            let (id, archived) = (hit.ticket.id.clone(), hit.archived);
            self.open_hit(id, archived, window, cx);
        }
    }

    /// A board ticket opens in the ticket panel; an archived one is shown highlighted in the Archive view.
    fn open_hit(&mut self, ticket_id: String, archived: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        self.show_sessions = false;
        self.show_archive = archived;
        if archived {
            self.archive_focus = Some(ticket_id);
            cx.notify();
        } else {
            self.select(ticket_id, window, cx);
        }
    }

    pub(super) fn render_search_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.search.as_ref()?;
        let theme = cx.theme().clone();
        let hits = self.hits(cx);
        let typed = !state.query.read(cx).value().trim().is_empty();
        let results = self.render_hits(&hits, typed, &theme, cx);
        let close = Button::new("close-search").label("Close").ghost().xsmall().on_click(cx.listener(|this, _, _, cx| this.close_search(cx)));
        let card = v_flex()
            .w(relative(0.5))
            .min_w(px(420.))
            .max_h(relative(0.75))
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(h_flex().gap_2().child(div().font_weight(FontWeight::SEMIBOLD).child("Search tickets")).child(div().flex_1()).child(close))
            .child(Input::new(&state.query))
            .child(self.render_archive_checkbox(state.include_archived, cx))
            .child(results);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_start()
                .justify_center()
                .pt(relative(0.1))
                .bg(gpui_kit::black().opacity(0.45))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_search(cx)))
                .child(card)
                .into_any_element(),
        )
    }

    fn render_archive_checkbox(&self, checked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        Checkbox::new("search-include-archived").label("Include archived tickets").checked(checked).on_click(move |checked, window, cx| {
            let _ = this.update(cx, |app, cx| app.set_include_archived(*checked, window, cx));
        })
    }

    fn render_hits(&self, hits: &[SearchHit<'_>], typed: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let note = |text: &str| div().text_sm().text_color(theme.muted_foreground).child(text.to_string()).into_any_element();
        match (typed, hits.is_empty()) {
            (false, _) => return note("Type to search. Press Enter to open the first match."),
            (true, true) => return note("No tickets match."),
            _ => {}
        }
        let rows: Vec<AnyElement> = hits.iter().enumerate().map(|(index, hit)| self.render_hit(index, hit, theme, cx)).collect();
        v_flex().id("search-results").min_h_0().gap_1().overflow_y_scroll().children(rows).into_any_element()
    }

    fn render_hit(&self, index: usize, hit: &SearchHit<'_>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (id, archived) = (hit.ticket.id.clone(), hit.archived);
        let place = if archived { "archived".to_string() } else { self.board.column_title(&hit.ticket.column) };
        h_flex()
            .id(SharedString::from(format!("search-hit-{index}")))
            .gap_3()
            .px_2()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(index == 0, |this| this.bg(theme.accent.opacity(0.15)))
            .hover(|style| style.bg(theme.accent.opacity(0.25)))
            .on_click(cx.listener(move |this, _, window, cx| this.open_hit(id.clone(), archived, window, cx)))
            .child(div().w(px(90.)).flex_none().text_xs().text_color(theme.muted_foreground).child(hit.ticket.id.clone()))
            .child(div().flex_1().min_w_0().text_sm().truncate().child(hit.ticket.title.clone()))
            .child(div().flex_none().text_xs().text_color(if archived { theme.warning } else { theme.muted_foreground }).child(place))
            .into_any_element()
    }
}
