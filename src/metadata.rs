use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::Accessor;

/// Lo que sabemos de una pista para mostrarla en la interfaz. Si el archivo no
/// tiene etiquetas, se rellena con lo que se pueda deducir del nombre de
/// archivo ("title") y de la carpeta padre ("Album - Artist (Year)").
#[derive(Clone, Debug, Default)]
pub struct TrackMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub year: Option<u32>,
    pub duration: Option<Duration>,
}

impl TrackMeta {
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() {
            "(unknown)"
        } else {
            &self.title
        }
    }

    pub fn duration_label(&self) -> String {
        self.duration
            .map(fmt_duration)
            .unwrap_or_else(|| "--:--".to_string())
    }

    /// "Album (2024)" con las partes disponibles; cadena vacía si no hay nada.
    pub fn album_line(&self) -> String {
        match (&self.album.is_empty(), self.year) {
            (false, Some(y)) => format!("{} ({y})", self.album),
            (false, None) => self.album.clone(),
            (true, Some(y)) => format!("({y})"),
            (true, None) => String::new(),
        }
    }
}

pub fn fmt_duration(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

/// Lee las etiquetas de una pista (título, artista, álbum, año y duración) y,
/// cuando faltan, cae en los valores deducibles del nombre del archivo y de la
/// carpeta que lo contiene.
pub fn read(path: &Path) -> TrackMeta {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let mut meta = TrackMeta::default();

    // Etiquetas corruptas o raras no deben tumbar la UI.
    let tagged = catch_unwind(AssertUnwindSafe(|| {
        lofty::probe::Probe::open(path)
            .and_then(|probe| probe.read())
            .ok()
    }))
    .ok()
    .flatten();

    if let Some(tagged) = tagged {
        meta.duration = Some(tagged.properties().duration());
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            meta.title = tag
                .title()
                .map(|c| c.trim().to_string())
                .unwrap_or_default();
            meta.artist = tag
                .artist()
                .map(|c| c.trim().to_string())
                .unwrap_or_default();
            meta.album = tag
                .album()
                .map(|c| c.trim().to_string())
                .unwrap_or_default();
            meta.year = tag.year();
        }
    }

    if meta.title.is_empty() {
        meta.title = path
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_string())
            .unwrap_or_default();
    }

    if meta.artist.is_empty() || meta.album.is_empty() || meta.year.is_none() {
        if let Some(parent) = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
        {
            let (album, artist, year) = parse_folder_name(&parent);
            if meta.album.is_empty() {
                if let Some(a) = album {
                    meta.album = a;
                }
            }
            if meta.artist.is_empty() {
                if let Some(a) = artist {
                    meta.artist = a;
                }
            }
            if meta.year.is_none() {
                meta.year = year;
            }
        }
    }

    meta
}

/// Deducen (álbum, artista, año) de nombres de carpeta del estilo
/// "Album - Artist (2019)" o "Album - Artist [2019]". Devuelve `None` en las
/// partes que no se puedan reconocer.
fn parse_folder_name(name: &str) -> (Option<String>, Option<String>, Option<u32>) {
    let mut rest = name.trim().to_string();
    let mut year = None;

    for (open, close) in [('(', ')'), ('[', ']')] {
        if rest.ends_with(close) {
            if let Some(idx) = rest.rfind(open) {
                let inner = &rest[idx + open.len_utf8()..rest.len() - close.len_utf8()];
                if inner.len() == 4 && inner.chars().all(|c| c.is_ascii_digit()) {
                    year = inner.parse().ok();
                    rest = rest[..idx].trim().to_string();
                    break;
                }
            }
        }
    }

    if let Some((left, right)) = rest.split_once(" - ") {
        let album = left.trim();
        let artist = right.trim();
        if !album.is_empty() && !artist.is_empty() {
            return (Some(album.to_string()), Some(artist.to_string()), year);
        }
    }

    (None, None, year)
}

/// Caché en memoria para no volver a abrir y parsear etiquetas en cada frame.
pub struct MetaCache {
    cache: HashMap<PathBuf, TrackMeta>,
}

impl MetaCache {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
        }
    }

    pub fn get(&mut self, path: &Path) -> TrackMeta {
        if let Some(meta) = self.cache.get(path) {
            return meta.clone();
        }
        let meta = read(path);
        self.cache.insert(path.to_path_buf(), meta.clone());
        meta
    }

    pub fn preload(&mut self, paths: &[PathBuf]) {
        for p in paths {
            if !self.cache.contains_key(p) {
                let meta = read(p);
                self.cache.insert(p.clone(), meta);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_folder_with_year() {
        let (album, artist, year) =
            parse_folder_name("10 Million Miles Away - マクロスMACROSS 82-99 (2024)");
        assert_eq!(album.as_deref(), Some("10 Million Miles Away"));
        assert_eq!(artist.as_deref(), Some("マクロスMACROSS 82-99"));
        assert_eq!(year, Some(2024));
    }

    #[test]
    fn parses_folder_with_brackets_and_no_year() {
        let (album, artist, year) = parse_folder_name("Ask Yourself - Panther Modern [2019]");
        assert_eq!(album.as_deref(), Some("Ask Yourself"));
        assert_eq!(artist.as_deref(), Some("Panther Modern"));
        assert_eq!(year, Some(2019));

        let (_, _, year) = parse_folder_name("Ask Yourself - Panther Modern");
        assert_eq!(year, None);
    }

    #[test]
    fn album_line_combines_parts() {
        let m = TrackMeta {
            album: "Dummy".into(),
            year: Some(2020),
            ..Default::default()
        };
        assert_eq!(m.album_line(), "Dummy (2020)");
        assert_eq!(m.display_title(), "(unknown)");
    }
}
