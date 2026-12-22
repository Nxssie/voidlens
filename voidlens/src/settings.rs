//! The player's choices, kept in `settings.json` beside the collection.

use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Orokin,
    Tenno,
    #[default]
    #[serde(other)]
    Orbiter,
}

/// The language Void Lens is drawn in. `Auto` follows the game client, then the system.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Es,
    En,
    #[default]
    #[serde(other)]
    Auto,
}

/// How far Void Lens may reach into the running game, as TennoScope's three access levels.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// Never looks at the game: the collection, prices and the market only.
    Companion,
    /// Reads `EE.log` and the game's window for the reward overlay. No process memory.
    Overlay,
    /// Overlay, plus the inventory read from the game's memory.
    Full,
}

/// What no level ever does, as TennoScope promised, in the active language.
pub fn always_off() -> [&'static str; 5] {
    [
        tr!(
            "Escribir o inyectar en la memoria",
            "Writing to or injecting into memory"
        ),
        tr!("Escribir archivos del juego", "Writing game files"),
        tr!("Entrada automatizada", "Automated input"),
        tr!("Redirigir tráfico", "Redirecting traffic"),
        tr!("Telemetría de Void Lens", "Void Lens telemetry"),
    ]
}

const COMPANION_ADDS_ES: &[&str] =
    &["Nada leído de Warframe: la colección guardada, los precios y el mercado siguen disponibles"];
const COMPANION_ADDS_EN: &[&str] =
    &["Nothing read from Warframe: the saved collection, prices and the market stay available"];
const OVERLAY_ADDS_ES: &[&str] = &[
    "Presencia del proceso de Warframe",
    "EE.log, solo las líneas de recompensa",
    "OCR de los píxeles visibles de la pantalla de recompensas",
    "Overlay que deja pasar los clics",
];
const OVERLAY_ADDS_EN: &[&str] = &[
    "Presence of the Warframe process",
    "EE.log, reward lines only",
    "OCR of the visible pixels of the reward screen",
    "Click-through overlay",
];
const FULL_ADDS_ES: &[&str] = &[
    "Memoria del proceso en solo lectura: el ID de cuenta y un nonce",
    "Inventario leído de mobile.warframe.com, y de ningún otro sitio",
];
const FULL_ADDS_EN: &[&str] = &[
    "Read-only process memory: the account ID and a nonce",
    "Inventory read from mobile.warframe.com, and nowhere else",
];

impl Access {
    pub const ALL: [Self; 3] = [Self::Companion, Self::Overlay, Self::Full];

    pub fn watches_game(self) -> bool {
        matches!(self, Self::Overlay | Self::Full)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Companion => tr!("COMPAÑERO", "COMPANION"),
            Self::Overlay => tr!("OVERLAY", "OVERLAY"),
            Self::Full => tr!("COMPLETO", "FULL"),
        }
    }

    pub fn boundary(self) -> &'static str {
        match self {
            Self::Companion => tr!("No lee nada de Warframe", "Reads nothing from Warframe"),
            Self::Overlay => tr!(
                "Añade EE.log y los píxeles de la pantalla",
                "Adds EE.log and screen pixels"
            ),
            Self::Full => tr!(
                "Añade memoria de solo lectura e inventario",
                "Adds read-only memory and inventory"
            ),
        }
    }

    /// What this level adds over the one below it.
    pub fn adds(self) -> &'static [&'static str] {
        let es = !crate::i18n::is_en();
        match (self, es) {
            (Self::Companion, true) => COMPANION_ADDS_ES,
            (Self::Companion, false) => COMPANION_ADDS_EN,
            (Self::Overlay, true) => OVERLAY_ADDS_ES,
            (Self::Overlay, false) => OVERLAY_ADDS_EN,
            (Self::Full, true) => FULL_ADDS_ES,
            (Self::Full, false) => FULL_ADDS_EN,
        }
    }

    pub fn level(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(0)
    }
}

/// Where the price floor stops, as TennoScope's slider: above roughly this point every floor lands
/// within a few percent of the last on a real account.
pub const MAX_PRICE_FLOOR: u32 = 20;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// Labels and game names (items, mods, nodes) in this language.
    #[serde(default)]
    pub language: Language,
    /// `None` until the player confirms a level; nothing observes the game before that.
    pub access: Option<Access>,
    /// Hide ducat figures when only platinum matters.
    pub hide_ducats: bool,
    /// Parts quoted below this many platinum are left out of the sellable value. 0 is no floor.
    #[serde(default)]
    pub price_floor: u32,
    /// `EE.log` chosen by hand, for a Warframe outside the usual Steam prefixes. `VOIDLENS_EE_LOG`
    /// still wins for one launch; `None` detects it.
    #[serde(default)]
    pub ee_log: Option<PathBuf>,
    /// Look for a newer Void Lens release once per launch. Downloads only when asked.
    #[serde(default = "checks_updates")]
    pub check_updates: bool,
    /// As a fissure loads, show the squad's relic rewards over the game for a few seconds.
    #[serde(default = "shows_squad_pool")]
    pub squad_pool: bool,
}

fn shows_squad_pool() -> bool {
    true
}

fn checks_updates() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            language: Language::default(),
            access: None,
            hide_ducats: false,
            price_floor: 0,
            ee_log: None,
            check_updates: checks_updates(),
            squad_pool: shows_squad_pool(),
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        fs::read(dir.join("settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// The floor as it applies: whatever a hand-edited file says, clamped to the slider's range.
    pub fn floor(&self) -> u32 {
        self.price_floor.min(MAX_PRICE_FLOOR)
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let tmp = dir.join(".settings.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, dir.join("settings.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_default_to_no_access() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).access, None);
        let settings = Settings {
            theme: Theme::Tenno,
            language: Language::En,
            access: Some(Access::Full),
            hide_ducats: true,
            price_floor: 7,
            ee_log: Some("/games/Warframe/EE.log".into()),
            check_updates: false,
            squad_pool: false,
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
        assert!(Access::Overlay.watches_game());
        assert!(!Access::Companion.watches_game());
    }

    #[test]
    fn a_file_from_before_the_support_screens_keeps_its_choices() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("settings.json"),
            br#"{"access":"overlay","hide_ducats":true}"#,
        )
        .unwrap();
        let settings = Settings::load(dir.path());
        assert_eq!(settings.theme, Theme::Orbiter);
        assert_eq!(settings.access, Some(Access::Overlay));
        assert!(settings.hide_ducats);
        assert_eq!(settings.price_floor, 0);
        assert_eq!(settings.ee_log, None);
        assert!(settings.check_updates, "update checks default to on");
    }

    #[test]
    fn themes_round_trip_and_unknown_names_preserve_access() {
        let dir = tempfile::tempdir().unwrap();
        for theme in [Theme::Orbiter, Theme::Orokin, Theme::Tenno] {
            let settings = Settings {
                theme,
                ..Settings::default()
            };
            settings.save(dir.path()).unwrap();
            assert_eq!(Settings::load(dir.path()).theme, theme);
        }
        let settings: Settings =
            serde_json::from_str(r#"{"theme":"future","access":"full"}"#).unwrap();
        assert_eq!(settings.theme, Theme::Orbiter);
        assert_eq!(settings.access, Some(Access::Full));
    }

    #[test]
    fn unknown_keys_and_wild_floors_do_not_break_the_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("settings.json"),
            br#"{"access":"full","price_floor":500,"future_key":[1,2]}"#,
        )
        .unwrap();
        let settings = Settings::load(dir.path());
        assert_eq!(settings.access, Some(Access::Full));
        assert_eq!(settings.floor(), MAX_PRICE_FLOOR);
        fs::write(dir.path().join("settings.json"), b"{not json").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
    }
}
