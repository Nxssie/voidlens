//! Which mission the game is loading, from `EE.log`, and which saved loadout suits it.
//!
//! The game writes one line as a mission loads:
//! `Sys [Info]: SyncAutoPopulatedConsumables for mission MT_SURVIVAL with location SolNode72`.
//! Hubs and quests load as `MT_ANY`, and Conclave as `MT_PVP`; neither says what to bring.
//!
//! What each mission type is played with is learned from the loadout equipped when such a mission
//! loads, and the player can pin a loadout to a type by hand, which always wins.

use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize};

const LOAD_MARKER: &str = "SyncAutoPopulatedConsumables for mission ";
const FILE: &str = "loadout-rules.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mission {
    /// The game's own code, `MT_SURVIVAL`.
    pub kind: String,
    /// A node such as `SolNode72`, a hub's name, or empty.
    pub location: String,
}

impl Mission {
    /// Whether this load says anything about what to bring.
    pub fn learnable(&self) -> bool {
        learnable(&self.kind)
    }
}

pub fn learnable(kind: &str) -> bool {
    kind.starts_with("MT_") && !matches!(kind, "MT_ANY" | "MT_PVP" | "MT_LANDSCAPE")
}

/// The mission a load line names.
pub fn parse_load(line: &str) -> Option<Mission> {
    let rest = &line[line.find(LOAD_MARKER)? + LOAD_MARKER.len()..];
    let (kind, location) = match rest.split_once(" with location") {
        Some((kind, location)) => (kind, location.trim()),
        None => (rest, ""),
    };
    let kind = kind.trim();
    (kind.starts_with("MT_") && kind.len() > 3).then(|| Mission {
        kind: kind.to_owned(),
        location: location.to_owned(),
    })
}

/// The mission types the arsenal page lists even before one has been played.
pub const COMMON: [&str; 14] = [
    "MT_SURVIVAL",
    "MT_DEFENSE",
    "MT_MOBILE_DEFENSE",
    "MT_EXTERMINATION",
    "MT_CAPTURE",
    "MT_RESCUE",
    "MT_SABOTAGE",
    "MT_SPY",
    "MT_INTEL",
    "MT_EXCAVATE",
    "MT_INTERCEPTION",
    "MT_DISRUPTION",
    "MT_ASSASSINATION",
    "MT_ARTIFACT",
];

/// The type as the Spanish client names it, or a readable form of an unknown code.
pub fn kind_name(kind: &str) -> String {
    let known = match kind {
        "MT_SURVIVAL" => "Supervivencia",
        "MT_DEFENSE" => "Defensa",
        "MT_MOBILE_DEFENSE" => "Defensa móvil",
        "MT_EXTERMINATION" => "Exterminio",
        "MT_CAPTURE" => "Captura",
        "MT_RESCUE" => "Rescate",
        "MT_SABOTAGE" => "Sabotaje",
        "MT_SPY" => "Espionaje",
        "MT_INTEL" => "Espionaje",
        "MT_EXCAVATE" => "Excavación",
        "MT_TERRITORY" => "Interceptación",
        "MT_INTERCEPTION" => "Interceptación",
        "MT_DISRUPTION" => "Disrupción",
        "MT_ASSASSINATION" => "Asesinato",
        "MT_ARTIFACT" => "Disrupción",
        "MT_HIVE" => "Colmena",
        "MT_EVACUATION" => "Defección",
        "MT_RETRIEVAL" => "Secuestro",
        "MT_PURSUIT" => "Persecución",
        "MT_ASSAULT" => "Asalto",
        "MT_ALCHEMY" => "Alquimia",
        "MT_VOID_CASCADE" => "Cascada del Vacío",
        "MT_VOID_FLOOD" => "Inundación del Vacío",
        "MT_VOID_ARMAGEDDON" => "Armagedón del Vacío",
        "MT_CORRUPTION" => "Fisura del Vacío",
        "MT_ARENA" => "Arena",
        "MT_JUNCTION" => "Unión",
        "MT_RAILJACK" => "Railjack",
        "MT_ENDLESS_CAPTURE" => "Legado",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let words = kind
        .trim_start_matches("MT_")
        .replace('_', " ")
        .to_lowercase();
    let mut chars = words.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Why a loadout is suggested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The player pinned it to this type.
    Pinned,
    /// It was equipped for this many of the type's loads.
    Learned(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub slot: usize,
    pub reason: Reason,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Rules {
    /// Mission type to loadout slot, set by hand.
    #[serde(default)]
    pub pinned: BTreeMap<String, usize>,
    /// Mission type to how often each slot was equipped as one loaded.
    #[serde(default)]
    pub seen: BTreeMap<String, BTreeMap<usize, u32>>,
}

impl Rules {
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let temp = dir.join(format!("{FILE}.tmp"));
        std::fs::write(&temp, bytes)?;
        std::fs::rename(temp, dir.join(FILE))
    }

    pub fn record(&mut self, kind: &str, slot: usize) {
        if learnable(kind) {
            *self
                .seen
                .entry(kind.to_owned())
                .or_default()
                .entry(slot)
                .or_default() += 1;
        }
    }

    /// Pin a slot to a type, or with `None` go back to what was learned.
    pub fn pin(&mut self, kind: &str, slot: Option<usize>) {
        match slot {
            Some(slot) => {
                self.pinned.insert(kind.to_owned(), slot);
            }
            None => {
                self.pinned.remove(kind);
            }
        }
    }

    /// The pinned slot, else the one equipped most often for this type (the lower slot on a tie).
    pub fn suggest(&self, kind: &str) -> Option<Suggestion> {
        if let Some(&slot) = self.pinned.get(kind) {
            return Some(Suggestion {
                slot,
                reason: Reason::Pinned,
            });
        }
        let (&slot, &count) = self
            .seen
            .get(kind)?
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))?;
        Some(Suggestion {
            slot,
            reason: Reason::Learned(count),
        })
    }

    /// The common types, then any other type seen or pinned, each once.
    pub fn kinds(&self) -> Vec<String> {
        let mut kinds: Vec<String> = COMMON.iter().map(|kind| (*kind).to_owned()).collect();
        for kind in self.seen.keys().chain(self.pinned.keys()) {
            if !kinds.contains(kind) {
                kinds.push(kind.clone());
            }
        }
        kinds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_load_line_names_the_mission() {
        assert_eq!(
            parse_load(
                "2912.939 Sys [Info]: SyncAutoPopulatedConsumables for mission MT_SURVIVAL with location SolNode72"
            ),
            Some(Mission {
                kind: "MT_SURVIVAL".into(),
                location: "SolNode72".into(),
            })
        );
        let hub = parse_load(
            "403.961 Sys [Info]: SyncAutoPopulatedConsumables for mission MT_ASSASSINATION with location ",
        )
        .unwrap();
        assert_eq!(hub.location, "");
        assert!(hub.learnable());
        let quest = parse_load(
            "1561.624 Sys [Info]: SyncAutoPopulatedConsumables for mission MT_ANY with location TauFornaxAlbrechtsHideaway",
        )
        .unwrap();
        assert!(!quest.learnable());
        assert_eq!(
            parse_load("Game [Info]: OnStateStarted, mission type=MT_ANY"),
            None
        );
    }

    #[::core::prelude::v1::test]
    fn types_read_in_spanish() {
        assert_eq!(kind_name("MT_SURVIVAL"), "Supervivencia");
        assert_eq!(kind_name("MT_NEW_THING"), "New thing");
    }

    #[::core::prelude::v1::test]
    fn a_pin_beats_what_was_learned() {
        let mut rules = Rules::default();
        assert_eq!(rules.suggest("MT_SURVIVAL"), None);
        rules.record("MT_SURVIVAL", 3);
        rules.record("MT_SURVIVAL", 1);
        rules.record("MT_SURVIVAL", 3);
        rules.record("MT_ANY", 2);
        assert_eq!(
            rules.suggest("MT_SURVIVAL"),
            Some(Suggestion {
                slot: 3,
                reason: Reason::Learned(2)
            })
        );
        assert_eq!(rules.suggest("MT_ANY"), None);
        rules.pin("MT_SURVIVAL", Some(5));
        assert_eq!(rules.suggest("MT_SURVIVAL").unwrap().reason, Reason::Pinned);
        rules.pin("MT_SURVIVAL", None);
        assert_eq!(rules.suggest("MT_SURVIVAL").unwrap().slot, 3);
    }

    #[::core::prelude::v1::test]
    fn a_tie_goes_to_the_lower_slot() {
        let mut rules = Rules::default();
        rules.record("MT_DEFENSE", 4);
        rules.record("MT_DEFENSE", 2);
        assert_eq!(rules.suggest("MT_DEFENSE").unwrap().slot, 2);
    }
}
