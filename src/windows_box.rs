//! The Windows Open/Save/folder box: recognising it, making it invisible, and answering it.
//!
//! The box stays open and working the whole time; it is only drawn fully transparent. The program
//! that opened it gets its answer from Windows as usual, and nothing is loaded into it.

use crate::{i18n::{self, Key}, win::*};
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

const OPEN_NAME: i32 = 1148;
const OPEN_TYPES: i32 = 1136;
const FOLDER_NAME: i32 = 1152;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Open,
    Save,
    Folder,
}

#[derive(Clone, Copy)]
pub struct WindowsBox {
    pub window: HWND,
    pub kind: Kind,
    pub owner: HWND,
    name: HWND,
}

impl WindowsBox {
    #[cfg(test)]
    pub fn none() -> Self {
        Self { window: null_mut(), kind: Kind::Save, owner: null_mut(), name: null_mut() }
    }

    /// Recognises the box by its parts. None for message boxes and old-style file boxes.
    pub unsafe fn recognise(h: HWND) -> Option<Self> {
        if h.is_null() || class_of(h) != "#32770" {
            return None;
        }
        let view = children(h).into_iter().find(|&c| class_of(c) == "DUIViewWndClassName")?;
        let (open, folder) = (GetDlgItem(h, OPEN_NAME), GetDlgItem(h, FOLDER_NAME));
        let (kind, name) = if !open.is_null() {
            (Kind::Open, find(open, "Edit")?)
        } else if !folder.is_null() {
            (Kind::Folder, folder)
        } else {
            (Kind::Save, find(view, "Edit")?)
        };
        Some(Self { window: h, kind, owner: GetWindow(h, GW_OWNER), name })
    }

    /// Windows also takes the box off the screen while the window it belongs to is minimised.
    pub unsafe fn is_open(&self) -> bool {
        IsWindow(self.window) != 0 && (IsWindowVisible(self.window) != 0 || IsIconic(self.owner) != 0)
    }

    /// Makes the box invisible and lets clicks through. False if Windows doesn't allow it, which
    /// is the case for programs running as administrator.
    pub unsafe fn hide(&self) -> bool {
        make_invisible(self.window)
    }

    pub unsafe fn show(&self) {
        make_visible(self.window);
    }

    /// The folder it starts in, once its address bar shows one.
    pub unsafe fn address(&self) -> Option<String> {
        let bar = find(find(find(self.window, "Address Band Root")?, "Breadcrumb Parent")?, "ToolbarWindow32")?;
        Some(text_of(bar)).filter(|t| !t.is_empty())
    }

    pub unsafe fn file_name(&self) -> String {
        text_of(self.name)
    }

    pub unsafe fn set_file_name(&self, name: &str) -> bool {
        let there = set_text(self.name, name);
        if there && self.kind == Kind::Save {
            // As after typing. A box that saves an open file under another name otherwise doesn't
            // notice the name, and saves over the open file.
            tell_of(GetParent(self.name), &[CBN_EDITUPDATE, CBN_EDITCHANGE]);
        }
        there
    }

    /// The box's own wording for its main button: "Open", "Save", "Select Folder", "Upload"...
    pub unsafe fn ok_text(&self) -> String {
        let text = text_of(GetDlgItem(self.window, IDOK)).replace('&', "");
        if !text.is_empty() {
            return text;
        }
        i18n::tr(match self.kind {
            Kind::Open => Key::ButtonOpen,
            Kind::Save => Key::ButtonSave,
            Kind::Folder => Key::ButtonSelectFolder,
        })
        .into()
    }

    unsafe fn types_list(&self) -> Option<HWND> {
        match self.kind {
            Kind::Open => {
                let list = GetDlgItem(self.window, OPEN_TYPES);
                (!list.is_null() && IsWindowVisible(list) != 0).then_some(list)
            }
            // The other list in a Save box is the file name; only that one has a text field in it.
            Kind::Save => {
                let view = find(self.window, "DUIViewWndClassName")?;
                let lists = find_all(view, &|c| class_of(c) == "ComboBox" && IsWindowVisible(c) != 0);
                lists.into_iter().find(|&c| find(c, "Edit").is_none())
            }
            Kind::Folder => None,
        }
    }

    /// The file types on offer and which one is chosen.
    pub unsafe fn types(&self) -> (Vec<String>, usize) {
        let Some(list) = self.types_list() else { return (Vec::new(), 0) };
        let count = send(list, CB_GETCOUNT, 0, 0).unwrap_or(0).min(200);
        let names = (0..count).map(|i| {
            let len = send(list, CB_GETLBTEXTLEN, i, 0).unwrap_or(0).min(4000);
            let mut buf = vec![0u16; len + 2];
            let n = send(list, CB_GETLBTEXT, i, buf.as_mut_ptr() as isize).unwrap_or(0);
            String::from_utf16_lossy(&buf[..n.min(len)])
        });
        (names.collect(), send(list, CB_GETCURSEL, 0, 0).unwrap_or(0))
    }

    pub unsafe fn choose_type(&self, index: usize) {
        let Some(list) = self.types_list() else { return };
        send(list, CB_SETCURSEL, index, 0);
        // The box only acts on the change when told, as it is after a click in the list.
        tell_of(list, &[CBN_SELCHANGE, CBN_SELENDOK, CBN_CLOSEUP]);
    }

    /// Fills in the answer and presses the box's main button.
    pub unsafe fn accept(&self, answer: &str) -> bool {
        self.set_file_name(answer) && self.press(IDOK)
    }

    pub unsafe fn cancel(&self) {
        self.press(IDCANCEL);
    }

    unsafe fn press(&self, button: i32) -> bool {
        PostMessageW(self.window, WM_COMMAND, button as usize, GetDlgItem(self.window, button) as isize) != 0
    }

    /// Says yes to the box's "replace the file?".
    pub unsafe fn say_yes(question: HWND) {
        let button = GetDlgItem(question, IDYES);
        if button.is_null() {
            const TDM_CLICK_BUTTON: u32 = WM_USER + 102;
            PostMessageW(question, TDM_CLICK_BUTTON, IDYES as usize, 0);
        } else {
            PostMessageW(question, WM_COMMAND, IDYES as usize, button as isize);
        }
    }

    /// A question the box is asking in turn, such as "replace the file?".
    pub unsafe fn question(&self) -> Option<HWND> {
        let popup = GetWindow(self.window, GW_ENABLEDPOPUP);
        (!popup.is_null() && popup != self.window && IsWindowVisible(popup) != 0).then_some(popup)
    }
}

/// Tells the box what happened to one of its lists.
unsafe fn tell_of(list: HWND, events: &[u32]) {
    for &event in events {
        let id = GetDlgCtrlID(list) as usize & 0xFFFF;
        send(GetParent(list), WM_COMMAND, id | (event as usize) << 16, list as isize);
    }
}

/// Draws a window fully transparent, and leaves it nothing to draw should a program undo that:
/// Claude's desktop app takes WS_EX_LAYERED off its box again a third of a second after opening it.
/// Without an area the window itself draws nothing, but Windows would still draw its frame.
pub unsafe fn make_invisible(h: HWND) -> bool {
    let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
    SetWindowLongPtrW(h, GWL_EXSTYLE, style | (WS_EX_LAYERED | WS_EX_TRANSPARENT) as isize);
    if SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA) == 0 {
        return false;
    }
    take_frame_off(h);
    let nothing = CreateRectRgn(0, 0, 0, 0);
    if SetWindowRgn(h, nothing, 0) == 0 {
        DeleteObject(nothing);
    }
    true
}

pub unsafe fn make_visible(h: HWND) {
    put_frame_back(h);
    SetWindowRgn(h, null_mut(), 1);
    SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
    let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
    SetWindowLongPtrW(h, GWL_EXSTYLE, style & !((WS_EX_LAYERED | WS_EX_TRANSPARENT) as isize));
}

const FRAME: isize = (WS_CAPTION | WS_THICKFRAME) as isize;

/// What is taken off is kept with the window itself, so that `recover` can put it back as well.
unsafe fn take_frame_off(h: HWND) {
    let style = GetWindowLongPtrW(h, GWL_STYLE);
    if style & FRAME != 0 {
        // A program can have put part of it on again since the last time.
        let before = GetPropW(h, wide("ArkePickerFrame").as_ptr()) as isize;
        SetPropW(h, wide("ArkePickerFrame").as_ptr(), (before | style & FRAME) as HANDLE);
        set_frame(h, style & !FRAME);
    }
}

unsafe fn put_frame_back(h: HWND) {
    let frame = RemovePropW(h, wide("ArkePickerFrame").as_ptr()) as isize;
    if frame != 0 {
        set_frame(h, GetWindowLongPtrW(h, GWL_STYLE) | frame);
    }
}

unsafe fn set_frame(h: HWND, style: isize) {
    SetWindowLongPtrW(h, GWL_STYLE, style);
    SetWindowPos(h, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
}

unsafe fn is_invisible(h: HWND) -> bool {
    let (mut alpha, mut flags, mut area) = (255, 0, std::mem::zeroed());
    let transparent = GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_LAYERED as isize != 0
        && GetLayeredWindowAttributes(h, null_mut(), &mut alpha, &mut flags) != 0
        && flags & LWA_ALPHA != 0
        && alpha == 0;
    transparent || GetWindowRgnBox(h, &mut area) == NULLREGION
}

const BARELY: u8 = 254;

/// Draws a window very slightly see-through, which can't be told by eye. False if it was left alone.
pub unsafe fn make_see_through(h: HWND) -> bool {
    let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
    if style & WS_EX_LAYERED as isize != 0 {
        return false;
    }
    SetWindowLongPtrW(h, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
    SetLayeredWindowAttributes(h, 0, BARELY, LWA_ALPHA) != 0
}

/// Undoes that, and nothing else.
pub unsafe fn make_solid(h: HWND) {
    let (mut alpha, mut flags) = (0, 0);
    let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
    if style & WS_EX_LAYERED as isize != 0 && GetLayeredWindowAttributes(h, null_mut(), &mut alpha, &mut flags) != 0 && (alpha, flags) == (BARELY, LWA_ALPHA) {
        SetWindowLongPtrW(h, GWL_EXSTYLE, style & !(WS_EX_LAYERED as isize));
    }
}

/// The extension a file type stands for: "txt" for "Text files (*.txt)", none for "All files (*.*)".
pub fn extension_of(file_type: &str) -> Option<String> {
    let after = &file_type[file_type.find("*.")? + 2..];
    let extension: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
    (!extension.is_empty()).then_some(extension)
}

/// Shows any box left invisible by an earlier run that was ended the hard way.
pub unsafe fn recover() {
    if let Some(arke) = crate::arke::window() {
        make_solid(arke);
    }
    let class = wide("#32770");
    let mut h = FindWindowExW(null_mut(), null_mut(), class.as_ptr(), std::ptr::null());
    while !h.is_null() {
        if let Some(found) = WindowsBox::recognise(h).filter(|b| is_invisible(b.window)) {
            found.show();
        }
        h = FindWindowExW(null_mut(), h, class.as_ptr(), std::ptr::null());
    }
}

/// The path in an address bar's text, whatever language "Address:" is in.
pub fn path_in(address: &str) -> Option<String> {
    let bytes = address.as_bytes();
    let drive = (1..bytes.len().saturating_sub(1)).find(|&i| bytes[i] == b':' && bytes[i + 1] == b'\\' && bytes[i - 1].is_ascii_alphabetic());
    let start = drive.map(|i| i - 1).or_else(|| address.find(r"\\"))?;
    Some(address[start..].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_path_in_the_address_bar() {
        assert_eq!(path_in(r"Address: C:\Windows\Web").as_deref(), Some(r"C:\Windows\Web"));
        assert_eq!(path_in(r"Adresse : D:\").as_deref(), Some(r"D:\"));
        assert_eq!(path_in(r"地址: C:\文档").as_deref(), Some(r"C:\文档"));
        assert_eq!(path_in(r"Address: \\nas\share").as_deref(), Some(r"\\nas\share"));
        assert_eq!(path_in("Address: Documents"), None);
        assert_eq!(path_in(""), None);
    }

    #[test]
    fn reads_the_extension_of_a_file_type() {
        assert_eq!(extension_of("Text files (*.txt)").as_deref(), Some("txt"));
        assert_eq!(extension_of("JPEG (*.jpg;*.jpeg)").as_deref(), Some("jpg"));
        assert_eq!(extension_of("All files (*.*)"), None);
        assert_eq!(extension_of("PDF"), None);
    }
}
