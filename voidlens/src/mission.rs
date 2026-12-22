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
const SELECT_MARKER: &str = "Set squad mission: ";

/// A node picked on the star chart, before anything loads: the moment a loadout can still change.
/// The game writes `Net [Info]: Set squad mission: {"difficulty":1,"name":"SolNode405"}`, and the
/// same line empty when the pick is cancelled.
#[derive(Clone, Debug, PartialEq)]
pub enum Selection {
    Node { location: String, difficulty: f64 },
    Cleared,
}

pub fn parse_selection(line: &str) -> Option<Selection> {
    let rest = line[line.find(SELECT_MARKER)? + SELECT_MARKER.len()..].trim();
    if rest.is_empty() {
        return Some(Selection::Cleared);
    }
    let value: serde_json::Value = serde_json::from_str(rest).ok()?;
    Some(Selection::Node {
        location: value.get("name")?.as_str()?.to_owned(),
        difficulty: value
            .get("difficulty")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.),
    })
}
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
pub const COMMON: [&str; 11] = [
    "MT_SURVIVAL",
    "MT_DEFENSE",
    "MT_MOBILE_DEFENSE",
    "MT_EXTERMINATION",
    "MT_CAPTURE",
    "MT_RESCUE",
    "MT_SABOTAGE",
    "MT_INTEL",
    "MT_EXCAVATE",
    "MT_TERRITORY",
    "MT_ARTIFACT",
];

/// The type as the game client names it, or a readable form of an unknown code.
pub fn kind_name(kind: &str) -> String {
    let known = match kind {
        "MT_SURVIVAL" => tr!("Supervivencia", "Survival"),
        "MT_DEFENSE" => tr!("Defensa", "Defense"),
        "MT_MOBILE_DEFENSE" => tr!("Defensa móvil", "Mobile Defense"),
        "MT_EXTERMINATION" => tr!("Exterminio", "Exterminate"),
        "MT_CAPTURE" => tr!("Captura", "Capture"),
        "MT_RESCUE" => tr!("Rescate", "Rescue"),
        "MT_SABOTAGE" => tr!("Sabotaje", "Sabotage"),
        "MT_SPY" => tr!("Espionaje", "Spy"),
        "MT_INTEL" => tr!("Espionaje", "Spy"),
        "MT_EXCAVATE" => tr!("Excavación", "Excavation"),
        "MT_TERRITORY" => tr!("Interceptación", "Interception"),
        "MT_INTERCEPTION" => tr!("Interceptación", "Interception"),
        "MT_DISRUPTION" => tr!("Disrupción", "Disruption"),
        "MT_ASSASSINATION" => tr!("Asesinato", "Assassination"),
        "MT_ARTIFACT" => tr!("Disrupción", "Disruption"),
        "MT_HIVE" => tr!("Colmena", "Hive"),
        "MT_EVACUATION" => tr!("Defección", "Defection"),
        "MT_RETRIEVAL" => tr!("Secuestro", "Hijack"),
        "MT_PURSUIT" => tr!("Persecución", "Pursuit"),
        "MT_ASSAULT" => tr!("Asalto", "Assault"),
        "MT_ALCHEMY" => tr!("Alquimia", "Alchemy"),
        "MT_VOID_CASCADE" => tr!("Cascada del Vacío", "Void Cascade"),
        "MT_VOID_FLOOD" => tr!("Inundación del Vacío", "Void Flood"),
        "MT_VOID_ARMAGEDDON" => tr!("Armagedón del Vacío", "Void Armageddon"),
        "MT_CORRUPTION" => tr!("Fisura del Vacío", "Void Fissure"),
        "MT_ARENA" => tr!("Arena", "Arena"),
        "MT_JUNCTION" => tr!("Unión", "Junction"),
        "MT_RAILJACK" => tr!("Railjack", "Railjack"),
        "MT_ENDLESS_CAPTURE" => tr!("Legado", "Legacy"),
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
            Some(faction) => trf!(
                "{} contra {}",
                "{} against {}",
                kind_name(self.kind),
                faction.name()
            ),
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
    /// What each node was seen to load as, which a pick on the star chart does not say.
    #[serde(default)]
    pub node_kinds: BTreeMap<String, String>,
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

    /// Remember what a node loads as.
    pub fn learn_node(&mut self, location: &str, kind: &str) {
        if !location.is_empty() && kind.starts_with("MT_") {
            self.node_kinds.insert(location.to_owned(), kind.to_owned());
        }
    }

    /// What a picked node will load as: what it was seen to load as, else the table's type.
    pub fn node_kind(&self, location: &str, table: Option<&'static str>) -> Option<String> {
        self.node_kinds
            .get(location)
            .cloned()
            .or_else(|| table.map(str::to_owned))
    }

    /// Learn from a load: the type alone, and the type against its faction when known. Unused
    /// since the game is read once per session: a mission load no longer says what is equipped.
    #[allow(dead_code)]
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
    fn a_pick_on_the_star_chart_names_the_node() {
        assert_eq!(
            parse_selection(
                r#"5188.964 Net [Info]: Set squad mission: {"difficulty":1,"name":"SolNode405"}"#
            ),
            Some(Selection::Node {
                location: "SolNode405".into(),
                difficulty: 1.
            })
        );
        assert_eq!(
            parse_selection("5190.156 Net [Info]: Set squad mission: "),
            Some(Selection::Cleared)
        );
        assert_eq!(
            parse_selection("Script [Info]: ThemedSquadOverlay.lua: ResetSquadMission"),
            None
        );
    }

    #[::core::prelude::v1::test]
    fn a_seen_load_beats_the_table_for_a_node() {
        let mut rules = Rules::default();
        assert_eq!(
            rules
                .node_kind("SolNode412", Some("MT_TERRITORY"))
                .as_deref(),
            Some("MT_TERRITORY")
        );
        rules.learn_node("SolNode412", "MT_INTERCEPTION");
        assert_eq!(
            rules
                .node_kind("SolNode412", Some("MT_TERRITORY"))
                .as_deref(),
            Some("MT_INTERCEPTION")
        );
        assert_eq!(rules.node_kind("SolNode1", None), None);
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
