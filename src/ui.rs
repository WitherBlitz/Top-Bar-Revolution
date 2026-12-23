//! A few drawing helpers that also answer "was this clicked?". Panels are plain functions that draw
//! themselves from scratch, only when something happened.
//!
//! Everything here is in unscaled pixels; `Ui::s` turns them into the screen's.

use crate::gfx::Quad;
use crate::text::Sheet;

pub type Rect = [f32; 4];

pub fn fade(color: u32, by: f32) -> u32 {
    let a = ((color >> 24) as f32 * by).round().clamp(0.0, 255.0) as u32;
    color & 0xFFFFFF | a << 24
}

pub fn inside(r: Rect, x: f32, y: f32) -> bool {
    x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]
}

/// The colours of panels.
#[derive(Clone, Copy)]
pub struct Ink {
    pub text: u32,
    pub back: u32,
    pub card: u32,
    pub edge: u32,
}

/// What the mouse and keyboard did since the last drawing.
#[derive(Default, Clone)]
pub struct Input {
    pub x: f32,
    pub y: f32,
    /// Where the button went down, while it is down or just came up.
    pub from: Option<(f32, f32)>,
    pub click: bool,
    pub wheel: f32,
    /// Letters typed.
    pub typed: String,
    /// Other keys pressed, by their Windows code.
    pub keys: Vec<u16>,
}

/// The text box being typed in, and where in it.
#[derive(Default)]
pub struct Focus {
    pub id: &'static str,
    pub caret: usize,
}

pub struct Ui<'a> {
    pub q: Vec<Quad>,
    pub sheet: &'a mut Sheet,
    pub s: f32,
    pub ink: Ink,
    pub input: Input,
    pub focus: &'a mut Focus,
    /// The mouse is over something to click.
    pub hand: bool,
    /// Something was clicked or typed that may change what was already drawn.
    pub again: bool,
}

impl Ui<'_> {
    pub fn shape(&mut self, r: Rect, fill: u32, radius: f32, edge: u32) {
        let s = self.s;
        let (x, y) = ((r[0] * s).round(), (r[1] * s).round());
        let rect = [x, y, ((r[0] + r[2]) * s).round() - x, ((r[1] + r[3]) * s).round() - y];
        self.q.push(Quad { rect, fill, edge, radius: radius * s, border: if edge == 0 { 0.0 } else { s.round().max(1.0) }, ..Quad::default() });
    }

    pub fn fill(&mut self, r: Rect, color: u32, radius: f32) {
        self.shape(r, color, radius, 0);
    }

    pub fn width(&mut self, text: &str, px: f32) -> f32 {
        self.sheet.width(text, px * self.s) / self.s
    }

    /// Text with its capitals centred on `mid`. Returns where it ends.
    pub fn text(&mut self, text: &str, x: f32, mid: f32, px: f32, color: u32) -> f32 {
        self.sheet.text(&mut self.q, text, x * self.s, mid * self.s, px * self.s, color) / self.s
    }

    /// Text cut short with "…" to fit `most`.
    pub fn text_in(&mut self, text: &str, x: f32, mid: f32, px: f32, color: u32, most: f32) -> f32 {
        if self.width(text, px) <= most {
            return self.text(text, x, mid, px, color);
        }
        let mut end = text.len();
        while end > 0 && self.width(&text[..end], px) + self.width("…", px) > most {
            end = text[..end].char_indices().next_back().map_or(0, |c| c.0);
        }
        let short = format!("{}…", text[..end].trim_end());
        self.text(&short, x, mid, px, color)
    }

    pub fn centred(&mut self, text: &str, x: f32, mid: f32, px: f32, color: u32) {
        let w = self.width(text, px);
        self.text(text, x - w / 2.0, mid, px, color);
    }

    pub fn right(&mut self, text: &str, x: f32, mid: f32, px: f32, color: u32) {
        let w = self.width(text, px);
        self.text(text, x - w, mid, px, color);
    }

    pub fn icon(&mut self, path: &str, x: f32, y: f32, side: f32, alpha: f32) -> bool {
        let s = self.s;
        self.sheet.icon(&mut self.q, path, x * s, y * s, side * s, alpha, |px| crate::win::icon(path, px))
    }

    pub fn dim(&self, by: f32) -> u32 {
        fade(self.ink.text, by)
    }

    pub fn over(&self, r: Rect) -> bool {
        inside(r, self.input.x, self.input.y)
    }

    pub fn clicked(&mut self, r: Rect) -> bool {
        self.hand |= self.over(r);
        let yes = self.input.click && self.over(r) && self.input.from.is_some_and(|(x, y)| inside(r, x, y));
        self.again |= yes;
        yes
    }

    pub fn panel(&mut self, w: f32, h: f32, radius: f32) {
        let ink = self.ink;
        self.shape([0.0, 0.0, w, h], ink.back, radius, ink.edge);
    }

    pub fn card(&mut self, r: Rect) {
        let c = self.ink.card;
        self.fill(r, c, 10.0);
    }

    pub fn caption(&mut self, text: &str, x: f32, mid: f32) {
        let c = self.dim(0.55);
        self.text(text, x, mid, 10.0, c);
    }

    /// A button as wide as `r`. `on` draws it filled in.
    pub fn button(&mut self, r: Rect, label: &str, on: bool) -> bool {
        let lit = self.over(r);
        let (back, front) = if on { (self.dim(if lit { 1.0 } else { 0.9 }), self.ink.back | 0xFF000000) } else { (self.dim(if lit { 0.2 } else { 0.1 }), self.dim(1.0)) };
        self.fill(r, back, 9.0);
        self.centred(label, r[0] + r[2] / 2.0, r[1] + r[3] / 2.0, 12.0, front);
        self.clicked(r)
    }

    /// Buttons side by side, one of them on. Returns the one clicked, and where the row ends.
    pub fn choice(&mut self, x: f32, y: f32, options: &[&str], on: Option<usize>) -> (Option<usize>, f32) {
        let mut at = x;
        let mut hit = None;
        for (i, o) in options.iter().enumerate() {
            let w = self.width(o, 12.0) + 20.0;
            if self.button([at, y, w, 24.0], o, on == Some(i)) {
                hit = Some(i);
            }
            at += w + 6.0;
        }
        (hit, at - 6.0)
    }

    /// A switch with its words on the right. Returns whether it was flipped.
    pub fn switch(&mut self, x: f32, y: f32, label: &str, on: &mut bool) -> bool {
        let end = x + 42.0 + self.width(label, 12.0);
        let hit = self.clicked([x, y, end - x, 22.0]);
        if hit {
            *on = !*on;
        }
        let (track, knob) = if *on { (self.dim(0.9), self.ink.back | 0xFF000000) } else { (self.dim(0.18), self.dim(0.8)) };
        self.fill([x, y + 2.0, 32.0, 18.0], track, 9.0);
        self.fill([x + if *on { 16.0 } else { 2.0 }, y + 4.0, 14.0, 14.0], knob, 7.0);
        let c = self.dim(0.92);
        self.text(label, x + 42.0, y + 11.0, 12.0, c);
        hit
    }

    /// A line of text to type in. Returns whether it changed.
    pub fn field(&mut self, id: &'static str, r: Rect, hint: &str, value: &mut String) -> bool {
        if self.clicked(r) {
            *self.focus = Focus { id, caret: value.len() };
        }
        let on = self.focus.id == id;
        let mut changed = false;
        if on {
            let at = &mut self.focus.caret;
            *at = (*at).min(value.len());
            while !value.is_char_boundary(*at) {
                *at -= 1;
            }
            let typed = std::mem::take(&mut self.input.typed);
            if !typed.is_empty() && value.len() + typed.len() <= 300 {
                value.insert_str(*at, &typed);
                *at += typed.len();
                changed = true;
            }
            let back = |v: &str, at: usize| v[..at].char_indices().next_back().map_or(0, |c| c.0);
            let next = |v: &str, at: usize| v[at..].chars().next().map_or(at, |c| at + c.len_utf8());
            for k in std::mem::take(&mut self.input.keys) {
                match k {
                    0x08 if *at > 0 => {
                        *at = back(value, *at);
                        value.remove(*at);
                        changed = true;
                    }
                    0x2E if *at < value.len() => {
                        value.remove(*at);
                        changed = true;
                    }
                    0x25 => *at = back(value, *at),
                    0x27 => *at = next(value, *at),
                    0x24 => *at = 0,
                    0x23 => *at = value.len(),
                    0x0D => self.focus.id = "",
                    _ => {}
                }
            }
            self.again |= changed;
        }
        let edge = self.dim(if on { 0.6 } else { 0.18 });
        let back = self.dim(0.06);
        self.shape(r, back, 8.0, edge);
        let mid = r[1] + r[3] / 2.0;
        if value.is_empty() && !on {
            let c = self.dim(0.4);
            self.text_in(hint, r[0] + 10.0, mid, 12.0, c, r[2] - 20.0);
        }
        // Keep the caret in sight by dropping letters from the front.
        let caret = if on { self.focus.caret.min(value.len()) } else { 0 };
        let mut first = 0;
        while self.width(&value[first..caret.max(first)], 12.0) > r[2] - 24.0 {
            first += value[first..].chars().next().map_or(1, char::len_utf8);
        }
        let shown = value[first..].to_string();
        let c = self.dim(1.0);
        self.text_in(&shown, r[0] + 10.0, mid, 12.0, c, r[2] - 18.0);
        if on {
            let x = r[0] + 10.0 + self.width(&value[first..caret], 12.0);
            self.fill([x, mid - 7.0, 1.0, 14.0], c, 0.0);
        }
        changed
    }
}
