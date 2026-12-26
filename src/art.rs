use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use ansi_to_tui::IntoText;
use ratatui::text::Text;

/// Resultado de pedir una portada. La renderización con chafa corre en un hilo
/// aparte para que mover la selección por el navegador nunca congele la UI:
/// mientras tanto se devuelve `Pending` y en el siguiente redibujado ya llega
/// `Ready`.
pub enum ArtState {
    Ready(Text<'static>),
    Pending,
    NoArt,
    ChafaMissing,
}

type ArtKey = (PathBuf, u16, u16);

/// Cuántas portadas distintas recordamos y cuántos renders dejamos en vuelo a
/// la vez (evita lanzar decenas de procesos chafa al mantener pulsada `j`).
const MAX_CACHE: usize = 96;
const MAX_PENDING: usize = 4;

pub struct ArtRenderer {
    cache: HashMap<ArtKey, Option<Text<'static>>>,
    pending: HashSet<ArtKey>,
    tx: Sender<(ArtKey, Option<Text<'static>>)>,
    rx: Receiver<(ArtKey, Option<Text<'static>>)>,
    chafa_missing: Arc<AtomicBool>,
    pub chafa_missing_flag: bool,
}

impl ArtRenderer {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            cache: HashMap::new(),
            pending: HashSet::new(),
            tx,
            rx,
            chafa_missing: Arc::new(AtomicBool::new(false)),
            chafa_missing_flag: false,
        }
    }

    /// Devuelve la portada de `path` al tamaño pedido, lanzando su render en
    /// segundo plano la primera vez. Nunca bloquea al hilo de UI.
    pub fn get(&mut self, path: &Path, width: u16, height: u16) -> ArtState {
        if width == 0 || height == 0 {
            return ArtState::NoArt;
        }
        self.drain();
        let key = (path.to_path_buf(), width, height);

        if let Some(cached) = self.cache.get(&key) {
            return match cached {
                Some(text) => ArtState::Ready(text.clone()),
                None if self.chafa_missing_flag => ArtState::ChafaMissing,
                None => ArtState::NoArt,
            };
        }
        if self.chafa_missing_flag {
            return ArtState::ChafaMissing;
        }
        if !self.pending.contains(&key) && self.pending.len() < MAX_PENDING {
            self.pending.insert(key.clone());
            let tx = self.tx.clone();
            let path = path.to_path_buf();
            let missing = Arc::clone(&self.chafa_missing);
            std::thread::spawn(move || {
                let result = render_blocking(&path, width, height, &missing);
                let _ = tx.send((key, result));
            });
        }
        ArtState::Pending
    }

    fn drain(&mut self) {
        while let Ok((key, result)) = self.rx.try_recv() {
            self.pending.remove(&key);
            if self.cache.len() >= MAX_CACHE {
                self.cache.clear();
            }
            self.cache.insert(key, result);
        }
        if self.chafa_missing.load(Ordering::Relaxed) {
            self.chafa_missing_flag = true;
        }
    }
}

enum ChafaError {
    NotFound,
    Failed,
}

fn render_blocking(
    path: &Path,
    width: u16,
    height: u16,
    missing: &AtomicBool,
) -> Option<Text<'static>> {
    let bytes = extract_cover_bytes(path)?;
    match run_chafa(&bytes, width, height) {
        Ok(ansi) => ansi.into_text().ok(),
        Err(ChafaError::NotFound) => {
            missing.store(true, Ordering::Relaxed);
            None
        }
        Err(ChafaError::Failed) => None,
    }
}

/// Busca la mejor portada disponible: primero la imagen incrustada en las
/// etiquetas (prefiriendo "front cover" y la de mayor tamaño) y, si el archivo
/// no trae ninguna, una imagen junto al álbum (cover.jpg, folder.jpg,
/// front.jpg, artwork.jpg...).
fn extract_cover_bytes(path: &Path) -> Option<Vec<u8>> {
    use lofty::file::TaggedFileExt;
    use lofty::picture::PictureType;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    let embedded = catch_unwind(AssertUnwindSafe(|| {
        let tagged = lofty::probe::Probe::open(path).ok()?.read().ok()?;
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
        let mut best: Option<(bool, usize, Vec<u8>)> = None;
        for picture in tag.pictures() {
            let is_front = picture.pic_type() == PictureType::CoverFront;
            let size = picture.data().len();
            let better = match &best {
                None => true,
                Some((best_front, best_size, _)) => {
                    (is_front && !best_front) || (is_front == *best_front && size > *best_size)
                }
            };
            if better {
                best = Some((is_front, size, picture.data().to_vec()));
            }
        }
        best.map(|(_, _, bytes)| bytes)
    }))
    .ok()
    .flatten();

    if embedded.is_some() {
        return embedded;
    }

    sidecar_cover(path)
}

const SIDECAR_NAMES: &[&str] = &["cover", "folder", "front", "artwork", "album"];
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// Último recurso: imagen de portada guardada suelta en la carpeta del álbum.
fn sidecar_cover(track: &Path) -> Option<Vec<u8>> {
    let dir = track.parent()?;
    let mut candidates: Vec<(usize, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !IMAGE_EXTS.contains(&ext.as_str()) {
            continue;
        }
        if let Some(rank) = SIDECAR_NAMES.iter().position(|n| *n == stem) {
            candidates.push((rank, path));
        }
    }
    candidates.sort_by_key(|(rank, _)| *rank);
    let (_, best) = candidates.first()?;
    std::fs::read(best).ok()
}

/// Pipes image bytes into `chafa` and captures its ANSI/Unicode block output.
/// `--work 9` pide la máxima calidad de muestreo y `din99d` mejora la
/// cuantización de color frente al RGB por defecto.
fn run_chafa(bytes: &[u8], width: u16, height: u16) -> Result<String, ChafaError> {
    let size_arg = format!("{width}x{height}");
    let mut child = Command::new("chafa")
        .args([
            "--size",
            &size_arg,
            "--format",
            "symbols",
            "--symbols",
            "vhalf+space",
            "--colors",
            "full",
            "--polite",
            "on",
            "--work",
            "9",
            "--color-space",
            "din99d",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ChafaError::NotFound
            } else {
                ChafaError::Failed
            }
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(bytes);
    }

    let output = child.wait_with_output().map_err(|_| ChafaError::Failed)?;
    if !output.status.success() {
        return Err(ChafaError::Failed);
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_sidecar_cover_when_no_embedded_art() {
        let dir = std::env::temp_dir().join(format!("fuskyom-art-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let track = dir.join("01 - track.mp3");
        std::fs::write(&track, b"").unwrap();
        assert!(extract_cover_bytes(&track).is_none());
        std::fs::write(dir.join("Cover.JPG"), b"fake-jpeg-bytes").unwrap();
        assert_eq!(
            extract_cover_bytes(&track).as_deref(),
            Some(&b"fake-jpeg-bytes"[..])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
