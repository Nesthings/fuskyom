mod app;
mod art;
mod config;
mod i18n;
mod library;
mod logo;
mod metadata;
mod player;
mod scope;
mod ui;

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode};

use app::App;

fn main() -> anyhow::Result<()> {
    // `fuskyom --crt`: arranca el front-end gráfico con efecto CRT
    // (crates/fuskyom-crt), que lanza este mismo binario dentro de un PTY.
    if std::env::args().nth(1).as_deref() == Some("--crt") {
        return launch_crt_frontend();
    }
    if let Err(msg) = acquire_single_instance() {
        eprintln!("fuskyom: {msg}");
        eprintln!("Close the other instance or set FUSKYOM_ALLOW_MULTI=1 to override.");
        std::process::exit(1);
    }

    let library_roots = resolve_library_roots();

    silence_stderr_to_log();

    let (event_tx, event_rx) = mpsc::channel();
    let scope = scope::ScopeBuffer::new_handle();
    let cmd_tx = player::spawn(event_tx, scope.clone());
    let mut app = App::new(library_roots, cmd_tx.clone());

    let mut terminal = ratatui::init();
    let result = run_app(&mut terminal, &mut app, &event_rx, &scope);
    ratatui::restore();

    let _ = cmd_tx.send(player::PlayerCommand::Shutdown);
    result
}

/// Evita que dos instancias de fuskyom reproduzcan música a la vez (una
/// instancia vieja olvidada en otra terminal es la causa típica de escuchar
/// varias canciones mezcladas). Usa un lock de archivo que el sistema
/// operativo libera automáticamente cuando el proceso termina, así que nunca
/// queda bloqueado por un cierre inesperado.
fn acquire_single_instance() -> Result<(), String> {
    if std::env::var_os("FUSKYOM_ALLOW_MULTI").is_some() {
        return Ok(());
    }
    // Detecta cualquier otra instancia de fuskyom (incluidas versiones
    // antiguas que no usan el lock), para no acabar con dos músicas a la vez
    // ni con teclas que parecen no responder por estar en otra ventana.
    #[cfg(target_os = "linux")]
    {
        let others = other_instance_pids();
        if !others.is_empty() {
            let list: Vec<String> = others
                .iter()
                .map(|(pid, exe)| format!("pid {pid} ({exe})"))
                .collect();
            return Err(format!(
                "another fuskyom process is already running: {}",
                list.join(", ")
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::io::AsRawFd;

        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let lock_path = dir.join(format!("fuskyom-{}.lock", unsafe { libc::getuid() }));
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|e| format!("could not open {}: {e}", lock_path.display()))?;
        let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 };
        if !locked {
            let mut pid = String::new();
            let _ = file.read_to_string(&mut pid);
            let pid = pid.trim();
            return Err(if pid.is_empty() {
                "another fuskyom instance is already running".to_string()
            } else {
                format!("another fuskyom instance is already running (pid {pid})")
            });
        }
        let _ = file.set_len(0);
        let _ = writeln!(file, "{}", std::process::id());
        let _ = file.flush();
        // Mantener el descriptor abierto durante toda la vida del proceso
        // conserva el lock; el kernel lo suelta al salir.
        std::mem::forget(file);
        Ok(())
    }
    #[cfg(not(unix))]
    {
        Ok(())
    }
}

/// Lista de otros procesos llamados `fuskyom` (pid y ruta del ejecutable),
/// leída de /proc. Devuelve vacío en sistemas sin /proc.
#[cfg(target_os = "linux")]
fn other_instance_pids() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if pid == me {
            continue;
        }
        let is_fuskyom = std::fs::read_to_string(entry.path().join("comm"))
            .map(|c| c.trim() == "fuskyom")
            .unwrap_or(false);
        if !is_fuskyom {
            continue;
        }
        let exe = std::fs::read_link(entry.path().join("exe"))
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        out.push((pid, exe));
    }
    out
}

/// Decides which directories to browse on startup, in priority order:
/// 1. An explicit CLI argument -- a one-off override, doesn't touch the
///    saved config at all.
/// 2. The directories saved via the in-app Settings view.
/// 3. A best-effort guess at the system's music folder, falling back to
///    `$HOME` and finally the current directory.
fn resolve_library_roots() -> Vec<PathBuf> {
    if let Some(arg) = std::env::args().nth(1) {
        let path = PathBuf::from(arg);
        if path.is_dir() {
            return vec![path];
        }
        eprintln!(
            "'{}' is not a directory. Usage: fuskyom [music-directory]",
            path.display()
        );
        std::process::exit(1);
    }

    let saved: Vec<PathBuf> = config::load_library_paths()
        .into_iter()
        .filter(|p| p.is_dir())
        .collect();
    if !saved.is_empty() {
        return saved;
    }

    let fallback = dirs::audio_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    vec![fallback]
}

/// ALSA (and occasionally other native audio libs) write warnings like
/// "underrun occurred" straight to stderr, bypassing our TUI entirely and
/// corrupting the screen. Those messages are harmless noise from the audio
/// backend, not errors from this app, so we redirect stderr to a log file
/// instead of letting them splatter over the alternate screen. Anything
/// genuinely worth showing to the user goes through PlayerEvent::Error and
/// is rendered in the status line instead.
fn silence_stderr_to_log() {
    let log_path = std::env::temp_dir().join("fuskyom-stderr.log");
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    else {
        return;
    };
    redirect_stderr_to(file);
}

#[cfg(unix)]
fn redirect_stderr_to(file: std::fs::File) {
    use std::os::unix::io::AsRawFd;
    unsafe {
        libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO);
    }
    // Leak the handle on purpose: fd 2 now points at it for the whole
    // process lifetime, closing our end here would be wrong.
    std::mem::forget(file);
}

#[cfg(windows)]
fn redirect_stderr_to(file: std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};

    unsafe {
        SetStdHandle(STD_ERROR_HANDLE, file.as_raw_handle() as _);
    }
    // Leak the handle on purpose, same reasoning as the Unix side: the OS
    // now owns this as the process's stderr for its whole lifetime.
    std::mem::forget(file);
}

#[cfg(not(any(unix, windows)))]
fn redirect_stderr_to(_file: std::fs::File) {
    // Unknown platform: leave stderr alone rather than guessing at an API.
}

fn run_app(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    event_rx: &mpsc::Receiver<player::PlayerEvent>,
    scope: &Arc<scope::ScopeBuffer>,
) -> anyhow::Result<()> {
    let mut last_view = app.view;
    loop {
        app.poll_background();
        terminal.draw(|frame| ui::draw(frame, app, scope))?;

        // Drain any pending events from the audio thread first so the UI
        // reflects the latest playback state before we redraw.
        while let Ok(event) = event_rx.try_recv() {
            app.on_player_event(event);
        }

        // El osciloscopio necesita refresco más vivo que el resto de la UI
        // (~30 fps frente a 10 fps); solo cuando está visible.
        let tick_ms = if app.show_visualizer && app.vis_style == 2 {
            33
        } else {
            100
        };
        if event::poll(Duration::from_millis(tick_ms))? {
            match event::read()? {
                Event::Key(key) if key.kind == crossterm::event::KeyEventKind::Press => {
                    // F5: repintado completo (rescata la pantalla si el terminal
                    // se desincroniza, p. ej. tras redimensionar en Windows).
                    if key.code == KeyCode::F(5) {
                        terminal.clear()?;
                    } else {
                        app.handle_key(key);
                    }
                }
                Event::Resize(_, _) => terminal.clear()?,
                _ => {}
            }
        }

        // Al cambiar de vista (o de pestaña) se fuerza un repintado completo:
        // en Windows Terminal el diff incremental puede dejar restos de la
        // vista anterior (texto de la lista, trozos de portada) si el
        // terminal se desincroniza; un clear + frame completo lo evita.
        if app.view != last_view {
            last_view = app.view;
            terminal.clear()?;
        }

        if app.should_quit {
            return Ok(());
        }
    }
}

/// Lanza `fuskyom-crt` (front-end CRT) pasándole este binario y los argumentos
/// del usuario. Se busca un `fuskyom-crt(.exe)` junto a este ejecutable; si no
/// está, se intenta resolver por PATH.
fn launch_crt_frontend() -> anyhow::Result<()> {
    use std::process::Command;
    let exe = std::env::current_exe()?;
    let name = if cfg!(windows) {
        "fuskyom-crt.exe"
    } else {
        "fuskyom-crt"
    };
    let front = exe
        .parent()
        .map(|d| d.join(name))
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from(name));
    let mut cmd = Command::new(&front);
    cmd.arg("--bin").arg(&exe).arg("--");
    cmd.args(std::env::args().skip(2));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: el front-end es GUI; el fuskyom de consola que
        // lanzó el comando termina enseguida y su ventana de consola se cierra.
        cmd.creation_flags(0x0800_0000);
        cmd.spawn().map_err(|e| {
            anyhow::anyhow!(
                "no se pudo lanzar {front:?}: {e}. Compila el front-end con `cargo build --release -p fuskyom-crt`."
            )
        })?;
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let status = cmd.status().map_err(|e| {
            anyhow::anyhow!(
                "no se pudo lanzar {front:?}: {e}. Compila el front-end con `cargo build --release -p fuskyom-crt`."
            )
        })?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        Ok(())
    }
}
