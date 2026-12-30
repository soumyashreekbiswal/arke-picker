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
mod pointed;
mod win;
mod windows_box;

use bar::{Button, Look};
use pointed::Pointed;
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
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
/// Esc was pressed in Arke; wParam is 1 if it belongs to Arke, as it goes to a text field there.
const WM_ESC: u32 = WM_APP + 4;
/// Marks the clicks this program passes on to Arke itself.
const PASSED_ON: usize = 0x4152_4B50;
const TICK: usize = 1;
const RETURN: usize = 2;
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
    /// The process that opened the box.
    program: u32,
    phase: Phase,
    since: Instant,
    folder: String,
    /// Arke as it was before, to put it back afterwards. None: it had no window open.
    before: Option<arke::View>,
    was_minimised: bool,
    /// The window that was right above Arke's.
    above: HWND,
    /// Arke's window and the tab opened in it for this.
    arke: HWND,
    tab: usize,
    view: arke::View,
    /// The one file last taken over from Arke's selection into the name field.
    named_after: Option<String>,
    types: Vec<String>,
    file_type: usize,
    /// The box's own wording for its main button.
    ok: String,
    questioned: bool,
    /// The file the bar is asking about replacing.
    replacing: Option<String>,
    /// The user said yes to that.
    replace: bool,
    /// The folder a folder box still has to arrive in before it can be told to take it.
    arriving: Option<String>,
    /// A double click being looked into.
    clicked: Option<Click>,
    /// How long Arke may take to open, and later the box over the answer.
    patience: Duration,
}

#[derive(Clone)]
struct Click {
    at: POINT,
    since: Instant,
    under: pointed::Answer,
}

thread_local! {
    static MAIN: Cell<HWND> = const { Cell::new(null_mut()) };
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    /// A box the user wants to see as it is, or that Arke couldn't stand in for.
    static LEAVE_ALONE: Cell<HWND> = const { Cell::new(null_mut()) };
    /// A box made invisible while it was still being put together.
    static EARLY: Cell<HWND> = const { Cell::new(null_mut()) };
    /// The window in use before a box came up.
    static LAST_FRONT: Cell<HWND> = const { Cell::new(null_mut()) };
    /// The program to go back to after a pick, and how many more times to check on that.
    static RETURN_TO: Cell<(HWND, u32)> = const { Cell::new((null_mut(), 0)) };
    static ENTER_ON: Cell<bool> = const { Cell::new(false) };
    static ESC_ON: Cell<bool> = const { Cell::new(false) };
    static HOOKS: Cell<(HWINEVENTHOOK, HHOOK)> = const { Cell::new((null_mut(), null_mut())) };
    static LAST_CLICK: Cell<(u32, i32, i32)> = const { Cell::new((0, 0, 0)) };
    static SWALLOW_UP: Cell<bool> = const { Cell::new(false) };
}

/// The invisible box, for showing it again if this program crashes.
static HIDDEN: AtomicUsize = AtomicUsize::new(0);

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

unsafe fn consider(h: HWND) {
    if h == LEAVE_ALONE.get() || SESSION.with_borrow(Option::is_some) {
        return;
    }
    let Some(windows) = WindowsBox::recognise(h) else { return };
    if IsWindowVisible(h) == 0 || is_arkes(h) || !windows.hide() {
        return;
    }
    HIDDEN.store(h as usize, Ordering::Relaxed);
    SESSION.set(Some(Session {
        windows,
        program: process_of(h),
        phase: Phase::Reading,
        since: Instant::now(),
        folder: String::new(),
        before: None,
        was_minimised: false,
        above: null_mut(),
        arke: null_mut(),
        tab: 0,
        view: arke::View::default(),
        named_after: None,
        types: Vec::new(),
        file_type: 0,
        ok: String::new(),
        questioned: false,
        replacing: None,
        replace: false,
        arriving: None,
        clicked: None,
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
    if whole == LEAVE_ALONE.get() {
        // Windows has given an old number to a new box.
        LEAVE_ALONE.set(null_mut());
    }
    let free = SESSION.with_borrow(Option::is_none);
    if free && class_of(whole) == "#32770" && IsWindowVisible(whole) == 0 && !is_arkes(whole) {
        HIDDEN.store(whole as usize, Ordering::Relaxed);
        EARLY.set(whole);
        windows_box::make_invisible(whole);
    }
}

/// Shows it after all if Arke isn't going to stand in for it.
unsafe fn settle_early(shown: HWND) {
    if !shown.is_null() && EARLY.get() == shown {
        EARLY.set(null_mut());
        if !session().is_some_and(|s| s.windows.window == shown) {
            windows_box::make_visible(shown);
        }
    }
}

unsafe extern "system" fn on_window_event(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW || h.is_null() {
        return;
    }
    match event {
        EVENT_OBJECT_CREATE => catch_early(h),
        EVENT_OBJECT_SHOW => match session() {
            None => {
                consider(h);
                settle_early(h);
            }
            _ if EARLY.get() == h => settle_early(h),
            // Already answered in the bar, so the box's own question needn't be seen.
            Some(s) if s.replace && s.phase == Phase::Closing && GetWindow(h, GW_OWNER) == s.windows.window => {
                windows_box::make_invisible(h);
            }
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
            if h == s.windows.window {
                // Something activated the invisible box, for example a click on its program.
                bring_to_front(s.arke);
            } else if process_of(h) == process_of(s.arke) || h == bar::window() {
                bar::show_over(s.arke);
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
        bar::show_over(h);
    }
}

// ---------------------------------------------------------------- one pick, step by step

/// The folder an address bar means when it shows only a name, such as "Address: Documents".
/// Downloads for any other name.
unsafe fn known_folder(address: &str) -> Option<String> {
    let folders = [FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Desktop, FOLDERID_Pictures, FOLDERID_Music, FOLDERID_Videos];
    let paths = folders.iter().filter_map(|id| {
        let mut text = null_mut();
        let found = SHGetKnownFolderPath(id, 0, null_mut(), &mut text) == 0;
        let path = found.then(|| {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
        });
        windows_sys::Win32::System::Com::CoTaskMemFree(text as *const c_void);
        path
    });
    let paths: Vec<String> = paths.collect();
    let named = paths.iter().find(|p| p.rsplit('\\').next().is_some_and(|name| address.ends_with(&format!(" {name}"))));
    named.or(paths.get(1)).cloned()
}

fn same_folder(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\').to_lowercase() == b.trim_end_matches('\\').to_lowercase()
}

unsafe fn tick() {
    let Some(s) = session() else {
        KillTimer(MAIN.get(), TICK);
        return;
    };
    if !s.windows.is_open() {
        return finish();
    }
    let waited = s.since.elapsed();
    match s.phase {
        Phase::Reading => {
            let address = s.windows.address();
            let folder = address.as_deref().and_then(windows_box::path_in).filter(|p| Path::new(p).is_dir());
            // A moment's grace, as the bar shows only a name until the folder has loaded.
            let folder = folder.or_else(|| address.filter(|_| waited > Duration::from_millis(400)).and_then(|a| known_folder(&a)));
            match folder {
                Some(folder) => start_arke(&s, folder),
                None if waited > Duration::from_secs(2) => give_up(),
                None => {}
            }
        }
        Phase::Opening => {
            let view = arke::view(MAIN.get());
            match view {
                Some(view) if view.folder.as_deref().is_some_and(|f| same_folder(f, &s.folder)) => start_picking(view),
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
                if address.as_deref().and_then(windows_box::path_in).is_some_and(|f| same_folder(&f, folder)) {
                    change(|s| s.arriving = None);
                    s.windows.accept("");
                    return;
                }
            }
            let question = s.windows.question();
            if let Some(question) = question.filter(|_| s.replace) {
                change(|s| s.replace = false);
                WindowsBox::say_yes(question);
            } else if question.is_some() {
                change(|s| (s.questioned, s.since) = (true, Instant::now()));
            } else if s.questioned && waited > Duration::from_millis(500) {
                // "Replace it? No", or a name Windows didn't accept: carry on picking.
                change(|s| s.questioned = false);
                enter_phase(Phase::Picking);
                bring_to_front(s.arke);
                bar::show_over(s.arke);
            } else if waited > s.patience {
                give_up();
            }
        }
    }
}

unsafe fn start_arke(s: &Session, folder: String) {
    let before = arke::view(MAIN.get());
    let was_minimised = arke::window().is_some_and(|h| IsIconic(h) != 0);
    // Just after signing in, Arke may have to start first, while the PC is busy with everything else.
    let patience = Duration::from_secs(if arke::is_running() { 4 } else { 10 });
    let above = before.as_ref().map_or(null_mut(), |v| window_above(v.window as HWND, s.windows.window));
    let asked = match (&before, arke::exe()) {
        (Some(_), _) => arke::open(MAIN.get(), &folder, true),
        (None, Some(exe)) => {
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
    change(|s| (s.folder, s.before, s.was_minimised, s.above, s.types, s.file_type, s.ok, s.patience) = (folder, before, was_minimised, above, types, file_type, ok, patience));
    enter_phase(Phase::Opening);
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
    change(|s| (s.arke, s.tab, s.view, s.patience) = (h, view.tab, view, Duration::from_secs(3)));
    // What the bar says, before Arke coming to the front can make it show.
    refresh();
    enter_phase(Phase::Picking);
    let moved = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, null_mut(), Some(on_arke_moved), process_of(h), 0, WINEVENT_OUTOFCONTEXT);
    let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), GetModuleHandleW(null()), 0);
    HOOKS.set((moved, mouse));
    // The last pick may have ended between a mouse button going down and coming up.
    SWALLOW_UP.set(false);
    LAST_CLICK.set((0, 0, 0));
    bring_to_front(h);
    bar::show_over(h);
    if session().is_some_and(|s| s.windows.kind == Kind::Save) {
        // As in a Save box: type a name and press Enter.
        bring_to_front(bar::window());
        bar::focus_name();
    }
}

/// Something went wrong, or the user asked for it: the Windows box takes over.
unsafe fn give_up() {
    let Some(s) = session() else { return };
    LEAVE_ALONE.set(s.windows.window);
    end_session();
    s.windows.show();
    put_arke_back(&s);
    bring_to_front(s.windows.window);
}

unsafe fn finish() {
    let Some(s) = session() else { return };
    end_session();
    // Some programs give the box no owner, or a hidden one.
    let last = LAST_FRONT.get();
    let program = if IsWindowVisible(s.windows.owner) != 0 {
        Some(s.windows.owner)
    } else {
        Some(last).filter(|&h| IsWindowVisible(h) != 0 && process_of(h) == s.program)
    };
    // The program first, so that Arke closing its tab doesn't bring up some other window.
    if let Some(program) = program {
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
    HIDDEN.store(0, Ordering::Relaxed);
    SESSION.set(None);
}

/// Closes the tab this opened, but nothing the user has opened or gone to since.
unsafe fn put_arke_back(s: &Session) {
    if s.arke.is_null() || IsWindow(s.arke) == 0 {
        return;
    }
    let Some(now) = arke::view(MAIN.get()).filter(|v| v.window as HWND == s.arke) else { return };
    match &s.before {
        Some(before) if now.tabs == before.tabs + 1 && now.tab == s.tab => arke::close_tab(MAIN.get()),
        None if now.tabs == 1 => {
            PostMessageW(s.arke, WM_CLOSE, 0, 0);
        }
        _ => {}
    }
    if s.was_minimised {
        ShowWindowAsync(s.arke, SW_MINIMIZE);
    }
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

fn choice(kind: Kind, view: &arke::View, typed: &str, is_dir: &dyn Fn(&str) -> bool) -> Choice {
    let picked = &view.selection;
    match kind {
        Kind::Save => match &view.folder {
            None => Choice::Nothing(""),
            Some(_) if typed.trim().is_empty() => Choice::Nothing(""),
            Some(folder) => {
                let typed = typed.trim();
                let full = typed.starts_with(r"\\") || typed.get(1..3) == Some(r":\");
                let answer = if full { typed.to_string() } else { format!(r"{}\{typed}", folder.trim_end_matches('\\')) };
                Choice::Answer(answer, typed.to_string())
            }
        },
        Kind::Folder => match (picked.as_slice(), &view.folder) {
            ([one], _) if is_dir(one) => Choice::Answer(one.clone(), file_name(one)),
            (_, Some(folder)) => Choice::Answer(folder.clone(), file_name(folder)),
            _ => Choice::Nothing("Open or select a folder"),
        },
        Kind::Open => match picked.as_slice() {
            [] => Choice::Nothing("Select a file"),
            [one] if is_dir(one) => Choice::GoInto(one.clone(), file_name(one)),
            [one] => Choice::Answer(one.clone(), file_name(one)),
            many if many.iter().any(|p| is_dir(p)) => Choice::Nothing("Select only files"),
            many => {
                let quoted: Vec<String> = many.iter().map(|p| format!("\"{p}\"")).collect();
                Choice::Answer(quoted.join(" "), format!("{} files", many.len()))
            }
        },
    }
}

fn is_dir(path: &str) -> bool {
    Path::new(path).is_dir()
}

/// Brings the bar in line with what Arke shows.
unsafe fn refresh() {
    let Some(s) = session() else { return };
    let view = arke::view(MAIN.get()).filter(|v| v.window as HWND == s.arke).unwrap_or(s.view.clone());
    // Arke's own menus and rename box close with Esc too.
    set_esc_key(s.phase == Phase::Picking && GetForegroundWindow() == s.arke && !view.renaming && !arke::popup_open());
    if s.windows.kind == Kind::Save {
        // Clicking a file in a Save box takes over its name.
        let one = match view.selection.as_slice() {
            [one] if Some(one) != s.named_after.as_ref() && !is_dir(one) => Some(one.clone()),
            _ => None,
        };
        if let Some(one) = one {
            bar::set_name(&file_name(&one));
            change(|s| s.named_after = Some(one));
        }
    }
    let typing = s.windows.kind == Kind::Save;
    let now = choice(s.windows.kind, &view, &bar::name(), &is_dir);
    let label = match s.windows.kind {
        Kind::Open => "Open",
        Kind::Save => "Save as",
        Kind::Folder => "Folder",
    };
    if let Some(name) = &s.replacing {
        bar::set_look(Look {
            label: "Replace".into(),
            ok: "Replace".into(),
            text: format!("{name} is already there. Replace it?"),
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
    let front = GetForegroundWindow();
    let one_file = matches!(view.selection.as_slice(), [one] if !is_dir(one));
    set_enter_key(s.windows.kind == Kind::Open && front == s.arke && one_file && !view.renaming && !arke::popup_open());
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
    match choice(s.windows.kind, &view, &bar::name(), &is_dir) {
        Choice::Nothing(_) => {}
        Choice::GoInto(folder, _) => {
            arke::open(MAIN.get(), &folder, false);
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
            change(|s| (s.replace, s.replacing) = (s.replacing.is_some(), None));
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
    let extended = file_type.and_then(|t| windows_box::extension_of(t)).map(|e| format!("{answer}.{e}"));
    [Some(answer.to_string()), extended].into_iter().flatten().find(|p| Path::new(p).is_file()).map(|p| file_name(&p))
}

/// Enter in Arke picks the selected file, instead of opening it in its own program.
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

/// Finds out who Esc was meant for. On a thread of its own, as Arke can take a moment to say.
unsafe fn ask_about_esc() {
    let Some(s) = session().filter(|s| s.phase == Phase::Picking) else { return };
    let (main, arke) = (MAIN.get() as usize, s.arke as usize);
    std::thread::spawn(move || {
        let typing = pointed::typing_in(process_of(arke as HWND));
        PostMessageW(main as HWND, WM_ESC, typing as usize, arke as isize);
    });
}

/// Clears Arke's search box, path bar and the like, or else cancels.
unsafe fn follow_esc(typing: bool, arke: HWND) {
    if !session().is_some_and(|s| s.phase == Phase::Picking && s.arke == arke) {
        return;
    }
    if typing {
        // Posted, so it doesn't come back here as the hotkey.
        PostMessageW(arke, WM_KEYDOWN, VK_ESCAPE as usize, 0x0001_0001);
        PostMessageW(arke, WM_KEYUP, VK_ESCAPE as usize, 0xC001_0001);
    } else {
        cancel();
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

/// A double click on a file in Arke picks it too. Only watched while a file is being picked.
/// Everything the mouse does waits for this function, so it never asks Arke anything.
unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let mouse = &*(l as *const MSLLHOOKSTRUCT);
    if code == HC_ACTION as i32 && mouse.dwExtraInfo != PASSED_ON {
        if w as u32 == WM_LBUTTONUP && SWALLOW_UP.replace(false) {
            return 1;
        }
        if w as u32 == WM_LBUTTONDOWN && second_click(mouse) && in_file_list(mouse.pt) {
            LAST_CLICK.set((0, 0, 0));
            SWALLOW_UP.set(true);
            PostMessageW(MAIN.get(), WM_DOUBLE_CLICK, mouse.pt.x as usize, mouse.pt.y as isize);
            return 1;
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
    let (exe, user) = (safe(exe), safe(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Uses Arke in place of the Windows Open and Save boxes. To switch it off, open arke-picker.exe.</Description></RegistrationInfo>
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
        if say("Arke is standing in for Open and Save boxes.\n\nSwitch that off?", MB_YESNO | MB_ICONQUESTION) == IDYES {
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
            say("Another copy of Arke Picker is running and didn't close. Quit it, then open this again.", MB_ICONWARNING);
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
        WM_TIMER => tick(),
        WM_HOTKEY if w == ESC_KEY as usize => ask_about_esc(),
        WM_HOTKEY => accept(),
        WM_ESC => follow_esc(w == 1, l as HWND),
        WM_DOUBLE_CLICK => {
            let at = POINT { x: w as i32, y: l as i32 };
            change(|s| s.clicked = Some(Click { at, since: Instant::now(), under: pointed::ask(at.x, at.y) }));
        }
        bar::WM_BAR if w == Button::Ok as usize => accept(),
        bar::WM_BAR if w == Button::Types as usize => show_types(),
        bar::WM_BAR if w == Button::Windows as usize => give_up(),
        bar::WM_BAR => cancel(),

        WM_DESTROY => {
            if session().is_some() {
                give_up();
            }
            settle_early(EARLY.get());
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
            let hidden = HIDDEN.load(Ordering::Relaxed) as HWND;
            if IsWindow(hidden) != 0 {
                windows_box::make_visible(hidden);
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
                "Arke now stands in for Open and Save boxes, and will do so by itself every time you sign in.\n\nTo switch it off, open this again."
            } else {
                "Arke now stands in for Open and Save boxes, but Windows didn't let it start by itself when you sign in."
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
        let view = arke::View { folder: folder.map(Into::into), selection: selection.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        match choice(kind, &view, typed, &|p| !p.contains('.')) {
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
    }

    #[test]
    fn folder_takes_the_selected_or_the_shown_folder() {
        assert_eq!(pick(Kind::Folder, Some(r"D:\a"), &[], ""), r"D:\a");
        assert_eq!(pick(Kind::Folder, Some(r"D:\a"), &[r"D:\a\sub"], ""), r"D:\a\sub");
        assert_eq!(pick(Kind::Folder, Some(r"D:\a"), &[r"D:\a\x.txt"], ""), r"D:\a");
        assert_eq!(pick(Kind::Folder, None, &[], ""), "nothing");
    }
}
