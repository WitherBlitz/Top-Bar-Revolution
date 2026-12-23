//! Letters and icons, packed as they are first needed into one sheet the GPU samples from.
//! Windows draws the letters, so any installed font works and there is no font library to carry.

use crate::gfx::{Quad, ATLAS, GLYPH, ICON};
use crate::win::wide;
use std::collections::HashMap;
use windows_sys::Win32::Graphics::Gdi::*;

const BUILT_IN: &str = "JetBrains Mono";
/// Tried in turn for a letter the bar's font doesn't have.
const FALLBACKS: [&str; 6] = ["Segoe UI", "Segoe UI Symbol", "Microsoft YaHei UI", "Yu Gothic UI", "Malgun Gothic", "Nirmala UI"];
/// Widths are measured at this size, where rounding no longer matters.
const EM: i32 = 1000;

#[derive(Clone, Copy)]
struct Glyph {
    uv: [f32; 4],
    left: f32,
    top: f32,
}

pub struct Sheet {
    dc: HDC,
    faces: Vec<String>,
    fonts: HashMap<(usize, i32), HFONT>,
    /// The face a letter is drawn with, and its width at a size of 1.
    letters: HashMap<char, (usize, f32)>,
    caps: f32,
    glyphs: HashMap<(char, i32), Glyph>,
    icons: HashMap<String, Option<[f32; 4]>>,
    /// B, G, R, A, premultiplied.
    pixels: Vec<u8>,
    x: u32,
    y: u32,
    row: u32,
    changed: bool,
    /// Set when a full sheet started again, so quads made before that are wrong.
    pub restarted: bool,
}

const TURN: MAT2 = MAT2 { eM11: FIXED { fract: 0, value: 1 }, eM12: FIXED { fract: 0, value: 0 }, eM21: FIXED { fract: 0, value: 0 }, eM22: FIXED { fract: 0, value: 1 } };

impl Sheet {
    pub fn new(family: &str) -> Sheet {
        let bytes = include_bytes!("../assets/JetBrainsMono-Regular.ttf");
        let mut count = 0;
        // SAFETY: Windows copies the font, and a memory DC needs no window.
        let dc = unsafe {
            AddFontMemResourceEx(bytes.as_ptr() as *const _, bytes.len() as u32, std::ptr::null(), &mut count);
            CreateCompatibleDC(std::ptr::null_mut())
        };
        let mut s = Sheet {
            dc,
            faces: Vec::new(),
            fonts: HashMap::new(),
            letters: HashMap::new(),
            caps: 0.73,
            glyphs: HashMap::new(),
            icons: HashMap::new(),
            pixels: vec![0; (ATLAS.0 * ATLAS.1 * 4) as usize],
            x: 1,
            y: 1,
            row: 0,
            changed: true,
            restarted: false,
        };
        s.set_family(family);
        s
    }

    /// Use another font. One that isn't installed gives the built-in one.
    pub fn set_family(&mut self, family: &str) {
        let want = if family.is_empty() { BUILT_IN } else { family };
        if self.faces.first().is_some_and(|f| f == want) {
            return;
        }
        for f in self.fonts.drain() {
            // SAFETY: the DC no longer needs it once another font is selected.
            unsafe {
                SelectObject(self.dc, GetStockObject(SYSTEM_FONT));
                DeleteObject(f.1);
            }
        }
        self.letters.clear();
        self.faces = std::iter::once(want).chain(FALLBACKS).map(str::to_string).collect();
        self.pick(0, EM);
        let mut name = [0u16; 64];
        // SAFETY: the buffer's length is given.
        let n = unsafe { GetTextFaceW(self.dc, 64, name.as_mut_ptr()) }.max(1) as usize;
        if !String::from_utf16_lossy(&name[..n - 1]).eq_ignore_ascii_case(want) && want != BUILT_IN {
            self.fonts.remove(&(0, EM));
            self.faces[0] = BUILT_IN.to_string();
            self.pick(0, EM);
        }
        // SAFETY: GGO_METRICS writes only to `m`.
        self.caps = unsafe {
            let mut m: GLYPHMETRICS = std::mem::zeroed();
            match GetGlyphOutlineW(self.dc, 'H' as u32, GGO_METRICS | GGO_UNHINTED, &mut m, 0, std::ptr::null_mut(), &TURN) {
                u32::MAX => 0.73,
                _ => m.gmptGlyphOrigin.y as f32 / EM as f32,
            }
        };
        self.restart();
    }

    fn pick(&mut self, face: usize, size: i32) {
        let name = &self.faces[face];
        let dc = self.dc;
        // SAFETY: the name is terminated, and the font lives until `set_family` deletes it.
        unsafe {
            let font = *self.fonts.entry((face, size)).or_insert_with(|| {
                CreateFontW(-size, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, wide(name).as_ptr())
            });
            SelectObject(dc, font);
        }
    }

    /// The sheet, when something was added since it was last taken.
    pub fn take_changes(&mut self) -> Option<&[u8]> {
        std::mem::take(&mut self.changed).then_some(&self.pixels[..])
    }

    fn restart(&mut self) {
        self.glyphs.clear();
        self.icons.clear();
        self.pixels.fill(0);
        (self.x, self.y, self.row) = (1, 1, 0);
        self.restarted = true;
    }

    /// Room for a `w` by `h` picture. A full sheet starts again from empty.
    fn place(&mut self, w: u32, h: u32) -> (u32, u32) {
        if self.x + w + 1 > ATLAS.0 {
            self.x = 1;
            self.y += self.row + 1;
            self.row = 0;
        }
        if self.y + h + 1 > ATLAS.1 {
            self.restart();
        }
        let at = (self.x, self.y);
        self.x += w + 1;
        self.row = self.row.max(h);
        self.changed = true;
        at
    }

    fn letter(&mut self, ch: char) -> (usize, f32) {
        if let Some(l) = self.letters.get(&ch) {
            return *l;
        }
        let mut units = [0u16; 2];
        let one = ch.encode_utf16(&mut units).len() == 1;
        let mut found = (0, 0.6);
        for face in 0..if one { self.faces.len() } else { 0 } {
            self.pick(face, EM);
            let mut index = 0u16;
            let mut width = 0i32;
            // SAFETY: one letter in, one index and one width out.
            unsafe {
                GetGlyphIndicesW(self.dc, units.as_ptr(), 1, &mut index, GGI_MARK_NONEXISTING_GLYPHS);
                GetCharWidth32W(self.dc, ch as u32, ch as u32, &mut width);
            }
            if index != 0xFFFF {
                found = (face, width as f32 / EM as f32);
                break;
            }
        }
        self.letters.insert(ch, found);
        found
    }

    fn glyph(&mut self, ch: char, size: i32) -> Glyph {
        if let Some(g) = self.glyphs.get(&(ch, size)) {
            return *g;
        }
        let (face, _) = self.letter(ch);
        self.pick(face, size);
        let format = GGO_GRAY8_BITMAP | GGO_UNHINTED;
        // SAFETY: the first call gives the size the second one fills.
        let (m, cover) = unsafe {
            let mut m: GLYPHMETRICS = std::mem::zeroed();
            let need = GetGlyphOutlineW(self.dc, ch as u32, format, &mut m, 0, std::ptr::null_mut(), &TURN);
            let mut cover = vec![0u8; if need == u32::MAX { 0 } else { need as usize }];
            if !cover.is_empty() {
                GetGlyphOutlineW(self.dc, ch as u32, format, &mut m, cover.len() as u32, cover.as_mut_ptr() as *mut _, &TURN);
            }
            (m, cover)
        };
        let (w, h) = if cover.is_empty() { (0, 0) } else { (m.gmBlackBoxX, m.gmBlackBoxY) };
        let (x, y) = self.place(w, h);
        let stride = w.div_ceil(4) * 4;
        for row in 0..h {
            for col in 0..w {
                let at = (((y + row) * ATLAS.0 + x + col) * 4) as usize;
                let level = cover.get((row * stride + col) as usize).copied().unwrap_or(0) as u32; // 0 to 64
                self.pixels[at..at + 4].fill((level * 255 / 64) as u8);
            }
        }
        let g = Glyph { uv: [x as f32, y as f32, w as f32, h as f32], left: m.gmptGlyphOrigin.x as f32, top: m.gmptGlyphOrigin.y as f32 };
        self.glyphs.insert((ch, size), g);
        g
    }

    pub fn width(&mut self, text: &str, px: f32) -> f32 {
        text.chars().map(|c| self.letter(c).1).sum::<f32>() * px
    }

    /// Draw `text` with its capitals centred on `mid`. Returns where it ends.
    pub fn text(&mut self, out: &mut Vec<Quad>, text: &str, x: f32, mid: f32, px: f32, color: u32) -> f32 {
        let base = (mid + px * self.caps * 0.5).round();
        let mut pen = x;
        for ch in text.chars() {
            let g = self.glyph(ch, px.round() as i32);
            if g.uv[2] > 0.0 {
                out.push(Quad { rect: [(pen + g.left).round(), base - g.top, g.uv[2], g.uv[3]], uv: g.uv, fill: color, kind: GLYPH, ..Quad::default() });
            }
            pen += self.letter(ch).1 * px;
        }
        pen
    }

    pub fn has_icon(&self, key: &str, size: f32) -> bool {
        self.icons.contains_key(&format!("{key}@{}", size.round() as u32))
    }

    /// Draw an icon `size` pixels square. `load` gives its premultiplied BGRA pixels the first time.
    pub fn icon(&mut self, out: &mut Vec<Quad>, key: &str, x: f32, y: f32, size: f32, alpha: f32, load: impl FnOnce(u32) -> Option<Vec<u8>>) -> bool {
        let side = size.round() as u32;
        let name = format!("{key}@{side}");
        if !self.icons.contains_key(&name) {
            let uv = load(side).filter(|px| px.len() == (side * side * 4) as usize).map(|px| {
                let (ax, ay) = self.place(side, side);
                for row in 0..side {
                    let to = (((ay + row) * ATLAS.0 + ax) * 4) as usize;
                    let from = (row * side * 4) as usize;
                    self.pixels[to..to + (side * 4) as usize].copy_from_slice(&px[from..from + (side * 4) as usize]);
                }
                [ax as f32, ay as f32, side as f32, side as f32]
            });
            self.icons.insert(name.clone(), uv);
        }
        let Some(uv) = self.icons[&name] else { return false };
        out.push(Quad { rect: [x.round(), y.round(), side as f32, side as f32], uv, fill: ((alpha * 255.0) as u32) << 24, kind: ICON, ..Quad::default() });
        true
    }
}
