//! Changing the bar. Everything that can go on it is shown the way it will look, with live numbers:
//! a click puts it on, another takes it off. What is on the bar is dragged around on the bar itself,
//! and the few options of the one last clicked are at the top here.

use crate::bar::{self, name, Place, View};
use crate::conf::{self, color, Config, Kind, Look, Meter, Preset, Setup, Widget, GIGABYTES, PERCENT, VRAM};
use crate::ui::{fade, Rect, Ui};
use crate::win;

/// Something only the app itself can do.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Done,
    ChooseFile,
    ChooseApp,
    Wake(String),
    Forget(String),
    SaveNow,
    Edit,
    ShowFile,
    Quit,
}

#[derive(Default)]
pub struct Editor {
    pub tab: usize,
    pub chosen: Option<Place>,
    pub ask: Option<Ask>,
    /// What the cloud line at the bottom says, and whether saving now is possible.
    pub cloud: (String, bool),
    apps: Vec<(String, String)>,
    search: String,
    scroll: usize,
    preset: String,
    /// A preset asked to be deleted once.
    sure: Option<usize>,
    undo: Vec<Setup>,
}

const W: f32 = 780.0;
const X: f32 = 20.0;
const FULL: f32 = W - X * 2.0;
const SWATCHES: [&str; 8] = ["#FFFFFF", "#9E9E9E", "#E57373", "#FFB74D", "#FFF176", "#81C784", "#4FC3F7", "#BA8CFF"];

impl Editor {
    pub fn new() -> Editor {
        Editor { apps: win::start_menu(), ..Editor::default() }
    }

    /// Remember how the bar is, before changing it.
    pub fn keep(&mut self, s: &Setup) {
        if self.undo.last() != Some(s) {
            self.undo.push(s.clone());
            if self.undo.len() > 50 {
                self.undo.remove(0);
            }
        }
    }

    pub fn undo(&mut self, s: &mut Setup) {
        if let Some(before) = self.undo.pop() {
            *s = before;
            self.chosen = None;
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, v: &View, c: &mut Config) -> (f32, f32) {
        let before = c.pcs[v.me].setup.clone();
        ui.panel(W, 10.0, 14.0); // made as tall as it turns out at the end
        let (hit, _) = ui.choice(X, 16.0, &["Widgets", "Look", "Presets", "PCs"], Some(self.tab));
        if let Some(t) = hit {
            self.tab = t;
            self.sure = None;
            ui.focus.id = "";
        }
        if ui.button([W - X - 64.0, 16.0, 64.0, 24.0], "Done", true) {
            self.ask = Some(Ask::Done);
        }
        if !self.undo.is_empty() && ui.button([W - X - 134.0, 16.0, 64.0, 24.0], "Undo", false) {
            let s = &mut c.pcs.get_mut(v.me).expect("this PC has a bar").setup;
            self.undo(s);
            return self.finish(ui, 60.0);
        }
        let end = match self.tab {
            0 => self.widgets(ui, v, &mut c.pcs.get_mut(v.me).expect("this PC has a bar").setup),
            1 => self.look(ui, c.pcs.get_mut(v.me).expect("this PC has a bar")),
            2 => self.presets(ui, v, c),
            _ => self.others(ui, v, c.pcs.get_mut(v.me).expect("this PC has a bar")),
        };
        if c.pcs[v.me].setup != before {
            self.keep(&before);
        }
        self.finish(ui, end)
    }

    fn finish(&mut self, ui: &mut Ui, end: f32) -> (f32, f32) {
        let faint = ui.dim(0.5);
        let to = ui.text(&self.cloud.0, X, end + 14.0, 11.0, faint);
        if self.cloud.1 && ui.button([to + 12.0, end + 3.0, 84.0, 22.0], "Save now", false) {
            self.ask = Some(Ask::SaveNow);
        }
        let h = end + 34.0;
        ui.q[0].rect[3] = (h * ui.s).round();
        (W, h)
    }

    // ---- widgets ----

    fn widgets(&mut self, ui: &mut Ui, v: &View, s: &mut Setup) -> f32 {
        self.options(ui, v, s, [X, 54.0, FULL, 118.0]);
        let mut y = 196.0;
        let remote = |pc: &str, kind| Widget { kind, pc: pc.to_string(), ..Widget::default() };
        let own = |kind| Widget { kind, ..Widget::default() };

        ui.caption("THIS PC", X, y);
        let mut all = vec![own(Kind::Cpu), own(Kind::Ram)];
        let main = v.stats.gpu("").map(|g| g.name.clone());
        for g in &v.stats.gpus {
            let is_main = Some(&g.name) == main.as_ref();
            all.push(Widget { gpu: if is_main { String::new() } else { g.name.clone() }, ..own(Kind::Gpu) });
        }
        all.extend([own(Kind::Clock), Widget { text: "Text".into(), ..own(Kind::Text) }, Widget { text: "Text from a file".into(), ..own(Kind::Text) }]);
        y = self.shelf(ui, v, s, &all, y + 14.0);

        for (id, k) in &v.net.known {
            let on = v.net.peer(id).is_some();
            ui.caption(&format!("{}{}", v.net.name_of(id).to_uppercase(), if on { "" } else { " · OFF" }), X, y + 14.0);
            let mut all = vec![remote(id, Kind::Cpu), remote(id, Kind::Ram)];
            all.extend(k.gpus.iter().enumerate().map(|(nth, g)| Widget { gpu: g.clone(), nth, ..remote(id, Kind::Gpu) }));
            y = self.shelf(ui, v, s, &all, y + 28.0);
        }
        self.apps(ui, v, s, y + 6.0)
    }

    /// Widgets as they'd look on the bar, ticked when they are on it.
    fn shelf(&mut self, ui: &mut Ui, v: &View, s: &mut Setup, all: &[Widget], mut y: f32) -> f32 {
        let look = s.look.clone();
        let mut x = X;
        for (i, w) in all.iter().enumerate() {
            let file = w.text == "Text from a file";
            let on = if w.kind == Kind::Text { None } else { find(v, s, w) };
            // Drawn first to know how wide it is, then moved into place.
            let outer = std::mem::take(&mut ui.q);
            let mut end = bar::widget(ui, v, &look, w, 12.0, 14.0, false, true).unwrap_or(40.0);
            if on.is_some() || w.kind == Kind::Text {
                let c = ui.dim(0.9);
                end = ui.text(if w.kind == Kind::Text { "+" } else { "✓" }, end + 8.0, 14.0, 12.0, c);
            }
            let mut quads = std::mem::replace(&mut ui.q, outer);
            let wide = end + 12.0;
            if x + wide > W - X && i > 0 {
                x = X;
                y += 34.0;
            }
            let r = [x, y, wide, 28.0];
            let (fill, edge) = (ui.dim(if ui.over(r) { 0.2 } else { 0.09 }), ui.dim(if on.is_some() { 0.55 } else { 0.1 }));
            ui.shape(r, fill, 14.0, edge);
            for q in &mut quads {
                q.rect[0] += (x * ui.s).round();
                q.rect[1] += (y * ui.s).round();
            }
            ui.q.append(&mut quads);
            if ui.clicked(r) {
                match on {
                    Some(at) => {
                        bar::remove(s, at);
                        self.chosen = None;
                    }
                    None if file => self.ask = Some(Ask::ChooseFile),
                    None => {
                        let text = w.kind == Kind::Text;
                        self.chosen = Some(add(s, if text { Widget { kind: Kind::Text, ..Widget::default() } } else { w.clone() }));
                        if text {
                            *ui.focus = crate::ui::Focus { id: "words", caret: 0 };
                        }
                    }
                }
            }
            x += wide + 8.0;
        }
        y + 34.0
    }

    fn apps(&mut self, ui: &mut Ui, v: &View, s: &mut Setup, y: f32) -> f32 {
        const ROWS: usize = 5;
        ui.caption("APPS", X, y + 13.0);
        if ui.field("search", [X + 46.0, y, 240.0, 26.0], "Search", &mut self.search) {
            self.scroll = 0;
        }
        if ui.button([X + 294.0, y + 1.0, 86.0, 24.0], "Browse…", false) {
            self.ask = Some(Ask::ChooseApp);
        }
        let find = self.search.to_lowercase();
        let hits: Vec<(String, String)> = self.apps.iter().filter(|(n, _)| n.to_lowercase().contains(&find)).cloned().collect();
        let rows = hits.len().div_ceil(3);
        let last = rows.saturating_sub(ROWS);
        self.scroll = (self.scroll as i32 - ui.input.wheel as i32).clamp(0, last as i32) as usize;
        let top = y + 36.0;
        let wide = (FULL - 14.0) / 3.0;
        let mut fresh = 0;
        for (i, (label, path)) in hits.iter().skip(self.scroll * 3).take(ROWS * 3).enumerate() {
            let r = [X + (i % 3) as f32 * wide, top + (i / 3) as f32 * 30.0, wide - 6.0, 28.0];
            let on = place_of(s, |w| w.kind == Kind::App && (w.text.eq_ignore_ascii_case(path) || name(v, w).eq_ignore_ascii_case(label)));
            let fill = ui.dim(if ui.over(r) { 0.16 } else if on.is_some() { 0.1 } else { 0.0 });
            ui.fill(r, fill, 8.0);
            // Icons can be slow to read, so only a few new ones each time.
            if ui.sheet.has_icon(path, 18.0 * ui.s) || fresh < 3 {
                fresh += !ui.sheet.has_icon(path, 18.0 * ui.s) as i32;
                ui.icon(path, r[0] + 6.0, r[1] + 5.0, 18.0, 1.0);
            } else {
                ui.again = true;
            }
            let c = ui.dim(0.92);
            ui.text_in(label, r[0] + 32.0, r[1] + 14.0, 12.0, c, r[2] - 56.0);
            if on.is_some() {
                ui.right("✓", r[0] + r[2] - 8.0, r[1] + 14.0, 12.0, c);
            }
            if ui.clicked(r) {
                match on {
                    Some(at) => {
                        bar::remove(s, at);
                        self.chosen = None;
                    }
                    None => self.chosen = Some(add(s, Widget { kind: Kind::App, text: path.clone(), label: Some(label.clone()), ..Widget::default() })),
                }
            }
        }
        if hits.is_empty() {
            let c = ui.dim(0.5);
            ui.text("No app by that name. Browse… can add any file.", X, top + 14.0, 12.0, c);
        }
        let tall = ROWS as f32 * 30.0;
        if last > 0 {
            let part = tall * ROWS as f32 / rows as f32;
            let c = ui.dim(0.3);
            ui.fill([W - X - 4.0, top + (tall - part) * self.scroll as f32 / last as f32, 4.0, part], c, 2.0);
        }
        top + tall + 4.0
    }

    /// The options of the widget last clicked.
    fn options(&mut self, ui: &mut Ui, v: &View, s: &mut Setup, r: Rect) {
        ui.card(r);
        let faint = ui.dim(0.6);
        let look = s.look.clone();
        let (x, y) = (r[0] + 14.0, r[1] + 12.0);
        let at = self.chosen.filter(|p| s.side(p.side).get(p.pill).is_some_and(|q| p.item < q.len()));
        let Some(at) = at else {
            self.chosen = None;
            let mid = r[0] + r[2] / 2.0;
            let ink = ui.dim(0.9);
            ui.centred("Click anything below to put it on the bar. Click it again to take it off.", mid, r[1] + 44.0, 12.0, ink);
            ui.centred("On the bar: drag to move, drag down off the bar to remove, click for options.", mid, r[1] + 72.0, 12.0, faint);
            return;
        };
        let w = &mut s.side_mut(at.side)[at.pill][at.item];
        let ink = ui.dim(1.0);
        let title = match w.kind {
            Kind::Text => "Text".into(),
            _ => name(v, w),
        };
        ui.text_in(&title, x, y + 12.0, 13.0, ink, r[2] - 130.0);
        let gone = ui.button([r[0] + r[2] - 94.0, y, 80.0, 24.0], "Remove", false);
        let (a, b) = (y + 34.0, y + 68.0);
        let label = |ui: &mut Ui, text: &str, x: f32, y: f32| ui.text(text, x, y + 12.0, 12.0, faint) + 10.0;
        match w.kind {
            Kind::Cpu | Kind::Ram | Kind::Gpu => {
                let choices: &[(&str, &str)] = match w.kind {
                    Kind::Cpu => &[("%", PERCENT), ("None", "")],
                    Kind::Ram => &[("GB", GIGABYTES), ("%", PERCENT), ("None", "")],
                    _ => &[("%", PERCENT), ("VRAM", VRAM), ("Both", "{percent:0}%  {vram_used:0.0}/{vram_total:0} GB"), ("None", "")],
                };
                let mut to = label(ui, "Number", x, a);
                let names: Vec<&str> = choices.iter().map(|c| c.0).collect();
                let (hit, end) = ui.choice(to, a, &names, choices.iter().position(|c| c.1 == w.format()));
                if let Some(i) = hit {
                    w.format = Some(choices[i].1.to_string()).filter(|f| f != w.usual_format());
                }
                to = label(ui, "Graph", end + 24.0, a);
                let cores = w.kind == Kind::Cpu && (w.pc.is_empty() || w.pc == v.me);
                let graphs: &[(&str, Meter)] = if cores { &[("Cores", Meter::Cores), ("Bar", Meter::Bar), ("None", Meter::Off)] } else { &[("Bar", Meter::Bar), ("None", Meter::Off)] };
                let names: Vec<&str> = graphs.iter().map(|g| g.0).collect();
                let (hit, end) = ui.choice(to, a, &names, graphs.iter().position(|g| g.1 == w.meter()));
                if let Some(i) = hit {
                    w.meter = None;
                    w.meter = Some(graphs[i].1).filter(|m| *m != w.meter());
                }
                if cores || w.pc.is_empty() {
                    let mut named = w.label.as_deref() != Some("");
                    if ui.switch(end + 24.0, a + 1.0, "Name", &mut named) {
                        w.label = if named { None } else { Some(String::new()) };
                    }
                } else {
                    to = label(ui, "While off", end + 24.0, a);
                    let states = ["", "show", "hide"];
                    let (hit, _) = ui.choice(to, a, &["Wake", "Show", "Hide"], states.iter().position(|o| *o == w.offline));
                    if let Some(i) = hit {
                        w.offline = states[i].to_string();
                    }
                }
                let mut words = w.label.clone().unwrap_or_default();
                let to = label(ui, "Name", x, b);
                let auto = name(v, &Widget { label: None, ..w.clone() });
                if ui.field("label", [to, b - 1.0, 180.0, 26.0], &auto, &mut words) {
                    w.label = Some(words).filter(|t| !t.is_empty());
                }
                let to = label(ui, "Graph", to + 196.0, b);
                let usual = if w.meter() == Meter::Cores { &look.cores } else { &look.bar };
                let to = swatches(ui, to, b, &mut w.bar, usual, true);
                let to = label(ui, "Text", to + 14.0, b);
                swatches(ui, to, b, &mut w.color, &look.text, false);
            }
            Kind::Clock => {
                let (mut date, mut seconds) = (!w.no_date, !w.no_seconds);
                if ui.switch(x, a + 1.0, "Date", &mut date) | ui.switch(x + 100.0, a + 1.0, "Seconds", &mut seconds) {
                    (w.no_date, w.no_seconds) = (!date, !seconds);
                }
                let to = label(ui, "Colour", x, b);
                swatches(ui, to, b, &mut w.color, &look.text, false);
            }
            Kind::Text | Kind::File => {
                if w.kind == Kind::Text {
                    let to = label(ui, "Words", x, a);
                    ui.field("words", [to, a - 1.0, 420.0, 26.0], "Type something", &mut w.text);
                } else {
                    let to = label(ui, "File", x, a);
                    ui.text_in(&w.text, to, a + 12.0, 12.0, ink, r[2] - to - 10.0);
                }
                let to = label(ui, "Colour", x, b);
                swatches(ui, to, b, &mut w.color, &look.text, false);
            }
            Kind::App => {
                let to = label(ui, "Name", x, a);
                let mut words = w.label.clone().unwrap_or_default();
                if ui.field("label", [to, a - 1.0, 300.0, 26.0], &bar::file_name(&w.text), &mut words) {
                    w.label = Some(words).filter(|t| !t.is_empty());
                }
                let to = label(ui, "Opens", x, b);
                ui.text_in(&w.text, to, b + 12.0, 12.0, ink, r[2] - to - 10.0);
            }
        }
        if gone {
            bar::remove(s, at);
            self.chosen = None;
        }
    }

    // ---- look ----

    fn look(&mut self, ui: &mut Ui, pc: &mut conf::Pc) -> f32 {
        let s = &mut pc.setup;
        let (wide, tall) = ((FULL - 24.0) / 3.0, 74.0);
        let mut y = 56.0;
        let themes = conf::themes();
        let rows = themes.len().div_ceil(3);
        for (i, t) in themes.into_iter().enumerate() {
            let r = [X + (i % 3) as f32 * (wide + 12.0), y + (i / 3) as f32 * (tall + 10.0), wide, tall];
            let on = s.look.theme == t.look.theme;
            let (fill, edge) = (ui.dim(if ui.over(r) { 0.16 } else { 0.07 }), ui.dim(if on { 0.8 } else { 0.1 }));
            ui.shape(r, fill, 10.0, edge);
            sample(ui, &t.look, [r[0] + 8.0, r[1] + 8.0, r[2] - 16.0, 28.0]);
            let (ink, faint) = (ui.dim(1.0), ui.dim(0.55));
            ui.text(t.name, r[0] + 12.0, r[1] + 48.0, 12.0, ink);
            ui.text(t.about, r[0] + 12.0, r[1] + 63.0, 10.0, faint);
            if ui.clicked(r) && !on {
                s.look = t.look;
                // The theme's own colours, everywhere.
                for side in 0..3 {
                    for w in s.side_mut(side).iter_mut().flatten() {
                        (w.color, w.bar, w.track) = (None, None, None);
                    }
                }
            }
        }
        y += rows as f32 * (tall + 10.0) + 12.0;
        let faint = ui.dim(0.6);
        let usual = conf::themes().into_iter().map(|t| t.look).find(|l| l.theme == s.look.theme).unwrap_or_default();
        let paint = |ui: &mut Ui, x: f32, words: &str, to: &mut String, usual: &str, special: bool| {
            let at = ui.text(words, x, y + 12.0, 12.0, faint) + 10.0;
            let mut own = Some(to.clone()).filter(|c| c != usual);
            let end = swatches(ui, at, y, &mut own, usual, special);
            *to = own.unwrap_or_else(|| usual.to_string());
            end + 18.0
        };
        let to = paint(ui, X, "Text", &mut s.look.text, &usual.text, false);
        let to = paint(ui, to, "Bars", &mut s.look.bar, &usual.bar, true);
        paint(ui, to, "Cores", &mut s.look.cores, &usual.cores, true);
        y += 40.0;
        let to = ui.text("Size", X, y + 12.0, 12.0, faint) + 10.0;
        let sizes = [0.9, 1.0, 1.2, 1.4];
        let now = sizes.iter().position(|k| (usual.size * k).round() == s.look.size);
        let (hit, end) = ui.choice(to, y, &["Small", "Normal", "Large", "Huge"], now);
        if let Some(i) = hit {
            let k = sizes[i];
            s.look.size = (usual.size * k).round();
            s.look.height = (usual.height * k).round();
            s.look.pill_height = (usual.pill_height * k).round();
        }
        ui.switch(end + 28.0, y + 1.0, "Name the window in front", &mut s.title);
        y += 36.0;
        ui.switch(X, y, "Weeks start on Monday", &mut pc.week_starts_monday);
        y + 32.0
    }

    // ---- presets ----

    fn presets(&mut self, ui: &mut Ui, v: &View, c: &mut Config) -> f32 {
        let mut y = 58.0;
        let entered = ui.focus.id == "preset" && ui.input.keys.contains(&0x0D);
        ui.field("preset", [X, y, 260.0, 26.0], "Name for this bar", &mut self.preset);
        if (ui.button([X + 270.0, y + 1.0, 130.0, 24.0], "Save as preset", false) || entered) && !self.preset.trim().is_empty() {
            let p = Preset { name: self.preset.trim().to_string(), setup: c.pcs[v.me].setup.clone() };
            match c.presets.iter_mut().find(|q| q.name.eq_ignore_ascii_case(&p.name)) {
                Some(q) => *q = p,
                None => c.presets.push(p),
            }
            self.preset.clear();
            ui.focus.id = "";
            ui.again = true;
        }
        y += 48.0;
        let own = c.presets.len();
        let all: Vec<Preset> = c.presets.iter().cloned().chain(conf::starters()).collect();
        for (i, p) in all.iter().enumerate() {
            if i == 0 && own > 0 || i == own {
                ui.caption(if i < own { "YOURS" } else { "READY-MADE" }, X, y);
                y += 14.0;
            }
            let r = [X, y, FULL, 52.0];
            let (ink, faint) = (ui.dim(1.0), ui.dim(0.55));
            let on = p.setup == c.pcs[v.me].setup;
            let (fill, edge) = (ui.dim(if ui.over(r) { 0.13 } else { 0.07 }), ui.dim(if on { 0.8 } else { 0.1 }));
            ui.shape(r, fill, 10.0, edge);
            ui.text_in(&p.name, X + 14.0, y + 18.0, 13.0, ink, 420.0);
            ui.text_in(&about(v, &p.setup), X + 14.0, y + 36.0, 10.0, faint, FULL - 200.0);
            if i < own {
                let asked = self.sure == Some(i);
                if ui.button([W - X - 166.0, y + 14.0, 80.0, 24.0], if asked { "Sure?" } else { "Delete" }, false) {
                    if asked {
                        c.presets.remove(i);
                        self.sure = None;
                        return y + 60.0; // drawn again right away
                    }
                    self.sure = Some(i);
                }
            }
            if ui.button([W - X - 76.0, y + 14.0, 62.0, 24.0], if on { "In use" } else { "Use" }, on) {
                c.pcs.get_mut(v.me).expect("this PC has a bar").setup = p.setup.clone();
                self.chosen = None;
            }
            y += 60.0;
            if i + 1 == own {
                y += 14.0;
            }
        }
        y
    }

    // ---- other PCs ----

    fn others(&mut self, ui: &mut Ui, v: &View, pc: &mut conf::Pc) -> f32 {
        let l = &mut pc.lan;
        ui.switch(X, 60.0, "Show other PCs on this network", &mut l.listen);
        ui.switch(X, 90.0, "Share this PC's usage with their bars", &mut l.share);
        ui.switch(X, 120.0, "Put a new PC's GPUs on the bar by itself", &mut l.auto_add);
        let faint = ui.dim(0.6);
        let to = ui.text("This PC's name there", X, 167.0, 12.0, faint) + 10.0;
        ui.field("pc", [to, 154.0, 220.0, 26.0], v.me, &mut l.name);
        let mut y = 212.0;
        if !v.net.problem.is_empty() {
            ui.text(&v.net.problem, X, y, 12.0, 0xFFE5_7373);
            y += 24.0;
        }
        ui.caption("PCS SEEN SO FAR", X, y);
        y += 14.0;
        if v.net.known.is_empty() {
            ui.text("None yet. Other PCs show up here when their bar shares its usage.", X, y + 14.0, 12.0, faint);
            return y + 36.0;
        }
        for (id, k) in &v.net.known {
            let on = v.net.peer(id).is_some();
            ui.card([X, y, FULL, 44.0]);
            ui.fill([X + 14.0, y + 18.0, 8.0, 8.0], if on { 0xFF81_C784 } else { fade(ui.ink.text, 0.3) }, 4.0);
            let ink = ui.dim(1.0);
            let to = ui.text_in(&v.net.name_of(id), X + 32.0, y + 22.0, 13.0, ink, 200.0);
            let state = if on { "on" } else if v.net.waking(id) { "waking…" } else { "off" };
            ui.text_in(&format!("{state} · {} · {}", k.address, k.cpu), to + 14.0, y + 22.0, 11.0, faint, 330.0);
            if !on {
                if ui.button([W - X - 76.0, y + 10.0, 62.0, 24.0], "Forget", false) {
                    self.ask = Some(Ask::Forget(id.clone()));
                }
                if v.net.can_wake(id) && ui.button([W - X - 144.0, y + 10.0, 62.0, 24.0], "Wake", false) {
                    self.ask = Some(Ask::Wake(id.clone()));
                }
            }
            y += 52.0;
        }
        y
    }
}

/// Colour dots: the theme's own first. Returns where they end.
fn swatches(ui: &mut Ui, x: f32, y: f32, value: &mut Option<String>, usual: &str, special: bool) -> f32 {
    let mut at = x;
    let mut dots: Vec<Option<&str>> = vec![None];
    dots.extend(SWATCHES.iter().map(|s| Some(*s)));
    if special {
        dots.extend([Some("by-load"), Some("rainbow")]);
    }
    for d in dots {
        let r = [at, y + 4.0, 15.0, 15.0];
        let c = d.unwrap_or(usual);
        let on = match (value.as_deref(), d) {
            (None, None) => true,
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        if on {
            let ink = ui.dim(0.9);
            ui.shape([at - 2.5, y + 1.5, 20.0, 20.0], 0, 10.0, ink);
        }
        if color(c).is_some() {
            ui.fill(r, bar::paint(c, 0.0, 0.0) | 0xFF00_0000, 7.5);
        } else {
            // Three thin bars in what it would give.
            for i in 0..3 {
                let k = i as f32;
                ui.fill([at + k * 5.0, y + 5.0, 4.0, 13.0], bar::paint(c, 10.0 + k * 40.0, k / 3.0), 2.0);
            }
        }
        if ui.clicked([at - 2.0, y, 19.0, 24.0]) {
            *value = d.map(str::to_string);
        }
        at += 19.0;
    }
    at
}

/// A theme on a bit of made-up wallpaper.
fn sample(ui: &mut Ui, l: &Look, r: Rect) {
    ui.fill(r, 0xFF3D_4A66, 6.0);
    let alpha = if l.backdrop == "acrylic" { l.opacity + 15.0 } else { l.opacity };
    ui.fill(r, fade(bar::paint(&l.tint, 0.0, 0.0) | 0xFF00_0000, alpha / 100.0), 6.0);
    let ink = bar::paint(&l.text, 0.0, 0.0);
    let mid = r[1] + r[3] / 2.0;
    let x = r[0] + 8.0;
    if l.pills {
        ui.shape([x, mid - 9.0, 104.0, 18.0], bar::paint(&l.fill, 0.0, 0.0), 9.0, color(&l.border).unwrap_or(0));
        ui.shape([r[0] + r[2] - 72.0, mid - 9.0, 64.0, 18.0], bar::paint(&l.fill, 0.0, 0.0), 9.0, color(&l.border).unwrap_or(0));
    }
    let to = ui.text("RAM", x + 10.0, mid, 10.0, ink) + 8.0;
    ui.fill([to, mid - 4.0, 56.0, 8.0], bar::paint(&l.track, 0.0, 0.0), l.radius);
    ui.fill([to, mid - 4.0, 34.0, 8.0], bar::paint(&l.bar, 62.0, 0.0), l.radius);
    ui.centred("5:50 PM", r[0] + r[2] - 40.0, mid, 10.0, ink);
}

/// A preset in words.
fn about(v: &View, s: &Setup) -> String {
    let apps = s.widgets().filter(|w| w.kind == Kind::App).count();
    let mut names: Vec<String> = s.widgets().filter(|w| w.kind != Kind::App).map(|w| name(v, w)).collect();
    match apps {
        0 => {}
        1 => names.push("1 app".into()),
        n => names.push(format!("{n} apps")),
    }
    names.join(", ")
}

fn place_of(s: &Setup, is: impl Fn(&Widget) -> bool) -> Option<Place> {
    (0..3).find_map(|side| s.side(side).iter().enumerate().find_map(|(pill, p)| p.iter().position(&is).map(|item| Place { side, pill, item })))
}

/// Where the bar already has this reading.
fn find(v: &View, s: &Setup, w: &Widget) -> Option<Place> {
    let card = |w: &Widget| v.stats.gpu(&w.gpu).map(|g| &g.name);
    place_of(s, |o| {
        o.kind == w.kind
            && o.pc == w.pc
            && match w.kind {
                Kind::Gpu if w.pc.is_empty() => card(o) == card(w),
                Kind::Gpu => match v.net.peer(&w.pc) {
                    Some(p) => bar::peer_gpu(p, o).map(std::ptr::from_ref) == bar::peer_gpu(p, w).map(std::ptr::from_ref),
                    None => o.nth == w.nth,
                },
                _ => true,
            }
    })
}

/// Put a new widget where its kind usually goes: readings left, the clock in the middle, apps
/// together at the right.
pub fn add(s: &mut Setup, w: Widget) -> Place {
    let app = w.kind == Kind::App;
    let side = match w.kind {
        Kind::Clock => 1,
        Kind::App => 2,
        _ => 0,
    };
    let pills = s.side_mut(side);
    match pills.last_mut().filter(|p| app && p.iter().all(|w| w.kind == Kind::App)) {
        Some(p) => p.push(w),
        None => pills.push(vec![w]),
    }
    Place { side, pill: pills.len() - 1, item: pills[pills.len() - 1].len() - 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_widgets_go_where_they_belong() {
        let mut s = Setup::default();
        let w = |kind| Widget { kind, ..Widget::default() };
        assert_eq!(add(&mut s, w(Kind::Ram)), Place { side: 0, pill: 0, item: 0 });
        assert_eq!(add(&mut s, w(Kind::Cpu)), Place { side: 0, pill: 1, item: 0 });
        assert_eq!(add(&mut s, w(Kind::Clock)), Place { side: 1, pill: 0, item: 0 });
        assert_eq!(add(&mut s, w(Kind::App)), Place { side: 2, pill: 0, item: 0 });
        assert_eq!(add(&mut s, w(Kind::App)), Place { side: 2, pill: 0, item: 1 });
    }

    #[test]
    fn undo_goes_back_step_by_step() {
        let mut e = Editor::default();
        let mut s = Setup::default();
        for kind in [Kind::Ram, Kind::Cpu] {
            e.keep(&s);
            add(&mut s, Widget { kind, ..Widget::default() });
        }
        e.undo(&mut s);
        assert_eq!(s.left.len(), 1);
        e.undo(&mut s);
        assert_eq!(s, Setup::default());
    }
}
