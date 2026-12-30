//! What is under the mouse in Arke's window, through the accessibility interface that screen
//! readers use. It says which item was clicked even while Arke is too busy to have selected it.

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use windows::Win32::{Foundation::POINT, System::Com::*, UI::Accessibility::*};

#[derive(Clone, Debug, PartialEq)]
pub enum Pointed {
    /// An item in a list, by the label Arke gives it.
    Item(String),
    /// Anything else: empty space, the sidebar, a scroll bar...
    Other,
    /// Arke didn't say.
    Unknown,
}

/// Filled in once Arke has answered.
pub type Answer = Arc<OnceLock<Pointed>>;

/// Asks on a thread of its own, as Arke can take a moment and the mouse must not wait for it.
pub fn ask(x: i32, y: i32) -> Answer {
    let answer = Answer::default();
    let promised = answer.clone();
    std::thread::spawn(move || {
        let _ = promised.set(unsafe { look(x, y) });
    });
    answer
}

unsafe fn look(x: i32, y: i32) -> Pointed {
    if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
        return Pointed::Unknown;
    }
    let mut found = Pointed::Unknown;
    if let Ok(automation) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) {
        for _ in 0..15 {
            match under(&automation, x, y) {
                Ok(Some(pointed)) => {
                    found = pointed;
                    break;
                }
                // Only the window itself. Just after it opens, Arke hasn't described what is in it
                // yet; later on it is a spot with nothing there.
                Ok(None) => found = Pointed::Other,
                Err(_) => {}
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    CoUninitialize();
    found
}

/// None: nothing but the window.
unsafe fn under(automation: &IUIAutomation, x: i32, y: i32) -> windows::core::Result<Option<Pointed>> {
    let walker = automation.ControlViewWalker()?;
    let mut element = automation.ElementFromPoint(POINT { x, y })?;
    for depth in 0..8 {
        let kind = element.CurrentControlType()?;
        if kind == UIA_ListItemControlTypeId || kind == UIA_DataItemControlTypeId {
            return Ok(Some(Pointed::Item(String::from_utf16_lossy(&element.CurrentName()?))));
        }
        if kind == UIA_WindowControlTypeId || kind == UIA_PaneControlTypeId {
            return Ok((depth > 0).then_some(Pointed::Other));
        }
        element = walker.GetParentElement(&element)?;
    }
    Ok(Some(Pointed::Other))
}

/// Whether the keyboard is in a text field of this process, such as Arke's search box.
/// False when that can't be told.
pub fn typing_in(process: u32) -> bool {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return false;
        }
        let typing = in_text_field(process).unwrap_or(false);
        CoUninitialize();
        typing
    }
}

unsafe fn in_text_field(process: u32) -> windows::core::Result<bool> {
    let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    for _ in 0..10 {
        // The first answer after its window opens is only the window: Arke hasn't described what is
        // in it yet.
        if let Ok(focused) = automation.GetFocusedElement() {
            let kind = focused.CurrentControlType()?;
            if focused.CurrentProcessId()? as u32 != process {
                return Ok(false);
            }
            if kind != UIA_WindowControlTypeId && kind != UIA_PaneControlTypeId {
                return Ok(kind == UIA_EditControlTypeId);
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(false)
}
