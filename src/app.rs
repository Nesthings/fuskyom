use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::art::ArtRenderer;
use crate::config;
use crate::i18n;
use crate::library::{self, Entry};
use crate::metadata::{MetaCache, TrackMeta};
use crate::player::{PlayerCommand, PlayerEvent};
use crate::ui;

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum View {
    Browser,
    NowPlaying,
    Settings,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum SettingsFocus {
    Directories,
    Themes,
    Options,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum RandomMode {
    Off,
    Album,
    Global,
}

/// Generador de números seudoaleatorios muy rápido y ligero basado en el reloj
/// del sistema, para evitar añadir la dependencia externa `rand` al proyecto.
fn random_usize(max: usize) -> usize {
    if max == 0 {
        return 0;
    }
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize ^ d.as_secs() as usize)
        .unwrap_or(0);
    let mut x = nanos;
    if x == 0 {
        x = 1;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    x % max
}

pub struct App {
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    pub selected: usize,
    pub dir_history: HashMap<PathBuf, usize>,

    pub library_roots: Vec<PathBuf>,
    pub at_root_picker: bool,

    pub view: View,
    pub should_quit: bool,

    pub search_active: bool,
    pub search_query: String,

    pub settings_selected: usize,
    pub adding_path: bool,
    pub new_path_input: String,

    pub theme_idx: usize,
    pub theme_selected: usize,
    pub show_visualizer: bool,
    pub vis_style: usize,
    pub crt_style: usize,
    pub crt_curvature: usize,
    pub language: u8,
    pub status_until: Option<Instant>,
    pub settings_focus: SettingsFocus,
    pub options_selected: usize,

    pub queue: Vec<PathBuf>,
    pub queue_pos: Option<usize>,
    /// Cursor del navegador de la cola (vista Now Playing): se mueve con
    /// ↑/↓ y Enter reproduce la pista resaltada.
    pub queue_selected: Option<usize>,

    // Lista caché de todas las canciones en tu disco para el modo Global
    pub global_queue: Vec<PathBuf>,
    /// Canal del escaneo global en segundo plano (None si no hay uno activo).
    global_scan_rx: Option<Receiver<Vec<PathBuf>>>,

    /// Historial de reproducción para que `p` en modos random regrese a la
    /// pista anterior real en vez de elegir otra al azar.
    pub history: Vec<PathBuf>,
    pub history_pos: Option<usize>,

    pub play_state: PlayState,
    pub current_track: Option<PathBuf>,
    pub current_duration: Option<Duration>,
    pub position: Duration,
    pub volume: f32,
    pub repeat: bool,
    pub random_mode: RandomMode,

    pub status: String,
    pub show_help: bool,
    /// Errores de decodificación consecutivos: si se acumulan, se detiene la
    /// reproducción en vez de quedar reintentando pistas corruptas en bucle.
    pub consecutive_errors: u32,
    pub art: ArtRenderer,
    pub meta: MetaCache,
    pub current_meta: TrackMeta,

    cmd_tx: Sender<PlayerCommand>,
}

impl App {
    /// Texto base de la barra de estado (traducido).
    pub fn default_status() -> String {
        i18n::t(
            "Welcome to fuskyom — / to search · ? for keybinds · 9 for Settings",
            "Bienvenido a fuskyom — / para buscar · ? para atajos · 9 para Ajustes",
        )
        .to_string()
    }

    /// Mensajes temporales: vuelven solos al texto base pasados unos segundos.
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
        self.status_until = Some(Instant::now() + Duration::from_secs(4));
    }

    /// Si el mensaje temporal expiró, restaura el texto base.
    pub fn expire_status(&mut self) {
        if let Some(until) = self.status_until {
            if Instant::now() >= until {
                self.status = Self::default_status();
                self.status_until = None;
            }
        }
    }

    pub fn new(library_roots: Vec<PathBuf>, cmd_tx: Sender<PlayerCommand>) -> Self {
        // Clamp por si el archivo de config fue editado a mano con un índice
        // fuera de rango: indexar THEMES sin validar hacía panic.
        let theme_idx = config::load_theme().min(ui::THEMES.len() - 1);
        let mut app = Self {
            cwd: PathBuf::new(),
            entries: Vec::new(),
            selected: 0,
            dir_history: HashMap::new(),
            library_roots,
            at_root_picker: false,
            view: View::Browser,
            should_quit: false,
            search_active: false,
            search_query: String::new(),
            settings_selected: 0,
            adding_path: false,
            new_path_input: String::new(),

            theme_idx,
            theme_selected: theme_idx,
            show_visualizer: config::load_visualizer(),
            vis_style: config::load_vis_style(),
            crt_style: config::load_crt_style(),
            crt_curvature: config::load_crt_curvature(),
            language: {
                let l = config::load_language();
                i18n::set(l);
                l
            },
            status_until: None,
            settings_focus: SettingsFocus::Directories,
            options_selected: 0,

            queue: Vec::new(),
            queue_pos: None,
            queue_selected: None,
            global_queue: Vec::new(),
            global_scan_rx: None,
            history: Vec::new(),
            history_pos: None,
            play_state: PlayState::Stopped,
            current_track: None,
            current_duration: None,
            position: Duration::ZERO,
            volume: 1.0,
            repeat: false,
            random_mode: RandomMode::Off,
            status: Self::default_status(),
            show_help: false,
            consecutive_errors: 0,
            art: ArtRenderer::new(),
            meta: MetaCache::new(),
            current_meta: TrackMeta::default(),
            cmd_tx,
        };

        if app.library_roots.len() > 1 {
            app.show_root_picker();
        } else {
            app.cwd = app
                .library_roots
                .first()
                .cloned()
                .unwrap_or_else(|| PathBuf::from("."));
            app.refresh_entries();
        }
        app
    }

    fn show_root_picker(&mut self) {
        self.at_root_picker = true;
        self.entries = self
            .library_roots
            .iter()
            .map(|p| Entry {
                path: p.clone(),
                name: p.display().to_string(),
                is_dir: true,
            })
            .collect();
        self.selected = self
            .dir_history
            .get(&PathBuf::from("ROOT"))
            .copied()
            .unwrap_or(0);
        self.search_active = false;
        self.search_query.clear();
    }

    fn refresh_entries(&mut self) {
        self.at_root_picker = false;
        self.entries = library::read_dir_sorted(&self.cwd).unwrap_or_default();
        self.selected = self.dir_history.get(&self.cwd).copied().unwrap_or(0);
        self.clamp_selection();
        self.search_active = false;
        self.search_query.clear();
    }

    pub fn visible_entries(&self) -> Vec<&Entry> {
        if self.search_query.is_empty() {
            self.entries.iter().collect()
        } else {
            let q = self.search_query.to_lowercase();
            self.entries
                .iter()
                .filter(|e| e.name.to_lowercase().contains(&q))
                .collect()
        }
    }

    fn clamp_selection(&mut self) {
        let len = self.visible_entries().len();
        self.selected = if len == 0 {
            0
        } else {
            self.selected.min(len - 1)
        };
    }

    pub fn selected_entry(&self) -> Option<Entry> {
        self.visible_entries()
            .get(self.selected)
            .map(|e| (*e).clone())
    }

    pub fn move_selection(&mut self, delta: i32) {
        let len = self.visible_entries().len();
        if len == 0 {
            return;
        }
        let len = len as i32;
        let mut idx = self.selected as i32 + delta;
        idx = idx.clamp(0, len - 1);
        self.selected = idx as usize;
    }

    pub fn toggle_search(&mut self) {
        if self.search_active {
            self.close_search();
        } else {
            self.search_active = true;
            self.search_query.clear();
            self.selected = 0;
            self.view = View::Browser;
        }
    }

    fn close_search(&mut self) {
        self.search_active = false;
        self.search_query.clear();
        self.selected = self.dir_history.get(&self.cwd).copied().unwrap_or(0);
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('/') => self.close_search(),
            KeyCode::Enter => {
                self.search_active = false;
                self.enter_or_play();
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.clamp_selection();
            }
            KeyCode::Down => self.move_selection(1),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Char(c) => {
                self.search_query.push(c);
                self.clamp_selection();
            }
            _ => {}
        }
    }

    pub fn enter_or_play(&mut self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        if entry.is_dir {
            let hist_key = if self.at_root_picker {
                PathBuf::from("ROOT")
            } else {
                self.cwd.clone()
            };
            self.dir_history.insert(hist_key, self.selected);
            self.cwd = entry.path;
            self.refresh_entries();
        } else {
            self.play_from_dir_at(&entry.path);
        }
    }

    pub fn go_up(&mut self) {
        if self.at_root_picker {
            return;
        }
        self.dir_history.insert(self.cwd.clone(), self.selected);
        if self.library_roots.len() > 1 && self.library_roots.iter().any(|r| r == &self.cwd) {
            self.show_root_picker();
            return;
        }
        if let Some(parent) = self.cwd.parent() {
            let parent = parent.to_path_buf();
            self.cwd = parent;
            self.refresh_entries();
        }
    }

    fn play_from_dir_at(&mut self, track: &PathBuf) {
        let dir = track.parent().unwrap_or(&self.cwd);
        let files = library::audio_files_in(dir).unwrap_or_default();
        let start = files.iter().position(|p| p == track).unwrap_or(0);
        self.set_queue(files, start);
        self.play_current_queue_item();

        self.view = View::NowPlaying;
    }

    /// Reemplaza la cola y coloca tanto la pista actual como el cursor del
    /// navegador de la cola en `start` (o los deja vacíos si no hay pistas).
    fn set_queue(&mut self, files: Vec<PathBuf>, start: usize) {
        self.queue = files;
        self.meta.preload(&self.queue);
        if self.queue.is_empty() {
            self.queue_pos = None;
            self.queue_selected = None;
        } else {
            let start = start.min(self.queue.len() - 1);
            self.queue_pos = Some(start);
            self.queue_selected = Some(start);
        }
    }

    fn play_current_queue_item(&mut self) {
        if let Some(pos) = self.queue_pos {
            if let Some(path) = self.queue.get(pos).cloned() {
                self.queue_selected = Some(pos);
                let _ = self.cmd_tx.send(PlayerCommand::Play(path));
            }
        }
    }

    /// Mueve el cursor de la cola (↑/↓ en la vista Now Playing) sin cambiar
    /// lo que suena; Enter reproduce la pista resaltada.
    pub fn move_queue_selection(&mut self, delta: i32) {
        let len = self.queue.len();
        if len == 0 {
            return;
        }
        let current = self
            .queue_selected
            .or(self.queue_pos)
            .unwrap_or(0)
            .min(len - 1) as i32;
        let next = (current + delta).clamp(0, len as i32 - 1);
        self.queue_selected = Some(next as usize);
    }

    pub fn play_selected_queue_item(&mut self) {
        let Some(idx) = self.queue_selected else {
            return;
        };
        if idx < self.queue.len() {
            self.queue_pos = Some(idx);
            self.play_current_queue_item();
        }
    }

    /// Cambia a Now Playing manteniendo el cursor de la cola sobre la pista
    /// actual (o en la primera pista si aún no suena nada).
    fn enter_now_playing(&mut self) {
        self.view = View::NowPlaying;
        if self.queue.is_empty() {
            self.queue_selected = None;
        } else {
            let idx = self
                .queue_selected
                .or(self.queue_pos)
                .unwrap_or(0)
                .min(self.queue.len() - 1);
            self.queue_selected = Some(idx);
        }
    }

    pub fn toggle_pause(&mut self) {
        if self.current_track.is_some() {
            let _ = self.cmd_tx.send(PlayerCommand::TogglePause);
        }
    }

    pub fn stop(&mut self) {
        let _ = self.cmd_tx.send(PlayerCommand::Stop);
        self.play_state = PlayState::Stopped;
        self.current_track = None;
        self.position = Duration::ZERO;
    }

    pub fn next_track(&mut self) {
        match self.random_mode {
            RandomMode::Global => {
                if !self.global_queue.is_empty() {
                    let idx = random_usize(self.global_queue.len());
                    let path = self.global_queue[idx].clone();

                    // Sincronización Total de Contexto
                    // Cuando saltamos a una nueva pista global, actualizamos todo:
                    // la cola de reproducción y el explorador de archivos.
                    if let Some(dir) = path.parent() {
                        self.cwd = dir.to_path_buf();
                        self.refresh_entries();

                        // Resaltamos visualmente la canción en el navegador
                        self.selected = self
                            .entries
                            .iter()
                            .position(|e| e.path == path)
                            .unwrap_or(0);

                        // Cargamos todo el nuevo álbum a la cola para poder seguir navegando en él
                        if let Ok(files) = library::audio_files_in(dir) {
                            let pos = files.iter().position(|p| p == &path).unwrap_or(0);
                            self.set_queue(files, pos);
                        }
                    }

                    let _ = self.cmd_tx.send(PlayerCommand::Play(path));
                } else if self.global_scan_rx.is_some() {
                    self.set_status(i18n::t(
                        "Global library is still scanning…",
                        "La biblioteca global sigue escaneándose…",
                    ));
                } else {
                    self.start_global_scan();
                    self.set_status(i18n::t(
                        "Scanning library for global random…",
                        "Escaneando la biblioteca para el azar global…",
                    ));
                }
            }
            RandomMode::Album => {
                if !self.queue.is_empty() {
                    let idx = random_usize(self.queue.len());
                    self.queue_pos = Some(idx);
                    self.play_current_queue_item();
                }
            }
            RandomMode::Off => {
                if let Some(pos) = self.queue_pos {
                    if pos + 1 < self.queue.len() {
                        self.queue_pos = Some(pos + 1);
                        self.play_current_queue_item();
                    } else if self.repeat && !self.queue.is_empty() {
                        self.queue_pos = Some(0);
                        self.play_current_queue_item();
                    } else {
                        self.stop();
                        self.set_status(i18n::t("End of queue", "Fin de la cola"));
                    }
                }
            }
        }
    }

    pub fn prev_track(&mut self) {
        match self.random_mode {
            // Al azar no existe "la anterior" obvia: se usa el historial real
            // de pistas reproducidas.
            RandomMode::Global | RandomMode::Album => self.play_history_prev(),
            RandomMode::Off => {
                if let Some(pos) = self.queue_pos {
                    if pos > 0 {
                        self.queue_pos = Some(pos - 1);
                        self.play_current_queue_item();
                    }
                }
            }
        }
    }

    /// Reproduce la pista anterior del historial sin volver a añadirla.
    fn play_history_prev(&mut self) {
        let Some(pos) = self.history_pos else {
            return;
        };
        if pos == 0 {
            self.set_status(i18n::t("Start of history", "Inicio del historial"));
            return;
        }
        let target = pos - 1;
        let Some(path) = self.history.get(target).cloned() else {
            return;
        };
        self.history_pos = Some(target);

        if self.random_mode == RandomMode::Global {
            if let Some(dir) = path.parent() {
                self.cwd = dir.to_path_buf();
                self.refresh_entries();
                self.selected = self
                    .entries
                    .iter()
                    .position(|e| e.path == path)
                    .unwrap_or(0);
                if let Ok(files) = library::audio_files_in(dir) {
                    let start = files.iter().position(|p| p == &path).unwrap_or(0);
                    self.set_queue(files, start);
                }
            }
        } else if let Some(i) = self.queue.iter().position(|p| p == &path) {
            self.queue_pos = Some(i);
            self.queue_selected = Some(i);
        } else if let Some(dir) = path.parent() {
            if let Ok(files) = library::audio_files_in(dir) {
                let start = files.iter().position(|p| p == &path).unwrap_or(0);
                self.set_queue(files, start);
            }
        }

        let _ = self.cmd_tx.send(PlayerCommand::Play(path));
    }

    /// Lanza el escaneo de todos los archivos de audio en segundo plano:
    /// pulsar `d` nunca bloquea la interfaz aunque la biblioteca sea enorme.
    fn start_global_scan(&mut self) {
        if self.global_scan_rx.is_some() {
            return;
        }
        let roots = self.library_roots.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let files = library::all_audio_files_global(&roots);
            let _ = tx.send(files);
        });
        self.global_scan_rx = Some(rx);
    }

    /// Recoge resultados de tareas de fondo (por ahora, el escaneo global).
    /// Se llama en cada vuelta del bucle principal.
    pub fn poll_background(&mut self) {
        let Some(rx) = &self.global_scan_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(files) => {
                let count = files.len();
                self.global_queue = files;
                self.global_scan_rx = None;
                self.set_status(format!(
                    "{} · {count} {}",
                    i18n::t("Global random ready", "Azar global listo"),
                    i18n::t("tracks", "pistas")
                ));
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.global_scan_rx = None;
                self.set_status(i18n::t("Global scan failed", "Falló el escaneo global"));
            }
        }
    }

    pub fn adjust_volume(&mut self, delta: f32) {
        self.volume = (self.volume + delta).clamp(0.0, 2.0);
        let _ = self.cmd_tx.send(PlayerCommand::SetVolume(self.volume));
        self.set_status(format!(
            "{}: {:.0}%",
            i18n::t("Volume", "Volumen"),
            self.volume * 100.0
        ));
    }

    pub fn seek_by(&mut self, secs: f32) {
        if self.current_track.is_some() {
            let _ = self.cmd_tx.send(PlayerCommand::SeekBy(secs));
        }
    }

    pub fn on_player_event(&mut self, event: PlayerEvent) {
        match event {
            PlayerEvent::Started { path, duration } => {
                // Historial para `p` en modos random: si la pista llega por
                // navegación hacia atrás ya está apuntada, no se duplica.
                let is_back_nav = self
                    .history_pos
                    .and_then(|i| self.history.get(i))
                    .map(|p| p == &path)
                    .unwrap_or(false);
                if !is_back_nav {
                    if let Some(i) = self.history_pos {
                        self.history.truncate(i + 1);
                    }
                    if self.history.last() != Some(&path) {
                        self.history.push(path.clone());
                    }
                    self.history_pos = Some(self.history.len().saturating_sub(1));
                }
                self.current_meta = self.meta.get(&path);
                self.current_track = Some(path);
                self.current_duration = duration;
                self.position = Duration::ZERO;
                self.play_state = PlayState::Playing;
                self.consecutive_errors = 0;
                if self.queue_pos.is_some() {
                    self.queue_selected = self.queue_pos;
                }
            }
            PlayerEvent::Position(pos) => {
                self.position = pos;
            }
            PlayerEvent::Paused(paused) => {
                self.play_state = if paused {
                    PlayState::Paused
                } else {
                    PlayState::Playing
                };
            }
            PlayerEvent::Finished => {
                if self.consecutive_errors >= 3 {
                    let failures = self.consecutive_errors;
                    self.stop();
                    self.consecutive_errors = 0;
                    self.set_status(format!(
                        "{} {failures} {}",
                        i18n::t("Stopped after", "Detenido tras fallar"),
                        i18n::t("tracks failed to play", "pistas")
                    ));
                } else {
                    self.next_track();
                }
            }
            PlayerEvent::Error(msg) => {
                self.set_status(format!("{}: {msg}", i18n::t("Error", "Error")));
                self.consecutive_errors = self.consecutive_errors.saturating_add(1);
            }
        }
    }

    fn start_add_path(&mut self) {
        self.adding_path = true;
        self.new_path_input.clear();
    }

    fn confirm_add_path(&mut self) {
        let raw = self.new_path_input.trim();
        if raw.is_empty() {
            self.adding_path = false;
            return;
        }
        let path = config::expand_tilde(raw);
        if !path.is_dir() {
            self.set_status(format!(
                "{}: {}",
                i18n::t("Not a valid directory", "Directorio no válido"),
                path.display()
            ));
            return;
        }
        if !self.library_roots.iter().any(|p| p == &path) {
            self.library_roots.push(path);
            self.library_roots.sort();
            self.library_roots.dedup();
            match config::save_library_paths(&self.library_roots) {
                Ok(()) => self.set_status(i18n::t(
                    "Directory added and saved",
                    "Directorio añadido y guardado",
                )),
                Err(e) => self.set_status(format!(
                    "{}: {e}",
                    i18n::t("Could not save config", "No se pudo guardar la configuración")
                )),
            }
        }
        self.adding_path = false;
        self.new_path_input.clear();
        self.settings_selected = self
            .settings_selected
            .min(self.library_roots.len().saturating_sub(1));
    }

    fn remove_selected_path(&mut self) {
        if self.library_roots.is_empty() || self.settings_selected >= self.library_roots.len() {
            return;
        }
        let removed = self.library_roots.remove(self.settings_selected);
        self.settings_selected = self
            .settings_selected
            .min(self.library_roots.len().saturating_sub(1));

        match config::save_library_paths(&self.library_roots) {
            Ok(()) => self.set_status(i18n::t("Directory removed", "Directorio eliminado")),
            Err(e) => self.set_status(format!(
                "{}: {e}",
                i18n::t("Could not save config", "No se pudo guardar la configuración")
            )),
        }

        if self.cwd == removed || !self.cwd.exists() {
            self.refresh_from_disk();
        }
    }

    fn refresh_from_disk(&mut self) {
        let prev_cwd = self.cwd.clone();
        self.library_roots = config::load_library_paths()
            .into_iter()
            .filter(|p| p.is_dir())
            .collect();
        self.settings_selected = self
            .settings_selected
            .min(self.library_roots.len().saturating_sub(1));

        self.set_status(if self.library_roots.is_empty() {
            i18n::t("No directories configured", "Sin directorios configurados")
        } else {
            i18n::t("Configuration reloaded", "Configuración recargada")
        });

        if self.at_root_picker {
            self.show_root_picker();
        } else if !prev_cwd.exists()
            || (self.library_roots.len() > 1
                && prev_cwd.parent().is_none()
                && !self.library_roots.contains(&prev_cwd))
        {
            if self.library_roots.len() > 1 {
                self.show_root_picker();
            } else if let Some(first) = self.library_roots.first() {
                self.cwd = first.clone();
                self.refresh_entries();
            } else {
                self.cwd = PathBuf::from(".");
                self.refresh_entries();
            }
        } else {
            self.refresh_entries();
        }
    }

    fn handle_settings_key(&mut self, key: KeyEvent) {
        if self.adding_path {
            match key.code {
                KeyCode::Esc => {
                    self.adding_path = false;
                    self.new_path_input.clear();
                }
                KeyCode::Enter => self.confirm_add_path(),
                KeyCode::Backspace => {
                    self.new_path_input.pop();
                }
                KeyCode::Char(c) => self.new_path_input.push(c),
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('?') => self.show_help = true,
            KeyCode::Tab => {
                self.settings_focus = match self.settings_focus {
                    SettingsFocus::Directories => SettingsFocus::Themes,
                    SettingsFocus::Themes => SettingsFocus::Options,
                    SettingsFocus::Options => SettingsFocus::Directories,
                };
            }
            KeyCode::Left => {
                self.settings_focus = match self.settings_focus {
                    SettingsFocus::Directories => SettingsFocus::Options,
                    SettingsFocus::Themes => SettingsFocus::Directories,
                    SettingsFocus::Options => SettingsFocus::Themes,
                };
            }
            KeyCode::Right => {
                self.settings_focus = match self.settings_focus {
                    SettingsFocus::Directories => SettingsFocus::Themes,
                    SettingsFocus::Themes => SettingsFocus::Options,
                    SettingsFocus::Options => SettingsFocus::Directories,
                };
            }
            KeyCode::Down | KeyCode::Char('j') => match self.settings_focus {
                SettingsFocus::Directories => {
                    if !self.library_roots.is_empty() {
                        self.settings_selected =
                            (self.settings_selected + 1).min(self.library_roots.len() - 1);
                    }
                }
                SettingsFocus::Themes => {
                    self.theme_selected = (self.theme_selected + 1).min(ui::THEMES.len() - 1);
                }
                SettingsFocus::Options => {
                    self.options_selected = (self.options_selected + 1).min(5);
                }
            },
            KeyCode::Up | KeyCode::Char('k') => match self.settings_focus {
                SettingsFocus::Directories => {
                    self.settings_selected = self.settings_selected.saturating_sub(1);
                }
                SettingsFocus::Themes => {
                    self.theme_selected = self.theme_selected.saturating_sub(1);
                }
                SettingsFocus::Options => {
                    self.options_selected = self.options_selected.saturating_sub(1);
                }
            },
            KeyCode::Enter => match self.settings_focus {
                SettingsFocus::Directories => {}
                SettingsFocus::Themes => {
                    self.theme_idx = self.theme_selected;
                    let _ = config::save_theme(self.theme_idx);
                    self.set_status(i18n::t("Theme applied and saved", "Tema aplicado y guardado"));
                }
                SettingsFocus::Options => {
                    if self.options_selected == 0 {
                        self.show_visualizer = !self.show_visualizer;
                        let _ = config::save_visualizer(self.show_visualizer);
                        self.set_status(format!(
                            "{} {}",
                            i18n::t("Visualizer", "Visualizador"),
                            if self.show_visualizer {
                                i18n::t("on", "activado")
                            } else {
                                i18n::t("off", "desactivado")
                            }
                        ));
                    } else if self.options_selected == 1 {
                        self.vis_style = if self.vis_style == 0 { 1 } else { 0 };
                        let _ = config::save_vis_style(self.vis_style);
                        self.set_status(format!(
                            "{}: {}",
                            i18n::t("Visualizer style", "Estilo del visualizador"),
                            if self.vis_style == 0 {
                                i18n::t("Bar Chart", "Barras")
                            } else {
                                i18n::t("Sparkline", "Sparkline")
                            }
                        ));
                    } else if self.options_selected == 2 {
                        self.vis_style = 2;
                        let _ = config::save_vis_style(self.vis_style);
                        self.set_status(format!(
                            "{}: {}",
                            i18n::t("Visualizer style", "Estilo del visualizador"),
                            i18n::t("Oscilloscope", "Osciloscopio")
                        ));
                    } else if self.options_selected == 3 {
                        self.crt_style = (self.crt_style + 1) % config::CRT_STYLES.len();
                        let _ = config::save_crt_style(self.crt_style);
                        self.set_status(format!(
                            "{}: {}",
                            i18n::t("CRT style", "Estilo CRT"),
                            config::CRT_STYLES[self.crt_style]
                        ));
                    } else if self.options_selected == 4 {
                        let next = config::CRT_CURVATURE_STEPS
                            .iter()
                            .copied()
                            .find(|&v| v > self.crt_curvature)
                            .unwrap_or(config::CRT_CURVATURE_STEPS[0]);
                        self.crt_curvature = next;
                        let _ = config::save_crt_curvature(self.crt_curvature);
                        self.set_status(format!(
                            "{}: {}%",
                            i18n::t("CRT curvature", "Curvatura CRT"),
                            self.crt_curvature
                        ));
                    } else if self.options_selected == 5 {
                        self.language = if self.language == 1 { 0 } else { 1 };
                        i18n::set(self.language);
                        let _ = config::save_language(self.language);
                        self.set_status(if self.language == 1 {
                            "Idioma: Español"
                        } else {
                            "Language: English"
                        });
                    }
                }
            },
            KeyCode::Char('a') => {
                if self.settings_focus == SettingsFocus::Directories {
                    self.start_add_path();
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if self.settings_focus == SettingsFocus::Directories {
                    self.remove_selected_path();
                }
            }
            KeyCode::Char('r') => self.refresh_from_disk(),
            KeyCode::Char('1') => {
                self.view = View::Browser;
                if self.at_root_picker {
                    self.show_root_picker();
                }
            }
            KeyCode::Char('2') => self.enter_now_playing(),
            KeyCode::Char('9') => {
                self.view = View::Browser;
                if self.at_root_picker {
                    self.show_root_picker();
                }
            }
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        // Cualquier tecla cierra la ayuda y se consume (así `q` no cierra la app).
        if self.show_help {
            self.show_help = false;
            return;
        }
        if self.search_active {
            self.handle_search_key(key);
            return;
        }
        if self.view == View::Settings {
            self.handle_settings_key(key);
            return;
        }
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('?') => self.show_help = true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true
            }
            KeyCode::Char('/') => self.toggle_search(),
            KeyCode::Down | KeyCode::Char('j') => {
                if self.view == View::NowPlaying {
                    self.move_queue_selection(1);
                } else {
                    self.move_selection(1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.view == View::NowPlaying {
                    self.move_queue_selection(-1);
                } else {
                    self.move_selection(-1);
                }
            }
            KeyCode::PageDown => {
                if self.view == View::NowPlaying {
                    self.move_queue_selection(10);
                } else {
                    self.move_selection(10);
                }
            }
            KeyCode::PageUp => {
                if self.view == View::NowPlaying {
                    self.move_queue_selection(-10);
                } else {
                    self.move_selection(-10);
                }
            }
            KeyCode::Enter => {
                if self.view == View::NowPlaying {
                    self.play_selected_queue_item();
                } else {
                    self.enter_or_play();
                }
            }
            KeyCode::Backspace | KeyCode::Char('h') | KeyCode::Left => {
                if self.view == View::Browser {
                    self.go_up();
                } else {
                    self.prev_track();
                }
            }
            KeyCode::Right | KeyCode::Char('l') => {
                if self.view == View::NowPlaying {
                    self.next_track();
                } else {
                    self.enter_or_play();
                }
            }
            KeyCode::Char(' ') => self.toggle_pause(),
            KeyCode::Char('s') => self.stop(),
            KeyCode::Char('n') => self.next_track(),
            KeyCode::Char('p') => self.prev_track(),
            KeyCode::Char('+') | KeyCode::Char('=') => self.adjust_volume(0.05),
            KeyCode::Char('-') => self.adjust_volume(-0.05),
            KeyCode::Char('.') => self.seek_by(5.0),
            KeyCode::Char(',') => self.seek_by(-5.0),
            KeyCode::Char('r') => {
                self.repeat = !self.repeat;
                self.set_status(format!(
                    "{}: {}",
                    i18n::t("Repeat", "Repetición"),
                    if self.repeat {
                        i18n::t("on", "activada")
                    } else {
                        i18n::t("off", "desactivada")
                    }
                ));
            }
            KeyCode::Char('d') => {
                self.random_mode = match self.random_mode {
                    RandomMode::Off => RandomMode::Album,
                    RandomMode::Album => {
                        if self.global_queue.is_empty() {
                            self.start_global_scan();
                        }
                        RandomMode::Global
                    }
                    RandomMode::Global => RandomMode::Off,
                };

                let mode_str = match self.random_mode {
                    RandomMode::Off => "off",
                    RandomMode::Album => "album",
                    RandomMode::Global => "global",
                };
                self.status =
                    if self.random_mode == RandomMode::Global && self.global_queue.is_empty() {
                        "Random: global (scanning library…)".to_string()
                    } else {
                        format!("Random: {mode_str}")
                    };
            }
            KeyCode::Char('1') => self.view = View::Browser,
            KeyCode::Char('2') => self.enter_now_playing(),
            KeyCode::Char('9') => {
                self.view = View::Settings;
                self.crt_style = config::load_crt_style();
                self.crt_curvature = config::load_crt_curvature();
                self.language = config::load_language();
                i18n::set(self.language);
            }
            KeyCode::Tab => match self.view {
                View::Browser => self.enter_now_playing(),
                View::NowPlaying => self.view = View::Settings,
                View::Settings => self.view = View::Browser,
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app_with_queue() -> App {
        let base = std::env::temp_dir().join(format!("fuskyom-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = App::new(vec![base], tx);
        app.set_queue(
            vec![
                PathBuf::from("/tmp/a.mp3"),
                PathBuf::from("/tmp/b.mp3"),
                PathBuf::from("/tmp/c.mp3"),
            ],
            0,
        );
        app.view = View::NowPlaying;
        app
    }

    #[test]
    fn queue_cursor_moves_and_enter_plays_selected() {
        let mut app = app_with_queue();
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.queue_selected, Some(2));
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.queue_selected, Some(1));
        assert_eq!(app.queue_pos, Some(0), "cursor does not change playback");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.queue_pos, Some(1));
        // Se queda en los extremos sin desbordar.
        app.handle_key(key(KeyCode::Up));
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.queue_selected, Some(0));
        for _ in 0..10 {
            app.handle_key(key(KeyCode::Down));
        }
        assert_eq!(app.queue_selected, Some(2));
    }

    #[test]
    fn repeated_playback_errors_stop_instead_of_looping() {
        let mut app = app_with_queue();
        app.on_player_event(PlayerEvent::Error("bad 1".into()));
        app.on_player_event(PlayerEvent::Finished);
        assert_eq!(app.queue_pos, Some(1));

        app.on_player_event(PlayerEvent::Error("bad 2".into()));
        app.on_player_event(PlayerEvent::Finished);
        assert_eq!(app.queue_pos, Some(2));

        app.on_player_event(PlayerEvent::Error("bad 3".into()));
        app.on_player_event(PlayerEvent::Finished);
        assert_eq!(app.play_state, PlayState::Stopped);
        assert!(app.status.contains("Stopped after 3"));
        assert_eq!(app.consecutive_errors, 0);
    }

    #[test]
    fn error_counter_resets_when_a_track_starts() {
        let mut app = app_with_queue();
        app.on_player_event(PlayerEvent::Error("bad".into()));
        app.on_player_event(PlayerEvent::Started {
            path: PathBuf::from("/tmp/b.mp3"),
            duration: None,
        });
        assert_eq!(app.consecutive_errors, 0);
        app.on_player_event(PlayerEvent::Finished);
        assert_eq!(app.play_state, PlayState::Playing);
    }

    #[test]
    fn random_cycle_is_immediate_and_scans_in_background() {
        let base = std::env::temp_dir().join(format!("fuskyom-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let album = base.join("Album - Artist (2020)");
        std::fs::create_dir_all(&album).unwrap();
        std::fs::write(album.join("01.mp3"), b"").unwrap();
        std::fs::write(album.join("02.mp3"), b"").unwrap();

        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = App::new(vec![base.clone()], tx);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.random_mode, RandomMode::Album);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.random_mode, RandomMode::Global, "cambia al instante");

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while app.global_queue.is_empty() && std::time::Instant::now() < deadline {
            app.poll_background();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.global_queue.len(), 2);

        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.random_mode, RandomMode::Off);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn prev_in_random_mode_returns_to_previous_track() {
        let base = std::env::temp_dir().join(format!("fuskyom-hist-test-{}", std::process::id()));
        let album = base.join("album");
        let a = album.join("a.mp3");
        let b = album.join("b.mp3");
        let c = album.join("c.mp3");

        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = App::new(vec![base.clone()], tx);
        app.random_mode = RandomMode::Global;
        for p in [&a, &b, &c] {
            app.on_player_event(PlayerEvent::Started {
                path: p.clone(),
                duration: None,
            });
        }
        assert_eq!(app.history, vec![a.clone(), b.clone(), c.clone()]);
        assert_eq!(app.history_pos, Some(2));

        app.prev_track();
        assert_eq!(app.history_pos, Some(1));
        // Llega el Started de la pista anterior: no duplica el historial.
        app.on_player_event(PlayerEvent::Started {
            path: b.clone(),
            duration: None,
        });
        assert_eq!(app.history.len(), 3);
        assert_eq!(app.history_pos, Some(1));
        assert_eq!(app.current_track, Some(b.clone()));

        app.prev_track();
        assert_eq!(app.history_pos, Some(0));
        app.prev_track();
        assert_eq!(app.history_pos, Some(0));
        assert_eq!(app.status, "Start of history");
    }
}
