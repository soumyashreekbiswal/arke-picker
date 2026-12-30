//! Small helpers for looking at and talking to other programs' windows.

use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    System::Threading::*,
    UI::{
        Input::KeyboardAndMouse::{SendInput, INPUT},
        WindowsAndMessaging::*,
    },
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Sends a message without ever hanging on a stuck program. None: refused or not handled in time.
pub unsafe fn send(h: HWND, msg: u32, w: usize, l: isize) -> Option<usize> {
    let mut result = 0;
    (SendMessageTimeoutW(h, msg, w, l, SMTO_ABORTIFHUNG, 1000, &mut result) != 0).then_some(result)
}

pub unsafe fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub unsafe fn children(parent: HWND) -> Vec<HWND> {
    let mut list = Vec::new();
    let mut child = FindWindowExW(parent, null_mut(), null(), null());
    while !child.is_null() {
        list.push(child);
        child = FindWindowExW(parent, child, null(), null());
    }
    list
}

/// Every window inside `parent` that `wanted` accepts, outermost first.
pub unsafe fn find_all(parent: HWND, wanted: &dyn Fn(HWND) -> bool) -> Vec<HWND> {
    let mut list = Vec::new();
    for child in children(parent) {
        if wanted(child) {
            list.push(child);
        }
        list.extend(find_all(child, wanted));
    }
    list
}

pub unsafe fn find(parent: HWND, class: &str) -> Option<HWND> {
    for child in children(parent) {
        if class_of(child) == class {
            return Some(child);
        }
        if let Some(found) = find(child, class) {
            return Some(found);
        }
    }
    None
}

pub unsafe fn text_of(h: HWND) -> String {
    start_of_text(h, 4096)
}

unsafe fn start_of_text(h: HWND, room: usize) -> String {
    let mut buf = vec![0u16; room];
    let n = send(h, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize).unwrap_or(0);
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

pub unsafe fn set_text(h: HWND, text: &str) -> bool {
    let wanted = wide(text);
    // One more than needed, to notice a longer text. A list of many files can be very long.
    send(h, WM_SETTEXT, 0, wanted.as_ptr() as isize).is_some() && start_of_text(h, wanted.len() + 1) == text
}

pub unsafe fn process_of(h: HWND) -> u32 {
    let mut id = 0;
    GetWindowThreadProcessId(h, &mut id);
    id
}

pub unsafe fn exe_of(process: u32) -> Option<String> {
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
    if handle.is_null() {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
    CloseHandle(handle);
    (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

/// Brings a window to the front. Windows only lets the program in use do that. Having sent the
/// latest input counts as being in use, so this sends a mouse event that does nothing (PowerToys
/// does the same), and joins the input of the program in front for a moment.
pub unsafe fn bring_to_front(h: HWND) {
    if IsIconic(h) != 0 {
        ShowWindowAsync(h, SW_RESTORE);
    }
    let nothing: INPUT = std::mem::zeroed();
    SendInput(1, &nothing, size_of::<INPUT>() as i32);
    let front = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
    let me = GetCurrentThreadId();
    let joined = front != 0 && front != me && AttachThreadInput(me, front, 1) != 0;
    SetForegroundWindow(h);
    if joined {
        AttachThreadInput(me, front, 0);
    }
}
