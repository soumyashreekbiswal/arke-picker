//! Arke Picker: uses Arke in place of the Windows Open, Save and folder boxes.
//!
//! When a program opens such a box, the box is made invisible and Arke comes up at the same
//! folder, with a bar for the file name and buttons. The answer is then filled into the invisible
//! box, so the program gets it from Windows as always. Nothing is loaded into other programs.
//! If anything goes wrong on the way, the Windows box is simply shown again.
//!
//! It is kept next to arke.exe and has no window or icon of its own. Opening it switches it on, now
//! and at every sign-in; opening it again offers to switch it off.
#![windows_subsystem = "windows"]

mod arke;
mod bar;
mod i18n;
mod pointed;
mod win;
mod windows_box;

use bar::{Button, Look};
use i18n::Key;
use pointed::{Focus, Pointed};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    path::Path,
    ptr::{null, null_mut},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use win::*;
use windows_box::{Kind, WindowsBox};
use windows_sys::Win32::{
    Foundation::*,
    System::{LibraryLoader::*, Registry::*},
    UI::{
        Accessibility::*,
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::*,
        Shell::*,
        WindowsAndMessaging::*,
    },
};

const NAME: &str = "Arke Picker";
const WINDOW_CLASS: &str = "ArkePickerWindow";
/// A double click in Arke's file list, at the point in wParam and lParam.
const WM_DOUBLE_CLICK: u32 = WM_APP + 3;
/// Esc or Enter was pressed in Arke; wParam is the key, with the Focus it was pressed in above it.
const WM_KEY: u32 = WM_APP + 4;
/// A single click there while saving, at the point in wParam and lParam.
const WM_CLICK: u32 = WM_APP + 5;
/// A click where Arke's close button is, at the point in wParam and lParam.
const WM_CLOSE_CLICK: u32 = WM_APP + 6;
/// Marks the clicks this program passes on to Arke itself.
const PASSED_ON: usize = 0x4152_4B50;
const TICK: usize = 1;
const RETURN: usize = 2;
const SETTLE: usize = 3;
const TIDY: usize = 4;
const SOLID: usize = 5;
const RETURN_CHECKS: u32 = 8;
const ENTER_KEY: i32 = 1;
const ESC_KEY: i32 = 2;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// Waiting for the box to say which folder it is in.
    Reading,
    /// Waiting for Arke to show that folder.
    Opening,
    Picking,
    /// The answer is given; waiting for the box to close.
    Closing,
}

#[derive(Clone)]
struct Session {
    windows: WindowsBox,
    /// The program that opened the box.
    program: u32,
    phase: Phase,
    since: Instant,
    /// What the address bar says while that is no folder's path, since when, and the user's own folder
    /// it names.
    named: Option<(String, Instant, Option<String>)>,
    folder: String,
    /// Arke as it was before, to put it back afterwards. None: it had no window open.
    before: Option<arke::View>,
    was_minimised: bool,
    /// The window that was right above Arke's.
    above: HWND,
    /// The pick this one came right after, whose tab it takes over.
    follows: Option<Box<Session>>,
    /// Arke's window and the tab opened in it for this.
    arke: HWND,
    tab: usize,
    /// Arke was asked for a copy of the user's tab, as it had opened none of its own.
    copied: bool,
    view: arke::View,
    picking_since: Option<Instant>,
    /// Arke's window is there, as opposed to minimised, and when it last was minimised.
    up: bool,
    went_down: Option<Instant>,
    /// Of Arke and the bar, the bar was used last.
    in_bar: bool,
    /// The one file last taken over from Arke's selection into the name field, or that was
    /// selected before the user could have clicked it.
    named_after: Option<String>,
    /// Whether the box takes more than one file, once it has said so.
    takes_many: Arc<OnceLock<bool>>,
    types: Vec<String>,
    file_type: usize,
    /// The box's own wording for its main button.
    ok: String,
    questioned: bool,
    /// The file the bar is asking about replacing.
    replacing: Option<String>,
    /// The file the user agreed to replace, until Windows has asked about it as well.
    replace: Option<String>,
    /// Whether the question that Windows asks is about that file.
    about_it: Option<Arc<OnceLock<bool>>>,
    /// The folder a folder box still has to arrive in before it can be told to take it.
    arriving: Option<String>,
    /// A double click being looked into.
    clicked: Option<Click>,
    /// What a single click was on.
    pressed: Option<pointed::Answer>,
    /// How long Arke may take to open, and later the box over the answer.
    patience: Duration,
}

#[derive(Clone, Copy)]
struct Held {
    window: HWND,
    /// When it was first seen shown without all of its parts.
    unfinished: Option<Instant>,
}

#[derive(Clone)]
struct Click {
    at: POINT,
    since: Instant,
    under: pointed::Answer,
}

/// What Arke is to be like again after a pick, one thing after the other.
#[derive(Clone, Copy)]
struct Closing {
    arke: HWND,
    /// How many tabs stay. With none the window goes.
    tabs: usize,
    /// The one that was in use.
    tab: Option<usize>,
    switched: bool,
    minimise: bool,
    minimised: bool,
    since: Instant,
}

thread_local! {
    static MAIN: Cell<HWND> = const { Cell::new(null_mut()) };
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    /// Boxes the user wants to see as they are, or that Arke couldn't stand in for.
    static LEAVE_ALONE: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
    /// Invisible boxes whose turn hasn't come: still being put together, or opened while Arke is
    /// standing in for another one. An invisible box is either in here or the one of the session.
    static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
    /// The window in use before a box came up.
    static LAST_FRONT: Cell<HWND> = const { Cell::new(null_mut()) };
    /// The program to go back to after a pick, and how many more times to check on that.
    static RETURN_TO: Cell<(HWND, u32)> = const { Cell::new((null_mut(), 0)) };
    /// Arke's window that was told to close a tab after the last pick, how many that leaves (none:
    /// the window closes), and when.
    static CLOSING: Cell<Option<Closing>> = const { Cell::new(None) };
    /// Arke's window while it is drawn very slightly see-through.
    static SEE_THROUGH: Cell<HWND> = const { Cell::new(null_mut()) };
    /// The browser window that stays on top until Arke's first window is there.
    static KEPT_UP: Cell<HWND> = const { Cell::new(null_mut()) };
    static ENTER_ON: Cell<bool> = const { Cell::new(false) };
    static ESC_ON: Cell<bool> = const { Cell::new(false) };
    static HOOKS: Cell<(HWINEVENTHOOK, HHOOK)> = const { Cell::new((null_mut(), null_mut())) };
    static LAST_CLICK: Cell<(u32, i32, i32)> = const { Cell::new((0, 0, 0)) };
    static SWALLOW_UP: Cell<bool> = const { Cell::new(false) };
    /// The mouse has been used since picking began.
    static CLICKED: Cell<bool> = const { Cell::new(false) };
}

/// Every invisible box, for showing them again if this program crashes.
static HIDDEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn session() -> Option<Session> {
    SESSION.with_borrow(|s| s.clone())
}

fn change(f: impl FnOnce(&mut Session)) {
    SESSION.with_borrow_mut(|s| s.as_mut().map(f));
}

fn enter_phase(phase: Phase) {
    change(|s| (s.phase, s.since) = (phase, Instant::now()));
}

// ---------------------------------------------------------------- noticing a box

unsafe fn is_arkes(h: HWND) -> bool {
    exe_of(process_of(h)).is_some_and(|exe| exe.to_lowercase().ends_with(r"\arke.exe"))
}

/// The process a box was opened from. Browsers show each box from a helper process of its own,
/// so it is the window behind the box that tells.
unsafe fn program_of(h: HWND) -> u32 {
    let owner = GetWindow(h, GW_OWNER);
    process_of(if owner.is_null() { h } else { owner })
}

fn is_left_alone(h: HWND) -> bool {
    LEAVE_ALONE.with_borrow(|list| list.contains(&h))
}

fn is_held(h: HWND) -> bool {
    HELD.with_borrow(|held| held.iter().any(|other| other.window == h))
}

fn held() -> Vec<HWND> {
    HELD.with_borrow(|held| held.iter().map(|other| other.window).collect())
}

fn note_hidden(h: HWND, hidden: bool) {
    if let Ok(mut list) = HIDDEN.lock() {
        list.retain(|&other| other != h as usize);
        if hidden {
            list.push(h as usize);
        }
    }
}

/// Makes a box invisible until its turn comes. Not if Windows doesn't allow that.
unsafe fn hold(h: HWND) {
    if !windows_box::make_invisible(h) {
        return;
    }
    note_hidden(h, true);
    if !is_held(h) {
        HELD.with_borrow_mut(|held| held.push(Held { window: h, unfinished: None }));
    }
    // In case Windows never tells that the box was shown.
    SetTimer(MAIN.get(), SETTLE, 200, None);
}

fn let_go(h: HWND) {
    HELD.with_borrow_mut(|held| held.retain(|other| other.window != h));
}

unsafe fn reveal(h: HWND) {
    let_go(h);
    note_hidden(h, false);
    windows_box::make_visible(h);
}

/// Whether a box opened now gets its turn after the one Arke is standing in for. Another
/// program's doesn't: whoever opened that would see nothing happen.
unsafe fn comes_next(h: HWND) -> bool {
    session().is_some_and(|s| program_of(h) == s.program || !s.windows.is_open())
}

unsafe fn can_wait(h: HWND) -> bool {
    comes_next(h) && WindowsBox::recognise(h).is_some() && !is_left_alone(h) && !is_arkes(h)
}

/// Whether a box is shown without the parts of a file box. They get a second to turn up. After
/// that it is something else, or one that Windows itself left without a name field, which now and
/// then happens when several open at the same moment.
unsafe fn is_unfinished(h: HWND) -> bool {
    WindowsBox::recognise(h).is_none()
        && HELD.with_borrow_mut(|held| {
            let this = held.iter_mut().find(|other| other.window == h);
            this.is_some_and(|this| this.unfinished.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(1))
        })
}

/// Gives the held boxes their turn, and shows those that aren't going to get one.
unsafe fn settle() {
    let mut soon = false;
    for h in held() {
        if IsWindow(h) == 0 {
            let_go(h);
            note_hidden(h, false);
        } else if !is_held(h) || IsWindowVisible(h) == 0 {
            // Its turn has come in the meantime, or it isn't shown yet.
        } else if is_unfinished(h) {
            soon = true;
        } else if !can_wait(h) {
            let_go(h);
            consider(h);
            if !is_held(h) && !session().is_some_and(|s| s.windows.window == h) {
                reveal(h);
            }
        }
    }
    if HELD.with_borrow(Vec::is_empty) {
        KillTimer(MAIN.get(), SETTLE);
    } else {
        SetTimer(MAIN.get(), SETTLE, if soon { 30 } else { 200 }, None);
    }
}

unsafe fn consider(h: HWND) {
    if is_left_alone(h) || SESSION.with_borrow(Option::is_some) {
        return;
    }
    let Some(windows) = WindowsBox::recognise(h) else { return };
    if IsWindowVisible(h) == 0 || is_arkes(h) || !windows.hide() {
        return;
    }
    if SESSION.with_borrow(Option::is_some) {
        // Another box came in while this one was being made invisible.
        return hold(h);
    }
    let_go(h);
    note_hidden(h, true);
    SESSION.set(Some(Session {
        windows,
        program: program_of(h),
        phase: Phase::Reading,
        since: Instant::now(),
        named: None,
        folder: String::new(),
        before: None,
        was_minimised: false,
        above: null_mut(),
        follows: None,
        arke: null_mut(),
        tab: 0,
        copied: false,
        view: arke::View::default(),
        picking_since: None,
        up: false,
        went_down: None,
        in_bar: false,
        named_after: None,
        takes_many: Arc::default(),
        types: Vec::new(),
        file_type: 0,
        ok: String::new(),
        questioned: false,
        replacing: None,
        replace: None,
        about_it: None,
        arriving: None,
        clicked: None,
        pressed: None,
        patience: Duration::from_secs(3),
    }));
    SetTimer(MAIN.get(), TICK, 15, None);
}

/// Catches a file box while its parts are being created, so that it never flashes up.
unsafe fn catch_early(part: HWND) {
    if class_of(part) != "DUIViewWndClassName" {
        return;
    }
    let whole = GetParent(part);
    // On a busy PC this can come so late that the box is on screen already.
    if IsWindowVisible(whole) == 0 {
        // Windows has given an old number to a new box.
        LEAVE_ALONE.with_borrow_mut(|list| list.retain(|&h| h != whole));
    }
    let has_a_turn = session().is_none_or(|s| s.windows.window != whole && comes_next(whole));
    if has_a_turn && class_of(whole) == "#32770" && !is_left_alone(whole) && !is_arkes(whole) {
        hold(whole);
    }
}

unsafe extern "system" fn on_window_event(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW || h.is_null() {
        return;
    }
    match event {
        EVENT_OBJECT_CREATE => catch_early(h),
        EVENT_OBJECT_SHOW => match session() {
            _ if is_held(h) => settle(),
            None => consider(h),
            // Already answered in the bar, so the box's own question needn't be seen.
            Some(s) if s.replace.is_some() && s.phase == Phase::Closing && GetWindow(h, GW_OWNER) == s.windows.window => {
                windows_box::make_invisible(h);
            }
            Some(s) if s.windows.window != h && can_wait(h) => hold(h),
            _ => {}
        },
        EVENT_SYSTEM_FOREGROUND => {
            let Some(s) = session() else {
                if class_of(h) != "#32770" {
                    LAST_FRONT.set(h);
                }
                return consider(h);
            };
            if s.phase != Phase::Picking {
                return;
            }
            if s.up && IsIconic(s.arke) != 0 {
                // Arke has just been minimised, and this is only the window that was next in line.
                return follow_arke(&s, false);
            }
            let front = GetForegroundWindow();
            if process_of(h) == process_of(s.arke) {
                place_bar(s.arke);
                if name_goes_first(&s) {
                    back_to_typing();
                }
            } else if !front.is_null() && front != h {
                // Already out of date.
            } else if h == s.windows.window || is_held(h) {
                if s.went_down.is_some_and(|at| at.elapsed() < Duration::from_millis(600)) {
                    // Arke was minimised, and Windows went on to the next window by itself.
                    show_program(&s);
                } else {
                    // Something activated the invisible box, for example a click on its program.
                    back_to_picking(&s);
                }
            } else if IsWindowVisible(h) == 0 {
                // A box that has been answered and closed since. This can come that late.
            } else if process_of(h) == s.program && IsIconic(s.arke) == 0 && s.went_down.is_none() && (just_opened(&s) || IsWindowEnabled(h) == 0) {
                // The box before this one has closed, and its program comes to the front late. Or
                // this is the window waiting for the box, where nothing else can be done.
                back_to_picking(&s);
            } else {
                bar::hide();
                set_enter_key(false);
                set_esc_key(false);
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn on_arke_moved(_: HWINEVENTHOOK, _: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW && bar::is_shown() && session().is_some_and(|s| s.arke == h && s.phase == Phase::Picking) {
        place_bar(h);
    }
}

/// Chromium browsers take a page whose window is completely covered for hidden, and cancel what a
/// web app was asking the user for. A window that can be seen through doesn't count as covering it.
unsafe fn keep_page_alive(s: &Session, arke: HWND) {
    if SEE_THROUGH.get() != arke && is_browsers(s.windows.owner) && windows_box::make_see_through(arke) {
        SEE_THROUGH.set(arke);
    }
}

unsafe fn is_browsers(h: HWND) -> bool {
    class_of(h).starts_with("Chrome_WidgetWin")
}

/// Arke's first window shows itself before anything can be done about it, and one that is maximised
/// covers the browser. So that one comes up behind it.
unsafe fn keep_browser_up(s: &Session) {
    let h = s.windows.owner;
    if is_browsers(h) && !is_topmost(h) {
        KEPT_UP.set(h);
        SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

unsafe fn let_browser_down() {
    let h = KEPT_UP.replace(null_mut());
    if IsWindow(h) != 0 {
        SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

/// Not while the next box is using Arke already.
unsafe fn make_arke_solid() {
    KillTimer(MAIN.get(), SOLID);
    if session().is_none() {
        let arke = SEE_THROUGH.replace(null_mut());
        if IsWindow(arke) != 0 {
            windows_box::make_solid(arke);
        }
    }
}

/// Puts the bar over Arke, or takes it away while Arke is minimised.
unsafe fn place_bar(arke: HWND) {
    if IsIconic(arke) != 0 {
        bar::hide();
    } else {
        bar::show_over(arke);
    }
}

/// Arke was minimised or brought back, and the bar goes with it.
unsafe fn follow_arke(s: &Session, up: bool) {
    change(|s| s.up = up);
    let front = GetForegroundWindow();
    if up {
        change(|s| s.went_down = None);
        if front.is_null() || front == s.arke || front == bar::window() {
            place_bar(s.arke);
        }
        return;
    }
    change(|s| s.went_down = Some(Instant::now()));
    bar::hide();
    set_enter_key(false);
    set_esc_key(false);
    // The next window in line may be one that isn't meant to be used now.
    if front.is_null() || [s.arke, bar::window(), s.windows.window].contains(&front) || is_held(front) {
        show_program(s);
    }
}

/// Not if it is minimised as well, as with Win+M.
unsafe fn show_program(s: &Session) {
    if let Some(program) = program_window(s).filter(|&h| IsIconic(h) == 0) {
        bring_to_front(program);
    }
}

/// Back to Arke, or to typing the name if that is what the user was doing.
unsafe fn back_to_picking(s: &Session) {
    bring_to_front(s.arke);
    place_bar(s.arke);
    if s.in_bar {
        back_to_typing();
    }
}

unsafe fn back_to_typing() {
    bring_to_front(bar::window());
    SetFocus(bar::edit());
}

fn just_opened(s: &Session) -> bool {
    s.picking_since.is_some_and(|at| at.elapsed() < Duration::from_secs(1))
}

/// Arke comes to the front by itself when its tab opens, sometimes more than once. While saving,
/// the name field is the place to be until the user clicks somewhere.
fn name_goes_first(s: &Session) -> bool {
    s.windows.kind == Kind::Save && just_opened(s) && !CLICKED.get()
}

// ---------------------------------------------------------------- one pick, step by step

/// The folder a box starts in when its address bar shows no path that exists. Windows can show the
/// user's own folders by name only, and the bar stays empty until the box knows where it is, so such
/// a name only has to hold for a moment. With anything else, a path may still follow.
unsafe fn folder_by_name(address: &str, named: Option<String>, steady: Duration, waited: Duration) -> Option<String> {
    if waited > Duration::from_millis(400) {
        return named.or_else(|| path_of(&FOLDERID_Downloads));
    }
    named.filter(|_| steady >= Duration::from_millis(45) && windows_box::path_in(address).is_none())
}

/// The folder an address bar means when it shows only a name, such as "Address: Documents". Windows
/// shows the user's own folders this way, and in its own language: a folder called Documents can be "地址: 文档".
unsafe fn named_folder(address: &str) -> Option<String> {
    let folders = [FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Desktop, FOLDERID_Pictures, FOLDERID_Music, FOLDERID_Videos, FOLDERID_Profile];
    let paths = folders.iter().filter_map(|id| path_of(id));
    paths.into_iter().find(|path| shows_name(address, &file_name(path)) || shows_name(address, &windows_name(path)))
}

fn shows_name(address: &str, name: &str) -> bool {
    !name.is_empty() && address.ends_with(&format!(" {name}"))
}

unsafe fn path_of(known: &windows_sys::core::GUID) -> Option<String> {
    let mut text = null_mut();
    let found = SHGetKnownFolderPath(known, 0, null_mut(), &mut text) == 0;
    let path = found.then(|| {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    });
    windows_sys::Win32::System::Com::CoTaskMemFree(text as *const c_void);
    path
}

/// What Windows calls a folder. Empty if it can't say.
unsafe fn windows_name(path: &str) -> String {
    let mut info: SHFILEINFOW = std::mem::zeroed();
    SHGetFileInfoW(wide(path).as_ptr(), 0, &mut info, size_of::<SHFILEINFOW>() as u32, SHGFI_DISPLAYNAME);
    let name = info.szDisplayName;
    String::from_utf16_lossy(name.split(|&c| c == 0).next().unwrap_or_default())
}

/// Whether a folder box has got to the folder it was sent to.
unsafe fn has_arrived(address: &str, folder: &str, waited: Duration) -> bool {
    match windows_box::path_in(address) {
        Some(path) => same_folder(&path, folder),
        // The bar can show a name before the folder has loaded, too.
        None => waited > Duration::from_millis(400) && named_folder(address).is_some_and(|named| same_folder(&named, folder)),
    }
}

fn same_folder(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\').to_lowercase() == b.trim_end_matches('\\').to_lowercase()
}

fn shows(view: &arke::View, folder: &str) -> bool {
    view.folder.as_deref().is_some_and(|f| same_folder(f, folder))
}

/// Whether Arke is still on its way back to what it was before the last pick: the tab opened for it
/// closed, the user's own in use, and minimised if it was. Minimised last, as it does nothing more
/// with its tabs then.
unsafe fn is_closing() -> bool {
    let Some(mut c) = CLOSING.get().filter(|c| IsWindowVisible(c.arke) != 0) else {
        CLOSING.set(None);
        return false;
    };
    let in_time = c.since.elapsed() < Duration::from_millis(1500);
    let view = arke::view(MAIN.get()).filter(|v| v.window as HWND == c.arke);
    if in_time && (c.tabs == 0 || view.as_ref().is_some_and(|v| v.tabs > c.tabs)) {
        return true;
    }
    if let (true, Some(tab), Some(now)) = (in_time, c.tab, view.filter(|v| Some(v.tab) != c.tab)) {
        if !c.switched {
            for _ in 0..now.tab.abs_diff(tab) {
                arke::run(MAIN.get(), if now.tab < tab { "next_tab" } else { "prev_tab" });
            }
            c.switched = true;
            CLOSING.set(Some(c));
        }
        return true;
    }
    if c.minimise && !c.minimised {
        ShowWindowAsync(c.arke, SW_MINIMIZE);
        c.minimised = true;
        CLOSING.set(Some(c));
    }
    if in_time && c.minimise && IsIconic(c.arke) == 0 {
        return true;
    }
    CLOSING.set(None);
    false
}

unsafe fn tick() {
    let Some(s) = session() else {
        KillTimer(MAIN.get(), TICK);
        return;
    };
    // Minimising a window hides its box, and a moment before it counts as minimised. So until there
    // is an answer, only a box that is gone has closed. After that there is no need to wait for it
    // to go, which takes Windows another tenth of a second.
    let closed = if s.phase == Phase::Closing { !s.windows.is_open() } else { IsWindow(s.windows.window) == 0 };
    if closed {
        return finish();
    }
    let waited = s.since.elapsed();
    match s.phase {
        // A tab that is about to close would take the next pick with it.
        Phase::Reading if is_closing() => {}
        Phase::Reading => {
            let address = s.windows.address();
            let folder = address.as_deref().and_then(windows_box::path_in).filter(|p| Path::new(p).is_dir());
            let folder = folder.or_else(|| {
                let address = address?;
                let (_, since, named) = s.named.clone().filter(|(seen, ..)| *seen == address).unwrap_or_else(|| {
                    // Looked up only once, as Windows takes a moment to say what it calls them all.
                    let new = (address.clone(), Instant::now(), named_folder(&address));
                    change(|s| s.named = Some(new.clone()));
                    new
                });
                folder_by_name(&address, named, since.elapsed(), waited)
            });
            match folder {
                Some(folder) => start_arke(&s, folder),
                None if waited > Duration::from_secs(2) => give_up(),
                None => {}
            }
        }
        Phase::Opening => {
            // Arke says yes before it opens the tab, but it was only asked if it showed another folder.
            match arke::view(MAIN.get()).filter(|view| shows(view, &s.folder)) {
                Some(view) if is_its_own(&view, &s) => start_picking(view),
                // The folder was open already, and Arke went to the user's tab. Wherever the pick
                // leads from here, that one is to stay as it is.
                Some(view) if !s.copied && IsIconic(view.window as HWND) == 0 => {
                    if arke::run(MAIN.get(), "duplicate_tab") {
                        change(|s| (s.copied, s.since) = (true, Instant::now()));
                    } else {
                        start_picking(view);
                    }
                }
                // Arke carries out nothing while it is minimised. Only once, as a second time would
                // take a maximised window back to its smaller size.
                Some(view) if !s.copied && !s.up => {
                    ShowWindowAsync(view.window as HWND, SW_RESTORE);
                    change(|s| s.up = true);
                }
                _ if waited > s.patience => give_up(),
                _ => {}
            }
        }
        Phase::Picking => {
            if IsWindow(s.arke) == 0 || IsWindowVisible(s.arke) == 0 {
                // Closing Arke's window is closing the box.
                s.windows.cancel();
                bar::hide();
                enter_phase(Phase::Closing);
            } else if s.up == (IsIconic(s.arke) != 0) {
                follow_arke(&s, !s.up);
            } else if let Some(click) = &s.clicked {
                follow_click(&s, click);
            } else if waited > Duration::from_millis(80) {
                change(|s| s.since = Instant::now());
                refresh();
            }
        }
        Phase::Closing => {
            if let Some(folder) = &s.arriving {
                let address = s.windows.address();
                if address.is_some_and(|address| has_arrived(&address, folder, waited)) {
                    change(|s| s.arriving = None);
                    s.windows.accept("");
                    return;
                }
            }
            let question = s.windows.question();
            if question.is_some() {
                change(|s| (s.questioned, s.since) = (true, Instant::now()));
            }
            if let (Some(question), Some(name)) = (question, &s.replace) {
                let about_it = s.about_it.unwrap_or_else(|| pointed::ask_if_about(question, name));
                match about_it.get() {
                    None => change(|s| s.about_it = Some(about_it)),
                    Some(&yes) => {
                        change(|s| (s.replace, s.about_it) = (None, None));
                        if yes {
                            WindowsBox::say_yes(question);
                        } else {
                            // Something else is the matter, which the user has to see.
                            windows_box::make_visible(question);
                        }
                    }
                }
            } else if question.is_none() && s.questioned && waited > Duration::from_millis(500) {
                // "Replace it? No", or a name Windows didn't accept: carry on picking.
                change(|s| s.questioned = false);
                enter_phase(Phase::Picking);
                back_to_picking(&s);
                if s.in_bar {
                    bar::focus_name();
                }
            } else if waited > s.patience {
                give_up();
            }
        }
    }
}

unsafe fn start_arke(s: &Session, folder: String) {
    let now = arke::view(MAIN.get());
    // Just after signing in, Arke may have to start first, while the PC is busy with everything else.
    let (exe, is_running) = arke::exe();
    let patience = Duration::from_secs(if is_running { 4 } else { 10 });
    let last = s.follows.as_deref().filter(|last| now.as_ref().is_some_and(|v| is_only_addition(v, last) || is_borrowed(v, last)));
    let new_tab = last.is_none_or(|last| now.as_ref().is_some_and(|v| is_borrowed(v, last)));
    // Then there is nothing to open, only a copy to make of the user's tab.
    let there = now.as_ref().is_some_and(|v| shows(v, &folder) && IsWindowVisible(v.window as HWND) != 0);
    let (before, was_minimised, above) = match (last, &now) {
        (Some(last), _) => (last.before.clone(), last.was_minimised, last.above),
        (None, Some(v)) => (now.clone(), IsIconic(v.window as HWND) != 0, window_above(v.window as HWND, s.windows.window)),
        (None, None) => (None, arke::window().is_some_and(|h| IsIconic(h) != 0), null_mut()),
    };
    if let Some(v) = &now {
        keep_page_alive(s, v.window as HWND);
    }
    let asked = there || match (&now, exe) {
        (Some(_), _) => arke::open(MAIN.get(), &folder, new_tab),
        (None, Some(exe)) => {
            keep_browser_up(s);
            AllowSetForegroundWindow(ASFW_ANY);
            arke::start(&exe, &folder)
        }
        _ => false,
    };
    if !asked {
        return give_up();
    }
    let (types, file_type) = s.windows.types();
    bar::set_name(&s.windows.file_name());
    let ok = s.windows.ok_text();
    if s.windows.kind == Kind::Open {
        let takes_many = pointed::ask_takes_many(s.windows.window);
        change(|s| s.takes_many = takes_many);
    }
    change(|s| (s.folder, s.before, s.was_minimised, s.above, s.types, s.file_type, s.ok, s.patience) = (folder, before, was_minimised, above, types, file_type, ok, patience));
    enter_phase(Phase::Opening);
}

/// Whether the tab opened for a pick is still the one in use and the only thing added to Arke.
fn is_only_addition(now: &arke::View, s: &Session) -> bool {
    now.window == s.arke as usize && now.tab == s.tab && now.tabs == s.before.as_ref().map_or(0, |before| before.tabs) + 1
}

/// Whether Arke has a tab, or a window, that is only there for this pick.
fn is_its_own(now: &arke::View, s: &Session) -> bool {
    s.before.as_ref().is_none_or(|before| now.tabs > before.tabs)
}

/// Whether the folder was open in another tab of the user's already, and Arke went there. Only if it
/// couldn't make a copy of that one.
fn is_borrowed(now: &arke::View, s: &Session) -> bool {
    let before = s.before.as_ref().filter(|before| before.tabs == now.tabs && before.tab != now.tab);
    before.is_some() && now.window == s.arke as usize && now.tab == s.tab
}

unsafe fn is_above(h: HWND, other: HWND) -> bool {
    let mut above = GetWindow(other, GW_HWNDPREV);
    while !above.is_null() && above != h {
        above = GetWindow(above, GW_HWNDPREV);
    }
    !above.is_null()
}

/// The next ordinary window above `h`, leaving out `except`. Null when there is none.
unsafe fn window_above(h: HWND, except: HWND) -> HWND {
    let mut above = GetWindow(h, GW_HWNDPREV);
    while !above.is_null() && (above == except || IsWindowVisible(above) == 0) {
        above = GetWindow(above, GW_HWNDPREV);
    }
    // Always-on-top windows are above everything else, and going below one makes a window like it.
    if above.is_null() || is_topmost(above) { null_mut() } else { above }
}

unsafe fn is_topmost(h: HWND) -> bool {
    GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_TOPMOST as isize != 0
}

unsafe fn start_picking(view: arke::View) {
    let h = view.window as HWND;
    // Selected already, so not a click on a file to take its name.
    let selected = Some(&view.selection).filter(|list| list.len() == 1).map(|list| list[0].clone());
    change(|s| (s.named_after, s.follows) = (selected, None));
    change(|s| (s.arke, s.tab, s.view, s.patience) = (h, view.tab, view, Duration::from_secs(3)));
    // What the bar says, before Arke coming to the front can make it show.
    refresh();
    enter_phase(Phase::Picking);
    change(|s| (s.picking_since, s.in_bar) = (Some(Instant::now()), s.windows.kind == Kind::Save));
    let moved = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, null_mut(), Some(on_arke_moved), process_of(h), 0, WINEVENT_OUTOFCONTEXT);
    let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), GetModuleHandleW(null()), 0);
    HOOKS.set((moved, mouse));
    // The last pick may have ended between a mouse button going down and coming up.
    SWALLOW_UP.set(false);
    LAST_CLICK.set((0, 0, 0));
    CLICKED.set(false);
    if let Some(s) = session() {
        keep_page_alive(&s, h);
        // The name field gets the keyboard in a moment. Until then these would get lost.
        set_enter_key(s.windows.kind == Kind::Save);
        set_esc_key(s.windows.kind == Kind::Save);
    }
    let_browser_down();
    unlock_arke();
    bring_to_front(h);
    place_bar(h);
    if session().is_some_and(|s| s.windows.kind == Kind::Save) {
        // As in a Save box: type a name and press Enter.
        bring_to_front(bar::window());
        bar::focus_name();
    }
}

/// Windows locks the window a box belongs to until the box closes. With "Open with" from Arke that
/// is Arke's own, where the user is about to pick. Windows unlocks it once more at the end, which
/// does no harm. It isn't locked again: if the box had just closed, Arke would stay locked for good.
unsafe fn unlock_arke() {
    let Some(s) = session() else { return };
    let mut h = s.windows.owner;
    while !h.is_null() && h != s.arke {
        h = GetWindow(h, GW_OWNER);
    }
    if !h.is_null() {
        EnableWindow(h, 1);
    }
}

/// Something went wrong, or the user asked for it: the Windows box takes over.
unsafe fn give_up() {
    let Some(s) = session() else { return };
    LEAVE_ALONE.with_borrow_mut(|list| {
        list.retain(|&h| IsWindow(h) != 0);
        list.push(s.windows.window);
    });
    end_session();
    s.windows.show();
    // The ones after it come up as Windows boxes too. Arke stands in once one of them is used.
    for h in held() {
        if IsWindowVisible(h) != 0 {
            reveal(h);
        }
    }
    put_arke_back(&s);
    bring_to_front(s.windows.window);
}

/// The window the box was opened from. Some programs give the box no owner, or a hidden one.
unsafe fn program_window(s: &Session) -> Option<HWND> {
    if IsWindowVisible(s.windows.owner) != 0 {
        return Some(s.windows.owner);
    }
    Some(LAST_FRONT.get()).filter(|&h| IsWindowVisible(h) != 0 && process_of(h) == s.program)
}

unsafe fn finish() {
    let Some(mut s) = session() else { return };
    end_session();
    settle();
    if session().is_some() {
        // Another box was waiting. It gets the same tab, so that Arke doesn't go and come back.
        if s.arke.is_null() {
            change(|next| next.follows = s.follows);
        } else {
            s.follows = None;
            change(|next| next.follows = Some(Box::new(s)));
        }
        return;
    }
    // The program first, so that Arke closing its tab doesn't bring up some other window.
    if let Some(program) = program_window(&s) {
        bring_to_front(program);
        RETURN_TO.set((program, RETURN_CHECKS));
        SetTimer(MAIN.get(), RETURN, 50, None);
        // Back behind the windows that covered it, before its tab changes back.
        if IsWindow(s.above) != 0 && !is_topmost(s.above) && s.above != s.arke {
            SetWindowPos(s.arke, s.above, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
    }
    put_arke_back(&s);
}

/// Makes sure the program is still in front once Arke has finished closing.
unsafe fn check_return() {
    let (program, left) = RETURN_TO.get();
    if left == 0 || IsWindow(program) == 0 || session().is_some() {
        KillTimer(MAIN.get(), RETURN);
        return;
    }
    RETURN_TO.set((program, left - 1));
    if process_of(GetForegroundWindow()) != process_of(program) {
        bring_to_front(program);
    }
}

unsafe fn end_session() {
    KillTimer(MAIN.get(), TICK);
    let (moved, mouse) = HOOKS.replace((null_mut(), null_mut()));
    if !moved.is_null() {
        UnhookWinEvent(moved);
    }
    if !mouse.is_null() {
        UnhookWindowsHookEx(mouse);
    }
    set_enter_key(false);
    set_esc_key(false);
    bar::hide();
    let_browser_down();
    if !SEE_THROUGH.get().is_null() {
        // Once the program is in front again for sure. There is no hurry, as nobody can see it.
        SetTimer(MAIN.get(), SOLID, 1000, None);
    }
    if let Some(s) = SESSION.take() {
        note_hidden(s.windows.window, false);
    }
}

/// Closes the tab this opened and goes back to the user's, but leaves alone what the user has opened
/// or gone to since.
unsafe fn put_arke_back(s: &Session) {
    if let Some(last) = &s.follows {
        // This one never got as far as using the tab of the one before.
        return put_arke_back(last);
    }
    if s.arke.is_null() || IsWindow(s.arke) == 0 {
        return;
    }
    let Some(now) = arke::view(MAIN.get()).filter(|v| v.window as HWND == s.arke) else { return };
    let (tabs, tab) = match &s.before {
        Some(before) if is_only_addition(&now, s) => {
            arke::run(MAIN.get(), "close_tab");
            (before.tabs, Some(before.tab))
        }
        Some(before) if is_borrowed(&now, s) => (before.tabs, Some(before.tab)),
        None if now.tabs == 1 => {
            PostMessageW(s.arke, WM_CLOSE, 0, 0);
            (0, None)
        }
        _ => (now.tabs, None),
    };
    CLOSING.set(Some(Closing { arke: s.arke, tabs, tab, switched: false, minimise: s.was_minimised, minimised: false, since: Instant::now() }));
    SetTimer(MAIN.get(), TIDY, 15, None);
}

// ---------------------------------------------------------------- what is picked right now

enum Choice {
    /// Nothing usable; the text says what to do.
    Nothing(&'static str),
    /// What goes into the box's name field, and how to show it.
    Answer(String, String),
    /// "Open" on a folder goes into it.
    GoInto(String, String),
}

fn file_name(path: &str) -> String {
    let name = path.trim_end_matches('\\').rsplit('\\').next().unwrap_or(path);
    if name.ends_with(':') { format!("{name}\\") } else { name.to_string() }
}

/// Where a name typed while saving leads: it can be a full path as well, or one from the folder
/// Arke shows. As in the Windows box, quotes around it keep it from getting the file type's ending.
/// None if there can't be such a file.
fn typed_path(folder: &str, typed: &str) -> Option<String> {
    let typed = typed.trim().replace('/', r"\");
    let inside = typed.strip_prefix('"').and_then(|rest| rest.strip_suffix('"'));
    let mut name = inside.unwrap_or(&typed).trim().to_string();
    if let Some((variable, rest)) = name.strip_prefix('%').and_then(|rest| rest.split_once('%')) {
        if let Ok(value) = std::env::var(variable) {
            name = format!("{value}{rest}");
        }
    }
    if name.is_empty() {
        return None;
    }
    let full = name.starts_with(r"\\") || name.get(1..3) == Some(r":\");
    let path = if full { name } else { format!(r"{}\{name}", folder.trim_end_matches('\\')) };
    // The one after a drive letter is all right.
    if path.chars().skip(2).any(|c| r#"<>:"|?*"#.contains(c)) {
        return None;
    }
    Some(if inside.is_some() { format!("\"{path}\"") } else { path })
}

fn choice(kind: Kind, view: &arke::View, typed: &str, takes_many: bool, is_dir: &dyn Fn(&str) -> bool) -> Choice {
    let picked = &view.selection;
    match kind {
        Kind::Save => match view.folder.as_ref().and_then(|folder| typed_path(folder, typed)) {
            None => Choice::Nothing(""),
            Some(folder) if is_dir(&folder) => Choice::GoInto(folder, typed.trim().to_string()),
            Some(answer) => Choice::Answer(answer, typed.trim().to_string()),
        },
        Kind::Folder => match (picked.as_slice(), &view.folder) {
            ([one], _) if is_dir(one) => Choice::Answer(one.clone(), file_name(one)),
            (_, Some(folder)) => Choice::Answer(folder.clone(), file_name(folder)),
            _ => Choice::Nothing(i18n::tr(Key::HintOpenFolder)),
        },
        Kind::Open => match picked.as_slice() {
            [] => Choice::Nothing(i18n::tr(Key::HintSelectFile)),
            [one] if is_dir(one) => Choice::GoInto(one.clone(), file_name(one)),
            [one] => Choice::Answer(one.clone(), file_name(one)),
            _ if !takes_many => Choice::Nothing(i18n::tr(Key::HintSelectOneFile)),
            many if many.iter().any(|p| is_dir(p)) => Choice::Nothing(i18n::tr(Key::HintSelectFilesOnly)),
            many => {
                let quoted: Vec<String> = many.iter().map(|p| format!("\"{p}\"")).collect();
                let count = many.len().to_string();
                let text = i18n::format(Key::TextFileCount, &[("count", &count)]);
                Choice::Answer(quoted.join(" "), text)
            }
        },
    }
}

fn is_dir(path: &str) -> bool {
    Path::new(path).is_dir()
}

/// What the bar's main button would do now.
unsafe fn choice_now(s: &Session, view: &arke::View) -> Choice {
    choice(s.windows.kind, view, &bar::name(), s.takes_many.get().copied().unwrap_or(true), &is_dir)
}

/// Brings the bar in line with what Arke shows.
unsafe fn refresh() {
    let Some(s) = session() else { return };
    let view = arke::view(MAIN.get()).filter(|v| v.window as HWND == s.arke).unwrap_or(s.view.clone());
    let front = GetForegroundWindow();
    if s.phase == Phase::Picking && (front == s.arke || front == bar::window()) {
        if front == s.arke && name_goes_first(&s) {
            // Windows doesn't always do it the first time.
            back_to_typing();
        } else {
            change(|s| s.in_bar = front != s.arke);
        }
        if !bar::is_shown() {
            place_bar(s.arke);
        }
        // A program that came to the front just before Arke did can still put its window on top.
        if program_window(&s).is_some_and(|h| !is_topmost(h) && is_above(h, s.arke)) {
            SetWindowPos(s.arke, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
    }
    // Arke's own menus and rename box take these keys themselves.
    let in_arke = front == s.arke && !view.renaming && !arke::popup_open();
    // Arke takes the front in between, too quickly to turn the keys on only then.
    let keys = s.phase == Phase::Picking && (in_arke || name_goes_first(&s) && (front == s.arke || front == bar::window()));
    set_esc_key(keys);
    set_enter_key(keys);
    if s.windows.kind == Kind::Save {
        // Clicking a file in a Save box takes over its name, also if it was selected before.
        let mut clicked = None;
        if let Some(under) = s.pressed.as_ref().and_then(|answer| answer.get()) {
            change(|s| s.pressed = None);
            if let Pointed::Item(_) = under {
                clicked = clicked_path(under, &view, &|p| Path::new(p).exists());
            }
        }
        let one = match view.selection.as_slice() {
            [one] if (Some(one) != s.named_after.as_ref() || Some(one) == clicked.as_ref()) && !is_dir(one) => Some(one.clone()),
            _ => None,
        };
        if let Some(one) = one {
            bar::set_name(&file_name(&one));
            change(|s| s.named_after = Some(one));
        }
    }
    let typing = s.windows.kind == Kind::Save;
    let now = choice_now(&s, &view);

    let label = i18n::tr(match s.windows.kind {
        Kind::Open => Key::LabelOpen,
        Kind::Save => Key::LabelSaveAs,
        Kind::Folder => Key::LabelFolder,
    });
    if let Some(name) = &s.replacing {
        bar::set_look(Look {
            label: i18n::tr(Key::LabelReplace).into(),
            ok: i18n::tr(Key::ButtonReplace).into(),
            text: i18n::format(Key::ReplacePrompt, &[("name", name)]),
            ready: true,
            ..Default::default()
        });
        return;
    }
    let (text, hint, ready) = match now {
        Choice::Nothing(hint) => (hint.to_string(), true, false),
        Choice::Answer(_, text) | Choice::GoInto(_, text) => (text, false, true),
    };
    bar::set_look(Look {
        label: label.into(),
        ok: s.ok.clone(),
        file_type: s.types.get(s.file_type).cloned().unwrap_or_default(),
        text: if typing { String::new() } else { text },
        hint,
        typing,
        ready,
    });
    change(|s| s.view = view);
}

unsafe fn accept() {
    if session().is_some_and(|s| s.phase == Phase::Picking) {
        refresh();
        if let Some(s) = session() {
            accept_in(s.view);
        }
    }
}

unsafe fn accept_in(view: arke::View) {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking) else { return };
    match choice_now(&s, &view) {
        Choice::Nothing(_) => {}
        Choice::GoInto(folder, _) => {
            arke::open(MAIN.get(), &folder, false);
            if s.windows.kind == Kind::Save {
                // The folder was typed over the name.
                bar::set_name(&s.windows.file_name());
                bar::focus_name();
            }
        }
        Choice::Answer(answer, _) => {
            if s.windows.kind == Kind::Save && s.replacing.is_none() {
                if let Some(name) = existing(&answer, s.types.get(s.file_type)) {
                    change(|s| s.replacing = Some(name));
                    refresh();
                    // The name field is gone for now; Enter and Esc should still work.
                    SetFocus(bar::window());
                    return;
                }
            }
            change(|s| (s.replace, s.about_it) = (s.replacing.take(), None));
            let mut answer = answer;
            if s.windows.kind == Kind::Folder {
                // A folder box goes into a folder it is given, and takes the one it is in when given none.
                let here = s.windows.address().as_deref().and_then(windows_box::path_in);
                if here.is_some_and(|here| same_folder(&here, &answer)) {
                    answer.clear();
                } else {
                    change(|s| s.arriving = Some(answer.clone()));
                }
            }
            set_enter_key(false);
            set_esc_key(false);
            // The box looks at every file in a long list before it closes.
            change(|s| s.patience = Duration::from_millis(3000 + answer.len() as u64 / 10));
            enter_phase(Phase::Closing);
            // In front, so that a question such as "replace the file?" shows up over Arke.
            bring_to_front(s.windows.window);
            bar::hide();
            if !s.windows.accept(&answer) {
                give_up();
            }
        }
    }
}

/// The name of the file that saving as `answer` would replace. The box adds the file type's
/// extension to a name without it.
fn existing(answer: &str, file_type: Option<&String>) -> Option<String> {
    if let Some(exactly) = answer.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        return existing(exactly, None);
    }
    let extended = file_type.and_then(|t| windows_box::extension_of(t)).map(|e| format!("{answer}.{e}"));
    [Some(answer.to_string()), extended].into_iter().flatten().find(|p| Path::new(p).is_file()).map(|p| file_name(&p))
}

/// Enter in Arke is for the box, or Arke would open the selected files in their own programs.
unsafe fn set_enter_key(on: bool) {
    if on != ENTER_ON.get() {
        if on {
            ENTER_ON.set(RegisterHotKey(MAIN.get(), ENTER_KEY, MOD_NOREPEAT, VK_RETURN as u32) != 0);
        } else {
            UnregisterHotKey(MAIN.get(), ENTER_KEY);
            ENTER_ON.set(false);
        }
    }
}

/// Esc in Arke closes the box, as it would have in Windows' own.
unsafe fn set_esc_key(on: bool) {
    if on != ESC_ON.get() {
        if on {
            ESC_ON.set(RegisterHotKey(MAIN.get(), ESC_KEY, MOD_NOREPEAT, VK_ESCAPE as u32) != 0);
        } else {
            UnregisterHotKey(MAIN.get(), ESC_KEY);
            ESC_ON.set(false);
        }
    }
}

/// Finds out who Esc or Enter was meant for. On a thread of its own, as Arke can take a moment to say.
unsafe fn ask_about(key: VIRTUAL_KEY) {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking) else { return };
    if GetForegroundWindow() == bar::window() || name_goes_first(&s) {
        // Arke was in front for a moment only, and the key was meant for the name field.
        return if key == VK_ESCAPE { cancel() } else { accept() };
    }
    let (main, arke) = (MAIN.get() as usize, s.arke as usize);
    std::thread::spawn(move || {
        let focus = pointed::focus_in(process_of(arke as HWND));
        PostMessageW(main as HWND, WM_KEY, key as usize | (focus as usize) << 16, arke as isize);
    });
}

/// Presses a key in Arke. Posted, so it doesn't come back here as the hotkey.
unsafe fn press(arke: HWND, key: VIRTUAL_KEY) {
    let extended = if key == VK_DOWN { 1 << 24 } else { 0 };
    let place = 1 | (MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC) as isize) << 16 | extended;
    PostMessageW(arke, WM_KEYDOWN, key as usize, place);
    PostMessageW(arke, WM_KEYUP, key as usize, place | 0xC000_0000);
}

/// Esc clears Arke's search box, path bar and the like, or else cancels. Enter goes to where those
/// lead, or else into the selected folder, or else presses the main button.
unsafe fn follow_key(key: VIRTUAL_KEY, focus: usize, arke: HWND) {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking && s.arke == arke) else { return };
    let is = |other: Focus| focus == other as usize;
    if key == VK_ESCAPE {
        return if is(Focus::Text) || is(Focus::Search) { press(arke, key) } else { cancel() };
    }
    if is(Focus::Text) || is(Focus::Control) {
        return press(arke, key);
    }
    let view = arke::view(MAIN.get()).filter(|v| v.window as HWND == s.arke).unwrap_or(s.view);
    if is(Focus::Search) && (view.folder.is_some() || view.selection.is_empty()) {
        // Arke would open the first file it found in its own program, without saying which that is.
        // So on to the list, where it gets selected and the next Enter takes it.
        return press(arke, VK_DOWN);
    }
    match view.selection.as_slice() {
        [one] if is_dir(one) => {
            arke::open(MAIN.get(), one, false);
        }
        // A folder box is done with its button only, as Enter goes into folders.
        _ if s.windows.kind == Kind::Folder => {}
        _ => accept(),
    }
}

/// Cancel in the bar: takes back "Replace it?", or else closes the box.
unsafe fn cancel() {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking) else { return };
    if s.replacing.is_some() {
        change(|s| s.replacing = None);
        refresh();
        bar::focus_name();
    } else {
        set_enter_key(false);
        set_esc_key(false);
        bar::hide();
        s.windows.cancel();
        enter_phase(Phase::Closing);
    }
}

/// Arke's close button during a pick is meant for the box. Its window may hold folders of the user's
/// as well, and these stay open.
unsafe fn follow_close_click(at: POINT) {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking) else { return };
    let place = at.x as u16 as isize | (at.y as u16 as isize) << 16;
    if send(s.arke, WM_NCHITTEST, 0, place) == Some(HTCLOSE as usize) {
        change(|s| s.replacing = None);
        cancel();
    } else {
        pass_on(at, 1);
    }
}

/// A double click on a file in Arke picks it too, and a click on its close button closes the box.
/// Everything the mouse does waits for this function, so it never asks Arke anything.
unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let mouse = &*(l as *const MSLLHOOKSTRUCT);
    if code == HC_ACTION as i32 && mouse.dwExtraInfo != PASSED_ON {
        if w as u32 == WM_LBUTTONUP && SWALLOW_UP.replace(false) {
            return 1;
        }
        if matches!(w as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            CLICKED.set(true);
        }
        if w as u32 == WM_LBUTTONDOWN {
            if on_close_button(mouse.pt) {
                PostMessageW(MAIN.get(), WM_CLOSE_CLICK, mouse.pt.x as usize, mouse.pt.y as isize);
                SWALLOW_UP.set(true);
                return 1;
            }
            let second = second_click(mouse);
            if in_file_list(mouse.pt) {
                let message = if second { WM_DOUBLE_CLICK } else { WM_CLICK };
                PostMessageW(MAIN.get(), message, mouse.pt.x as usize, mouse.pt.y as isize);
                if second {
                    LAST_CLICK.set((0, 0, 0));
                    SWALLOW_UP.set(true);
                    return 1;
                }
            }
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}

unsafe fn second_click(mouse: &MSLLHOOKSTRUCT) -> bool {
    let (time, x, y) = LAST_CLICK.replace((mouse.time, mouse.pt.x, mouse.pt.y));
    time != 0
        && mouse.time.wrapping_sub(time) <= GetDoubleClickTime()
        && (mouse.pt.x - x).abs() <= GetSystemMetrics(SM_CXDOUBLECLK)
        && (mouse.pt.y - y).abs() <= GetSystemMetrics(SM_CYDOUBLECLK)
}

/// Whether a point is in the corner where Arke has its close button. Arke itself is asked later.
unsafe fn on_close_button(point: POINT) -> bool {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking) else { return false };
    if GetAncestor(WindowFromPoint(point), GA_ROOT) != s.arke {
        return false;
    }
    let mut frame: RECT = std::mem::zeroed();
    GetWindowRect(s.arke, &mut frame);
    let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(s.arke) as i32;
    point.x >= frame.right - 64 * dpi / 96 && point.y < frame.top + 48 * dpi / 96
}

/// Whether a point may be on a file to pick. Arke's sidebar counts here, and is told apart later.
unsafe fn in_file_list(point: POINT) -> bool {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking && s.windows.kind != Kind::Folder) else { return false };
    if !s.view.lists_files || GetAncestor(WindowFromPoint(point), GA_ROOT) != s.arke {
        return false;
    }
    let mut frame: RECT = std::mem::zeroed();
    GetWindowRect(s.arke, &mut frame);
    // The top strip is tabs, path and buttons.
    point.y > frame.top + 80 * windows_sys::Win32::UI::HiDpi::GetDpiForWindow(s.arke) as i32 / 96
}

/// The path of the double-clicked item. None while that isn't certain: just after the first
/// click, Arke may still have another file selected.
fn clicked_path(under: &Pointed, view: &arke::View, exists: &dyn Fn(&str) -> bool) -> Option<String> {
    let selected = match view.selection.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    };
    let Pointed::Item(label) = under else { return selected };
    let here = view.folder.as_ref().map(|folder| format!(r"{}\{label}", folder.trim_end_matches('\\')));
    here.filter(|path| exists(path)).or_else(|| {
        // In search results, or with the ending left out or tags read out behind the name.
        selected.filter(|path| {
            let name = file_name(path);
            let stem = name.rfind('.').filter(|&dot| dot > 0).map_or(name.as_str(), |dot| &name[..dot]);
            [name.as_str(), stem].iter().any(|n| label.strip_prefix(n).is_some_and(|rest| rest.is_empty() || rest.starts_with(',')))
        })
    })
}

/// Picks the double-clicked file, goes into a double-clicked folder, and leaves the rest to Arke.
unsafe fn follow_click(s: &Session, click: &Click) {
    let waited = click.since.elapsed();
    let view = arke::view(MAIN.get()).filter(|v| v.window as HWND == s.arke).unwrap_or(s.view.clone());
    let path = match click.under.get() {
        Some(Pointed::Other) => {
            change(|s| s.clicked = None);
            return pass_on(click.at, 1);
        }
        Some(under) => clicked_path(under, &view, &|p| Path::new(p).exists()),
        None => None,
    };
    match path {
        Some(folder) if is_dir(&folder) => {
            change(|s| s.clicked = None);
            arke::open(MAIN.get(), &folder, false);
        }
        Some(file) => {
            if s.windows.kind == Kind::Save {
                bar::set_name(&file_name(&file));
            }
            change(|s| (s.clicked, s.named_after) = (None, Some(file.clone())));
            accept_in(arke::View { selection: vec![file], ..view });
        }
        // Something else that is listed, such as a drive. By now the first click is long past.
        None if click.under.get().is_some() && waited > Duration::from_millis(600) => {
            change(|s| s.clicked = None);
            pass_on(click.at, 2);
        }
        None if waited > Duration::from_secs(3) => change(|s| s.clicked = None),
        None => {}
    }
}

/// Gives Arke clicks that were held back, if the mouse is still there.
unsafe fn pass_on(at: POINT, clicks: usize) {
    let mut now = POINT { x: 0, y: 0 };
    GetCursorPos(&mut now);
    if (now.x - at.x).abs() > GetSystemMetrics(SM_CXDOUBLECLK) || (now.y - at.y).abs() > GetSystemMetrics(SM_CYDOUBLECLK) {
        return;
    }
    let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
    let (down, up) = if swapped { (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) } else { (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) };
    let input = |flags| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: PASSED_ON } },
    };
    let inputs: Vec<INPUT> = (0..clicks).flat_map(|_| [input(down), input(up)]).collect();
    SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
}

unsafe fn show_types() {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking) else { return };
    let menu = CreatePopupMenu();
    for (i, name) in s.types.iter().enumerate() {
        let tick = if i == s.file_type { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(menu, MF_STRING | tick, i + 1, wide(&name.replace('&', "&&")).as_ptr());
    }
    let place = bar::place_of(Button::Types);
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_BOTTOMALIGN, place.left, place.top - 4, 0, bar::window(), null());
    DestroyMenu(menu);
    if picked <= 0 || !s.windows.is_open() {
        return;
    }
    let index = picked as usize - 1;
    // The box swaps the extension in the name to match, so it gets the name before and gives it back after.
    if s.windows.kind == Kind::Save {
        s.windows.set_file_name(&bar::name());
    }
    s.windows.choose_type(index);
    if s.windows.kind == Kind::Save {
        bar::set_name(&s.windows.file_name());
    }
    change(|s| s.file_type = index);
    refresh();
}

/// Lets the menus follow Windows' dark mode. Skipped if this Windows doesn't offer it.
unsafe fn follow_dark_mode() {
    let theme = LoadLibraryExW(wide("uxtheme.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    // Number 135 is SetPreferredAppMode; 1 means "follow the system".
    if let Some(function) = (!theme.is_null()).then(|| GetProcAddress(theme, 135 as *const u8)).flatten() {
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(function);
        set_mode(1);
    }
}

// ---------------------------------------------------------------- switching on and off

unsafe fn say(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    MessageBoxW(null_mut(), wide(text).as_ptr(), wide(NAME).as_ptr(), style | MB_SETFOREGROUND)
}

/// Runs Windows' schtasks without a console window flashing up.
fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    let none = std::process::Stdio::null;
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    std::process::Command::new(format!(r"{windows}\System32\schtasks.exe"))
        .args(args)
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdin(none())
        .stdout(none())
        .stderr(none())
        .status()
        .is_ok_and(|status| status.success())
}

/// A task that starts `exe` when `user` signs in: on battery too, for as long as it likes, and with
/// a normal priority (4; a task gets a low one otherwise).
fn task_xml(exe: &str, user: &str) -> String {
    let safe = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user, description) = (safe(exe), safe(user), safe(i18n::tr(Key::TaskDescription)));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>{description}</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--quiet</Arguments></Exec></Actions>
</Task>"#
    )
}

fn create_task() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let env = |name| std::env::var(name).unwrap_or_default();
    let xml = task_xml(&exe.display().to_string(), &format!(r"{}\{}", env("USERDOMAIN"), env("USERNAME")));
    let file = std::env::temp_dir().join(format!("arke-picker-{}.xml", std::process::id()));
    let bytes: Vec<u8> = std::iter::once(0xFEFF).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let made = std::fs::write(&file, bytes).is_ok() && schtasks(&["/Create", "/TN", NAME, "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    made
}

/// Whether this starts by itself at sign-in. As a task, because Windows holds back what is in the
/// Run key until it has settled down: more than half a minute in which boxes would not be noticed.
unsafe fn set_startup(on: bool) -> bool {
    let (key, name) = (wide(RUN_KEY), wide(NAME));
    let task = if on { create_task() } else { schtasks(&["/Delete", "/TN", NAME, "/F"]) };
    if task || !on {
        let entry = RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) == ERROR_SUCCESS;
        return task || entry;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let command = wide(&format!("\"{}\" --quiet", exe.display()));
    RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, command.as_ptr() as *const c_void, (command.len() * 2) as u32) == ERROR_SUCCESS
}

/// Deals with a copy that is already running. False: this one has nothing left to do.
unsafe fn make_way(running: HWND) -> bool {
    let own = std::env::current_exe().ok().and_then(|exe| exe.to_str().map(str::to_lowercase));
    if own.is_some() && exe_of(process_of(running)).map(|exe| exe.to_lowercase()) == own {
        if say(i18n::tr(Key::MessageSwitchOff), MB_YESNO | MB_ICONQUESTION) == IDYES {
            set_startup(false);
            PostMessageW(running, WM_CLOSE, 0, 0);
        }
        return false;
    }
    // A copy from another folder, such as an earlier version.
    PostMessageW(running, WM_CLOSE, 0, 0);
    let asked = Instant::now();
    while IsWindow(running) != 0 {
        if asked.elapsed() > Duration::from_secs(3) {
            say(i18n::tr(Key::MessageSecondInstance), MB_ICONWARNING);
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

// ---------------------------------------------------------------- main window

unsafe extern "system" fn window_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA => return arke::on_copydata(l),
        WM_TIMER if w == RETURN => check_return(),
        WM_TIMER if w == SETTLE => settle(),
        WM_TIMER if w == SOLID => make_arke_solid(),
        WM_TIMER if w == TIDY => {
            if !is_closing() {
                KillTimer(h, TIDY);
            }
        }
        WM_TIMER => tick(),
        WM_HOTKEY => ask_about(if w == ESC_KEY as usize { VK_ESCAPE } else { VK_RETURN }),
        WM_KEY => follow_key(w as VIRTUAL_KEY, w >> 16, l as HWND),
        WM_DOUBLE_CLICK => {
            let at = POINT { x: w as i32, y: l as i32 };
            change(|s| s.clicked = Some(Click { at, since: Instant::now(), under: pointed::ask(at.x, at.y) }));
        }
        WM_CLOSE_CLICK => follow_close_click(POINT { x: w as i32, y: l as i32 }),
        WM_CLICK => change(|s| {
            if s.windows.kind == Kind::Save {
                s.pressed = Some(pointed::ask(w as i32, l as i32));
            }
        }),
        bar::WM_BAR if w == Button::Ok as usize => accept(),
        bar::WM_BAR if w == Button::Types as usize => show_types(),
        bar::WM_BAR if w == Button::Windows as usize => give_up(),
        bar::WM_BAR => cancel(),

        WM_DESTROY => {
            if session().is_some() {
                give_up();
            }
            for h in held() {
                reveal(h);
            }
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(h, msg, w, l),
    }
    0
}

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let signing_in = std::env::args().any(|arg| arg == "--quiet");
        let class = wide(WINDOW_CLASS);
        let running = FindWindowW(class.as_ptr(), null());
        if !running.is_null() && (signing_in || !make_way(running)) {
            return;
        }
        // Never leave a program waiting on a box nobody can see.
        std::panic::set_hook(Box::new(|_| {
            let hidden = HIDDEN.try_lock().map(|list| list.clone()).unwrap_or_default();
            for h in hidden.into_iter().map(|h| h as HWND).filter(|&h| IsWindow(h) != 0) {
                windows_box::make_visible(h);
            }
        }));
        windows_box::recover();
        follow_dark_mode();

        let mut info: WNDCLASSW = std::mem::zeroed();
        info.lpfnWndProc = Some(window_proc);
        info.hInstance = GetModuleHandleW(null());
        info.lpszClassName = class.as_ptr();
        RegisterClassW(&info);
        // Never shown. Not a message-only window, because a second start couldn't find that.
        let main = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), wide(NAME).as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), info.hInstance, null());
        if main.is_null() {
            return;
        }
        MAIN.set(main);
        // Started as administrator, this would otherwise never get the replies of a normal Arke, nor
        // hear a normal second start switching it off.
        for message in [WM_COPYDATA, WM_CLOSE] {
            ChangeWindowMessageFilterEx(main, message, MSGFLT_ALLOW, null_mut());
        }
        bar::create(main);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(on_window_event), 0, 0, flags);
        SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_CREATE, null_mut(), Some(on_window_event), 0, 0, flags);
        SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, null_mut(), Some(on_window_event), 0, 0, flags);

        if !signing_in {
            let text = if set_startup(true) {
                i18n::tr(Key::MessageStarted)
            } else {
                i18n::tr(Key::MessageStartedWithoutStartup)
            };
            // On a thread of its own, so that boxes are already taken care of while this is open.
            std::thread::spawn(move || say(text, MB_ICONINFORMATION));
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN && msg.hwnd == bar::edit() && bar::key(msg.wParam) {
                continue;
            }
            // Without this, Enter and Esc in the name field would beep.
            if msg.message == WM_CHAR && msg.hwnd == bar::edit() && matches!(msg.wParam, 13 | 27) {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(kind: Kind, folder: Option<&str>, selection: &[&str], typed: &str) -> String {
        pick_in(kind, folder, selection, typed, true)
    }

    fn pick_in(kind: Kind, folder: Option<&str>, selection: &[&str], typed: &str, takes_many: bool) -> String {
        let view = arke::View { folder: folder.map(Into::into), selection: selection.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        match choice(kind, &view, typed, takes_many, &|p| !p.contains('.')) {
            Choice::Nothing(_) => "nothing".into(),
            Choice::Answer(answer, _) => answer,
            Choice::GoInto(folder, _) => format!("into {folder}"),
        }
    }

    #[test]
    fn the_sign_in_task_survives_special_characters() {
        let xml = task_xml(r"D:\Tom & Co\arke-picker.exe", r"PC\Tom");
        assert!(xml.contains(r"<Command>D:\Tom &amp; Co\arke-picker.exe</Command><Arguments>--quiet</Arguments>"));
        assert_eq!(xml.matches(r"<UserId>PC\Tom</UserId>").count(), 2);
    }

    #[test]
    fn open_takes_files_and_goes_into_folders() {
        assert_eq!(pick(Kind::Open, Some(r"D:\a"), &[], ""), "nothing");
        assert_eq!(pick(Kind::Open, Some(r"D:\a"), &[r"D:\a\x.txt"], ""), r"D:\a\x.txt");
        assert_eq!(pick(Kind::Open, None, &[r"E:\found.txt"], ""), r"E:\found.txt");
        assert_eq!(pick(Kind::Open, Some(r"D:\a"), &[r"D:\a\x.txt", r"D:\a\y z.txt"], ""), r#""D:\a\x.txt" "D:\a\y z.txt""#);
        assert_eq!(pick(Kind::Open, Some(r"D:\a"), &[r"D:\a\sub"], ""), r"into D:\a\sub");
        assert_eq!(pick(Kind::Open, Some(r"D:\a"), &[r"D:\a\sub", r"D:\a\x.txt"], ""), "nothing");
    }

    #[test]
    fn a_box_for_one_file_takes_only_one() {
        let one = |selection: &[&str]| pick_in(Kind::Open, Some(r"D:\a"), selection, "", false);
        assert_eq!(one(&[r"D:\a\x.txt"]), r"D:\a\x.txt");
        assert_eq!(one(&[r"D:\a\sub"]), r"into D:\a\sub");
        assert_eq!(one(&[r"D:\a\x.txt", r"D:\a\y.txt"]), "nothing");
    }

    #[test]
    fn a_tab_is_only_used_again_if_nothing_else_changed() {
        let view = |window, tabs, tab| arke::View { window, tabs, tab, ..Default::default() };
        let pick = |before: Option<arke::View>| {
            Session {
                windows: WindowsBox::none(), program: 0, phase: Phase::Closing, since: Instant::now(), named: None, folder: String::new(), before,
                was_minimised: false, above: null_mut(), follows: None, arke: 7 as HWND, tab: 2, copied: false, view: view(7, 3, 2),
                picking_since: None, up: true, went_down: None, in_bar: false, named_after: None, takes_many: Arc::default(), types: Vec::new(), file_type: 0,
                ok: String::new(), questioned: false, replacing: None, replace: None, about_it: None, arriving: None, clicked: None, pressed: None, patience: Duration::ZERO,
            }
        };
        let only = |now: &arke::View, before: Option<arke::View>| is_only_addition(now, &pick(before));
        assert!(only(&view(7, 3, 2), Some(view(7, 2, 0))));
        // Another tab opened, gone to another tab, another window, a tab closed.
        assert!(!only(&view(7, 4, 2), Some(view(7, 2, 0))));
        assert!(!only(&view(7, 3, 1), Some(view(7, 2, 0))));
        assert!(!only(&view(8, 3, 2), Some(view(7, 2, 0))));
        assert!(!only(&view(7, 2, 2), Some(view(7, 2, 0))));
        // Arke had no window before.
        assert!(!only(&view(7, 3, 2), None));

        // A pick never starts in a tab of the user's: with no tab more than before, it needs a copy.
        let own = |now: &arke::View, before: Option<arke::View>| is_its_own(now, &pick(before));
        assert!(own(&view(7, 3, 2), Some(view(7, 2, 0))));
        assert!(!own(&view(7, 2, 0), Some(view(7, 2, 0))));
        assert!(!own(&view(7, 2, 1), Some(view(7, 2, 0))));
        assert!(own(&view(7, 1, 0), None));
    }

    #[test]
    fn a_double_click_picks_what_is_under_the_mouse() {
        let on = |label: &str, folder: Option<&str>, selection: &[&str]| {
            let view = arke::View { folder: folder.map(Into::into), selection: selection.iter().map(|s| s.to_string()).collect(), ..Default::default() };
            clicked_path(&Pointed::Item(label.into()), &view, &|p| matches!(p, r"D:\a\b.txt" | r"D:\c.txt")).unwrap_or_default()
        };
        // Whatever Arke still has selected.
        assert_eq!(on("b.txt", Some(r"D:\a"), &[]), r"D:\a\b.txt");
        assert_eq!(on("b.txt", Some(r"D:\a"), &[r"D:\a\old.txt"]), r"D:\a\b.txt");
        assert_eq!(on("c.txt", Some(r"D:\"), &[]), r"D:\c.txt");
        // Search results, endings left out, tags.
        assert_eq!(on("x.txt", None, &[r"E:\far\x.txt"]), r"E:\far\x.txt");
        assert_eq!(on("x", Some(r"D:\a"), &[r"D:\a\x.txt"]), r"D:\a\x.txt");
        assert_eq!(on("x.txt, Red", Some(r"D:\a"), &[r"D:\a\x.txt"]), r"D:\a\x.txt");
        // Not certain yet.
        assert_eq!(on("x (2).txt", Some(r"D:\a"), &[r"D:\a\x.txt"]), "");
        assert_eq!(on("y.txt", None, &[r"E:\far\x.txt"]), "");
        assert_eq!(on("y.txt", None, &[]), "");
    }

    #[test]
    fn save_puts_the_name_in_the_shown_folder() {
        assert_eq!(pick(Kind::Save, Some(r"D:\a"), &[], "b.txt"), r"D:\a\b.txt");
        assert_eq!(pick(Kind::Save, Some(r"D:\"), &[], " b.txt "), r"D:\b.txt");
        assert_eq!(pick(Kind::Save, Some(r"D:\a"), &[], r"E:\c.txt"), r"E:\c.txt");
        assert_eq!(pick(Kind::Save, Some(r"D:\a"), &[], "  "), "nothing");
        assert_eq!(pick(Kind::Save, None, &[], "b.txt"), "nothing");
        // A folder, as told by the ending here.
        assert_eq!(pick(Kind::Save, Some(r"D:\a"), &[], "sub"), r"into D:\a\sub");
    }

    #[test]
    fn a_typed_name_means_what_it_does_in_the_windows_box() {
        let path = |typed: &str| typed_path(r"D:\a", typed).unwrap_or("impossible".into());
        assert_eq!(path(r"sub\b.txt"), r"D:\a\sub\b.txt");
        assert_eq!(path("E:/x/b.txt"), r"E:\x\b.txt");
        assert_eq!(path(r"\\nas\share\b.txt"), r"\\nas\share\b.txt");
        assert_eq!(path(r#""b.conf""#), r#""D:\a\b.conf""#);
        assert_eq!(path(r#""E:\b.conf""#), r#""E:\b.conf""#);
        assert_eq!(path("100% (final) 5%.txt"), r"D:\a\100% (final) 5%.txt");
        assert_eq!(path(r"%SystemRoot%\b.txt"), format!(r"{}\b.txt", std::env::var("SystemRoot").unwrap()));
        assert_eq!(path("日本語.txt"), r"D:\a\日本語.txt");
        for typed in ["", " ", "a?.txt", "*.txt", "a:b.txt", "a|b", "a<b", r#""""#, r#"say "hi".txt"#] {
            assert_eq!(path(typed), "impossible", "{typed}");
        }
    }

    #[test]
    fn asks_about_the_file_that_would_be_replaced() {
        let folder = std::env::temp_dir().join(format!("arke-picker-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("b.txt"), "").unwrap();
        let (text, there) = ("Text (*.txt)".to_string(), folder.join("b").display().to_string());
        assert_eq!(existing(&there, Some(&text)).as_deref(), Some("b.txt"));
        // In quotes it doesn't get the ending.
        assert_eq!(existing(&format!("\"{there}\""), Some(&text)), None);
        assert_eq!(existing(&format!("\"{there}.txt\""), Some(&text)).as_deref(), Some("b.txt"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn knows_the_users_own_folders_by_name() {
        unsafe {
            let documents = path_of(&FOLDERID_Documents).unwrap();
            for name in [file_name(&documents), windows_name(&documents)] {
                assert_eq!(named_folder(&format!("Address: {name}")).as_ref(), Some(&documents));
                assert_eq!(named_folder(&format!("地址: {name}")).as_ref(), Some(&documents));
            }
            assert_eq!(named_folder("Address: This PC"), None);
            let long = Duration::from_secs(1);
            let shown = format!("Address: {}", windows_name(&documents));
            assert!(has_arrived(&shown, &documents, long));
            assert!(!has_arrived(&shown, &documents, Duration::ZERO));
            assert!(!has_arrived(&shown, r"D:\other\Documents", long));
            assert!(has_arrived(r"Address: D:\other\Documents", r"D:\other\Documents", Duration::ZERO));
            assert!(!has_arrived(r"Address: D:\other\Documents", &documents, long));
        }
    }

    #[test]
    fn waits_only_for_names_it_does_not_know() {
        unsafe {
            let (none, moment, long) = (Duration::ZERO, Duration::from_millis(60), Duration::from_secs(1));
            let (documents, downloads) = (path_of(&FOLDERID_Documents), path_of(&FOLDERID_Downloads));
            let shown = format!("Address: {}", windows_name(documents.as_ref().unwrap()));
            let by_name = |address: &str, steady, waited| folder_by_name(address, named_folder(address), steady, waited);
            assert_eq!(by_name(&shown, none, none), None);
            assert_eq!(by_name(&shown, moment, none), documents);
            assert_eq!(by_name("Address: This PC", moment, moment), None);
            assert_eq!(by_name("Address: This PC", moment, long), downloads);
            // A path that can't be reached yet, which only ends in such a name.
            let away = format!(r"Address: Q:\not there\My {}", windows_name(documents.as_ref().unwrap()));
            assert_eq!(by_name(&away, moment, moment), None);
        }
    }

    #[test]
    fn folder_takes_the_selected_or_the_shown_folder() {
        assert_eq!(pick(Kind::Folder, Some(r"D:\a"), &[], ""), r"D:\a");
        assert_eq!(pick(Kind::Folder, Some(r"D:\a"), &[r"D:\a\sub"], ""), r"D:\a\sub");
        assert_eq!(pick(Kind::Folder, Some(r"D:\a"), &[r"D:\a\x.txt"], ""), r"D:\a");
        assert_eq!(pick(Kind::Folder, None, &[], ""), "nothing");
    }
}
