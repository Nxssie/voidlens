//! The star chart: what each node the game loads is called and which faction holds it, from
//! WFCD's `solNodes.json`. Cached under `catalog/sol-nodes.json` and refreshed weekly; a node the
//! table does not know (the newest ones) simply has no faction.
//!
//! The faction is what a loadout's damage answers to, so it is kept as its own type: element
//! advice per faction will hang off [`Faction`].

use std::{collections::HashMap, fs, path::Path, time::Duration};

use serde::Deserialize;

const URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-worldstate-data/master/data/solNodes.json";
const FILE: &str = "sol-nodes.json";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Faction {
    Grineer,
    Corpus,
    Infested,
    /// Orokin and the Corrupted fight alike and the table uses both names.
    Orokin,
    Sentient,
    Murmur,
    Crossfire,
}

impl Faction {
    pub const ALL: [Faction; 7] = [
        Self::Grineer,
        Self::Corpus,
        Self::Infested,
        Self::Orokin,
        Self::Sentient,
        Self::Murmur,
        Self::Crossfire,
    ];

    /// The table's spelling.
    fn from_table(enemy: &str) -> Option<Self> {
        Some(match enemy {
            "Grineer" => Self::Grineer,
            "Corpus" => Self::Corpus,
            "Infested" | "Infestation" => Self::Infested,
            "Orokin" | "Corrupted" => Self::Orokin,
            "Sentient" => Self::Sentient,
            "The Murmur" | "Murmur" => Self::Murmur,
            "Crossfire" => Self::Crossfire,
            _ => return None,
        })
    }

    /// A stable key for saved rules.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Grineer => "grineer",
            Self::Corpus => "corpus",
            Self::Infested => "infested",
            Self::Orokin => "orokin",
            Self::Sentient => "sentient",
            Self::Murmur => "murmur",
            Self::Crossfire => "crossfire",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|faction| faction.key() == key)
    }

    /// As the game client names it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Grineer => tr!("Grineer", "Grineer"),
            Self::Corpus => tr!("Corpus", "Corpus"),
            Self::Infested => tr!("Infestados", "Infested"),
            Self::Orokin => tr!("Orokin", "Orokin"),
            Self::Sentient => tr!("Sentients", "Sentient"),
            Self::Murmur => tr!("El Murmullo", "The Murmur"),
            Self::Crossfire => tr!("Fuego cruzado", "Crossfire"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// `Outer Terminus (Pluto)`.
    pub name: String,
    pub faction: Option<Faction>,
    /// The mission code the table's type stands for, when it maps to one.
    pub kind: Option<&'static str>,
}

/// The game's mission code for the table's type, as the load line spells it. A best guess: what a
/// node actually loads as is learned from its load line and wins over this.
fn kind_code(kind: &str) -> Option<&'static str> {
    let kind = kind
        .trim_start_matches("Dark Sector ")
        .trim_end_matches(" (Archwing)");
    Some(match kind {
        "Survival" => "MT_SURVIVAL",
        "Defense" | "Mirror Defense" => "MT_DEFENSE",
        "Mobile Defense" => "MT_MOBILE_DEFENSE",
        "Extermination" => "MT_EXTERMINATION",
        "Capture" => "MT_CAPTURE",
        "Rescue" => "MT_RESCUE",
        "Sabotage" | "Orokin Sabotage" | "Hive Sabotage" => "MT_SABOTAGE",
        "Spy" => "MT_INTEL",
        "Excavation" => "MT_EXCAVATE",
        "Interception" => "MT_TERRITORY",
        "Disruption" => "MT_ARTIFACT",
        "Assassination" => "MT_ASSASSINATION",
        "Hijack" => "MT_RETRIEVAL",
        "Defection" => "MT_EVACUATION",
        "Hive" => "MT_HIVE",
        "Alchemy" => "MT_ALCHEMY",
        "Void Flood" => "MT_VOID_FLOOD",
        "Void Cascade" => "MT_VOID_CASCADE",
        "Void Armageddon" => "MT_VOID_ARMAGEDDON",
        "Arena" => "MT_ARENA",
        _ => return None,
    })
}

#[derive(Default)]
pub struct Nodes(HashMap<String, Node>);

impl Nodes {
    pub fn get(&self, location: &str) -> Option<&Node> {
        self.0.get(location)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

#[derive(Deserialize)]
struct Entry {
    value: Option<String>,
    enemy: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

pub fn parse(bytes: &[u8]) -> Option<Nodes> {
    let table: HashMap<String, Entry> = serde_json::from_slice(bytes).ok()?;
    let nodes: HashMap<String, Node> = table
        .into_iter()
        .filter_map(|(key, entry)| {
            Some((
                key,
                Node {
                    name: entry.value?,
                    faction: entry.enemy.as_deref().and_then(Faction::from_table),
                    kind: entry.kind.as_deref().and_then(kind_code),
                },
            ))
        })
        .collect();
    (!nodes.is_empty()).then_some(Nodes(nodes))
}

/// The cached table when it is fresh, else a download, else whatever cache there is.
pub fn load(dir: &Path) -> Option<Nodes> {
    let path = dir.join("catalog").join(FILE);
    let fresh = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && let Some(nodes) = fs::read(&path).ok().and_then(|b| parse(&b)) {
        return Some(nodes);
    }
    let downloaded = reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()
        .ok()
        .and_then(|client| client.get(URL).send().ok())
        .filter(|response| response.status().is_success())
        .and_then(|response| response.bytes().ok())
        .and_then(|bytes| {
            let nodes = parse(&bytes)?;
            let _ = fs::create_dir_all(path.parent()?);
            let temp = path.with_extension("tmp");
            if fs::write(&temp, &bytes).is_ok() {
                let _ = fs::rename(temp, &path);
            }
            Some(nodes)
        });
    downloaded.or_else(|| fs::read(&path).ok().and_then(|b| parse(&b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn nodes_carry_their_name_and_faction() {
        let nodes = parse(
            br#"{
                "SolNode72": {"value": "Outer Terminus (Pluto)", "enemy": "Corpus", "type": "Defense"},
                "SolNode1": {"value": "Galatea (Neptune)", "enemy": "The Murmur"},
                "SolNode9": {"value": "Odd (Void)", "enemy": "Corrupted"},
                "ZarimanHub": {"value": "Chrysalith (Zariman)", "enemy": "Tenno"},
                "Broken": {"enemy": "Grineer"}
            }"#,
        )
        .unwrap();
        assert_eq!(nodes.len(), 4);
        let node = nodes.get("SolNode72").unwrap();
        assert_eq!(node.name, "Outer Terminus (Pluto)");
        assert_eq!(node.faction, Some(Faction::Corpus));
        assert_eq!(node.kind, Some("MT_DEFENSE"));
        assert_eq!(nodes.get("SolNode1").unwrap().kind, None);
        assert_eq!(
            nodes.get("SolNode1").unwrap().faction,
            Some(Faction::Murmur)
        );
        assert_eq!(
            nodes.get("SolNode9").unwrap().faction,
            Some(Faction::Orokin)
        );
        assert_eq!(nodes.get("ZarimanHub").unwrap().faction, None);
        assert!(nodes.get("TauNode120").is_none());
    }

    #[::core::prelude::v1::test]
    fn faction_keys_round_trip() {
        for faction in Faction::ALL {
            assert_eq!(Faction::from_key(faction.key()), Some(faction));
        }
    }
}
