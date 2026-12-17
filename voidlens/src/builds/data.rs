#![allow(dead_code)]

//! Downloads, caches and parses WFCD's `warframe-items` export into the build editor's types.
//!
//! The export is two large JSON files (`Warframes.json` and `Mods.json`); parsing them on every
//! start would delay the editor, so the extracted [`BuildData`] is cached as one file under
//! `catalog/build-data.json` and refreshed weekly. When the network is unavailable the stale
//! cache is still better than an empty editor, so it wins over the download error.

use std::{collections::HashSet, fs, path::Path, time::Duration};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{BuildData, Effect, FrameDef, ModDef, Polarity, Rank, Stat};

const FRAMES_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Warframes.json";
const MODS_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Mods.json";
const FILE: &str = "build-data-2.json";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Deserialize)]
#[serde(untagged)]
enum AuraField {
    One(String),
    Many(Vec<String>),
}

impl AuraField {
    fn polarity(&self) -> Option<Polarity> {
        match self {
            Self::One(name) => polarity(name),
            // Jade ships `["aura", "vazarin"]`: prefer the non-universal entry.
            Self::Many(names) => {
                let mapped: Vec<Polarity> = names.iter().filter_map(|n| polarity(n)).collect();
                mapped
                    .iter()
                    .copied()
                    .find(|p| *p != Polarity::Universal)
                    .or_else(|| mapped.first().copied())
            }
        }
    }
}

#[derive(Deserialize)]
struct AbilityJson {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct FrameJson {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(rename = "productCategory", default)]
    product_category: Option<String>,
    #[serde(default)]
    health: f32,
    #[serde(default)]
    shield: f32,
    #[serde(default)]
    armor: f32,
    #[serde(default)]
    power: f32,
    #[serde(rename = "sprintSpeed", default)]
    sprint_speed: f32,
    #[serde(default)]
    polarities: Vec<String>,
    #[serde(default)]
    aura: Option<AuraField>,
    #[serde(rename = "exilusPolarity", default)]
    exilus_polarity: Option<String>,
    #[serde(default)]
    abilities: Vec<AbilityJson>,
    #[serde(rename = "imageName", default)]
    image_name: Option<String>,
}

#[derive(Deserialize)]
struct LevelStatJson {
    #[serde(default)]
    stats: Vec<String>,
}

#[derive(Deserialize)]
struct ModJson {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(rename = "compatName", default)]
    compat_name: Option<String>,
    #[serde(default)]
    polarity: Option<String>,
    #[serde(rename = "baseDrain", default)]
    base_drain: i32,
    #[serde(rename = "fusionLimit", default)]
    fusion_limit: u8,
    #[serde(default)]
    rarity: Option<String>,
    #[serde(rename = "isUtility", default)]
    is_utility: Option<bool>,
    #[serde(rename = "modSet", default)]
    mod_set: Option<String>,
    #[serde(rename = "levelStats", default)]
    level_stats: Option<Vec<LevelStatJson>>,
    #[serde(rename = "imageName", default)]
    image_name: Option<String>,
}

fn polarity(name: &str) -> Option<Polarity> {
    Some(match name.to_ascii_lowercase().as_str() {
        "madurai" => Polarity::Madurai,
        "vazarin" => Polarity::Vazarin,
        "naramon" => Polarity::Naramon,
        "zenurik" => Polarity::Zenurik,
        "unairu" => Polarity::Unairu,
        "penjaga" => Polarity::Penjaga,
        "umbra" => Polarity::Umbra,
        "universal" | "aura" => Polarity::Universal,
        _ => return None,
    })
}

/// Strips the export's markup tags (such as `<DT_SENTIENT_COLOR>`) from a stat line.
fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Parses a plain `+30% Ability Strength` line; conditional or flat lines stay text only.
fn parse_effect(line: &str) -> Option<Effect> {
    let (number, rest) = line.split_once('%')?;
    if !number.starts_with(['+', '-']) || number.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    let value: f32 = number.parse().ok()?;
    let stat = match rest.strip_prefix(' ')? {
        "Ability Strength" => Stat::AbilityStrength,
        "Ability Duration" => Stat::AbilityDuration,
        "Ability Range" => Stat::AbilityRange,
        "Ability Efficiency" => Stat::AbilityEfficiency,
        "Health" => Stat::Health,
        "Shield Capacity" => Stat::Shield,
        "Armor" => Stat::Armor,
        "Energy Max" => Stat::Energy,
        "Sprint Speed" => Stat::SprintSpeed,
        "Casting Speed" => Stat::CastingSpeed,
        _ => return None,
    };
    Some(Effect {
        stat,
        value: value / 100.0,
    })
}

pub fn parse(warframes: &[u8], mods: &[u8]) -> Result<BuildData> {
    let frame_json: Vec<FrameJson> =
        serde_json::from_slice(warframes).context("parsing Warframes.json")?;
    let mod_json: Vec<ModJson> = serde_json::from_slice(mods).context("parsing Mods.json")?;

    let frames: Vec<FrameDef> = frame_json
        .into_iter()
        .filter(|frame| {
            frame.kind.as_deref() == Some("Warframe")
                && frame.category.as_deref() == Some("Warframes")
                && frame.product_category.as_deref() == Some("Suits")
        })
        .map(|frame| FrameDef {
            unique: frame.unique_name,
            name: frame.name,
            health: frame.health,
            shield: frame.shield,
            armor: frame.armor,
            energy: frame.power,
            sprint: frame.sprint_speed,
            polarities: frame
                .polarities
                .iter()
                .filter_map(|p| polarity(p))
                .collect(),
            aura: frame.aura.as_ref().and_then(AuraField::polarity),
            exilus: frame.exilus_polarity.as_deref().and_then(polarity),
            abilities: frame
                .abilities
                .into_iter()
                .filter(|ability| !ability.name.is_empty())
                .map(|ability| ability.name)
                .collect(),
            image: frame.image_name,
        })
        .collect();

    let frame_names: HashSet<&str> = frames.iter().map(|frame| frame.name.as_str()).collect();

    let mods: Vec<ModDef> = mod_json
        .into_iter()
        .filter_map(|module| {
            // Conclave-only cards and the odd mis-typed Parazon/Melee entries share the
            // Warframe Mod type but cannot go in a warframe's slots.
            if module.unique_name.contains("PvPMods")
                || module.unique_name.contains("PvPAugmentCard")
            {
                return None;
            }
            let compat = module.compat_name.as_deref().unwrap_or("");
            let aura = compat == "AURA";
            let only_for = match compat {
                "WARFRAME" | "AURA" => None,
                name if frame_names.contains(name) => Some(name.to_string()),
                _ => return None,
            };
            let max_rank = module.fusion_limit;
            let ranks = match module.level_stats {
                Some(levels) if !levels.is_empty() => levels
                    .into_iter()
                    .map(|level| {
                        let mut rank = Rank::default();
                        for raw in level.stats {
                            let text = strip_markup(&raw);
                            if let Some(effect) = parse_effect(&text) {
                                rank.effects.push(effect);
                            }
                            rank.text.push(text);
                        }
                        rank
                    })
                    .collect(),
                _ => vec![Rank::default(); max_rank as usize + 1],
            };
            Some(ModDef {
                unique: module.unique_name,
                name: module.name,
                polarity: module.polarity.as_deref().and_then(polarity),
                base_drain: module.base_drain,
                max_rank,
                rarity: module.rarity.unwrap_or_default(),
                aura,
                exilus: module.is_utility.unwrap_or(false),
                only_for,
                set: module.mod_set,
                ranks,
                image: module.image_name,
            })
        })
        .collect();

    Ok(BuildData { frames, mods })
}

/// Reads only the cached [`BuildData`]; no network.
pub fn load(dir: &Path) -> Option<BuildData> {
    let path = dir.join("catalog").join(FILE);
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// Returns the cached data when younger than a week, else downloads both exports and rewrites the
/// cache atomically. A failed download falls back to the stale cache when there is one.
pub fn refresh(dir: &Path) -> Result<BuildData> {
    let path = dir.join("catalog").join(FILE);
    let fresh = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && let Some(data) = load(dir) {
        return Ok(data);
    }
    match download() {
        Ok(data) => {
            if let Err(error) = write_cache(&path, &data) {
                log::warn!("could not write build data cache: {error}");
            }
            Ok(data)
        }
        Err(error) => load(dir).ok_or(error),
    }
}

fn download() -> Result<BuildData> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?;
    let get = |url: &str| -> Result<Vec<u8>> {
        let response = client.get(url).send()?.error_for_status()?;
        Ok(response.bytes()?.to_vec())
    };
    let warframes = get(FRAMES_URL).context("downloading Warframes.json")?;
    let mods = get(MODS_URL).context("downloading Mods.json")?;
    parse(&warframes, &mods)
}

fn write_cache(path: &Path, data: &BuildData) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(data)?)?;
    fs::rename(temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAMES: &str = r#"[
        {
            "uniqueName": "/Lotus/Powersuits/Volt/VoltPrime",
            "name": "Fixtur Prime",
            "type": "Warframe",
            "category": "Warframes",
            "productCategory": "Suits",
            "health": 300, "shield": 500, "armor": 100, "power": 200, "sprintSpeed": 1.0,
            "polarities": ["madurai", "vazarin", "aura"],
            "aura": "naramon",
            "exilusPolarity": "zenurik",
            "abilities": [{"name": "Shock"}, {"name": "Speed"}]
        },
        {
            "uniqueName": "/Lotus/Powersuits/Necra/Mech",
            "name": "Not A Frame",
            "type": "Necramech",
            "category": "Warframes",
            "productCategory": "MechSuits",
            "health": 100, "shield": 0, "armor": 0, "power": 0, "sprintSpeed": 1.0,
            "polarities": ["madurai"], "aura": null, "abilities": []
        }
    ]"#;

    const MODS: &str = r#"[
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod",
            "name": "Streamline",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "naramon",
            "baseDrain": 4, "fusionLimit": 5, "rarity": "Rare",
            "levelStats": [
                {"stats": ["+5% Ability Efficiency"]},
                {"stats": ["+10% Ability Efficiency"]},
                {"stats": ["+15% Ability Efficiency"]},
                {"stats": ["+20% Ability Efficiency"]},
                {"stats": ["+25% Ability Efficiency"]},
                {"stats": ["+30% Ability Efficiency"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/AvatarAbilityDurationAndRangeMod",
            "name": "Narrow Minded",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "vazarin",
            "baseDrain": 6, "fusionLimit": 10, "rarity": "Rare",
            "levelStats": [
                {"stats": ["+9% Ability Duration", "-6% Ability Range"]},
                {"stats": ["+18% Ability Duration", "-12% Ability Range"]},
                {"stats": ["+27% Ability Duration", "-18% Ability Range"]},
                {"stats": ["+36% Ability Duration", "-24% Ability Range"]},
                {"stats": ["+45% Ability Duration", "-30% Ability Range"]},
                {"stats": ["+54% Ability Duration", "-36% Ability Range"]},
                {"stats": ["+63% Ability Duration", "-42% Ability Range"]},
                {"stats": ["+72% Ability Duration", "-48% Ability Range"]},
                {"stats": ["+81% Ability Duration", "-54% Ability Range"]},
                {"stats": ["+90% Ability Duration", "-60% Ability Range"]},
                {"stats": ["+99% Ability Duration", "-66% Ability Range"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Aura/AntiInfestedAura",
            "name": "Fixture Aura",
            "type": "Warframe Mod",
            "compatName": "AURA",
            "polarity": "naramon",
            "baseDrain": -4, "fusionLimit": 0, "rarity": "Uncommon",
            "levelStats": [{"stats": ["+15% Toxin Resistance"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/AvatarKnockdownRecoveryMod",
            "name": "Handspring",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "naramon",
            "baseDrain": 6, "fusionLimit": 0, "isUtility": true, "rarity": "Rare",
            "levelStats": [{"stats": ["+160% Faster Knockdown Recovery"]}]
        },
        {
            "uniqueName": "/Lotus/Powersuits/Volt/SpeedAugmentCard",
            "name": "Fixture Augment",
            "type": "Warframe Mod",
            "compatName": "Fixtur Prime",
            "polarity": "vazarin",
            "baseDrain": 6, "fusionLimit": 0, "rarity": "Rare",
            "levelStats": [{"stats": ["Hold to cast: grants 20% Ability Strength"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Sets/Umbra/UmbraVitalityMod",
            "name": "Fixture Vitality",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "umbra",
            "baseDrain": 6, "fusionLimit": 1, "rarity": "Legendary",
            "modSet": "/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod",
            "levelStats": [
                {"stats": ["+9% Health", "+1% <DT_SENTIENT_COLOR>Tau Resistance"]},
                {"stats": ["+100% Health", "+11% <DT_SENTIENT_COLOR>Tau Resistance", "On Low Health:\\n+30% Ability Strength"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/PvPMods/Warframe/MoreBulletJumpLessHealthMod",
            "name": "PvP Fixture",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "naramon",
            "baseDrain": 0, "fusionLimit": 0, "rarity": "Rare",
            "levelStats": [{"stats": ["+10% Sprint Speed"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod",
            "name": "Umbrasetmod",
            "type": "Mod Set Mod",
            "compatName": null,
            "levelStats": []
        }
    ]"#;

    #[::core::prelude::v1::test]
    fn fixture_parses_frames_and_mods() {
        let data = parse(FRAMES.as_bytes(), MODS.as_bytes()).unwrap();

        assert_eq!(data.frames.len(), 1);
        let frame = data.frame("/Lotus/Powersuits/Volt/VoltPrime").unwrap();
        assert_eq!(frame.name, "Fixtur Prime");
        assert_eq!(frame.health, 300.0);
        assert_eq!(frame.shield, 500.0);
        assert_eq!(frame.armor, 100.0);
        assert_eq!(frame.energy, 200.0);
        assert_eq!(frame.sprint, 1.0);
        assert_eq!(
            frame.polarities,
            vec![Polarity::Madurai, Polarity::Vazarin, Polarity::Universal]
        );
        assert_eq!(frame.aura, Some(Polarity::Naramon));
        assert_eq!(frame.exilus, Some(Polarity::Zenurik));
        assert_eq!(frame.abilities, vec!["Shock", "Speed"]);
        assert!(data.frame("/Lotus/Powersuits/Necra/Mech").is_none());

        assert_eq!(data.mods.len(), 6);
        assert!(
            data.module("/Lotus/Upgrades/Mods/PvPMods/Warframe/MoreBulletJumpLessHealthMod")
                .is_none()
        );
        assert!(
            data.module("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod")
                .is_none()
        );

        let streamline = data
            .module("/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod")
            .unwrap();
        assert_eq!(streamline.polarity, Some(Polarity::Naramon));
        assert_eq!(streamline.base_drain, 4);
        assert_eq!(streamline.max_rank, 5);
        assert_eq!(streamline.ranks.len(), 6);
        assert_eq!(
            streamline.ranks[5].effects,
            vec![Effect {
                stat: Stat::AbilityEfficiency,
                value: 0.30
            }]
        );

        let narrow = data
            .module("/Lotus/Upgrades/Mods/Warframe/AvatarAbilityDurationAndRangeMod")
            .unwrap();
        assert_eq!(narrow.max_rank, 10);
        assert_eq!(
            narrow.ranks[10].effects,
            vec![
                Effect {
                    stat: Stat::AbilityDuration,
                    value: 0.99
                },
                Effect {
                    stat: Stat::AbilityRange,
                    value: -0.66
                },
            ]
        );

        let aura = data
            .module("/Lotus/Upgrades/Mods/Aura/AntiInfestedAura")
            .unwrap();
        assert!(aura.aura);
        assert_eq!(aura.base_drain, -4);
        assert_eq!(aura.ranks[0].effects, vec![]);

        let exilus = data
            .module("/Lotus/Upgrades/Mods/Warframe/AvatarKnockdownRecoveryMod")
            .unwrap();
        assert!(exilus.exilus);
        assert!(!exilus.aura);
        assert_eq!(exilus.only_for, None);

        let augment = data
            .module("/Lotus/Powersuits/Volt/SpeedAugmentCard")
            .unwrap();
        assert_eq!(augment.only_for.as_deref(), Some("Fixtur Prime"));
        assert_eq!(augment.ranks[0].effects, vec![]);

        let vitality = data
            .module("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraVitalityMod")
            .unwrap();
        assert_eq!(
            vitality.set.as_deref(),
            Some("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod")
        );
        assert_eq!(vitality.ranks[0].text[1], "+1% Tau Resistance");
        assert_eq!(
            vitality.ranks[0].effects,
            vec![Effect {
                stat: Stat::Health,
                value: 0.09
            }]
        );
        assert_eq!(
            vitality.ranks[1].effects,
            vec![Effect {
                stat: Stat::Health,
                value: 1.0
            }]
        );
        assert_eq!(
            vitality.ranks[1].text[2],
            "On Low Health:\\n+30% Ability Strength"
        );
        // The conditional line stays text: only the unconditional Health line becomes an effect.
        assert_eq!(vitality.ranks[1].effects.len(), 1);
    }

    #[::core::prelude::v1::test]
    fn missing_level_stats_gives_one_empty_rank_per_rank() {
        let mods = r#"[{
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/Fixture",
            "name": "Fixture",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "aura",
            "baseDrain": 0, "fusionLimit": 2, "rarity": "Common"
        }]"#;
        let data = parse(FRAMES.as_bytes(), mods.as_bytes()).unwrap();
        let module = data
            .module("/Lotus/Upgrades/Mods/Warframe/Fixture")
            .unwrap();
        assert_eq!(module.polarity, Some(Polarity::Universal));
        assert_eq!(module.ranks.len(), 3);
        assert!(
            module
                .ranks
                .iter()
                .all(|rank| rank.text.is_empty() && rank.effects.is_empty())
        );
    }

    #[::core::prelude::v1::test]
    #[ignore]
    fn parses_real_wfcd_export() {
        let dir = Path::new(
            "/tmp/claude-1000/-home-nxssie-Projects-oss-voidlens/8094e821-ff7d-46fb-8b81-7dd6071ef9b8/scratchpad/wfcd",
        );
        if !dir.exists() {
            return;
        }
        let warframes = fs::read(dir.join("Warframes.json")).unwrap();
        let mods = fs::read(dir.join("Mods.json")).unwrap();
        let data = parse(&warframes, &mods).unwrap();
        println!("frames: {} mods: {}", data.frames.len(), data.mods.len());
        assert!(data.frames.len() > 50);
        assert!(data.mods.len() > 300);

        let wisp = data.frames.iter().find(|f| f.name == "Wisp Prime").unwrap();
        assert_eq!(wisp.polarities.len(), 3);
        assert_eq!(wisp.aura, Some(Polarity::Naramon));

        let intensify = data.mods.iter().find(|m| m.name == "Intensify").unwrap();
        let max = &intensify.ranks[intensify.max_rank as usize];
        assert!(
            max.effects
                .iter()
                .any(|e| e.stat == Stat::AbilityStrength && (e.value - 0.30).abs() < 1e-4)
        );

        let continuity = data
            .mods
            .iter()
            .find(|m| m.name == "Primed Continuity")
            .unwrap();
        let max = &continuity.ranks[continuity.max_rank as usize];
        assert!(
            max.effects
                .iter()
                .any(|e| e.stat == Stat::AbilityDuration && (e.value - 0.55).abs() < 1e-4)
        );

        let umbral = data
            .mods
            .iter()
            .find(|m| m.name == "Umbral Vitality")
            .unwrap();
        let max = &umbral.ranks[umbral.max_rank as usize];
        assert!(max.effects.iter().any(|e| e.stat == Stat::Health));
    }
}
