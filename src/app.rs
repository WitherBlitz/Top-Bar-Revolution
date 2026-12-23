//! The running bar: one thread that sleeps until the next second begins or something is clicked.

use crate::bar::{self, Marks, Place, Spot, View};
use crate::cloud::Cloud;
use crate::conf::{self, color, Config, Kind, Pc, Widget};
use crate::edit::{self, Ask, Editor};
use crate::gfx::{Gfx, Quad, Target};
use crate::lan::Net;
use crate::panel::{Clock, Top};
use crate::stats::{cpu_name, Stats};
use crate::text::Sheet;
use crate::ui::{Focus, Ink, Input, Ui};
use crate::win::{self, Screen, Surface};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// What Windows told a window, kept until the loop gets to it: the window procedure itself touches
/// nothing, so it doesn't matter when Windows calls it.
struct Event {
    hwnd: isize,
    msg: u32,
    w: usize,
    l: isize,
}

static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());
static HAND: AtomicBool = AtomicBool::new(false);
static BAR: AtomicIsize = AtomicIsize::new(0);
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
const MOUSE_LEFT: u32 = 0x02A3;
const MOUSE_RESTS: u32 = 0x02A1;

unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR if l as u16 as u32 == HTCLIENT => {
            SetCursor(LoadCursorW(std::ptr::null_mut(), if HAND.load(Ordering::Relaxed) { IDC_HAND } else { IDC_ARROW }));
            return 1;
        }
        WM_MOUSEACTIVATE if hwnd as isize == BAR.load(Ordering::Relaxed) => return MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP | WM_MOUSEWHEEL | MOUSE_LEFT | MOUSE_RESTS | WM_CHAR | WM_KEYDOWN | WM_ACTIVATE | WM_DISPLAYCHANGE | WM_DPICHANGED
        | WM_SETTINGCHANGE | WM_CLOSE | WM_ENDSESSION | WM_CAPTURECHANGED | win::APPBAR_MESSAGE => {
            EVENTS.lock().unwrap().push(Event { hwnd: hwnd as isize, msg, w, l });
            if matches!(msg, WM_CLOSE | WM_DPICHANGED) {
                return 0;
            }
        }
        m if m == taskbar_created() => EVENTS.lock().unwrap().push(Event { hwnd: hwnd as isize, msg: WM_DISPLAYCHANGE, w, l }),
        _ => {}
    }
    DefWindowProcW(hwnd, msg, w, l)
}

/// Sent when Explorer starts again, which forgets the room kept for the bar.
fn taskbar_created() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: the string is terminated.
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(win::wide("TaskbarCreated").as_ptr()) })
}

/// What is open below the bar.
enum Pop {
    Clock,
    Top(Box<Top>),
    Edit(Box<Editor>),
    Menu,
}

struct Open {
    pop: Pop,
    /// What was clicked for it: clicking that again closes it.
    key: Option<Place>,
    /// The middle of what it belongs to.
    x: f32,
    surface: Surface,
    target: Option<Target>,
    input: Input,
    focus: Focus,
    /// Draw again right away; there was more to do.
    more: bool,
}

struct App {
    me: String,
    cpu: String,
    conf: Config,
    /// The settings changed since they were last written.
    unsaved: bool,
    /// When the settings file was last written.
    stamp: Option<std::time::SystemTime>,
    changed_while_editing: bool,
    gfx: Gfx,
    sheet: Sheet,
    stats: Stats,
    net: Net,
    clock: Clock,
    cloud: Cloud,
    files: HashMap<String, String>,
    now: SYSTEMTIME,
    title: String,

    screen: Screen,
    bar: Surface,
    target: Option<Target>,
    spots: Vec<Spot>,
    covered: bool,
    /// Room is kept at the top of the screen, unless this is a try-out lower down.
    lowered: Option<i32>,
    ticks: u64,

    open: Option<Open>,
    /// What was closed a moment ago by the same click that would open it again.
    closed: Option<(Option<Place>, Instant)>,
    pressed: Option<(f32, f32)>,
    marks: Marks,
    tip: Option<(Surface, Target)>,
    hovered: Option<Place>,
    chosen_files: (Sender<(Kind, String)>, Receiver<(Kind, String)>),
    quit: bool,
}

fn stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(conf::path()).ok()?.modified().ok()
}

fn ink(pc: &Pc) -> Ink {
    let l = &pc.setup.look;
    let solid = |c: &str, or: u32| color(c).unwrap_or(or) | 0xFF00_0000;
    let back = if l.tint.is_empty() { 0xFF16_161A } else { solid(&l.tint, 0xFF16_161A) };
    let dark = back & 0xFF < 0x80;
    Ink {
        text: solid(&l.text, 0xFFEC_ECEC),
        back: back & 0x00FF_FFFF | 0xFA00_0000,
        card: if dark { 0x12FF_FFFF } else { 0x0C00_0000 },
        edge: if dark { 0x30FF_FFFF } else { 0x3000_0000 },
    }
}

pub fn run(standing_by: Option<&str>) -> Result<(), String> {
    let _ = STARTED.set(Instant::now());
    let lowered = std::env::var("TOPBAR_AT").ok().and_then(|y| y.parse().ok());
    // SAFETY: plain calls at start-up; the mutex is kept until the process ends.
    unsafe {
        if lowered.is_none() {
            CreateMutexW(std::ptr::null(), 0, win::wide(r"Local\TopBarRevolution").as_ptr());
            if GetLastError() == ERROR_ALREADY_EXISTS {
                return Ok(());
            }
        }
        windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), windows_sys::Win32::System::Com::COINIT_APARTMENTTHREADED as u32);
    }
    let me = win::pc_name();
    let (conf, new) = Config::load(&me)?;
    let pc = &conf.pcs[&me];
    let now = win::local(win::precise());
    win::register("TopBarRevolution", Some(window));
    let hwnd = win::window("TopBarRevolution", "Top Bar Revolution", WS_EX_NOACTIVATE);
    if hwnd.is_null() {
        return Err("Windows wouldn't open a window for the bar.".into());
    }
    BAR.store(hwnd as isize, Ordering::Relaxed);
    let mut app = App {
        cpu: cpu_name(),
        unsaved: new,
        stamp: stamp(),
        changed_while_editing: false,
        gfx: Gfx::new()?,
        sheet: Sheet::new(&pc.setup.look.font),
        stats: Stats::default(),
        net: Net::new(&me),
        clock: Clock::new(&pc.alarm, &now),
        cloud: Cloud::new(standing_by),
        files: HashMap::new(),
        now,
        title: String::new(),
        screen: win::screen(),
        bar: Surface::new(hwnd),
        target: None,
        spots: Vec::new(),
        covered: false,
        lowered,
        ticks: 0,
        open: None,
        closed: None,
        pressed: None,
        marks: Marks::default(),
        tip: None,
        hovered: None,
        chosen_files: channel(),
        quit: false,
        me,
        conf,
    };
    app.net.configure(&app.pc().lan.clone());
    app.stats.sample(true);
    app.dock();
    app.dress();
    // SAFETY: the window is this thread's own.
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    app.tick();
    // What wasn't uploaded before goes up now.
    app.cloud.save();
    win::trim_memory();
    app.listen()
}

impl App {
    fn pc(&self) -> &Pc {
        &self.conf.pcs[&self.me]
    }

    /// Sleep, wake at the start of every second, and handle what was clicked in between.
    fn listen(&mut self) -> Result<(), String> {
        // SAFETY: the timer and message structures are this function's own.
        unsafe {
            let mut timer = CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
            if timer.is_null() {
                timer = CreateWaitableTimerW(std::ptr::null(), 0, std::ptr::null());
            }
            let arm = || {
                let next = (win::precise() / 10_000_000 + 1) * 10_000_000;
                SetWaitableTimer(timer, &next, 0, None, std::ptr::null(), 0);
            };
            arm();
            // A few milliseconds of work a second, that shouldn't wait for busier programs: the
            // clock would be seen to stumble.
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            while !self.quit {
                let wait = match &self.open {
                    Some(o) if o.more => 10,
                    Some(o) if matches!(o.pop, Pop::Clock) && self.clock.lively() => 100,
                    _ => INFINITE,
                };
                match MsgWaitForMultipleObjectsEx(1, &timer, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) {
                    WAIT_OBJECT_0 => {
                        self.tick();
                        arm();
                    }
                    WAIT_TIMEOUT => self.draw_open(),
                    _ => {}
                }
                let mut m: MSG = std::mem::zeroed();
                while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                let events = std::mem::take(&mut *EVENTS.lock().unwrap());
                for (i, e) in events.iter().enumerate() {
                    // Of a run of mouse moves only the last one matters.
                    if e.msg == WM_MOUSEMOVE && events.get(i + 1).is_some_and(|n| n.msg == WM_MOUSEMOVE && n.hwnd == e.hwnd) {
                        continue;
                    }
                    self.handle(e);
                }
                while let Ok((kind, path)) = self.chosen_files.1.try_recv() {
                    self.add(Widget { kind, text: path, ..Widget::default() });
                }
            }
        }
        self.save();
        self.net.bye();
        if self.lowered.is_none() {
            win::release(self.bar.hwnd);
        }
        Ok(())
    }

    // ---- every second ----

    fn tick(&mut self) {
        self.ticks += 1;
        // A timer that fired a hair early still shows the second that is about to begin.
        self.now = win::local(win::precise() + 50_000);
        let pc = &self.conf.pcs[&self.me];
        let editing = matches!(self.open, Some(Open { pop: Pop::Edit(_), .. }));
        let gpus = pc.lan.share || editing || matches!(self.open, Some(Open { pop: Pop::Top(_), .. })) || pc.setup.widgets().any(|w| w.kind == Kind::Gpu && (w.pc.is_empty() || w.pc == self.me));
        self.stats.sample(gpus);
        for w in pc.setup.widgets().filter(|w| w.kind == Kind::File) {
            let text = match std::fs::read_to_string(&w.text) {
                Ok(t) => t.trim().chars().take(512).map(|c| if c.is_control() { ' ' } else { c }).collect(),
                Err(_) => format!("({} can't be read)", bar::file_name(&w.text)),
            };
            self.files.insert(w.text.clone(), text);
        }
        if pc.setup.title {
            self.title = win::front_title();
        }
        let new = self.net.hear();
        if !new.is_empty() {
            self.welcome(new);
        }

        let covered = self.lowered.is_none() && win::covered(&self.screen);
        if covered != self.covered {
            self.covered = covered;
            // SAFETY: the window is this thread's own.
            unsafe {
                ShowWindow(self.bar.hwnd, if covered { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
        }
        if !covered {
            self.draw_bar();
        }

        let me = self.me.clone();
        let alarm = &mut self.conf.pcs.get_mut(&me).expect("this PC has a bar").alarm;
        let was = alarm.clone();
        let ring = self.clock.tick(alarm, &self.now);
        self.unsaved |= *alarm != was;
        if ring {
            // SAFETY: plays the sound Windows is set to.
            unsafe {
                MessageBeep(MB_ICONWARNING);
            }
            if self.open.is_none() && !covered {
                let at = self.spots.iter().find(|s| self.widget(s.at).is_some_and(|w| w.kind == Kind::Clock)).copied();
                self.open(Pop::Clock, at.map(|s| s.at), at.map_or(self.width() / 2.0, |s| (s.p0 + s.p1) / 2.0));
            }
        }
        if let Some(o) = &mut self.open {
            let v = view(&self.me, &self.cpu, &self.stats, &self.net, &self.files, &self.now, &self.title);
            match &mut o.pop {
                Pop::Top(t) => t.sample(&v),
                Pop::Edit(e) => e.cloud = self.cloud.words(),
                _ => {}
            }
            self.draw_open();
        }
        if self.unsaved {
            self.save();
        }
        self.reread();
        self.net.tell(&self.stats);
        if self.ticks % 3 == 0 {
            self.dock();
        }
        // Once everything has been used for the first time, let go of what only starting needed.
        if self.ticks == 5 {
            win::trim_memory();
        }
    }

    fn save(&mut self) {
        match self.conf.save() {
            Ok(()) => (self.unsaved, self.stamp) = (false, stamp()),
            Err(e) => eprintln!("the settings weren't saved: {e}"),
        }
    }

    /// Take over the settings file when it was changed by hand.
    fn reread(&mut self) {
        let now = stamp();
        if now == self.stamp || self.unsaved {
            return;
        }
        self.stamp = now;
        if let Ok((conf, _)) = Config::load(&self.me) {
            let before = std::mem::replace(&mut self.conf, conf);
            if self.conf != before {
                self.clock = Clock::new(&self.pc().alarm, &self.now);
                self.changed(&before);
            }
        }
    }

    /// A PC heard for the first time gets its GPUs on the bar.
    fn welcome(&mut self, new: Vec<String>) {
        let me = self.me.clone();
        let pc = self.conf.pcs.get_mut(&me).expect("this PC has a bar");
        for id in new {
            let there = pc.setup.widgets().any(|w| w.pc == id);
            let gpus = self.net.known.get(&id).map(|k| k.gpus.clone()).unwrap_or_default();
            for (nth, gpu) in gpus.into_iter().enumerate().filter(|_| !there) {
                edit::add(&mut pc.setup, Widget { kind: Kind::Gpu, pc: id.clone(), gpu, nth, ..Widget::default() });
            }
            pc.lan.known.push(id);
        }
        let lan = pc.lan.clone();
        self.net.configure(&lan);
        self.unsaved = true;
    }

    // ---- the bar's window ----

    fn width(&self) -> f32 {
        (self.screen.right - self.screen.left) as f32 / self.screen.scale
    }

    /// Keep the bar at the very top of the main screen, wherever that is now.
    fn dock(&mut self) {
        let s = win::screen();
        let tall = (self.pc().setup.look.height * s.scale).round() as i32;
        let same = Screen { work_top: 0, ..s } == Screen { work_top: 0, ..self.screen };
        self.screen = s;
        if self.lowered.is_none() && !self.covered && s.work_top < s.top + tall {
            win::release(self.bar.hwnd);
            win::reserve(self.bar.hwnd, &s, tall);
        }
        if !same {
            self.draw_bar();
        }
    }

    /// What the theme asks of Windows and the font.
    fn dress(&mut self) {
        let l = &self.conf.pcs[&self.me].setup.look;
        self.sheet.set_family(&l.font);
        let tint = color(&l.tint).unwrap_or(0) & 0xFF_FFFF;
        match l.backdrop.as_str() {
            "blur" => win::backdrop(self.bar.hwnd, 3, 0),
            "acrylic" => win::backdrop(self.bar.hwnd, 4, tint | ((l.opacity * 2.55).round() as u32).max(1) << 24),
            _ => win::backdrop(self.bar.hwnd, 0, 0),
        }
    }

    fn draw_bar(&mut self) {
        let pc = &self.conf.pcs[&self.me];
        let s = self.screen.scale;
        let wide = self.width();
        let size = ((self.screen.right - self.screen.left) as u32, (pc.setup.look.height * s).round() as u32);
        let editing = matches!(self.open, Some(Open { pop: Pop::Edit(_), .. }));
        let v = view(&self.me, &self.cpu, &self.stats, &self.net, &self.files, &self.now, &self.title);
        let mut focus = Focus::default();
        let mut quads = Vec::new();
        // Twice when the sheet of letters filled up half-way and began again.
        for _ in 0..2 {
            self.sheet.restarted = false;
            let mut ui = Ui { q: Vec::with_capacity(400), sheet: &mut self.sheet, s, ink: ink(pc), input: Input::default(), focus: &mut focus, hand: false, again: false };
            self.spots = bar::bar(&mut ui, &v, &pc.setup, wide, editing.then_some(&self.marks));
            quads = ui.q;
            if !self.sheet.restarted {
                break;
            }
        }
        let at = (self.screen.left, self.screen.top + self.lowered.unwrap_or(0));
        paint(&mut self.gfx, &mut self.sheet, &mut self.bar, &mut self.target, at, size, &quads);
    }

    fn widget(&self, at: Place) -> Option<&Widget> {
        self.pc().setup.side(at.side).get(at.pill)?.get(at.item)
    }

    fn spot(&self, x: f32) -> Option<Spot> {
        // A pill's rounded ends belong to its first and last widget.
        self.spots.iter().find(|s| x >= s.x0 - 6.0 && x < s.x1 + 6.0).or_else(|| self.spots.iter().find(|s| x >= s.p0 && x < s.p1)).copied()
    }

    // ---- what is open below it ----

    fn open(&mut self, pop: Pop, key: Option<Place>, x: f32) {
        self.close();
        self.hide_tip();
        let menu = matches!(pop, Pop::Menu | Pop::Clock | Pop::Top(_));
        let hwnd = win::window("TopBarRevolution", if menu { "Top Bar panel" } else { "Edit the top bar" }, 0);
        if matches!(pop, Pop::Clock) {
            self.clock.opened(&self.now);
        }
        self.open = Some(Open { pop, key, x, surface: Surface::new(hwnd), target: None, input: Input { x: -1.0, y: -1.0, ..Input::default() }, focus: Focus::default(), more: false });
        self.draw_open();
        // SAFETY: the window was just made.
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }
    }

    fn close(&mut self) {
        let Some(o) = self.open.take() else { return };
        self.closed = Some((o.key, Instant::now()));
        if let Some(t) = o.target {
            self.gfx.free(t);
        }
        if matches!(o.pop, Pop::Edit(_)) {
            self.marks = Marks::default();
            if self.unsaved {
                self.save();
            }
            if std::mem::take(&mut self.changed_while_editing) {
                self.cloud.save();
            }
            self.draw_bar();
        }
        HAND.store(false, Ordering::Relaxed);
        drop(o.surface);
        win::trim_memory();
    }

    fn edit(&mut self) {
        if let Some(Open { pop: Pop::Edit(_), .. }) = self.open {
            return;
        }
        // Every GPU is offered, also when none is on the bar yet.
        self.stats.sample(true);
        let mut e = Editor::new();
        e.cloud = self.cloud.words();
        self.open(Pop::Edit(Box::new(e)), None, self.width() / 2.0);
        self.draw_bar();
    }

    fn draw_open(&mut self) {
        let me = self.me.clone();
        let Some(o) = &mut self.open else { return };
        let before = self.conf.clone();
        let s = self.screen.scale;
        let mut ask = None;
        let mut size = (0.0, 0.0);
        let mut quads = Vec::new();
        let mut hand = false;
        o.more = false;
        // Until a drawing changes nothing any more.
        for _ in 0..4 {
            self.sheet.restarted = false;
            let pc = self.conf.pcs.get_mut(&me).expect("this PC has a bar");
            let v = view(&self.me, &self.cpu, &self.stats, &self.net, &self.files, &self.now, &self.title);
            let mut ui = Ui { q: Vec::with_capacity(800), sheet: &mut self.sheet, s, ink: ink(pc), input: o.input.clone(), focus: &mut o.focus, hand: false, again: false };
            match &mut o.pop {
                Pop::Clock => {
                    self.clock.draw(&mut ui, &v, &mut pc.alarm, pc.week_starts_monday);
                    size = Clock::SIZE;
                }
                Pop::Top(t) => size = t.draw(&mut ui, &v),
                Pop::Edit(e) => {
                    e.chosen = self.marks.chosen;
                    size = e.draw(&mut ui, &v, &mut self.conf);
                    self.marks.chosen = e.chosen;
                    ask = ask.or(e.ask.take());
                }
                Pop::Menu => size = menu(&mut ui, &v, &mut ask),
            }
            hand = ui.hand;
            let again = ui.again;
            quads = ui.q;
            (o.input.click, o.input.wheel, o.input.from) = (false, 0.0, o.input.from.filter(|_| !o.input.click));
            o.input.typed.clear();
            o.input.keys.clear();
            o.more = again;
            if !again && !self.sheet.restarted {
                break;
            }
        }
        HAND.store(hand, Ordering::Relaxed);
        let px = ((size.0 * s).round() as u32, (size.1 * s).round() as u32);
        let room = (self.screen.right - self.screen.left) as f32;
        let edge = 8.0 * s;
        let left = (o.x * s - px.0 as f32 / 2.0).min(room - px.0 as f32 - edge).max(edge);
        let top = (self.conf.pcs[&me].setup.look.height + 6.0) * s;
        let at = (self.screen.left + left.round() as i32, self.screen.top + self.lowered.unwrap_or(0) + top.round() as i32);
        paint(&mut self.gfx, &mut self.sheet, &mut o.surface, &mut o.target, at, px, &quads);

        if self.conf != before {
            self.changed(&before);
        }
        match ask {
            None => {}
            Some(Ask::Done) => self.close(),
            Some(Ask::ChooseApp) => self.choose(Kind::App, "Choose an app", "Apps\0*.exe;*.lnk;*.bat;*.cmd\0All files\0*.*\0"),
            Some(Ask::ChooseFile) => self.choose(Kind::File, "Choose a text file to show", "Text\0*.txt;*.log;*.csv\0All files\0*.*\0"),
            Some(Ask::Wake(id)) => {
                self.net.wake(&id);
                if matches!(self.open, Some(Open { pop: Pop::Menu, .. })) {
                    self.close();
                }
                self.draw_bar();
            }
            Some(Ask::Forget(id)) => self.net.forget(&id),
            Some(Ask::SaveNow) => {
                self.cloud.restart_through_vapour();
                self.quit = true;
            }
            Some(Ask::Edit) => self.edit(),
            Some(Ask::ShowFile) => {
                self.close();
                win::show_in_folder(&conf::path());
            }
            Some(Ask::Quit) => self.quit = true,
        }
    }

    /// The settings were just changed in a panel.
    fn changed(&mut self, before: &Config) {
        self.unsaved = true;
        self.changed_while_editing = true;
        let (old, new) = (&before.pcs[&self.me], &self.conf.pcs[&self.me]);
        let (lan, look) = (old.lan != new.lan, old.setup.look != new.setup.look);
        let taller = old.setup.look.height != new.setup.look.height;
        if lan {
            let l = new.lan.clone();
            self.net.configure(&l);
        }
        if look {
            self.dress();
        }
        if taller && self.lowered.is_none() {
            let tall = (self.pc().setup.look.height * self.screen.scale).round() as i32;
            win::release(self.bar.hwnd);
            win::reserve(self.bar.hwnd, &self.screen, tall);
        }
        self.draw_bar();
        if look {
            if let Some(o) = &mut self.open {
                o.more = true; // in the new colours
            }
        }
    }

    /// The file dialog has its own thread, so the clock goes on behind it.
    fn choose(&self, kind: Kind, title: &'static str, kinds: &'static str) {
        let (to, bar) = (self.chosen_files.0.clone(), self.bar.hwnd as isize);
        let owner = self.open.as_ref().map_or(0, |o| o.surface.hwnd as isize);
        std::thread::spawn(move || {
            if let Some(path) = win::choose_file(owner as HWND, title, kinds) {
                let _ = to.send((kind, path));
                // SAFETY: only wakes the loop up.
                unsafe {
                    PostMessageW(bar as HWND, WM_NULL, 0, 0);
                }
            }
        });
    }

    /// Put a widget on the bar and choose it.
    fn add(&mut self, w: Widget) {
        let me = self.me.clone();
        let setup = &mut self.conf.pcs.get_mut(&me).expect("this PC has a bar").setup;
        if let Some(Open { pop: Pop::Edit(e), .. }) = &mut self.open {
            e.keep(setup);
        }
        self.marks.chosen = Some(edit::add(setup, w));
        self.edited();
    }

    fn edited(&mut self) {
        (self.unsaved, self.changed_while_editing) = (true, true);
        self.draw_bar();
        self.draw_open();
    }

    // ---- mouse and keys ----

    fn handle(&mut self, e: &Event) {
        let (x, y) = ((e.l as u32 & 0xFFFF) as i16 as f32 / self.screen.scale, (e.l as u32 >> 16) as i16 as f32 / self.screen.scale);
        let on_bar = e.hwnd == self.bar.hwnd as isize;
        match e.msg {
            WM_CLOSE | WM_ENDSESSION if on_bar => self.quit = e.msg == WM_CLOSE || e.w != 0,
            WM_DISPLAYCHANGE | WM_DPICHANGED if on_bar => {
                self.stats.forget_gpus();
                self.stats.sample(true);
                self.dock();
            }
            WM_SETTINGCHANGE | win::APPBAR_MESSAGE if on_bar => self.dock(),
            _ if on_bar => self.on_bar(e.msg, x, y),
            _ if self.open.as_ref().is_some_and(|o| o.surface.hwnd as isize == e.hwnd) => self.on_open(e, x, y),
            _ => {}
        }
    }

    fn on_open(&mut self, e: &Event, x: f32, y: f32) {
        let editing = matches!(self.open, Some(Open { pop: Pop::Edit(_), .. }));
        let owner = self.bar.hwnd;
        let Some(o) = &mut self.open else { return };
        match e.msg {
            WM_CLOSE => return self.close(),
            // Clicked somewhere else. The editor stays until it's told to go.
            WM_ACTIVATE => {
                if e.w as u16 as u32 == WA_INACTIVE && !editing {
                    self.close();
                }
                return;
            }
            WM_MOUSEMOVE => {
                (o.input.x, o.input.y) = (x, y);
                track(o.surface.hwnd, TME_LEAVE);
            }
            MOUSE_LEFT => (o.input.x, o.input.y) = (-1.0, -1.0),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => (o.input.x, o.input.y, o.input.from) = (x, y, Some((x, y))),
            WM_LBUTTONUP => (o.input.x, o.input.y, o.input.click) = (x, y, true),
            WM_MOUSEWHEEL => o.input.wheel += (e.w as u32 >> 16) as i16 as f32 / 120.0 * 1.0,
            WM_CHAR => match char::from_u32(e.w as u32) {
                Some('\u{16}') => o.input.typed.push_str(&win::clipboard(owner)),
                Some('\u{1a}') if editing && o.focus.id.is_empty() => {
                    let me = self.me.clone();
                    let setup = &mut self.conf.pcs.get_mut(&me).expect("this PC has a bar").setup;
                    if let Pop::Edit(ed) = &mut o.pop {
                        ed.undo(setup);
                        self.marks.chosen = None;
                    }
                    return self.edited();
                }
                Some(c) if !c.is_control() => o.input.typed.push(c),
                _ => return,
            },
            WM_KEYDOWN => match e.w as u16 {
                VK_ESCAPE if o.focus.id.is_empty() => return self.close(),
                VK_ESCAPE => o.focus.id = "",
                VK_DELETE if editing && o.focus.id.is_empty() => return self.remove_chosen(),
                k => o.input.keys.push(k),
            },
            _ => return,
        }
        self.draw_open();
    }

    fn remove_chosen(&mut self) {
        let Some(at) = self.marks.chosen.take() else { return };
        self.change(|s| bar::remove(s, at));
    }

    /// Change the bar by hand, so it can be undone.
    fn change<R>(&mut self, f: impl FnOnce(&mut conf::Setup) -> R) -> R {
        let me = self.me.clone();
        let setup = &mut self.conf.pcs.get_mut(&me).expect("this PC has a bar").setup;
        let before = setup.clone();
        let r = f(setup);
        if let (Some(Open { pop: Pop::Edit(e), .. }), true) = (&mut self.open, before != *setup) {
            e.keep(&before);
        }
        self.edited();
        r
    }

    fn on_bar(&mut self, msg: u32, x: f32, y: f32) {
        let editing = matches!(self.open, Some(Open { pop: Pop::Edit(_), .. }));
        let hwnd = self.bar.hwnd;
        match msg {
            WM_MOUSEMOVE if editing => {
                track(hwnd, TME_LEAVE);
                let before = self.marks;
                self.marks.over = self.spot(x).map(|s| s.at);
                HAND.store(self.marks.over.is_some(), Ordering::Relaxed);
                if let Some((fx, fy)) = self.pressed {
                    if self.marks.moving.is_none() && ((x - fx).abs() > 4.0 || (y - fy).abs() > 4.0) {
                        self.marks.moving = self.spot(fx).map(|s| s.at);
                    }
                    let split = self.pc().setup.look.split;
                    self.marks.drop_at = self.marks.moving.filter(|_| y < self.off()).map(|_| bar::drop_place(&self.spots, x, self.width(), split).2);
                }
                if self.marks != before {
                    self.draw_bar();
                }
            }
            WM_MOUSEMOVE => {
                let over = self.spot(x);
                let acts = over.and_then(|s| self.widget(s.at)).is_some_and(|w| !matches!(w.kind, Kind::Text | Kind::File));
                HAND.store(acts, Ordering::Relaxed);
                if over.map(|s| s.at) != self.hovered {
                    self.hovered = over.map(|s| s.at);
                    self.hide_tip();
                }
                track(hwnd, TME_LEAVE | TME_HOVER);
            }
            MOUSE_RESTS => self.show_tip(x),
            MOUSE_LEFT => {
                self.hovered = None;
                self.hide_tip();
                if self.marks.over.take().is_some() && editing {
                    self.draw_bar();
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.hide_tip();
                self.pressed = Some((x, y));
                // SAFETY: released when the button comes up.
                unsafe {
                    SetCapture(hwnd);
                }
            }
            WM_LBUTTONUP => {
                let Some((fx, _)) = self.pressed.take() else { return };
                // SAFETY: undoes the call above.
                unsafe {
                    ReleaseCapture();
                }
                if editing {
                    self.drop_or_choose(x, y);
                } else if let Some(s) = self.spot(x).filter(|s| self.spot(fx).map(|f| f.at) == Some(s.at)) {
                    self.click(s);
                } else {
                    self.close();
                }
            }
            WM_CAPTURECHANGED => {
                self.pressed = None;
                if self.marks.moving.take().is_some() {
                    self.marks.drop_at = None;
                    self.draw_bar();
                }
            }
            WM_RBUTTONUP if !editing => self.open(Pop::Menu, None, x + 90.0),
            _ => {}
        }
    }

    /// Dragged this far down, a widget is off the bar.
    fn off(&self) -> f32 {
        self.pc().setup.look.height + 24.0
    }

    fn drop_or_choose(&mut self, x: f32, y: f32) {
        let moving = self.marks.moving.take();
        self.marks.drop_at = None;
        match moving {
            None => {
                self.marks.chosen = self.spot(x).map(|s| s.at);
                if let Some(Open { pop: Pop::Edit(e), focus, .. }) = &mut self.open {
                    e.tab = 0;
                    focus.id = "";
                }
                self.draw_bar();
                self.draw_open();
            }
            Some(from) if y >= self.off() => {
                self.marks.chosen = None;
                self.change(|s| bar::remove(s, from));
            }
            Some(from) => {
                let (to, own, _) = bar::drop_place(&self.spots, x, self.width(), self.pc().setup.look.split);
                self.marks.chosen = Some(from);
                self.marks.chosen = self.change(|s| bar::shift(s, from, to, own)).or(Some(from));
                self.draw_bar();
                self.draw_open();
            }
        }
    }

    fn click(&mut self, s: Spot) {
        let Some(w) = self.widget(s.at).cloned() else { return };
        // The click that took the keyboard from an open panel closed it; that was all it was for.
        let just_closed = self.closed.take().is_some_and(|(k, t)| k == Some(s.at) && t.elapsed() < Duration::from_millis(250));
        let same = self.open.as_ref().is_some_and(|o| o.key == Some(s.at));
        self.close();
        self.closed = None;
        if same || just_closed {
            return;
        }
        let pop = match w.kind {
            Kind::App => return win::start(&w.text),
            Kind::Text | Kind::File => return,
            Kind::Clock => Pop::Clock,
            _ if !w.pc.is_empty() && w.pc != self.me && self.net.peer(&w.pc).is_none() => {
                self.net.wake(&w.pc);
                return self.draw_bar();
            }
            _ => {
                self.stats.sample(true);
                Pop::Top(Box::new(Top::new(&w, &view(&self.me, &self.cpu, &self.stats, &self.net, &self.files, &self.now, &self.title))))
            }
        };
        self.open(pop, Some(s.at), (s.p0 + s.p1) / 2.0);
    }

    // ---- the name of what the mouse rests on ----

    fn show_tip(&mut self, x: f32) {
        let Some(s) = self.spot(x).filter(|_| self.open.is_none()) else { return };
        let Some(w) = self.widget(s.at) else { return };
        let v = view(&self.me, &self.cpu, &self.stats, &self.net, &self.files, &self.now, &self.title);
        let away = !w.pc.is_empty() && w.pc != self.me && self.net.peer(&w.pc).is_none();
        let text = match w.kind {
            Kind::App => bar::name(&v, w),
            Kind::Clock => win::date(&self.now, "dddd, d MMMM yyyy"),
            _ if away && self.net.can_wake(&w.pc) => format!("Wake {}", self.net.name_of(&w.pc)),
            _ => return,
        };
        let sc = self.screen.scale;
        let mut focus = Focus::default();
        let mut ui = Ui { q: Vec::new(), sheet: &mut self.sheet, s: sc, ink: ink(&self.conf.pcs[&self.me]), input: Input::default(), focus: &mut focus, hand: false, again: false };
        let wide = ui.width(&text, 11.0) + 20.0;
        ui.panel(wide, 24.0, 7.0);
        let c = ui.dim(1.0);
        ui.text(&text, 10.0, 12.0, 11.0, c);
        let quads = ui.q;
        let hwnd = win::window("TopBarRevolution", "", WS_EX_NOACTIVATE | WS_EX_TRANSPARENT);
        let (mut surface, mut target) = (Surface::new(hwnd), None);
        let left = ((s.x0 + s.x1 - wide) / 2.0).min(self.width() - wide - 6.0).max(6.0);
        let at = (self.screen.left + (left * sc).round() as i32, self.screen.top + self.lowered.unwrap_or(0) + ((self.pc().setup.look.height + 4.0) * sc).round() as i32);
        paint(&mut self.gfx, &mut self.sheet, &mut surface, &mut target, at, ((wide * sc).round() as u32, (24.0 * sc).round() as u32), &quads);
        // SAFETY: the window was just made.
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        self.tip = target.map(|t| (surface, t));
    }

    fn hide_tip(&mut self) {
        if let Some((_, t)) = self.tip.take() {
            self.gfx.free(t);
        }
    }
}

fn view<'a>(me: &'a str, cpu: &'a str, stats: &'a Stats, net: &'a Net, files: &'a HashMap<String, String>, now: &'a SYSTEMTIME, title: &'a str) -> View<'a> {
    View { me, cpu, stats, net, files, now, title }
}

/// Have the GPU draw `quads` and hand the picture to the window.
fn paint(gfx: &mut Gfx, sheet: &mut Sheet, to: &mut Surface, target: &mut Option<Target>, at: (i32, i32), size: (u32, u32), quads: &[Quad]) {
    if target.as_ref().is_none_or(|t| (t.w, t.h) != size) {
        if let Some(t) = target.take() {
            gfx.free(t);
        }
        *target = gfx.target(size.0, size.1).map_err(|e| eprintln!("{e}")).ok();
    }
    let Some(t) = target else { return };
    match gfx.draw(t, quads, sheet.take_changes()) {
        Ok(px) => to.show(at, (size.0 as i32, size.1 as i32), px),
        Err(e) => {
            // The driver was updated or gave up: a fresh start gets a fresh GPU.
            let long = STARTED.get().is_some_and(|t| t.elapsed() > Duration::from_secs(60));
            match std::env::current_exe() {
                Ok(exe) if long => {
                    let _ = std::process::Command::new(exe).args(["--bar", "0", "--after", &std::process::id().to_string()]).spawn();
                }
                _ => win::say(&format!("The bar can't be drawn any more: {e}")),
            }
            std::process::exit(1);
        }
    }
}

fn track(hwnd: HWND, flags: u32) {
    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: flags, hwndTrack: hwnd, dwHoverTime: 500 };
    // SAFETY: the structure says how long it is.
    unsafe {
        TrackMouseEvent(&mut t);
    }
}

/// The right-click menu.
fn menu(ui: &mut Ui, v: &View, ask: &mut Option<Ask>) -> (f32, f32) {
    let sleeping: Vec<&String> = v.net.known.keys().filter(|id| v.net.peer(id).is_none() && v.net.can_wake(id)).collect();
    let mut rows: Vec<(String, u8)> = vec![("Edit the bar…".into(), 0)];
    rows.extend(sleeping.iter().map(|id| (if v.net.waking(id) { format!("Waking {}…", v.net.name_of(id)) } else { format!("Wake {}", v.net.name_of(id)) }, 1)));
    rows.extend([("Show the settings file".into(), 2), ("Close the bar".into(), 3)]);
    let (w, h) = (212.0, rows.len() as f32 * 30.0 + 12.0);
    ui.panel(w, h, 12.0);
    for (i, (label, what)) in rows.iter().enumerate() {
        let r = [6.0, 6.0 + i as f32 * 30.0, w - 12.0, 30.0];
        if ui.over(r) {
            let c = ui.dim(0.12);
            ui.fill(r, c, 8.0);
        }
        let c = ui.dim(0.95);
        ui.text_in(label, 18.0, r[1] + 15.0, 12.0, c, w - 34.0);
        if ui.clicked(r) {
            *ask = Some(match what {
                0 => Ask::Edit,
                1 => Ask::Wake(sleeping[i - 1].clone()),
                2 => Ask::ShowFile,
                _ => Ask::Quit,
            });
        }
    }
    (w, h)
}

/// Draw one picture without opening anything, for the README and for checking changes: "bar", or a
/// panel: "clock", "cpu", "ram", "gpu", "menu", "edit", "look", "presets", "pcs".
pub fn shot(scene: &str, file: &str) -> Result<(), String> {
    let me = win::pc_name();
    let (mut conf, _) = Config::load(&me)?;
    let mut gfx = Gfx::new()?;
    let mut sheet = Sheet::new(&conf.pcs[&me].setup.look.font);
    let (mut stats, mut net) = (Stats::default(), Net::new(&me));
    net.configure(&conf::Lan { share: false, ..conf.pcs[&me].lan.clone() });
    stats.sample(true);
    std::thread::sleep(Duration::from_millis(2500));
    stats.sample(true);
    net.hear();
    let (cpu, files, now) = (cpu_name(), HashMap::new(), win::local(win::precise()));
    let v = view(&me, &cpu, &stats, &net, &files, &now, "A window in front");
    let s: f32 = std::env::var("TOPBAR_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let mut clock = Clock::new(&conf.pcs[&me].alarm, &now);
    clock.opened(&now);
    let kind = match scene {
        "ram" => Kind::Ram,
        "gpu" => Kind::Gpu,
        _ => Kind::Cpu,
    };
    let mut top = Top::new(&Widget { kind, ..Widget::default() }, &v);
    std::thread::sleep(Duration::from_millis(600));
    top.sample(&v);
    std::thread::sleep(Duration::from_millis(600));
    top.sample(&v);
    let mut editor = Editor::new();
    editor.tab = ["edit", "look", "presets", "pcs"].iter().position(|t| *t == scene).unwrap_or(0);
    editor.chosen = std::env::var("TOPBAR_CHOSEN").ok().map(|c| {
        let n: Vec<usize> = c.split(',').filter_map(|n| n.parse().ok()).collect();
        Place { side: n[0], pill: n[1], item: n[2] }
    });
    editor.cloud = ("Saved to Vapour Cloud.".into(), false);
    let mut focus = Focus::default();
    let mut out = (0.0, 0.0);
    let mut quads = Vec::new();
    for _ in 0..12 {
        let pc = conf.pcs.get_mut(&me).expect("this PC has a bar");
        let mut ui = Ui { q: Vec::new(), sheet: &mut sheet, s, ink: ink(pc), input: Input { x: -1.0, y: -1.0, ..Input::default() }, focus: &mut focus, hand: false, again: false };
        out = match scene {
            "bar" => {
                let wide: f32 = std::env::var("TOPBAR_WIDE").ok().and_then(|s| s.parse().ok()).unwrap_or(2560.0 / s);
                let marks = editor.chosen.map(|c| Marks { chosen: Some(c), ..Marks::default() });
                bar::bar(&mut ui, &v, &pc.setup, wide, marks.as_ref());
                (wide, pc.setup.look.height)
            }
            "clock" => {
                clock.draw(&mut ui, &v, &mut pc.alarm, pc.week_starts_monday);
                Clock::SIZE
            }
            "cpu" | "ram" | "gpu" => top.draw(&mut ui, &v),
            "menu" => menu(&mut ui, &v, &mut None),
            _ => editor.draw(&mut ui, &v, &mut conf),
        };
        let again = ui.again;
        quads = ui.q;
        if !again {
            break;
        }
    }
    let target = gfx.target((out.0 * s) as u32, (out.1 * s) as u32)?;
    let px = gfx.draw(&target, &quads, sheet.take_changes())?;
    let mut bmp = b"BM".to_vec();
    for v in [54 + px.len() as u32, 0, 54, 40, target.w, (-(target.h as i32)) as u32, 1 | 32 << 16, 0, px.len() as u32, 0, 0, 0, 0] {
        bmp.extend_from_slice(&v.to_le_bytes());
    }
    bmp.extend_from_slice(px);
    std::fs::write(file, bmp).map_err(|e| e.to_string())?;
    println!("{} quads, {} x {}, on {}", quads.len(), target.w, target.h, gfx.gpu);
    Ok(())
}
