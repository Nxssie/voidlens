//! The warframe builds already in the game, read from the inventory a Full sync downloads: each
//! frame's mod configurations (A, B, C...) with their ranks, its forma and its reactor, as editor
//! [`Build`]s. Read only, from the same download as everything else: nothing here asks the game or
//! DE's servers for more, and nothing is ever written back.
//!
//! A config's `Upgrades` holds one entry per slot: `""` when empty, a 24-hex id of a row in the
//! inventory's own `Upgrades` (a ranked copy, its rank in `UpgradeFingerprint.lvl`), or a mod's
//! path (an unranked copy). Indices 0..8 are the general slots, 8 the aura and 9 the exilus; the
//! frame's `Polarity` uses the same indices for the slots a forma changed. Arcanes come after the
//! mods and are told apart by their path. The aura and exilus
//! places come from community tooling rather than DE, so a config whose 8 and 9 read the other way
//! round (an aura at 9) is put right by the mod's own kind.

use super::{Build, Polarity, Slotted};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, path::Path};

const FILE: &str = "game-builds.json";
const AURA: usize = 8;
const EXILUS: usize = 9;
/// `Features` bit for an installed Orokin Reactor.
const DOUBLE_CAPACITY: u64 = 1;

/// One config of one frame as the game holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameConfig {
    /// From 0, the arsenal's A.
    pub index: usize,
    /// The editor's build; its `name` is the player's own name for the config, when it has one.
    pub build: Build,
}

impl GameConfig {
    /// `A`, `B`... as the arsenal labels its configs.
    pub fn letter(&self) -> char {
        char::from(b'A' + (self.index.min(25) as u8))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GameBuilds {
    /// Configs by the frame's `unique`, configs without a single mod left out.
    pub frames: HashMap<String, Vec<GameConfig>>,
}

impl GameBuilds {
    pub fn configs(&self, frame: &str) -> &[GameConfig] {
        self.frames.get(frame).map_or(&[], Vec::as_slice)
    }
}

fn oid(value: &Value) -> Option<&str> {
    value
        .get("$oid")
        .or_else(|| value.get("$id"))
        .and_then(Value::as_str)
        .or_else(|| value.as_str())
}

/// A fingerprint's `lvl`: the game writes it as JSON inside a string, older rows as an object.
fn rank(fingerprint: &Value) -> u8 {
    let decoded;
    let fingerprint = match fingerprint.as_str() {
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(value) => {
                decoded = value;
                &decoded
            }
            Err(_) => return 0,
        },
        None => fingerprint,
    };
    fingerprint
        .get("lvl")
        .and_then(Value::as_u64)
        .map_or(0, |lvl| lvl.min(u64::from(u8::MAX)) as u8)
}

fn polarity(value: &str) -> Option<Polarity> {
    Some(match value {
        "AP_ATTACK" => Polarity::Madurai,
        "AP_DEFENSE" => Polarity::Vazarin,
        "AP_TACTIC" => Polarity::Naramon,
        "AP_POWER" => Polarity::Zenurik,
        "AP_WARD" => Polarity::Unairu,
        "AP_PRECEPT" => Polarity::Penjaga,
        "AP_UMBRA" => Polarity::Umbra,
        "AP_ANY" => Polarity::Universal,
        // `AP_UNIVERSAL` is a slot a forma left blank, which the editor cannot say apart from the
        // innate polarity; anything else is a polarity it does not know.
        _ => return None,
    })
}

fn is_arcane(path: &str) -> bool {
    path.contains("/CosmeticEnhancers/")
}

fn is_aura(path: &str) -> bool {
    path.contains("/Mods/Aura/")
}

/// Every frame's configs in an inventory body. None when the body has no `Suits` at all.
pub fn parse(body: &[u8]) -> Option<GameBuilds> {
    let inventory: Value = serde_json::from_slice(body).ok()?;
    let suits = inventory.get("Suits")?.as_array()?;
    let ranked: HashMap<&str, (&str, u8)> = inventory
        .get("Upgrades")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row.get("ItemId").and_then(oid)?;
            let path = row.get("ItemType").and_then(Value::as_str)?;
            let rank = row.get("UpgradeFingerprint").map_or(0, rank);
            Some((id, (path, rank)))
        })
        .collect();
    let resolve = |entry: &Value| -> Option<Slotted> {
        let text = entry.as_str().or_else(|| oid(entry))?;
        let (unique, rank) = if text.starts_with("/Lotus/") {
            (text, 0)
        } else {
            *ranked.get(text)?
        };
        Some(Slotted {
            unique: unique.to_owned(),
            rank,
        })
    };
    let mut builds = GameBuilds::default();
    for suit in suits {
        let Some(frame) = suit.get("ItemType").and_then(Value::as_str) else {
            continue;
        };
        let reactor = suit
            .get("Features")
            .and_then(Value::as_u64)
            .is_some_and(|features| features & DOUBLE_CAPACITY != 0);
        let mut forma: [Option<Polarity>; 10] = [None; 10];
        for slot in suit
            .get("Polarity")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let index = slot.get("Slot").and_then(Value::as_u64);
            let value = slot.get("Value").and_then(Value::as_str).and_then(polarity);
            if let (Some(index), Some(value)) = (index, value)
                && let Some(place) = forma.get_mut(index as usize)
            {
                *place = Some(value);
            }
        }
        // Shards sit on the frame, not on a config: every config carries the same five.
        let mut shards: [Option<String>; 5] = Default::default();
        for (place, upgrade) in shards.iter_mut().zip(
            suit.get("ArchonCrystalUpgrades")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        ) {
            *place = upgrade
                .get("UpgradeType")
                .and_then(Value::as_str)
                .filter(|path| super::shards::parse(path).is_some())
                .map(str::to_owned);
        }
        let mut configs = Vec::new();
        for (index, config) in suit
            .get("Configs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let mut slots: [Option<Slotted>; 10] = Default::default();
            let mut arcanes: [Option<Slotted>; 2] = Default::default();
            let mut arcane_places = arcanes.iter_mut();
            for (index, entry) in config
                .get("Upgrades")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                let Some(slotted) = resolve(entry) else {
                    continue;
                };
                // Arcanes sit after the mods (10 and 11 by community tooling); known by their
                // path wherever they are, so a different index never puts one in a mod slot.
                if is_arcane(&slotted.unique) {
                    if let Some(place) = arcane_places.next() {
                        *place = Some(slotted);
                    }
                } else if let Some(place) = slots.get_mut(index) {
                    *place = Some(slotted);
                }
            }
            if slots.iter().chain(arcanes.iter()).all(Option::is_none) {
                continue;
            }
            let mut forma = forma;
            let aura_at_exilus = slots[EXILUS].as_ref().is_some_and(|m| is_aura(&m.unique))
                && !slots[AURA].as_ref().is_some_and(|m| is_aura(&m.unique));
            if aura_at_exilus {
                log::debug!("game builds: {frame} config {index} holds its aura at index 9");
                slots.swap(AURA, EXILUS);
                forma.swap(AURA, EXILUS);
            }
            let [g0, g1, g2, g3, g4, g5, g6, g7, aura, exilus] = slots;
            configs.push(GameConfig {
                index,
                build: Build {
                    name: config
                        .get("Name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_owned(),
                    frame: frame.to_owned(),
                    reactor,
                    aura,
                    exilus,
                    general: [g0, g1, g2, g3, g4, g5, g6, g7],
                    forma_aura: forma[AURA],
                    forma_exilus: forma[EXILUS],
                    forma_general: [
                        forma[0], forma[1], forma[2], forma[3], forma[4], forma[5], forma[6],
                        forma[7],
                    ],
                    arcanes,
                    shards: shards.clone(),
                },
            });
        }
        if !configs.is_empty() {
            // A frame owned twice keeps the copy with more configs filled in.
            let kept = builds.frames.entry(frame.to_owned()).or_default();
            if configs.len() > kept.len() {
                *kept = configs;
            }
        }
    }
    Some(builds)
}

pub fn load(dir: &Path) -> GameBuilds {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, builds: &GameBuilds) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(builds).map_err(std::io::Error::other)?;
    let temp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&temp, bytes)?;
    std::fs::rename(temp, dir.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaa";

    fn body(upgrades: &str) -> String {
        format!(
            r#"{{
            "Suits": [{{
                "ItemType": "/Lotus/Powersuits/Wisp/WispPrime",
                "ItemId": {{"$oid": "s1"}},
                "Features": 3,
                "ArchonCrystalUpgrades": [
                    {{"UpgradeType": "/Lotus/Upgrades/Invigorations/ArchonCrystalUpgrades/ArchonCrystalUpgradeWarframeHealthMaxMythic", "Color": "ACC_BLUE_MYTHIC"}},
                    {{}},
                    {{"UpgradeType": "/Lotus/Upgrades/Invigorations/ArchonCrystalUpgrades/ArchonCrystalUpgradeWarframeAbilityStrength"}}
                ],
                "Polarity": [{{"Slot": 1, "Value": "AP_ATTACK"}}, {{"Slot": 8, "Value": "AP_ANY"}},
                             {{"Slot": 4, "Value": "AP_UNIVERSAL"}}],
                "Configs": [
                    {{"Upgrades": {upgrades}, "Name": " Supervivencia "}},
                    {{"Upgrades": ["", "", ""]}},
                    {{"Upgrades": ["/Lotus/Upgrades/Mods/Warframe/AvatarShieldMaxMod"]}}
                ]
            }}],
            "Upgrades": [{{"ItemId": {{"$oid": "{ID}"}},
                          "ItemType": "/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod",
                          "UpgradeFingerprint": "{{\"lvl\":5}}"}}]
        }}"#
        )
    }

    #[test]
    fn configs_read_ranks_slots_forma_and_the_reactor() {
        let text = body(&format!(
            r#"["{ID}", "", "/Lotus/Upgrades/Mods/Warframe/AvatarHealthMaxMod", "", "", "", "", "",
                "/Lotus/Upgrades/Mods/Aura/PlayerEnergyRegenAuraMod", "/Lotus/Upgrades/Mods/Warframe/Exilus",
                "/Lotus/Upgrades/CosmeticEnhancers/Utility/AbilityStrengthAndCritDamageWhenInvisible"]"#
        ));
        let builds = parse(text.as_bytes()).unwrap();
        let configs = builds.configs("/Lotus/Powersuits/Wisp/WispPrime");
        // The empty B is left out; A and C keep their own letters.
        assert_eq!(
            configs.iter().map(GameConfig::letter).collect::<String>(),
            "AC"
        );
        let a = &configs[0].build;
        assert_eq!(a.name, "Supervivencia");
        assert!(a.reactor);
        assert_eq!(a.general[0].as_ref().unwrap().rank, 5);
        assert_eq!(
            a.general[2].as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Warframe/AvatarHealthMaxMod"
        );
        assert_eq!(a.general[2].as_ref().unwrap().rank, 0);
        assert!(a.aura.as_ref().unwrap().unique.contains("/Aura/"));
        assert!(a.exilus.is_some());
        assert_eq!(a.forma_general[1], Some(Polarity::Madurai));
        assert_eq!(a.forma_general[4], None);
        assert_eq!(a.forma_aura, Some(Polarity::Universal));
        assert!(
            a.arcanes[0]
                .as_ref()
                .unwrap()
                .unique
                .contains("CosmeticEnhancers")
        );
        assert_eq!(a.arcanes[1], None);
        assert!(a.shards[0].as_ref().unwrap().ends_with("HealthMaxMythic"));
        assert_eq!(a.shards[1], None);
        assert!(a.shards[2].as_ref().unwrap().ends_with("AbilityStrength"));
    }

    #[test]
    fn an_aura_found_at_the_exilus_index_is_put_back() {
        let text = body(
            r#"["", "", "", "", "", "", "", "",
                "/Lotus/Upgrades/Mods/Warframe/Exilus", "/Lotus/Upgrades/Mods/Aura/PlayerEnergyRegenAuraMod"]"#,
        );
        let builds = parse(text.as_bytes()).unwrap();
        let a = &builds.configs("/Lotus/Powersuits/Wisp/WispPrime")[0].build;
        assert!(a.aura.as_ref().unwrap().unique.contains("/Aura/"));
        assert_eq!(a.forma_exilus, Some(Polarity::Universal));
    }

    #[test]
    fn a_body_without_suits_has_none() {
        assert_eq!(parse(b"{}"), None);
        assert_eq!(parse(b"not json"), None);
    }
}
