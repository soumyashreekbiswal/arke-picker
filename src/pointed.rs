//! What is under the mouse in Arke's window, through the accessibility interface that screen
//! readers use. It says which item was clicked even while Arke is too busy to have selected it.
//! The Windows box tells through it whether more than one file can be selected.

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use windows::Win32::{
    Foundation::{HWND, POINT},
    System::Com::*,
    UI::Accessibility::*,
};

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

/// Asks a Windows box whether its list lets more than one file be selected, on a thread of its own.
/// Filled in once the box has answered, which it can't before its list is there.
pub fn ask_takes_many(window: *mut std::ffi::c_void) -> Arc<OnceLock<bool>> {
    let answer = Arc::new(OnceLock::new());
    let promised = answer.clone();
    let window = window as usize;
    std::thread::spawn(move || unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
        for _ in 0..40 {
            if let Ok(many) = takes_many(HWND(window as *mut _)) {
                let _ = promised.set(many);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        CoUninitialize();
    });
    answer
}

unsafe fn takes_many(window: HWND) -> windows::core::Result<bool> {
    let list = crate::win::find(window.0, "SHELLDLL_DefView").ok_or_else(windows::core::Error::empty)?;
    let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    let walker = automation.ControlViewWalker()?;
    let list = list_in(&walker, &automation.ElementFromHandle(HWND(list))?, 3)?;
    let selection: IUIAutomationSelectionPattern = list.GetCurrentPatternAs(UIA_SelectionPatternId)?;
    Ok(selection.CurrentCanSelectMultiple()?.as_bool())
}

/// Asks whether a question from Windows is about this file, on a thread of its own. Filled in as
/// soon as it is, or with false when it still isn't after a moment.
pub fn ask_if_about(question: *mut std::ffi::c_void, name: &str) -> Arc<OnceLock<bool>> {
    let answer = Arc::new(OnceLock::new());
    let promised = answer.clone();
    let (question, name) = (question as usize, name.to_lowercase());
    std::thread::spawn(move || unsafe {
        let mut about = false;
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
            for _ in 0..12 {
                about = is_about(HWND(question as *mut _), &name).unwrap_or(false);
                if about {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            CoUninitialize();
        }
        let _ = promised.set(about);
    });
    answer
}

unsafe fn is_about(question: HWND, name: &str) -> windows::core::Result<bool> {
    let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    let parts = automation.ElementFromHandle(question)?.FindAll(TreeScope_Subtree, &automation.ControlViewCondition()?)?;
    for i in 0..parts.Length()? {
        if names_file(&String::from_utf16_lossy(&parts.GetElement(i)?.CurrentName()?).to_lowercase(), name) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a text has a file's name in it, and not only as a part of another one.
fn names_file(text: &str, name: &str) -> bool {
    let goes_on = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-');
    text.match_indices(name).any(|(at, _)| !goes_on(text[..at].chars().next_back()) && !goes_on(text[at + name.len()..].chars().next()))
}

/// The first list in an element, looking a few levels deep.
unsafe fn list_in(walker: &IUIAutomationTreeWalker, element: &IUIAutomationElement, depth: u32) -> windows::core::Result<IUIAutomationElement> {
    if element.CurrentControlType()? == UIA_ListControlTypeId {
        return Ok(element.clone());
    }
    let mut child = if depth == 0 { Err(windows::core::Error::empty()) } else { walker.GetFirstChildElement(element) };
    while let Ok(this) = &child {
        if let Ok(found) = list_in(walker, this, depth - 1) {
            return Ok(found);
        }
        child = walker.GetNextSiblingElement(this);
    }
    Err(windows::core::Error::empty())
}

/// Where the keyboard is in a window of Arke's.
#[derive(Clone, Copy, PartialEq)]
pub enum Focus {
    /// A box that searches or filters what is listed.
    Search,
    /// Another text field, such as the path bar.
    Text,
    /// Something that does its own thing with Enter: a button, a tab, the sidebar...
    Control,
    /// The files, or it can't be told.
    Files,
}

pub fn focus_in(process: u32) -> Focus {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return Focus::Files;
        }
        let focus = look_for_focus(process).unwrap_or(Focus::Files);
        CoUninitialize();
        focus
    }
}

unsafe fn look_for_focus(process: u32) -> windows::core::Result<Focus> {
    const CONTROLS: [UIA_CONTROLTYPE_ID; 7] = [
        UIA_ButtonControlTypeId,
        UIA_SplitButtonControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_CheckBoxControlTypeId,
        UIA_HyperlinkControlTypeId,
    ];
    let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    for _ in 0..10 {
        // The first answer after its window opens is only the window: Arke hasn't described what is
        // in it yet.
        if let Ok(focused) = automation.GetFocusedElement() {
            let kind = focused.CurrentControlType()?;
            if focused.CurrentProcessId()? as u32 != process {
                return Ok(Focus::Files);
            }
            if kind == UIA_EditControlTypeId {
                // The search boxes are in the window itself, the others in a toolbar or a box over it.
                let parent = automation.ControlViewWalker()?.GetParentElement(&focused)?;
                let searches = parent.CurrentControlType()? == UIA_WindowControlTypeId && !parent.CurrentNativeWindowHandle()?.is_invalid();
                return Ok(if searches { Focus::Search } else { Focus::Text });
            }
            if kind != UIA_WindowControlTypeId && kind != UIA_PaneControlTypeId {
                return Ok(if CONTROLS.contains(&kind) { Focus::Control } else { Focus::Files });
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(Focus::Files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_whether_a_question_is_about_a_file() {
        let about = |text: &str, name: &str| names_file(&text.to_lowercase(), name);
        assert!(about("Photo.jpeg already exists.\r\nDo you want to replace it?", "photo.jpeg"));
        assert!(about("\"photo.jpeg\" ist bereits vorhanden.", "photo.jpeg"));
        assert!(about(r"C:\a\photo.jpeg", "photo.jpeg"));
        assert!(about("日本語.txt は既に存在します。", "日本語.txt"));
        assert!(!about("notes.txt already exists.", "photo.jpeg"));
        assert!(!about("my_photo.jpeg already exists.", "photo.jpeg"));
        assert!(!about("photo.jpeg2 already exists.", "photo.jpeg"));
        assert!(!about("", "photo.jpeg"));
    }
}
