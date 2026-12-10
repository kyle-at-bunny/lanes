use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable, WindowExt};
use gpui_kit::*;
use lanes_core::config::{ColumnDef, TerminalMode};
use lanes_core::work_source;

use super::{LanesApp, type_when_ready};

impl LanesApp {
    /// The column header's Pull button, for a column with a `source`. Pulling only ever happens on click.
    pub(super) fn render_pull_button(&self, column: &ColumnDef, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let source = column.source.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
        let column_id = column.id.clone();
        let tooltip = format!("Ask the board assistant to add tickets here from: {}", first_line(source));
        let button = Button::new(SharedString::from(format!("pull-{}", column.id)))
            .label("Pull")
            .ghost()
            .xsmall()
            .tooltip(tooltip)
            .on_click(cx.listener(move |this, _, window, cx| this.pull_work(&column_id, window, cx)));
        Some(button)
    }

    /// Opens the board assistant and sends it the column's source, to create a linked ticket per item it finds.
    fn pull_work(&mut self, column_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(column) = self.board.config.column(column_id) else { return };
        let request = match work_source::pull_request(column, &self.board.home, &self.board.lanes_exe) {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(err) => return self.notify_error(&err, window, cx),
        };
        if self.board.config.defaults.terminal == TerminalMode::External {
            return self.hand_request_over(request, window, cx);
        }
        self.open_assistant(window, cx);
        match self.assistant.clone() {
            Some(terminal) => type_when_ready(terminal, request, true, cx),
            None => window.push_notification(Notification::error("The board assistant didn't start, so nothing was pulled."), cx),
        }
        cx.notify();
    }

    /// External terminals can't be typed into, so the request goes on the clipboard for the user to paste.
    fn hand_request_over(&mut self, request: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(request));
        self.open_assistant(window, cx);
        window.push_notification(Notification::info("The pull request for the assistant is on the clipboard: paste it into the assistant's terminal."), cx);
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default().trim()
}
