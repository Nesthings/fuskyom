#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! fuskyom-crt: host CRT para fuskyom (o cualquier TUI).
//!
//! Lanza el programa en un PTY (ConPTY en Windows), emula la terminal con vt100
//! y dibuja el resultado en una ventana con un postproceso CRT (curvatura,
//! scanlines, bloom/fósforo, aberración cromática, ruido, viñeta, persistencia).
//!
//! Uso:
//!   fuskyom-crt [opciones] [--] [args para fuskyom]
//! Opciones:
//!   --headless            renderiza un PNG y sale (sin ventana)
//!   --out RUTA            salida del PNG en headless (def: /tmp/fuskyom-crt.png)
//!   --cols N --rows N     tamaño terminal en headless (def: 112x34)
//!   --wait SEGS           espera antes de capturar en headless (def: 1.8)
//!   --keys TEXTO          teclas a enviar antes de capturar (soporta \r \t \x1b)
//!   --phosphor amber|green|white|color
//!   --font-px N           tamaño de fuente (def: 18)
//!   --no-crt              desactiva el efecto CRT
//!   --bin RUTA            binario a lanzar (def: $FUSKYOM_BIN o "fuskyom")

mod render;
mod session;

use anyhow::Result;
use eframe::egui;
use render::{CrtParams, TermRenderer};
use session::PtySession;
use std::io::Write as IoWrite;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static LOG: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

fn log_path() -> PathBuf {
    std::env::temp_dir().join("fuskyom-crt.log")
}

fn log_init() {
    if let Ok(f) = std::fs::File::create(log_path()) {
        let _ = LOG.set(Mutex::new(f));
    }
}

/// Escribe una línea al log de diagnóstico (%TEMP%\fuskyom-crt.log).
pub fn log_line(msg: &str) {
    if let Some(m) = LOG.get() {
        if let Ok(mut f) = m.lock() {
            let _ = writeln!(f, "{msg}");
            let _ = f.flush();
        }
    }
}

fn cfg_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("fuskyom"))
}

fn read_style_file() -> Option<usize> {
    let path = cfg_dir()?.join("crt_style.txt");
    let v: usize = std::fs::read_to_string(path).ok()?.trim().parse().ok()?;
    if v < render::STYLE_NAMES.len() {
        Some(v)
    } else {
        None
    }
}

fn write_style_file(idx: usize) {
    let Some(dir) = cfg_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        dir.join("crt_style.txt"),
        idx.min(render::STYLE_NAMES.len() - 1).to_string(),
    );
}

fn read_language_es() -> bool {
    cfg_dir()
        .map(|d| d.join("language.txt"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|v| matches!(v.trim(), "es" | "ES" | "1"))
        .unwrap_or(false)
}

fn read_curv_file() -> Option<f32> {
    let path = cfg_dir()?.join("crt_curvature.txt");
    let pct: f32 = std::fs::read_to_string(path).ok()?.trim().parse().ok()?;
    Some((pct / 100.0).clamp(0.0, 0.4))
}

fn write_curv_file(curv: f32) {
    let Some(dir) = cfg_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let pct = (curv * 100.0).round().clamp(0.0, 40.0) as i32;
    let _ = std::fs::write(dir.join("crt_curvature.txt"), pct.to_string());
}

/// (estilo, params) iniciales a partir de --style/--curvature/--phosphor y de
/// los archivos de configuración que escribe también fuskyom en Settings.
fn initial_params(cli: &Cli) -> (usize, CrtParams) {
    let style = cli
        .style
        .as_deref()
        .and_then(render::style_index)
        .or_else(read_style_file)
        .unwrap_or(0)
        .min(render::STYLE_NAMES.len() - 1);
    let mut p = CrtParams::default();
    p.apply_style(style);
    if let Some(c) = cli.curvature {
        p.curvature = c.clamp(0.0, 0.4);
    } else if let Some(c) = read_curv_file() {
        p.curvature = c;
    }
    if !cli.phosphor.is_empty() {
        p.set_phosphor(&cli.phosphor);
    }
    (style, p)
}

/// Últimas líneas del log de stderr del hijo fuskyom (lo redirige él mismo).
fn stderr_log_tail() -> String {
    let p = std::env::temp_dir().join("fuskyom-stderr.log");
    match std::fs::read_to_string(p) {
        Ok(s) => {
            let tail: String = s
                .chars()
                .rev()
                .take(1500)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            format!("--- fuskyom-stderr.log (final) ---\n{tail}")
        }
        Err(e) => format!("(no se pudo leer fuskyom-stderr.log: {e})"),
    }
}

struct Cli {
    headless: bool,
    out: String,
    cols: u16,
    rows: u16,
    wait: f32,
    keys: Option<String>,
    phosphor: String,
    style: Option<String>,
    curvature: Option<f32>,
    fullscreen: bool,
    font_px: usize,
    no_crt: bool,
    bin: String,
    child_args: Vec<String>,
}

fn parse_cli() -> Cli {
    let mut cli = Cli {
        headless: false,
        out: "/tmp/fuskyom-crt.png".into(),
        cols: 112,
        rows: 34,
        wait: 1.8,
        keys: None,
        phosphor: String::new(),
        style: None,
        curvature: None,
        fullscreen: false,
        font_px: 18,
        no_crt: false,
        bin: std::env::var("FUSKYOM_BIN").unwrap_or_else(|_| "fuskyom".into()),
        child_args: Vec::new(),
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let mut after_dd = false;
    while i < args.len() {
        let a = &args[i];
        if after_dd {
            cli.child_args.push(a.clone());
            i += 1;
            continue;
        }
        let next = |i: &mut usize, args: &Vec<String>| -> String {
            *i += 1;
            args.get(*i).cloned().unwrap_or_default()
        };
        match a.as_str() {
            "--" => after_dd = true,
            "--headless" => cli.headless = true,
            "--no-crt" => cli.no_crt = true,
            "--out" => cli.out = next(&mut i, &args),
            "--cols" => cli.cols = next(&mut i, &args).parse().unwrap_or(112),
            "--rows" => cli.rows = next(&mut i, &args).parse().unwrap_or(34),
            "--wait" => cli.wait = next(&mut i, &args).parse().unwrap_or(1.8),
            "--keys" => cli.keys = Some(next(&mut i, &args)),
            "--phosphor" => cli.phosphor = next(&mut i, &args),
            "--style" => cli.style = Some(next(&mut i, &args)),
            "--curvature" => cli.curvature = next(&mut i, &args).parse().ok(),
            "--fullscreen" => cli.fullscreen = true,
            "--font-px" => cli.font_px = next(&mut i, &args).parse().unwrap_or(18),
            "--bin" => cli.bin = next(&mut i, &args),
            _ if a.starts_with("--") => {
                eprintln!("opción desconocida: {a}");
            }
            _ => cli.child_args.push(a.clone()),
        }
        i += 1;
    }
    cli
}

/// Si no se indicó --bin ni FUSKYOM_BIN, busca `fuskyom(.exe)` junto a este
/// ejecutable (para abrir fuskyom-crt.exe directamente, sin terminal).
fn resolve_bin(bin: &str) -> String {
    if bin != "fuskyom" {
        return bin.to_string();
    }
    let name = if cfg!(windows) {
        "fuskyom.exe"
    } else {
        "fuskyom"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join(name);
            if cand.exists() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    bin.to_string()
}

fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            match b[i + 1] {
                b'r' => out.push(b'\r'),
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'e' | b'E' => out.push(0x1b),
                b'x' if i + 4 <= b.len() => {
                    if let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16) {
                        out.push(v);
                        i += 4;
                        continue;
                    }
                    out.push(b'x');
                }
                c => out.push(c),
            }
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn headless(cli: &Cli) -> Result<()> {
    log_line(&format!(
        "headless: bin={:?} args={:?} cols={} rows={}",
        cli.bin, cli.child_args, cli.cols, cli.rows
    ));
    let bin = resolve_bin(&cli.bin);
    log_line(&format!("headless: bin resuelto={bin:?}"));
    let mut sess = PtySession::spawn(&bin, &cli.child_args, cli.cols, cli.rows, 0)?;
    log_line(&format!("headless: pid={:?}", sess.child_pid()));
    std::thread::sleep(Duration::from_secs_f32(cli.wait));
    if let Some(k) = &cli.keys {
        sess.write(&unescape(k));
        std::thread::sleep(Duration::from_secs_f32(1.2));
    }
    let total = sess.bytes.load(Ordering::Relaxed);
    log_line(&format!(
        "headless: bytes={} eof={} exit={:?}",
        total,
        sess.eof.load(Ordering::Relaxed),
        sess.poll_exit()
    ));
    if total == 0 {
        eprintln!(
            "AVISO: el proceso hijo no envió ningún byte al PTY.\n{}",
            stderr_log_tail()
        );
    }
    let (style_idx, mut params) = initial_params(cli);
    if cli.no_crt {
        params.enabled = false;
    }
    eprintln!(
        "{}: {} · {} {:.2}",
        if read_language_es() {
            "Estilo CRT"
        } else {
            "CRT style"
        },
        render::STYLE_NAMES[style_idx],
        if read_language_es() {
            "curvatura"
        } else {
            "curvature"
        },
        params.curvature
    );
    let mut rend = TermRenderer::new(cli.font_px);
    let (w, h) = (cli.cols as usize * rend.cw, cli.rows as usize * rend.ch);
    rend.resize(w, h);
    {
        let p = sess.parser.lock().unwrap();
        rend.render_screen(p.screen(), cli.cols, cli.rows);
    }
    let mut rgba = Vec::new();
    rend.apply_crt(&params, 1.0, &mut rgba);
    image::save_buffer(
        &cli.out,
        &rgba,
        w as u32,
        h as u32,
        image::ExtendedColorType::Rgba8,
    )?;
    println!("{}x{} -> {} ({} bytes)", w, h, cli.out, rgba.len());
    Ok(())
}

// ---------------------------------------------------------------------------
// GUI (eframe/egui)
// ---------------------------------------------------------------------------

struct CrtApp {
    sess: PtySession,
    rend: TermRenderer,
    params: CrtParams,
    tex: Option<egui::TextureHandle>,
    rgba: Vec<u8>,
    t0: Instant,
    cols: u16,
    rows: u16,
    font_px: usize,
    show_controls: bool,
    fps_t: Instant,
    frames: u32,
    fps: f32,
    exit: Option<u32>,
    exit_logged: bool,
    style_idx: usize,
    last_cfg_poll: Instant,
    fullscreen: bool,
    pending_fullscreen: bool,
    lang_es: bool,
}

impl CrtApp {
    fn new(cc: &eframe::CreationContext<'_>, cli: &Cli) -> Self {
        let font_px = cli.font_px;
        let mut rend = TermRenderer::new(font_px);
        let cols = cli.cols.max(40);
        let rows = cli.rows.max(12);
        let bin = resolve_bin(&cli.bin);
        let sess = PtySession::spawn(&bin, &cli.child_args, cols, rows, 0)
            .expect("no se pudo lanzar el proceso hijo en el PTY");
        let (style_idx, mut params) = initial_params(cli);
        if cli.no_crt {
            params.enabled = false;
        }
        let mut style = (*cc.egui_ctx.style()).clone();
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        cc.egui_ctx.set_style(style);
        let w = cols as usize * rend.cw;
        let h = rows as usize * rend.ch;
        rend.resize(w, h);
        Self {
            sess,
            rend,
            params,
            tex: None,
            rgba: Vec::new(),
            t0: Instant::now(),
            cols,
            rows,
            font_px,
            show_controls: true,
            fps_t: Instant::now(),
            frames: 0,
            fps: 0.0,
            exit: None,
            exit_logged: false,
            style_idx,
            last_cfg_poll: Instant::now(),
            fullscreen: cli.fullscreen,
            pending_fullscreen: cli.fullscreen,
            lang_es: read_language_es(),
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            match ev {
                egui::Event::Text(t) => {
                    if t.chars().any(|c| !c.is_control()) {
                        self.sess.write(t.as_bytes());
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    use egui::Key as K;
                    let ctrl = modifiers.ctrl || modifiers.command;
                    let mut send: Option<Vec<u8>> = None;
                    match key {
                        K::Enter => send = Some(b"\r".to_vec()),
                        K::Backspace => send = Some(b"\x7f".to_vec()),
                        K::Tab => send = Some(b"\t".to_vec()),
                        K::Escape => send = Some(b"\x1b".to_vec()),
                        K::ArrowUp => send = Some(b"\x1b[A".to_vec()),
                        K::ArrowDown => send = Some(b"\x1b[B".to_vec()),
                        K::ArrowRight => send = Some(b"\x1b[C".to_vec()),
                        K::ArrowLeft => send = Some(b"\x1b[D".to_vec()),
                        K::Home => send = Some(b"\x1b[H".to_vec()),
                        K::End => send = Some(b"\x1b[F".to_vec()),
                        K::PageUp => send = Some(b"\x1b[5~".to_vec()),
                        K::PageDown => send = Some(b"\x1b[6~".to_vec()),
                        K::Insert => send = Some(b"\x1b[2~".to_vec()),
                        K::Delete => send = Some(b"\x1b[3~".to_vec()),
                        K::F1 => send = Some(b"\x1bOP".to_vec()),
                        K::F2 => send = Some(b"\x1bOQ".to_vec()),
                        K::F3 => send = Some(b"\x1bOR".to_vec()),
                        K::F4 => send = Some(b"\x1bOS".to_vec()),
                        K::F5 => send = Some(b"\x1b[15~".to_vec()),
                        K::F6 => send = Some(b"\x1b[17~".to_vec()),
                        K::F7 => send = Some(b"\x1b[18~".to_vec()),
                        K::F8 => send = Some(b"\x1b[19~".to_vec()),
                        K::F9 => send = Some(b"\x1b[20~".to_vec()),
                        K::F10 => {
                            self.show_controls = !self.show_controls;
                        }
                        K::F11 => {
                            self.fullscreen = !self.fullscreen;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                                self.fullscreen,
                            ));
                        }
                        K::F12 => send = Some(b"\x1b[24~".to_vec()),
                        _ => {
                            if ctrl {
                                if let Some(ch) = key_char(key) {
                                    let b = (ch as u8).to_ascii_lowercase();
                                    if b.is_ascii_lowercase() {
                                        send = Some(vec![b & 0x1f]);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(bytes) = send {
                        self.sess.write(&bytes);
                    }
                }
                _ => {}
            }
        }
    }
}

fn key_char(k: egui::Key) -> Option<char> {
    use egui::Key as K;
    Some(match k {
        K::A => 'a',
        K::B => 'b',
        K::C => 'c',
        K::D => 'd',
        K::E => 'e',
        K::F => 'f',
        K::G => 'g',
        K::H => 'h',
        K::I => 'i',
        K::J => 'j',
        K::K => 'k',
        K::L => 'l',
        K::M => 'm',
        K::N => 'n',
        K::O => 'o',
        K::P => 'p',
        K::Q => 'q',
        K::R => 'r',
        K::S => 's',
        K::T => 't',
        K::U => 'u',
        K::V => 'v',
        K::W => 'w',
        K::X => 'x',
        K::Y => 'y',
        K::Z => 'z',
        _ => return None,
    })
}

impl eframe::App for CrtApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.exit.is_none() {
            if let Some(code) = self.sess.poll_exit() {
                log_line(&format!(
                    "gui: el hijo terminó con código {} (bytes={}, eof={})",
                    code,
                    self.sess.bytes.load(Ordering::Relaxed),
                    self.sess.eof.load(Ordering::Relaxed)
                ));
                self.exit = Some(code);
            }
        }
        self.handle_input(ctx);
        if self.pending_fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            self.pending_fullscreen = false;
        }
        // Sincroniza con los ajustes de fuskyom (Settings -> CRT style/curvature).
        if self.last_cfg_poll.elapsed() >= Duration::from_millis(450) {
            self.last_cfg_poll = Instant::now();
            if let Some(idx) = read_style_file() {
                if idx != self.style_idx {
                    self.style_idx = idx;
                    self.params.apply_style(idx);
                    write_curv_file(self.params.curvature);
                    log_line(&format!(
                        "config: estilo CRT -> {idx} ({})",
                        render::STYLE_NAMES[idx]
                    ));
                }
            }
            if let Some(c) = read_curv_file() {
                if (c - self.params.curvature).abs() > 0.006 {
                    self.params.curvature = c;
                    log_line(&format!("config: CRT curvature -> {:.2}", c));
                }
            }
            let es = read_language_es();
            if es != self.lang_es {
                self.lang_es = es;
                log_line(&format!(
                    "config: language -> {}",
                    if es { "es" } else { "en" }
                ));
            }
        }
        let es = self.lang_es;
        let tr = move |en: &'static str, sp: &'static str| if es { sp } else { en };

        egui::Window::new("CRT")
            .open(&mut self.show_controls)
            .default_pos([12.0, 12.0])
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("Style", "Estilo"));
                    let cur = render::STYLE_NAMES
                        .get(self.style_idx)
                        .copied()
                        .unwrap_or("IBM 3278");
                    egui::ComboBox::from_id_salt("crt_style")
                        .selected_text(cur)
                        .show_ui(ui, |ui| {
                            for (i, name) in render::STYLE_NAMES.iter().enumerate() {
                                if ui.selectable_label(self.style_idx == i, *name).clicked() {
                                    self.style_idx = i;
                                    self.params.apply_style(i);
                                    write_style_file(i);
                                    write_curv_file(self.params.curvature);
                                    log_line(&format!("ui: estilo CRT -> {i} ({name})"));
                                }
                            }
                        });
                });
                let fs_label = if self.fullscreen {
                    tr("Exit fullscreen (F11)", "Salir de pantalla completa (F11)")
                } else {
                    tr("Fullscreen (F11)", "Pantalla completa (F11)")
                };
                if ui.button(fs_label).clicked() {
                    self.fullscreen = !self.fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
                }
                ui.horizontal(|ui| {
                    ui.label(tr("Phosphor", "Fósforo"));
                    for name in ["amber", "green", "white", "color"] {
                        if ui.button(name).clicked() {
                            self.params.set_phosphor(name);
                        }
                    }
                });
                ui.checkbox(&mut self.params.enabled, tr("CRT enabled", "CRT activado"));
                if ui
                    .add(
                        egui::Slider::new(&mut self.params.curvature, 0.0..=0.35)
                            .text(tr("curvature", "curvatura")),
                    )
                    .changed()
                {
                    write_curv_file(self.params.curvature);
                }
                ui.add(egui::Slider::new(&mut self.params.scanlines, 0.0..=1.0).text("scanlines"));
                ui.add(egui::Slider::new(&mut self.params.glow, 0.0..=1.5).text("bloom"));
                ui.add(
                    egui::Slider::new(&mut self.params.chroma, 0.0..=0.006)
                        .text(tr("chroma", "croma")),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.noise, 0.0..=0.2).text(tr("noise", "ruido")),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.flicker, 0.0..=0.1)
                        .text(tr("flicker", "parpadeo")),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.vignette, 0.0..=0.8)
                        .text(tr("vignette", "viñeta")),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.persistence, 0.0..=0.92)
                        .text(tr("phosphor", "fósforo")),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.tint_strength, 0.0..=1.0)
                        .text(tr("tint", "tinte")),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.brightness, 0.5..=2.0)
                        .text(tr("brightness", "brillo")),
                );
                let mut fpx = self.font_px as f32;
                let before = self.font_px;
                if ui
                    .add(
                        egui::Slider::new(&mut fpx, 12.0..=28.0)
                            .step_by(1.0)
                            .text(tr("font", "fuente")),
                    )
                    .changed()
                {
                    self.font_px = fpx as usize;
                }
                if self.font_px != before {
                    self.rend = TermRenderer::new(self.font_px);
                    self.rend.resize(
                        self.cols as usize * self.rend.cw,
                        self.rows as usize * self.rend.ch,
                    );
                }
                ui.horizontal(|ui| {
                    ui.label(format!("{}x{}", self.cols, self.rows));
                    ui.label(format!("{:.0} fps", self.fps));
                });
                ui.label(tr(
                    "F10: hide/show this panel · F11: fullscreen",
                    "F10: ocultar/mostrar este panel · F11: pantalla completa",
                ));
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let cw = self.rend.cw as f32;
                let ch = self.rend.ch as f32;
                let new_cols = ((rect.width() / cw).floor() as i64).clamp(20, 400) as u16;
                let new_rows = ((rect.height() / ch).floor() as i64).clamp(5, 200) as u16;
                if new_cols != self.cols || new_rows != self.rows {
                    self.cols = new_cols;
                    self.rows = new_rows;
                    self.sess.resize(new_cols, new_rows);
                    self.rend.resize(
                        new_cols as usize * self.rend.cw,
                        new_rows as usize * self.rend.ch,
                    );
                }

                let t_a = Instant::now();
                {
                    let p = self.sess.parser.lock().unwrap();
                    self.rend.render_screen(p.screen(), self.cols, self.rows);
                }
                let t_b = Instant::now();
                let time = self.t0.elapsed().as_secs_f32();
                let params = self.params;
                self.rend.apply_crt(&params, time, &mut self.rgba);
                let t_c = Instant::now();
                if std::env::var("FUSKYOM_CRT_FPS").is_ok() && self.frames % 10 == 0 {
                    eprintln!("scr={:?} crt={:?}", t_b - t_a, t_c - t_b);
                }
                let (w, h) = (self.rend.w, self.rend.h);
                if w > 0 && h > 0 {
                    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &self.rgba);
                    match &mut self.tex {
                        Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                        None => {
                            self.tex =
                                Some(ctx.load_texture("crt", img, egui::TextureOptions::LINEAR));
                        }
                    }
                    if let Some(t) = &self.tex {
                        ui.painter().image(
                            t.id(),
                            rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                }
            });

        // Si se cerró el panel CRT, deja un botón para volver a abrirlo (F10).
        if !self.show_controls {
            egui::Area::new(egui::Id::new("crt_reopen"))
                .fixed_pos(egui::pos2(10.0, 10.0))
                .show(ctx, |ui| {
                    if ui.button("CRT (F10)").clicked() {
                        self.show_controls = true;
                    }
                });
        }

        // Diagnóstico visible si el hijo muere o no manda nada.
        let total = self.sess.bytes.load(Ordering::Relaxed);
        let stalled = self.t0.elapsed().as_secs_f32() > 3.0 && total == 0;
        if self.exit.is_some() || stalled {
            if !self.exit_logged {
                self.exit_logged = true;
                log_line(&stderr_log_tail());
            }
            egui::Window::new(tr("Process problem", "Problema con el proceso"))
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .resizable(true)
                .show(ctx, |ui| {
                    if let Some(code) = self.exit {
                        ui.label(if es {
                            format!("fuskyom terminó con código {code}.")
                        } else {
                            format!("fuskyom exited with code {code}.")
                        });
                    } else {
                        ui.label(tr(
                            "The process has not sent output to the PTY.",
                            "El proceso no ha enviado salida al PTY.",
                        ));
                    }
                    ui.label(format!(
                        "{} {total} · eof: {}",
                        tr("bytes received:", "bytes recibidos:"),
                        self.sess.eof.load(Ordering::Relaxed)
                    ));
                    if let Ok(fb) = self.sess.first_bytes.lock() {
                        if !fb.is_empty() {
                            ui.label(format!(
                                "{} {:?}",
                                tr("first bytes:", "primeros bytes:"),
                                String::from_utf8_lossy(&fb)
                                    .chars()
                                    .take(200)
                                    .collect::<String>()
                            ));
                        }
                    }
                    ui.label(format!("log: {}", log_path().display()));
                    ui.monospace(stderr_log_tail());
                });
        }

        self.frames += 1;
        let dt = self.fps_t.elapsed().as_secs_f32();
        if dt >= 0.5 {
            self.fps = self.frames as f32 / dt;
            if std::env::var("FUSKYOM_CRT_FPS").is_ok() {
                let (w, h) = (self.rend.w, self.rend.h);
                eprintln!(
                    "fps={:.1} {}x{} t={:.2}",
                    self.fps,
                    w,
                    h,
                    self.t0.elapsed().as_secs_f32()
                );
            }
            self.frames = 0;
            self.fps_t = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

fn main() -> Result<()> {
    let cli = parse_cli();
    log_init();
    log_line(&format!(
        "inicio: os={} arch={} bin={:?} args={:?} headless={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cli.bin,
        cli.child_args,
        cli.headless
    ));
    if cli.headless {
        return headless(&cli);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1160.0, 720.0])
            .with_title("Fuskyom CRT"),
        ..Default::default()
    };
    eframe::run_native(
        "Fuskyom CRT",
        options,
        Box::new(move |cc| Ok(Box::new(CrtApp::new(cc, &cli)))),
    )
    .map_err(|e| anyhow::anyhow!("eframe: {e}"))
}
