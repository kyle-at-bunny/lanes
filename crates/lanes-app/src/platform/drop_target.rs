//! The window's OLE drop target. GPUI's own only accepts files (CF_HDROP), so an image dragged out of a browser,
//! which offers its URL as text instead, couldn't be dropped. This one takes files and text, like Windows Terminal.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use ::windows::Win32::Foundation::{HGLOBAL, HWND, POINT, POINTL};
use ::windows::Win32::Graphics::Gdi::ScreenToClient;
use ::windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL};
use ::windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use ::windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use ::windows::Win32::System::Ole::{
    CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use ::windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use ::windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use ::windows::core::{Ref, Result, implement, w};
use lanes_core::dropped_paths::Dropped;

/// Called with what was dropped and where, in physical pixels from the window's top left.
pub type Deliver = Rc<dyn Fn(Dropped, POINT)>;

/// Replaces the window's drop target with one that also accepts text.
pub fn install(hwnd: HWND, deliver: Deliver) -> Result<()> {
    let target: IDropTarget = DropTarget { hwnd, accepting: Cell::new(false), deliver }.into();
    unsafe {
        let _ = RevokeDragDrop(hwnd);
        RegisterDragDrop(hwnd, &target)
    }
}

#[implement(IDropTarget)]
struct DropTarget {
    hwnd: HWND,
    accepting: Cell<bool>,
    deliver: Deliver,
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.accepting.set(data.ok().is_ok_and(offers_something));
        set_effect(effect, self.accepting.get());
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        set_effect(effect, self.accepting.get());
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.accepting.set(false);
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.accepting.set(false);
        let dropped = data.ok().ok().and_then(read_dropped);
        set_effect(effect, dropped.is_some());
        if let Some(dropped) = dropped {
            let mut point = POINT { x: pt.x, y: pt.y };
            let _ = unsafe { ScreenToClient(self.hwnd, &mut point) };
            (self.deliver)(dropped, point);
        }
        Ok(())
    }
}

fn set_effect(effect: *mut DROPEFFECT, accept: bool) {
    if !effect.is_null() {
        unsafe { *effect = if accept { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
    }
}

fn offers_something(data: &IDataObject) -> bool {
    formats().into_iter().any(|format| unsafe { data.QueryGetData(&format_etc(format)) }.is_ok())
}

/// Files first, as Windows Terminal does, then plain text, then a bare URL.
fn read_dropped(data: &IDataObject) -> Option<Dropped> {
    let [files, text, url] = formats();
    if let Some(paths) = with_global(data, files, |global| read_paths(HDROP(global.0))).filter(|paths| !paths.is_empty()) {
        return Some(Dropped::Paths(paths));
    }
    [text, url].into_iter().find_map(|format| with_global(data, format, read_utf16)).map(Dropped::Text)
}

fn formats() -> [u16; 3] {
    let url = unsafe { RegisterClipboardFormatW(w!("UniformResourceLocatorW")) } as u16;
    [CF_HDROP.0, CF_UNICODETEXT.0, url]
}

fn format_etc(format: u16) -> FORMATETC {
    FORMATETC { cfFormat: format, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

fn with_global<T>(data: &IDataObject, format: u16, read: impl FnOnce(HGLOBAL) -> Option<T>) -> Option<T> {
    let mut medium: STGMEDIUM = unsafe { data.GetData(&format_etc(format)) }.ok()?;
    let global = unsafe { medium.u.hGlobal };
    let value = if global.is_invalid() { None } else { read(global) };
    unsafe { ReleaseStgMedium(&mut medium) };
    value
}

fn read_paths(drop: HDROP) -> Option<Vec<PathBuf>> {
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let path = |index| {
        let mut buffer = vec![0u16; unsafe { DragQueryFileW(drop, index, None) } as usize + 1];
        let length = unsafe { DragQueryFileW(drop, index, Some(&mut buffer)) } as usize;
        PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
    };
    Some((0..count).map(path).collect())
}

fn read_utf16(global: HGLOBAL) -> Option<String> {
    unsafe {
        let pointer = GlobalLock(global) as *const u16;
        if pointer.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(pointer, GlobalSize(global) / 2);
        let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..end]);
        let _ = GlobalUnlock(global);
        Some(text)
    }
}
