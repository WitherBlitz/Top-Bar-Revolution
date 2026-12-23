//! What's saved: each PC's bar and the presets, in one file that Vapour Cloud carries between PCs.
//! Also the themes, the ready-made presets and bringing over the setup of the old Top Bar.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn no<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Text,
    File,
    Cpu,
    Ram,
    Gpu,
    Clock,
    App,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Meter {
    Off,
    Bar,
    Cores,
}

/// One thing on the bar. Whatever isn't set follows the theme and the usual way to show it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Widget {
    pub kind: Kind,
    /// A network PC's id; empty for this PC.
    #[serde(skip_serializing_if = "no")]
    pub pc: String,
    /// A GPU's full name; empty for the main one.
    #[serde(skip_serializing_if = "no")]
    pub gpu: String,
    /// Which GPU on a network PC, when its name isn't found there.
    #[serde(skip_serializing_if = "no")]
    pub nth: usize,
    /// Text to show, a file's path or an app's path.
    #[serde(skip_serializing_if = "no")]
    pub text: String,
    /// An app's name; or the words before a reading ("{pc}" and "{name}" are filled in).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meter: Option<Meter>,
    /// The reading goes after its bar.
    #[serde(skip_serializing_if = "no")]
    pub after: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// While a network PC is off: "wake" (the usual), "show" or "hide".
    #[serde(skip_serializing_if = "no")]
    pub offline: String,
    #[serde(skip_serializing_if = "no")]
    pub no_date: bool,
    #[serde(skip_serializing_if = "no")]
    pub no_seconds: bool,
}

pub const PERCENT: &str = "{percent:0}%";
pub const GIGABYTES: &str = "{used:0.0}/{total:0} GB";
pub const VRAM: &str = "{vram_used:0.0}/{vram_total:0} GB";

impl Widget {
    pub fn usual_format(&self) -> &'static str {
        match self.kind {
            Kind::Ram => GIGABYTES,
            Kind::Gpu => PERCENT,
            Kind::Cpu if !self.pc.is_empty() => PERCENT,
            _ => "",
        }
    }
    pub fn format(&self) -> &str {
        self.format.as_deref().unwrap_or(self.usual_format())
    }
    pub fn meter(&self) -> Meter {
        self.meter.unwrap_or(if self.kind == Kind::Cpu && self.pc.is_empty() { Meter::Cores } else { Meter::Bar })
    }
}

pub type Pill = Vec<Widget>;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Look {
    pub theme: String,
    pub font: String,
    pub size: f32,
    pub height: f32,
    /// "clear", "blur" or "acrylic"
    pub backdrop: String,
    pub tint: String,
    pub opacity: f32,
    /// Left, middle and right; otherwise everything sits at the right in one row.
    pub split: bool,
    pub pills: bool,
    pub text: String,
    /// Colours of bars can also be "rainbow" or "by-load".
    pub bar: String,
    pub cores: String,
    pub track: String,
    pub separator: String,
    pub radius: f32,
    pub fill: String,
    pub border: String,
    pub pill_radius: f32,
    pub pill_height: f32,
    pub padding: f32,
    pub gap: f32,
    pub spacing: f32,
    pub edge: f32,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            theme: "pills".into(),
            font: "JetBrains Mono".into(),
            size: 11.0,
            height: 28.0,
            backdrop: "clear".into(),
            tint: "#101010".into(),
            opacity: 0.0,
            split: true,
            pills: true,
            text: "#D6D6D6".into(),
            bar: "#D6D6D6".into(),
            cores: "#D6D6D6".into(),
            track: "#33FFFFFF".into(),
            separator: "#4DFFFFFF".into(),
            radius: 3.0,
            fill: "#B3161616".into(),
            border: "#1FFFFFFF".into(),
            pill_radius: 99.0,
            pill_height: 22.0,
            padding: 12.0,
            gap: 8.0,
            spacing: 12.0,
            edge: 6.0,
        }
    }
}

/// Everything a preset holds.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Setup {
    pub look: Look,
    /// The window in front, named at the left end.
    pub title: bool,
    pub left: Vec<Pill>,
    pub center: Vec<Pill>,
    pub right: Vec<Pill>,
}

impl Setup {
    pub fn side(&self, i: usize) -> &Vec<Pill> {
        [&self.left, &self.center, &self.right][i]
    }
    pub fn side_mut(&mut self, i: usize) -> &mut Vec<Pill> {
        match i {
            0 => &mut self.left,
            1 => &mut self.center,
            _ => &mut self.right,
        }
    }
    pub fn widgets(&self) -> impl Iterator<Item = &Widget> {
        self.left.iter().chain(&self.center).chain(&self.right).flatten()
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Preset {
    pub name: String,
    pub setup: Setup,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Lan {
    pub share: bool,
    pub listen: bool,
    pub auto_add: bool,
    /// This PC's name on the others' bars; empty for its Windows name.
    pub name: String,
    pub port: u16,
    /// PCs already seen once, so their GPUs are added only the first time.
    pub known: Vec<String>,
}

impl Default for Lan {
    fn default() -> Lan {
        Lan { share: true, listen: true, auto_add: true, name: String::new(), port: 51736, known: Vec::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Alarm {
    /// Minutes after midnight.
    pub at: u32,
    /// Sunday first. None ticked means once.
    pub days: [bool; 7],
    pub on: bool,
}

impl Default for Alarm {
    fn default() -> Alarm {
        Alarm { at: 7 * 60 + 30, days: [false; 7], on: false }
    }
}

/// One PC's bar.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Pc {
    pub setup: Setup,
    pub lan: Lan,
    pub alarm: Alarm,
    pub week_starts_monday: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default, rename_all = "kebab-case")]
pub struct Config {
    pub version: u32,
    pub pcs: BTreeMap<String, Pc>,
    pub presets: Vec<Preset>,
}

/// Where the settings are kept.
pub fn home() -> PathBuf {
    match std::env::var_os("TOPBAR_HOME") {
        Some(dir) => dir.into(),
        None => appdata().join("Top Bar Revolution"),
    }
}

fn appdata() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default()
}

pub fn path() -> PathBuf {
    home().join("config.json")
}

pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = path.with_extension("part");
    std::fs::write(&part, text)?;
    std::fs::rename(&part, path)
}

impl Config {
    pub fn save(&self) -> std::io::Result<()> {
        write(&path(), &serde_json::to_string_pretty(self).unwrap_or_default())
    }

    /// The saved settings with a bar for this PC in them: its own, else a copy of another PC's,
    /// else the old Top Bar's, else a starter one. Also says whether anything was added.
    pub fn load(pc: &str) -> Result<(Config, bool), String> {
        let mut c = match std::fs::read_to_string(path()) {
            Ok(text) => serde_json::from_str::<Config>(&text).map_err(|e| format!("{} can't be read: {e}", path().display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config { version: 1, ..Config::default() },
            Err(e) => return Err(format!("{} can't be read: {e}", path().display())),
        };
        if c.pcs.contains_key(pc) {
            return Ok((c, false));
        }
        let old = appdata().join("TopBar");
        let json = |name: &str| std::fs::read_to_string(old.join(name)).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok());
        let before = json("config.json").filter(|_| std::env::var_os("TOPBAR_NO_IMPORT").is_none());
        let mine = match before.as_ref().map(|v| import(v, json("alarm.json").as_ref())) {
            Some(p) => {
                let name = if c.presets.iter().any(|q| q.name == "My setup") { format!("My setup ({pc})") } else { "My setup".to_string() };
                c.presets.push(Preset { name, setup: p.setup.clone() });
                p
            }
            None => match c.pcs.values().next() {
                Some(p) => Pc { lan: Lan { name: String::new(), known: Vec::new(), ..p.lan.clone() }, ..p.clone() },
                None => Pc { setup: starters().remove(0).setup, ..Pc::default() },
            },
        };
        c.pcs.insert(pc.to_string(), mine);
        Ok((c, true))
    }
}

// ---- ready-made ----

pub struct Theme {
    pub name: &'static str,
    pub about: &'static str,
    pub look: Look,
}

pub fn themes() -> Vec<Theme> {
    let s = str::to_string;
    let pills = Look::default();
    let strip = Look { backdrop: s("blur"), tint: s("#000000"), opacity: 39.0, split: false, pills: false, height: 22.0, radius: 2.0, ..Look::default() };
    let segoe = Look { font: s("Segoe UI"), size: 12.0, height: 20.0, ..strip.clone() };
    let white = |id: &str, tint: &str, opacity: f32, text: &str, separator: &str, track: &str, bar: &str, radius: f32| Look {
        theme: s(id),
        tint: s(tint),
        opacity,
        text: s(text),
        separator: s(separator),
        track: s(track),
        bar: s(bar),
        cores: s(bar),
        radius,
        backdrop: s(if opacity < 100.0 { "blur" } else { "clear" }),
        ..segoe.clone()
    };
    vec![
        Theme { name: "Floating Pills", about: "dark pills, clear bar", look: pills.clone() },
        Theme {
            name: "Frosted Glass",
            about: "acrylic, soft pills",
            look: Look { theme: s("glass"), backdrop: s("acrylic"), tint: s("#121212"), opacity: 45.0, fill: s("#1FFFFFFF"), border: s("#26FFFFFF"), text: s("#EDEDED"), bar: s("#EDEDED"), cores: s("#EDEDED"), ..pills },
        },
        Theme {
            name: "Frosted Strip",
            about: "acrylic, one row",
            look: Look { theme: s("strip"), backdrop: s("acrylic"), tint: s("#101010"), opacity: 55.0, text: s("#EDEDED"), bar: s("#EDEDED"), cores: s("#EDEDED"), separator: s("#40FFFFFF"), ..strip },
        },
        Theme { name: "Classic", about: "the original look", look: Look { cores: s("rainbow"), bar: s("by-load"), ..white("classic", "#000000", 39.0, "#BBBBBB", "#888888", "#33BBBBBB", "", 2.0) } },
        Theme { name: "GNOME", about: "solid black", look: white("gnome", "#000000", 100.0, "#FFFFFF", "#4DFFFFFF", "#33FFFFFF", "#FFFFFF", 2.0) },
        Theme { name: "macOS dark", about: "frosted black", look: white("macdark", "#000000", 59.0, "#FFFFFF", "#38FFFFFF", "#30FFFFFF", "#FFFFFF", 5.0) },
        Theme { name: "macOS light", about: "frosted white", look: white("maclight", "#F6F6F8", 78.0, "#1D1D1F", "#33000000", "#22000000", "#1D1D1F", 5.0) },
        Theme { name: "Ubuntu", about: "aubergine", look: white("ubuntu", "#2C001E", 100.0, "#FFFFFF", "#4DFFFFFF", "#33FFFFFF", "#E95420", 2.0) },
        Theme { name: "KDE Plasma", about: "breeze dark", look: white("kde", "#31363B", 84.0, "#EFF0F1", "#4DEFF0F1", "#33EFF0F1", "#3DAEE9", 2.0) },
    ]
}

pub fn starters() -> Vec<Preset> {
    let w = |kind| Widget { kind, ..Widget::default() };
    let app = |file: &str, name: &str| Widget { kind: Kind::App, text: file.into(), label: Some(name.into()), ..Widget::default() };
    let setup = |left, center, right| Setup { left, center, right, ..Setup::default() };
    vec![
        Preset {
            name: "Everyday".into(),
            setup: setup(
                vec![vec![w(Kind::Ram)], vec![w(Kind::Cpu)], vec![w(Kind::Gpu)]],
                vec![vec![w(Kind::Clock)]],
                vec![vec![app(r"C:\Windows\explorer.exe", "File Explorer"), app(r"C:\Windows\System32\Taskmgr.exe", "Task Manager")]],
            ),
        },
        Preset { name: "Just the clock".into(), setup: setup(vec![], vec![vec![w(Kind::Clock)]], vec![]) },
        Preset {
            name: "One pill".into(),
            setup: setup(
                vec![],
                vec![vec![
                    Widget { meter: Some(Meter::Off), label: Some("CPU".into()), format: Some("{percent:0}%".into()), ..w(Kind::Cpu) },
                    Widget { meter: Some(Meter::Off), format: Some("{percent:0}%".into()), ..w(Kind::Ram) },
                    Widget { meter: Some(Meter::Off), label: Some("GPU".into()), ..w(Kind::Gpu) },
                    Widget { no_date: true, ..w(Kind::Clock) },
                ]],
                vec![],
            ),
        },
    ]
}

// ---- the old Top Bar's settings ----

/// "#RGB", "#RRGGBB" or "#AARRGGBB" as 0xAARRGGBB.
pub fn color(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        3 => Some(0xFF00_0000 | (v >> 8 & 15) * 0x110000 | (v >> 4 & 15) * 0x1100 | (v & 15) * 0x11),
        6 => Some(0xFF00_0000 | v),
        8 => Some(v),
        _ => None,
    }
}

fn import(old: &Value, alarm: Option<&Value>) -> Pc {
    let x = &old["extras"];
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or("").to_string();
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b) || (color(a).is_some() && color(a) == color(b));

    let id = x["theme"].as_str().unwrap_or(if x.is_object() { "pills" } else { "classic" });
    let mut look = themes().into_iter().map(|t| t.look).find(|l| l.theme == id).unwrap_or_default();
    let num = |v: &Value, to: &mut f32| {
        if let Some(n) = v.as_f64().filter(|n| *n > 0.0 || v.is_number()) {
            *to = n as f32;
        }
    };
    let word = |v: &Value, to: &mut String| {
        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
            *to = s.to_string();
        }
    };
    if x.is_object() {
        word(&x["font"]["family"], &mut look.font);
        if x["font"]["size"].as_f64().unwrap_or(0.0) > 0.0 {
            num(&x["font"]["size"], &mut look.size);
        }
        num(&x["height"], &mut look.height);
        look.height = look.height.max(18.0);
        if let Some(mode) = x["backdrop"]["mode"].as_str().filter(|m| *m != "stock") {
            look.backdrop = mode.to_string();
            word(&x["backdrop"]["tint"], &mut look.tint);
            num(&x["backdrop"]["opacity"], &mut look.opacity);
        }
        look.split = x["layout"].as_str().map_or(look.split, |l| l == "split");
        let p = &x["pills"];
        look.pills = p["enabled"].as_bool().unwrap_or(look.pills);
        word(&p["fill"], &mut look.fill);
        word(&p["border"], &mut look.border);
        for (key, to) in [("radius", &mut look.pill_radius), ("height", &mut look.pill_height), ("padding", &mut look.padding), ("gap", &mut look.gap), ("spacing", &mut look.spacing), ("edge", &mut look.edge)] {
            num(&p[key], to);
        }
    }

    let mut setup = Setup { title: x["title"]["show"].as_bool().unwrap_or(!x.is_object()), ..Setup::default() };
    let own = |v: &Value, key: &str, usual: &str| v[key].as_str().filter(|c| !same(c, usual)).map(|c| if c == "from-percentage" { "by-load".to_string() } else { c.to_string() });
    let grouped = old["widgets"].as_array().is_some_and(|ws| ws.iter().any(|w| text(w, "type").ends_with(".Group")));
    let mut side = 0;
    let mut new_pill = true;
    // Words waiting to become the label of the reading that follows them.
    for w in old["widgets"].as_array().into_iter().flatten() {
        let s = &w["settings"];
        let ty = text(w, "type");
        let ty = ty.rsplit('.').next().unwrap_or("");
        let base = Widget { color: own(s, "color", &look.text), ..Widget::default() };
        let meter = |mut m: Widget| {
            m.bar = own(s, "bar-color", &look.bar).filter(|c| c != "by-load" || look.bar != "by-load");
            m.track = own(s, "background-color", &look.track);
            m.after = s["value-position"].as_str() == Some("after");
            m.label = s["label"].as_str().filter(|l| *l != "auto").map(str::to_string);
            if s["bar"].as_bool() == Some(false) {
                m.meter = Some(Meter::Off);
            }
            m
        };
        let made = match ty {
            "Engine" => continue,
            "Group" => {
                side = match s["align"].as_str() {
                    Some("left") => 0,
                    Some("center") => 1,
                    _ => 2,
                };
                new_pill = true;
                continue;
            }
            "LineSpacer" => {
                new_pill = true;
                continue;
            }
            "CustomText" => Widget { kind: Kind::Text, text: text(s, "text"), ..base },
            "TextFromFile" => Widget { kind: Kind::File, text: text(s, "file"), ..base },
            "Clock" => Widget {
                kind: Kind::Clock,
                no_date: s["date"].as_bool() == Some(false),
                no_seconds: s["seconds"].as_bool() == Some(false),
                color: own(s, "text-color", &look.text),
                ..Widget::default()
            },
            "Shortcut" => Widget { kind: Kind::App, text: text(s, "command"), label: s["title"].as_str().filter(|t| !t.is_empty()).map(str::to_string), ..Widget::default() },
            "CPULoad" => Widget { kind: Kind::Cpu, meter: None, bar: own(s, "color", &look.cores), color: None, ..base },
            "RAMUsage" | "RAMUsageText" => Widget {
                kind: Kind::Ram,
                label: Some(String::new()),
                format: Some(s["format"].as_str().filter(|_| ty == "RAMUsage").unwrap_or("{percent:0} %").to_string()),
                meter: Some(Meter::Off),
                ..base
            },
            "RAMUsageBar" => Widget {
                kind: Kind::Ram,
                label: Some(String::new()),
                format: Some(String::new()),
                meter: None,
                bar: own(s, "color", &look.bar),
                track: own(s, "background-color", &look.track),
                ..Widget::default()
            },
            "GPUUsage" => {
                let vram = s["vram"].as_bool() == Some(true);
                let f = s["format"].as_str().unwrap_or("{percent:0}%");
                let f = if vram && !f.contains("vram") { format!("{f}  {{vram_used:0.0}}/{{vram_total:0}} GB") } else { f.to_string() };
                meter(Widget { kind: Kind::Gpu, gpu: text(s, "adapter").replace("auto", ""), format: Some(f).filter(|f| f != PERCENT), ..base })
            }
            "RemoteStat" => {
                let kind = match s["metric"].as_str() {
                    Some("cpu") => Kind::Cpu,
                    Some("ram") => Kind::Ram,
                    _ => Kind::Gpu,
                };
                let mut m = meter(Widget { kind, pc: text(s, "pc").to_uppercase(), gpu: text(s, "gpu-name"), nth: s["gpu"].as_u64().unwrap_or(0) as usize, ..base });
                m.format = s["format"].as_str().filter(|f| *f != m.usual_format()).map(str::to_string);
                m.offline = text(s, "offline").replace("wake", "");
                if s["show-pc"].as_bool() == Some(false) && m.label.is_none() {
                    m.label = Some("{name}".into());
                }
                m
            }
            _ => continue, // a widget from some other add-on
        };
        if !grouped {
            side = match made.kind {
                Kind::Clock => 1,
                Kind::App => 2,
                _ => 0,
            };
        }
        let pills = setup.side_mut(side);
        if new_pill || pills.is_empty() {
            pills.push(Vec::new());
            new_pill = false;
        }
        let pill = pills.last_mut().expect("just made sure there is one");
        join(pill, made);
    }
    for i in 0..3 {
        setup.side_mut(i).retain(|p| !p.is_empty());
    }
    setup.look = look;

    let l = &x["lan"];
    let yes = |v: &Value| v.as_bool().unwrap_or(true);
    let lan = Lan {
        share: yes(&l["share"]),
        listen: yes(&l["listen"]),
        auto_add: yes(&l["auto-add"]),
        name: text(l, "name"),
        port: l["port"].as_u64().filter(|p| (1024..65536).contains(p)).unwrap_or(51736) as u16,
        known: l["known"].as_array().into_iter().flatten().filter_map(|k| k.as_str()).map(str::to_uppercase).collect(),
    };
    let mut pc = Pc { setup, lan, week_starts_monday: x["clock-panel"]["week-starts"].as_str() == Some("monday"), ..Pc::default() };
    if let Some(a) = alarm {
        let mut hm = a["time"].as_str().unwrap_or("").split(':').filter_map(|p| p.parse::<u32>().ok());
        if let (Some(h @ 0..=23), Some(m @ 0..=59)) = (hm.next(), hm.next()) {
            pc.alarm.at = h * 60 + m;
        }
        for (to, day) in pc.alarm.days.iter_mut().zip(a["days"].as_array().into_iter().flatten()) {
            *to = day.as_bool().unwrap_or(false);
        }
        pc.alarm.on = a["enabled"].as_bool().unwrap_or(false);
    }
    pc
}

/// The old bar spelled one reading as up to three widgets: words, a number and a bar. Fold them
/// into the reading before, where they belong together.
fn join(pill: &mut Pill, w: Widget) {
    if let Some(last) = pill.last_mut() {
        let blank = |f: &Option<String>| f.as_deref() == Some("");
        if last.kind == Kind::Text && matches!(w.kind, Kind::Cpu | Kind::Ram) && w.pc.is_empty() && (w.kind == Kind::Cpu || blank(&w.label)) {
            let label = last.text.trim().to_string();
            let color = last.color.take();
            // The usual words need no saving; they then follow the PC the setup is used on.
            let usual = match w.kind {
                Kind::Cpu => label == crate::stats::cpu_name(),
                _ => label == "RAM:",
            };
            *last = Widget { label: Some(label).filter(|_| !usual), color, ..w };
            tidy(last);
            return;
        }
        if last.kind == Kind::Ram && w.kind == Kind::Ram && last.meter == Some(Meter::Off) && blank(&w.format) && last.pc.is_empty() {
            last.meter = None;
            last.bar = w.bar;
            last.track = w.track;
            tidy(last);
            return;
        }
    }
    pill.push(w);
}

fn tidy(w: &mut Widget) {
    if w.format.as_deref() == Some(w.usual_format()) {
        w.format = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours() {
        assert_eq!(color("#fff"), Some(0xFFFFFFFF));
        assert_eq!(color("#D6D6D6"), Some(0xFFD6D6D6));
        assert_eq!(color("#33FFFFFF"), Some(0x33FFFFFF));
        assert_eq!(color("rainbow"), None);
    }

    #[test]
    fn old_setup_comes_over() {
        let old: Value = serde_json::from_str(include_str!("../tests/old-config.json")).unwrap();
        let alarm = serde_json::json!({ "time": "21:00:00", "days": [false, true, false, false, false, false, false], "enabled": true });
        let pc = import(&old, Some(&alarm));
        let s = &pc.setup;
        assert_eq!(s.look, Look::default());
        let kinds = |side: &Vec<Pill>| side.iter().map(|p| p.iter().map(|w| w.kind).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(kinds(&s.left), [vec![Kind::Ram], vec![Kind::Cpu], vec![Kind::Gpu, Kind::Gpu], vec![Kind::Gpu]]);
        assert_eq!(kinds(&s.center), [vec![Kind::Clock]]);
        assert_eq!(kinds(&s.right), [vec![Kind::Cpu], vec![Kind::App, Kind::App]]);
        // Words, number and bar became one plain RAM reading.
        assert_eq!(s.left[0][0], Widget { kind: Kind::Ram, ..Widget::default() });
        assert_eq!(s.left[1][0].label.as_deref(), Some("My CPU"));
        assert_eq!(s.left[2][1].color.as_deref(), Some("#BBBBBB"));
        assert_eq!(s.left[2][1].bar.as_deref(), Some("#FFFFFF"));
        assert_eq!(s.left[3][0].pc, "OTHER-PC");
        assert_eq!(s.right[1][0].label.as_deref(), Some("Task Manager"));
        assert!(!pc.lan.share);
        assert_eq!(pc.lan.known, ["OTHER-PC"]);
        assert_eq!((pc.alarm.at, pc.alarm.on, pc.alarm.days[1]), (21 * 60, true, true));
    }

    #[test]
    fn plain_topbar_without_extras() {
        let old = serde_json::json!({ "widgets": [
            { "type": "TopBar.Widgets.Shortcut", "settings": { "command": "explorer.exe" } },
            { "type": "TopBar.Widgets.LineSpacer", "settings": {} },
            { "type": "TopBar.Widgets.CustomText", "settings": { "text": "RAM: " } },
            { "type": "TopBar.Widgets.RAMUsageText", "settings": {} },
            { "type": "TopBar.Widgets.RAMUsageBar", "settings": {} },
            { "type": "TopBar.Widgets.LineSpacer", "settings": {} },
            { "type": "TopBar.Widgets.Clock", "settings": { "date": false } } ] });
        let s = import(&old, None).setup;
        assert_eq!(s.look.theme, "classic");
        assert!(s.title);
        assert_eq!((s.left.len(), s.center.len(), s.right.len()), (1, 1, 1));
        assert_eq!(s.left[0].len(), 1);
        assert_eq!(s.left[0][0].format.as_deref(), Some("{percent:0} %"));
        assert!(s.center[0][0].no_date);
    }

    #[test]
    fn saved_and_read_back_the_same() {
        for p in starters() {
            let text = serde_json::to_string(&p).unwrap();
            assert_eq!(serde_json::from_str::<Preset>(&text).unwrap(), p);
        }
    }
}
