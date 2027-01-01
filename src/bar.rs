//! The strip at the bottom of Arke while a file is being picked: name, file type and buttons,
//! in Arke's own colours.

use crate::{i18n::{self, Key}, win::wide};
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, AtomicU8, Ordering::SeqCst},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*, GdiPlus::*},
    System::{LibraryLoader::GetModuleHandleW, Registry::*},
    UI::{Controls::*, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

/// Sent to the main window when a button is clicked, with the `Button` in wParam.
pub const WM_BAR: u32 = WM_APP + 10;
/// The bar has faded out. wParam: which fade it was.
const WM_FADED: u32 = WM_APP + 11;
const FADE_IN: f32 = 140.0;
const FADE_OUT: f32 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(usize)]
pub enum Button {
    Ok = 1,
    Cancel = 2,
    Types = 3,
    Windows = 4,
}

#[derive(Clone, Default, PartialEq)]
pub struct Look {
    /// "Save as", "Open"...
    pub label: String,
    pub ok: String,
    /// The chosen file type; empty hides that button.
    pub file_type: String,
    /// Shown in the field when the name can't be typed.
    pub text: String,
    /// `text` is a hint rather than a choice.
    pub hint: bool,
    /// The name can be typed.
    pub typing: bool,
    /// The main button works.
    pub ready: bool,
}

#[derive(Clone, Copy)]
struct Colours {
    bar: u32,
    edge: u32,
    field: u32,
    button: u32,
    hover: u32,
    ink: u32,
    dim: u32,
    accent: u32,
    on_accent: u32,
}

struct Ui {
    window: HWND,
    edit: HWND,
    main: HWND,
    font: HFONT,
    field_brush: HBRUSH,
    colours: Colours,
    look: Look,
    hover: Option<Button>,
    down: Option<Button>,
    dpi: u32,
    /// Shown or fading in, as opposed to hidden or fading out.
    shown: bool,
}

thread_local!(static UI: RefCell<Option<Ui>> = const { RefCell::new(None) });

#[derive(Default, Clone)]
struct Layout {
    label: RECT,
    field: RECT,
    buttons: Vec<(Button, RECT)>,
}

fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with_borrow_mut(|ui| ui.as_mut().map(f))
}

pub fn window() -> HWND {
    with(|ui| ui.window).unwrap_or(null_mut())
}

pub fn edit() -> HWND {
    with(|ui| ui.edit).unwrap_or(null_mut())
}

// ---------------------------------------------------------------- colours

unsafe fn setting(key: &str, name: &str) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let status = RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut value as *mut u32 as *mut c_void, &mut size);
    (status == ERROR_SUCCESS).then_some(value)
}

/// Arke's black and light themes, with the Windows accent colour. All as 0xRRGGBB.
unsafe fn colours() -> Colours {
    let accent = setting(r"Software\Microsoft\Windows\DWM", "AccentColor").map_or(0x0078D4, |c| (c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF);
    let bright = ((accent >> 16 & 0xFF) * 299 + (accent >> 8 & 0xFF) * 587 + (accent & 0xFF) * 114) / 1000;
    let on_accent = if bright > 140 { 0x101012 } else { 0xFFFFFF };
    let light = setting(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme") == Some(1);
    if light {
        Colours { bar: 0xFBFBFB, edge: 0xD6D6D6, field: 0xFFFFFF, button: 0xEDEDED, hover: 0xE2E2E2, ink: 0x1B1B1B, dim: 0x6A6A6A, accent, on_accent }
    } else {
        Colours { bar: 0x1A1B1E, edge: 0x3A3C42, field: 0x0B0B0C, button: 0x2A2C31, hover: 0x383B41, ink: 0xE6E8EB, dim: 0x9BA0A8, accent, on_accent }
    }
}

fn gdi(rgb: u32) -> COLORREF {
    (rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16 & 0xFF
}

// ---------------------------------------------------------------- window

pub unsafe fn create(main: HWND) {
    let mut token = 0usize;
    let mut start: GdiplusStartupInput = std::mem::zeroed();
    start.GdiplusVersion = 1;
    GdiplusStartup(&mut token, &start, null_mut());

    let class = wide("ArkePickerBar");
    let mut info: WNDCLASSW = std::mem::zeroed();
    info.style = CS_DROPSHADOW;
    info.lpfnWndProc = Some(window_proc);
    info.hInstance = GetModuleHandleW(null());
    info.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    info.lpszClassName = class.as_ptr();
    RegisterClassW(&info);
    let window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), wide("Arke Picker bar").as_ptr(), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 10, 10, null_mut(), null_mut(), info.hInstance, null());
    let edit = CreateWindowExW(0, wide("EDIT").as_ptr(), null(), WS_CHILD | ES_AUTOHSCROLL as u32, 0, 0, 10, 10, window, null_mut(), info.hInstance, null());
    SetLayeredWindowAttributes(window, 0, 0, LWA_ALPHA);
    let round = DWMWCP_ROUND;
    DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &round as *const _ as *const c_void, 4);
    UI.set(Some(Ui { window, edit, main, font: null_mut(), field_brush: null_mut(), colours: colours(), look: Look::default(), hover: None, down: None, dpi: 0, shown: false }));
}

/// Picks up theme changes and the screen's scale.
unsafe fn refresh_style(dpi: u32) {
    let colours = colours();
    let font = CreateFontW(-(14 * dpi as i32 / 96), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI Variable Text").as_ptr());
    let brush = CreateSolidBrush(gdi(colours.field));
    let Some((window, edit, old_font, old_brush)) = with(|ui| {
        let old = (ui.window, ui.edit, ui.font, ui.field_brush);
        (ui.font, ui.field_brush, ui.colours, ui.dpi) = (font, brush, colours, dpi);
        old
    }) else { return };
    SendMessageW(edit, WM_SETFONT, font as usize, 0);
    DeleteObject(old_font);
    DeleteObject(old_brush);
    let edge = gdi(colours.edge);
    DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR as u32, &edge as *const _ as *const c_void, 4);
}

/// Puts the bar over the bottom of Arke's window.
pub unsafe fn show_over(arke: HWND) {
    let mut frame: RECT = std::mem::zeroed();
    if DwmGetWindowAttribute(arke, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut frame as *mut _ as *mut c_void, size_of::<RECT>() as u32) != 0 {
        GetWindowRect(arke, &mut frame);
    }
    let dpi = GetDpiForWindow(arke).max(96);
    let Some((window, old_dpi, visible)) = with(|ui| (ui.window, ui.dpi, IsWindowVisible(ui.window) != 0)) else { return };
    if old_dpi != dpi || !visible {
        refresh_style(dpi);
    }
    let px = |n: i32| n * dpi as i32 / 96;
    let width = (frame.right - frame.left - px(32)).min(px(880));
    let (x, y) = ((frame.left + frame.right - width) / 2, frame.bottom - px(14) - px(56));
    SetWindowPos(window, HWND_TOPMOST, x, y, width, px(56), SWP_NOACTIVATE | SWP_SHOWWINDOW);
    place_edit();
    if with(|ui| std::mem::replace(&mut ui.shown, true)) == Some(false) {
        // Everything is drawn before any of it can be seen.
        RedrawWindow(window, null(), null_mut(), RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN);
        fade(window, 255);
    }
}

/// Not once it has started fading out.
pub fn is_shown() -> bool {
    with(|ui| ui.shown) == Some(true)
}

pub unsafe fn hide() {
    if with(|ui| std::mem::replace(&mut ui.shown, false)) == Some(true) {
        fade(window(), 0);
    }
}

// ---------------------------------------------------------------- fading

/// Counts the fades, so that a new one ends the one before.
static FADE: AtomicU32 = AtomicU32::new(0);
static OPACITY: AtomicU8 = AtomicU8::new(0);

/// Whether "Animation effects" is on in Windows' settings.
unsafe fn animations() -> bool {
    let mut on = 1i32;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut c_void, 0);
    on != 0
}

/// Fades to an opacity, from wherever an earlier fade has got to. On a thread of its own, so that
/// it stays even while the rest is waiting for Arke.
unsafe fn fade(window: HWND, to: u8) {
    let this = FADE.fetch_add(1, SeqCst) + 1;
    let from = OPACITY.load(SeqCst);
    let length = if !animations() { 1.0 } else if to > from { FADE_IN } else { FADE_OUT };
    let window = window as usize;
    std::thread::spawn(move || {
        let window = window as HWND;
        let start = Instant::now();
        loop {
            // Waits for the screen's next picture: one step for each.
            if DwmFlush() != 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
            let part = (start.elapsed().as_secs_f32() * 1000.0 / length).min(1.0);
            let eased = 1.0 - (1.0 - part).powi(2);
            let opacity = (from as f32 + (to as f32 - from as f32) * eased).round() as u8;
            if FADE.load(SeqCst) != this {
                return;
            }
            OPACITY.store(opacity, SeqCst);
            SetLayeredWindowAttributes(window, 0, opacity, LWA_ALPHA);
            if part >= 1.0 {
                break;
            }
        }
        if to == 0 {
            PostMessageW(window, WM_FADED, this as usize, 0);
        }
    });
}

pub unsafe fn set_look(look: Look) {
    let changed = with(|ui| {
        let changed = ui.look != look;
        ui.look = look;
        changed
    });
    if changed == Some(true) {
        place_edit();
        InvalidateRect(window(), null(), 0);
    }
}

pub unsafe fn name() -> String {
    let mut buf = vec![0u16; 1024];
    let n = GetWindowTextW(edit(), buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub unsafe fn set_name(name: &str) {
    SetWindowTextW(edit(), wide(name).as_ptr());
}

/// Selects the name without its extension, ready to type over.
pub unsafe fn focus_name() {
    let name = name();
    let end = name.rfind('.').filter(|&dot| dot > 0).map_or(name.len(), |dot| dot);
    SetFocus(edit());
    SendMessageW(edit(), EM_SETSEL, 0, name[..end].encode_utf16().count() as isize);
}

/// Where a button is on screen, for opening a menu above it.
pub unsafe fn place_of(button: Button) -> RECT {
    let window = window();
    let mut place = layout().buttons.iter().find(|(b, _)| *b == button).map_or(RECT { left: 0, top: 0, right: 0, bottom: 0 }, |(_, r)| *r);
    let mut corner = POINT { x: 0, y: 0 };
    ClientToScreen(window, &mut corner);
    OffsetRect(&mut place, corner.x, corner.y);
    place
}

// ---------------------------------------------------------------- layout and drawing

unsafe fn text_width(dc: HDC, text: &str) -> i32 {
    let text: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
    size.cx
}

unsafe fn layout() -> Layout {
    let Some((window, font, look, dpi)) = with(|ui| (ui.window, ui.font, ui.look.clone(), ui.dpi.max(96))) else { return Layout::default() };
    let px = |n: i32| n * dpi as i32 / 96;
    let mut area: RECT = std::mem::zeroed();
    GetClientRect(window, &mut area);
    let dc = GetDC(window);
    let old = SelectObject(dc, font);
    let (top, bottom) = (px(10), area.bottom - px(10));
    let mut right = area.right - px(10);
    let mut buttons = Vec::new();
    let mut add = |button: Button, width: i32| {
        buttons.push((button, RECT { left: right - width, top, right, bottom }));
        right -= width + px(8);
    };
    add(Button::Ok, (text_width(dc, &look.ok) + px(36)).max(px(88)));
    add(Button::Cancel, text_width(dc, i18n::tr(Key::BarCancel)) + px(32));
    if area.right > px(620) {
        add(Button::Windows, text_width(dc, i18n::tr(Key::BarWindowsBox)) + px(24));
    }
    if !look.file_type.is_empty() {
        add(Button::Types, (text_width(dc, &look.file_type) + px(44)).min(px(210)));
    }
    let label = RECT { left: px(16), top, right: px(16) + text_width(dc, &look.label), bottom };
    SelectObject(dc, old);
    ReleaseDC(window, dc);
    let field = RECT { left: label.right + px(12), top, right, bottom };
    Layout { label, field, buttons }
}

unsafe fn place_edit() {
    let Some((edit, typing, dpi)) = with(|ui| (ui.edit, ui.look.typing, ui.dpi.max(96))) else { return };
    let px = |n: i32| n * dpi as i32 / 96;
    let field = layout().field;
    let dc = GetDC(edit);
    let old = SelectObject(dc, with(|ui| ui.font).unwrap_or(null_mut()));
    let mut font: TEXTMETRICW = std::mem::zeroed();
    GetTextMetricsW(dc, &mut font);
    SelectObject(dc, old);
    ReleaseDC(edit, dc);
    let height = font.tmHeight;
    let top = (field.top + field.bottom - height) / 2;
    MoveWindow(edit, field.left + px(12), top, (field.right - field.left - px(24)).max(0), height, 1);
    ShowWindow(edit, if typing { SW_SHOWNA } else { SW_HIDE });
}

unsafe fn round_rect(graphics: *mut GpGraphics, r: &RECT, radius: f32, fill: u32, edge: Option<u32>) {
    let (x, y, w, h, d) = (r.left as f32 + 0.5, r.top as f32 + 0.5, (r.right - r.left - 1) as f32, (r.bottom - r.top - 1) as f32, radius * 2.0);
    let mut path = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    let mut brush = null_mut();
    GdipCreateSolidFill(0xFF00_0000 | fill, &mut brush);
    GdipFillPath(graphics, brush as *mut GpBrush, path);
    GdipDeleteBrush(brush as *mut GpBrush);
    if let Some(edge) = edge {
        let mut pen = null_mut();
        GdipCreatePen1(0xFF00_0000 | edge, 1.0, UnitPixel, &mut pen);
        GdipDrawPath(graphics, pen, path);
        GdipDeletePen(pen);
    }
    GdipDeletePath(path);
}

unsafe fn draw_text(dc: HDC, text: &str, r: RECT, colour: u32, flags: DRAW_TEXT_FORMAT) {
    if text.is_empty() {
        // Windows reads the first character even when told there are none, and crashes.
        return;
    }
    let mut r = r;
    let text: Vec<u16> = text.encode_utf16().collect();
    SetTextColor(dc, gdi(colour));
    DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
}

unsafe fn paint(window: HWND) {
    let layout = layout();
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let screen = BeginPaint(window, &mut ps);
    let Some((font, c, look, hover, down, dpi)) = with(|ui| (ui.font, ui.colours, ui.look.clone(), ui.hover, ui.down, ui.dpi.max(96))) else { return };
    let px = |n: i32| n * dpi as i32 / 96;
    let mut area: RECT = std::mem::zeroed();
    GetClientRect(window, &mut area);
    let dc = CreateCompatibleDC(screen);
    let bitmap = CreateCompatibleBitmap(screen, area.right, area.bottom);
    let old_bitmap = SelectObject(dc, bitmap);
    let old_font = SelectObject(dc, font);

    let mut graphics = null_mut();
    GdipCreateFromHDC(dc, &mut graphics);
    GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
    GdipGraphicsClear(graphics, 0xFF00_0000 | c.bar);
    let radius = px(8) as f32;
    round_rect(graphics, &layout.field, radius, c.field, Some(c.edge));
    for (button, r) in &layout.buttons {
        let lit = hover == Some(*button) && (down.is_none() || down == Some(*button));
        let (fill, edge) = match button {
            Button::Ok if look.ready => (mix(c.accent, c.ink, if lit { 12 } else { 0 }), None),
            Button::Ok => (mix(c.button, c.bar, 40), None),
            Button::Windows => (if lit { c.button } else { c.bar }, None),
            _ => (if lit { c.hover } else { c.button }, None),
        };
        round_rect(graphics, r, radius, fill, edge);
    }
    GdipDeleteGraphics(graphics);

    SetBkMode(dc, TRANSPARENT as i32);
    draw_text(dc, &look.label, layout.label, c.dim, DT_LEFT);
    if !look.typing {
        let inside = RECT { left: layout.field.left + px(12), right: layout.field.right - px(12), ..layout.field };
        draw_text(dc, &look.text, inside, if look.hint { c.dim } else { c.ink }, DT_LEFT);
    }
    for (button, r) in &layout.buttons {
        match button {
            Button::Ok => draw_text(dc, &look.ok, *r, if look.ready { c.on_accent } else { c.dim }, DT_CENTER),
            Button::Cancel => draw_text(dc, i18n::tr(Key::BarCancel), *r, c.ink, DT_CENTER),
            Button::Windows => draw_text(dc, i18n::tr(Key::BarWindowsBox), *r, c.dim, DT_CENTER),
            Button::Types => {
                draw_text(dc, &look.file_type, RECT { left: r.left + px(12), right: r.right - px(28), ..*r }, c.ink, DT_LEFT);
                draw_text(dc, "\u{25BE}", RECT { left: r.right - px(28), ..*r }, c.dim, DT_CENTER);
            }
        }
    }
    BitBlt(screen, 0, 0, area.right, area.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old_font);
    SelectObject(dc, old_bitmap);
    DeleteObject(bitmap);
    DeleteDC(dc);
    EndPaint(window, &ps);
}

/// `percent` of the way from one colour to another.
fn mix(from: u32, to: u32, percent: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, shift| {
        let (a, b) = (from >> shift & 0xFF, to >> shift & 0xFF);
        all | ((a * (100 - percent) + b * percent) / 100) << shift
    })
}

// ---------------------------------------------------------------- mouse and keys

unsafe fn button_at(l: LPARAM) -> Option<Button> {
    let point = POINT { x: (l & 0xFFFF) as i16 as i32, y: (l >> 16 & 0xFFFF) as i16 as i32 };
    let ready = with(|ui| ui.look.ready).unwrap_or(false);
    layout().buttons.iter().find(|(b, r)| PtInRect(r, point) != 0 && (*b != Button::Ok || ready)).map(|(b, _)| *b)
}

unsafe fn press(button: Button) {
    // Fading out, it belongs to a box that has been answered. The next one may be on its way.
    if let Some(main) = with(|ui| ui.main).filter(|_| is_shown()) {
        PostMessageW(main, WM_BAR, button as usize, 0);
    }
}

unsafe fn set_state(hover: Option<Button>, down: Option<Button>) {
    let changed = with(|ui| {
        let changed = (ui.hover, ui.down) != (hover, down);
        (ui.hover, ui.down) = (hover, down);
        changed
    });
    if changed == Some(true) {
        InvalidateRect(window(), null(), 0);
    }
}

/// Where the word before the caret starts, with the spaces and dots after it.
fn word_start(text: &[u16], caret: usize) -> usize {
    let is_gap = |c: u16| c < 128 && !(c as u8).is_ascii_alphanumeric() && c != b'_' as u16;
    let before = &text[..caret.min(text.len())];
    let word = before.iter().rposition(|&c| !is_gap(c)).map_or(0, |last| last + 1);
    before[..word].iter().rposition(|&c| is_gap(c)).map_or(0, |gap| gap + 1)
}

/// Deletes what is selected in the name field, or else the word before the caret.
unsafe fn delete_word() {
    let edit = edit();
    let (mut start, mut end) = (0u32, 0u32);
    SendMessageW(edit, EM_GETSEL, &mut start as *mut u32 as usize, &mut end as *mut u32 as isize);
    if start == end {
        let text: Vec<u16> = name().encode_utf16().collect();
        SendMessageW(edit, EM_SETSEL, word_start(&text, end as usize), end as isize);
    }
    SendMessageW(edit, EM_REPLACESEL, 1, wide("").as_ptr() as isize);
}

/// Enter and Esc in the bar, and what Windows' plain text field leaves out: Ctrl+A and
/// Ctrl+Backspace. True if the key was one of those.
pub unsafe fn key(vk: usize) -> bool {
    let ctrl = GetKeyState(VK_CONTROL as i32) < 0 && GetKeyState(VK_MENU as i32) >= 0;
    match vk as u16 {
        VK_A if ctrl => {
            SendMessageW(edit(), EM_SETSEL, 0, -1);
        }
        VK_BACK if ctrl => delete_word(),
        // Also when the button isn't lit: that can lag behind a name that was typed fast.
        VK_RETURN => press(Button::Ok),
        VK_ESCAPE => press(Button::Cancel),
        _ => return false,
    }
    true
}

unsafe extern "system" fn window_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let down = with(|ui| ui.down).flatten();
    match msg {
        WM_PAINT => {
            paint(h);
            0
        }
        WM_ERASEBKGND => 1,
        WM_FADED => {
            if FADE.load(SeqCst) as usize == w {
                ShowWindow(h, SW_HIDE);
            }
            0
        }
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut track);
            set_state(button_at(l), down);
            0
        }
        WM_MOUSELEAVE => {
            set_state(None, down);
            0
        }
        WM_LBUTTONDOWN => {
            let button = button_at(l);
            set_state(button, button);
            SetCapture(h);
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            let button = button_at(l);
            set_state(button, None);
            if button.is_some() && button == down {
                press(button.unwrap());
            }
            0
        }
        WM_KEYDOWN if key(w) => 0,
        WM_CTLCOLOREDIT => {
            let Some((c, brush)) = with(|ui| (ui.colours, ui.field_brush)) else { return 0 };
            SetTextColor(w as HDC, gdi(c.ink));
            SetBkColor(w as HDC, gdi(c.field));
            brush as isize
        }
        // Closing it from outside means "never mind", not "destroy the bar".
        WM_CLOSE => {
            press(Button::Cancel);
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_word_to_delete() {
        let start = |text: &str| word_start(&text.encode_utf16().collect::<Vec<_>>(), text.encode_utf16().count());
        assert_eq!(start("my holiday photo"), 11);
        assert_eq!(start("my holiday "), 3);
        assert_eq!(start("report_v2.jpeg"), 10);
        assert_eq!(start("RÃ©sumÃ©"), 0);
        assert_eq!(start("..."), 0);
        assert_eq!(start(""), 0);
        // Only what is before the caret.
        assert_eq!(word_start(&"one two".encode_utf16().collect::<Vec<_>>(), 3), 0);
    }
}
