//! The arsenal's saved loadouts, read from the same inventory a Full sync downloads: each
//! `LoadOutPresets.NORMAL` preset with its name and the warframe and weapons it holds, and which
//! one is equipped now. Read only: Void Lens never changes a loadout, it only suggests one.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use warframe_acquisition::{AcquisitionError, InventoryAuthorization, InventoryTransport};

const FILE: &str = "loadouts.json";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Preset {
    /// Its place in the arsenal's list, from 1.
    pub slot: usize,
    /// The name the player gave it; empty when it has none.
    pub name: String,
    pub warframe: Option<String>,
    pub primary: Option<String>,
    pub secondary: Option<String>,
    pub melee: Option<String>,
    /// What each slot holds and which of its mod configurations the preset uses. Element advice
    /// starts from here: the item's mods in that configuration say what damage it deals.
    #[serde(default)]
    pub gear: Vec<Gear>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Gear {
    pub slot: Slot,
    /// The item's unique name, `/Lotus/Powersuits/Saryn/SarynPrime`.
    pub path: String,
    /// The mod configuration in use, from 0 (the arsenal's A).
    pub config: u32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    #[default]
    Warframe,
    Primary,
    Secondary,
    Melee,
}

impl Slot {
    /// The key a preset holds the slot under.
    const fn key(self) -> &'static str {
        match self {
            Self::Warframe => "s",
            Self::Primary => "l",
            Self::Secondary => "p",
            Self::Melee => "m",
        }
    }

    const ALL: [Slot; 4] = [Self::Warframe, Self::Primary, Self::Secondary, Self::Melee];
}

impl Preset {
    /// `Config 3 · Saryn Prime`, or the player's own name for it.
    pub fn label(&self) -> String {
        let name = if self.name.trim().is_empty() {
            trf!("Config {}", "Loadout {}", self.slot)
        } else {
            trf!(
                "Config {} «{}»",
                "Loadout {} \"{}\"",
                self.slot,
                self.name.trim()
            )
        };
        match &self.warframe {
            Some(warframe) => {
                format!("{name} · {}", crate::names::item(warframe))
            }
            None => name,
        }
    }

    /// The weapons, in arsenal order, for the line under the label.
    pub fn weapons(&self) -> String {
        [&self.primary, &self.secondary, &self.melee]
            .into_iter()
            .flatten()
            .map(|weapon| crate::names::item(weapon))
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Loadouts {
    pub presets: Vec<Preset>,
    /// The slot equipped when the inventory was read.
    pub current: Option<usize>,
}

impl Loadouts {
    pub fn get(&self, slot: usize) -> Option<&Preset> {
        self.presets.iter().find(|preset| preset.slot == slot)
    }
}

fn oid(value: &Value) -> Option<&str> {
    value
        .get("$oid")
        .and_then(Value::as_str)
        .or_else(|| value.get("ItemId").and_then(oid))
        .or_else(|| value.as_str())
}

/// The presets of an inventory body, item names resolved through `name` from each item's
/// `ItemType`. None when the body has no `LoadOutPresets` at all.
pub fn parse(body: &[u8], name: impl Fn(&str) -> Option<String>) -> Option<Loadouts> {
    let inventory: Value = serde_json::from_slice(body).ok()?;
    let mut items: HashMap<&str, &str> = HashMap::new();
    for kind in ["Suits", "LongGuns", "Pistols", "Melee"] {
        for item in inventory
            .get(kind)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let (Some(id), Some(path)) = (
                item.get("ItemId").and_then(oid),
                item.get("ItemType").and_then(Value::as_str),
            ) {
                items.insert(id, path);
            }
        }
    }
    let resolve = |preset: &Value, key: &str| {
        let id = preset.get(key).and_then(oid)?;
        let path = items.get(id)?;
        Some(name(path).unwrap_or_else(|| last_segment(path)))
    };
    let normal = inventory
        .get("LoadOutPresets")?
        .get("NORMAL")
        .and_then(Value::as_array)?;
    let current: Vec<&str> = inventory
        .get("CurrentLoadOutIds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(oid)
        .collect();
    let mut loadouts = Loadouts::default();
    for (index, preset) in normal.iter().enumerate() {
        let slot = index + 1;
        if preset
            .get("ItemId")
            .and_then(oid)
            .is_some_and(|id| current.contains(&id))
        {
            loadouts.current = Some(slot);
        }
        loadouts.presets.push(Preset {
            slot,
            name: preset
                .get("n")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            warframe: resolve(preset, "s"),
            primary: resolve(preset, "l"),
            secondary: resolve(preset, "p"),
            melee: resolve(preset, "m"),
            gear: Slot::ALL
                .into_iter()
                .filter_map(|slot| {
                    let held = preset.get(slot.key())?;
                    let path = items.get(held.get("ItemId").and_then(oid)?)?;
                    Some(Gear {
                        slot,
                        path: (*path).to_owned(),
                        config: held
                            .get("mod")
                            .and_then(Value::as_u64)
                            .and_then(|config| u32::try_from(config).ok())
                            .unwrap_or(0),
                    })
                })
                .collect(),
        });
    }
    Some(loadouts)
}

/// What an item the catalogue does not know is called: the modular weapons by their kind,
/// anything else by the last segment of its path (`/Lotus/Powersuits/Saryn/SarynPrime` reads as
/// `SarynPrime`).
fn last_segment(path: &str) -> String {
    let segment = path.rsplit('/').next().unwrap_or(path);
    match segment {
        "LotusModularSecondary" | "LotusModularSecondaryBeam" | "LotusModularSecondaryShotgun" => {
            "Kitgun".to_owned()
        }
        "LotusModularPrimary" | "LotusModularPrimaryBeam" | "LotusModularPrimaryShotgun" => {
            "Kitgun".to_owned()
        }
        "LotusModularWeapon" => "Zaw".to_owned(),
        _ => segment.to_owned(),
    }
}

pub fn load(dir: &Path) -> Loadouts {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, loadouts: &Loadouts) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(loadouts).map_err(std::io::Error::other)?;
    let temp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&temp, bytes)?;
    std::fs::rename(temp, dir.join(FILE))
}

/// An inventory transport that keeps a copy of the body it fetched, so the presets can be read
/// from the same download as everything else rather than from a second request.
pub struct Keeping<T> {
    inner: T,
    body: Arc<Mutex<Option<Vec<u8>>>>,
}

impl<T> Keeping<T> {
    pub fn new(inner: T) -> (Self, Arc<Mutex<Option<Vec<u8>>>>) {
        let body = Arc::new(Mutex::new(None));
        (
            Self {
                inner,
                body: Arc::clone(&body),
            },
            body,
        )
    }
}

impl<T: InventoryTransport> InventoryTransport for Keeping<T> {
    fn fetch(&self, authorization: &InventoryAuthorization) -> Result<Vec<u8>, AcquisitionError> {
        let body = self.inner.fetch(authorization)?;
        if let Ok(mut kept) = self.body.lock() {
            *kept = Some(body.clone());
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{
        "Suits": [{"ItemType": "/Lotus/Powersuits/Saryn/SarynPrime", "ItemId": {"$oid": "a1"}}],
        "LongGuns": [{"ItemType": "/Lotus/Weapons/Tenno/Rifle/Unknown", "ItemId": {"$oid": "b1"}}],
        "Pistols": [],
        "Melee": [{"ItemType": "/Lotus/Weapons/Tenno/Melee/Glaive/PrimeGlaive", "ItemId": {"$oid": "c1"}}],
        "LoadOutPresets": {"NORMAL": [
            {"ItemId": {"$oid": "p1"}, "n": "Supervivencia", "s": {"ItemId": {"$oid": "a1"}}, "l": {"ItemId": {"$oid": "b1"}, "mod": 2}, "m": {"ItemId": {"$oid": "c1"}}},
            {"ItemId": {"$oid": "p2"}, "s": {"ItemId": {"$oid": "gone"}}}
        ]},
        "CurrentLoadOutIds": [{"$oid": "p2"}]
    }"#;

    fn names(path: &str) -> Option<String> {
        match path {
            "/Lotus/Powersuits/Saryn/SarynPrime" => Some("Saryn Prime".into()),
            "/Lotus/Weapons/Tenno/Melee/Glaive/PrimeGlaive" => Some("Glaive Prime".into()),
            _ => None,
        }
    }

    #[::core::prelude::v1::test]
    fn presets_resolve_their_items_and_the_equipped_one() {
        let loadouts = parse(BODY.as_bytes(), names).unwrap();
        assert_eq!(loadouts.current, Some(2));
        let first = loadouts.get(1).unwrap();
        assert_eq!(first.label(), "Config 1 «Supervivencia» · Saryn Prime");
        assert_eq!(first.weapons(), "Unknown · Glaive Prime");
        assert_eq!(
            first.gear[1],
            Gear {
                slot: Slot::Primary,
                path: "/Lotus/Weapons/Tenno/Rifle/Unknown".into(),
                config: 2,
            }
        );
        assert_eq!(first.gear.len(), 3);
        let second = loadouts.get(2).unwrap();
        assert_eq!(second.label(), "Config 2");
        assert_eq!(second.weapons(), "");
    }

    #[::core::prelude::v1::test]
    fn a_body_without_presets_has_none() {
        assert_eq!(parse(b"{}", names), None);
        assert_eq!(parse(b"not json", names), None);
    }
}
