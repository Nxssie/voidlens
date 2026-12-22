//! The warframe and weapon builds already in the game, read from the inventory a Full sync
//! downloads: each item's mod configurations (A, B, C...) with their ranks, its forma and its
//! reactor or catalyst, as editor [`Build`]s. Read only, from the same download as everything
//! else: nothing here asks the game or DE's servers for more, and nothing is ever written back.
//!
//! A config's `Upgrades` holds one entry per slot: `""` when empty, a 24-hex id of a row in the
//! inventory's own `Upgrades` (a ranked copy, its rank in `UpgradeFingerprint.lvl`), or a mod's
//! path (an unranked copy). Indices 0..8 are the general slots everywhere; the special slots after
//! them follow the item's category, from community parsers rather than DE:
//!
//! * warframe (`Suits`): 8 aura, 9 exilus, arcanes after the mods (10 and 11 by community
//!   tooling);
//! * primary and secondary (`LongGuns`, `Pistols`): 8 exilus, 9 arcane;
//! * melee (`Melee`): 8 stance, 9 exilus, 10 arcane.
//!
//! These weapon indices were checked against a live save by the wfm-dashboard player-build audit
//! (2026-09-29) and match SpaceNinjaServer's equipment config types; they are assumed, not
//! documented by DE. The item's `Polarity` uses the same indices for the slots a forma changed.
//! Arcanes are told apart by their `/CosmeticEnhancers/` path wherever they sit, so an unexpected
//! index never puts one in a mod slot. The warframe aura and exilus places also come from
//! community tooling, so a config whose 8 and 9 read the other way round (an aura at 9) is put
//! right by the mod's own kind.
//!
//! `Features` bit 0 doubles capacity for both kinds of item: an Orokin Reactor on a warframe, an
//! Orokin Catalyst on a weapon (`eEquipmentFeatures.DOUBLE_CAPACITY` in SpaceNinjaServer).

use super::{Build, Category, Polarity, Slotted};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, path::Path};

const FILE: &str = "game-builds.json";
/// Highest slot index read from an `Upgrades` or `Polarity` array (9).
const SLOT_COUNT: usize = 10;
const AURA: usize = 8;
const EXILUS: usize = 9;
/// A melee weapon's stance, and a primary or secondary weapon's exilus.
const STANCE: usize = 8;
const WEAPON_EXILUS: usize = 8;
/// Arcanes sit after the mod slots: 10 and 11 on a warframe, 10 on a melee, 9 on a gun.
const ARCANE: usize = 10;
const SECOND_ARCANE: usize = 11;
const GUN_ARCANE: usize = 9;
/// `Features` bit for an installed Orokin Reactor (warframe) or Catalyst (weapon).
const DOUBLE_CAPACITY: u64 = 1;

/// One config of one warframe or weapon as the game holds it.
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
    /// Configs by the item's `unique` (warframe or weapon), configs without a single mod left
    /// out. The key is the item path, so warframes and weapons share the map; the name is kept
    /// from when it held warframes only, and old files load as they are.
    #[serde(default)]
    pub frames: HashMap<String, Vec<GameConfig>>,
}

impl GameBuilds {
    pub fn configs(&self, item: &str) -> &[GameConfig] {
        self.frames.get(item).map_or(&[], Vec::as_slice)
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

/// The editor arcane slot an arcane at this `Upgrades` index belongs to, when that index is known
/// for the category.
fn arcane_slot(category: Category, index: usize) -> Option<usize> {
    match category {
        Category::Warframe => match index {
            ARCANE => Some(0),
            SECOND_ARCANE => Some(1),
            _ => None,
        },
        Category::Primary | Category::Secondary => (index == GUN_ARCANE).then_some(0),
        Category::Melee => (index == ARCANE).then_some(0),
    }
}

/// The configs of one inventory item, in config order. `unique` is its `ItemType`.
fn item_configs(
    unique: &str,
    item: &Value,
    category: Category,
    ranked: &HashMap<&str, (&str, u8)>,
) -> Vec<GameConfig> {
    let doubled = item
        .get("Features")
        .and_then(Value::as_u64)
        .is_some_and(|features| features & DOUBLE_CAPACITY != 0);
    let mut forma: [Option<Polarity>; SLOT_COUNT] = [None; SLOT_COUNT];
    for slot in item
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
    if category == Category::Warframe {
        for (place, upgrade) in shards.iter_mut().zip(
            item.get("ArchonCrystalUpgrades")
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
    }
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
    let mut configs = Vec::new();
    for (index, config) in item
        .get("Configs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut slots: [Option<Slotted>; SLOT_COUNT] = Default::default();
        let mut arcanes: [Option<Slotted>; 2] = Default::default();
        // A primary or secondary has no tenth mod slot: index 9 is its arcane, read below by
        // path, and any other entry there is not a slot of this item.
        let slot_limit = match category {
            Category::Primary | Category::Secondary => WEAPON_EXILUS + 1,
            _ => SLOT_COUNT,
        };
        for (slot_index, entry) in config
            .get("Upgrades")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(slotted) = resolve(entry) else {
                continue;
            };
            // Arcanes sit after the mods; known by their path wherever they are, so a different
            // index never puts one in a mod slot. Their usual index is kept, so an arcane only in
            // the second warframe slot stays there; an unfamiliar index takes the first free one.
            if is_arcane(&slotted.unique) {
                let limit = category.arcane_slots();
                let place = arcane_slot(category, slot_index)
                    .filter(|place| *place < limit)
                    .or_else(|| arcanes[..limit].iter().position(Option::is_none));
                if let Some(place) = place {
                    arcanes[place] = Some(slotted);
                }
            } else if slot_index < slot_limit
                && let Some(place) = slots.get_mut(slot_index)
            {
                *place = Some(slotted);
            }
        }
        if slots.iter().chain(arcanes.iter()).all(Option::is_none) {
            continue;
        }
        let mut forma = forma;
        let (aura, exilus, stance) = match category {
            Category::Warframe => {
                let aura_at_exilus = slots[EXILUS].as_ref().is_some_and(|m| is_aura(&m.unique))
                    && !slots[AURA].as_ref().is_some_and(|m| is_aura(&m.unique));
                if aura_at_exilus {
                    log::debug!("game builds: {unique} config {index} holds its aura at index 9");
                    slots.swap(AURA, EXILUS);
                    forma.swap(AURA, EXILUS);
                }
                (slots[AURA].take(), slots[EXILUS].take(), None)
            }
            Category::Primary | Category::Secondary => (None, slots[WEAPON_EXILUS].take(), None),
            Category::Melee => (None, slots[EXILUS].take(), slots[STANCE].take()),
        };
        let [g0, g1, g2, g3, g4, g5, g6, g7, _, _] = slots;
        configs.push(GameConfig {
            index,
            build: Build {
                name: config
                    .get("Name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                category,
                item: unique.to_owned(),
                reactor: doubled,
                aura,
                exilus,
                general: [g0, g1, g2, g3, g4, g5, g6, g7],
                forma_aura: (category == Category::Warframe)
                    .then_some(forma[AURA])
                    .flatten(),
                forma_exilus: forma[match category {
                    Category::Primary | Category::Secondary => WEAPON_EXILUS,
                    _ => EXILUS,
                }],
                forma_general: [
                    forma[0], forma[1], forma[2], forma[3], forma[4], forma[5], forma[6], forma[7],
                ],
                arcanes,
                shards: shards.clone(),
                stance,
                forma_stance: (category == Category::Melee)
                    .then_some(forma[STANCE])
                    .flatten(),
            },
        });
    }
    configs
}

/// Every warframe's and weapon's configs in an inventory body. None when the body has none of
/// the `Suits`, `LongGuns`, `Pistols` or `Melee` arrays at all.
pub fn parse(body: &[u8]) -> Option<GameBuilds> {
    let inventory: Value = serde_json::from_slice(body).ok()?;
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
    let mut builds = GameBuilds::default();
    let mut found = false;
    for (key, category) in [
        ("Suits", Category::Warframe),
        ("LongGuns", Category::Primary),
        ("Pistols", Category::Secondary),
        ("Melee", Category::Melee),
    ] {
        let Some(items) = inventory.get(key).and_then(Value::as_array) else {
            continue;
        };
        found = true;
        for item in items {
            let Some(unique) = item.get("ItemType").and_then(Value::as_str) else {
                continue;
            };
            let configs = item_configs(unique, item, category, &ranked);
            if configs.is_empty() {
                continue;
            }
            // An item owned twice keeps the copy with more configs filled in.
            let kept = builds.frames.entry(unique.to_owned()).or_default();
            if configs.len() > kept.len() {
                *kept = configs;
            }
        }
    }
    found.then_some(builds)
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

    const RIFLE_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbb";
    const MELEE_ID: &str = "dddddddddddddddddddddddd";
    const RIFLE: &str = "/Lotus/Weapons/Tenno/Rifle/PrimeBraton";
    const PISTOL: &str = "/Lotus/Weapons/Tenno/Pistol/PrimeLato";
    const MELEE: &str = "/Lotus/Weapons/Tenno/Melee/PrimeNikana/PrimeNikana";

    fn weapons_body() -> String {
        format!(
            r#"{{
            "LongGuns": [{{
                "ItemType": "{RIFLE}",
                "ItemId": {{"$oid": "g1"}},
                "Features": 3,
                "Polarity": [{{"Slot": 2, "Value": "AP_TACTIC"}}, {{"Slot": 8, "Value": "AP_DEFENSE"}}],
                "Configs": [
                    {{"Name": " Perforante ", "Upgrades": [
                        "{RIFLE_ID}", "", "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod",
                        "", "", "", "", "",
                        "/Lotus/Upgrades/Mods/Rifle/WeaponExilusMod",
                        "/Lotus/Upgrades/CosmeticEnhancers/Offensive/PrimaryMerciless"
                    ]}},
                    {{"Upgrades": ["", ""]}}
                ]
            }}],
            "Pistols": [{{
                "ItemType": "{PISTOL}",
                "ItemId": {{"$oid": "g2"}},
                "Features": 0,
                "Polarity": [{{"Slot": 8, "Value": "AP_ANY"}}],
                "Configs": [{{
                    "Upgrades": [
                        "", "/Lotus/Upgrades/Mods/Pistol/WeaponPistolDamageMod", "", "", "", "", "", "",
                        "/Lotus/Upgrades/Mods/Pistol/WeaponPistolExilusMod",
                        "/Lotus/Upgrades/CosmeticEnhancers/Offensive/SecondaryMerciless"
                    ]
                }}]
            }}],
            "Melee": [{{
                "ItemType": "{MELEE}",
                "ItemId": {{"$oid": "g3"}},
                "Features": 1,
                "Polarity": [{{"Slot": 8, "Value": "AP_ATTACK"}}, {{"Slot": 9, "Value": "AP_TACTIC"}}],
                "Configs": [{{
                    "Upgrades": [
                        "{MELEE_ID}", "", "", "", "", "", "", "",
                        "/Lotus/Upgrades/Mods/Melee/WeaponMeleeStanceMod",
                        "/Lotus/Upgrades/Mods/Melee/WeaponMeleeExilusMod",
                        "/Lotus/Upgrades/CosmeticEnhancers/Melee/MeleeInfluence"
                    ]
                }}]
            }}],
            "Upgrades": [
                {{"ItemId": {{"$oid": "{RIFLE_ID}"}},
                  "ItemType": "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod",
                  "UpgradeFingerprint": "{{\"lvl\":8}}"}},
                {{"ItemId": {{"$oid": "{MELEE_ID}"}},
                  "ItemType": "/Lotus/Upgrades/Mods/Melee/WeaponMeleeDamageMod",
                  "UpgradeFingerprint": "{{\"lvl\":5}}"}}
            ]
        }}"#
        )
    }

    #[test]
    fn weapons_read_their_own_special_slots_and_arcanes() {
        let builds = parse(weapons_body().as_bytes()).unwrap();

        let rifle = &builds.configs(RIFLE)[0].build;
        assert_eq!(rifle.category, Category::Primary);
        assert_eq!(rifle.item, RIFLE);
        assert_eq!(rifle.name, "Perforante");
        assert!(rifle.reactor);
        assert!(rifle.aura.is_none() && rifle.stance.is_none());
        assert_eq!(rifle.general[0].as_ref().unwrap().rank, 8);
        assert_eq!(
            rifle.general[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod"
        );
        assert_eq!(
            rifle.exilus.as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Rifle/WeaponExilusMod"
        );
        assert_eq!(rifle.forma_general[2], Some(Polarity::Naramon));
        assert_eq!(rifle.forma_exilus, Some(Polarity::Vazarin));
        assert_eq!(rifle.forma_aura, None);
        assert_eq!(rifle.forma_stance, None);
        assert_eq!(
            rifle.arcanes[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/CosmeticEnhancers/Offensive/PrimaryMerciless"
        );
        assert_eq!(rifle.arcanes[1], None);
        assert!(rifle.shards.iter().all(Option::is_none));

        let pistol = &builds.configs(PISTOL)[0].build;
        assert_eq!(pistol.category, Category::Secondary);
        assert_eq!(pistol.item, PISTOL);
        assert!(!pistol.reactor);
        assert_eq!(
            pistol.general[1].as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Pistol/WeaponPistolDamageMod"
        );
        assert_eq!(
            pistol.exilus.as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Pistol/WeaponPistolExilusMod"
        );
        assert_eq!(pistol.forma_exilus, Some(Polarity::Universal));
        assert_eq!(pistol.forma_stance, None);
        assert_eq!(
            pistol.arcanes[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/CosmeticEnhancers/Offensive/SecondaryMerciless"
        );
        assert_eq!(pistol.arcanes[1], None);

        let melee = &builds.configs(MELEE)[0].build;
        assert_eq!(melee.category, Category::Melee);
        assert_eq!(melee.item, MELEE);
        assert!(melee.reactor);
        assert_eq!(
            melee.general[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Melee/WeaponMeleeDamageMod"
        );
        assert_eq!(
            melee.stance.as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Melee/WeaponMeleeStanceMod"
        );
        assert_eq!(
            melee.exilus.as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Melee/WeaponMeleeExilusMod"
        );
        assert_eq!(melee.forma_stance, Some(Polarity::Madurai));
        assert_eq!(melee.forma_exilus, Some(Polarity::Naramon));
        assert_eq!(melee.forma_aura, None);
        assert_eq!(
            melee.arcanes[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/CosmeticEnhancers/Melee/MeleeInfluence"
        );
        assert_eq!(melee.arcanes[1], None);
    }

    fn slots(entries: &[(usize, &str)]) -> String {
        let highest = entries.iter().map(|(index, _)| *index).max().unwrap_or(0);
        let mut slots = vec![String::new(); highest + 1];
        for (index, value) in entries {
            slots[*index] = (*value).to_owned();
        }
        serde_json::to_string(&slots).unwrap()
    }

    #[test]
    fn short_configs_are_kept_and_stray_slots_do_not_make_empty_builds() {
        let body = format!(
            r#"{{
            "LongGuns": [
                {{
                    "ItemType": "/Lotus/Weapons/Tenno/Rifle/ShortRifle",
                    "Configs": [
                        {{"Upgrades": {short}}},
                        {{"Upgrades": {stray}}}
                    ]
                }},
                {{
                    "ItemType": "/Lotus/Weapons/Tenno/Rifle/StrayOnly",
                    "Configs": [{{"Upgrades": {stray}}}]
                }}
            ]
        }}"#,
            short = slots(&[(0, "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod")]),
            // A non-arcane at index 9 of a primary is neither a mod slot nor an arcane.
            stray = slots(&[(9, "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod")]),
        );
        let builds = parse(body.as_bytes()).unwrap();
        let short = builds.configs("/Lotus/Weapons/Tenno/Rifle/ShortRifle");
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].index, 0);
        assert_eq!(
            short[0].build.general[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod"
        );
        assert!(short[0].build.exilus.is_none());
        assert!(short[0].build.arcanes.iter().all(Option::is_none));
        assert!(
            builds
                .configs("/Lotus/Weapons/Tenno/Rifle/StrayOnly")
                .is_empty()
        );
    }

    #[test]
    fn arcanes_keep_their_slot_and_resolve_ranked_copies() {
        const FIRST_ID: &str = "eeeeeeeeeeeeeeeeeeeeeeee";
        const SECOND_ID: &str = "ffffffffffffffffffffffff";
        let body = format!(
            r#"{{
            "Suits": [{{
                "ItemType": "/Lotus/Powersuits/Wisp/WispPrime",
                "Configs": [
                    {{"Upgrades": {only_second}}},
                    {{"Upgrades": {both}}}
                ]
            }}],
            "Melee": [{{
                "ItemType": "{MELEE}",
                "Configs": [{{"Upgrades": {melee_arcane}}}]
            }}],
            "Upgrades": [
                {{"ItemId": {{"$oid": "{FIRST_ID}"}},
                  "ItemType": "/Lotus/Upgrades/CosmeticEnhancers/Utility/ArcaneEnergize",
                  "UpgradeFingerprint": "{{\"lvl\":3}}"}},
                {{"ItemId": {{"$oid": "{SECOND_ID}"}},
                  "ItemType": "/Lotus/Upgrades/CosmeticEnhancers/Utility/ArcaneGuardian",
                  "UpgradeFingerprint": "{{\"lvl\":2}}"}}
            ]
        }}"#,
            only_second = slots(&[(11, SECOND_ID)]),
            both = slots(&[(10, FIRST_ID), (11, SECOND_ID)]),
            melee_arcane = slots(&[(10, FIRST_ID)]),
        );
        let builds = parse(body.as_bytes()).unwrap();
        let frame = builds.configs("/Lotus/Powersuits/Wisp/WispPrime");
        assert_eq!(frame.len(), 2);
        assert!(frame[0].build.arcanes[0].is_none());
        let second = frame[0].build.arcanes[1].as_ref().unwrap();
        assert_eq!(
            second.unique,
            "/Lotus/Upgrades/CosmeticEnhancers/Utility/ArcaneGuardian"
        );
        assert_eq!(second.rank, 2);
        let first = frame[1].build.arcanes[0].as_ref().unwrap();
        assert_eq!(
            first.unique,
            "/Lotus/Upgrades/CosmeticEnhancers/Utility/ArcaneEnergize"
        );
        assert_eq!(first.rank, 3);
        assert_eq!(frame[1].build.arcanes[1].as_ref().unwrap().rank, 2);

        let melee = &builds.configs(MELEE)[0].build;
        assert_eq!(melee.category, Category::Melee);
        let arcane = melee.arcanes[0].as_ref().unwrap();
        assert_eq!(
            arcane.unique,
            "/Lotus/Upgrades/CosmeticEnhancers/Utility/ArcaneEnergize"
        );
        assert_eq!(arcane.rank, 3);
        assert!(melee.arcanes[1].is_none());
    }

    #[test]
    fn a_mixed_inventory_puts_each_item_under_its_own_key() {
        const FRAME: &str = "/Lotus/Powersuits/Wisp/WispPrime";
        let body = format!(
            r#"{{
            "Suits": [{{"ItemType": "{FRAME}", "Configs": [{{"Upgrades": {frame}}}]}}],
            "LongGuns": [{{"ItemType": "{RIFLE}", "Configs": [{{"Upgrades": {rifle}}}]}}],
            "Melee": [{{"ItemType": "{MELEE}", "Configs": [{{"Upgrades": {melee}}}]}}]
        }}"#,
            frame = slots(&[(0, "/Lotus/Upgrades/Mods/Warframe/AvatarHealthMaxMod")]),
            rifle = slots(&[(0, "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod")]),
            melee = slots(&[(8, "/Lotus/Upgrades/Mods/Melee/WeaponMeleeStanceMod")]),
        );
        let builds = parse(body.as_bytes()).unwrap();
        assert_eq!(builds.frames.len(), 3);

        let frame = &builds.configs(FRAME)[0].build;
        assert_eq!(frame.category, Category::Warframe);
        assert_eq!(frame.item, FRAME);
        assert_eq!(
            frame.general[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Warframe/AvatarHealthMaxMod"
        );

        let rifle = &builds.configs(RIFLE)[0].build;
        assert_eq!(rifle.category, Category::Primary);
        assert_eq!(rifle.item, RIFLE);
        assert_eq!(
            rifle.general[0].as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod"
        );

        // Nine entries: general 0..=7 and the stance at 8, with no exilus slot present.
        let melee = &builds.configs(MELEE)[0].build;
        assert_eq!(melee.category, Category::Melee);
        assert_eq!(melee.item, MELEE);
        assert_eq!(
            melee.stance.as_ref().unwrap().unique,
            "/Lotus/Upgrades/Mods/Melee/WeaponMeleeStanceMod"
        );
        assert!(melee.exilus.is_none());
        assert!(melee.general.iter().all(Option::is_none));
    }

    #[test]
    fn old_game_builds_json_still_loads() {
        let saved = r#"{"frames":{"/Lotus/Powersuits/Wisp/WispPrime":[
            {"index":0,"build":{
                "name":"","frame":"/Lotus/Powersuits/Wisp/WispPrime","reactor":true,
                "aura":null,"exilus":null,
                "general":[null,null,null,null,null,null,null,null],
                "forma_aura":null,"forma_exilus":null,
                "forma_general":[null,null,null,null,null,null,null,null]
            }}
        ]}}"#;
        let builds: GameBuilds = serde_json::from_str(saved).unwrap();
        let configs = builds.configs("/Lotus/Powersuits/Wisp/WispPrime");
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].build.category, Category::Warframe);
        assert_eq!(configs[0].build.item, "/Lotus/Powersuits/Wisp/WispPrime");
        let again = serde_json::to_string(&builds).unwrap();
        assert!(again.contains(r#""frames""#));
        assert_eq!(serde_json::from_str::<GameBuilds>(&again).unwrap(), builds);
    }
}
