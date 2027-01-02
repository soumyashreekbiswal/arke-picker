//! Talks to Arke through its documented interface (docs/integration.md in Arke's repository):
//! `WM_COPYDATA` questions, answered by a `WM_COPYDATA` of Arke's own.

use crate::win::{exe_of, process_of, send, wide};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{DataExchange::COPYDATASTRUCT, Diagnostics::ToolHelp::*},
    UI::WindowsAndMessaging::*,
};

/// "ARKE", the marker on every message of the interface.
const MARKER: usize = 0x454B_5241;
const LONGEST_REPLY: u32 = 64 << 20;

thread_local! {
    static WAITING: Cell<bool> = const { Cell::new(false) };
    static REPLY: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// What the Arke window used last is showing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub window: usize,
    pub tabs: usize,
    pub tab: usize,
    /// The folder in the active pane; None on Home, in search results, in an archive...
    pub folder: Option<String>,
    /// A folder or search results: what is listed can be picked.
    pub lists_files: bool,
    pub selection: Vec<String>,
    pub renaming: bool,
}

/// What our window does with a `WM_COPYDATA`. Anything but the reply being waited for is ignored.
pub unsafe fn on_copydata(l: LPARAM) -> LRESULT {
    let data = &*(l as *const COPYDATASTRUCT);
    if !WAITING.get() || data.dwData != MARKER || data.lpData.is_null() || data.cbData > LONGEST_REPLY {
        return 0;
    }
    REPLY.set(std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize).to_vec());
    1
}

pub unsafe fn window() -> Option<HWND> {
    let h = FindWindowW(wide("ArkeWindow").as_ptr(), null());
    (!h.is_null()).then_some(h)
}

unsafe fn ask(me: HWND, request: Value) -> Option<Value> {
    if WAITING.get() {
        return None;
    }
    let request = request.to_string();
    let data = COPYDATASTRUCT { dwData: MARKER, cbData: request.len() as u32, lpData: request.as_ptr() as *mut c_void };
    REPLY.take();
    WAITING.set(true);
    // The reply arrives in `on_copydata` during this call.
    let sent = send(window()?, WM_COPYDATA, me as usize, &data as *const _ as isize);
    WAITING.set(false);
    let reply = REPLY.take();
    sent?;
    serde_json::from_slice(&reply).ok()
}

pub unsafe fn view(me: HWND) -> Option<View> {
    window()?;
    parse(&ask(me, json!({"v": 1, "cmd": "state"}))?)
}

fn open_request(folder: &str, new_tab: bool) -> Value {
    json!({"v": 1, "cmd": "open", "path": folder, "new_tab": new_tab})
}

pub unsafe fn open(me: HWND, folder: &str, new_tab: bool) -> bool {
    ask(me, open_request(folder, new_tab)).is_some_and(|r| r["ok"] == true)
}

/// Opens a window on `folder` when Arke has none to ask. Not as plain `arke.exe <folder>`: Arke
/// ignores that when the same folder comes more than a few times within seconds, in case it is
/// going round in circles with the shell.
pub fn start(exe: &str, folder: &str) -> bool {
    let request = open_request(folder, true).to_string();
    let none = std::process::Stdio::null;
    std::process::Command::new(exe).args(["--api", &request]).stdin(none()).stdout(none()).stderr(none()).spawn().is_ok()
}

/// Runs one of Arke's own commands, which leaves its window where it is. False if it has no such
/// command. It carries them out a moment later, and not before its window is up again if that is
/// minimised.
pub unsafe fn run(me: HWND, command: &str) -> bool {
    ask(me, json!({"v": 1, "cmd": "run", "id": command})).is_some_and(|r| r["ok"] == true)
}

/// Arke's program file, if it is running (it stays in the background with no window open).
unsafe fn running_exe() -> Option<String> {
    if let Some(h) = window() {
        return exe_of(process_of(h));
    }
    let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if list == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entry: PROCESSENTRY32W = std::mem::zeroed();
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let (mut found, mut more) = (None, Process32FirstW(list, &mut entry));
    while more != 0 && found.is_none() {
        let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
        if String::from_utf16_lossy(&entry.szExeFile[..end]).eq_ignore_ascii_case("arke.exe") {
            found = exe_of(entry.th32ProcessID);
        }
        more = Process32NextW(list, &mut entry);
    }
    CloseHandle(list);
    found
}

/// The Arke to use, and whether it is running. If not, it is the one this program is kept next to.
pub unsafe fn exe() -> (Option<String>, bool) {
    let running = running_exe();
    let is_running = running.is_some();
    let exe = running.or_else(|| {
        let beside = std::env::current_exe().ok()?.with_file_name("arke.exe");
        beside.is_file().then(|| beside.to_str().map(str::to_string))?
    });
    (exe, is_running)
}

/// A menu, tooltip or other popup of Arke's is on screen.
pub unsafe fn popup_open() -> bool {
    let class = wide("ArkeWindow.Popup");
    let mut h = FindWindowExW(null_mut(), null_mut(), class.as_ptr(), null());
    while !h.is_null() {
        if IsWindowVisible(h) != 0 {
            return true;
        }
        h = FindWindowExW(null_mut(), h, class.as_ptr(), null());
    }
    false
}

fn active(list: &Value) -> Option<(usize, &Value)> {
    list.as_array()?.iter().enumerate().find(|(_, item)| item["active"] == true)
}

fn parse(state: &Value) -> Option<View> {
    let (_, window) = active(&state["windows"])?;
    let (tab, shown) = active(&window["tabs"])?;
    let (_, pane) = active(&shown["panes"])?;
    let location = &pane["location"];
    let is_folder = location["kind"] == "folder";
    let lists_files = is_folder || location["kind"] == "search";
    Some(View {
        window: usize::from_str_radix(window["hwnd"].as_str()?.trim_start_matches("0x"), 16).ok()?,
        tabs: window["tabs"].as_array()?.len(),
        tab,
        folder: location["path"].as_str().filter(|_| is_folder).map(str::to_string),
        lists_files,
        selection: pane["selection"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect(),
        renaming: pane["rename"].is_object(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_active_pane() {
        let state = json!({"v": 1, "windows": [
            {"hwnd": "0x5206B2", "active": true, "tabs": [
                {"active": false, "panes": [{"active": true, "location": {"kind": "home"}, "selection": []}]},
                {"active": true, "panes": [
                    {"active": false, "location": {"kind": "folder", "path": "C:\\no"}, "selection": []},
                    {"active": true, "location": {"kind": "folder", "path": "D:\\Wörk"}, "selection": ["D:\\Wörk\\a.txt"], "rename": {"text": "a"}}]}]},
            {"hwnd": "0x1", "active": false, "tabs": []}]});
        let view = parse(&state).unwrap();
        assert_eq!((view.window, view.tabs, view.tab, view.renaming), (0x5206B2, 2, 1, true));
        assert_eq!(view.folder.as_deref(), Some("D:\\Wörk"));
        assert_eq!(view.selection, ["D:\\Wörk\\a.txt"]);
    }

    #[test]
    fn only_a_plain_folder_counts_as_one() {
        for location in [json!({"kind": "home"}), json!({"kind": "search", "query": "x", "path": "C:\\docs"}), json!({"kind": "archive", "path": "C:\\a.zip"})] {
            let state = json!({"windows": [{"hwnd": "0x1", "active": true, "tabs": [{"active": true, "panes": [{"active": true, "location": location}]}]}]});
            assert_eq!(parse(&state).unwrap().folder, None);
        }
        assert_eq!(parse(&json!({"v": 1, "windows": []})), None);
        assert_eq!(parse(&json!({"v": 1, "error": {"code": "x"}})), None);
    }
}
