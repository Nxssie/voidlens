//! The app's language: every label is written in Spanish and English side by side, and drawn in
//! the one chosen in AJUSTES. Game data (item, mod and node names) follows the same choice through
//! [`crate::names`]; internally everything stays in English.
//!
//! The choice is a global read on every render, so changing it and refreshing the windows is all a
//! switch takes, as with the theme.

use crate::settings::Language;
use std::sync::atomic::{AtomicU8, Ordering};

/// A language the interface is drawn in.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Lang {
    #[default]
    Es,
    En,
}

impl Lang {
    /// The game's and warframe.market's code for it.
    pub fn code(self) -> &'static str {
        match self {
            Self::Es => "es",
            Self::En => "en",
        }
    }
}

#[cfg(not(test))]
static ACTIVE: AtomicU8 = AtomicU8::new(0);
// Tests run in parallel threads: each keeps its own choice, so one switching to English cannot
// change what another reads.
#[cfg(test)]
thread_local! { static ACTIVE: AtomicU8 = const { AtomicU8::new(0) }; }

fn with_active<T>(f: impl FnOnce(&AtomicU8) -> T) -> T {
    #[cfg(not(test))]
    return f(&ACTIVE);
    #[cfg(test)]
    ACTIVE.with(|active| f(active))
}

pub fn apply(lang: Lang) {
    let value = match lang {
        Lang::Es => 0,
        Lang::En => 1,
    };
    with_active(|active| active.store(value, Ordering::Relaxed));
}

pub fn current() -> Lang {
    match with_active(|active| active.load(Ordering::Relaxed)) {
        1 => Lang::En,
        _ => Lang::Es,
    }
}

pub fn is_en() -> bool {
    current() == Lang::En
}

/// The label in the active language.
pub fn tr(es: &'static str, en: &'static str) -> &'static str {
    match current() {
        Lang::Es => es,
        Lang::En => en,
    }
}

/// `tr!("AJUSTES", "SETTINGS")`: a fixed label in the active language.
#[macro_export]
macro_rules! tr {
    ($es:expr, $en:expr $(,)?) => {
        $crate::i18n::tr($es, $en)
    };
}

/// `trf!("{n} misiones", "{n} missions")`: a formatted label in the active language, as a
/// `String`. Arguments may be captured inline or passed after both formats.
#[macro_export]
macro_rules! trf {
    ($es:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        match $crate::i18n::current() {
            $crate::i18n::Lang::Es => format!($es $(, $arg)*),
            $crate::i18n::Lang::En => format!($en $(, $arg)*),
        }
    };
}

/// A number written with the active language's decimal mark: `2,5` in Spanish, `2.5` in English.
/// Takes text already formatted with a point.
pub fn decimal(text: impl Into<String>) -> String {
    let text = text.into();
    match current() {
        Lang::Es => text.replace('.', ","),
        Lang::En => text,
    }
}

/// Thousands grouped as the active language writes them: `12.500` or `12,500`.
pub fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mark = match current() {
        Lang::Es => '.',
        Lang::En => ',',
    };
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(mark);
        }
        out.push(c);
    }
    out
}

/// The game client's language when it has one, else the system's (`LANG`), else English.
pub fn detect(game: Option<&str>) -> Lang {
    let system = std::env::var("LC_ALL")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|v| !v.is_empty()))
        .or_else(|| std::env::var("LANG").ok());
    resolve(game, system.as_deref())
}

fn resolve(game: Option<&str>, system: Option<&str>) -> Lang {
    let spanish = |code: &str| code.to_ascii_lowercase().starts_with("es");
    match game {
        Some(code) if spanish(code) => Lang::Es,
        Some(_) => Lang::En,
        None if system.is_some_and(spanish) => Lang::Es,
        None => Lang::En,
    }
}

/// The language a setting stands for, reading the game's `EE.log` for `Auto`.
pub fn chosen(setting: Language) -> Lang {
    match setting {
        Language::Es => Lang::Es,
        Language::En => Lang::En,
        Language::Auto => {
            let (log, _) = crate::ee_log::resolved();
            detect(crate::reward_locale::read_game_language(&log).as_deref())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_the_game_then_the_system() {
        assert_eq!(resolve(Some("es"), Some("en_US.UTF-8")), Lang::Es);
        assert_eq!(resolve(Some("fr"), Some("es_ES.UTF-8")), Lang::En);
        assert_eq!(resolve(None, Some("es_ES.UTF-8")), Lang::Es);
        assert_eq!(resolve(None, Some("C")), Lang::En);
        assert_eq!(resolve(None, None), Lang::En);
    }

    #[test]
    fn labels_and_numbers_follow_the_language() {
        apply(Lang::En);
        let n = 3;
        assert_eq!(tr!("AJUSTES", "SETTINGS"), "SETTINGS");
        assert_eq!(trf!("{n} misiones", "{n} missions"), "3 missions");
        assert_eq!(trf!("{} de {}", "{} of {}", 1, 2), "1 of 2");
        assert_eq!(decimal("2.5"), "2.5");
        assert_eq!(thousands(1_234_567), "1,234,567");
        apply(Lang::Es);
        assert_eq!(trf!("{n} misiones", "{n} missions"), "3 misiones");
        assert_eq!(decimal("2.5"), "2,5");
        assert_eq!(thousands(12_500), "12.500");
        assert_eq!(thousands(999), "999");
    }
}
