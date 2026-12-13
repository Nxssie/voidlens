//! The player's choices, kept in `settings.json` beside the collection.

use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

/// How far Vigía may reach into the running game, as TennoScope's three access levels.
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

/// What no level ever does, as TennoScope promised.
pub const ALWAYS_OFF: [&str; 5] = [
    "Escribir o inyectar en la memoria",
    "Escribir archivos del juego",
    "Entrada automatizada",
    "Redirigir tráfico",
    "Telemetría de Vigía",
];

impl Access {
    pub const ALL: [Self; 3] = [Self::Companion, Self::Overlay, Self::Full];

    pub fn watches_game(self) -> bool {
        matches!(self, Self::Overlay | Self::Full)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Companion => "COMPAÑERO",
            Self::Overlay => "OVERLAY",
            Self::Full => "COMPLETO",
        }
    }

    pub fn boundary(self) -> &'static str {
        match self {
            Self::Companion => "No lee nada de Warframe",
            Self::Overlay => "Añade EE.log y los píxeles de la pantalla",
            Self::Full => "Añade memoria de solo lectura e inventario",
        }
    }

    /// What this level adds over the one below it.
    pub fn adds(self) -> &'static [&'static str] {
        match self {
            Self::Companion => &[
                "Nada leído de Warframe: la colección guardada, los precios y el mercado siguen disponibles",
            ],
            Self::Overlay => &[
                "Presencia del proceso de Warframe",
                "EE.log, solo las líneas de recompensa",
                "OCR de los píxeles visibles de la pantalla de recompensas",
                "Overlay que deja pasar los clics",
            ],
            Self::Full => &[
                "Memoria del proceso en solo lectura: el ID de cuenta y un nonce",
                "Inventario leído de mobile.warframe.com, y de ningún otro sitio",
            ],
        }
    }

    pub fn level(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(0)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    /// `None` until the player confirms a level; nothing observes the game before that.
    pub access: Option<Access>,
    /// Hide ducat figures when only platinum matters.
    pub hide_ducats: bool,
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        fs::read(dir.join("settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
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
            access: Some(Access::Full),
            hide_ducats: true,
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
        assert!(Access::Overlay.watches_game());
        assert!(!Access::Companion.watches_game());
    }
}
