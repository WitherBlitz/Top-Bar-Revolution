//! What drops down from the bar: the calendar with its stopwatch, timer and alarm, and the list of
//! what is using a part of a PC the most.

use crate::bar::{name, peer_gpu, View};
use crate::conf::{Alarm, Kind, Widget};
use crate::stats::{GpuProcs, Procs, Row};
use crate::ui::{Rect, Ui};
use crate::win;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::SYSTEMTIME;

const ALERT: u32 = 0xFFE5_7373;

// ---- days ----

/// Days since 1 January 1970.
fn day_number(y: i32, m: i32, d: i32) -> i32 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn day_of(n: i32) -> (i32, i32, i32) {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i32, m, doy - (153 * mp + 2) / 5 + 1)
}

/// 0 is Sunday.
fn weekday(n: i32) -> i32 {
    (n + 4).rem_euclid(7)
}

fn system(y: i32, m: i32, d: i32) -> SYSTEMTIME {
    // SAFETY: all zeroes is a valid time of day.
    SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDay: d as u16, ..unsafe { std::mem::zeroed() } }
}

/// Minutes since 1970 on this PC's own clock.
fn minutes(t: &SYSTEMTIME) -> i64 {
    day_number(t.wYear as i32, t.wMonth as i32, t.wDay as i32) as i64 * 1440 + t.wHour as i64 * 60 + t.wMinute as i64
}

/// When an alarm next rings after the minute `now`.
fn next_ring(a: &Alarm, now: i64) -> i64 {
    let today = now.div_euclid(1440);
    let repeats = a.days.contains(&true);
    (0..=7)
        .map(|d| today + d)
        .filter(|d| !repeats || a.days[weekday(*d as i32) as usize])
        .map(|d| d * 1440 + a.at as i64)
        .find(|t| *t > now)
        .unwrap_or(i64::MAX)
}

/// "7:30", "7:30 pm", "19:30", "730", "7p" - whatever gets typed.
fn read_time(text: &str) -> Option<u32> {
    let t = text.to_lowercase().replace([' ', '.'], "");
    let (t, half) = match t.find(['a', 'p']) {
        Some(i) => (t[..i].to_string(), Some(t[i..].starts_with('p'))),
        None => (t, None),
    };
    let (h, m) = match t.split_once(':') {
        Some((h, m)) => (h.parse().ok()?, m.parse().ok()?),
        None if t.len() > 2 => (t.get(..t.len() - 2)?.parse().ok()?, t.get(t.len() - 2..)?.parse().ok()?),
        None => (t.parse::<u32>().ok()?, 0),
    };
    let h = match half {
        Some(pm) if (1..=12).contains(&h) => h % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
        None => h,
    };
    (h < 24 && m < 60).then_some(h * 60 + m)
}

fn write_time(at: u32) -> String {
    let mut t = system(2000, 1, 1);
    (t.wHour, t.wMinute) = ((at / 60) as u16, (at % 60) as u16);
    win::clock(&t, false, false)
}

// ---- the clock's panel ----

pub struct Clock {
    /// Months since year 0.
    month: i32,
    watch: Duration,
    watch_from: Option<Instant>,
    timer: Duration,
    timer_ends: Option<Instant>,
    timer_flash: Option<Instant>,
    alarm_text: String,
    alarm_next: i64,
    alarm_flash: Option<Instant>,
}

/// How long a finished timer or an alarm blinks.
const FLASH: Duration = Duration::from_secs(4);

impl Clock {
    pub fn new(alarm: &Alarm, now: &SYSTEMTIME) -> Clock {
        Clock {
            month: 0,
            watch: Duration::ZERO,
            watch_from: None,
            timer: Duration::from_secs(300),
            timer_ends: None,
            timer_flash: None,
            alarm_text: write_time(alarm.at),
            alarm_next: next_ring(alarm, minutes(now)),
            alarm_flash: None,
        }
    }

    pub fn opened(&mut self, now: &SYSTEMTIME) {
        self.month = now.wYear as i32 * 12 + now.wMonth as i32 - 1;
    }

    /// Once a second, open or not. Returns true when something rings.
    pub fn tick(&mut self, alarm: &mut Alarm, now: &SYSTEMTIME) -> bool {
        let mut ring = false;
        if self.timer_ends.is_some_and(|t| t <= Instant::now()) {
            self.timer_ends = None;
            self.timer = Duration::ZERO;
            self.timer_flash = Some(Instant::now());
            ring = true;
        }
        let m = minutes(now);
        if alarm.on && m >= self.alarm_next {
            self.alarm_flash = Some(Instant::now());
            self.alarm_next = next_ring(alarm, m);
            alarm.on = alarm.days.contains(&true);
            ring = true;
        }
        ring
    }

    /// Something in the open panel moves faster than once a second.
    pub fn lively(&self) -> bool {
        self.watch_from.is_some() || [self.timer_flash, self.alarm_flash].iter().flatten().any(|t| t.elapsed() < FLASH)
    }

    fn blink(flash: Option<Instant>, usual: u32, faint: u32) -> u32 {
        match flash.map(|t| t.elapsed()).filter(|t| *t < FLASH) {
            Some(t) if (t.as_millis() / 200).is_multiple_of(2) => ALERT,
            Some(_) => faint,
            None => usual,
        }
    }

    pub const SIZE: (f32, f32) = (587.0, 466.0);

    pub fn draw(&mut self, ui: &mut Ui, v: &View, alarm: &mut Alarm, monday: bool) {
        ui.panel(Self::SIZE.0, Self::SIZE.1, 14.0);
        self.calendar(ui, v.now, monday);
        let line = ui.dim(0.13);
        ui.fill([318.0, 20.0, 1.0, Self::SIZE.1 - 40.0], line, 0.0);
        self.stopwatch(ui, [335.0, 16.0, 236.0, 108.0]);
        self.countdown(ui, [335.0, 136.0, 236.0, 142.0]);
        self.alarm(ui, [335.0, 290.0, 236.0, 160.0], alarm, v.now);
    }

    fn calendar(&mut self, ui: &mut Ui, now: &SYSTEMTIME, monday: bool) {
        let (x, w, top) = (16.0, 286.0, 82.0);
        let ink = ui.dim(1.0);
        let step = |ui: &mut Ui, x: f32, sign: &str| {
            let r = [x, top - 14.0, 26.0, 28.0];
            let c = ui.dim(if ui.over(r) { 1.0 } else { 0.7 });
            ui.centred(sign, x + 13.0, top, 16.0, c);
            ui.clicked(r)
        };
        if step(ui, x, "‹") {
            self.month -= 1;
        }
        if step(ui, x + w - 78.0, "›") {
            self.month += 1;
        }
        self.month += -(ui.input.wheel as i32);
        let r = [x + w - 48.0, top - 12.0, 48.0, 24.0];
        let c = ui.dim(if ui.over(r) { 1.0 } else { 0.7 });
        ui.right("Today", x + w - 2.0, top, 11.0, c);
        if ui.clicked(r) {
            self.opened(now);
        }
        let (y, m) = (self.month.div_euclid(12), self.month.rem_euclid(12) + 1);
        ui.centred(&win::date(&system(y, m, 1), "MMMM yyyy"), x + (w - 52.0) / 2.0, top, 14.0, ink);

        let start = monday as i32;
        let first = day_number(y, m, 1);
        let lead = (weekday(first) - start).rem_euclid(7);
        let today = day_number(now.wYear as i32, now.wMonth as i32, now.wDay as i32);
        let cell = w / 7.0;
        for i in 0..7 {
            let (yy, mm, dd) = day_of(first - lead + i);
            let name: String = win::date(&system(yy, mm, dd), "ddd").chars().take(2).collect();
            let c = ui.dim(0.5);
            ui.centred(&name, x + (i as f32 + 0.5) * cell, top + 34.0, 10.0, c);
        }
        for i in 0..42 {
            let n = first - lead + i;
            let (_, mm, dd) = day_of(n);
            let (cx, cy) = (x + ((i % 7) as f32 + 0.5) * cell, top + 66.0 + (i / 7) as f32 * 40.0);
            let c = if n == today {
                ui.fill([cx - 18.0, cy - 16.0, 36.0, 32.0], ink, 9.0);
                ui.ink.back | 0xFF00_0000
            } else {
                ui.dim(if mm == m { 0.92 } else { 0.3 })
            };
            ui.centred(&dd.to_string(), cx, cy, 12.0, c);
        }
    }

    fn head(ui: &mut Ui, r: Rect, title: &str) -> f32 {
        ui.card(r);
        let mid = r[0] + r[2] / 2.0;
        let c = ui.dim(0.55);
        ui.centred(title, mid, r[1] + 16.0, 10.0, c);
        mid
    }

    fn stopwatch(&mut self, ui: &mut Ui, r: Rect) {
        let mid = Self::head(ui, r, "STOPWATCH");
        let y = r[1] + 74.0;
        let running = self.watch_from.is_some();
        let label = if running { "Pause" } else if self.watch.is_zero() { "Start" } else { "Resume" };
        if ui.button([mid - 74.0, y, 70.0, 24.0], label, false) {
            match self.watch_from.take() {
                Some(t) => self.watch += t.elapsed(),
                None => self.watch_from = Some(Instant::now()),
            }
        }
        if ui.button([mid + 4.0, y, 70.0, 24.0], "Reset", false) {
            self.watch = Duration::ZERO;
            self.watch_from = self.watch_from.map(|_| Instant::now());
        }
        let t = self.watch + self.watch_from.map_or(Duration::ZERO, |t| t.elapsed());
        let s = t.as_secs();
        let text = match s / 3600 {
            0 => format!("{:02}:{:02}.{}", s / 60, s % 60, t.subsec_millis() / 100),
            h => format!("{h}:{:02}:{:02}.{}", s / 60 % 60, s % 60, t.subsec_millis() / 100),
        };
        let c = ui.dim(if running { 1.0 } else { 0.8 });
        ui.centred(&text, mid, r[1] + 46.0, 24.0, c);
    }

    fn countdown(&mut self, ui: &mut Ui, r: Rect) {
        let mid = Self::head(ui, r, "TIMER");
        let set = |c: &mut Clock, to: Duration| {
            c.timer = to;
            c.timer_ends = None;
            c.timer_flash = None;
        };
        for (i, m) in [1u64, 5, 10, 25].into_iter().enumerate() {
            if ui.button([mid - 96.0 + i as f32 * 49.0, r[1] + 70.0, 45.0, 24.0], &format!("{m}m"), false) {
                set(self, Duration::from_secs(m * 60));
            }
        }
        let y = r[1] + 106.0;
        if ui.button([mid - 96.0, y, 60.0, 24.0], if self.timer_ends.is_some() { "Pause" } else { "Start" }, false) {
            self.timer_flash = None;
            match self.timer_ends.take() {
                Some(t) => self.timer = t.saturating_duration_since(Instant::now()),
                None if !self.timer.is_zero() => self.timer_ends = Some(Instant::now() + self.timer),
                None => {}
            }
        }
        if ui.button([mid - 32.0, y, 60.0, 24.0], "Reset", false) {
            set(self, Duration::from_secs(300));
        }
        // A minute more on whatever is on the clock, running or not.
        if ui.button([mid + 32.0, y, 64.0, 24.0], "+1m", false) {
            self.timer_flash = None;
            match &mut self.timer_ends {
                Some(t) => *t += Duration::from_secs(60),
                None => self.timer += Duration::from_secs(60),
            }
        }
        let left = self.timer_ends.map_or(self.timer, |t| t.saturating_duration_since(Instant::now()));
        let s = (left.as_millis() as u64).div_ceil(1000);
        let text = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) };
        let c = Self::blink(self.timer_flash, ui.dim(if self.timer_ends.is_some() { 1.0 } else { 0.8 }), ui.dim(0.25));
        ui.centred(&text, mid, r[1] + 45.0, 24.0, c);
    }

    fn alarm(&mut self, ui: &mut Ui, r: Rect, a: &mut Alarm, now: &SYSTEMTIME) {
        let mid = Self::head(ui, r, "ALARM");
        let before = a.clone();
        let was = ui.focus.id == "alarm";
        let blinking = self.alarm_flash.is_some_and(|t| t.elapsed() < FLASH);
        let ink = ui.ink.text;
        ui.ink.text = Self::blink(self.alarm_flash, ink, crate::ui::fade(ink, 0.25));
        ui.field("alarm", [mid - 56.0, r[1] + 32.0, 112.0, 28.0], "7:30 AM", &mut self.alarm_text);
        ui.ink.text = ink;
        for i in 0..7 {
            let d = [mid - 98.0 + i as f32 * 28.0, r[1] + 70.0, 24.0, 22.0];
            if ui.button(d, &"SMTWTFS"[i..=i], a.days[i]) {
                a.days[i] = !a.days[i];
            }
        }
        let press = ui.button([mid - 40.0, r[1] + 102.0, 80.0, 24.0], if a.on { "Cancel" } else { "Set" }, a.on);
        // Enter, a click elsewhere or "Set" takes the time as typed.
        if press || (was && ui.focus.id != "alarm") || (ui.input.click && !was) {
            a.at = read_time(&self.alarm_text).unwrap_or(a.at);
            self.alarm_text = write_time(a.at);
        }
        if press {
            a.on = !a.on;
            ui.focus.id = "";
        }
        if *a != before {
            self.alarm_flash = None;
            self.alarm_next = next_ring(a, minutes(now));
        }
        let note = if blinking {
            "ringing".to_string()
        } else if a.on {
            let left = (self.alarm_next - minutes(now)).max(1);
            if left >= 60 { format!("rings in {}h {}m", left / 60, left % 60) } else { format!("rings in {left}m") }
        } else {
            "off".to_string()
        };
        let c = ui.dim(0.6);
        ui.centred(&note, mid, r[1] + 143.0, 10.0, c);
    }
}

// ---- what's using it ----

pub struct Top {
    pub of: Widget,
    procs: Procs,
    gpus: Option<GpuProcs>,
    rows: Result<Vec<Row>, String>,
}

impl Top {
    pub fn new(of: &Widget, v: &View) -> Top {
        let mut t = Top { of: of.clone(), procs: Procs::default(), gpus: None, rows: Err("Measuring…".into()) };
        if of.kind == Kind::Gpu && !t.remote(v) {
            t.gpus = GpuProcs::new();
        }
        t.sample(v);
        t
    }

    fn remote(&self, v: &View) -> bool {
        !self.of.pc.is_empty() && self.of.pc != v.me
    }

    pub fn sample(&mut self, v: &View) {
        if self.remote(v) {
            let who = v.net.name_of(&self.of.pc);
            let Some(p) = v.net.peer(&self.of.pc) else {
                self.rows = Err(format!("{who} is off"));
                return;
            };
            let rows = match self.of.kind {
                Kind::Cpu => &p.top_cpu,
                Kind::Ram => &p.top_ram,
                _ => peer_gpu(p, &self.of).map_or(&None, |g| &g.top),
            };
            self.rows = rows.clone().ok_or_else(|| format!("{who} doesn't share this"));
            return;
        }
        let measured = self.procs.ready;
        self.procs.sample();
        self.rows = match self.of.kind {
            Kind::Ram => Ok(self.procs.by_ram(8)),
            Kind::Cpu if self.procs.ready => Ok(self.procs.by_cpu(8)),
            Kind::Gpu if self.procs.ready => {
                let loads = match (&mut self.gpus, v.stats.gpu(&self.of.gpu)) {
                    (Some(p), Some(g)) => {
                        p.sample();
                        p.of(g)
                    }
                    _ => Default::default(),
                };
                let rows = self.procs.by_gpu(&loads, 8);
                if rows.is_empty() && !measured { Err("Measuring…".into()) } else { Ok(rows) }
            }
            _ => Err("Measuring…".into()),
        };
    }

    /// Draws itself and returns its size, which depends on what's in it.
    pub fn draw(&self, ui: &mut Ui, v: &View) -> (f32, f32) {
        let gigabytes = self.of.kind == Kind::Ram;
        let value = |n: f32| match gigabytes {
            true if n >= 1.0 => format!("{n:.1} GB"),
            true => format!("{:.0} MB", n * 1024.0),
            false if n < 9.95 => format!("{n:.1}%"),
            false => format!("{n:.0}%"),
        };
        let title = match self.of.kind {
            Kind::Ram if self.remote(v) => format!("{} · Memory", v.net.name_of(&self.of.pc)),
            Kind::Ram => "Memory".into(),
            Kind::Cpu if !self.remote(v) => format!("CPU · {}", v.cpu),
            _ => name(v, &self.of),
        };
        let lines: Vec<(String, String)> = match &self.rows {
            Ok(rows) if rows.is_empty() => vec![("Nothing is using it right now".into(), String::new())],
            Ok(rows) => rows.iter().map(|r| (if r.count > 1 { format!("{} ({})", r.name, r.count) } else { r.name.clone() }, value(r.value))).collect(),
            Err(why) => vec![(why.clone(), String::new())],
        };
        let mut w = ui.width(&title, 11.0).max(200.0);
        for (a, b) in &lines {
            let room = if b.is_empty() { ui.width(a, 12.0) } else { ui.width(a, 12.0).min(210.0) + 18.0 + ui.width(b, 12.0) };
            w = w.max(room);
        }
        let (w, h) = ((w + 28.0).ceil(), 40.0 + lines.len() as f32 * 20.0 + 8.0);
        ui.panel(w, h, 12.0);
        let (faint, ink, soft) = (ui.dim(0.55), ui.dim(1.0), ui.dim(0.85));
        ui.text(&title, 14.0, 20.0, 11.0, faint);
        let known = self.rows.as_ref().is_ok_and(|r| !r.is_empty());
        for (i, (a, b)) in lines.iter().enumerate() {
            let y = 46.0 + i as f32 * 20.0;
            ui.text_in(a, 14.0, y, 12.0, if known { ink } else { faint }, if known { 210.0 } else { 500.0 });
            ui.right(b, w - 14.0, y, 12.0, soft);
        }
        (w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_go_round() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!((day_of(day_number(2024, 2, 29)), day_of(day_number(2026, 12, 22) + 10)), ((2024, 2, 29), (2027, 1, 1)));
        assert_eq!(weekday(day_number(2026, 12, 22)), 2); // a Tuesday
        for n in (-800_000..800_000).step_by(977) {
            let (y, m, d) = day_of(n);
            assert_eq!(day_number(y, m, d), n);
        }
    }

    #[test]
    fn times_as_typed() {
        for (text, at) in [("7:30", 450), ("7:30 pm", 1170), ("19:30", 1170), ("730", 450), ("7p", 1140), ("12 am", 0), ("12:05 PM", 725), ("0:00", 0), ("9", 540)] {
            assert_eq!(read_time(text), Some(at), "{text}");
        }
        for text in ["", "soon", "25:00", "7:61", "13 pm"] {
            assert_eq!(read_time(text), None, "{text}");
        }
    }

    #[test]
    fn alarms() {
        let now = day_number(2026, 12, 22) as i64 * 1440 + 20 * 60; // Tuesday, 8 PM
        let mut a = Alarm { at: 21 * 60, days: [false; 7], on: true };
        assert_eq!(next_ring(&a, now) - now, 60);
        a.at = 19 * 60;
        assert_eq!(next_ring(&a, now) - now, 23 * 60);
        a.days[2] = true; // Tuesdays: this one's time has passed
        assert_eq!(next_ring(&a, now) - now, 7 * 1440 - 60);

        let t = |h, m| SYSTEMTIME { wHour: h, wMinute: m, ..system(2026, 12, 22) };
        let mut a = Alarm { at: 21 * 60, days: [false; 7], on: true };
        let mut c = Clock::new(&a, &t(20, 0));
        assert!(!c.tick(&mut a, &t(20, 59)));
        assert!(c.tick(&mut a, &t(21, 0)));
        assert!(!a.on && !c.tick(&mut a, &t(21, 0)));
    }

    #[test]
    fn timer_rings_once() {
        let mut a = Alarm::default();
        let mut c = Clock::new(&a, &system(2026, 1, 1));
        c.timer_ends = Some(Instant::now());
        assert!(c.tick(&mut a, &system(2026, 1, 1)));
        assert!(!c.tick(&mut a, &system(2026, 1, 1)));
    }
}
