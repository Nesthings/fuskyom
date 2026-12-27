//! Logo de FUSKYOM en arte braille a color.
//!
//! `assets/logo.bin` guarda una rejilla de 64×13 celdas (cada celda = 2×4
//! puntos braille) extraída de la ilustración original: máscara de puntos +
//! color promedio de los píxeles encendidos. Aquí se convierte una sola vez en
//! `Line`s de ratatui con el degradado morado→cian original; el ancho de cada
//! línea es exactamente 64 columnas.

use std::sync::OnceLock;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

const RAW: &[u8] = include_bytes!("../assets/logo.bin");

/// Ancho en columnas de terminal del logo.
pub const LOGO_WIDTH: u16 = 64;
/// Alto en filas de terminal del logo.
pub const LOGO_HEIGHT: u16 = 13;

fn build_lines() -> Vec<Line<'static>> {
    let width = RAW[0] as usize;
    let height = RAW[1] as usize;
    let cells = &RAW[2..];
    let mut lines = Vec::with_capacity(height);
    for y in 0..height {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut spaces = String::new();
        for x in 0..width {
            let idx = (y * width + x) * 4;
            let bits = cells[idx];
            if bits == 0 {
                spaces.push(' ');
                continue;
            }
            if !spaces.is_empty() {
                spans.push(Span::raw(std::mem::take(&mut spaces)));
            }
            let color = Color::Rgb(cells[idx + 1], cells[idx + 2], cells[idx + 3]);
            let ch = char::from_u32(0x2800 + bits as u32).unwrap_or(' ');
            spans.push(Span::styled(ch.to_string(), Style::default().fg(color)));
        }
        if !spaces.is_empty() {
            spans.push(Span::raw(spaces));
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// Líneas listas para dibujar (se construyen una sola vez por proceso).
pub fn lines() -> &'static [Line<'static>] {
    static LINES: OnceLock<Vec<Line<'static>>> = OnceLock::new();
    LINES.get_or_init(build_lines).as_slice()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_has_expected_size_and_braille_glyphs() {
        let lines = lines();
        assert_eq!(lines.len(), LOGO_HEIGHT as usize);
        for line in lines {
            assert_eq!(line.width(), LOGO_WIDTH as usize, "cada fila mide 64");
        }
        let glyphs: usize = lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .flat_map(|s| s.content.chars())
            .filter(|c| ('\u{2800}'..='\u{28ff}').contains(c))
            .count();
        assert!(glyphs > 150, "el logo debe tener trazo braille real");
    }

    #[test]
    fn logo_is_a_gradient_without_cjk() {
        // Verifica que usa Color::Rgb y no caracteres que cosmic-term mida mal.
        let mut has_rgb = false;
        for line in lines() {
            for span in &line.spans {
                if matches!(span.style.fg, Some(Color::Rgb(..))) {
                    has_rgb = true;
                }
                assert!(
                    span.content
                        .chars()
                        .all(|c| c == ' ' || ('\u{2800}'..='\u{28ff}').contains(&c)),
                    "solo espacios y braille (nada de CJK que cosmic-term mida mal)"
                );
            }
        }
        assert!(has_rgb, "el logo conserva su degradado RGB");
    }
}
