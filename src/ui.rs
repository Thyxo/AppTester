//! Vinduet: telefonen i midten, knapperne under den og panelet til venstre.
//! Alt tegnes forfra, når noget ændrer sig; `hits` husker, hvad der ligger hvor.

use crate::{
    airplay::State,
    app::App,
    gfx::{Color, Font, Gfx, Rect, font, mix, rect, rgba},
    input::{BleState, Button, Cmd, Pt, Rotation, Step, pt},
    keys::{self, Layout},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Input::Pointer::EnableMouseInPointer, Input::*, WindowsAndMessaging::*},
    },
    core::{BOOL, HSTRING, PCWSTR, Result, w},
};

const BG: Color = rgba(0x000000, 1.0);
const CARD: Color = rgba(0x1c1c1e, 1.0);
const FILL: Color = rgba(0x2c2c2e, 1.0);
const SEP: Color = rgba(0x545458, 0.6);
const WHITE: Color = rgba(0xffffff, 1.0);
const GRAY: Color = rgba(0xebebf5, 0.6);
const GRAY2: Color = rgba(0xebebf5, 0.38);
const BLUE: Color = rgba(0x0a84ff, 1.0);
const GREEN: Color = rgba(0x30d158, 1.0);
const ORANGE: Color = rgba(0xff9f0a, 1.0);
const RED: Color = rgba(0xff453a, 1.0);
const INDIGO: Color = rgba(0x5e5ce6, 1.0);
const TEAL: Color = rgba(0x40c8e0, 1.0);

const PANEL: f32 = 340.0;
const BAR: f32 = 62.0;
const WM_FRAME: u32 = WM_APP + 1;
pub const WM_SHOW_AGAIN: u32 = WM_APP + 2;
pub const CLASS: PCWSTR = w!("AppTesterVindue");

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Id {
    Home,
    Switcher,
    SoftKeyboard,
    Shot,
    Turn,
    Panel,
    Guide(u8),
    Mode(bool),
    Typing,
    Sound,
    OnTop,
    Sharp,
    Claude,
    CopySetup,
    BtKeyboard,
    Danish(bool),
    Restart,
    Stop,
    Advanced,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static MODAL: Cell<bool> = const { Cell::new(false) };
}
static PENDING: AtomicBool = AtomicBool::new(false);

struct Held {
    scan: (u8, bool),
    key: u8,
    /// Sat, når tegnet kræver andre hjælpetaster på iPhonen end på pc'en (fx @).
    mods: Option<u8>,
}

struct Ui {
    app: Arc<App>,
    hwnd: HWND,
    gfx: Option<Gfx>,
    dirty: bool,
    moving: bool,
    dpi: f32,
    size: (f32, f32),
    mouse: (f32, f32),
    hits: Vec<(Rect, Id)>,
    pressed: Option<Id>,
    /// Musen eller fingeren trykker på telefonen lige nu.
    touching: bool,
    captured: bool,
    buttons: u8,
    picture: Rect,
    landscape: bool,
    anims: HashMap<Id, f32>,
    stamp: Instant,
    open: Option<u8>,
    open_chosen: bool,
    advanced: bool,
    scroll: f32,
    content: f32,
    toast: Option<(String, Instant)>,
    held: Vec<Held>,
    mods: u8,
    /// Tekst uden en rigtig tast (emoji-panel, diktering) kommer som WM_CHAR lige bagefter.
    packets: u32,
}

pub fn run(app: Arc<App>) -> Result<()> {
    // SAFETY: standard Win32-opstart; alle strukturer lever under kaldene.
    unsafe {
        let _ = EnableMouseInPointer(true);
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(module.into()), PCWSTR(1 as _)).unwrap_or_default(),
            lpszClassName: CLASS,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("AppTester"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            800,
            800,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        let on = BOOL(1);
        let black = COLORREF(0);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &black as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &COLORREF(0x2e2c2c) as *const _ as _, 4);

        let settings = app.settings();
        let dpi = GetDpiForWindow(hwnd) as f32;
        let ui = Ui {
            app: app.clone(),
            hwnd,
            gfx: None,
            dirty: true,
            moving: false,
            dpi,
            size: (0.0, 0.0),
            mouse: (-1.0, -1.0),
            hits: vec![],
            pressed: None,
            touching: false,
            captured: false,
            buttons: 0,
            picture: Rect::default(),
            landscape: false,
            anims: HashMap::new(),
            stamp: Instant::now(),
            open: None,
            open_chosen: false,
            advanced: false,
            scroll: 0.0,
            content: 0.0,
            toast: None,
            held: vec![],
            mods: 0,
            packets: 0,
        };
        // Startstørrelse: hele telefonen i høj format, centreret på skærmen.
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut monitor);
        let work = monitor.rcWork;
        let k = dpi / 96.0;
        let h = (880.0 * k).min((work.bottom - work.top) as f32 * 0.96);
        let w = (if settings.panel { 800.0 } else { 460.0 } * k).min((work.right - work.left) as f32);
        let x = (work.left + work.right) as f32 / 2.0 - w / 2.0;
        let y = (work.top + work.bottom) as f32 / 2.0 - h / 2.0;
        let _ = SetWindowPos(hwnd, None, x as i32, y as i32, w as i32, h as i32, SWP_NOZORDER);
        UI.with(|u| *u.borrow_mut() = Some(ui));

        // Nyt billede eller ny tilstand fra de andre tråde: højst én ventende besked ad gangen.
        let window = hwnd.0 as usize;
        let poke = move || {
            if !PENDING.swap(true, Ordering::AcqRel) {
                let _ = PostMessageW(Some(HWND(window as _)), WM_FRAME, WPARAM(0), LPARAM(0));
            }
        };
        app.video.on_change(poke);
        app.input.on_change(poke);
        set_on_top(hwnd, settings.on_top);
        SetTimer(Some(hwnd), 1, 400, None);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let moving = with(|ui| {
                ui.paint();
                ui.moving
            })
            .unwrap_or(false);
            if moving {
                // Animation: ét trin pr. skærmopdatering, men beskeder kommer stadig først.
                let _ = DwmFlush();
            } else {
                let _ = WaitMessage();
            }
        }
    }
}

fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok()?.as_mut().map(f))
}

fn set_on_top(hwnd: HWND, on: bool) {
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    // SAFETY: eget vindue.
    unsafe {
        let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let done = LRESULT(0);
    // SAFETY: Windows kalder os med gyldige argumenter til hver besked.
    unsafe {
        match msg {
            WM_DESTROY => {
                PostQuitMessage(0);
                return done;
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                with(|ui| {
                    ui.dirty = true;
                    if MODAL.get() {
                        ui.paint();
                    }
                });
                return done;
            }
            WM_FRAME => {
                PENDING.store(false, Ordering::Release);
                with(|ui| {
                    ui.dirty = true;
                    if MODAL.get() {
                        ui.paint();
                    }
                });
                return done;
            }
            WM_SHOW_AGAIN => {
                let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
                let _ = SetForegroundWindow(hwnd);
                return done;
            }
            WM_ENTERSIZEMOVE => MODAL.set(true),
            WM_EXITSIZEMOVE => MODAL.set(false),
            WM_SIZE => {
                with(|ui| {
                    ui.dirty = true;
                    if MODAL.get() {
                        ui.paint();
                    }
                });
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                with(|ui| ui.dirty = true);
                return done;
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lp.0 as *mut MINMAXINFO);
                let k = GetDpiForWindow(hwnd) as f32 / 96.0;
                info.ptMinTrackSize = POINT { x: (380.0 * k) as i32, y: (520.0 * k) as i32 };
                return done;
            }
            WM_TIMER => {
                with(|ui| ui.dirty = true);
                return done;
            }
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
                if primary(wp) {
                    let (x, y) = client(hwnd, lp);
                    with(|ui| ui.pointer(msg, wp, x, y));
                    return done;
                }
            }
            WM_POINTERCAPTURECHANGED | WM_POINTERLEAVE => {
                with(|ui| ui.pointer_lost(msg == WM_POINTERCAPTURECHANGED));
                return done;
            }
            WM_POINTERWHEEL | WM_POINTERHWHEEL => {
                let (x, y) = client(hwnd, lp);
                let notches = (wp.0 >> 16) as i16 as f64 / 120.0;
                with(|ui| ui.wheel(x, y, notches, msg == WM_POINTERHWHEEL));
                return done;
            }
            WM_INPUT => {
                with(|ui| ui.raw_mouse(HRAWINPUT(lp.0 as _)));
            }
            WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
                let hand = with(|ui| ui.hot().is_some()).unwrap_or(false);
                SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
                return LRESULT(1);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
                let alt_f4 = msg == WM_SYSKEYDOWN && wp.0 == VK_F4.0 as usize;
                if !alt_f4 && with(|ui| ui.key(wp.0 as u32, lp.0, up)).unwrap_or(false) {
                    return done;
                }
            }
            WM_CHAR => {
                with(|ui| ui.packet(wp.0 as u32));
                return done;
            }
            // Alt må ikke åbne vinduesmenuen, mens der skrives på telefonen.
            WM_SYSCHAR => return done,
            WM_SYSCOMMAND if (wp.0 & 0xfff0) as u32 == SC_KEYMENU => return done,
            WM_KILLFOCUS => {
                with(|ui| ui.focus_lost());
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn primary(wp: WPARAM) -> bool {
    (wp.0 >> 16) as u32 & 0x2000 != 0
}
fn client(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let mut p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
    // SAFETY: eget vindue og en lokal struktur.
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
        let k = GetDpiForWindow(hwnd) as f32 / 96.0;
        (p.x as f32 / k, p.y as f32 / k)
    }
}

impl Ui {
    // ---- Mus og finger ----

    fn hot(&self) -> Option<Id> {
        if self.touching || self.captured {
            return None;
        }
        self.hits.iter().rev().find(|(r, _)| r.contains(self.mouse.0, self.mouse.1)).map(|(_, id)| *id)
    }

    fn unit(&self, x: f32, y: f32) -> Pt {
        let r = self.picture;
        pt(((x - r.x) / r.w).clamp(0.0, 1.0) as f64, ((y - r.y) / r.h).clamp(0.0, 1.0) as f64)
    }

    fn on_phone(&self, x: f32, y: f32) -> bool {
        self.app.live() && self.picture.contains(x, y)
    }

    fn pointer(&mut self, msg: u32, wp: WPARAM, x: f32, y: f32) {
        self.mouse = (x, y);
        // SAFETY: læser kun tasternes tilstand.
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        match msg {
            WM_POINTERDOWN => {
                let second = (wp.0 >> 16) as u32 & 0x20 != 0;
                if let Some(id) = self.hot() {
                    self.pressed = Some(id);
                } else if self.on_phone(x, y) {
                    if second {
                        // Højreklik = hjem, som på en trackpad-tilsluttet iPhone.
                        self.app.input.send(Cmd::Run(vec![Step::Button(Button::Home)]));
                    } else if self.app.settings().touch {
                        self.touching = true;
                        self.app.input.send(Cmd::Down { p: self.unit(x, y), pinch: ctrl });
                        if self.app.connected().is_none() {
                            self.say("Styringen er ikke forbundet endnu. Se trin 2.");
                        }
                    } else {
                        self.capture(true);
                    }
                }
            }
            WM_POINTERUPDATE if self.touching => self.app.input.send(Cmd::Move(self.unit(x, y))),
            WM_POINTERUP => {
                if std::mem::take(&mut self.touching) {
                    self.app.input.send(Cmd::Up(self.unit(x, y)));
                }
                if let Some(id) = self.pressed.take()
                    && self.hot() == Some(id)
                {
                    self.click(id);
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn pointer_lost(&mut self, capture: bool) {
        if capture && std::mem::take(&mut self.touching) {
            self.app.input.send(Cmd::Up(self.unit(self.mouse.0, self.mouse.1)));
        }
        if !self.touching {
            self.pressed = None;
            self.mouse = (-1.0, -1.0);
        }
        self.dirty = true;
    }

    fn wheel(&mut self, x: f32, y: f32, notches: f64, sideways: bool) {
        if self.captured {
            return;
        }
        if self.app.settings().panel && x < PANEL {
            let most = (self.content - self.size.1).max(0.0);
            self.scroll = (self.scroll - notches as f32 * 60.0).clamp(0.0, most);
            self.dirty = true;
        } else if self.on_phone(x, y) {
            if self.app.settings().touch {
                let (dx, dy) = if sideways { (notches, 0.0) } else { (0.0, notches) };
                self.app.input.send(Cmd::Wheel { p: self.unit(x, y), dx, dy });
            } else {
                self.app.input.send(Cmd::Mouse { buttons: 0, dx: 0, dy: 0, wheel: notches.round() as i32 });
            }
        }
    }

    /// Mus-tilstand: pc'ens mus bliver telefonens, til man trykker Esc.
    fn capture(&mut self, on: bool) {
        if self.captured == on {
            return;
        }
        self.captured = on;
        self.buttons = 0;
        self.dirty = true;
        // SAFETY: eget vindue; markøren låses til et punkt på telefonen og slippes igen.
        unsafe {
            let device = RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 2,
                dwFlags: if on { RAWINPUTDEVICE_FLAGS(0) } else { RIDEV_REMOVE },
                hwndTarget: if on { self.hwnd } else { HWND::default() },
            };
            let _ = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32);
            if on {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let _ = ClipCursor(Some(&RECT { left: p.x, top: p.y, right: p.x + 1, bottom: p.y + 1 }));
                ShowCursor(false);
            } else {
                let _ = ClipCursor(None);
                ShowCursor(true);
                self.app.input.send(Cmd::Mouse { buttons: 0, dx: 0, dy: 0, wheel: 0 });
            }
        }
    }

    fn raw_mouse(&mut self, handle: HRAWINPUT) {
        if !self.captured {
            return;
        }
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        // SAFETY: bufferen er stor nok til en mus-hændelse, og typen tjekkes før brug.
        let mouse = unsafe {
            let read = GetRawInputData(handle, RID_INPUT, Some(&mut raw as *mut _ as _), &mut size, size_of::<RAWINPUTHEADER>() as u32);
            if read == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
                return;
            }
            raw.data.mouse
        };
        // SAFETY: unionens to udgaver har samme bits.
        let (flags, data) = unsafe { (mouse.Anonymous.Anonymous.usButtonFlags as u32, mouse.Anonymous.Anonymous.usButtonData) };
        for (down, up, bit) in [
            (RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP, 1),
            (RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP, 2),
            (RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP, 4),
        ] {
            if flags & down != 0 {
                self.buttons |= bit;
            }
            if flags & up != 0 {
                self.buttons &= !bit;
            }
        }
        let wheel = if flags & RI_MOUSE_WHEEL != 0 { data as i16 as i32 / 120 } else { 0 };
        self.app.input.send(Cmd::Mouse { buttons: self.buttons, dx: mouse.lLastX, dy: mouse.lLastY, wheel });
    }

    // ---- Tastatur ----

    fn send_keys(&self) {
        let keys: Vec<u8> = self.held.iter().map(|h| h.key).collect();
        let mods = self.held.last().and_then(|h| h.mods).unwrap_or(self.mods);
        self.app.input.send(Cmd::Keys { mods, keys });
    }

    fn key(&mut self, vk: u32, lp: isize, up: bool) -> bool {
        let scan = ((lp >> 16) as u8, lp >> 24 & 1 != 0);
        let repeat = lp >> 30 & 1 != 0 && !up;
        if self.captured && vk == VK_ESCAPE.0 as u32 {
            self.capture(false);
            return true;
        }
        let s = self.app.settings();
        if !s.typing || !s.bt_keyboard || self.app.connected().is_none() {
            return false;
        }
        if vk == VK_PACKET.0 as u32 {
            self.packets += !up as u32;
            return true;
        }
        if scan == (0x1D, false) && !up && altgr_follows() {
            return true;
        }
        // Ctrl bliver til Cmd, så Ctrl+C, Ctrl+A og Ctrl+Z virker, som man er vant til.
        let modifier = match scan {
            (0x1D, _) => Some(keys::CMD),
            (0x2A, false) => Some(keys::SHIFT),
            (0x36, false) => Some(0x20),
            (0x38, false) => Some(keys::ALT),
            (0x38, true) => Some(0x40),
            _ => None,
        };
        if let Some(bit) = modifier {
            if up {
                self.mods &= !bit;
            } else {
                self.mods |= bit;
                if bit == 0x40 {
                    self.mods &= !keys::CMD; // Windows sender et falsk Ctrl sammen med AltGr
                }
            }
            if !repeat {
                self.send_keys();
            }
            return true;
        }
        if up {
            self.held.retain(|h| h.scan != scan);
            self.send_keys();
            return true;
        }
        if repeat {
            return true; // iPhonen gentager selv
        }
        if vk == VK_V.0 as u32 && self.mods & keys::CMD != 0 && self.mods & 0x22 != 0 {
            self.type_clipboard(s.layout);
            return true;
        }
        let Some(mut key) = keys::from_scancode(scan.0, scan.1) else { return false };
        let mut mods = None;
        if self.mods & (keys::CMD | keys::ALT) == 0
            && let Some(c) = typed(vk, scan.0)
            && let [(m, k)] = keys::for_char(c, s.layout)[..]
        {
            (mods, key) = (Some(m), k);
        }
        self.held.push(Held { scan, key, mods });
        self.send_keys();
        true
    }

    fn packet(&mut self, code: u32) {
        if self.packets == 0 {
            return; // en almindelig tast, som allerede er sendt
        }
        self.packets -= 1;
        if let Some(c) = char::from_u32(code) {
            let (strokes, _) = keys::for_text(&c.to_string(), self.app.settings().layout);
            self.app.input.send(Cmd::Run(vec![Step::Keys(strokes)]));
        }
    }

    /// Ctrl+Shift+V skriver pc'ens udklipsholder på telefonen, tegn for tegn.
    fn type_clipboard(&mut self, layout: Layout) {
        self.held.clear();
        self.mods = 0;
        self.send_keys();
        let Some(text) = clipboard_text(self.hwnd) else { return };
        let (strokes, _) = keys::for_text(&text.chars().take(4000).collect::<String>(), layout);
        self.app.input.send(Cmd::Run(vec![Step::Keys(strokes)]));
    }

    fn focus_lost(&mut self) {
        self.capture(false);
        if self.mods != 0 || !self.held.is_empty() {
            self.mods = 0;
            self.held.clear();
            self.send_keys();
        }
    }

    // ---- Knapper ----

    fn say(&mut self, text: &str) {
        self.toast = Some((text.into(), Instant::now()));
        self.dirty = true;
    }

    fn press(&mut self, button: Button) {
        if self.app.connected().is_some() {
            self.app.input.send(Cmd::Run(vec![Step::Button(button)]));
        } else {
            self.say("Styringen er ikke forbundet endnu. Se trin 2.");
        }
    }

    fn click(&mut self, id: Id) {
        let app = self.app.clone();
        match id {
            Id::Home => self.press(Button::Home),
            Id::Switcher => self.press(Button::AppSwitcher),
            Id::SoftKeyboard => self.press(Button::Keyboard),
            Id::Turn => {
                app.change(|s| s.flip = !s.flip);
                self.say(if self.landscape { "Trykkene er drejet 180°" } else { "Bruges, når telefonen ligger ned, og trykkene rammer omvendt" });
            }
            Id::Shot => match app.video.snapshot() {
                Some(shot) => {
                    copy_image(self.hwnd, &shot);
                    match app.save_shot(&shot) {
                        Ok(_) => self.say("Gemt i Billeder\\AppTester og kopieret"),
                        Err(e) => self.say(&format!("Kunne ikke gemme: {e}")),
                    }
                }
                None => self.say("Skærmen er ikke forbundet endnu. Se trin 1."),
            },
            Id::Panel => {
                app.change(|s| s.panel = !s.panel);
                self.resize_for_panel(app.settings().panel);
            }
            Id::Guide(n) => {
                self.open = if self.open == Some(n) { None } else { Some(n) };
                self.open_chosen = true;
            }
            Id::Mode(touch) => app.change(|s| s.touch = touch),
            Id::Typing => app.change(|s| s.typing = !s.typing),
            Id::Sound => {
                app.change(|s| s.sound = !s.sound);
                app.airplay.sound.store(app.settings().sound, Ordering::Relaxed);
            }
            Id::OnTop => {
                app.change(|s| s.on_top = !s.on_top);
                set_on_top(self.hwnd, app.settings().on_top);
            }
            Id::Sharp => {
                app.change(|s| s.sharp = !s.sharp);
                app.airplay.resize(app.settings().size());
                self.say("Vælg AppTester i Skærmspejling igen");
            }
            Id::Claude => {
                if app.settings().claude {
                    app.stop_claude();
                } else {
                    app.change(|s| s.claude = true);
                }
            }
            Id::Stop => {
                app.stop_claude();
                self.say("Claude er stoppet. Slå \"Claude må styre\" til for at fortsætte.");
            }
            Id::CopySetup => {
                let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
                copy_text(self.hwnd, &format!("claude mcp add --scope user apptester -- \"{exe}\" mcp"));
                self.say("Kopieret. Kør den i en terminal, og genstart Claude.");
            }
            Id::BtKeyboard => {
                app.change(|s| s.bt_keyboard = !s.bt_keyboard);
                app.input.send(Cmd::Bluetooth { keyboard: app.settings().bt_keyboard });
                self.say("Glem pc'en i iPhonens Bluetooth, og par igen");
            }
            Id::Danish(on) => app.change(|s| s.layout = if on { Layout::Dansk } else { Layout::Us }),
            Id::Restart => {
                app.input.send(Cmd::Bluetooth { keyboard: app.settings().bt_keyboard });
                app.airplay.resize(app.settings().size());
                self.say("Starter forbindelserne igen");
            }
            Id::Advanced => self.advanced = !self.advanced,
        }
        self.dirty = true;
    }

    /// Panelet lægges til eller fra i bredden, så telefonen beholder sin størrelse.
    fn resize_for_panel(&mut self, open: bool) {
        // SAFETY: eget vindue. WM_SIZE springes over, mens vi er i gang, og målet læses ved næste tegning.
        unsafe {
            if IsZoomed(self.hwnd).as_bool() {
                return;
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            let d = (PANEL * self.dpi / 96.0) as i32;
            let (x, w) = if open { (r.left - d, r.right - r.left + d) } else { (r.left + d, r.right - r.left - d) };
            let _ = SetWindowPos(self.hwnd, None, x.max(0), r.top, w, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    // ---- Tegning ----

    /// Blød overgang mod målet. Svarer med værdien lige nu.
    fn anim(&mut self, id: Id, goal: f32, dt: f32) -> f32 {
        let v = self.anims.entry(id).or_insert(goal);
        *v += (goal - *v) * (1.0 - (-dt * 18.0).exp());
        if (goal - *v).abs() < 0.004 {
            *v = goal;
        } else {
            self.moving = true;
        }
        *v
    }

    fn paint(&mut self) {
        if !self.dirty && !self.moving {
            return;
        }
        let dt = self.stamp.elapsed().as_secs_f32().min(0.05);
        self.stamp = Instant::now();
        let was_moving = self.moving;
        self.moving = false;
        self.dirty = false;
        // SAFETY: eget vindue.
        let (pixels, dpi) = unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut r);
            ((r.right as u32, r.bottom as u32), GetDpiForWindow(self.hwnd) as f32)
        };
        if pixels.0 == 0 || pixels.1 == 0 {
            return;
        }
        self.dpi = dpi;
        self.size = (pixels.0 as f32 * 96.0 / dpi, pixels.1 as f32 * 96.0 / dpi);
        let mut gfx = match self.gfx.take().map(Ok).unwrap_or_else(|| Gfx::new(self.hwnd)) {
            Ok(gfx) => gfx,
            Err(e) => return crate::log!("grafik: {e}"),
        };
        let result = gfx.begin(pixels, dpi, BG).and_then(|_| {
            self.hits.clear();
            let panel = self.app.settings().panel;
            let left = if panel { PANEL } else { 0.0 };
            self.stage(&mut gfx, rect(left, 0.0, self.size.0 - left, self.size.1), if was_moving { dt } else { 0.016 })?;
            if panel {
                self.panel(&mut gfx, dt);
            }
            gfx.end()
        });
        match result {
            Ok(()) => self.gfx = Some(gfx),
            // Grafikkortet blev nulstillet (fx efter dvale): begynd forfra.
            Err(e) => {
                crate::log!("grafik: {e}");
                self.moving = true;
            }
        }
    }

    fn stage(&mut self, g: &mut Gfx, area: Rect, dt: f32) -> Result<()> {
        let latest = self.app.video.latest().filter(|_| self.app.live());
        let aspect = latest.map_or(1206.0 / 2622.0, |l| l.width as f32 / l.height as f32);
        self.landscape = aspect > 1.0;
        let flip = self.app.settings().flip;
        self.app.input.set_rotation(match (self.landscape, flip) {
            (false, _) => Rotation::R0,
            (true, false) => Rotation::R90,
            (true, true) => Rotation::R270,
        });

        // Telefonen
        let bezel = 9.0;
        let room = rect(area.x + 24.0, area.y + 14.0, area.w - 48.0, area.h - BAR - 44.0).inset(bezel);
        let scale = (room.w / aspect).min(room.h);
        let (w, h) = (scale * aspect, scale);
        let screen = rect((room.x + (room.w - w) / 2.0).round(), (room.y + (room.h - h) / 2.0).round(), w, h);
        self.picture = screen;
        let radius = w.min(h) * 0.137;
        let frame = screen.inset(-bezel);
        g.shadow(frame, radius + bezel, 26.0, 0.0);
        g.gradient(frame.inset(-2.0), radius + bezel + 2.0, rgba(0x6b6b70, 1.0), rgba(0x3a3a3d, 1.0));
        g.fill(frame.inset(-0.5), radius + bezel + 0.5, rgba(0x0b0b0c, 1.0));
        match latest {
            Some(latest) => {
                g.fill(screen, radius, BG);
                g.picture(&latest, screen, radius)?;
            }
            None => self.empty_phone(g, screen, radius),
        }
        for dot in self.app.input.dots.lock().unwrap().iter() {
            let (x, y) = (screen.x + dot.x as f32 * screen.w, screen.y + dot.y as f32 * screen.h);
            g.circle(x, y, 19.0, rgba(0xff9f0a, 0.30));
            g.circle(x, y, 11.0, rgba(0xffffff, 0.85));
        }
        if self.captured {
            self.pill(g, area, area.y + 26.0, "Musen styrer telefonen · Esc slipper", BLUE, None);
        } else if self.app.settings().claude && self.app.claude_active() {
            let doing = self.app.claude.lock().unwrap().doing.clone().unwrap_or("Claude styrer".into());
            self.pill(g, area, area.y + 26.0, &doing, ORANGE, Some(Id::Stop));
        }
        self.toolbar(g, area, dt);
        if let Some((text, at)) = self.toast.clone() {
            if at.elapsed() < Duration::from_millis(3800) {
                let wide = (area.w - 40.0).min(340.0);
                let f = font(13.0, 500).center();
                let h = g.paragraph(&text, 0.0, 0.0, wide - 36.0, f, None);
                let r = rect(area.x + (area.w - wide) / 2.0, area.y + area.h - BAR - 40.0 - h - 22.0, wide, h + 22.0);
                g.glass(r, 20.0);
                g.paragraph(&text, r.x + 18.0, r.y + 11.0, wide - 36.0, f, Some(WHITE));
            } else {
                self.toast = None;
            }
        }
        Ok(())
    }

    fn empty_phone(&mut self, g: &mut Gfx, s: Rect, radius: f32) {
        g.gradient(s, radius, rgba(0x14213d, 1.0), rgba(0x05070d, 1.0));
        let (title, text, color) = match self.app.airplay.state() {
            State::Starting => ("Gør klar", "Et øjeblik …".to_string(), GRAY),
            State::Failed(why) => ("Skærmen virker ikke", why, RED),
            _ => (
                "Klar til din iPhone",
                "Åbn Kontrolcenter, tryk på Skærmspejling, og vælg AppTester".to_string(),
                BLUE,
            ),
        };
        let mid = s.y + s.h * 0.42;
        let x = s.x + s.w / 2.0;
        g.circle(x, mid - 62.0, 38.0, rgba(0xffffff, 0.08));
        g.icon('\u{E8EA}', rect(x - 38.0, mid - 100.0, 76.0, 76.0), 32.0, color);
        g.text(title, rect(s.x + 10.0, mid, s.w - 20.0, 28.0), font(19.0, 700).center(), WHITE);
        let w = (s.w - 48.0).min(260.0);
        g.paragraph(&text, x - w / 2.0, mid + 36.0, w, font(13.5, 400).center(), Some(GRAY));
    }

    fn pill(&mut self, g: &mut Gfx, area: Rect, y: f32, text: &str, color: Color, stop: Option<Id>) {
        let w = (text.chars().count() as f32 * 7.4 + if stop.is_some() { 118.0 } else { 50.0 }).min(area.w - 20.0);
        let r = rect(area.x + (area.w - w) / 2.0, y, w, 40.0);
        g.glass(r, 20.0);
        g.circle(r.x + 20.0, r.y + 20.0, 4.5, color);
        let end = if stop.is_some() { 76.0 } else { 12.0 };
        g.text(text, rect(r.x + 33.0, r.y, w - 33.0 - end, 40.0), font(13.0, 600), WHITE);
        if let Some(id) = stop {
            let b = rect(r.x + w - 70.0, r.y + 5.0, 65.0, 30.0);
            let hot = self.hot() == Some(id);
            g.fill(b, 15.0, if hot { mix(RED, WHITE, 0.15) } else { RED });
            g.text("Stop", b, font(13.0, 700).center(), WHITE);
            self.hits.push((b, id));
        }
    }

    fn toolbar(&mut self, g: &mut Gfx, area: Rect, dt: f32) {
        let panel = self.app.settings().panel;
        let items = [
            (Id::Panel, '\u{E700}', "Panel"),
            (Id::Home, '\u{E80F}', "Hjem"),
            (Id::Switcher, '\u{E7C4}', "Apps"),
            (Id::SoftKeyboard, '\u{E765}', "Tastatur"),
            (Id::Turn, '\u{E7AD}', "Vend"),
            (Id::Shot, '\u{E722}', "Foto"),
        ];
        let each = ((area.w - 28.0) / items.len() as f32).min(62.0);
        let w = each * items.len() as f32 + 12.0;
        let bar = rect(area.x + (area.w - w) / 2.0, area.y + area.h - BAR - 14.0, w, BAR);
        g.glass(bar, BAR / 2.0);
        for (i, (id, glyph, label)) in items.into_iter().enumerate() {
            let r = rect(bar.x + 6.0 + i as f32 * each, bar.y + 6.0, each, BAR - 12.0);
            let (hot, down) = (self.hot() == Some(id), self.pressed == Some(id));
            let t = self.anim(id, if down { 1.0 } else if hot { 0.55 } else { 0.0 }, dt);
            let on = id == Id::Panel && panel;
            g.fill(r, r.h / 2.0, rgba(0xffffff, 0.12 * t));
            let faded = matches!(id, Id::Turn) && !self.landscape;
            let color = if on { BLUE } else if faded { GRAY2 } else { WHITE };
            let sink = if down { 1.0 } else { 0.0 };
            g.icon(glyph, rect(r.x, r.y + 5.0 + sink, r.w, 24.0), 18.5, color);
            g.text(label, rect(r.x, r.y + 30.0 + sink, r.w, 15.0), font(10.0, 600).center(), if on { BLUE } else { GRAY });
            self.hits.push((r, id));
        }
    }

    #[allow(clippy::type_complexity)]
    fn panel(&mut self, g: &mut Gfx, dt: f32) {
        self.scroll = self.scroll.clamp(0.0, (self.content - self.size.1).max(0.0));
        let phone_hits = std::mem::take(&mut self.hits);
        let settings = self.app.settings();
        let (x, w) = (18.0, PANEL - 26.0);
        g.clip(rect(0.0, 0.0, PANEL, self.size.1));
        let mut y = 14.0 - self.scroll;
        g.text("AppTester", rect(x + 4.0, y, w, 44.0), font(32.0, 700), WHITE);
        y += 58.0;

        // Forbindelse
        let screen = self.app.airplay.state();
        let ble = self.app.input.ble();
        let live = screen == State::Live;
        let connected = matches!(ble, BleState::Connected(_));
        if !self.open_chosen {
            self.open = if !live { Some(1) } else if !connected { Some(2) } else { None };
        }
        let pc = std::env::var("COMPUTERNAME").unwrap_or("pc'en".into());
        let size = self.app.video.latest().map(|l| format!("{} × {}", l.width, l.height)).unwrap_or_default();
        let screen_text = match &screen {
            State::Live => format!("{size} · {} billeder/sek.", self.app.airplay.fps.load(Ordering::Relaxed)),
            State::Waiting => "Venter på iPhonen".into(),
            State::Starting => "Starter …".into(),
            State::Failed(why) => why.clone(),
        };
        let ble_text = match &ble {
            BleState::Connected(name) => format!("{name} er forbundet"),
            BleState::Pairing => "Godkend parringen på pc'en".into(),
            BleState::Waiting => "Ikke parret eller ikke i nærheden".into(),
            BleState::Starting => "Starter Bluetooth …".into(),
            BleState::Failed(why) => why.clone(),
        };
        let guide2 = if settings.touch {
            format!(
                "1. Åbn Indstillinger → Bluetooth på iPhonen, tryk på {pc}, og vælg Par.\n\
                 2. Se på pc'en med det samme: Windows viser en besked nederst til højre. Klik på den, og vælg Tillad, inden der er gået 30 sekunder.\n\
                 3. Slå Tilgængelighed → Zoom til. Du skal ikke zoome ind; det er kun derfor, trykkene kommer igennem.\n\
                 Sker der ikke noget, når du trykker? Tryk ⓘ ved {pc} i Bluetooth-listen, vælg Glem denne enhed, og par igen."
            )
        } else {
            format!(
                "1. Åbn Indstillinger → Bluetooth, tryk på {pc}, og vælg Par.\n\
                 2. Se på pc'en med det samme: Windows viser en besked nederst til højre. Klik på den, og vælg Tillad, inden der er gået 30 sekunder.\n\
                 3. Slå Tilgængelighed → Berøring → AssistiveTouch til.\n\
                 4. Klik på telefonen her for at styre. Esc slipper musen."
            )
        };
        let guide1 = "1. Hav iPhonen på samme wifi som pc'en.\n2. Åbn Kontrolcenter, og tryk på Skærmspejling.\n\
                      3. Vælg AppTester. Spørger Windows om netværk, så tillad det.";
        y = self.caption(g, x, y, "Forbindelse");
        let rows: [(u8, &str, char, Color, String, bool, bool, &str); 2] = [
            (1, "Skærm", '\u{E8EA}', BLUE, screen_text, live, matches!(screen, State::Failed(_)), guide1),
            (2, "Styring", '\u{E702}', INDIGO, ble_text, connected, matches!(ble, BleState::Failed(_)), &guide2),
        ];
        let guide_font = font(13.0, 400);
        let heights: Vec<f32> = rows
            .iter()
            .map(|r| 62.0 + if self.open == Some(r.0) { g.paragraph(r.7, 0.0, 0.0, w - 74.0, guide_font, None) + 16.0 } else { 0.0 })
            .collect();
        g.fill(rect(x, y, w, heights.iter().sum()), 26.0, CARD);
        for (i, (n, title, glyph, color, detail, ok, failed, guide)) in rows.into_iter().enumerate() {
            let r = rect(x, y, w, 62.0);
            self.row(g, r, title, &detail, glyph, color, i > 0);
            let c = (x + w - 28.0, y + 31.0);
            if ok {
                g.circle(c.0, c.1, 11.0, GREEN);
                g.line((c.0 - 4.5, c.1 + 0.3), (c.0 - 1.2, c.1 + 3.6), 2.0, WHITE);
                g.line((c.0 - 1.2, c.1 + 3.6), (c.0 + 4.8, c.1 - 3.4), 2.0, WHITE);
            } else if failed {
                g.circle(c.0, c.1, 11.0, RED);
                g.line((c.0 - 3.5, c.1 - 3.5), (c.0 + 3.5, c.1 + 3.5), 2.0, WHITE);
                g.line((c.0 - 3.5, c.1 + 3.5), (c.0 + 3.5, c.1 - 3.5), 2.0, WHITE);
            } else {
                g.stroke(rect(c.0 - 11.0, c.1 - 11.0, 22.0, 22.0), 11.0, 2.0, GRAY2);
                g.text(&n.to_string(), rect(c.0 - 11.0, c.1 - 11.5, 22.0, 22.0), font(11.5, 700).center(), GRAY);
            }
            self.hits.push((r, Id::Guide(n)));
            if self.open == Some(n) {
                g.paragraph(guide, x + 58.0, y + 60.0, w - 74.0, guide_font, Some(GRAY));
            }
            y += heights[i];
        }
        y += 22.0;

        // Styring
        y = self.caption(g, x, y, "Styr med");
        self.segment(g, rect(x, y, w, 40.0), ["Touch", "Mus"], [Id::Mode(true), Id::Mode(false)], settings.touch, dt);
        y += 48.0;
        let hint = if settings.touch { "Klik og træk som med en finger. Ctrl + træk zoomer." } else { "Reserve, hvis touch driller. Bruger AssistiveTouch." };
        y += g.paragraph(hint, x + 14.0, y, w - 28.0, font(12.0, 400), Some(GRAY2)) + 12.0;
        let toggles = [
            (Id::Typing, "Skriv med pc'ens tastatur", '\u{E765}', TEAL, settings.typing),
            (Id::Sound, "Lyd fra telefonen", '\u{E767}', RED, settings.sound),
            (Id::OnTop, "Altid øverst", '\u{E718}', GREEN, settings.on_top),
        ];
        y = self.toggles(g, x, y, w, &toggles, dt) + 22.0;

        // Claude
        y = self.caption(g, x, y, "Claude");
        let claude = [(Id::Claude, "Claude må styre", '\u{E99A}', ORANGE, settings.claude)];
        y = self.toggles(g, x, y, w, &claude, dt) + 8.0;
        y = self.button(g, x, y, w, "Kopiér opsætning til Claude", Id::CopySetup, dt) + 22.0;

        // Avanceret
        let r = rect(x, y, w, 24.0);
        g.text("AVANCERET", rect(x + 14.0, y, w, 18.0), font(12.0, 600), GRAY2);
        let turn = if self.advanced { '\u{E70D}' } else { '\u{E76C}' };
        g.icon(turn, rect(x + w - 34.0, y, 22.0, 18.0), 10.0, GRAY2);
        self.hits.push((r, Id::Advanced));
        y += 26.0;
        if self.advanced {
            let more = [
                (Id::Sharp, "Skarpere billede (4K)", '\u{E7F4}', BLUE, settings.sharp),
                (Id::BtKeyboard, "Bluetooth-tastatur", '\u{E702}', INDIGO, settings.bt_keyboard),
            ];
            y = self.toggles(g, x, y, w, &more, dt) + 8.0;
            let text = "Slå Bluetooth-tastaturet fra, hvis iPhonens eget tastatur ikke vil komme frem. Det kræver ny parring.";
            y += g.paragraph(text, x + 14.0, y, w - 28.0, font(12.0, 400), Some(GRAY2)) + 12.0;
            let danish = settings.layout == Layout::Dansk;
            self.segment(g, rect(x, y, w, 40.0), ["Dansk tastatur", "Engelsk (US)"], [Id::Danish(true), Id::Danish(false)], danish, dt);
            y = self.button(g, x, y + 48.0, w, "Start forbindelserne igen", Id::Restart, dt) + 12.0;
        }
        g.unclip();
        self.content = y + self.scroll + 14.0;
        self.hits.extend(phone_hits);
    }

    fn caption(&mut self, g: &mut Gfx, x: f32, y: f32, text: &str) -> f32 {
        g.text(&text.to_uppercase(), rect(x + 14.0, y, 280.0, 18.0), font(12.0, 600), GRAY2);
        y + 26.0
    }

    #[allow(clippy::too_many_arguments)]
    fn row(&mut self, g: &mut Gfx, r: Rect, title: &str, detail: &str, glyph: char, color: Color, line: bool) {
        if line {
            g.fill(rect(r.x + 58.0, r.y, r.w - 74.0, 0.75), 0.0, SEP);
        }
        let tile = rect(r.x + 15.0, r.y + (r.h - 30.0) / 2.0, 30.0, 30.0);
        g.gradient(tile, 8.0, mix(color, WHITE, 0.12), color);
        g.icon(glyph, tile, 15.0, WHITE);
        let w = r.w - 58.0 - 50.0;
        let f: Font = font(15.0, 500);
        if detail.is_empty() {
            g.text(title, rect(r.x + 58.0, r.y, w, r.h), f, WHITE);
        } else {
            g.text(title, rect(r.x + 58.0, r.y + 10.0, w, 22.0), f, WHITE);
            g.text(detail, rect(r.x + 58.0, r.y + 31.0, w, 18.0), font(12.5, 400), GRAY);
        }
    }

    fn toggles(&mut self, g: &mut Gfx, x: f32, y: f32, w: f32, items: &[(Id, &str, char, Color, bool)], dt: f32) -> f32 {
        let h = 52.0;
        g.fill(rect(x, y, w, h * items.len() as f32), 26.0_f32.min(h / 2.0), CARD);
        for (i, (id, title, glyph, color, on)) in items.iter().enumerate() {
            let r = rect(x, y + i as f32 * h, w, h);
            self.row(g, r, title, "", *glyph, *color, i > 0);
            let t = self.anim(*id, *on as u8 as f32, dt);
            let s = rect(x + w - 62.0, r.y + (h - 28.0) / 2.0, 47.0, 28.0);
            g.fill(s, 14.0, mix(rgba(0x39393d, 1.0), GREEN, t));
            g.circle(s.x + 14.0 + 19.0 * t, s.y + 14.0, 12.0, WHITE);
            self.hits.push((r, *id));
        }
        y + h * items.len() as f32
    }

    fn segment(&mut self, g: &mut Gfx, r: Rect, labels: [&str; 2], ids: [Id; 2], first: bool, dt: f32) {
        g.fill(r, r.h / 2.0, CARD);
        let t = self.anim(ids[0], !first as u8 as f32, dt);
        let half = (r.w - 6.0) / 2.0;
        let knob = rect(r.x + 3.0 + half * t, r.y + 3.0, half, r.h - 6.0);
        g.fill(knob, knob.h / 2.0, rgba(0x5a5a5f, 1.0));
        for (i, label) in labels.iter().enumerate() {
            let cell = rect(r.x + 3.0 + half * i as f32, r.y + 3.0, half, r.h - 6.0);
            let on = first == (i == 0);
            g.text(label, cell, font(13.5, if on { 600 } else { 500 }).center(), if on { WHITE } else { GRAY });
            self.hits.push((cell, ids[i]));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, g: &mut Gfx, x: f32, y: f32, w: f32, text: &str, id: Id, dt: f32) -> f32 {
        let r = rect(x, y, w, 44.0);
        let t = if self.pressed == Some(id) { 1.0 } else if self.hot() == Some(id) { 0.5 } else { 0.0 };
        let t = self.anim(id, t, dt);
        g.fill(r, 22.0, mix(CARD, FILL, t));
        g.text(text, r, font(14.0, 600).center(), BLUE);
        self.hits.push((r, id));
        y + 44.0
    }
}

/// AltGr kommer som et falsk Ctrl og et Alt med samme tidsstempel.
fn altgr_follows() -> bool {
    let mut next = MSG::default();
    // SAFETY: kigger kun på den næste tast i køen uden at tage den.
    unsafe {
        PeekMessageW(&mut next, None, WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE).as_bool()
            && next.wParam.0 == VK_MENU.0 as usize
            && next.lParam.0 >> 24 & 1 != 0
            && next.time == GetMessageTime() as u32
    }
}

/// Tegnet, som tasten giver på pc'ens eget tastatur.
fn typed(vk: u32, scan: u8) -> Option<char> {
    let mut state = [0u8; 256];
    let mut out = [0u16; 4];
    // SAFETY: bufferne har de krævede størrelser. Flag 4 lader pc'ens døde taster være i fred.
    let n = unsafe {
        let _ = GetKeyboardState(&mut state);
        ToUnicodeEx(vk, scan as u32, &state, &mut out, 4, Some(GetKeyboardLayout(0)))
    };
    let c = char::from_u32(out[0] as u32)?;
    (n == 1 && !c.is_control()).then_some(c)
}

fn put_clipboard(hwnd: HWND, format: u32, bytes: &[u8]) {
    // SAFETY: hukommelsen overgives til udklipsholderen, når SetClipboardData lykkes.
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
            let to = GlobalLock(memory) as *mut u8;
            if !to.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
                let _ = GlobalUnlock(memory);
                let _ = SetClipboardData(format, Some(HANDLE(memory.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

fn copy_text(hwnd: HWND, text: &str) {
    let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    put_clipboard(hwnd, 13, &bytes); // CF_UNICODETEXT
}

fn copy_image(hwnd: HWND, shot: &crate::video::Shot) {
    // CF_DIB: hoved på 40 byte og rækkerne nedefra og op.
    let mut dib = Vec::with_capacity(40 + shot.bgra.len());
    for v in [40, shot.width, shot.height, 1 | 32 << 16, 0, shot.bgra.len() as u32, 0, 0, 0, 0] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    for row in shot.bgra.chunks_exact(shot.width as usize * 4).rev() {
        dib.extend_from_slice(row);
    }
    put_clipboard(hwnd, 8, &dib);
}

fn clipboard_text(hwnd: HWND) -> Option<String> {
    // SAFETY: hukommelsen læses kun, mens udklipsholderen er åben, og højst dens egen længde.
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let text = GetClipboardData(13).ok().and_then(|h| {
            let memory = HGLOBAL(h.0);
            let from = GlobalLock(memory) as *const u16;
            if from.is_null() {
                return None;
            }
            let all = std::slice::from_raw_parts(from, GlobalSize(memory) / 2);
            let end = all.iter().position(|c| *c == 0).unwrap_or(all.len());
            let text = String::from_utf16_lossy(&all[..end]);
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

/// Et andet AppTester-vindue er åbent: vis det i stedet.
pub fn show_existing() -> bool {
    // SAFETY: leder kun efter vores egen vinduesklasse.
    unsafe {
        match FindWindowW(CLASS, None) {
            Ok(hwnd) => PostMessageW(Some(hwnd), WM_SHOW_AGAIN, WPARAM(0), LPARAM(0)).is_ok(),
            Err(_) => false,
        }
    }
}

pub fn fatal(text: &str) {
    // SAFETY: almindelig beskedboks.
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("AppTester"), MB_ICONERROR);
    }
}
