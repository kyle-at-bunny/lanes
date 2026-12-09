use std::rc::Rc;

use gpui_kit::{App, Pixels, Point, Window, point, px};
use lanes_core::dropped_paths::Dropped;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[path = "drop_target.rs"]
mod drop_target;

/// Lets files and text (such as an image's URL dragged out of a browser) be dropped on the window; `on_drop` gets
/// them with the position in window coordinates, on the next turn of the UI loop.
pub fn accept_drops(window: &Window, cx: &App, on_drop: impl Fn(Dropped, Point<Pixels>, &mut Window, &mut App) + 'static) {
    let Some(hwnd) = hwnd(window) else { return };
    let on_drop = Rc::new(on_drop);
    let (executor, async_cx, handle) = (cx.foreground_executor().clone(), cx.to_async(), window.window_handle());
    let deliver: drop_target::Deliver = Rc::new(move |dropped, at| {
        let (on_drop, mut async_cx) = (on_drop.clone(), async_cx.clone());
        let task = executor.spawn(async move {
            let _ = handle.update(&mut async_cx, |_, window, cx| {
                let scale = window.scale_factor();
                on_drop(dropped, point(px(at.x as f32 / scale), px(at.y as f32 / scale)), window, cx);
            });
        });
        task.detach();
    });
    let _ = drop_target::install(::windows::Win32::Foundation::HWND(hwnd as _), deliver);
}

fn hwnd(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

/// Subcommands are run by the agent CLI, so they need the console the GUI subsystem doesn't get by default.
pub fn attach_parent_console() {
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Errors before the window exists would otherwise vanish, since the GUI build has no console.
pub fn show_startup_error(message: &str) {
    unsafe extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    const MB_ICONERROR: u32 = 0x10;
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (text, caption) = (wide(message), wide("Lanes"));
    unsafe {
        MessageBoxW(0, text.as_ptr(), caption.as_ptr(), MB_ICONERROR);
    }
}

/// Hides the window completely (no taskbar button), which GPUI has no API for on Windows.
pub fn set_window_shown(window: &Window, _cx: &App, shown: bool) {
    unsafe extern "system" {
        fn ShowWindow(hwnd: isize, command: i32) -> i32;
    }
    const SW_HIDE: i32 = 0;
    const SW_RESTORE: i32 = 9;
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            ShowWindow(hwnd, if shown { SW_RESTORE } else { SW_HIDE });
        }
    }
}
