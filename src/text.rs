//! Язык окна: английский, пока пользователь не выбрал русский — в установщике или в меню.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::settings::{self, KEY};

static RU: AtomicBool = AtomicBool::new(false);

/// Вспоминает выбранный язык.
pub fn load() {
    set_russian(settings::read_strings(KEY, "Language") == ["ru"]);
}

/// `code` — «ru» или «en».
pub fn choose(code: &str) {
    settings::write_string(KEY, "Language", code);
    load();
}

pub fn switch() {
    choose(tr("en", "ru"));
}

pub fn set_russian(on: bool) {
    RU.store(on, Relaxed);
}

pub fn tr<T>(ru: T, en: T) -> T {
    if RU.load(Relaxed) { ru } else { en }
}

/// Число с запятой или точкой — как принято в языке.
pub fn num(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    if RU.load(Relaxed) { s.replace('.', ",") } else { s }
}
