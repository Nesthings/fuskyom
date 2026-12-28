//! Localización mínima de fuskyom: inglés (por defecto) y español.
//! El idioma se guarda en `<config>/fuskyom/language.txt` ("en"/"es") y el
//! front-end CRT lee el mismo archivo para traducir su panel.

use std::sync::atomic::{AtomicU8, Ordering};

pub const EN: u8 = 0;
pub const ES: u8 = 1;

static LANG: AtomicU8 = AtomicU8::new(EN);

pub fn set(lang: u8) {
    LANG.store(if lang == ES { ES } else { EN }, Ordering::Relaxed);
}

pub fn current() -> u8 {
    LANG.load(Ordering::Relaxed)
}

pub fn es() -> bool {
    current() == ES
}

/// Elige el texto según el idioma activo.
pub fn t<'a>(en: &'a str, es: &'a str) -> &'a str {
    if self::es() {
        es
    } else {
        en
    }
}
