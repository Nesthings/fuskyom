//! Renderizador de terminal → RGB (fontdue) + postproceso CRT sobre CPU
//! (curvatura, scanlines, fósforo/bloom, aberración cromática, ruido, viñeta).

use fontdue::{Font, FontSettings};
use std::collections::HashMap;
use vt100::{Color as VColor, Screen};

const FONT_REG: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../assets/DejaVuSansMono-Bold.ttf");
const FONT_FALLBACK: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");

#[derive(Clone, Copy)]
pub struct CrtParams {
    pub enabled: bool,
    pub curvature: f32,
    pub scanlines: f32,
    pub glow: f32,
    pub chroma: f32,
    pub noise: f32,
    pub flicker: f32,
    pub vignette: f32,
    pub persistence: f32,
    pub tint_strength: f32,
    pub tint: [f32; 3],
    pub brightness: f32,
}

impl Default for CrtParams {
    fn default() -> Self {
        Self {
            enabled: true,
            curvature: 0.10,
            scanlines: 0.55,
            glow: 0.55,
            chroma: 0.0018,
            noise: 0.035,
            flicker: 0.012,
            vignette: 0.35,
            persistence: 0.35,
            tint_strength: 0.55,
            tint: [1.0, 0.62, 0.26], // ámbar P3
            brightness: 1.15,
        }
    }
}

/// Estilos visuales al estilo cool-retro-term. El orden debe coincidir con
/// `CRT_STYLES` en `fuskyom/src/config.rs`.
pub const STYLE_NAMES: [&str; 9] = [
    "IBM 3278",
    "Apple II",
    "Commodore 64",
    "IBM 5151",
    "Macintosh",
    "DEC VT100",
    "Trinitron",
    "Futuristic",
    "Off (no CRT)",
];

pub fn style_index(name: &str) -> Option<usize> {
    let n = name.trim().to_ascii_lowercase();
    if let Ok(i) = n.parse::<usize>() {
        return if i < STYLE_NAMES.len() { Some(i) } else { None };
    }
    STYLE_NAMES
        .iter()
        .position(|s| s.to_ascii_lowercase().contains(&n) || n.contains(&s.to_ascii_lowercase()))
}

impl CrtParams {
    /// Aplica un preset completo (parámetros de la pantalla, no el tema de la app).
    pub fn apply_style(&mut self, idx: usize) {
        let mut p = CrtParams {
            enabled: true,
            curvature: 0.10,
            scanlines: 0.55,
            glow: 0.55,
            chroma: 0.0018,
            noise: 0.035,
            flicker: 0.012,
            vignette: 0.35,
            persistence: 0.35,
            tint_strength: 0.55,
            tint: [1.0, 0.62, 0.26],
            brightness: 1.15,
        };
        match idx.min(STYLE_NAMES.len() - 1) {
            0 => {} // IBM 3278: ámbar P3, base
            1 => {
                // Apple II: verde monocromo muy brillante
                p.curvature = 0.13;
                p.scanlines = 0.50;
                p.glow = 0.68;
                p.chroma = 0.0016;
                p.noise = 0.050;
                p.flicker = 0.020;
                p.vignette = 0.45;
                p.persistence = 0.45;
                p.tint = [0.35, 1.0, 0.45];
                p.tint_strength = 0.82;
                p.brightness = 1.22;
            }
            2 => {
                // Commodore 64: azul lavanda
                p.curvature = 0.11;
                p.scanlines = 0.45;
                p.glow = 0.55;
                p.chroma = 0.0022;
                p.noise = 0.040;
                p.flicker = 0.015;
                p.vignette = 0.40;
                p.persistence = 0.40;
                p.tint = [0.50, 0.60, 1.0];
                p.tint_strength = 0.62;
                p.brightness = 1.18;
            }
            3 => {
                // IBM 5151: verde de alto contraste
                p.curvature = 0.08;
                p.scanlines = 0.62;
                p.glow = 0.60;
                p.chroma = 0.0014;
                p.noise = 0.030;
                p.flicker = 0.010;
                p.vignette = 0.32;
                p.persistence = 0.30;
                p.tint = [0.42, 1.0, 0.55];
                p.tint_strength = 0.82;
                p.brightness = 1.25;
            }
            4 => {
                // Macintosh: blanco/gris, poco glow
                p.curvature = 0.06;
                p.scanlines = 0.35;
                p.glow = 0.32;
                p.chroma = 0.0008;
                p.noise = 0.020;
                p.flicker = 0.006;
                p.vignette = 0.25;
                p.persistence = 0.25;
                p.tint = [0.92, 0.95, 1.0];
                p.tint_strength = 0.50;
                p.brightness = 1.06;
            }
            5 => {
                // DEC VT100: verde suave
                p.curvature = 0.07;
                p.scanlines = 0.50;
                p.glow = 0.45;
                p.chroma = 0.0012;
                p.noise = 0.025;
                p.flicker = 0.008;
                p.vignette = 0.30;
                p.persistence = 0.30;
                p.tint = [0.70, 1.0, 0.80];
                p.tint_strength = 0.45;
                p.brightness = 1.12;
            }
            6 => {
                // Trinitron: color real, curvatura baja
                p.curvature = 0.05;
                p.scanlines = 0.55;
                p.glow = 0.40;
                p.chroma = 0.0014;
                p.noise = 0.020;
                p.flicker = 0.006;
                p.vignette = 0.28;
                p.persistence = 0.22;
                p.tint = [1.0, 1.0, 1.0];
                p.tint_strength = 0.0;
                p.brightness = 1.08;
            }
            7 => {
                // Futuristic: cian, mucho glow y curvatura
                p.curvature = 0.16;
                p.scanlines = 0.60;
                p.glow = 0.90;
                p.chroma = 0.0028;
                p.noise = 0.055;
                p.flicker = 0.022;
                p.vignette = 0.50;
                p.persistence = 0.50;
                p.tint = [0.58, 0.90, 1.0];
                p.tint_strength = 0.40;
                p.brightness = 1.18;
            }
            8 => {
                p.enabled = false;
            }
            _ => {}
        }
        *self = p;
    }

    pub fn set_phosphor(&mut self, name: &str) {
        match name {
            "green" => {
                self.tint = [0.32, 1.0, 0.55];
                self.tint_strength = 0.6;
            }
            "white" => {
                self.tint = [0.86, 0.92, 1.0];
                self.tint_strength = 0.35;
            }
            "color" => {
                self.tint = [1.0, 1.0, 1.0];
                self.tint_strength = 0.0;
            }
            _ => {
                self.tint = [1.0, 0.62, 0.26];
                self.tint_strength = 0.55;
            }
        }
    }
}

struct Glyph {
    w: usize,
    h: usize,
    xmin: i32,
    ymin: i32,
    bmp: Vec<u8>,
}

pub struct TermRenderer {
    font_reg: Font,
    font_bold: Font,
    font_fallback: Font,
    pub px: usize,
    pub cw: usize,
    pub ch: usize,
    ascent: f32,
    cache: HashMap<(char, bool), Glyph>,
    pub w: usize,
    pub h: usize,
    frame: Vec<u8>, // RGB
    glow_small: Vec<f32>,
    gw: usize,
    gh: usize,
    prev: Vec<f32>, // persistencia fósforo (RGB float)
    persist_size: (usize, usize),
}

/// Sustituye emojis/símbolos ausentes en DejaVu por glifos que sí existen.
fn substitute_glyph(ch: char) -> char {
    match ch {
        '📁' | '📂' | '🗁' | '🗀' => '▣',
        '🎵' | '🎶' | '🎼' | '🎧' | '♫' | '♩' | '♬' => '♪',
        '✔' | '✅' => '✓',
        '❌' | '✖' => '✗',
        '⭐' => '★',
        '❤' => '♥',
        _ => ch,
    }
}

fn color_from_vt(c: VColor, default: [u8; 3]) -> [u8; 3] {
    match c {
        VColor::Default => default,
        VColor::Rgb(r, g, b) => [r, g, b],
        VColor::Idx(i) => {
            let i = i as usize;
            const BASE16: [[u8; 3]; 16] = [
                [0, 0, 0],
                [205, 49, 49],
                [13, 188, 121],
                [229, 229, 16],
                [36, 114, 200],
                [188, 63, 188],
                [17, 168, 205],
                [229, 229, 229],
                [102, 102, 102],
                [241, 76, 76],
                [35, 209, 139],
                [245, 245, 67],
                [59, 142, 234],
                [214, 112, 214],
                [41, 184, 219],
                [255, 255, 255],
            ];
            if i < 16 {
                BASE16[i]
            } else if i < 232 {
                let i = i - 16;
                let lv = [0u8, 95, 135, 175, 215, 255];
                [lv[i / 36], lv[(i / 6) % 6], lv[i % 6]]
            } else {
                let v = (8 + 10 * (i - 232)) as u8;
                [v, v, v]
            }
        }
    }
}

impl TermRenderer {
    pub fn new(px: usize) -> Self {
        let font_reg = Font::from_bytes(FONT_REG, FontSettings::default()).expect("font");
        let font_bold = Font::from_bytes(FONT_BOLD, FontSettings::default()).expect("font bold");
        let font_fallback =
            Font::from_bytes(FONT_FALLBACK, FontSettings::default()).expect("font fallback");
        let m = font_reg.metrics('M', px as f32);
        let cw = (m.advance_width.round() as usize).max(4);
        let lm = font_reg
            .horizontal_line_metrics(px as f32)
            .expect("line metrics");
        let ascent = lm.ascent;
        let ch = ((lm.ascent - lm.descent + lm.line_gap).round() as usize).max(6);
        Self {
            font_reg,
            font_bold,
            font_fallback,
            px,
            cw,
            ch,
            ascent,
            cache: HashMap::new(),
            w: 0,
            h: 0,
            frame: Vec::new(),
            glow_small: Vec::new(),
            gw: 0,
            gh: 0,
            prev: Vec::new(),
            persist_size: (0, 0),
        }
    }

    fn glyph(&mut self, ch: char, bold: bool) -> &Glyph {
        let key = (ch, bold);
        if !self.cache.contains_key(&key) {
            let (m, bmp) = {
                let font = if bold && self.font_bold.has_glyph(ch) {
                    &self.font_bold
                } else if self.font_reg.has_glyph(ch) {
                    &self.font_reg
                } else {
                    &self.font_fallback
                };
                font.rasterize(ch, self.px as f32)
            };
            self.cache.insert(
                key,
                Glyph {
                    w: m.width,
                    h: m.height,
                    xmin: m.xmin,
                    ymin: m.ymin,
                    bmp,
                },
            );
        }
        &self.cache[&key]
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if self.w != w || self.h != h {
            self.w = w;
            self.h = h;
            self.frame.resize(w * h * 3, 0);
            self.prev.clear();
            self.persist_size = (0, 0);
        }
    }

    /// Pinta la pantalla vt100 en self.frame (RGB).
    pub fn render_screen(&mut self, scr: &Screen, cols: u16, rows: u16) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 {
            return;
        }
        let bg_default = [9u8, 11, 14];
        let fg_default = [222u8, 218, 206];
        self.frame.fill(0);
        // fondo global
        for p in self.frame.chunks_exact_mut(3) {
            p[0] = bg_default[0];
            p[1] = bg_default[1];
            p[2] = bg_default[2];
        }
        let cw = self.cw as i32;
        let ch_px = self.ch as i32;

        for row in 0..rows.min(scr.size().0) {
            for col in 0..cols.min(scr.size().1) {
                let Some(cell) = scr.cell(row, col) else {
                    continue;
                };
                let mut fg = color_from_vt(cell.fgcolor(), fg_default);
                let mut bg = color_from_vt(cell.bgcolor(), bg_default);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let x0 = col as i32 * cw;
                let y0 = row as i32 * ch_px;
                let cell_w_cells = if cell.is_wide() { 2 } else { 1 };
                let x1 = (x0 + cw * cell_w_cells).min(w as i32);
                let y1 = (y0 + ch_px).min(h as i32);
                if bg != bg_default {
                    for y in y0.max(0)..y1 {
                        let base = (y as usize * w) * 3;
                        for x in x0.max(0)..x1 {
                            let idx = base + x as usize * 3;
                            self.frame[idx] = bg[0];
                            self.frame[idx + 1] = bg[1];
                            self.frame[idx + 2] = bg[2];
                        }
                    }
                }
                if cell.is_wide_continuation() {
                    continue;
                }
                let text = cell.contents();
                if text.is_empty() {
                    continue;
                }
                let bold = cell.bold();
                for (i, ch) in text.chars().enumerate() {
                    if ch == ' ' || ch.is_control() {
                        continue;
                    }
                    // Los emojis (📁 🎵) no están en DejaVu: se sustituyen por
                    // glifos equivalentes para no perder los iconos.
                    let ch = substitute_glyph(ch);
                    // Sin glifo en ninguna fuente: hueco en vez de cuadro .notdef.
                    let in_primary = if bold {
                        self.font_bold.has_glyph(ch)
                    } else {
                        self.font_reg.has_glyph(ch)
                    };
                    if !in_primary && !self.font_fallback.has_glyph(ch) {
                        continue;
                    }
                    let gx = x0 + i as i32 * cw;
                    // baseline dentro de la celda
                    let baseline =
                        y0 as f32 + self.ascent + (ch_px as f32 - self.ascent * 1.0 - 2.0) * 0.0;
                    let (_gw, _gh, xmin, ymin, gbmp) = {
                        let g = self.glyph(ch, bold);
                        (g.w, g.h, g.xmin, g.ymin, g.bmp.clone())
                    };
                    // fontdue: ymin = distancia de la base a la parte inferior del bitmap
                    let gy = baseline - (ymin + _gh as i32) as f32;
                    let dx = gx + xmin;
                    let dy = gy.round() as i32;
                    for by in 0.._gh as i32 {
                        let y = dy + by;
                        if y < 0 || y >= h as i32 {
                            continue;
                        }
                        let src_base = by as usize * _gw;
                        let dst_base = (y as usize * w) * 3;
                        for bx in 0.._gw as i32 {
                            let x = dx + bx;
                            if x < 0 || x >= w as i32 {
                                continue;
                            }
                            let a = gbmp[src_base + bx as usize];
                            if a == 0 {
                                continue;
                            }
                            let idx = dst_base + x as usize * 3;
                            let inv = 255 - a as u32;
                            self.frame[idx] = ((fg[0] as u32 * a as u32
                                + self.frame[idx] as u32 * inv)
                                / 255) as u8;
                            self.frame[idx + 1] = ((fg[1] as u32 * a as u32
                                + self.frame[idx + 1] as u32 * inv)
                                / 255) as u8;
                            self.frame[idx + 2] = ((fg[2] as u32 * a as u32
                                + self.frame[idx + 2] as u32 * inv)
                                / 255) as u8;
                        }
                    }
                }
                if cell.underline() {
                    let y = (y0 + ch_px - 2).clamp(0, h as i32 - 1) as usize;
                    for x in x0.max(0)..x1 {
                        let idx = (y * w + x as usize) * 3;
                        self.frame[idx] = fg[0];
                        self.frame[idx + 1] = fg[1];
                        self.frame[idx + 2] = fg[2];
                    }
                }
            }
        }
        // cursor
        if !scr.hide_cursor() {
            let (crow, ccol) = scr.cursor_position();
            let x0 = ccol as i32 * cw;
            let y0 = crow as i32 * ch_px;
            let x1 = (x0 + cw).min(w as i32);
            let y1 = (y0 + ch_px).min(h as i32);
            for y in y0.max(0)..y1 {
                for x in x0.max(0)..x1 {
                    let idx = (y as usize * w + x as usize) * 3;
                    let inv = |v: u8| 255 - v;
                    self.frame[idx] = inv(self.frame[idx]);
                    self.frame[idx + 1] = inv(self.frame[idx + 1]);
                    self.frame[idx + 2] = inv(self.frame[idx + 2]);
                }
            }
        }
    }

    fn sample(frame: &[u8], w: usize, h: usize, fx: f32, fy: f32, channel: usize) -> f32 {
        let x = fx.clamp(0.0, (w - 1) as f32);
        let y = fy.clamp(0.0, (h - 1) as f32);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = x - x0 as f32;
        let ty = y - y0 as f32;
        let p00 = frame[(y0 * w + x0) * 3 + channel] as f32;
        let p10 = frame[(y0 * w + x1) * 3 + channel] as f32;
        let p01 = frame[(y1 * w + x0) * 3 + channel] as f32;
        let p11 = frame[(y1 * w + x1) * 3 + channel] as f32;
        let a = p00 + (p10 - p00) * tx;
        let b = p01 + (p11 - p01) * tx;
        a + (b - a) * ty
    }

    fn build_glow(&mut self) {
        let w = self.w;
        let h = self.h;
        let gw = (w / 4).max(1);
        let gh = (h / 4).max(1);
        self.gw = gw;
        self.gh = gh;
        self.glow_small.clear();
        self.glow_small.resize(gw * gh * 3, 0.0);
        for y in 0..gh {
            for x in 0..gw {
                let mut acc = [0.0f32; 3];
                let mut n = 0.0f32;
                for dy in 0..4 {
                    for dx in 0..4 {
                        let sx = (x * 4 + dx).min(w - 1);
                        let sy = (y * 4 + dy).min(h - 1);
                        let idx = (sy * w + sx) * 3;
                        acc[0] += self.frame[idx] as f32;
                        acc[1] += self.frame[idx + 1] as f32;
                        acc[2] += self.frame[idx + 2] as f32;
                        n += 1.0;
                    }
                }
                for c in 0..3 {
                    self.glow_small[(y * gw + x) * 3 + c] = acc[c] / n / 255.0;
                }
            }
        }
        // blur 3x3 x2
        let mut tmp = self.glow_small.clone();
        for _ in 0..2 {
            for y in 0..gh {
                for x in 0..gw {
                    let mut acc = [0.0f32; 3];
                    let mut n = 0.0;
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            let sx = (x as i32 + dx).clamp(0, gw as i32 - 1) as usize;
                            let sy = (y as i32 + dy).clamp(0, gh as i32 - 1) as usize;
                            for c in 0..3 {
                                acc[c] += self.glow_small[(sy * gw + sx) * 3 + c];
                            }
                            n += 1.0;
                        }
                    }
                    for c in 0..3 {
                        tmp[(y * gw + x) * 3 + c] = acc[c] / n;
                    }
                }
            }
            std::mem::swap(&mut self.glow_small, &mut tmp);
        }
    }

    fn sample_glow(&self, fx: f32, fy: f32, c: usize) -> f32 {
        if self.gw == 0 || self.gh == 0 {
            return 0.0;
        }
        let (w, h) = (self.gw, self.gh);
        let x = fx.clamp(0.0, (w - 1) as f32);
        let y = fy.clamp(0.0, (h - 1) as f32);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = x - x0 as f32;
        let ty = y - y0 as f32;
        let g = &self.glow_small;
        let p00 = g[(y0 * w + x0) * 3 + c];
        let p10 = g[(y0 * w + x1) * 3 + c];
        let p01 = g[(y1 * w + x0) * 3 + c];
        let p11 = g[(y1 * w + x1) * 3 + c];
        let a = p00 + (p10 - p00) * tx;
        let b = p01 + (p11 - p01) * tx;
        a + (b - a) * ty
    }

    fn sample_glow_near(&self, fx: f32, fy: f32, c: usize) -> f32 {
        if self.gw == 0 || self.gh == 0 {
            return 0.0;
        }
        let x = fx.clamp(0.0, (self.gw - 1) as f32) as usize;
        let y = fy.clamp(0.0, (self.gh - 1) as f32) as usize;
        self.glow_small[(y * self.gw + x) * 3 + c]
    }

    /// Aplica CRT y devuelve RGBA buffer.
    pub fn apply_crt(&mut self, p: &CrtParams, time: f32, out: &mut Vec<u8>) {
        let (w, h) = (self.w, self.h);
        out.clear();
        out.resize(w * h * 4, 0);
        if w == 0 || h == 0 {
            return;
        }
        if !p.enabled {
            for i in 0..w * h {
                out[i * 4] = self.frame[i * 3];
                out[i * 4 + 1] = self.frame[i * 3 + 1];
                out[i * 4 + 2] = self.frame[i * 3 + 2];
                out[i * 4 + 3] = 255;
            }
            return;
        }
        self.build_glow();
        if self.persist_size != (w, h) {
            self.prev.clear();
            self.prev.resize(w * h * 3, 0.0);
            self.persist_size = (w, h);
        }
        let cxp = (w as f32 - 1.0) * 0.5;
        let cyp = (h as f32 - 1.0) * 0.5;
        // Scanline precomputada por fila (periodo 2 px de salida).
        let mut scan = vec![0.0f32; h];
        for (y, v) in scan.iter_mut().enumerate() {
            let c = (y as f32 * std::f32::consts::PI).cos();
            *v = 1.0 - p.scanlines * (0.5 - 0.5 * c);
        }
        let flick = 1.0 + p.flicker * (time * 47.0).sin();
        let ca = p.chroma;
        let nthreads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8)
            .min(h);
        let rows_per = (h + nthreads - 1) / nthreads;
        let out_stride = rows_per * w * 4;
        let prev_stride = rows_per * w * 3;
        let frame: &[u8] = &self.frame;
        let glow = &self.glow_small;
        let gw = self.gw;
        let gh = self.gh;
        // Referencias ligeras para los hilos.
        let glow_near = |fx: f32, fy: f32, c: usize| -> f32 {
            if gw == 0 || gh == 0 {
                return 0.0;
            }
            let x = fx.clamp(0.0, (gw - 1) as f32) as usize;
            let y = fy.clamp(0.0, (gh - 1) as f32) as usize;
            glow[(y * gw + x) * 3 + c]
        };
        std::thread::scope(|scope| {
            let mut y0 = 0usize;
            for (ti, (out_chunk, prev_chunk)) in out
                .chunks_mut(out_stride)
                .zip(self.prev.chunks_mut(prev_stride))
                .enumerate()
            {
                let rows = out_chunk.len() / (w * 4);
                let y_start = y0;
                y0 += rows;
                let scan_slice = &scan[y_start..y_start + rows];
                scope.spawn(move || {
                    for ry in 0..rows {
                        let y = y_start + ry;
                        let sl = scan_slice[ry];
                        let mut rng = ((time * 1000.0) as u32)
                            .wrapping_add(y as u32 * 7919)
                            .wrapping_add(ti as u32 * 104729)
                            ^ 0x9e3779b9;
                        for x in 0..w {
                            let u = (x as f32 - cxp) / cxp;
                            let v = (y as f32 - cyp) / cyp;
                            let r2 = u * u + v * v;
                            let f = 1.0 + p.curvature * r2;
                            let sx = u * f * cxp + cxp;
                            let sy = v * f * cyp + cyp;
                            let (mut cr, mut cg, mut cb) = (0.0f32, 0.0f32, 0.0f32);
                            if sx >= 0.0
                                && sx <= (w - 1) as f32
                                && sy >= 0.0
                                && sy <= (h - 1) as f32
                            {
                                let dx = sx - cxp;
                                let dy = sy - cyp;
                                let r = Self::sample(
                                    frame,
                                    w,
                                    h,
                                    cxp + dx * (1.0 + ca),
                                    cyp + dy * (1.0 + ca),
                                    0,
                                );
                                let g = Self::sample(frame, w, h, sx, sy, 1);
                                let b = Self::sample(
                                    frame,
                                    w,
                                    h,
                                    cxp + dx * (1.0 - ca),
                                    cyp + dy * (1.0 - ca),
                                    2,
                                );
                                cr = r / 255.0;
                                cg = g / 255.0;
                                cb = b / 255.0;
                                cr *= sl;
                                cg *= sl;
                                cb *= sl;
                                let gx = sx / 4.0;
                                let gy = sy / 4.0;
                                cr += glow_near(gx, gy, 0) * p.glow;
                                cg += glow_near(gx, gy, 1) * p.glow;
                                cb += glow_near(gx, gy, 2) * p.glow;
                            }
                            let lum = 0.299 * cr + 0.587 * cg + 0.114 * cb;
                            cr = cr * (1.0 - p.tint_strength) + lum * p.tint[0] * p.tint_strength;
                            cg = cg * (1.0 - p.tint_strength) + lum * p.tint[1] * p.tint_strength;
                            cb = cb * (1.0 - p.tint_strength) + lum * p.tint[2] * p.tint_strength;
                            let vig = (1.0 - p.vignette * (r2 * 0.5)).clamp(0.0, 1.0);
                            let mul = vig * p.brightness * flick;
                            cr *= mul;
                            cg *= mul;
                            cb *= mul;
                            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                            let n = ((rng >> 16) as f32 / 65535.0 - 0.5) * 2.0 * p.noise;
                            cr += n;
                            cg += n;
                            cb += n;
                            let pidx = ry * w * 3 + x * 3;
                            let dec = p.persistence;
                            cr = cr.max(prev_chunk[pidx] * dec);
                            cg = cg.max(prev_chunk[pidx + 1] * dec);
                            cb = cb.max(prev_chunk[pidx + 2] * dec);
                            prev_chunk[pidx] = cr;
                            prev_chunk[pidx + 1] = cg;
                            prev_chunk[pidx + 2] = cb;
                            let o = ry * w * 4 + x * 4;
                            out_chunk[o] = (cr.clamp(0.0, 1.0) * 255.0) as u8;
                            out_chunk[o + 1] = (cg.clamp(0.0, 1.0) * 255.0) as u8;
                            out_chunk[o + 2] = (cb.clamp(0.0, 1.0) * 255.0) as u8;
                            out_chunk[o + 3] = 255;
                        }
                    }
                });
            }
        });
    }

    pub fn raw_rgb(&self) -> &[u8] {
        &self.frame
    }
}
