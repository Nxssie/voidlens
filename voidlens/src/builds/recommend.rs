//! Build recommendations: what a frame is played for, from the community's most voted builds, and
//! the player's own mods arranged to get there, the aura chosen by the weapons they carry.
//!
//! The target is a stat profile, not a mod list: Overframe publishes each build's final strength,
//! duration, range, efficiency and survivability, but its mods only by its own ids. A profile is
//! also what the frame's mechanics ask for, which is the point: a Wisp built for strength and
//! duration, a Nova for negative strength. Its numbers include Archon shards and arcanes the editor
//! does not model, so falling a little short of them is expected and scored gently.
//!
//! The mods are chosen locally from those the editor computes (Intensify, Streamline...). Utility
//! mods such as Adaptation have no computed effect, so the recommendation keeps every mod already
//! in the build and only fills the free slots: put those first, then complete the rest.

use super::{Build, BuildData, ModDef, SlotId, Slotted, calc, compat};
use crate::rivens::overframe;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const FILE: &str = "overframe-frames.json";
/// A frame's community builds are read again after a week.
const MAX_AGE: u64 = 7 * 24 * 60 * 60;
/// Build pages read per frame: each is one request, so few and only on demand.
const DETAILS: usize = 6;

/// The stats a build aims for. Ability stats are fractions (1.30 = 130%); the rest absolute.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub strength: f32,
    pub duration: f32,
    pub range: f32,
    pub efficiency: f32,
    pub health: f32,
    pub shield: f32,
    pub armor: f32,
    pub energy: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommunityBuild {
    pub title: String,
    pub score: u64,
    pub target: Target,
}

/// A frame's most voted builds on Overframe, as stat profiles.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Community {
    pub fetched: u64,
    pub builds: Vec<CommunityBuild>,
}

fn weighted_median(values: &mut [(f32, u64)]) -> f32 {
    values.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: u64 = values.iter().map(|(_, weight)| weight.max(&1)).sum();
    let mut seen = 0;
    for (value, weight) in values.iter() {
        seen += (*weight).max(1);
        if seen * 2 >= total {
            return *value;
        }
    }
    values.last().map_or(0., |(value, _)| *value)
}

impl Community {
    /// The builds' consensus: each stat's median, weighted by votes, so one outlier build does
    /// not pull the target.
    pub fn consensus(&self) -> Option<Target> {
        if self.builds.is_empty() {
            return None;
        }
        let stat = |pick: fn(&Target) -> f32| {
            let mut values: Vec<(f32, u64)> = self
                .builds
                .iter()
                .map(|build| (pick(&build.target), build.score))
                .collect();
            weighted_median(&mut values)
        };
        Some(Target {
            strength: stat(|t| t.strength),
            duration: stat(|t| t.duration),
            range: stat(|t| t.range),
            efficiency: stat(|t| t.efficiency),
            health: stat(|t| t.health),
            shield: stat(|t| t.shield),
            armor: stat(|t| t.armor),
            energy: stat(|t| t.energy),
        })
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// A build page's `stats` as a target, when it carries the ability stats at all.
fn target_of(stats: &Value) -> Option<Target> {
    let get = |key: &str| stats.get(key).and_then(Value::as_f64).map(|v| v as f32);
    Some(Target {
        strength: get("AVATAR_ABILITY_STRENGTH")?,
        duration: get("AVATAR_ABILITY_DURATION")?,
        range: get("AVATAR_ABILITY_RANGE")?,
        efficiency: get("AVATAR_ABILITY_EFFICIENCY")?,
        health: get("AVATAR_HEALTH_MAX").unwrap_or(0.),
        shield: get("AVATAR_SHIELD_MAX").unwrap_or(0.),
        armor: get("AVATAR_ARMOUR").unwrap_or(0.),
        energy: get("AVATAR_POWER_MAX").unwrap_or(0.),
    })
}

/// Why a frame's community builds could not be read; worded in the app's language at render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommunityError {
    /// Overframe has no builds for this frame, kept by its English name.
    NoBuilds(String),
    /// Any other read or parse failure, as the error library words it.
    Other(String),
}

impl std::fmt::Display for CommunityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoBuilds(frame) => write!(f, "Overframe has no builds for {frame}"),
            Self::Other(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for CommunityError {}

impl From<anyhow::Error> for CommunityError {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(format!("{error:#}"))
    }
}

/// The frame's most voted builds: one list request, then up to `DETAILS` build pages for their
/// stats. Only builds whose URL names exactly this frame count, so `Wisp` never picks up
/// `Wisp Prime`. Sends Overframe the frame's name and nothing else.
pub fn fetch(frame: &str) -> Result<Community, CommunityError> {
    let client = overframe::client()?;
    let want = overframe::slug(frame);
    let list = overframe::get(
        &client,
        &format!(
            "{}/builds/?item_name={}&ordering=-score&limit=20",
            overframe::API,
            frame.replace('&', "%26").replace(' ', "%20")
        ),
    )?;
    let rows: Vec<&Value> = list["results"]
        .as_array()
        .context("no builds")?
        .iter()
        .filter(|build| {
            build["url"].as_str().and_then(|url| url.split('/').nth(3)) == Some(want.as_str())
        })
        .take(DETAILS)
        .collect();
    let mut builds = Vec::new();
    for row in rows {
        let Some(id) = row["id"].as_u64() else {
            continue;
        };
        let Ok(detail) = overframe::get(&client, &format!("{}/builds/{id}/", overframe::API))
        else {
            continue;
        };
        if let Some(target) = target_of(&detail["stats"]) {
            builds.push(CommunityBuild {
                title: row["title"].as_str().unwrap_or_default().trim().to_owned(),
                score: row["score"].as_u64().unwrap_or(0),
                target,
            });
        }
    }
    if builds.is_empty() {
        return Err(CommunityError::NoBuilds(frame.to_owned()));
    }
    Ok(Community {
        fetched: now(),
        builds,
    })
}

fn read_cache(dir: &Path) -> HashMap<String, Community> {
    fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The frame's community builds from the week-old cache, else from Overframe, kept for next time.
/// A failed read falls back to a stale copy rather than to nothing.
pub fn community(dir: &Path, frame: &str) -> Result<Community, CommunityError> {
    let mut cache = read_cache(dir);
    if let Some(kept) = cache.get(frame)
        && now().saturating_sub(kept.fetched) < MAX_AGE
    {
        return Ok(kept.clone());
    }
    match fetch(frame) {
        Ok(fresh) => {
            cache.insert(frame.to_owned(), fresh.clone());
            if let Ok(bytes) = serde_json::to_vec(&cache) {
                let temp = dir.join(format!("{FILE}.tmp"));
                if fs::write(&temp, bytes).is_ok() {
                    let _ = fs::rename(temp, dir.join(FILE));
                }
            }
            Ok(fresh)
        }
        Err(error) => cache.remove(frame).ok_or(error),
    }
}

/// How far a build's stats fall from the target; lower is better. Short of a target costs fully,
/// past it a little: more strength rarely hurts, but too much range can, and an efficiency past
/// the cap is wasted. Survivability counts less than the ability stats the frame is built around.
fn distance(stats: &calc::FrameStats, target: &Target) -> f32 {
    let term = |value: f32, aim: f32, over: f32, weight: f32| {
        if aim <= 0. {
            return 0.;
        }
        let gap = (value - aim) / aim;
        weight * if gap < 0. { -gap } else { gap * over }
    };
    term(stats.strength, target.strength, 0.3, 1.)
        + term(stats.duration, target.duration, 0.3, 1.)
        + term(stats.range, target.range, 0.6, 1.)
        + term(stats.efficiency, target.efficiency.min(1.75), 0.2, 1.)
        + term(stats.health, target.health, 0.2, 0.35)
        + term(stats.shield, target.shield, 0.2, 0.35)
        + term(stats.armor, target.armor, 0.2, 0.35)
        + term(stats.energy, target.energy, 0.2, 0.2)
}

/// A build the editor would flag as wrong: over capacity, a duplicate, a mod in the wrong slot.
fn valid(build: &Build, data: &BuildData) -> bool {
    calc::capacity(build, data).is_some_and(|capacity| capacity.remaining() >= 0)
        && calc::issues(build, data).is_empty()
}

fn place(build: &mut Build, slot: SlotId) -> &mut Option<Slotted> {
    match slot {
        SlotId::Aura => &mut build.aura,
        SlotId::Exilus => &mut build.exilus,
        SlotId::Stance => &mut build.stance,
        SlotId::General(index) => &mut build.general[index as usize],
    }
}

fn computed(module: &ModDef) -> bool {
    module
        .ranks
        .get(module.max_rank as usize)
        .is_some_and(|rank| !rank.effects.is_empty())
}

/// The weapon classes an aura can favour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WeaponKind {
    Rifle,
    Sniper,
    Shotgun,
    Pistol,
    Melee,
}

impl WeaponKind {
    /// WFCD's `type` for primaries, secondaries and melee.
    fn of(kind: &str) -> Option<Self> {
        Some(match kind {
            "Rifle" | "Bow" | "Launcher" => Self::Rifle,
            "Sniper" => Self::Sniper,
            "Shotgun" => Self::Shotgun,
            "Pistol" | "Dual Pistols" | "Throwing" => Self::Pistol,
            "Melee" => Self::Melee,
            _ => return None,
        })
    }

    /// The aura that adds damage to this class, by its name in the mod data.
    fn aura(self) -> &'static str {
        match self {
            Self::Rifle => "Rifle Amp",
            Self::Sniper => "Dead Eye",
            Self::Shotgun => "Shotgun Amp",
            Self::Pistol => "Pistol Amp",
            Self::Melee => "Steel Charge",
        }
    }

    /// Why this class wants its aura, in the app's language.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Rifle => tr!("más daño para tu primaria", "more damage for your primary"),
            Self::Sniper => tr!(
                "más daño para tu francotirador",
                "more damage for your sniper"
            ),
            Self::Shotgun => tr!("más daño para tu escopeta", "more damage for your shotgun"),
            Self::Pistol => tr!(
                "más daño para tu secundaria",
                "more damage for your secondary"
            ),
            Self::Melee => tr!("más daño cuerpo a cuerpo", "more damage in melee"),
        }
    }
}

/// The classes of the weapons at `paths`, from WFCD's full catalogue the app keeps on disk
/// (`catalog/items.json`). Read once per request and only for the asked paths.
pub fn weapon_kinds(dir: &Path, paths: &[String]) -> HashMap<String, WeaponKind> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Item {
        unique_name: String,
        #[serde(rename = "type", default)]
        kind: Option<String>,
    }
    if paths.is_empty() {
        return HashMap::new();
    }
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let Ok(bytes) = fs::read(dir.join("catalog").join("items.json")) else {
        return HashMap::new();
    };
    let Ok(items) = serde_json::from_slice::<Vec<Item>>(&bytes) else {
        return HashMap::new();
    };
    items
        .into_iter()
        .filter(|item| wanted.contains(item.unique_name.as_str()))
        .filter_map(|item| Some((item.unique_name, WeaponKind::of(item.kind.as_deref()?)?)))
        .collect()
}

/// Why the recommendation picked an aura, kept typed and worded at render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuraWhy {
    /// The aura adds damage to weapons of this class.
    Weapon(WeaponKind),
    /// Corrosive Projection reduces enemy armor for the whole arsenal.
    CorrosiveProjection,
}

/// The aura chosen and why, kept typed and worded at render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuraReason {
    /// The aura mod's `unique`, to draw its name in the app's language.
    pub module: String,
    /// The aura's English name, when the translation is missing.
    pub name: String,
    pub why: AuraWhy,
}

/// What the recommendation changed and why, for the panel that offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub build: Build,
    pub target: Target,
    /// The slots it filled, in order.
    pub added: Vec<SlotId>,
    /// Why the aura, when it chose one.
    pub aura_reason: Option<AuraReason>,
}

/// Fill `base`'s free slots towards `target`, keeping every mod already in it. `usable` says which
/// mods may be suggested (owned ones, when the inventory is known). `weapons` are the classes the
/// frame is carried with, primary first: the aura goes to the first that has one.
pub fn complete(
    data: &BuildData,
    base: &Build,
    target: &Target,
    usable: &dyn Fn(&ModDef) -> bool,
    weapons: &[WeaponKind],
) -> Proposal {
    let frame = data.frame(&base.item);
    let for_frame = |module: &ModDef| match frame {
        Some(frame) => compat::fits_frame(module, frame),
        None => module.only_for.is_none(),
    };
    let mut build = base.clone();
    let mut added = Vec::new();

    // The aura first: its capacity bonus decides what else fits.
    let mut aura_reason = None;
    if build.aura.is_none() {
        let mut picks: Vec<(&ModDef, AuraWhy)> = Vec::new();
        for &kind in weapons {
            let name = kind.aura();
            if let Some(module) = data.mods.iter().find(|m| m.aura && m.name == name) {
                picks.push((module, AuraWhy::Weapon(kind)));
            }
        }
        if let Some(module) = data
            .mods
            .iter()
            .find(|m| m.aura && m.name == "Corrosive Projection")
        {
            picks.push((module, AuraWhy::CorrosiveProjection));
        }
        for (module, why) in picks {
            if !usable(module) {
                continue;
            }
            let mut trial = build.clone();
            trial.aura = Some(Slotted {
                unique: module.unique.clone(),
                rank: module.max_rank,
            });
            if valid(&trial, data) {
                build = trial;
                added.push(SlotId::Aura);
                aura_reason = Some(AuraReason {
                    module: module.unique.clone(),
                    name: module.name.clone(),
                    why,
                });
                break;
            }
        }
    }

    let pool: Vec<&ModDef> = data
        .mods
        .iter()
        .filter(|module| !module.aura && computed(module) && for_frame(module) && usable(module))
        .collect();
    let score = |build: &Build| {
        calc::stats(build, data).map_or(f32::INFINITY, |stats| distance(&stats, target))
    };
    let free = |build: &Build| {
        let mut slots: Vec<SlotId> = (0..8u8)
            .filter(|&index| build.general[usize::from(index)].is_none())
            .map(SlotId::General)
            .collect();
        if build.exilus.is_none() {
            slots.push(SlotId::Exilus);
        }
        slots
    };
    let fits = |module: &ModDef, slot: SlotId| match slot {
        SlotId::Exilus => module.exilus,
        _ => true,
    };

    // Greedy: the mod and slot that bring the stats closest, until nothing helps.
    let mut current = score(&build);
    loop {
        let mut best: Option<(f32, SlotId, &ModDef)> = None;
        for slot in free(&build) {
            for module in &pool {
                if !fits(module, slot) {
                    continue;
                }
                let mut trial = build.clone();
                *place(&mut trial, slot) = Some(Slotted {
                    unique: module.unique.clone(),
                    rank: module.max_rank,
                });
                if !valid(&trial, data) {
                    continue;
                }
                let gain = current - score(&trial);
                if gain > 1e-4 && best.is_none_or(|(kept, ..)| gain > kept) {
                    best = Some((gain, slot, module));
                }
            }
        }
        let Some((gain, slot, module)) = best else {
            break;
        };
        *place(&mut build, slot) = Some(Slotted {
            unique: module.unique.clone(),
            rank: module.max_rank,
        });
        added.push(slot);
        current -= gain;
    }

    // Then swaps among what it placed: greedy picks early what later turns out second best.
    for _ in 0..3 {
        let mut improved = false;
        for &slot in &added {
            if slot == SlotId::Aura {
                continue;
            }
            for module in &pool {
                if !fits(module, slot) {
                    continue;
                }
                let mut trial = build.clone();
                *place(&mut trial, slot) = Some(Slotted {
                    unique: module.unique.clone(),
                    rank: module.max_rank,
                });
                if !valid(&trial, data) {
                    continue;
                }
                let trial_score = score(&trial);
                if trial_score < current - 1e-4 {
                    build = trial;
                    current = trial_score;
                    improved = true;
                }
            }
        }
        if !improved {
            break;
        }
    }

    Proposal {
        build,
        target: *target,
        added,
        aura_reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::calc::tests::fixture;

    fn target(strength: f32, duration: f32, efficiency: f32) -> Target {
        Target {
            strength,
            duration,
            range: 1.,
            efficiency,
            health: 0.,
            shield: 0.,
            armor: 0.,
            energy: 0.,
        }
    }

    fn empty() -> Build {
        Build {
            item: "excal".into(),
            reactor: true,
            ..Build::default()
        }
    }

    fn names(data: &BuildData, build: &Build) -> Vec<String> {
        build
            .general
            .iter()
            .flatten()
            .filter_map(|slotted| data.module(&slotted.unique))
            .map(|module| module.name.clone())
            .collect()
    }

    #[test]
    fn a_strength_target_brings_strength_mods() {
        let data = fixture();
        let proposal = complete(&data, &empty(), &target(1.6, 1., 1.), &|_| true, &[]);
        let chosen = names(&data, &proposal.build);
        assert!(
            chosen.iter().any(|name| name.contains("Intensify")),
            "{chosen:?}"
        );
        assert!(
            !chosen.iter().any(|name| name == "Narrow Minded"),
            "{chosen:?}"
        );
        assert!(valid(&proposal.build, &data));
    }

    #[test]
    fn mods_already_placed_stay_and_unusable_ones_are_never_offered() {
        let data = fixture();
        let mut base = empty();
        base.general[3] = Some(Slotted {
            unique: "vitality".into(),
            rank: 10,
        });
        let proposal = complete(
            &data,
            &base,
            &target(1.6, 1.6, 1.3),
            &|module| module.unique != "intensify",
            &[],
        );
        assert_eq!(proposal.build.general[3], base.general[3]);
        assert!(!names(&data, &proposal.build).contains(&"Intensify".to_string()));
        assert!(!proposal.added.contains(&SlotId::General(3)));
    }

    #[test]
    fn a_target_already_met_adds_nothing() {
        let data = fixture();
        let proposal = complete(&data, &empty(), &target(1., 1., 1.), &|m| !m.aura, &[]);
        assert!(proposal.added.is_empty(), "{:?}", proposal.added);
    }

    #[test]
    fn the_aura_falls_back_to_corrosive_projection() {
        let data = fixture();
        let proposal = complete(&data, &empty(), &target(1., 1., 1.), &|_| true, &[]);
        assert_eq!(proposal.added.first(), Some(&SlotId::Aura));
        let reason = proposal.aura_reason.expect("an aura reason");
        assert_eq!(reason.name, "Corrosive Projection");
        assert_eq!(reason.why, AuraWhy::CorrosiveProjection);
    }

    #[test]
    fn consensus_is_the_vote_weighted_median() {
        let build = |strength: f32, score: u64| CommunityBuild {
            title: String::new(),
            score,
            target: target(strength, 1., 1.),
        };
        let community = Community {
            fetched: 0,
            builds: vec![build(1.0, 10), build(2.0, 100), build(3.0, 10)],
        };
        assert_eq!(community.consensus().unwrap().strength, 2.0);
        assert_eq!(Community::default().consensus(), None);
    }

    /// `VOIDLENS_DATA=~/.local/share/voidlens cargo test live_recommendation -- --ignored
    /// --nocapture`: Overframe's Wisp Prime builds and the cached mod data, end to end.
    #[test]
    #[ignore = "network: reads Overframe"]
    fn live_recommendation() {
        let dir = std::path::PathBuf::from(std::env::var("VOIDLENS_DATA").unwrap());
        let data = crate::builds::data::load(&dir).expect("cached build data");
        let frame = data.frames.iter().find(|f| f.name == "Wisp Prime").unwrap();
        let community = fetch("Wisp Prime").unwrap();
        for build in &community.builds {
            println!("{} ({}) {:?}", build.title, build.score, build.target);
        }
        let target = community.consensus().unwrap();
        println!("consensus {target:?}");
        let base = Build {
            item: frame.unique.clone(),
            reactor: true,
            ..Build::default()
        };
        let proposal = complete(&data, &base, &target, &|_| true, &[WeaponKind::Shotgun]);
        println!("aura: {:?}", proposal.aura_reason);
        for slotted in proposal
            .build
            .general
            .iter()
            .chain([&proposal.build.exilus])
            .flatten()
        {
            println!("  {}", data.module(&slotted.unique).unwrap().name);
        }
        println!("{:?}", calc::stats(&proposal.build, &data));
        assert!(valid(&proposal.build, &data));
    }

    #[test]
    fn build_stats_read_as_a_target() {
        let stats = serde_json::json!({
            "AVATAR_ABILITY_STRENGTH": 2.67, "AVATAR_ABILITY_DURATION": 2.09,
            "AVATAR_ABILITY_RANGE": 1.45, "AVATAR_ABILITY_EFFICIENCY": 0.45,
            "AVATAR_ARMOUR": 210, "AVATAR_HEALTH_MAX": 370
        });
        let target = target_of(&stats).unwrap();
        assert_eq!(target.strength, 2.67);
        assert_eq!(target.armor, 210.);
        assert_eq!(target.shield, 0.);
        assert_eq!(target_of(&serde_json::json!({})), None);
    }
}
