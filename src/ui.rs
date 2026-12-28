use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};
use ratatui::widgets::{
    Bar, BarChart, BarGroup, Block, BorderType, Borders, Clear, Gauge, List, ListItem, ListState,
    Paragraph, Sparkline,
};
use ratatui::Frame;

use crate::app::{App, PlayState, RandomMode, SettingsFocus, View};
use crate::art::ArtState;
use crate::i18n;
use crate::library;
use crate::scope::{dbfs, envelope, fmt_rate, levels, ScopeBuffer, WINDOW_MS};

pub struct Theme {
    pub name: &'static str,
    pub primary: Color,
    pub accent: Color,
    pub fg: Color,
    pub dim: Color,
    pub border: Color,
    pub highlight_bg: Color,
    pub highlight_fg: Color,
    pub dir_fg: Color,
}

pub const THEMES: [Theme; 7] = [
    Theme {
        name: "Default",
        primary: Color::Rgb(0, 210, 211),
        accent: Color::Rgb(255, 184, 108),
        fg: Color::Rgb(220, 223, 228),
        dim: Color::Rgb(128, 132, 142),
        border: Color::Rgb(64, 70, 82),
        highlight_bg: Color::Rgb(0, 210, 211),
        highlight_fg: Color::Rgb(16, 18, 22),
        dir_fg: Color::Rgb(110, 170, 255),
    },
    Theme {
        name: "Dracula",
        primary: Color::Rgb(189, 147, 249),
        accent: Color::Rgb(255, 121, 198),
        fg: Color::Rgb(248, 248, 242),
        dim: Color::Rgb(98, 114, 164),
        border: Color::Rgb(68, 71, 90),
        highlight_bg: Color::Rgb(189, 147, 249),
        highlight_fg: Color::Rgb(40, 42, 54),
        dir_fg: Color::Rgb(139, 233, 253),
    },
    Theme {
        name: "Gruvbox",
        primary: Color::Rgb(250, 189, 47),
        accent: Color::Rgb(254, 128, 25),
        fg: Color::Rgb(235, 219, 178),
        dim: Color::Rgb(146, 131, 116),
        border: Color::Rgb(80, 73, 69),
        highlight_bg: Color::Rgb(250, 189, 47),
        highlight_fg: Color::Rgb(40, 40, 40),
        dir_fg: Color::Rgb(142, 192, 124),
    },
    Theme {
        name: "Nord",
        primary: Color::Rgb(136, 192, 208),
        accent: Color::Rgb(235, 203, 139),
        fg: Color::Rgb(236, 239, 244),
        dim: Color::Rgb(97, 110, 136),
        border: Color::Rgb(76, 86, 106),
        highlight_bg: Color::Rgb(136, 192, 208),
        highlight_fg: Color::Rgb(46, 52, 64),
        dir_fg: Color::Rgb(163, 190, 140),
    },
    Theme {
        name: "Neon",
        primary: Color::Rgb(57, 255, 20),
        accent: Color::Rgb(255, 43, 214),
        fg: Color::Rgb(230, 247, 255),
        dim: Color::Rgb(92, 107, 122),
        border: Color::Rgb(42, 47, 69),
        highlight_bg: Color::Rgb(57, 255, 20),
        highlight_fg: Color::Rgb(5, 6, 10),
        dir_fg: Color::Rgb(0, 229, 255),
    },
    Theme {
        name: "Catppuccin",
        primary: Color::Rgb(203, 166, 247),
        accent: Color::Rgb(250, 179, 135),
        fg: Color::Rgb(205, 214, 244),
        dim: Color::Rgb(108, 112, 134),
        border: Color::Rgb(69, 71, 90),
        highlight_bg: Color::Rgb(203, 166, 247),
        highlight_fg: Color::Rgb(30, 30, 46),
        dir_fg: Color::Rgb(137, 180, 250),
    },
    Theme {
        name: "Tokyo Night",
        primary: Color::Rgb(122, 162, 247),
        accent: Color::Rgb(187, 154, 247),
        fg: Color::Rgb(192, 202, 245),
        dim: Color::Rgb(86, 95, 137),
        border: Color::Rgb(59, 66, 97),
        highlight_bg: Color::Rgb(122, 162, 247),
        highlight_fg: Color::Rgb(26, 27, 38),
        dir_fg: Color::Rgb(125, 207, 255),
    },
];

/// Tema activo, siempre con índice válido aunque el archivo de config traiga
/// un valor fuera de rango.
pub fn theme_of(app: &App) -> &'static Theme {
    &THEMES[app.theme_idx.min(THEMES.len() - 1)]
}

// ── Utilidades de texto ────────────────────────────────────────────────────────
// Todo lo que se dibuja pasa por aquí antes de llegar a un widget: así ninguna
// línea se corta a mitad de palabra ni desborda su panel.

fn width_of(s: &str) -> usize {
    Line::from(s).width()
}

/// cosmic-term (v1.x, sobre cosmic-text) tiene un bug conocido de métricas:
/// los caracteres de ancho 2 (CJK, emoji) se dibujan algo más estrechos que dos
/// celdas y el triángulo U+25B6 más ancho que una; eso arrastra al resto de la
/// misma fila del terminal, incluida la portada del Preview cuando comparte
/// fila con la lista. Detectamos cosmic-term por la cadena de procesos padre (o
/// por FUSKYOM_ASCII_SAFE=1/0) para degradar el texto de usuario a ASCII seguro.
fn cosmic_term_metrics_bug() -> bool {
    static CACHE: OnceLock<bool> = OnceLock::new();
    *CACHE.get_or_init(|| {
        match std::env::var("FUSKYOM_ASCII_SAFE").ok().as_deref() {
            Some("1") | Some("true") | Some("yes") => return true,
            Some("0") | Some("false") | Some("no") => return false,
            _ => {}
        }
        let mut pid = std::process::id();
        for _ in 0..10 {
            let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) else {
                return false;
            };
            if comm.trim() == "cosmic-term" {
                return true;
            }
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                return false;
            };
            let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else {
                return false;
            };
            let Some(ppid) = rest
                .split_whitespace()
                .nth(1)
                .and_then(|p| p.parse::<u32>().ok())
            else {
                return false;
            };
            if ppid <= 1 || ppid == pid {
                return false;
            }
            pid = ppid;
        }
        false
    })
}

/// Caracteres CJK/de ancho completo: son los que cosmic-term mide mal (los
/// emojis como 📁 o 🎵, en cambio, desplazan <1 px y se conservan).
fn is_wide_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F200..=0x1F2FF
            | 0x20000..=0x3FFFD
    )
}

/// Sustituye cada carácter CJK de ancho 2 por "??" (mismo ancho, dos columnas)
/// para que cosmic-term no desplace las celdas siguientes de la fila.
fn replace_wide(s: &str) -> Cow<'_, str> {
    if !s.chars().any(is_wide_cjk) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_wide_cjk(c) {
            out.push_str("??");
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

fn sanitize_wide_for(s: &str, cosmic: bool) -> Cow<'_, str> {
    if cosmic {
        replace_wide(s)
    } else {
        Cow::Borrowed(s)
    }
}

/// Texto de usuario listo para dibujar: en cosmic-term los anchos problemáticos
/// se convierten a ASCII; en el resto de terminales se deja intacto.
fn sanitize_wide(s: &str) -> Cow<'_, str> {
    sanitize_wide_for(s, cosmic_term_metrics_bug())
}

fn take_prefix(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let w = width_of(&ch.to_string());
        if used + w > max {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn take_suffix(s: &str, max: usize) -> String {
    let mut chars: Vec<char> = Vec::new();
    let mut used = 0usize;
    for ch in s.chars().rev() {
        let w = width_of(&ch.to_string());
        if used + w > max {
            break;
        }
        chars.push(ch);
        used += w;
    }
    chars.into_iter().rev().collect()
}

/// Recorta al ancho disponible añadiendo "…" al final.
fn truncate_end(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let s = sanitize_wide(s);
    let s = s.as_ref();
    if width_of(s) <= max {
        return s.to_string();
    }
    let budget = max.saturating_sub(1);
    let mut out = take_prefix(s, budget);
    out.push('…');
    out
}

/// Recorta por el centro, conservando el final (el nombre de carpeta en una
/// ruta es la parte útil): `~/Música/…/Animals - Pink Floyd - 1977`.
fn truncate_middle(s: &str, max: usize) -> String {
    let s = sanitize_wide(s);
    let s = s.as_ref();
    if width_of(s) <= max {
        return s.to_string();
    }
    if max <= 4 {
        return truncate_end(s, max);
    }
    let budget = max - 1; // hueco para "…"
    let tail = (budget * 2) / 3;
    let head = budget - tail;
    format!("{}…{}", take_prefix(s, head), take_suffix(s, tail))
}

fn panel<'a>(title: &str, theme: &Theme, focused: bool) -> Block<'a> {
    let border = if focused { theme.primary } else { theme.dim };
    let title_color = if focused { theme.primary } else { theme.dim };
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(title_color),
        ))
}

fn highlight_style(theme: &Theme) -> Style {
    Style::default()
        .bg(theme.highlight_bg)
        .fg(theme.highlight_fg)
        .add_modifier(Modifier::BOLD)
}

/// Recorta un `Text` (ya con estilos) al ancho y alto máximos dados, carácter a
/// carácter, para garantizar que la salida de chafa nunca pueda salirse de su
/// rectángulo aunque el terminal mida los glifos de forma distinta.
fn clip_text(text: Text<'static>, max_width: usize, max_height: usize) -> Text<'static> {
    let mut lines = Vec::new();
    for line in text.lines.into_iter().take(max_height) {
        let mut spans = Vec::new();
        let mut used = 0usize;
        'spans: for span in line.spans {
            let mut kept = String::new();
            for ch in span.content.chars() {
                let w = width_of(&ch.to_string());
                if used + w > max_width {
                    if !kept.is_empty() {
                        spans.push(Span::styled(kept, span.style));
                    }
                    break 'spans;
                }
                kept.push(ch);
                used += w;
            }
            if !kept.is_empty() {
                spans.push(Span::styled(kept, span.style));
            }
        }
        lines.push(Line::from(spans));
    }
    Text::from(lines)
}

/// Dibuja texto preformateado (p. ej. la salida de chafa) centrado en el
/// área disponible, para que la portada no quede pegada a una esquina cuando
/// el panel es más grande que la imagen. El texto se recorta al área antes de
/// dibujarlo: nunca puede sobrepasar los bordes del panel.
fn render_art_centered(frame: &mut Frame, area: Rect, text: Text<'static>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let text = clip_text(text, area.width as usize, area.height as usize);
    let w = text.lines.iter().map(|l| l.width()).max().unwrap_or(0);
    let h = text.lines.len();
    if w == 0 || h == 0 {
        return;
    }
    let cw = (w as u16).min(area.width);
    let ch = (h as u16).min(area.height);
    if cw == 0 || ch == 0 {
        return;
    }
    let rect = Rect {
        x: area.x + area.width.saturating_sub(cw) / 2,
        y: area.y + area.height.saturating_sub(ch) / 2,
        width: cw,
        height: ch,
    };
    frame.render_widget(Paragraph::new(text), rect);
}

// ── Dibujado principal ────────────────────────────────────────────────────────

pub fn draw(frame: &mut Frame, app: &mut App, scope: &ScopeBuffer) {
    app.expire_status();
    let root = frame.area();
    // El logo ASCII (arte braille a color) sustituye a la leyenda "FUSKYOM —
    // Terminal Music Player" cuando hay espacio real para verlo con detalle.
    // La cabecera también crece a 3 filas para pestañas con icono ASCII.
    let logo_fits = root.width >= 88
        && root.height >= 16
        && root.width
            >= TAB_BROWSER_W + TAB_GAP + TAB_NOW_W + TAB_SETTINGS_W + crate::logo::LOGO_WIDTH + 2;
    let header_h = if logo_fits {
        crate::logo::LOGO_HEIGHT.max(3)
    } else {
        1
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h), // cabecera: pestañas + logo ASCII
            Constraint::Min(3),           // main content
            Constraint::Length(3),        // now-playing mini bar
            Constraint::Length(1),        // status/help line
        ])
        .split(root);

    draw_tab_bar(frame, chunks[0], app);

    match app.view {
        View::Browser => draw_browser(frame, chunks[1], app),
        View::NowPlaying => draw_now_playing(frame, chunks[1], app, scope),
        View::Settings => draw_settings(frame, chunks[1], app),
    }

    draw_mini_player(frame, chunks[2], app);
    draw_status_line(frame, chunks[3], app);

    if app.show_help {
        draw_help_overlay(frame, root, app);
    }
}

const TAB_BROWSER_W: u16 = 15;
const TAB_NOW_W: u16 = 19;
const TAB_SETTINGS_W: u16 = 16;
const TAB_GAP: u16 = 1;

// Iconos braille de 3×2 celdas (6×8 puntos): carpeta, play y engranaje.
const ICON_FOLDER: [&str; 2] = ["⣿⣶⣶", "⣿⣿⣿"];
const ICON_PLAY: [&str; 2] = ["⣷⣤⣀", "⡿⠛⠉"];
const ICON_GEAR: [&str; 2] = ["⣴⠿⣦", "⠻⣶⠟"];

/// Fondo de pestaña inactiva: mezcla del borde con el texto para que las
/// pestañas se lean como botones y no se pierdan sobre el fondo del terminal.
fn tab_inactive_bg(theme: &Theme) -> Color {
    lerp_color(theme.border, theme.fg, 0.22)
}

fn draw_tab_button(
    frame: &mut Frame,
    rect: Rect,
    theme: &Theme,
    active: bool,
    icon: [&str; 2],
    label: &str,
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let width = rect.width as usize;
    let bg = if active {
        theme.highlight_bg
    } else {
        tab_inactive_bg(theme)
    };
    let fg = if active { theme.highlight_fg } else { theme.fg };
    let icon_fg = if active {
        theme.highlight_fg
    } else {
        theme.primary
    };
    let bold = if active {
        Modifier::BOLD
    } else {
        Modifier::empty()
    };
    let label_style = Style::default().fg(fg).bg(bg).add_modifier(bold);
    let icon_style = Style::default().fg(icon_fg).bg(bg).add_modifier(bold);
    let fill = Style::default().bg(bg);

    if rect.height >= 3 {
        let label = truncate_end(label, width.saturating_sub(5));
        let lbl_w = width_of(&label);
        let used_top = 5; // " " + icono (3) + " "
        let used_bottom = used_top + lbl_w;
        let pad_top = " ".repeat(width.saturating_sub(used_top));
        let pad_bottom = " ".repeat(width.saturating_sub(used_bottom));
        let lines = vec![
            Line::from(vec![
                Span::styled(format!(" {} ", icon[0]), icon_style),
                Span::styled(pad_top, fill),
            ]),
            Line::from(vec![
                Span::styled(format!(" {} ", icon[1]), icon_style),
                Span::styled(label, label_style),
                Span::styled(pad_bottom, fill),
            ]),
            Line::from(Span::styled(" ".repeat(width), fill)),
        ];
        frame.render_widget(
            Paragraph::new(lines),
            Rect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: 3,
            },
        );
    } else {
        let text = truncate_end(&format!(" {label} "), width);
        let used = width_of(&text);
        let line = Line::from(vec![
            Span::styled(text, label_style),
            Span::styled(" ".repeat(width.saturating_sub(used)), fill),
        ]);
        frame.render_widget(Paragraph::new(line), rect);
    }
}

fn draw_tab_bar(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let make = |label: &str, active: bool| {
        let style = if active {
            Style::default()
                .fg(theme.highlight_fg)
                .bg(theme.highlight_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg).bg(tab_inactive_bg(theme))
        };
        Span::styled(format!(" {label} "), style)
    };

    if area.width >= 88 {
        let tabs_left = TAB_BROWSER_W + TAB_GAP + TAB_NOW_W;
        let tabs_right = TAB_SETTINGS_W;
        if area.height >= 3 {
            let h = 3;
            let browser = Rect {
                x: area.x,
                y: area.y,
                width: TAB_BROWSER_W,
                height: h,
            };
            let playing = Rect {
                x: area.x + TAB_BROWSER_W + TAB_GAP,
                y: area.y,
                width: TAB_NOW_W,
                height: h,
            };
            let settings = Rect {
                x: area.x + area.width.saturating_sub(TAB_SETTINGS_W),
                y: area.y,
                width: TAB_SETTINGS_W,
                height: h,
            };
            draw_tab_button(
                frame,
                browser,
                theme,
                app.view == View::Browser,
                ICON_FOLDER,
                i18n::t("1 Browser", "1 Navegador"),
            );
            draw_tab_button(
                frame,
                playing,
                theme,
                app.view == View::NowPlaying,
                ICON_PLAY,
                i18n::t("2 Now Playing", "2 Reproduciendo"),
            );
            draw_tab_button(
                frame,
                settings,
                theme,
                app.view == View::Settings,
                ICON_GEAR,
                i18n::t("9 Settings", "9 Ajustes"),
            );

            // Logo braille centrado respecto al ancho COMPLETO del terminal.
            let logo_x = area.x + area.width.saturating_sub(crate::logo::LOGO_WIDTH) / 2;
            let fits = logo_x > area.x + tabs_left
                && logo_x + crate::logo::LOGO_WIDTH
                    <= area.x + area.width.saturating_sub(tabs_right)
                && h >= crate::logo::LOGO_HEIGHT;
            if fits {
                let logo_rect = Rect {
                    x: logo_x,
                    y: area.y,
                    width: crate::logo::LOGO_WIDTH,
                    height: crate::logo::LOGO_HEIGHT,
                };
                frame.render_widget(Paragraph::new(crate::logo::lines().to_vec()), logo_rect);
            } else {
                let mid = Rect {
                    x: area.x + tabs_left + 1,
                    y: area.y,
                    width: area.width.saturating_sub(tabs_left + tabs_right + 2),
                    height: 1,
                };
                let center = Line::from(vec![Span::styled(
                    i18n::t(
                        "FUSKYOM — Terminal Music Player",
                        "FUSKYOM — Reproductor de música en terminal",
                    ),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                )]);
                frame.render_widget(Paragraph::new(center).alignment(Alignment::Center), mid);
            }
        } else {
            // Cabecera de una sola fila (terminales bajas): pestañas compactas
            // con chip de fondo y leyenda centrada.
            let tabs = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(tabs_left),
                    Constraint::Min(0),
                    Constraint::Length(tabs_right),
                ])
                .split(area);
            let left = Line::from(vec![
                make(
                    if i18n::es() {
                        "[1] Navegador"
                    } else {
                        "[1] Browser"
                    },
                    app.view == View::Browser,
                ),
                Span::raw(" "),
                make(
                    if i18n::es() {
                        "[2] Reproduciendo"
                    } else {
                        "[2] Now Playing"
                    },
                    app.view == View::NowPlaying,
                ),
            ]);
            frame.render_widget(Paragraph::new(left), tabs[0]);
            let center = Line::from(vec![Span::styled(
                "FUSKYOM — Terminal Music Player",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )]);
            frame.render_widget(Paragraph::new(center).alignment(Alignment::Center), tabs[1]);
            let right = Line::from(vec![make(
                if i18n::es() {
                    "[9] Ajustes"
                } else {
                    "[9] Settings"
                },
                app.view == View::Settings,
            )]);
            frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), tabs[2]);
        }
    } else {
        // Terminal angosta: pestañas compactas, sin marca central que se solape.
        let (b, n, s) = if area.width >= 42 {
            (
                i18n::t("1 Browser", "1 Navegador"),
                i18n::t("2 Playing", "2 Repr."),
                i18n::t("9 Settings", "9 Ajustes"),
            )
        } else {
            ("1", "2", "9")
        };
        let line = Line::from(vec![
            make(b, app.view == View::Browser),
            Span::raw(" "),
            make(n, app.view == View::NowPlaying),
            Span::raw(" "),
            make(s, app.view == View::Settings),
        ]);
        frame.render_widget(Paragraph::new(line), area);
    }
}

fn draw_browser(frame: &mut Frame, area: Rect, app: &mut App) {
    let theme = theme_of(app);
    let area = if app.search_active {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(3)])
            .split(area);
        draw_search_box(frame, split[0], app);
        split[1]
    } else {
        area
    };

    // El panel de vista previa sólo aparece cuando hay ancho de sobra; se
    // ensancha en pantallas grandes y desaparece en terminales angostas.
    let show_preview = area.width >= 96 && area.height >= 12 && !app.at_root_picker;
    let (list_area, preview_area) = if show_preview {
        let preview_w = if area.width >= 132 {
            46
        } else if area.width >= 112 {
            40
        } else {
            32
        };
        let split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(40), Constraint::Length(preview_w)])
            .split(area);
        (split[0], Some(split[1]))
    } else {
        (area, None)
    };

    // Borde (2) + símbolo "▸ " (2) = 4 celdas menos para el texto.
    let row_width = list_area.width.saturating_sub(4) as usize;
    let title_width = list_area.width.saturating_sub(4) as usize;

    let (items, title) = {
        let visible = app.visible_entries();
        let items: Vec<ListItem> = visible
            .iter()
            .map(|e| {
                let raw = if e.is_dir {
                    format!("📁 {}/", e.name)
                } else {
                    format!("🎵 {}", e.name)
                };
                let style = if e.is_dir {
                    Style::default().fg(theme.dir_fg)
                } else {
                    Style::default().fg(theme.fg)
                };
                ListItem::new(Span::styled(truncate_end(&raw, row_width), style))
            })
            .collect();

        let raw_title = if app.at_root_picker {
            i18n::t("Pick a library", "Elige una biblioteca").to_string()
        } else if app.search_query.is_empty() {
            app.cwd.display().to_string()
        } else {
            format!(
                "{} ({} {})",
                app.cwd.display(),
                items.len(),
                i18n::t("results", "resultados")
            )
        };
        let title = truncate_middle(&raw_title, title_width);
        (items, title)
    };

    let list = List::new(items)
        .block(panel(&title, theme, true))
        .highlight_style(highlight_style(theme))
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    state.select(Some(app.selected));
    frame.render_stateful_widget(list, list_area, &mut state);

    if let Some(preview) = preview_area {
        draw_preview(frame, preview, app);
    }
}

/// Panel derecho del Browser: portada del álbum (o del archivo seleccionado)
/// y sus datos principales. Si se elige una carpeta, se muestra la portada de
/// su primera pista y el número de canciones.
fn draw_preview(frame: &mut Frame, area: Rect, app: &mut App) {
    let theme = theme_of(app);
    let block = panel(i18n::t("Preview", "Vista previa"), theme, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 8 || inner.height == 0 {
        return;
    }

    let Some(entry) = app.selected_entry() else {
        frame.render_widget(
            Paragraph::new(Span::styled(
                i18n::t("(nothing selected)", "(nada seleccionado)"),
                Style::default().fg(theme.dim),
            )),
            inner,
        );
        return;
    };

    // Muy poco alto: solo el nombre, sin portada ni metadatos.
    if inner.height < 4 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_end(&entry.name, inner.width as usize),
                Style::default().fg(theme.fg),
            )),
            inner,
        );
        return;
    }

    let info_rows: u16 = 4;
    let art_height = inner.height.saturating_sub(info_rows);
    let (art_area, info_area) = if art_height >= 3 {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(art_height), Constraint::Min(info_rows)])
            .split(inner);
        (Some(split[0]), split[1])
    } else {
        (None, inner)
    };

    // Qué pista representa la selección: la propia o la primera del directorio.
    let dir_files: Vec<PathBuf> = if entry.is_dir {
        library::audio_files_in(&entry.path).unwrap_or_default()
    } else {
        Vec::new()
    };
    let track: Option<PathBuf> = if entry.is_dir {
        dir_files.first().cloned()
    } else {
        Some(entry.path.clone())
    };

    let meta = track.as_ref().map(|p| app.meta.get(p));

    if let Some(aa) = art_area {
        if entry.is_dir && dir_files.is_empty() {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    i18n::t("(no audio files)", "(sin archivos de audio)"),
                    Style::default().fg(theme.dim),
                )),
                aa,
            );
        } else if let Some(path) = track.as_ref() {
            // Margen de 2 celdas a cada lado y 1 arriba/abajo: la portada
            // nunca toca el borde del panel ni se sale aunque el terminal
            // mida algún glifo de forma distinta.
            let art_w = aa.width.saturating_sub(4);
            let art_h = aa.height.saturating_sub(2);
            match app.art.get(path, art_w, art_h) {
                ArtState::Ready(art) => render_art_centered(frame, aa, art),
                ArtState::Pending => frame.render_widget(
                    Paragraph::new(Span::styled(
                        i18n::t("Loading cover…", "Cargando portada…"),
                        Style::default().fg(theme.dim),
                    )),
                    aa,
                ),
                ArtState::ChafaMissing => frame.render_widget(
                    Paragraph::new(Span::styled(
                        i18n::t("chafa is not installed", "chafa no está instalado"),
                        Style::default().fg(theme.dim),
                    )),
                    aa,
                ),
                ArtState::NoArt => draw_placeholder(frame, aa, theme),
            }
        }
    }

    let info_width = inner.width as usize;
    let title_style = Style::default().fg(theme.fg).add_modifier(Modifier::BOLD);
    let accent_style = Style::default().fg(theme.accent);
    let dim_style = Style::default().fg(theme.dim);
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        truncate_end(&entry.name, info_width),
        title_style,
    )));

    if let Some(m) = &meta {
        let artist = if m.artist.is_empty() {
            i18n::t("Unknown artist", "Artista desconocido")
        } else {
            &m.artist
        };
        lines.push(Line::from(Span::styled(
            truncate_end(artist, info_width),
            accent_style,
        )));
        if entry.is_dir {
            let album_line = truncate_end(&m.album_line(), info_width);
            lines.push(Line::from(Span::styled(album_line, dim_style)));
            lines.push(Line::from(Span::styled(
                truncate_end(
                    &format!(
                        "{} {} · {}",
                        dir_files.len(),
                        i18n::t("tracks", "pistas"),
                        i18n::t("Enter to open", "Enter para abrir")
                    ),
                    info_width,
                ),
                dim_style,
            )));
        } else {
            let mut sub = m.album_line();
            if m.duration.is_some() {
                if !sub.is_empty() {
                    sub.push_str(" · ");
                }
                sub.push_str(&m.duration_label());
            }
            if !sub.is_empty() {
                lines.push(Line::from(Span::styled(
                    truncate_end(&sub, info_width),
                    dim_style,
                )));
            }
            let ext = entry
                .path
                .extension()
                .map(|e| e.to_string_lossy().to_uppercase())
                .unwrap_or_default();
            lines.push(Line::from(Span::styled(
                truncate_end(
                    &format!(
                        "{ext} · {}",
                        i18n::t("Enter to play", "Enter para reproducir")
                    ),
                    info_width,
                ),
                dim_style,
            )));
        }
    } else if !entry.is_dir {
        lines.push(Line::from(Span::styled(
            i18n::t("Enter to play", "Enter para reproducir"),
            dim_style,
        )));
    }

    frame.render_widget(Paragraph::new(lines), info_area);
}

/// Portada de reemplazo cuando el álbum no tiene imagen: un marco discreto
/// centrado en el área con una nota musical, en los colores del tema.
fn draw_placeholder(frame: &mut Frame, area: Rect, theme: &Theme) {
    if area.width < 10 || area.height < 3 {
        return;
    }
    let box_w = area.width.min(24);
    let box_h = area.height.min(5);
    let rect = Rect {
        x: area.x + (area.width - box_w) / 2,
        y: area.y + (area.height - box_h) / 2,
        width: box_w,
        height: box_h,
    };
    let lines = vec![
        Line::from(Span::styled(
            "♪",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            i18n::t("No cover art", "Sin portada"),
            Style::default().fg(theme.dim),
        )),
    ];
    let widget = Paragraph::new(lines).alignment(Alignment::Center).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border)),
    );
    frame.render_widget(widget, rect);
}

fn draw_search_box(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let inner_w = area.width.saturating_sub(4) as usize;
    let text = format!("/{}", truncate_end(&app.search_query, inner_w));
    let box_widget = Paragraph::new(text).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary))
            .title(Span::styled(
                i18n::t(
                    " Search (Esc or / to exit) ",
                    " Buscar (Esc o / para salir) ",
                ),
                Style::default().fg(theme.primary),
            )),
    );
    frame.render_widget(box_widget, area);
}

fn draw_now_playing(frame: &mut Frame, area: Rect, app: &mut App, scope: &ScopeBuffer) {
    // Pantalla ancha: arte a la izquierda, pista y cola a la derecha.
    // Pantalla angosta: todo apilado en vertical.
    if area.width >= 84 && area.height >= 18 {
        let art_width =
            (area.height.saturating_sub(2) * 2).clamp(20, area.width.saturating_sub(42));
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(art_width), Constraint::Min(34)])
            .split(area);

        draw_art_column(frame, cols[0], app, scope);

        let right = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(5), Constraint::Min(3)])
            .split(cols[1]);
        draw_track_panel(frame, right[0], app);
        draw_queue_panel(frame, right[1], app);
    } else {
        let art_height = if area.height >= 14 {
            (area.height * 38 / 100).clamp(5, 14)
        } else {
            0
        };
        if art_height > 0 {
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(art_height),
                    Constraint::Length(5),
                    Constraint::Min(3),
                ])
                .split(area);
            draw_art_column(frame, rows[0], app, scope);
            draw_track_panel(frame, rows[1], app);
            draw_queue_panel(frame, rows[2], app);
        } else {
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(5), Constraint::Min(3)])
                .split(area);
            draw_track_panel(frame, rows[0], app);
            draw_queue_panel(frame, rows[1], app);
        }
    }
}

fn draw_art_column(frame: &mut Frame, area: Rect, app: &mut App, scope: &ScopeBuffer) {
    let theme = theme_of(app);
    let block = panel(i18n::t("Album Art", "Portada"), theme, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let vis_h: u16 = if app.vis_style == 2 { 8 } else { 1 };
    let show_vis = app.show_visualizer && inner.height >= vis_h + 7;
    let art_constraints = if show_vis {
        vec![
            Constraint::Min(5),
            Constraint::Length(1),
            Constraint::Length(vis_h),
        ]
    } else {
        vec![Constraint::Min(5)]
    };
    let art_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints(art_constraints)
        .split(inner);

    let art_area = art_layout[0];
    if let Some(track) = app.current_track.clone() {
        let w = art_area.width.saturating_sub(4);
        let h = art_area.height.saturating_sub(2);
        match app.art.get(&track, w, h) {
            ArtState::Ready(art) => render_art_centered(frame, art_area, art),
            ArtState::Pending => frame.render_widget(
                Paragraph::new(Span::styled(
                    "Loading cover…",
                    Style::default().fg(theme.dim),
                )),
                art_area,
            ),
            ArtState::ChafaMissing => frame.render_widget(
                Paragraph::new(Span::styled(
                    i18n::t(
                        "chafa is not installed\nsudo apt install chafa",
                        "chafa no está instalado\nsudo apt install chafa",
                    ),
                    Style::default().fg(theme.dim),
                )),
                art_area,
            ),
            ArtState::NoArt => draw_placeholder(frame, art_area, theme),
        }
    } else {
        frame.render_widget(
            Paragraph::new(Span::styled(
                i18n::t("Nothing playing", "Nada sonando"),
                Style::default().fg(theme.dim),
            )),
            art_area,
        );
    }

    if show_vis {
        let sep = Block::default()
            .borders(Borders::TOP)
            .border_type(BorderType::Double)
            .border_style(Style::default().fg(theme.border));
        frame.render_widget(sep, art_layout[1]);

        let vis_area = art_layout[2];
        if app.vis_style == 2 {
            let active = app.current_track.is_some()
                && matches!(app.play_state, PlayState::Playing | PlayState::Paused);
            draw_scope(frame, vis_area, theme, scope, active);
            return;
        }
        // Barras y sparkline también usan la señal real (picos y RMS por
        // bloque), no una animación inventada.
        let rate = scope.sample_rate() as usize;
        let snap = scope.snapshot((rate / 20).max(256));
        let num_bars = (vis_area.width / 3).max(1) as usize;
        let num_spark = vis_area.width.max(1) as usize;
        let elements = if app.vis_style == 0 {
            num_bars
        } else {
            num_spark
        };
        let stats = levels(&snap.samples, elements);

        if app.vis_style == 0 {
            let bars: Vec<Bar> = stats
                .iter()
                .map(|(peak, _)| {
                    Bar::default()
                        .value((peak * 100.0).round() as u64)
                        .text_value(String::new())
                })
                .collect();
            let bg = BarGroup::default().bars(&bars);
            let barchart = BarChart::default()
                .data(bg)
                .bar_width(2)
                .bar_gap(1)
                .max(100)
                .bar_style(Style::default().fg(theme.primary));
            frame.render_widget(barchart, vis_area);
        } else {
            let data: Vec<u64> = stats
                .iter()
                .map(|(_, rms)| (rms * 100.0).round() as u64)
                .collect();
            let sparkline = Sparkline::default()
                .data(&data)
                .max(100)
                .style(Style::default().fg(theme.primary));
            frame.render_widget(sparkline, vis_area);
        }
    }
}

/// Mezcla lineal de dos colores RGB (para el degradado del trazo).
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
            let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
            Color::Rgb(mix(r1, r2), mix(g1, g2), mix(b1, b2))
        }
        _ => b,
    }
}

/// Osciloscopio de FUSKYOM: trazo braille con disparo por cruce de cero y
/// degradado del color primario al de acento del tema. La ventana temporal es
/// fija (~40 ms) para ver la forma de la onda, no una mera barra de nivel.
fn draw_scope(frame: &mut Frame, area: Rect, theme: &Theme, scope: &ScopeBuffer, active: bool) {
    if area.width < 12 || area.height < 3 {
        return;
    }
    // Se pide el doble de ventana para poder disparar dentro de la 2ª mitad.
    let request_frames = {
        let rate = scope.sample_rate() as u64;
        ((rate * WINDOW_MS as u64) / 1000).clamp(64, 8192) as usize
    };
    let snap = scope.snapshot(request_frames * 2);
    let window_frames = snap.frames_for_ms(WINDOW_MS);
    let peak_label = match dbfs(snap.peak) {
        Some(db) => format!("{db:>5.1} dBFS"),
        None => i18n::t("no signal", "sin señal").to_string(),
    };
    let ch_label = if snap.channels >= 2 {
        i18n::t("stereo", "estéreo")
    } else {
        "mono"
    };
    let rate_label = fmt_rate(snap.sample_rate);
    let max_title_w = area.width.saturating_sub(2) as usize;
    // Título adaptable: primero la versión completa y si el panel es estrecho
    // va soltando datos (canales, luego rate) antes de recortar a lo bruto.
    let candidates = [
        format!(
            " {} · {rate_label} · {ch_label} · {peak_label} ",
            i18n::t("Oscilloscope", "Osciloscopio")
        ),
        format!(
            " {} · {rate_label} · {peak_label} ",
            i18n::t("Scope", "Alcance")
        ),
        format!(" {} · {peak_label} ", i18n::t("Scope", "Alcance")),
        format!(" {} ", i18n::t("Oscilloscope", "Osciloscopio")),
    ];
    let title = candidates
        .iter()
        .find(|c| width_of(c) <= max_title_w)
        .cloned()
        .unwrap_or_else(|| truncate_end(&candidates[0], max_title_w));
    let block = panel(&title, theme, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let dots_x = (inner.width as usize * 2).max(2);
    let showing = active && snap.has_signal();
    let window = if showing {
        snap.triggered(window_frames)
    } else {
        Vec::new()
    };
    let env = envelope(&window, dots_x);
    let colors: Vec<Color> = (0..dots_x)
        .map(|i| {
            lerp_color(
                theme.primary,
                theme.accent,
                i as f32 / (dots_x - 1).max(1) as f32,
            )
        })
        .collect();
    let x_max = dots_x as f64;
    let zero_color = theme.border;
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds([0.0, x_max])
        .y_bounds([-1.05, 1.05])
        .paint(move |ctx| {
            ctx.draw(&CanvasLine {
                x1: 0.0,
                y1: 0.0,
                x2: x_max,
                y2: 0.0,
                color: zero_color,
            });
            if !showing {
                return;
            }
            for (i, (lo, hi)) in env.iter().enumerate() {
                let x = i as f64 + 0.5;
                // Un mínimo de altura garantiza que la línea se vea aunque el
                // bloque sea plano (silencio entre notas, DC, etc.).
                let lo = (*lo - 0.01).clamp(-1.05, 1.05) as f64;
                let hi = (*hi + 0.01).clamp(-1.05, 1.05) as f64;
                ctx.draw(&CanvasLine {
                    x1: x,
                    y1: lo,
                    x2: x,
                    y2: hi.max(lo),
                    color: colors[i],
                });
            }
        });
    frame.render_widget(canvas, inner);
}

fn draw_track_panel(frame: &mut Frame, area: Rect, app: &mut App) {
    let theme = theme_of(app);
    let block = panel(i18n::t("Track", "Pista"), theme, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let w = inner.width as usize;

    let lines = if app.current_track.is_none() {
        vec![Line::from(Span::styled(
            "Nothing playing",
            Style::default().fg(theme.dim),
        ))]
    } else {
        let meta = &app.current_meta;
        let title = truncate_end(meta.display_title(), w);
        let artist_raw = if meta.artist.is_empty() {
            i18n::t("Unknown artist", "Artista desconocido").to_string()
        } else {
            meta.artist.clone()
        };
        let artist = truncate_end(&artist_raw, w);
        let album = truncate_end(&meta.album_line(), w);
        vec![
            Line::from(Span::styled(
                title,
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(artist, Style::default().fg(theme.accent))),
            Line::from(Span::styled(album, Style::default().fg(theme.dim))),
        ]
    };

    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_queue_panel(frame: &mut Frame, area: Rect, app: &mut App) {
    let theme = theme_of(app);
    let title = format!("{} · {}", i18n::t("Queue", "Cola"), app.queue.len());
    let block = panel(&title, theme, false);
    let inner_width = area.width.saturating_sub(4) as usize;

    let queue_items: Vec<ListItem> = {
        let paths = app.queue.clone();
        paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let m = app.meta.get(path);
                let mut name = m.display_title().to_string();
                if !m.artist.is_empty() {
                    name.push_str(" — ");
                    name.push_str(&m.artist);
                }
                let is_current = app.queue_pos == Some(i);
                let label = if is_current {
                    format!("▸ {name}")
                } else {
                    format!("  {name}")
                };
                let label = truncate_end(&label, inner_width);
                let style = if is_current {
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.fg)
                };
                ListItem::new(Span::styled(label, style))
            })
            .collect()
    };

    let mut queue_state = ListState::default();
    if let Some(pos) = app.queue_selected.or(app.queue_pos) {
        if pos < app.queue.len() {
            queue_state.select(Some(pos));
        }
    }

    let list = List::new(queue_items)
        .block(block)
        .highlight_style(highlight_style(theme));
    frame.render_stateful_widget(list, area, &mut queue_state);
}

fn draw_settings(frame: &mut Frame, area: Rect, app: &App) {
    // Línea de ayuda de navegación, siempre visible arriba de los módulos.
    let theme = theme_of(app);
    let hint = i18n::t(
        "Tab / ← →: change module · ↑ ↓: select · Enter: apply or toggle · a/d: add/remove folder",
        "Tab / ← →: cambiar módulo · ↑ ↓: seleccionar · Enter: aplicar o alternar · a/d: añadir/quitar carpeta",
    );
    if area.height > 10 {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(3)])
            .split(area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_end(hint, split[0].width as usize),
                Style::default().fg(theme.dim),
            )))
            .alignment(Alignment::Center),
            split[0],
        );
        return draw_settings_body(frame, split[1], app);
    }
    draw_settings_body(frame, area, app);
}

fn draw_settings_body(frame: &mut Frame, area: Rect, app: &App) {
    let area = if app.adding_path {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(3)])
            .split(area);
        draw_path_input(frame, split[0], app);
        split[1]
    } else {
        area
    };

    if area.width >= 100 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);
        let themes_height = if area.height >= 22 { 10 } else { 8 };
        let left = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(5), Constraint::Length(themes_height)])
            .split(cols[0]);
        draw_dirs_panel(frame, left[0], app);
        draw_themes_panel(frame, left[1], app);

        if area.height >= 18 {
            let right = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(6),
                    Constraint::Length(6),
                    Constraint::Min(0),
                ])
                .split(cols[1]);
            draw_options_panel(frame, right[0], app);
            draw_donation_panel(frame, right[1], app);
        } else {
            let right = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(6), Constraint::Min(0)])
                .split(cols[1]);
            draw_options_panel(frame, right[0], app);
        }
    } else {
        // Una sola columna: se adapta a la altura disponible sin cortar nada.
        let constraints = if area.height >= 13 {
            vec![
                Constraint::Min(4),
                Constraint::Length(7),
                Constraint::Length(4),
            ]
        } else {
            vec![Constraint::Min(3), Constraint::Min(3), Constraint::Min(3)]
        };
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        draw_dirs_panel(frame, rows[0], app);
        draw_themes_panel(frame, rows[1], app);
        draw_options_panel(frame, rows[2], app);
    }
}

fn draw_dirs_panel(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let focused = app.settings_focus == SettingsFocus::Directories;
    let block = panel(
        i18n::t(
            "Default music directories",
            "Directorios de música predeterminados",
        ),
        theme,
        focused,
    );
    let inner_w = area.width.saturating_sub(6) as usize; // bordes + "▸ "

    let dir_items: Vec<ListItem> = if app.library_roots.is_empty() {
        vec![ListItem::new(Span::styled(
            truncate_end(
                i18n::t(
                    "(no directories -- press 'a' to add one)",
                    "(sin directorios -- pulsa 'a' para añadir uno)",
                ),
                area.width.saturating_sub(4) as usize,
            ),
            Style::default().fg(theme.dim),
        ))]
    } else {
        app.library_roots
            .iter()
            .map(|p| {
                ListItem::new(Span::styled(
                    truncate_middle(&p.display().to_string(), inner_w),
                    Style::default().fg(theme.fg),
                ))
            })
            .collect()
    };

    let list = List::new(dir_items)
        .block(block)
        .highlight_style(highlight_style(theme))
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    if !app.library_roots.is_empty() {
        state.select(Some(
            app.settings_selected
                .min(app.library_roots.len().saturating_sub(1)),
        ));
    }
    frame.render_stateful_widget(list, area, &mut state);
}

fn draw_themes_panel(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let focused = app.settings_focus == SettingsFocus::Themes;
    let block = panel(
        i18n::t("Themes (Enter to apply)", "Temas (Enter para aplicar)"),
        theme,
        focused,
    );

    let theme_items: Vec<ListItem> = THEMES
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let text = if i == app.theme_idx {
                format!("[*] {}", t.name)
            } else {
                format!("[ ] {}", t.name)
            };
            ListItem::new(Span::styled(text, Style::default().fg(t.primary)))
        })
        .collect();

    let list = List::new(theme_items)
        .block(block)
        .highlight_style(highlight_style(theme))
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    state.select(Some(app.theme_selected.min(THEMES.len() - 1)));
    frame.render_stateful_widget(list, area, &mut state);
}

fn draw_options_panel(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let focused = app.settings_focus == SettingsFocus::Options;
    let block = panel(
        i18n::t(
            "Options (Enter to toggle / cycle)",
            "Opciones (Enter para activar / ciclar)",
        ),
        theme,
        focused,
    );

    let vis_text = if app.show_visualizer {
        format!(
            "[*] {}",
            i18n::t("Show wave visualizer", "Mostrar visualizador de onda")
        )
    } else {
        format!(
            "[ ] {}",
            i18n::t("Show wave visualizer", "Mostrar visualizador de onda")
        )
    };
    // Fila 1: barra/sparkline (Enter alterna entre ambas).
    // Fila 2: oscilador (Enter lo selecciona).
    let style_text = match app.vis_style {
        0 => format!(
            "[*] {}: {}",
            i18n::t("Style", "Estilo"),
            i18n::t("Bar chart", "Barras")
        ),
        1 => format!("[*] {}: {}", i18n::t("Style", "Estilo"), "Sparkline"),
        _ => format!(
            "[ ] {}: {} / {}",
            i18n::t("Style", "Estilo"),
            i18n::t("Bar chart", "Barras"),
            "Sparkline"
        ),
    };
    let osc_text = if app.vis_style == 2 {
        format!(
            "[*] {}: {}",
            i18n::t("Style", "Estilo"),
            i18n::t("Oscilloscope", "Osciloscopio")
        )
    } else {
        format!(
            "[ ] {}: {}",
            i18n::t("Style", "Estilo"),
            i18n::t("Oscilloscope", "Osciloscopio")
        )
    };
    let lang_text = if app.language == 1 {
        "Idioma: Español  (Enter: cambiar)".to_string()
    } else {
        "Language: English  (Enter: toggle)".to_string()
    };
    let width = area.width.saturating_sub(6) as usize;
    let items = vec![
        ListItem::new(truncate_end(&vis_text, width)),
        ListItem::new(truncate_end(&style_text, width)),
        ListItem::new(truncate_end(&osc_text, width)),
        ListItem::new(truncate_end(&lang_text, width)),
    ];

    let list = List::new(items)
        .block(block)
        .highlight_style(highlight_style(theme))
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    state.select(Some(app.options_selected.min(3)));
    frame.render_stateful_widget(list, area, &mut state);
}

fn draw_donation_panel(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let block = panel(i18n::t("Support ☕", "Apóyame ☕"), theme, false);
    let inner_w = area.width.saturating_sub(4) as usize;
    let donation_text = vec![
        Line::from(Span::styled(
            truncate_end(
                i18n::t("Thanks for using fuskyom!", "¡Gracias por usar fuskyom!"),
                inner_w,
            ),
            Style::default().fg(theme.fg),
        )),
        Line::from(Span::styled(
            truncate_end(
                i18n::t("You can invite me a coffee", "Puedes invitarme un café"),
                inner_w,
            ),
            Style::default().fg(theme.dim),
        )),
        Line::from(""),
        Line::from(Span::styled(
            truncate_end("buymeacoffee.com/daveness", inner_w),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )),
    ];
    let widget = Paragraph::new(donation_text)
        .block(block)
        .alignment(Alignment::Center);
    frame.render_widget(widget, area);
}

fn draw_path_input(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let inner_w = area.width.saturating_sub(6) as usize;
    let text = format!("Path: {}", truncate_end(&app.new_path_input, inner_w));
    let widget = Paragraph::new(text).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary))
            .title(Span::styled(
                i18n::t(
                    " New directory (Enter to confirm, Esc to cancel) ",
                    " Nuevo directorio (Enter para confirmar, Esc para cancelar) ",
                ),
                Style::default().fg(theme.primary),
            )),
    );
    frame.render_widget(widget, area);
}

fn draw_mini_player(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let pos = fmt_duration(app.position);
    let dur = app
        .current_duration
        .map(fmt_duration)
        .unwrap_or_else(|| "--:--".to_string());

    let raw_name = if app.current_track.is_some() {
        let meta = &app.current_meta;
        if meta.artist.is_empty() {
            meta.display_title().to_string()
        } else {
            format!("{} — {}", meta.display_title(), meta.artist)
        }
    } else {
        i18n::t("— no track playing —", "— ninguna pista sonando —").to_string()
    };
    let name = truncate_end(&raw_name, area.width.saturating_sub(8) as usize);

    let ratio = match (app.current_duration, app.current_track.is_some()) {
        (Some(total), true) if total.as_secs_f64() > 0.0 => {
            (app.position.as_secs_f64() / total.as_secs_f64()).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };

    let state_symbol = match app.play_state {
        PlayState::Playing => "▸",
        PlayState::Paused => "⏸",
        PlayState::Stopped => "⏹",
    };

    let gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.border))
                .title(Span::styled(
                    format!(" {state_symbol} {name} "),
                    Style::default().fg(theme.primary),
                )),
        )
        .gauge_style(
            Style::default()
                .fg(theme.primary)
                .bg(Color::Rgb(38, 40, 46)),
        )
        .ratio(ratio)
        .label(format!("{pos} / {dur}"));

    frame.render_widget(gauge, area);
}

/// Resumen de estado para la barra inferior; se acorta según el ancho
/// disponible para que nunca se desborde ni pise el mensaje de la izquierda.
fn playback_summary(app: &App, max_width: usize) -> String {
    let state = match app.play_state {
        PlayState::Playing => i18n::t("▸ Playing", "▸ Reproduciendo"),
        PlayState::Paused => i18n::t("⏸ Paused", "⏸ Pausa"),
        PlayState::Stopped => i18n::t("⏹ Stopped", "⏹ Detenido"),
    };
    let icon = match app.play_state {
        PlayState::Playing => "▸",
        PlayState::Paused => "⏸",
        PlayState::Stopped => "⏹",
    };
    let vol = format!("{:.0}%", app.volume * 100.0);
    let repeat = if app.repeat { "on" } else { "off" };
    let rand = match app.random_mode {
        RandomMode::Off => "off",
        RandomMode::Album => "album",
        RandomMode::Global => "global",
    };
    let candidates = [
        format!("{state} · vol {vol} · repeat {repeat} · random {rand}"),
        format!("{state} · {vol} · rep {repeat} · rnd {rand}"),
        format!("{icon} {vol} · rep {repeat} · rnd {rand}"),
        format!("{icon} {vol}"),
    ];
    for candidate in candidates {
        if width_of(&candidate) <= max_width {
            return candidate;
        }
    }
    format!("{icon} {vol}")
}

fn draw_status_line(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let total_w = area.width as usize;

    // El bloque de estado (playing · vol · repeat · random) va a la derecha,
    // en color de acento para que resalte, encogiéndose con el ancho.
    let reserve_left = 12.min(total_w / 3);
    let summary = if total_w >= 24 {
        playback_summary(app, total_w.saturating_sub(reserve_left))
    } else {
        String::new()
    };
    let summary = truncate_end(&summary, total_w);
    let summary_w = width_of(&summary);

    let left_text = if app.status.is_empty() {
        i18n::t("? help", "? ayuda").to_string()
    } else {
        app.status.clone()
    };

    if summary.is_empty() || summary_w + 8 >= total_w {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_end(&left_text, total_w),
                Style::default().fg(theme.dim),
            )),
            area,
        );
        return;
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(summary_w as u16)])
        .split(area);
    let left = truncate_end(&left_text, cols[0].width.saturating_sub(2) as usize);
    let left_style = if app.status.is_empty() {
        Style::default().fg(theme.dim)
    } else {
        Style::default().fg(theme.fg)
    };
    frame.render_widget(Paragraph::new(Span::styled(left, left_style)), cols[0]);
    frame.render_widget(
        Paragraph::new(Span::styled(
            summary,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .alignment(Alignment::Right),
        cols[1],
    );
}

fn draw_help_overlay(frame: &mut Frame, area: Rect, app: &App) {
    let theme = theme_of(app);
    let rows: [(&str, &str); 15] = [
        (
            "j / k · ↑ / ↓",
            i18n::t(
                "Move selection / queue cursor",
                "Mover selección / cursor de la cola",
            ),
        ),
        (
            "Enter",
            i18n::t(
                "Open folder / play track or queue item",
                "Abrir carpeta / reproducir pista o cola",
            ),
        ),
        (
            "← / Backspace · h",
            i18n::t("Go up a directory", "Subir un directorio"),
        ),
        (
            "→ · l",
            i18n::t(
                "Open folder / play track",
                "Abrir carpeta / reproducir pista",
            ),
        ),
        ("/", i18n::t("Filter by name", "Filtrar por nombre")),
        ("Space", i18n::t("Pause / resume", "Pausa / reanudar")),
        ("s", i18n::t("Stop", "Detener")),
        (
            "n / p",
            i18n::t("Next / previous track", "Pista siguiente / anterior"),
        ),
        (
            "+ / -",
            i18n::t("Volume up / down", "Subir / bajar volumen"),
        ),
        (
            ", / .",
            i18n::t("Seek -5s / +5s", "Retroceder -5s / avanzar +5s"),
        ),
        (
            "d",
            i18n::t(
                "Cycle random (off / album / global)",
                "Alternar aleatorio (no / álbum / global)",
            ),
        ),
        ("r", i18n::t("Toggle repeat", "Alternar repetición")),
        (
            "1 / 2 / 9 · Tab",
            i18n::t(
                "Browser / Now Playing / Settings",
                "Navegador / Reproduciendo / Ajustes",
            ),
        ),
        ("q · Ctrl+C", i18n::t("Quit", "Salir")),
        (
            "?",
            i18n::t("Toggle this help", "Mostrar/ocultar esta ayuda"),
        ),
    ];

    let key_w = rows.iter().map(|(k, _)| width_of(k)).max().unwrap_or(0);
    let desc_w = rows.iter().map(|(_, d)| width_of(d)).max().unwrap_or(0);
    let box_w = ((key_w + 3 + desc_w + 4) as u16).min(area.width);
    let box_h = ((rows.len() as u16) + 4).min(area.height);
    let rect = Rect {
        x: area.x + area.width.saturating_sub(box_w) / 2,
        y: area.y + area.height.saturating_sub(box_h) / 2,
        width: box_w,
        height: box_h,
    };
    // En terminales angostas la descripción se recorta con "…" en vez de
    // quedar cortada a mitad de palabra.
    let desc_max = box_w
        .saturating_sub(2)
        .saturating_sub(key_w as u16)
        .saturating_sub(3) as usize;

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary))
        .title(Span::styled(
            i18n::t(" Keybindings ", " Atajos "),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let max_rows = inner.height.saturating_sub(2) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (k, d) in rows.iter().take(max_rows) {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{k:<key_w$}"),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(truncate_end(d, desc_max), Style::default().fg(theme.fg)),
        ]));
    }
    if inner.height as usize > max_rows {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            i18n::t(
                "Press any key to close",
                "Pulsa cualquier tecla para cerrar",
            ),
            Style::default().fg(theme.dim),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn fmt_duration(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::View;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::sync::mpsc;

    fn fixture() -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("fuskyom-ui-test-{}", std::process::id()));
        let album = base.join("A Very Long Album Name - Some Extremely Long Artist Name (2024)");
        std::fs::create_dir_all(&album).unwrap();
        for name in [
            "01 - First Track With A Really Long Title That Should Be Truncated Somewhere.mp3",
            "02 - Second.mp3",
        ] {
            std::fs::File::create(album.join(name)).unwrap();
        }
        std::fs::create_dir_all(base.join("Empty Folder")).unwrap();
        (base, album)
    }

    fn make_app(base: &std::path::Path) -> App {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(vec![base.to_path_buf()], tx);
        app.theme_idx = 0;
        app.selected = 0;
        app
    }

    fn render(app: &mut App, w: u16, h: u16) -> String {
        let scope = ScopeBuffer::new();
        render_with_scope(app, w, h, &scope)
    }

    fn render_with_scope(app: &mut App, w: u16, h: u16, scope: &ScopeBuffer) -> String {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, app, scope)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        if let Ok(dir) = std::env::var("FUSKYOM_UI_DUMP") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(format!("{dir}/{:?}_{}x{}.txt", app.view, w, h), &out);
        }
        out
    }

    #[test]
    fn narrow_browser_is_compact_and_truncates_long_names() {
        let (base, _) = fixture();
        let mut app = make_app(&base);
        let out = render(&mut app, 80, 24);
        assert!(
            !out.contains("Terminal Music Player"),
            "brand hidden at 80 cols"
        );
        assert!(out.contains("1 Browser"));
        assert!(out.contains('…'), "long folder names are ellipsized");
        assert!(
            !out.contains("Preview"),
            "no preview pane on narrow terminals"
        );
    }

    #[test]
    fn wide_browser_shows_preview_with_metadata() {
        let (base, _) = fixture();
        let mut app = make_app(&base);
        let out = render(&mut app, 124, 34);
        assert!(out.contains("Preview"));
        assert!(out.contains("A Very Long Album Name"));
        assert!(out.contains("Some Extremely Long Artist Name"));
        assert!(out.contains("tracks"));
        // A 124x34 la cabecera muestra el logo braille en lugar de la leyenda.
        assert!(out.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)));
        assert!(!out.contains("Terminal Music Player"));
        // El resumen de reproducción vive ahora en la barra inferior derecha.
        assert!(out.contains("Stopped"));
        assert!(out.contains("vol 100%"));
        assert!(out.contains("repeat off"));
        assert!(out.contains("random off"));
    }

    #[test]
    fn playback_summary_shrinks_on_small_terminals() {
        let (base, _) = fixture();
        let mut app = make_app(&base);
        let small = render(&mut app, 50, 16);
        assert!(small.contains("100%"));
        assert!(small.contains("rep off"));
        assert!(small.contains("rnd off"));

        let tiny = render(&mut app, 28, 12);
        assert!(tiny.contains("100%"));
    }

    #[test]
    fn now_playing_stacks_on_narrow_and_splits_on_wide() {
        let (base, album) = fixture();
        let mut app = make_app(&base);
        let track = album.join(
            "01 - First Track With A Really Long Title That Should Be Truncated Somewhere.mp3",
        );
        app.current_meta = app.meta.get(&track);
        app.current_track = Some(track.clone());
        app.queue = vec![track.clone(), album.join("02 - Second.mp3")];
        app.queue_pos = Some(0);
        app.view = View::NowPlaying;

        let narrow = render(&mut app, 72, 28);
        assert!(narrow.contains("Album Art"));
        assert!(narrow.contains("Track"));
        assert!(narrow.contains("Queue"));
        assert!(narrow.contains("…"), "long track titles are ellipsized");

        let wide = render(&mut app, 136, 36);
        assert!(wide.contains("Queue · 2"));
        assert!(wide.contains("Some Extremely Long Artist Name"));
    }

    #[test]
    fn settings_reflows_and_help_overlay_renders() {
        let (base, _) = fixture();
        let mut app = make_app(&base);
        app.view = View::Settings;

        let narrow = render(&mut app, 80, 24);
        assert!(narrow.contains("Default music directories"));
        assert!(
            !narrow.contains("buymeacoffee.com"),
            "donation hidden when narrow"
        );

        let wide = render(&mut app, 124, 44);
        assert!(wide.contains("buymeacoffee.com/daveness"));

        app.show_help = true;
        let help = render(&mut app, 90, 30);
        assert!(help.contains("Keybindings"));
        assert!(help.contains("Press any key to close"));
    }

    #[test]
    fn queue_cursor_row_is_highlighted() {
        let (base, album) = fixture();
        let mut app = make_app(&base);
        let a = album.join(
            "01 - First Track With A Really Long Title That Should Be Truncated Somewhere.mp3",
        );
        let b = album.join("02 - Second.mp3");
        app.current_meta = app.meta.get(&a);
        app.current_track = Some(a.clone());
        app.queue = vec![a.clone(), b.clone()];
        app.queue_pos = Some(0);
        app.queue_selected = Some(1);
        app.view = View::NowPlaying;

        let (w, h) = (130u16, 34u16);
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        let scope = ScopeBuffer::new();
        terminal.draw(|f| draw(f, &mut app, &scope)).unwrap();
        let buf = terminal.backend().buffer();

        let mut found = None;
        for y in 0..h {
            for x in 0..w {
                let needle = "02 - Second";
                let mut ok = true;
                for (i, ch) in needle.chars().enumerate() {
                    let cx = x + i as u16;
                    if cx >= w || buf[(cx, y)].symbol() != ch.to_string() {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    found = Some((x, y));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let (x, y) = found.expect("second queue row visible");
        let cell = &buf[(x, y)];
        assert_eq!(cell.bg, THEMES[0].highlight_bg, "cursor row highlighted");
    }

    #[test]
    fn renders_at_many_terminal_sizes_without_panicking() {
        let (base, album) = fixture();
        let sizes = [
            (40u16, 12u16),
            (50, 15),
            (60, 20),
            (72, 20),
            (80, 24),
            (90, 24),
            (100, 28),
            (120, 30),
            (136, 36),
            (160, 45),
            (200, 55),
        ];
        for (w, h) in sizes {
            let mut app = make_app(&base);
            let out = render(&mut app, w, h);
            assert!(!out.trim().is_empty(), "browser empty at {w}x{h}");

            let track = album.join(
                "01 - First Track With A Really Long Title That Should Be Truncated Somewhere.mp3",
            );
            app.current_meta = app.meta.get(&track);
            app.current_track = Some(track.clone());
            app.queue = vec![track.clone(), album.join("02 - Second.mp3")];
            app.queue_pos = Some(0);
            app.queue_selected = Some(1);
            app.view = View::NowPlaying;
            let out = render(&mut app, w, h);
            assert!(out.contains("Track"), "track panel missing at {w}x{h}");

            app.view = View::Settings;
            let out = render(&mut app, w, h);
            assert!(
                out.contains("Default music directories"),
                "settings panel missing at {w}x{h}"
            );

            app.show_help = true;
            let out = render(&mut app, w, h);
            assert!(!out.trim().is_empty(), "help overlay empty at {w}x{h}");
            app.show_help = false;
        }
    }

    #[test]
    fn visualizer_styles_render_real_audio_and_scope_braille() {
        use crate::app::PlayState;
        use crate::scope::SampleTap;
        use rodio::buffer::SamplesBuffer;

        let (base, album) = fixture();
        let mut app = make_app(&base);
        let track = album.join("02 - Second.mp3");
        app.current_meta = app.meta.get(&track);
        app.current_track = Some(track.clone());
        app.queue = vec![track.clone()];
        app.queue_pos = Some(0);
        app.view = View::NowPlaying;
        app.show_visualizer = true;
        app.play_state = PlayState::Playing;

        // Señal de prueba: seno de 440 Hz a 44.1 kHz, 200 ms.
        let scope = ScopeBuffer::new_handle();
        let pcm: Vec<i16> = (0..8820)
            .map(|n| {
                let t = n as f32 / 44_100.0;
                ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 24_000.0) as i16
            })
            .collect();
        let _: Vec<i16> =
            SampleTap::new(SamplesBuffer::new(1, 44_100, pcm), scope.clone()).collect();

        // Estilo osciloscopio: título con lectura y trazo braille real.
        app.vis_style = 2;
        let out = render_with_scope(&mut app, 150, 52, &scope);
        assert!(out.contains("Oscilloscope"), "título del osciloscopio");
        assert!(out.contains("44.1 kHz"));
        assert!(out.contains("dBFS"));
        assert!(
            out.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)),
            "el osciloscopio debe dibujar braille"
        );

        // Barras y sparkline no deben fallar con señal real.
        for style in [0usize, 1] {
            app.vis_style = style;
            let out = render_with_scope(&mut app, 150, 52, &scope);
            assert!(out.contains("Album Art"));
        }

        // Sin señal el osciloscopio muestra "no signal" (solo la línea cero).
        let empty = ScopeBuffer::new();
        app.vis_style = 2;
        let out = render_with_scope(&mut app, 150, 52, &empty);
        assert!(out.contains("no signal"));
        assert!(!out.contains("dBFS"));
    }

    #[test]
    fn header_has_ascii_icons_and_logo_centered_on_full_width() {
        let (base, _) = fixture();
        let mut app = make_app(&base);
        let (w, h) = (130u16, 40u16);
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        let scope = ScopeBuffer::new();
        terminal.draw(|f| draw(f, &mut app, &scope)).unwrap();
        let buf = terminal.backend().buffer();

        // El logo queda centrado respecto al ancho completo del terminal.
        let lx = (w - crate::logo::LOGO_WIDTH) / 2;
        for (r, line) in crate::logo::lines().iter().enumerate() {
            let mut x = lx;
            for span in &line.spans {
                for ch in span.content.chars() {
                    assert_eq!(
                        buf[(x, r as u16)].symbol(),
                        ch.to_string(),
                        "logo en x={x}, y={r}"
                    );
                    x += width_of(&ch.to_string()) as u16;
                }
            }
        }

        // Las tres pestañas muestran su etiqueta y su icono ASCII.
        let out = render(&mut app, w, h);
        assert!(out.contains("1 Browser"));
        assert!(out.contains("2 Now Playing"));
        assert!(out.contains("9 Settings"));
        for icon in [ICON_FOLDER, ICON_PLAY, ICON_GEAR] {
            assert!(
                out.lines().take(3).collect::<String>().contains(icon[0]),
                "icono {icon:?} visible en la cabecera"
            );
        }
    }

    #[test]
    fn wide_chars_become_ascii_only_when_cosmic_term() {
        let cjk = "10 Million - マクロスMACROSS";
        let replaced = replace_wide(cjk);
        assert_eq!(replaced, "10 Million - ????????MACROSS");
        assert_eq!(
            width_of(&replaced),
            width_of(cjk),
            "el reemplazo conserva el ancho en celdas"
        );
        assert_eq!(replace_wide("📁 Album ASCII"), "📁 Album ASCII");
        assert_eq!(
            sanitize_wide_for(cjk, false),
            cjk,
            "fuera de cosmic-term no se toca"
        );
    }

    #[test]
    fn clip_text_never_exceeds_limits() {
        let text = Text::from(vec![
            Line::from("░▒▓█░▒▓█░▒▓█░▒▓█"),
            Line::from("short"),
            Line::from("third"),
        ]);
        let clipped = clip_text(text, 8, 2);
        assert_eq!(clipped.lines.len(), 2, "altura recortada");
        for line in &clipped.lines {
            assert!(line.width() <= 8, "ancho recortado: {}", line.width());
        }
    }
}
