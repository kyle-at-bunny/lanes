use gpui_kit::*;
use lanes_core::dropped_paths::Dropped;

use super::LanesApp;
use crate::platform;

impl LanesApp {
    /// Files and text dropped anywhere on the window are typed into the session terminal under the cursor.
    pub(super) fn accept_drops(&self, window: &Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        platform::accept_drops(window, cx, move |dropped, at, window, cx| {
            let _ = this.update(cx, |app, cx| app.drop_on_terminal(dropped, at, window, cx));
        });
    }

    fn drop_on_terminal(&mut self, dropped: Dropped, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let frame_started = self.frame_started;
        let target = self.terminals.values().chain(self.assistant.iter()).find(|terminal| terminal.read(cx).shown_at(at, frame_started)).cloned();
        if let Some(terminal) = target {
            terminal.update(cx, |terminal, cx| terminal.take_drop(&dropped, window, cx));
        }
    }
}
