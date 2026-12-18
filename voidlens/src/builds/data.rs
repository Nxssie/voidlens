#![allow(dead_code)]

//! Downloads, caches and parses WFCD's `warframe-items` export into the build editor's types.
//!
//! The export is three large JSON files (`Warframes.json`, `Mods.json` and `Arcanes.json`);
//! parsing them on every start would delay the editor, so the extracted [`BuildData`] is cached
//! as one file under `catalog/build-data.json` and refreshed weekly. When the network is
//! unavailable the stale cache is still better than an empty editor, so it wins over the
//! download error.

use std::{collections::HashSet, fs, path::Path, time::Duration};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{
    ArcaneBonus, ArcaneDef, ArcaneRank, BuildData, Effect, FrameDef, ModDef, Polarity, Rank, Stat,
};

const FRAMES_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Warframes.json";
const MODS_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Mods.json";
const ARCANES_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Arcanes.json";
const FILE: &str = "build-data-3.json";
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

#[derive(Deserialize)]
struct ArcaneJson {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    rarity: Option<String>,
    #[serde(rename = "levelStats", default)]
    level_stats: Vec<LevelStatJson>,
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

/// Splits one arcane stat string on the export's literal `\n`, strips markup and drops the
/// revive line repeated on max-rank cards.
fn arcane_lines(raw: &str) -> Vec<String> {
    raw.split("\\n")
        .map(strip_markup)
        .filter(|line| !line.is_empty() && line != "+1 Arcane Revive")
        .collect()
}

/// Reads a leading (possibly decimal or comma-grouped) number and returns it with the rest.
fn take_number(text: &str) -> Option<(f32, &str)> {
    let text = text.trim_start();
    let end = text
        .bytes()
        .position(|b| !(b.is_ascii_digit() || b == b'.' || b == b','))
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    let value: f32 = text[..end].replace(',', "").parse().ok()?;
    Some((value, &text[end..]))
}

/// Reads the signed number directly before a `%` sign.
fn number_before_percent(line: &str, percent: usize) -> Option<f32> {
    let bytes = line.as_bytes();
    let mut start = percent;
    while start > 0
        && (bytes[start - 1].is_ascii_digit()
            || bytes[start - 1] == b'.'
            || bytes[start - 1] == b',')
    {
        start -= 1;
    }
    if start == percent {
        return None;
    }
    if start > 0 && (bytes[start - 1] == b'+' || bytes[start - 1] == b'-') {
        start -= 1;
    }
    line[start..percent].replace(',', "").parse().ok()
}

/// The leading clause of an arcane whose text starts with a conditional word.
///
/// `While invisible, gain ...` -> `While invisible`; `On Kill:\n...` -> `On Kill`.
fn arcane_condition(lines: &[String]) -> Option<String> {
    const PREFIXES: [&str; 5] = ["While", "On", "When", "After", "Upon"];
    let first = lines.first()?.as_str();
    let conditional = PREFIXES.iter().any(|prefix| {
        first.strip_prefix(prefix).is_some_and(|rest| {
            rest.is_empty() || !rest.chars().next().is_some_and(char::is_alphanumeric)
        })
    });
    if !conditional {
        return None;
    }
    let mut end = first.len();
    for (index, ch) in first.char_indices() {
        if ch == ':' {
            end = index;
            break;
        }
        if ch == ','
            && !(index > 0
                && first.as_bytes()[index - 1].is_ascii_digit()
                && first
                    .as_bytes()
                    .get(index + 1)
                    .is_some_and(u8::is_ascii_digit))
        {
            end = index;
            break;
        }
    }
    let clause = first[..end].trim();
    (!clause.is_empty()).then(|| clause.to_string())
}

/// Stack count in `Stacks up to 250x`, `stacking up to 4x`, etc.; defaults to one stack.
fn stack_factor(line: &str) -> f32 {
    const PATTERNS: [&str; 3] = ["stacks up to ", "stacking up to ", "stack up to "];
    let lower = line.to_ascii_lowercase();
    for pattern in PATTERNS {
        let Some(position) = lower.find(pattern) else {
            continue;
        };
        let rest = lower[position + pattern.len()..].trim_start();
        let end = rest
            .bytes()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(rest.len());
        if end > 0
            && let Ok(value) = rest[..end].parse::<f32>()
            && value >= 1.0
        {
            return value;
        }
    }
    1.0
}

/// An ability stat named right after a percentage, e.g. `Ability Strength`.
fn ability_stat(text: &str) -> Option<(Stat, &str)> {
    const NAMES: [(&str, Stat); 6] = [
        ("Ability Strength", Stat::AbilityStrength),
        ("Ability Duration", Stat::AbilityDuration),
        ("Ability Range", Stat::AbilityRange),
        ("Ability Efficiency", Stat::AbilityEfficiency),
        ("Ability Casting Speed", Stat::CastingSpeed),
        ("Casting Speed", Stat::CastingSpeed),
    ];
    for (name, stat) in NAMES {
        if let Some(after) = text.strip_prefix(name)
            && !after
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            return Some((stat, after));
        }
    }
    None
}

/// A flat survivability stat named right after a `+N`, e.g. `Armor` in `+900 Armor`.
fn flat_stat(text: &str) -> Option<Stat> {
    let text = text.trim_start();
    let text = text
        .strip_prefix("Max ")
        .or_else(|| text.strip_prefix("Maximum "))
        .unwrap_or(text);
    const NAMES: [(&str, Stat); 5] = [
        ("Armor", Stat::Armor),
        ("Shield", Stat::Shield),
        ("Shields", Stat::Shield),
        ("Health", Stat::Health),
        ("Energy", Stat::Energy),
    ];
    for (name, stat) in NAMES {
        let Some(after) = text.strip_prefix(name) else {
            continue;
        };
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            continue;
        }
        if stat == Stat::Health && after.trim_start().to_ascii_lowercase().starts_with("regen") {
            continue;
        }
        return Some(stat);
    }
    None
}

/// Parses `Gain 6% Ability Strength for every 250 Max Health up to 72%` into
/// `(250, 0.06, 0.72)`.
fn parse_strength_per_health(line: &str) -> Option<(f32, f32, f32)> {
    let lower = line.to_ascii_lowercase();
    let (before, after) = lower.split_once("ability strength")?;
    let gain = before.rfind("gain ")?;
    let (step, rest) = take_number(&before[gain + 5..])?;
    if !rest.trim_start().starts_with('%') {
        return None;
    }
    let (_, rest) = after.split_once("for every ")?;
    let (per, rest) = take_number(rest)?;
    let (_, rest) = rest.split_once("max health up to ")?;
    let (cap, rest) = take_number(rest)?;
    if !rest.trim_start().starts_with('%') {
        return None;
    }
    Some((per, step / 100.0, cap / 100.0))
}

/// Percentage ability-stat effects on one line, already multiplied by its stack count.
fn percentage_effects(line: &str, multiplier: f32) -> Vec<Effect> {
    let mut out = Vec::new();
    for (percent, _) in line.match_indices('%') {
        let Some(value) = number_before_percent(line, percent) else {
            continue;
        };
        let rest = line[percent + 1..].trim_start();
        let Some((stat, after)) = ability_stat(rest) else {
            continue;
        };
        // Molt Efficiency ramps per second instead of stacking a stated count.
        if after.trim_start().to_ascii_lowercase().starts_with("per ") {
            continue;
        }
        out.push(Effect {
            stat,
            value: value / 100.0 * multiplier,
        });
    }
    out
}

/// Flat `+N Armor/Shield/Health/Energy` effects on one line, multiplied by its stack count.
///
/// Lines whose amount is per-something (`per active channeled ability`, `per Armor point`) are
/// skipped as not being a fixed flat amount.
fn flat_effects(line: &str, multiplier: f32) -> Vec<Effect> {
    let mut out = Vec::new();
    if line.to_ascii_lowercase().contains(" per ") {
        return out;
    }
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'+' {
            index += 1;
            continue;
        }
        let start = index + 1;
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_digit() || bytes[end] == b',' || bytes[end] == b'.')
        {
            end += 1;
        }
        let after = &line[end..];
        if end > start
            && !after.starts_with('%')
            && after.chars().next().is_some_and(char::is_whitespace)
            && let Ok(value) = line[start..end].replace(',', "").parse::<f32>()
            && let Some(stat) = flat_stat(after)
        {
            out.push(Effect {
                stat,
                value: value * multiplier,
            });
        }
        index = end.max(index + 1);
    }
    out
}

/// Parses one arcane rank's lines into its computed bonus, keeping only clearly stated values.
fn parse_arcane_bonus(lines: &[String]) -> ArcaneBonus {
    let condition = arcane_condition(lines);
    for line in lines {
        if let Some((per, step, cap)) = parse_strength_per_health(line) {
            return ArcaneBonus {
                effects: Vec::new(),
                strength_per_health: Some((per, step, cap)),
                condition,
            };
        }
    }
    let mut effects = Vec::new();
    for line in lines {
        let multiplier = stack_factor(line);
        effects.extend(percentage_effects(line, multiplier));
        effects.extend(flat_effects(line, multiplier));
    }
    ArcaneBonus {
        effects,
        strength_per_health: None,
        condition,
    }
}

pub fn parse(warframes: &[u8], mods: &[u8], arcanes: &[u8]) -> Result<BuildData> {
    let frame_json: Vec<FrameJson> =
        serde_json::from_slice(warframes).context("parsing Warframes.json")?;
    let mod_json: Vec<ModJson> = serde_json::from_slice(mods).context("parsing Mods.json")?;
    let arcane_json: Vec<ArcaneJson> = if arcanes.is_empty() {
        Vec::new()
    } else {
        match serde_json::from_slice(arcanes) {
            Ok(parsed) => parsed,
            Err(error) => {
                // Arcanes are an optional download: a bad body leaves them empty instead of
                // failing the whole refresh.
                log::warn!("could not parse Arcanes.json: {error}");
                Vec::new()
            }
        }
    };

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

    let arcanes: Vec<ArcaneDef> = arcane_json
        .into_iter()
        .filter(|arcane| arcane.kind.as_deref() == Some("Warframe Arcane"))
        .map(|arcane| {
            let max_rank = arcane.level_stats.len().saturating_sub(1) as u8;
            let ranks = if arcane.level_stats.is_empty() {
                vec![ArcaneRank::default()]
            } else {
                arcane
                    .level_stats
                    .into_iter()
                    .map(|level| {
                        let mut text = Vec::new();
                        for raw in &level.stats {
                            text.extend(arcane_lines(raw));
                        }
                        let bonus = parse_arcane_bonus(&text);
                        ArcaneRank { bonus, text }
                    })
                    .collect()
            };
            ArcaneDef {
                unique: arcane.unique_name,
                name: arcane.name,
                rarity: arcane.rarity.unwrap_or_default(),
                max_rank,
                ranks,
                image: arcane.image_name,
            }
        })
        .collect();

    Ok(BuildData {
        frames,
        mods,
        arcanes,
    })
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
    let arcanes = match get(ARCANES_URL) {
        Ok(bytes) => bytes,
        Err(error) => {
            log::warn!("could not download Arcanes.json: {error}");
            Vec::new()
        }
    };
    parse(&warframes, &mods, &arcanes)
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

    const ARCANES: &str = r#"[
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Utility/AbilityStrengthAndCritDamageWhenInvisible",
            "name": "Arcane Crepuscular",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionDQ.png",
            "levelStats": [
                {"stats": ["While invisible, gain +5% Ability Strength and +1x Final Critical Damage."]},
                {"stats": ["While invisible, gain +10% Ability Strength and +1x Final Critical Damage."]},
                {"stats": ["While invisible, gain +15% Ability Strength and +2x Final Critical Damage."]},
                {"stats": ["While invisible, gain +20% Ability Strength and +2x Final Critical Damage."]},
                {"stats": ["While invisible, gain +25% Ability Strength and +2x Final Critical Damage."]},
                {"stats": ["While invisible, gain +30% Ability Strength and +3x Final Critical Damage.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthForMaxHealth",
            "name": "Arcane Bellicose",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionDI.png",
            "levelStats": [
                {"stats": ["Gain 1% Ability Strength for every 250 Max Health up to 12%."]},
                {"stats": ["Gain 2% Ability Strength for every 250 Max Health up to 24%."]},
                {"stats": ["Gain 3% Ability Strength for every 250 Max Health up to 36%."]},
                {"stats": ["Gain 4% Ability Strength for every 250 Max Health up to 48%."]},
                {"stats": ["Gain 5% Ability Strength for every 250 Max Health up to 60%."]},
                {"stats": ["Gain 6% Ability Strength for every 250 Max Health up to 72%.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/PowerStrengthOnKill",
            "name": "Molt Augmented",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionBX.png",
            "levelStats": [
                {"stats": ["On Kill:\\n+0.04% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.08% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.12% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.16% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.20% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.24% Ability Strength. Stacks up to 250x.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthOnCast",
            "name": "Arcane Power Ramp",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionCR.png",
            "levelStats": [
                {"stats": ["On Ability Cast: Next Ability cast gains +2% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +3% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +4% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +5% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +7% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +9% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively.", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Defensive/ArmourOnDamage",
            "name": "Arcane Guardian",
            "type": "Warframe Arcane",
            "rarity": "Uncommon",
            "levelStats": [
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +900 Armor for 20s\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/GolemArcaneArmorOnFinisher",
            "name": "Arcane Ultimatum",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+1,200 Armor for 45s\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnShieldUptimePowerDuration",
            "name": "Molt Efficiency",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 6% Ability Duration per second, up to a maximum of 36%   ", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnOperatorAbilityPowerStrength",
            "name": "Molt Vigor",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n45% Ability Strength on next Warframe Ability Cast\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxEnergyForArmor",
            "name": "Arcane Battery",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.30 maximum Energy per Armor point, up to 1000 Energy.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxHealthOnPickup",
            "name": "Arcane Blessing",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/OperatorAmpStrength",
            "name": "Operator Fixture",
            "type": "Operator Arcane",
            "rarity": "Rare",
            "levelStats": [{"stats": ["+30% Ability Strength"]}]
        }
    ]"#;

    #[::core::prelude::v1::test]
    fn fixture_parses_frames_and_mods() {
        let data = parse(FRAMES.as_bytes(), MODS.as_bytes(), b"").unwrap();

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
        let data = parse(FRAMES.as_bytes(), mods.as_bytes(), b"").unwrap();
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

    fn approx_effect(effects: &[Effect], stat: Stat, value: f32) {
        assert_eq!(effects.len(), 1, "expected one effect, got {effects:?}");
        assert_eq!(effects[0].stat, stat);
        assert!(
            (effects[0].value - value).abs() < 1e-4,
            "expected {value}, got {}",
            effects[0].value
        );
    }

    #[::core::prelude::v1::test]
    fn parses_real_arcane_formats() {
        let data = parse(FRAMES.as_bytes(), MODS.as_bytes(), ARCANES.as_bytes()).unwrap();
        assert_eq!(data.arcanes.len(), 10);
        assert!(
            data.arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/OperatorAmpStrength")
                .is_none()
        );

        let crepuscular = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Utility/AbilityStrengthAndCritDamageWhenInvisible")
            .unwrap();
        assert_eq!(crepuscular.max_rank, 5);
        assert_eq!(crepuscular.ranks.len(), 6);
        assert_eq!(crepuscular.rarity, "Rare");
        assert_eq!(crepuscular.image.as_deref(), Some("ArcaneProjectionDQ.png"));
        let max = &crepuscular.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.30);
        assert_eq!(max.bonus.condition.as_deref(), Some("While invisible"));
        assert_eq!(max.bonus.strength_per_health, None);
        assert_eq!(
            max.text,
            vec!["While invisible, gain +30% Ability Strength and +3x Final Critical Damage."]
        );
        // Rank 0 is linear too.
        approx_effect(
            &crepuscular.ranks[0].bonus.effects,
            Stat::AbilityStrength,
            0.05,
        );

        // Bellicose: +6% strength per 250 max health, capped at +72%, not a plain strength effect.
        let bellicose = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthForMaxHealth")
            .unwrap();
        let max = &bellicose.ranks[5];
        assert!(max.bonus.effects.is_empty());
        let (per, step, cap) = max.bonus.strength_per_health.unwrap();
        assert!((per - 250.0).abs() < 1e-4);
        assert!((step - 0.06).abs() < 1e-4);
        assert!((cap - 0.72).abs() < 1e-4);
        assert_eq!(max.bonus.condition, None);
        assert_eq!(
            bellicose.ranks[0].bonus.strength_per_health,
            Some((250.0, 0.01, 0.12))
        );

        // Molt Augmented: +0.24% x250 stacks = +60% strength, condition On Kill.
        let augmented = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/PowerStrengthOnKill")
            .unwrap();
        let max = &augmented.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.60);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Kill"));
        assert_eq!(max.text.len(), 2);
        assert_eq!(max.text[0], "On Kill:");
        assert_eq!(max.text[1], "+0.24% Ability Strength. Stacks up to 250x.");

        // Power Ramp: +9% x4 stacks = +36%.
        let power_ramp = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthOnCast")
            .unwrap();
        let max = &power_ramp.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.36);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Ability Cast"));
        assert_eq!(max.text.len(), 1);

        // Flat survivability arcanes keep flat amounts, including comma-grouped numbers.
        let guardian = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Defensive/ArmourOnDamage")
            .unwrap();
        let max = &guardian.ranks[5];
        approx_effect(&max.bonus.effects, Stat::Armor, 900.0);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Damaged"));

        let ultimatum = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/GolemArcaneArmorOnFinisher")
            .unwrap();
        let max = &ultimatum.ranks[5];
        approx_effect(&max.bonus.effects, Stat::Armor, 1200.0);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Finisher Kill"));

        let blessing = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxHealthOnPickup")
            .unwrap();
        let max = &blessing.ranks[5];
        approx_effect(&max.bonus.effects, Stat::Health, 1200.0);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Health Pickup"));

        // Molt Vigor's value has no '+' or 'Gain', but is clearly a percentage strength bonus.
        let vigor = data
            .arcane(
                "/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnOperatorAbilityPowerStrength",
            )
            .unwrap();
        let max = &vigor.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.45);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Operator Ability"));

        // Conservative cases stay text only.
        let efficiency = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnShieldUptimePowerDuration")
            .unwrap();
        assert!(efficiency.ranks[5].bonus.effects.is_empty());
        assert_eq!(
            efficiency.ranks[5].bonus.condition.as_deref(),
            Some("While Shields are Active")
        );
        assert_eq!(
            efficiency.ranks[5].text[0],
            "While Shields are Active: Gain 6% Ability Duration per second, up to a maximum of 36%"
        );

        let battery = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxEnergyForArmor")
            .unwrap();
        assert!(battery.ranks[5].bonus.effects.is_empty());
        assert_eq!(battery.ranks[5].bonus.condition, None);

        // A missing or malformed arcanes download does not fail the parse.
        let empty = parse(FRAMES.as_bytes(), MODS.as_bytes(), b"").unwrap();
        assert!(empty.arcanes.is_empty());
        let malformed = parse(FRAMES.as_bytes(), MODS.as_bytes(), b"not json").unwrap();
        assert!(malformed.arcanes.is_empty());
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
        let arcanes = fs::read(dir.join("Arcanes.json")).unwrap_or_default();
        let data = parse(&warframes, &mods, &arcanes).unwrap();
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
