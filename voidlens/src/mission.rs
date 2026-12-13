//! Which mission the game is loading, from `EE.log`, and which saved loadout suits it.
//!
//! The game writes one line as a mission loads:
//! `Sys [Info]: SyncAutoPopulatedConsumables for mission MT_SURVIVAL with location SolNode72`.
//! Hubs and quests load as `MT_ANY`, and Conclave as `MT_PVP`; neither says what to bring.
//!
//! What each mission type is played with, alone and against each faction, is learned from the
//! loadout equipped when such a mission loads; the player can pin a loadout by hand, which always
//! wins. A rule for the type against the node's faction comes before the type's own.

use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize};

use crate::nodes::Faction;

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

/// What a rule is about: a mission type, and the faction when the node's is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Scope<'a> {
    pub kind: &'a str,
    pub faction: Option<Faction>,
}

impl<'a> Scope<'a> {
    pub fn new(kind: &'a str, faction: Option<Faction>) -> Self {
        Self { kind, faction }
    }

    /// `MT_SURVIVAL` or `MT_SURVIVAL@corpus`, as the rules file keys it.
    pub fn key(self) -> String {
        match self.faction {
            Some(faction) => format!("{}@{}", self.kind, faction.key()),
            None => self.kind.to_owned(),
        }
    }

    pub fn from_key(key: &'a str) -> Option<Self> {
        Some(match key.split_once('@') {
            Some((kind, faction)) => Self::new(kind, Some(Faction::from_key(faction)?)),
            None => Self::new(key, None),
        })
    }

    /// `Supervivencia` or `Supervivencia contra Corpus`.
    pub fn describe(self) -> String {
        match self.faction {
            Some(faction) => format!("{} contra {}", kind_name(self.kind), faction.name()),
            None => kind_name(self.kind),
        }
    }
}

/// Why a loadout is suggested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The player pinned it.
    Pinned,
    /// It was equipped for this many loads.
    Learned(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub slot: usize,
    pub reason: Reason,
    /// Whether the rule was the type against this faction, rather than the type alone.
    pub by_faction: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Rules {
    /// Scope key to loadout slot, set by hand.
    #[serde(default)]
    pub pinned: BTreeMap<String, usize>,
    /// Scope key to how often each slot was equipped as such a mission loaded.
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

    /// Learn from a load: the type alone, and the type against its faction when known.
    pub fn record(&mut self, scope: Scope<'_>, slot: usize) {
        if !learnable(scope.kind) {
            return;
        }
        let mut keys = vec![Scope::new(scope.kind, None).key()];
        if scope.faction.is_some() {
            keys.push(scope.key());
        }
        for key in keys {
            *self.seen.entry(key).or_default().entry(slot).or_default() += 1;
        }
    }

    /// Pin a slot to a scope, or with `None` go back to what was learned.
    pub fn pin(&mut self, scope: Scope<'_>, slot: Option<usize>) {
        match slot {
            Some(slot) => {
                self.pinned.insert(scope.key(), slot);
            }
            None => {
                self.pinned.remove(&scope.key());
            }
        }
    }

    /// The rule for exactly this scope: its pin, else the slot equipped most often (the lower
    /// slot on a tie).
    pub fn rule(&self, scope: Scope<'_>) -> Option<Suggestion> {
        let key = scope.key();
        let by_faction = scope.faction.is_some();
        if let Some(&slot) = self.pinned.get(&key) {
            return Some(Suggestion {
                slot,
                reason: Reason::Pinned,
                by_faction,
            });
        }
        let (&slot, &count) = self
            .seen
            .get(&key)?
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))?;
        Some(Suggestion {
            slot,
            reason: Reason::Learned(count),
            by_faction,
        })
    }

    /// What to bring: the rule for the type against this faction, else the type's own.
    pub fn suggest(&self, scope: Scope<'_>) -> Option<Suggestion> {
        scope
            .faction
            .and_then(|_| self.rule(scope))
            .or_else(|| self.rule(Scope::new(scope.kind, None)))
    }

    /// Every row the arsenal page lists: each common type, then any other type with a rule, each
    /// followed by its faction rules.
    pub fn scopes(&self) -> Vec<String> {
        let mut kinds: Vec<String> = COMMON.iter().map(|kind| (*kind).to_owned()).collect();
        let keyed: Vec<&String> = self.seen.keys().chain(self.pinned.keys()).collect();
        for key in &keyed {
            let kind = key.split('@').next().unwrap_or(key);
            if !kinds.iter().any(|known| known == kind) {
                kinds.push(kind.to_owned());
            }
        }
        let mut rows = Vec::new();
        for kind in kinds {
            rows.push(kind.clone());
            let mut factions: Vec<&String> = keyed
                .iter()
                .copied()
                .filter(|key| key.split_once('@').is_some_and(|(k, _)| k == kind))
                .collect();
            factions.sort();
            factions.dedup();
            rows.extend(factions.into_iter().cloned());
        }
        rows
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

    const SURVIVAL: Scope<'static> = Scope {
        kind: "MT_SURVIVAL",
        faction: None,
    };
    const SURVIVAL_CORPUS: Scope<'static> = Scope {
        kind: "MT_SURVIVAL",
        faction: Some(Faction::Corpus),
    };

    #[::core::prelude::v1::test]
    fn a_pin_beats_what_was_learned() {
        let mut rules = Rules::default();
        assert_eq!(rules.suggest(SURVIVAL), None);
        rules.record(SURVIVAL, 3);
        rules.record(SURVIVAL, 1);
        rules.record(SURVIVAL, 3);
        rules.record(Scope::new("MT_ANY", None), 2);
        assert_eq!(
            rules.suggest(SURVIVAL),
            Some(Suggestion {
                slot: 3,
                reason: Reason::Learned(2),
                by_faction: false,
            })
        );
        assert_eq!(rules.suggest(Scope::new("MT_ANY", None)), None);
        rules.pin(SURVIVAL, Some(5));
        assert_eq!(rules.suggest(SURVIVAL).unwrap().reason, Reason::Pinned);
        rules.pin(SURVIVAL, None);
        assert_eq!(rules.suggest(SURVIVAL).unwrap().slot, 3);
    }

    #[::core::prelude::v1::test]
    fn a_faction_rule_comes_before_the_type() {
        let mut rules = Rules::default();
        rules.record(SURVIVAL, 1);
        rules.record(SURVIVAL, 1);
        // Against Corpus the type falls back to its own rule until Corpus has one.
        assert_eq!(rules.suggest(SURVIVAL_CORPUS).unwrap().slot, 1);
        assert!(!rules.suggest(SURVIVAL_CORPUS).unwrap().by_faction);
        rules.record(SURVIVAL_CORPUS, 6);
        let corpus = rules.suggest(SURVIVAL_CORPUS).unwrap();
        assert_eq!((corpus.slot, corpus.by_faction), (6, true));
        // The Corpus load also counted for the type, which still prefers 1.
        assert_eq!(rules.suggest(SURVIVAL).unwrap().slot, 1);
        assert_eq!(rules.seen["MT_SURVIVAL"][&6], 1);
        // A Grineer survival has no rule of its own yet.
        let grineer = Scope::new("MT_SURVIVAL", Some(Faction::Grineer));
        assert_eq!(rules.suggest(grineer).unwrap().slot, 1);
    }

    #[::core::prelude::v1::test]
    fn a_tie_goes_to_the_lower_slot() {
        let mut rules = Rules::default();
        let defense = Scope::new("MT_DEFENSE", None);
        rules.record(defense, 4);
        rules.record(defense, 2);
        assert_eq!(rules.suggest(defense).unwrap().slot, 2);
    }

    #[::core::prelude::v1::test]
    fn scopes_list_faction_rules_under_their_type() {
        let mut rules = Rules::default();
        rules.record(SURVIVAL_CORPUS, 1);
        rules.pin(Scope::new("MT_HIVE", Some(Faction::Infested)), Some(2));
        let rows = rules.scopes();
        let survival = rows.iter().position(|row| row == "MT_SURVIVAL").unwrap();
        assert_eq!(rows[survival + 1], "MT_SURVIVAL@corpus");
        assert!(rows.ends_with(&["MT_HIVE".to_owned(), "MT_HIVE@infested".to_owned()]));
        assert_eq!(
            Scope::from_key("MT_SURVIVAL@corpus").unwrap().describe(),
            "Supervivencia contra Corpus"
        );
        assert_eq!(Scope::from_key("MT_SURVIVAL@nope"), None);
    }
}
