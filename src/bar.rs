//! The bar's picture: what each widget says right now, pills around them, and where each one is.

use crate::conf::{color, Kind, Look, Meter, Setup, Widget};
use crate::gfx::Quad;
use crate::lan::{Net, Peer, PeerGpu};
use crate::stats::Stats;
use crate::ui::{fade, Ui};
use crate::win;
use std::collections::HashMap;
use windows_sys::Win32::Foundation::SYSTEMTIME;

/// What the widgets show.
pub struct View<'a> {
    pub me: &'a str,
    pub cpu: &'a str,
    pub stats: &'a Stats,
    pub net: &'a Net,
    pub files: &'a HashMap<String, String>,
    pub now: &'a SYSTEMTIME,
    pub title: &'a str,
}

/// Where a widget is on the bar.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spot {
    pub at: Place,
    pub x0: f32,
    pub x1: f32,
    /// Its pill's ends.
    pub p0: f32,
    pub p1: f32,
}

/// Side (0 left, 1 middle, 2 right), pill on that side, widget in that pill.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Place {
    pub side: usize,
    pub pill: usize,
    pub item: usize,
}

/// Marks drawn while the bar is being edited.
#[derive(Default, Clone, Copy, PartialEq)]
pub struct Marks {
    pub chosen: Option<Place>,
    pub over: Option<Place>,
    /// Being dragged, so drawn faint where it was.
    pub moving: Option<Place>,
    pub drop_at: Option<f32>,
}

/// One widget's words and numbers.
#[derive(Default)]
struct Shown {
    power: bool,
    label: String,
    value: String,
    widest: String,
    load: f32,
    meter: Option<Meter>,
    alpha: f32,
}

/// "{used:0.0}/{total:0} GB" with the numbers filled in.
pub fn compose(format: &str, values: &[(&str, f32)]) -> String {
    let mut out = String::new();
    let mut rest = format;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find('}') else { break };
        let (name, places) = match rest[1..close].split_once(':') {
            Some((n, f)) => (n, f.split_once('.').map_or(0, |d| d.1.len())),
            None => (&rest[1..close], 0),
        };
        match values.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            Some((_, v)) => out.push_str(&format!("{v:.places$}")),
            None => out.push_str(&rest[..=close]),
        }
        rest = &rest[close + 1..];
    }
    out + rest
}

/// The GPU a widget means on a network PC: by name, counting cards of the same name, else by place.
pub fn peer_gpu<'a>(p: &'a Peer, w: &Widget) -> Option<&'a PeerGpu> {
    let same: Vec<&PeerGpu> = p.gpus.iter().filter(|g| g.name.eq_ignore_ascii_case(&w.gpu)).collect();
    let before = p.gpus.iter().take(w.nth).filter(|g| g.name.eq_ignore_ascii_case(&w.gpu)).count();
    same.get(before).copied().or_else(|| p.gpus.get(w.nth))
}

/// What a widget is about, without its numbers: "RTX 5070 Ti", "Server · RAM", "Task Manager".
pub fn name(v: &View, w: &Widget) -> String {
    let remote = !w.pc.is_empty() && w.pc != v.me;
    let part = match w.kind {
        Kind::Cpu if remote => Some(v.net.cpu_of(&w.pc)).filter(|c| !c.is_empty()).unwrap_or("CPU").to_string(),
        Kind::Cpu => v.cpu.to_string(),
        Kind::Ram => "RAM".into(),
        Kind::Gpu => {
            let there = if remote { v.net.peer(&w.pc).and_then(|p| peer_gpu(p, w)).map(|g| g.short.clone()) } else { v.stats.gpu(&w.gpu).map(|g| g.short.clone()) };
            there.unwrap_or_else(|| if w.gpu.is_empty() { "GPU".into() } else { crate::stats::gpu_short(&w.gpu) })
        }
        Kind::Clock => "Clock".into(),
        Kind::Text => w.text.clone(),
        Kind::File => file_name(&w.text),
        Kind::App => return w.label.clone().unwrap_or_else(|| file_name(&w.text)),
    };
    if remote {
        format!("{} · {part}", v.net.name_of(&w.pc))
    } else {
        part
    }
}

pub fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_stem().map_or(String::new(), |n| n.to_string_lossy().into_owned())
}

/// `first`: the first of its PC's readings, the one that becomes a wake button while it is off.
fn shown(v: &View, w: &Widget, first: bool, editing: bool) -> Option<Shown> {
    let mut s = Shown { alpha: 1.0, ..Shown::default() };
    let format = w.format();
    let remote = !w.pc.is_empty() && w.pc != v.me;
    match w.kind {
        Kind::App => return Some(s),
        Kind::Text => s.label = w.text.clone(),
        Kind::File => s.label = v.files.get(&w.text).cloned().unwrap_or_default(),
        Kind::Clock => s.label = win::clock(v.now, !w.no_date, !w.no_seconds),
        Kind::Cpu | Kind::Ram | Kind::Gpu => {
            let peer = if remote { v.net.peer(&w.pc) } else { None };
            if remote && peer.is_none() {
                let who = v.net.name_of(&w.pc);
                if w.offline.is_empty() && first && v.net.can_wake(&w.pc) {
                    let waking = v.net.waking(&w.pc);
                    return Some(Shown { power: true, label: who, value: if waking { "waking…".into() } else { String::new() }, widest: "waking…".into(), alpha: 0.55, ..s });
                }
                if w.offline != "show" && !editing {
                    return None;
                }
                return Some(Shown { label: name(v, w), value: "offline".into(), widest: "offline".into(), alpha: 0.45, ..s });
            }
            let (load, now, most): (f32, Vec<(&str, f32)>, Vec<(&str, f32)>) = match w.kind {
                Kind::Cpu => {
                    let load = peer.map_or(v.stats.cpu, |p| p.cpu);
                    (load, vec![("percent", load)], vec![("percent", 100.0)])
                }
                Kind::Ram => {
                    let (used, total) = peer.map_or((v.stats.used, v.stats.total), |p| (p.used, p.total));
                    let load = if total > 0.0 { 100.0 * used / total } else { 0.0 };
                    (load, vec![("percent", load), ("used", used), ("total", total), ("free", total - used)], vec![("percent", 100.0), ("used", total), ("total", total), ("free", total)])
                }
                _ => {
                    let g = match peer {
                        Some(p) => peer_gpu(p, w).map(|g| (g.load, g.used, g.total)),
                        None => v.stats.gpu(&w.gpu).map(|g| (g.load, g.used, g.total)),
                    };
                    let Some((load, used, total)) = g else {
                        // Set up for a card this PC doesn't have.
                        return editing.then(|| Shown { label: name(v, w), value: "not here".into(), widest: "not here".into(), alpha: 0.45, ..s });
                    };
                    (load, vec![("percent", load), ("vram_used", used), ("vram_total", total)], vec![("percent", 100.0), ("vram_used", total), ("vram_total", total)])
                }
            };
            s.load = load;
            s.value = compose(format, &now);
            s.widest = compose(format, &most).chars().map(|c| if c.is_ascii_digit() { '8' } else { c }).collect();
            s.meter = Some(w.meter()).filter(|m| *m != Meter::Off).map(|m| if remote { Meter::Bar } else { m });
            s.label = match &w.label {
                Some(l) => {
                    let part = Widget { pc: String::new(), label: None, ..w.clone() };
                    let part = if remote { name(v, w).rsplit(" · ").next().unwrap_or("").to_string() } else { name(v, &part) };
                    l.replace("{pc}", &v.net.name_of(&w.pc)).replace("{name}", &part)
                }
                None if w.kind == Kind::Ram && !remote => "RAM:".into(),
                None => name(v, w),
            };
        }
    }
    if s.label.is_empty() && s.value.is_empty() && s.meter.is_none() {
        // Nothing to show, but something to take hold of while editing.
        return editing.then(|| Shown { label: "(empty)".into(), alpha: 0.45, ..s });
    }
    Some(s)
}

/// Green when idle, through yellow, to red at full load.
fn by_load(load: f32) -> u32 {
    let r = if load < 50.0 { load * 5.12 } else { 255.0 };
    let g = if load < 50.0 { 255.0 } else { 256.0 - (load - 50.0) * 5.12 };
    0xFF00_0000 | (r.clamp(0.0, 255.0) as u32) << 16 | (g.clamp(0.0, 255.0) as u32) << 8
}

fn rainbow(part: f32) -> u32 {
    let channel = |shift: f32| {
        let t = (part + shift).rem_euclid(1.0) * 6.0;
        let up = (2.0 - (t - 3.0).abs()).clamp(0.0, 1.0); // 0 to 1 to 0 around the wheel
        ((0.62 + 0.33 * up) * 255.0) as u32
    };
    0xFF00_0000 | channel(0.5) << 16 | channel(1.0 / 6.0) << 8 | channel(5.0 / 6.0)
}

/// `part`: how far along a row of bars this one is.
pub fn paint(c: &str, load: f32, part: f32) -> u32 {
    match c {
        "by-load" => by_load(load),
        "rainbow" => rainbow(part),
        _ => color(c).unwrap_or(0xFFBB_BBBB),
    }
}

/// Draw one widget from `x`, centred on `mid`. Returns where it ends, or nothing when it's hidden.
pub fn widget(ui: &mut Ui, v: &View, look: &Look, w: &Widget, x: f32, mid: f32, first: bool, editing: bool) -> Option<f32> {
    let s = shown(v, w, first, editing)?;
    if w.kind == Kind::App {
        if !ui.icon(&w.text, x, mid - 8.0, 16.0, 1.0) {
            // The app isn't on this PC: a faint box with its first letter.
            let c = fade(paint(&look.text, 0.0, 0.0), 0.5);
            ui.shape([x, mid - 8.0, 16.0, 16.0], 0, 4.0, c);
            let letter = name(v, w).chars().take(1).collect::<String>().to_uppercase();
            ui.centred(&letter, x + 8.0, mid, 9.0, c);
        }
        return Some(x + 16.0);
    }
    let ink = fade(paint(w.color.as_deref().unwrap_or(&look.text), 0.0, 0.0), s.alpha);
    let mut end = x;
    let gap = |end: f32| if end > x { end + 8.0 } else { end };
    if s.power {
        end = ui.text("⏻", end, mid, look.size, ink) - 2.0;
    }
    if !s.label.is_empty() {
        end = ui.text_in(&s.label, gap(end), mid, look.size, ink, 420.0);
    }
    let reading = |ui: &mut Ui, end: f32| {
        if s.value.is_empty() {
            return end;
        }
        // Right-aligned in the room of its widest value, so nothing after it moves.
        let from = gap(end);
        let wide = ui.width(&s.widest, look.size).max(ui.width(&s.value, look.size));
        let own = ui.width(&s.value, look.size);
        ui.text(&s.value, from + if w.after { 0.0 } else { wide - own }, mid, look.size, ink);
        from + wide
    };
    if !w.after {
        end = reading(ui, end);
    }
    let track = fade(paint(w.track.as_deref().unwrap_or(&look.track), 0.0, 0.0), s.alpha);
    match s.meter {
        Some(Meter::Cores) => {
            let c = w.bar.as_deref().unwrap_or(&look.cores);
            let n = v.stats.cores.len().max(1);
            let (wide, step) = if n <= 24 { (5.0, 11.0) } else { (3.0, 5.0) };
            let from = gap(end) + (step - wide) / 2.0;
            for (i, load) in v.stats.cores.iter().enumerate() {
                let x = from + i as f32 * step;
                ui.fill([x, mid - 6.0, wide, 12.0], fade(track, 0.6), look.radius);
                let tall = (load / 100.0 * 12.0 * ui.s).round() / ui.s;
                if tall > 0.0 {
                    ui.fill([x, mid + 6.0 - tall, wide, tall], paint(c, *load, i as f32 / n as f32), look.radius);
                }
            }
            end = from + n as f32 * step - (step - wide);
        }
        Some(Meter::Bar) => {
            let from = gap(end);
            ui.fill([from, mid - 5.0, 60.0, 10.0], track, look.radius);
            let wide = 60.0 * s.load.clamp(0.0, 100.0) / 100.0;
            if wide * ui.s >= 0.5 {
                ui.fill([from, mid - 5.0, wide, 10.0], paint(w.bar.as_deref().unwrap_or(&look.bar), s.load, 0.6), look.radius);
            }
            end = from + 60.0;
        }
        _ => {}
    }
    if w.after {
        end = reading(ui, end);
    }
    Some(end)
}

/// A pill laid out from 0, to be moved into place once its width is known.
struct Laid {
    quads: Vec<Quad>,
    wide: f32,
    /// Each visible widget: its number in the pill, and its ends.
    items: Vec<(usize, f32, f32)>,
}

fn lay(ui: &mut Ui, v: &View, look: &Look, pill: &[Widget], seen: &mut Vec<String>, mid: f32, edit: bool, moving: Option<usize>) -> Option<Laid> {
    let outer = std::mem::take(&mut ui.q);
    let pad = if look.pills { look.padding } else { 0.0 };
    if look.pills {
        ui.q.push(Quad::default());
    }
    let mut end = pad;
    let mut items = Vec::new();
    for (i, w) in pill.iter().enumerate() {
        let first = !w.pc.is_empty() && !seen.contains(&w.pc);
        let from = if items.is_empty() { end } else { end + look.spacing };
        let at = ui.q.len();
        if let Some(e) = widget(ui, v, look, w, from, mid, first, edit) {
            if moving == Some(i) {
                ui.q[at..].iter_mut().for_each(|q| q.fill = fade(q.fill, 0.3));
            }
            items.push((i, from, e));
            end = e;
            if first {
                seen.push(w.pc.clone());
            }
        }
    }
    let wide = ((end + pad) * ui.s).ceil() / ui.s;
    if look.pills {
        let last = ui.q.len();
        ui.shape([0.0, mid - look.pill_height / 2.0, wide, look.pill_height], paint(&look.fill, 0.0, 0.0), look.pill_radius, color(&look.border).unwrap_or(0));
        ui.q.swap(0, last);
        ui.q.pop();
    }
    let quads = std::mem::replace(&mut ui.q, outer);
    (!items.is_empty()).then_some(Laid { quads, wide, items })
}

/// Draw a whole bar `width` wide. Returns where the widgets ended up.
pub fn bar(ui: &mut Ui, v: &View, setup: &Setup, width: f32, marks: Option<&Marks>) -> Vec<Spot> {
    let look = &setup.look;
    let mid = look.height / 2.0;
    let edit = marks.is_some();
    // Never fully see-through: the empty parts of the bar still take clicks.
    let tint = paint(&look.tint, 0.0, 0.0) & 0xFFFFFF;
    let alpha = if look.backdrop == "acrylic" { 0 } else { (look.opacity.clamp(0.0, 100.0) * 2.55).round() as u32 };
    ui.fill([0.0, 0.0, width, look.height], tint | alpha.max(1) << 24, 0.0);

    let mut seen = Vec::new();
    let mut sides: Vec<Vec<(usize, Laid)>> = Vec::new();
    for side in 0..3 {
        let mut laid = Vec::new();
        for (i, p) in setup.side(side).iter().enumerate() {
            let moving = marks.and_then(|m| m.moving).filter(|m| (m.side, m.pill) == (side, i)).map(|m| m.item);
            if let Some(l) = lay(ui, v, look, p, &mut seen, mid, edit, moving) {
                laid.push((i, l));
            }
        }
        sides.push(laid);
    }
    let gap = if look.pills { look.gap } else { look.spacing * 2.0 };
    let total = |l: &[(usize, Laid)]| l.iter().map(|(_, l)| l.wide).sum::<f32>() + gap * l.len().saturating_sub(1) as f32;
    let mut spots = Vec::new();
    let mut place = |ui: &mut Ui, side: usize, laid: Vec<(usize, Laid)>, mut x: f32, lead: bool| {
        for (n, (pill, l)) in laid.into_iter().enumerate() {
            if !look.pills && (n > 0 || lead) {
                ui.fill([x - gap / 2.0, mid - 5.0, 1.0, 10.0], paint(&look.separator, 0.0, 0.0), 0.0);
            }
            let by = (x * ui.s).round();
            ui.q.extend(l.quads.into_iter().map(|mut q| {
                q.rect[0] += by;
                q
            }));
            let x0 = by / ui.s;
            spots.extend(l.items.iter().map(|(item, a, b)| Spot { at: Place { side, pill, item: *item }, x0: x0 + a, x1: x0 + b, p0: x0, p1: x0 + l.wide }));
            x += l.wide + gap;
        }
        x
    };

    let mut from = look.edge;
    if setup.title && !v.title.is_empty() {
        let ink = paint(&look.text, 0.0, 0.0);
        if look.pills {
            let wide = ui.width(v.title, look.size).min(400.0) + look.padding * 2.0;
            ui.shape([from, mid - look.pill_height / 2.0, wide, look.pill_height], paint(&look.fill, 0.0, 0.0), look.pill_radius, color(&look.border).unwrap_or(0));
            ui.text_in(v.title, from + look.padding, mid, look.size, ink, 401.0);
            from += wide + gap;
        } else {
            from = ui.text_in(v.title, from, mid, look.size, ink, 400.0) + gap;
        }
    }
    let mut right = sides.pop().unwrap_or_default();
    let center = sides.pop().unwrap_or_default();
    let mut left = sides.pop().unwrap_or_default();
    // What a narrow screen has no room for is left out, from the middle outwards: never on top of
    // something else, and the clock stays.
    let clear = if look.split { (gap * 3.0).max(16.0) } else { gap };
    let room = width - from - look.edge - total(&center) - clear * 2.0;
    while total(&left) + total(&right) > room && !(left.is_empty() && right.is_empty()) {
        if total(&left) >= total(&right) {
            left.pop();
        } else {
            right.remove(0);
        }
    }
    if look.split {
        let (cw, rw) = (total(&center), total(&right));
        let right_from = width - look.edge - rw;
        let left_to = if left.is_empty() { from - gap } else { from + total(&left) };
        // The middle stays in the middle of the screen until a side needs the room.
        let mut x = (width - cw) / 2.0;
        if !right.is_empty() {
            x = x.min(right_from - clear - cw);
        }
        x = x.max(left_to + clear);
        place(ui, 0, left, from, false);
        place(ui, 1, center, x, false);
        place(ui, 2, right, right_from, false);
    } else {
        // One row at the right: apps, readings, clock.
        let rows = [(2, right), (0, left), (1, center)];
        let all: f32 = rows.iter().map(|(_, l)| total(l)).sum::<f32>() + gap * rows.iter().filter(|(_, l)| !l.is_empty()).count().saturating_sub(1) as f32;
        let mut x = width - look.edge - all;
        let mut lead = false;
        for (side, l) in rows {
            let some = !l.is_empty();
            x = place(ui, side, l, x, lead);
            lead |= some;
        }
    }

    if let Some(m) = marks {
        let ink = paint(&look.text, 0.0, 0.0);
        let mut around = |at: Option<Place>, fill: f32, edge: f32| {
            if let Some(s) = spots.iter().find(|s| Some(s.at) == at) {
                ui.shape([s.x0 - 5.0, 1.0, s.x1 - s.x0 + 10.0, look.height - 2.0], fade(ink, fill), 6.0, fade(ink, edge));
            }
        };
        around(m.over.filter(|o| m.moving.is_none() && Some(*o) != m.chosen), 0.08, 0.35);
        around(m.chosen, 0.10, 0.9);
        if let Some(x) = m.drop_at {
            ui.fill([x - 1.5, 2.0, 3.0, look.height - 4.0], 0xFF4C_C2FF, 1.5);
        }
    }
    spots
}

/// Where a widget dropped at `x` goes, and where to draw the mark for it. The flag says whether it
/// gets a pill of its own.
pub fn drop_place(spots: &[Spot], x: f32, width: f32, split: bool) -> (Place, bool, f32) {
    // Over a pill: into it, at the nearest gap between its widgets.
    let own = |s: &&Spot| x >= s.p0 + 6.0 && x < s.p1 - 6.0;
    if spots.iter().any(|s| own(&s)) {
        let inside: Vec<&Spot> = spots.iter().filter(own).collect();
        return match inside.iter().find(|s| x < (s.x0 + s.x1) / 2.0) {
            Some(s) => (s.at, false, (s.x0 - 6.0).max(s.p0 + 4.0)),
            None => {
                let s = inside[inside.len() - 1];
                (Place { item: s.at.item + 1, ..s.at }, false, (s.x1 + 6.0).min(s.p1 - 4.0))
            }
        };
    }
    // Between pills: a new one, on the side whose pill is nearest.
    let near = spots.iter().min_by(|a, b| {
        let far = |s: &Spot| (s.p0 - x).max(x - s.p1);
        far(a).total_cmp(&far(b))
    });
    let third = if x < width / 3.0 { 0 } else if x < width * 2.0 / 3.0 { 1 } else { 2 };
    if let Some(s) = near.filter(|s| !split || s.at.side == third || (s.p0 - x).max(x - s.p1) < 60.0) {
        let after = x > (s.p0 + s.p1) / 2.0;
        let at = Place { side: s.at.side, pill: s.at.pill + after as usize, item: 0 };
        return (at, true, if after { s.p1 + 4.0 } else { s.p0 - 4.0 });
    }
    // An empty side.
    (Place { side: third, pill: 0, item: 0 }, true, [10.0, width / 2.0, width - 10.0][third])
}

/// Take the widget at `from` and put it at `to`, as `drop_place` gave it.
pub fn shift(setup: &mut Setup, from: Place, to: Place, own_pill: bool) -> Option<Place> {
    let pill = setup.side(from.side).get(from.pill)?;
    let alone = pill.len() == 1;
    if from.item >= pill.len() || (own_pill && alone && from.side == to.side && (to.pill == from.pill || to.pill == from.pill + 1)) {
        return None;
    }
    let mut to = to;
    let w = setup.side_mut(from.side)[from.pill].remove(from.item);
    if !own_pill && (from.side, from.pill) == (to.side, to.pill) && to.item > from.item {
        to.item -= 1;
    }
    if alone {
        setup.side_mut(from.side).remove(from.pill);
        if from.side == to.side && to.pill > from.pill {
            to.pill -= 1;
        }
    }
    let pills = setup.side_mut(to.side);
    if own_pill || pills.is_empty() {
        to.pill = to.pill.min(pills.len());
        to.item = 0;
        pills.insert(to.pill, vec![w]);
    } else {
        to.pill = to.pill.min(pills.len() - 1);
        to.item = to.item.min(pills[to.pill].len());
        pills[to.pill].insert(to.item, w);
    }
    Some(to)
}

pub fn remove(setup: &mut Setup, at: Place) {
    let pills = setup.side_mut(at.side);
    if pills.get(at.pill).is_some_and(|p| at.item < p.len()) {
        pills[at.pill].remove(at.item);
        if pills[at.pill].is_empty() {
            pills.remove(at.pill);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let v = [("used", 39.84), ("total", 63.9), ("percent", 62.4)];
        assert_eq!(compose("{used:0.0}/{total:0} GB", &v), "39.8/64 GB");
        assert_eq!(compose("{percent}%", &v), "62%");
        assert_eq!(compose("{what:0} {", &v), "{what:0} {");
    }

    fn t(s: &str) -> Widget {
        Widget { text: s.into(), ..Widget::default() }
    }
    fn texts(p: &[Vec<Widget>]) -> Vec<String> {
        p.iter().map(|p| p.iter().map(|w| w.text.as_str()).collect()).collect()
    }
    fn at(side: usize, pill: usize, item: usize) -> Place {
        Place { side, pill, item }
    }

    #[test]
    fn moving_widgets() {
        let start = Setup { left: vec![vec![t("a")], vec![t("b"), t("c")]], center: vec![vec![t("d")]], ..Setup::default() };
        // Into another pill; the emptied one goes.
        let mut s = start.clone();
        assert_eq!(shift(&mut s, at(0, 0, 0), at(0, 1, 1), false), Some(at(0, 0, 1)));
        assert_eq!(texts(&s.left), ["bac"]);
        // Out of a pill, onto its own on an empty side.
        let mut s = start.clone();
        assert_eq!(shift(&mut s, at(0, 1, 1), at(2, 0, 0), true), Some(at(2, 0, 0)));
        assert_eq!((texts(&s.left), texts(&s.right)), (vec!["a".to_string(), "b".into()], vec!["c".to_string()]));
        // Along its own pill.
        let mut s = start.clone();
        assert_eq!(shift(&mut s, at(0, 1, 0), at(0, 1, 2), false), Some(at(0, 1, 1)));
        assert_eq!(texts(&s.left), ["a", "cb"]);
        // Dropped where it already is.
        let mut s = start.clone();
        assert_eq!(shift(&mut s, at(0, 0, 0), at(0, 1, 0), true), None);
        assert_eq!(s, start);
        remove(&mut s, at(1, 0, 0));
        assert!(s.center.is_empty());
    }

    #[test]
    fn dropping() {
        let s = |side, pill, item, x0, x1, p0, p1| Spot { at: at(side, pill, item), x0, x1, p0, p1 };
        let spots = [s(0, 0, 0, 18.0, 100.0, 6.0, 112.0), s(0, 1, 0, 132.0, 180.0, 120.0, 260.0), s(0, 1, 1, 192.0, 248.0, 120.0, 260.0), s(1, 0, 0, 900.0, 1000.0, 890.0, 1010.0)];
        assert_eq!(drop_place(&spots, 140.0, 1920.0, true).0, at(0, 1, 0));
        assert_eq!(drop_place(&spots, 240.0, 1920.0, true).0, at(0, 1, 2));
        assert_eq!(drop_place(&spots, 116.0, 1920.0, true), (at(0, 1, 0), true, 116.0));
        assert_eq!(drop_place(&spots, 1900.0, 1920.0, true).0, at(2, 0, 0));
        assert_eq!(drop_place(&spots, 1040.0, 1920.0, true).0, at(1, 1, 0));
    }
}
