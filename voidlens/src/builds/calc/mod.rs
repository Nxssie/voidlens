#![allow(dead_code)]

//! Pure arithmetic for a build: mod capacity and validation for any [`Category`], rank-30
//! attributes for a warframe. A weapon's numbers are in [`weapon`].
//!
//! Rules come from the WARFRAME Wiki (<https://wiki.warframe.com>):
//!
//! * Capacity: a rank-30 warframe has 30 capacity; an Orokin Reactor doubles the base to 60
//!   (<https://wiki.warframe.com/w/Mod#Capacity>). Auras add capacity instead of spending it; a
//!   matching polarity doubles the bonus, no slot polarity gives the listed value, and a
//!   non-matching polarity gives 80% rounded down (<https://wiki.warframe.com/w/Aura#Mechanics>).
//! * Drain in a general or exilus slot: matching polarity halves it rounded up; a non-matching
//!   polarity adds a quarter rounded to the nearest integer (the wiki's table: drain 2-5 adds 1,
//!   6-9 adds 2, and so on) (<https://wiki.warframe.com/w/Mod#Capacity>). A Universal slot (Omni
//!   Forma) halves any polarity except Umbra, and an Umbra mod in it keeps its full drain rather
//!   than taking the mismatch penalty (<https://wiki.warframe.com/w/Omni_Forma#Notes>). Universal
//!   mods such as Dreamer's Bond match any slot except Umbra (<https://wiki.warframe.com/w/Dreamer%27s_Bond>).
//! * Rank-30 attributes: the export gives rank-0 health, shield, energy, armor and sprint. Since
//!   the Update 34 stat overhaul, mods multiply the rank-30 stats, and rank-up bonuses add to the
//!   base: +100 health, +100 shields and +50 energy by default, with a short list of frame-specific
//!   exceptions (<https://wiki.warframe.com/w/Warframes#Leveling_Up> and
//!   <https://wiki.warframe.com/w/Health#Modifying_Maximum_Health>).
//! * Ability stats stack additively over 100%. The Arsenal caps Ability Efficiency at 175%
//!   (<https://wiki.warframe.com/w/Ability_Efficiency>).
//! * Duplicates and different variants of the same mod (Primed, Archon, Flawed, Umbral, ...) cannot
//!   be equipped together (<https://wiki.warframe.com/w/Mod>).
//! * The Umbra set boosts its members' primary value by 25% / 75% for Umbral Intensify and
//!   30% / 80% for Umbral Vitality and Umbral Fiber at two / three set pieces
//!   (<https://wiki.warframe.com/w/Umbral_Intensify>, <https://wiki.warframe.com/w/Umbral_Vitality>).

use std::collections::HashSet;

pub mod weapon;

use super::{Build, BuildData, Category, FrameDef, ModDef, Polarity, SlotId, Slotted, Stat, compat};

/// What a mod polarity does in a slot polarity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Relation {
    Match,
    Mismatch,
    /// The Universal slot neither halves an Umbra mod nor penalises it.
    Neutral,
}

/// Compares a mod's polarity with a slot's polarity.
///
/// `Universal` as a slot is the Omni Forma "Any" polarity: it matches every polarity except
/// Umbra, and an Umbra mod there is neutral (full drain, no mismatch penalty). `Universal` as a
/// mod (Dreamer's Bond) fits almost any slot; only Umbra rejects it.
fn relation(module: Polarity, slot: Polarity) -> Relation {
    if module == slot {
        return Relation::Match;
    }
    match (module, slot) {
        (_, Polarity::Universal) => {
            if module == Polarity::Umbra {
                Relation::Neutral
            } else {
                Relation::Match
            }
        }
        (Polarity::Universal, _) => {
            if slot == Polarity::Umbra {
                Relation::Mismatch
            } else {
                Relation::Match
            }
        }
        _ => Relation::Mismatch,
    }
}

/// Clamps a stored rank to the mod's maximum rank.
fn clamped_rank(module: &ModDef, rank: u8) -> u8 {
    rank.min(module.max_rank)
}

/// Listed drain magnitude at `rank` (always non-negative, even for auras).
///
/// Regular mods drain `base_drain + rank`. Auras store a negative `base_drain` and their listed
/// cost grows in magnitude each rank, e.g. Energy Siphon at rank 5 costs 7.
fn ranked_drain(module: &ModDef, rank: u8) -> i32 {
    let rank = clamped_rank(module, rank) as i32;
    if module.base_drain < 0 {
        -module.base_drain + rank
    } else {
        module.base_drain + rank
    }
}

/// Matching polarity halves the drain, rounded up: `ceil(drain / 2)`.
fn halve_round_up(drain: i32) -> i32 {
    (drain + 1) / 2
}

/// Non-matching polarity adds a quarter, rounded to the nearest integer (half up).
///
/// This is the wiki's explicit table: drain 0-1 adds 0, 2-5 adds 1, 6-9 adds 2, 10-13 adds 3.
fn increase_quarter(drain: i32) -> i32 {
    drain + (drain + 2) / 4
}

/// Drain of a mod at `rank` in a general or exilus slot with the given slot polarity.
///
/// A mod with no polarity, or a slot with no polarity, pays the full listed drain. The rank is
/// clamped to `module.max_rank`; [`issues`] reports a rank above the maximum separately.
pub fn drain(module: &ModDef, rank: u8, slot: Option<Polarity>) -> i32 {
    let base = ranked_drain(module, rank);
    let Some(slot_polarity) = slot else {
        return base;
    };
    let Some(module_polarity) = module.polarity else {
        return base;
    };
    match relation(module_polarity, slot_polarity) {
        Relation::Match => halve_round_up(base),
        Relation::Mismatch => increase_quarter(base),
        Relation::Neutral => base,
    }
}

/// Capacity added by an aura at `rank` in the aura slot with the given slot polarity.
///
/// The returned value is positive. Matching polarity doubles the aura's listed drain, no slot
/// polarity gives the listed drain, and a non-matching polarity gives 80% rounded down (the
/// wiki's examples: 5 -> 4 and 9 -> 7).
pub fn aura_bonus(module: &ModDef, rank: u8, slot: Option<Polarity>) -> i32 {
    let base = ranked_drain(module, rank);
    let Some(slot_polarity) = slot else {
        return base;
    };
    let Some(module_polarity) = module.polarity else {
        return base;
    };
    match relation(module_polarity, slot_polarity) {
        Relation::Match => base * 2,
        Relation::Mismatch => (base * 4) / 5,
        Relation::Neutral => base,
    }
}

/// The effective polarity of a slot: a Forma override wins over the frame's innate polarity.
pub fn slot_polarity(build: &Build, frame: &FrameDef, slot: SlotId) -> Option<Polarity> {
    match slot {
        SlotId::Aura => build.forma_aura.or(frame.aura),
        SlotId::Exilus => build.forma_exilus.or(frame.exilus),
        SlotId::Stance => build.forma_stance,
        SlotId::General(index) => {
            let index = index as usize;
            build
                .forma_general
                .get(index)
                .copied()
                .flatten()
                .or_else(|| frame.polarities.get(index).copied())
        }
    }
}

/// The effective polarity of a slot for any build: a Forma override wins over the warframe's or
/// weapon's innate polarity.
pub fn polarity_at(build: &Build, data: &BuildData, slot: SlotId) -> Option<Polarity> {
    if let Some(frame) = data.frame(&build.item) {
        return slot_polarity(build, frame, slot);
    }
    let weapon = data.weapon(&build.item);
    match slot {
        SlotId::Aura => build.forma_aura,
        SlotId::Exilus => build
            .forma_exilus
            .or_else(|| weapon.and_then(|weapon| weapon.exilus)),
        SlotId::Stance => build
            .forma_stance
            .or_else(|| weapon.and_then(|weapon| weapon.stance)),
        SlotId::General(index) => {
            let index = index as usize;
            build
                .forma_general
                .get(index)
                .copied()
                .flatten()
                .or_else(|| weapon.and_then(|weapon| weapon.polarities.get(index).copied()))
        }
    }
}

/// Capacity totals for a build.
///
/// `total` is the reactor-adjusted base capacity plus the aura bonus. `used` is the sum of drains
/// in the exilus and general slots; the aura bonus is already part of `total`. `per_slot` lists
/// every occupied, known slot in display order: the aura's bonus is positive (it adds capacity),
/// while exilus and general costs are positive drains.
#[derive(Clone, Debug, PartialEq)]
pub struct Capacity {
    pub total: i32,
    pub used: i32,
    pub per_slot: Vec<(SlotId, i32)>,
}

impl Capacity {
    pub fn remaining(&self) -> i32 {
        self.total - self.used
    }
}

/// Capacity for a build, or `None` when its warframe or weapon is not in `data`.
///
/// An aura (warframes) and a stance (melee) add capacity the same way: their listed drain,
/// doubled on a matching polarity.
pub fn capacity(build: &Build, data: &BuildData) -> Option<Capacity> {
    data.item_name(&build.item)?;
    let mut total = if build.reactor { 60 } else { 30 };
    let mut used = 0;
    let mut per_slot = Vec::new();

    for (slot, entry) in [(SlotId::Aura, &build.aura), (SlotId::Stance, &build.stance)] {
        let Some(slotted) = entry else {
            continue;
        };
        let Some(module) = data.module(&slotted.unique) else {
            continue;
        };
        let polarity = polarity_at(build, data, slot);
        if module.base_drain < 0 {
            let bonus = aura_bonus(module, slotted.rank, polarity);
            total += bonus;
            per_slot.push((slot, bonus));
        } else {
            // Invalid content for the slot; [issues] flags it, but keep the arithmetic total.
            let cost = drain(module, slotted.rank, polarity);
            used += cost;
            per_slot.push((slot, cost));
        }
    }

    if let Some(slotted) = &build.exilus
        && let Some(module) = data.module(&slotted.unique)
    {
        let polarity = polarity_at(build, data, SlotId::Exilus);
        let cost = drain(module, slotted.rank, polarity);
        used += cost;
        per_slot.push((SlotId::Exilus, cost));
    }

    for (index, entry) in build.general.iter().enumerate() {
        let Some(slotted) = entry else {
            continue;
        };
        let Some(module) = data.module(&slotted.unique) else {
            continue;
        };
        let slot = SlotId::General(index as u8);
        let polarity = polarity_at(build, data, slot);
        let cost = drain(module, slotted.rank, polarity);
        used += cost;
        per_slot.push((slot, cost));
    }

    Some(Capacity {
        total,
        used,
        per_slot,
    })
}

/// Warframe stats at rank 30 after mods.
///
/// Strength, duration, range, efficiency and casting speed are fractions (1.0 = 100%). Health,
/// shield, armor, energy and sprint are absolute values at rank 30.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameStats {
    pub strength: f32,
    pub duration: f32,
    pub range: f32,
    pub efficiency: f32,
    pub casting_speed: f32,
    pub health: f32,
    pub shield: f32,
    pub armor: f32,
    pub energy: f32,
    pub sprint: f32,
}

/// Rank-30 stat deltas for frames whose rank-up bonuses differ from the +100 health, +100 shield
/// and +50 energy default.
///
/// Source: the rank-up exception table generated from the wiki's `Module:Warframes/data` on
/// <https://wiki.warframe.com/w/Warframes#Leveling_Up>. Nidus additionally gains +15% Ability
/// Strength at rank 30, which is part of the same exception list.
struct Rank30Deltas {
    health: f32,
    shield: f32,
    armor: f32,
    energy: f32,
    strength: f32,
}

fn rank30_deltas(frame: &FrameDef) -> Rank30Deltas {
    let (health, shield, armor, energy, strength) = match frame.name.as_str() {
        "Baruuk" | "Baruuk Prime" | "Chroma Prime" | "Garuda" | "Garuda Prime" | "Koumei"
        | "Narin" | "Saryn Prime" | "Volt Prime" | "Wisp" | "Wisp Prime" | "Yareli"
        | "Yareli Prime" => (100.0, 100.0, 0.0, 100.0, 0.0),
        "Dante" | "Xaku" | "Xaku Prime" => (90.0, 90.0, 0.0, 70.0, 0.0),
        "Grendel" | "Grendel Prime" => (200.0, 0.0, 0.0, 50.0, 0.0),
        "Hildryn" | "Hildryn Prime" => (100.0, 500.0, 0.0, 0.0, 0.0),
        "Inaros" | "Inaros Prime" => (200.0, 0.0, 0.0, 50.0, 0.0),
        "Kullervo" | "Kullervo Prime" => (200.0, 0.0, 100.0, 50.0, 0.0),
        "Lavos" | "Lavos Prime" => (200.0, 100.0, 100.0, 0.0, 0.0),
        "Nezha" | "Nezha Prime" | "Valkyr" | "Valkyr Prime" => (100.0, 50.0, 0.0, 50.0, 0.0),
        "Nidus" | "Nidus Prime" => (100.0, 0.0, 100.0, 50.0, 0.15),
        _ => (100.0, 100.0, 0.0, 50.0, 0.0),
    };
    Rank30Deltas {
        health,
        shield,
        armor,
        energy,
        strength,
    }
}

/// Whether a set path is the Umbra set.
fn is_umbra_set(set: Option<&str>) -> bool {
    set.is_some_and(|path| path.to_ascii_lowercase().contains("umbra"))
}

/// Set bonus multiplier for an Umbra mod given how many distinct Umbra set mods are equipped.
fn umbra_set_factor(module: &ModDef, set_count: usize) -> f32 {
    if set_count < 2 || !is_umbra_set(module.set.as_deref()) {
        return 1.0;
    }
    // Umbral Intensify uses +25% / +75%; Vitality and Fiber use +30% / +80%.
    let (two, three) = if module.name == "Umbral Intensify" {
        (0.25, 0.75)
    } else {
        (0.30, 0.80)
    };
    if set_count >= 3 {
        1.0 + three
    } else {
        1.0 + two
    }
}

/// Every occupied slot in display order.
fn occupied_slots(build: &Build) -> Vec<(SlotId, &Slotted)> {
    let mut slots = Vec::new();
    if let Some(slotted) = &build.aura {
        slots.push((SlotId::Aura, slotted));
    }
    if let Some(slotted) = &build.stance {
        slots.push((SlotId::Stance, slotted));
    }
    if let Some(slotted) = &build.exilus {
        slots.push((SlotId::Exilus, slotted));
    }
    for (index, entry) in build.general.iter().enumerate() {
        if let Some(slotted) = entry {
            slots.push((SlotId::General(index as u8), slotted));
        }
    }
    slots
}

/// Rank-30 warframe stats after every slotted mod and arcane, or `None` when the frame is
/// unknown.
///
/// Effects from every slotted mod are included (aura and exilus too), with each rank clamped to
/// the mod's maximum. Percent bonuses for a stat add together over the 100% base. Since Update 34
/// health/shield/energy/armor mods also add over the rank-30 base value
/// (<https://wiki.warframe.com/w/Health#Modifying_Maximum_Health>). Equipped arcanes then apply as
/// the Arsenal shows them: only those without a condition, unless `conditional` asks for those
/// too (met, with stacks full). Ability fractions add like mods, flat health/shield/armor/energy
/// add after the mods' percentage bonuses, and a health-scaling Strength bonus (Arcane Bellicose)
/// uses that final max health in whole steps: a Wisp Prime with 1200 health and Bellicose at rank
/// 4 gets 4 steps of 5% (+20%), which matches the Arsenal. Duplicate arcanes
/// count once because the game forbids equipping the same arcane twice. Ability Efficiency is
/// capped at 1.75 because energy costs cannot drop below 25%; duration and range have no clamp
/// because no current mod combination can bring them to zero.
pub fn stats(build: &Build, data: &BuildData) -> Option<FrameStats> {
    stats_with(build, data, false)
}

/// [`stats`], counting conditional arcanes as met when `conditional` is true.
pub fn stats_with(build: &Build, data: &BuildData, conditional: bool) -> Option<FrameStats> {
    let frame = data.frame(&build.item)?;

    let slots = occupied_slots(build);
    let mut umbra_uniques: HashSet<&str> = HashSet::new();
    for (_, slotted) in &slots {
        if let Some(module) = data.module(&slotted.unique)
            && is_umbra_set(module.set.as_deref())
        {
            umbra_uniques.insert(module.unique.as_str());
        }
    }
    let umbra_count = umbra_uniques.len();

    let deltas = rank30_deltas(frame);
    let mut strength = 1.0 + deltas.strength;
    let mut duration = 1.0;
    let mut range = 1.0;
    let mut efficiency = 1.0;
    let mut casting_speed = 1.0;
    let mut health_bonus = 0.0;
    let mut shield_bonus = 0.0;
    let mut armor_bonus = 0.0;
    let mut energy_bonus = 0.0;
    let mut sprint_bonus = 0.0;

    for (_, slotted) in &slots {
        let Some(module) = data.module(&slotted.unique) else {
            continue;
        };
        let rank = clamped_rank(module, slotted.rank);
        let Some(rank_def) = module.ranks.get(rank as usize) else {
            continue;
        };
        let factor = umbra_set_factor(module, umbra_count);
        for effect in &rank_def.effects {
            let value = effect.value * factor;
            match effect.stat {
                Stat::AbilityStrength => strength += value,
                Stat::AbilityDuration => duration += value,
                Stat::AbilityRange => range += value,
                Stat::AbilityEfficiency => efficiency += value,
                Stat::CastingSpeed => casting_speed += value,
                Stat::Health => health_bonus += value,
                Stat::Shield => shield_bonus += value,
                Stat::Armor => armor_bonus += value,
                Stat::Energy => energy_bonus += value,
                Stat::SprintSpeed => sprint_bonus += value,
            }
        }
    }

    let mut flat_health = 0.0;
    let mut flat_shield = 0.0;
    let mut flat_armor = 0.0;
    let mut flat_energy = 0.0;
    let mut strength_per_health: Vec<(f32, f32, f32)> = Vec::new();
    let mut seen_arcanes: HashSet<&str> = HashSet::new();
    for slotted in build.arcanes.iter().flatten() {
        // The game forbids equipping the same arcane twice; count it once.
        if !seen_arcanes.insert(slotted.unique.as_str()) {
            continue;
        }
        let Some(arcane) = data.arcane(&slotted.unique) else {
            continue;
        };
        let rank = slotted.rank.min(arcane.max_rank);
        let Some(rank_def) = arcane.ranks.get(rank as usize) else {
            continue;
        };
        if rank_def.bonus.condition.is_some() && !conditional {
            continue;
        }
        for effect in &rank_def.bonus.effects {
            match effect.stat {
                Stat::AbilityStrength => strength += effect.value,
                Stat::AbilityDuration => duration += effect.value,
                Stat::AbilityRange => range += effect.value,
                Stat::AbilityEfficiency => efficiency += effect.value,
                Stat::CastingSpeed => casting_speed += effect.value,
                Stat::Health => flat_health += effect.value,
                Stat::Shield => flat_shield += effect.value,
                Stat::Armor => flat_armor += effect.value,
                Stat::Energy => flat_energy += effect.value,
                Stat::SprintSpeed => {}
            }
        }
        if let Some(bonus) = rank_def.bonus.strength_per_health {
            strength_per_health.push(bonus);
        }
    }

    // Archon shards: ability stats add like mods, survivability flat after them.
    for path in build.shards.iter().flatten() {
        let Some((stat, value)) =
            super::shards::parse(path).and_then(|(shard, tauforged)| shard.bonus(tauforged))
        else {
            continue;
        };
        match stat {
            Stat::AbilityStrength => strength += value,
            Stat::AbilityDuration => duration += value,
            Stat::AbilityRange => range += value,
            Stat::AbilityEfficiency => efficiency += value,
            Stat::CastingSpeed => casting_speed += value,
            Stat::Health => flat_health += value,
            Stat::Shield => flat_shield += value,
            Stat::Armor => flat_armor += value,
            Stat::Energy => flat_energy += value,
            Stat::SprintSpeed => {}
        }
    }

    // The Arsenal does not show Ability Efficiency above 175%.
    efficiency = efficiency.min(1.75);

    let health = (frame.health + deltas.health) * (1.0 + health_bonus) + flat_health;
    for (per, step, cap) in strength_per_health {
        if per > 0.0 {
            strength += ((health / per).floor() * step).min(cap);
        }
    }

    Some(FrameStats {
        strength,
        duration,
        range,
        efficiency,
        casting_speed,
        health,
        shield: (frame.shield + deltas.shield) * (1.0 + shield_bonus) + flat_shield,
        armor: (frame.armor + deltas.armor) * (1.0 + armor_bonus) + flat_armor,
        energy: (frame.energy + deltas.energy) * (1.0 + energy_bonus) + flat_energy,
        sprint: frame.sprint * (1.0 + sprint_bonus),
    })
}

/// A problem with a build, reported on the slot that causes it (except build-wide issues).
#[derive(Debug, Clone, PartialEq)]
pub enum Issue {
    UnknownFrame,
    UnknownMod(SlotId),
    /// The build spends this many capacity points more than its total.
    OverCapacity(i32),
    /// A mod is already equipped, or a variant of the same mod is.
    Duplicate(SlotId),
    /// The mod cannot go in this slot, or an aura is outside the aura slot.
    WrongSlot(SlotId),
    /// The mod is restricted to another warframe or weapon, or is for another kind of item.
    NotForFrame(SlotId),
    RankTooHigh(SlotId),
}

/// Strips the frame variant suffix to find the base warframe name.
fn base_frame_name(name: &str) -> &str {
    let mut base = name;
    loop {
        if let Some(rest) = base.strip_suffix(" Prime") {
            base = rest;
        } else if let Some(rest) = base.strip_suffix(" Umbra") {
            base = rest;
        } else {
            break;
        }
    }
    base
}

/// Canonical family name for duplicate detection.
///
/// A normal mod and its Primed, Archon, Flawed, Umbral or other variant cannot be equipped
/// together. Stripping the variant prefix maps all of them to the base mod's name. Umbral Fiber
/// is the Umbral counterpart of Steel Fiber (it is a different base name on the card).
fn variant_family(name: &str) -> String {
    let stripped = [
        "Primed ",
        "Flawed ",
        "Archon ",
        "Umbral ",
        "Galvanized ",
        "Amalgam ",
        "Sacrificial ",
    ]
    .iter()
    .find_map(|prefix| name.strip_prefix(prefix))
    .unwrap_or(name);
    let stripped = if name.starts_with("Umbral ") && stripped == "Fiber" {
        "Steel Fiber"
    } else {
        stripped
    };
    stripped.to_ascii_lowercase()
}

/// Validation issues for a build.
///
/// Unknown frames short-circuit to a single [`Issue::UnknownFrame`]. Slots are visited in display
/// order (aura, exilus, general 0-7), and capacity overflow is appended last.
pub fn issues(build: &Build, data: &BuildData) -> Vec<Issue> {
    if data.item_name(&build.item).is_none() {
        return vec![Issue::UnknownFrame];
    }

    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (slot, slotted) in occupied_slots(build) {
        let Some(module) = data.module(&slotted.unique) else {
            out.push(Issue::UnknownMod(slot));
            continue;
        };
        if slotted.rank > module.max_rank {
            out.push(Issue::RankTooHigh(slot));
        }
        if !seen.insert(variant_family(&module.name)) {
            out.push(Issue::Duplicate(slot));
        }
        // A mod for another item says so; one for this item in the wrong slot says that.
        let for_item = match (build.category, data.frame(&build.item), data.weapon(&build.item)) {
            (Category::Warframe, Some(frame), _) => compat::fits_frame(module, frame),
            (_, _, Some(weapon)) => {
                compat::fits_weapon(module, weapon)
                    || (slot == SlotId::Stance && module.kind.eq_ignore_ascii_case("Stance Mod"))
            }
            _ => false,
        };
        if !for_item {
            out.push(Issue::NotForFrame(slot));
        } else if !compat::fits(module, slot, build, data) {
            out.push(Issue::WrongSlot(slot));
        }
    }

    if let Some(capacity) = capacity(build, data) {
        let remaining = capacity.remaining();
        if remaining < 0 {
            out.push(Issue::OverCapacity(-remaining));
        }
    }

    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::builds::{ArcaneBonus, ArcaneDef, ArcaneRank, Effect, Rank};

    fn rank(effects: &[(Stat, f32)]) -> Rank {
        Rank {
            effects: effects
                .iter()
                .map(|(stat, value)| Effect {
                    stat: *stat,
                    value: *value,
                })
                .collect(),
            text: Vec::new(),
        }
    }

    fn moddef(
        unique: &str,
        name: &str,
        polarity: Option<Polarity>,
        base_drain: i32,
        max_rank: u8,
        ranks: Vec<Rank>,
    ) -> ModDef {
        ModDef {
            unique: unique.to_string(),
            name: name.to_string(),
            polarity,
            base_drain,
            max_rank,
            rarity: "Common".to_string(),
            aura: false,
            exilus: false,
            only_for: None,
            set: None,
            kind: String::new(),
            compat: String::new(),
            ranks,
            image: None,
        }
    }

    /// A plain max-rank-`max_rank` mod with the given per-rank effect.
    fn linear_mod(
        unique: &str,
        name: &str,
        polarity: Option<Polarity>,
        base_drain: i32,
        max_rank: u8,
        stat: Stat,
        per_rank: f32,
    ) -> ModDef {
        // A linear stat like +10% per rank up to max.
        let ranks = (0..=max_rank)
            .map(|r| rank(&[(stat, per_rank * (r as f32 + 1.0))]))
            .collect();
        moddef(unique, name, polarity, base_drain, max_rank, ranks)
    }

    fn excalibur() -> FrameDef {
        FrameDef {
            unique: "excal".to_string(),
            name: "Excalibur".to_string(),
            health: 270.0,
            shield: 270.0,
            armor: 240.0,
            energy: 100.0,
            sprint: 1.0,
            polarities: vec![Polarity::Vazarin, Polarity::Madurai],
            aura: None,
            exilus: None,
            abilities: vec![
                "Slash Dash".to_string(),
                "Radial Blind".to_string(),
                "Radial Javelin".to_string(),
                "Exalted Blade".to_string(),
            ],
            image: None,
        }
    }

    fn excalibur_prime() -> FrameDef {
        let mut frame = excalibur();
        frame.unique = "excal_prime".to_string();
        frame.name = "Excalibur Prime".to_string();
        frame.armor = 315.0;
        frame.energy = 175.0;
        frame.polarities = vec![Polarity::Vazarin, Polarity::Madurai, Polarity::Madurai];
        frame.aura = Some(Polarity::Madurai);
        frame
    }

    /// A small hand-made catalogue around a few familiar mods.
    pub(crate) fn fixture() -> BuildData {
        let mut vitality = linear_mod(
            "vitality",
            "Vitality",
            Some(Polarity::Vazarin),
            2,
            10,
            Stat::Health,
            0.10,
        );
        vitality.ranks[10] = rank(&[(Stat::Health, 1.0)]);

        let mut continuity = moddef(
            "continuity",
            "Continuity",
            Some(Polarity::Madurai),
            2,
            5,
            vec![Rank::default(); 6],
        );
        continuity.ranks[5] = rank(&[(Stat::AbilityDuration, 0.30)]);

        let mut primed_continuity = moddef(
            "primed_continuity",
            "Primed Continuity",
            Some(Polarity::Madurai),
            4,
            10,
            vec![Rank::default(); 11],
        );
        primed_continuity.ranks[10] = rank(&[(Stat::AbilityDuration, 0.55)]);

        let mut streamline = moddef(
            "streamline",
            "Streamline",
            Some(Polarity::Naramon),
            4,
            5,
            vec![Rank::default(); 6],
        );
        streamline.ranks[5] = rank(&[(Stat::AbilityEfficiency, 0.30)]);

        let mut fleeting = moddef(
            "fleeting",
            "Fleeting Expertise",
            Some(Polarity::Naramon),
            6,
            5,
            vec![Rank::default(); 6],
        );
        fleeting.ranks[5] = rank(&[
            (Stat::AbilityEfficiency, 0.60),
            (Stat::AbilityDuration, -0.60),
        ]);

        let mut narrow_minded = moddef(
            "narrow_minded",
            "Narrow Minded",
            Some(Polarity::Vazarin),
            6,
            10,
            vec![Rank::default(); 11],
        );
        narrow_minded.ranks[10] =
            rank(&[(Stat::AbilityDuration, 0.99), (Stat::AbilityRange, -0.66)]);

        let mut intensify = moddef(
            "intensify",
            "Intensify",
            Some(Polarity::Madurai),
            6,
            5,
            vec![Rank::default(); 6],
        );
        intensify.ranks[5] = rank(&[(Stat::AbilityStrength, 0.30)]);

        let mut umbral_intensify = moddef(
            "umbral_intensify",
            "Umbral Intensify",
            Some(Polarity::Umbra),
            6,
            10,
            vec![Rank::default(); 11],
        );
        umbral_intensify.set = Some("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod".to_string());
        umbral_intensify.ranks[10] = rank(&[(Stat::AbilityStrength, 0.44)]);

        let mut umbral_vitality = moddef(
            "umbral_vitality",
            "Umbral Vitality",
            Some(Polarity::Umbra),
            6,
            10,
            vec![Rank::default(); 11],
        );
        umbral_vitality.set = Some("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod".to_string());
        umbral_vitality.ranks[10] = rank(&[(Stat::Health, 1.0)]);

        let mut umbral_fiber = moddef(
            "umbral_fiber",
            "Umbral Fiber",
            Some(Polarity::Umbra),
            6,
            10,
            vec![Rank::default(); 11],
        );
        umbral_fiber.set = Some("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod".to_string());
        umbral_fiber.ranks[10] = rank(&[(Stat::Armor, 1.0)]);

        let mut steel_fiber = moddef(
            "steel_fiber",
            "Steel Fiber",
            Some(Polarity::Vazarin),
            4,
            10,
            vec![Rank::default(); 11],
        );
        steel_fiber.ranks[10] = rank(&[(Stat::Armor, 1.0)]);

        let mut energy_siphon = moddef(
            "energy_siphon",
            "Energy Siphon",
            Some(Polarity::Naramon),
            -2,
            5,
            vec![Rank::default(); 6],
        );
        energy_siphon.aura = true;

        let mut dreamers_bond = moddef(
            "dreamers_bond",
            "Dreamer's Bond",
            Some(Polarity::Universal),
            -2,
            5,
            vec![Rank::default(); 6],
        );
        dreamers_bond.aura = true;

        let mut corrosive_projection = moddef(
            "corrosive_projection",
            "Corrosive Projection",
            Some(Polarity::Naramon),
            -2,
            5,
            vec![Rank::default(); 6],
        );
        corrosive_projection.aura = true;

        let mut cunning_drift = moddef(
            "cunning_drift",
            "Cunning Drift",
            Some(Polarity::Vazarin),
            4,
            5,
            vec![Rank::default(); 6],
        );
        cunning_drift.exilus = true;
        cunning_drift.ranks[5] = rank(&[(Stat::AbilityRange, 0.15)]);

        let mut rush = moddef(
            "rush",
            "Rush",
            Some(Polarity::Naramon),
            6,
            5,
            vec![Rank::default(); 6],
        );
        rush.exilus = true;
        rush.ranks[5] = rank(&[(Stat::SprintSpeed, 0.30)]);

        let mut slash_dash = moddef(
            "slash_dash",
            "Slash Dash",
            Some(Polarity::Zenurik),
            6,
            3,
            vec![Rank::default(); 4],
        );
        slash_dash.only_for = Some("Excalibur".to_string());

        let mut blade = moddef(
            "blade",
            "Exalted Blade",
            Some(Polarity::Zenurik),
            6,
            3,
            vec![Rank::default(); 4],
        );
        blade.only_for = Some("Excalibur".to_string());

        let mut nidus = excalibur();
        nidus.unique = "nidus".to_string();
        nidus.name = "Nidus".to_string();
        nidus.health = 675.0;
        nidus.shield = 0.0;
        nidus.armor = 350.0;
        nidus.energy = 100.0;

        // Hand-made arcanes: one with a percentage ability effect and a flat armor effect, and
        // Arcane Bellicose's health-scaled Strength.
        let mut crepuscular = ArcaneDef {
            unique: "crepuscular".to_string(),
            name: "Arcane Crepuscular".to_string(),
            rarity: "Rare".to_string(),
            kind: String::new(),
            max_rank: 5,
            ranks: vec![ArcaneRank::default(); 6],
            image: None,
        };
        crepuscular.ranks[5].bonus = ArcaneBonus {
            effects: vec![
                Effect {
                    stat: Stat::AbilityStrength,
                    value: 0.30,
                },
                Effect {
                    stat: Stat::Armor,
                    value: 900.0,
                },
            ],
            strength_per_health: None,
            condition: Some("While invisible".to_string()),
        };
        crepuscular.ranks[5].text = vec![
            "While invisible, gain +30% Ability Strength and +3x Final Critical Damage."
                .to_string(),
        ];

        let mut bellicose = ArcaneDef {
            unique: "bellicose".to_string(),
            name: "Arcane Bellicose".to_string(),
            rarity: "Rare".to_string(),
            kind: String::new(),
            max_rank: 5,
            ranks: vec![ArcaneRank::default(); 6],
            image: None,
        };
        bellicose.ranks[5].bonus = ArcaneBonus {
            effects: Vec::new(),
            strength_per_health: Some((250.0, 0.06, 0.72)),
            condition: None,
        };

        BuildData {
            frames: vec![excalibur(), excalibur_prime(), nidus],
            mods: vec![
                vitality,
                continuity,
                primed_continuity,
                streamline,
                fleeting,
                narrow_minded,
                intensify,
                umbral_intensify,
                umbral_vitality,
                umbral_fiber,
                steel_fiber,
                energy_siphon,
                dreamers_bond,
                corrosive_projection,
                cunning_drift,
                rush,
                slash_dash,
                blade,
            ],
            arcanes: vec![crepuscular, bellicose],
            weapons: Vec::new(),
        }
    }

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "expected {b}, got {a}");
    }

    fn slot(unique: &str, rank: u8) -> Option<Slotted> {
        Some(Slotted {
            unique: unique.to_string(),
            rank,
        })
    }

    fn empty_build(frame: &str) -> Build {
        Build {
            item: frame.to_string(),
            ..Build::default()
        }
    }

    #[test]
    fn drain_rounding_no_match_and_mismatch() {
        let data = fixture();
        let continuity = data.module("continuity").unwrap();
        // Rank 5: base 2 + 5 = 7.
        assert_eq!(drain(continuity, 5, None), 7);
        // Matching halves rounded up: ceil(7 / 2) = 4.
        assert_eq!(drain(continuity, 5, Some(Polarity::Madurai)), 4);
        // Mismatch adds a quarter rounded to nearest: 7 * 1.25 = 8.75 -> 9.
        assert_eq!(drain(continuity, 5, Some(Polarity::Vazarin)), 9);

        // Odd drain 5: 5 * 1.25 = 6.25 -> 6, not 7 (rounded to nearest, not up).
        assert_eq!(drain(continuity, 3, None), 5);
        assert_eq!(drain(continuity, 3, Some(Polarity::Vazarin)), 6);
        assert_eq!(drain(continuity, 3, Some(Polarity::Madurai)), 3);

        // Drain 9: 9 * 1.25 = 11.25 -> 11.
        let streamline = data.module("streamline").unwrap();
        assert_eq!(drain(streamline, 5, None), 9);
        assert_eq!(drain(streamline, 5, Some(Polarity::Madurai)), 11);
        assert_eq!(drain(streamline, 5, Some(Polarity::Naramon)), 5);

        // Even drain matches exactly.
        let vitality = data.module("vitality").unwrap();
        assert_eq!(drain(vitality, 10, None), 12);
        assert_eq!(drain(vitality, 10, Some(Polarity::Vazarin)), 6);
    }

    #[test]
    fn drain_clamps_rank_to_max() {
        let data = fixture();
        let continuity = data.module("continuity").unwrap();
        assert_eq!(drain(continuity, 99, None), 7);
    }

    #[test]
    fn drain_universal_umbra_and_no_polarity() {
        let data = fixture();
        let continuity = data.module("continuity").unwrap();
        // Omni/Universal slot halves any normal polarity.
        assert_eq!(drain(continuity, 5, Some(Polarity::Universal)), 4);
        // A no-polarity mod pays full cost even in a polarized slot.
        let mut plain = moddef("plain", "Plain", None, 6, 0, vec![Rank::default()]);
        plain.ranks[0] = rank(&[]);
        assert_eq!(drain(&plain, 0, Some(Polarity::Madurai)), 6);

        // Umbra mod: matching Umbra halves, normal slot mismatches, Universal slot is neutral
        // (full drain, no 25% penalty).
        let umbral = data.module("umbral_intensify").unwrap();
        assert_eq!(drain(umbral, 10, Some(Polarity::Umbra)), 8);
        assert_eq!(drain(umbral, 10, None), 16);
        assert_eq!(drain(umbral, 10, Some(Polarity::Madurai)), 20);
        assert_eq!(drain(umbral, 10, Some(Polarity::Universal)), 16);

        // A normal mod in an Umbra slot is a mismatch.
        assert_eq!(drain(continuity, 5, Some(Polarity::Umbra)), 9);
    }

    #[test]
    fn aura_bonus_matching_mismatched_and_universal() {
        let data = fixture();
        let siphon = data.module("energy_siphon").unwrap();
        // Rank 5 aura: listed drain magnitude 7.
        assert_eq!(aura_bonus(siphon, 5, None), 7);
        assert_eq!(aura_bonus(siphon, 5, Some(Polarity::Naramon)), 14);
        // Mismatch: 80% rounded down, 7 * 0.8 = 5.6 -> 5.
        assert_eq!(aura_bonus(siphon, 5, Some(Polarity::Madurai)), 5);
        // Universal aura slot doubles any aura polarity.
        assert_eq!(aura_bonus(siphon, 5, Some(Polarity::Universal)), 14);

        // Drain 9 mismatch: 9 * 0.8 = 7.2 -> 7 (wiki example).
        let mut big_aura = moddef(
            "big_aura",
            "Big Aura",
            Some(Polarity::Madurai),
            -4,
            5,
            vec![Rank::default(); 6],
        );
        big_aura.aura = true;
        assert_eq!(aura_bonus(&big_aura, 5, Some(Polarity::Vazarin)), 7);
        assert_eq!(aura_bonus(&big_aura, 5, Some(Polarity::Madurai)), 18);

        // Dreamer's Bond has Universal polarity and doubles in a normal aura slot.
        let bond = data.module("dreamers_bond").unwrap();
        assert_eq!(aura_bonus(bond, 5, Some(Polarity::Madurai)), 14);
        // On Excalibur's unpolarized aura slot only the base 7 applies.
        assert_eq!(aura_bonus(bond, 5, None), 7);
    }

    #[test]
    fn capacity_reactor_aura_and_forma_override() {
        let data = fixture();

        let mut build = empty_build("excal");
        let base = capacity(&build, &data).unwrap();
        assert_eq!(base.total, 30);
        assert_eq!(base.used, 0);
        assert_eq!(base.remaining(), 30);
        assert!(base.per_slot.is_empty());

        build.reactor = true;
        assert_eq!(capacity(&build, &data).unwrap().total, 60);

        // Excalibur has no innate aura polarity: Energy Siphon adds 7. With a Naramon forma it
        // adds 14.
        build.aura = slot("energy_siphon", 5);
        build.general[1] = slot("continuity", 5); // Innate Madurai: 7 -> 4.
        let cap = capacity(&build, &data).unwrap();
        assert_eq!(cap.total, 67);
        assert_eq!(cap.used, 4);
        assert_eq!(cap.remaining(), 63);
        assert_eq!(cap.per_slot[0], (SlotId::Aura, 7));
        assert_eq!(cap.per_slot[1], (SlotId::General(1), 4));

        build.forma_general[1] = Some(Polarity::Vazarin); // Override Madurai with Vazarin.
        build.forma_aura = Some(Polarity::Naramon);
        let cap = capacity(&build, &data).unwrap();
        assert_eq!(cap.total, 74);
        assert_eq!(cap.used, 9); // 7 * 1.25 -> 9.
        assert_eq!(cap.per_slot[0], (SlotId::Aura, 14));
        assert_eq!(cap.per_slot[1], (SlotId::General(1), 9));

        // slot_polarity resolves forma over innate and missing indices to none.
        let frame = data.frame("excal").unwrap();
        assert_eq!(
            slot_polarity(&build, frame, SlotId::General(1)),
            Some(Polarity::Vazarin)
        );
        assert_eq!(
            slot_polarity(&build, frame, SlotId::General(0)),
            Some(Polarity::Vazarin)
        );
        assert_eq!(slot_polarity(&build, frame, SlotId::General(2)), None);
        assert_eq!(slot_polarity(&build, frame, SlotId::General(8)), None);
        assert_eq!(
            slot_polarity(&build, frame, SlotId::Aura),
            Some(Polarity::Naramon)
        );

        let prime = data.frame("excal_prime").unwrap();
        let plain = empty_build("excal_prime");
        assert_eq!(
            slot_polarity(&plain, prime, SlotId::Aura),
            Some(Polarity::Madurai)
        );
    }

    #[test]
    fn full_build_over_capacity() {
        let data = fixture();
        let mut build = empty_build("excal");
        // Excalibur, no reactor: 30 base. Eight mods plus an aura easily exceed 30.
        build.aura = slot("energy_siphon", 5); // No aura polarity: +7 -> total 37.
        build.general = [
            slot("continuity", 5),         // Madurai in Vazarin slot 0: 7 -> 9
            slot("primed_continuity", 10), // Madurai in Madurai slot 1: 14 -> 7
            slot("streamline", 5),         // Naramon, no polarity: 9
            slot("fleeting", 5),           // Naramon, no polarity: 11
            slot("narrow_minded", 10),     // Vazarin, no polarity: 16
            slot("intensify", 5),          // Madurai, no polarity: 11
            slot("vitality", 10),          // Vazarin, no polarity: 12
            slot("umbral_fiber", 10),      // Umbra, no polarity: 16
        ];
        let cap = capacity(&build, &data).unwrap();
        assert_eq!(cap.total, 37);
        assert_eq!(cap.used, 9 + 7 + 9 + 11 + 16 + 11 + 12 + 16);
        assert_eq!(cap.remaining(), 37 - cap.used);
        assert!(cap.remaining() < 0);

        let issues = issues(&build, &data);
        assert!(issues.contains(&Issue::OverCapacity(-cap.remaining())));
        // primed_continuity and continuity conflict, so the later slot is a duplicate.
        assert!(issues.contains(&Issue::Duplicate(SlotId::General(1))));
    }

    #[test]
    fn efficiency_cap_and_negative_duration_range() {
        let data = fixture();
        let mut build = empty_build("excal");
        build.general[0] = slot("streamline", 5); // +30%
        build.general[1] = slot("fleeting", 5); // +60%, -60% duration
        build.general[2] = slot("narrow_minded", 10); // +99% duration, -66% range
        let stats = stats(&build, &data).unwrap();
        // 1 + 0.30 + 0.60 = 1.90, capped at 175%.
        approx(stats.efficiency, 1.75);
        // 1 - 0.60 + 0.99 = 1.39.
        approx(stats.duration, 1.39);
        // 1 - 0.66 = 0.34.
        approx(stats.range, 0.34);
        approx(stats.strength, 1.0);
        approx(stats.casting_speed, 1.0);
    }

    #[test]
    fn duplicate_and_variant_duplicates() {
        let data = fixture();
        let mut build = empty_build("excal");
        build.general[0] = slot("continuity", 5);
        build.general[1] = slot("continuity", 0);
        let found = issues(&build, &data);
        assert!(found.contains(&Issue::Duplicate(SlotId::General(1))));
        assert!(!found.contains(&Issue::Duplicate(SlotId::General(0))));

        let mut build = empty_build("excal");
        build.general[0] = slot("continuity", 5);
        build.general[1] = slot("primed_continuity", 10);
        let found = issues(&build, &data);
        assert!(found.contains(&Issue::Duplicate(SlotId::General(1))));

        // Umbral Fiber conflicts with Steel Fiber even though the card names differ.
        let mut build = empty_build("excal");
        build.general[0] = slot("steel_fiber", 10);
        build.general[1] = slot("umbral_fiber", 10);
        let found = issues(&build, &data);
        assert!(found.contains(&Issue::Duplicate(SlotId::General(1))));

        // Umbral Intensify conflicts with normal Intensify.
        let mut build = empty_build("excal");
        build.general[0] = slot("intensify", 5);
        build.general[1] = slot("umbral_intensify", 10);
        let found = issues(&build, &data);
        assert!(found.contains(&Issue::Duplicate(SlotId::General(1))));
    }

    #[test]
    fn augment_restrictions_and_frame_variants() {
        let data = fixture();
        let found = issues(&empty_build("excal"), &data);
        assert!(found.is_empty());

        // Augment for Excalibur is valid on Excalibur Prime.
        let mut build = empty_build("excal_prime");
        build.general[0] = slot("slash_dash", 3);
        assert!(issues(&build, &data).is_empty());

        // Excalibur Umbra is also valid.
        let mut data_umbra = fixture();
        let mut umbra = excalibur();
        umbra.unique = "excal_umbra".to_string();
        umbra.name = "Excalibur Umbra".to_string();
        data_umbra.frames.push(umbra);
        let mut build = empty_build("excal_umbra");
        build.general[0] = slot("slash_dash", 3);
        assert!(issues(&build, &data_umbra).is_empty());

        // On a different frame it is rejected.
        let mut other = excalibur();
        other.unique = "mag".to_string();
        other.name = "Mag".to_string();
        data_umbra.frames.push(other);
        let mut build = empty_build("mag");
        build.general[0] = slot("slash_dash", 3);
        let found = issues(&build, &data_umbra);
        assert_eq!(found, vec![Issue::NotForFrame(SlotId::General(0))]);

        // Unknown frame short-circuits.
        assert_eq!(
            issues(&empty_build("nope"), &data),
            vec![Issue::UnknownFrame]
        );
        assert!(capacity(&empty_build("nope"), &data).is_none());
        assert!(stats(&empty_build("nope"), &data).is_none());
    }

    #[test]
    fn wrong_slot_and_rank_issues() {
        let data = fixture();

        // Non-aura in the aura slot.
        let mut build = empty_build("excal");
        build.aura = slot("continuity", 5);
        assert!(issues(&build, &data).contains(&Issue::WrongSlot(SlotId::Aura)));

        // Aura outside the aura slot.
        let mut build = empty_build("excal");
        build.general[0] = slot("energy_siphon", 5);
        assert!(issues(&build, &data).contains(&Issue::WrongSlot(SlotId::General(0))));

        // Non-exilus mod in the exilus slot.
        let mut build = empty_build("excal");
        build.exilus = slot("continuity", 5);
        assert!(issues(&build, &data).contains(&Issue::WrongSlot(SlotId::Exilus)));

        // Exilus mod in a general slot is legal.
        let mut build = empty_build("excal");
        build.exilus = slot("cunning_drift", 5);
        build.general[0] = slot("rush", 5);
        assert!(issues(&build, &data).is_empty());

        // Rank above max_rank.
        let mut build = empty_build("excal");
        build.general[0] = slot("continuity", 7);
        assert!(issues(&build, &data).contains(&Issue::RankTooHigh(SlotId::General(0))));

        // Unknown mod.
        let mut build = empty_build("excal");
        build.general[0] = slot("ghost", 0);
        let found = issues(&build, &data);
        assert_eq!(found, vec![Issue::UnknownMod(SlotId::General(0))]);
    }

    #[test]
    fn rank_too_high_clamps_stats() {
        let data = fixture();
        let mut build = empty_build("excal");
        build.general[0] = slot("intensify", 99);
        // Intensify's max rank is 5 (+30%), so rank 99 contributes only +30%.
        approx(stats(&build, &data).unwrap().strength, 1.30);
    }

    #[test]
    fn wiki_excalibur_rank_30_and_vitality() {
        let data = fixture();
        // Excalibur at rank 0 from WFCD: 270 health, 270 shield, 100 energy, 240 armor.
        // At rank 30: 370 health, 370 shield, 150 energy (Warframes#Leveling_Up); the Update 34
        // patch notes give the same 370 health and 740 with max Vitality (+100%).
        let base = stats(&empty_build("excal"), &data).unwrap();
        approx(base.health, 370.0);
        approx(base.shield, 370.0);
        approx(base.energy, 150.0);
        approx(base.armor, 240.0);
        approx(base.sprint, 1.0);
        approx(base.strength, 1.0);
        approx(base.duration, 1.0);
        approx(base.range, 1.0);
        approx(base.efficiency, 1.0);
        approx(base.casting_speed, 1.0);

        let mut build = empty_build("excal");
        build.general[0] = slot("vitality", 10); // +100% health, Vazarin matches slot 0.
        build.general[1] = slot("intensify", 5); // +30% strength.
        build.exilus = slot("cunning_drift", 5); // +15% range.
        let with_mods = stats(&build, &data).unwrap();
        approx(with_mods.health, 740.0);
        approx(with_mods.shield, 370.0);
        approx(with_mods.strength, 1.30);
        approx(with_mods.range, 1.15);
    }

    #[test]
    fn umbra_set_bonus() {
        let data = fixture();

        // One Umbra mod: no set bonus, +44% strength.
        let mut build = empty_build("excal");
        build.general[0] = slot("umbral_intensify", 10);
        let one = stats(&build, &data).unwrap();
        approx(one.strength, 1.44);
        approx(one.health, 370.0);

        // Two Umbra mods: Intensify 44% * 1.25 = 55%, Vitality 100% * 1.30 = 130%.
        build.general[1] = slot("umbral_vitality", 10);
        let two = stats(&build, &data).unwrap();
        approx(two.strength, 1.55);
        approx(two.health, 370.0 * 2.30);

        // Three Umbra mods: Intensify 44% * 1.75 = 77%, Vitality/Fiber 100% * 1.80 = 180%.
        build.general[2] = slot("umbral_fiber", 10);
        let three = stats(&build, &data).unwrap();
        approx(three.strength, 1.77);
        approx(three.health, 370.0 * 2.80);
        approx(three.armor, 240.0 * 2.80);
    }

    #[test]
    fn rank_up_exceptions() {
        let data = fixture();
        // Nidus: rank-0 675 health, 0 shield, 350 armor, 100 energy; +100 health, +0 shield,
        // +100 armor, +50 energy and +15% Ability Strength at rank 30.
        let nidus = stats(&empty_build("nidus"), &data).unwrap();
        approx(nidus.health, 775.0);
        approx(nidus.shield, 0.0);
        approx(nidus.armor, 450.0);
        approx(nidus.energy, 150.0);
        approx(nidus.strength, 1.15);
    }

    #[test]
    fn arcane_stats_strength_flat_armor_and_bellicose() {
        let data = fixture();
        let mut build = empty_build("excal");
        let base_capacity = capacity(&build, &data).unwrap();
        // Crepuscular is conditional ("While invisible"): the Arsenal leaves it out, the
        // conditional view counts it, with its flat armor too.
        build.arcanes[0] = slot("crepuscular", 5);
        let found = stats(&build, &data).unwrap();
        approx(found.strength, 1.0);
        approx(found.armor, 240.0);
        let found = stats_with(&build, &data, true).unwrap();
        approx(found.strength, 1.30);
        approx(found.armor, 240.0 + 900.0);
        approx(found.health, 370.0);
        // Arcanes cost no capacity.
        assert_eq!(capacity(&build, &data).unwrap(), base_capacity);

        // Rank clamps to max_rank, and the same arcane in both slots counts once.
        let mut duplicate = empty_build("excal");
        duplicate.arcanes = [slot("crepuscular", 99), slot("crepuscular", 5)];
        let found = stats_with(&duplicate, &data, true).unwrap();
        approx(found.strength, 1.30);
        approx(found.armor, 1140.0);

        // Bellicose scales from the final max health in whole steps: 740 -> 2 steps = +12%.
        let mut build = empty_build("excal");
        build.general[0] = slot("vitality", 10);
        build.arcanes[1] = slot("bellicose", 5);
        let found = stats(&build, &data).unwrap();
        approx(found.health, 740.0);
        approx(found.strength, 1.12);

        // Unmodded Excalibur: 370 -> 1 step = +6%.
        let mut build = empty_build("excal");
        build.arcanes[1] = slot("bellicose", 5);
        approx(stats(&build, &data).unwrap().strength, 1.06);

        // Cap: 5000 base health + 100 at rank 30 = 5100 -> 122%, capped at 72%.
        let mut data = fixture();
        let mut colossal = excalibur();
        colossal.unique = "colossal".to_string();
        colossal.name = "Colossal".to_string();
        colossal.health = 5000.0;
        data.frames.push(colossal);
        let mut build = empty_build("colossal");
        build.arcanes[0] = slot("bellicose", 5);
        let found = stats(&build, &data).unwrap();
        approx(found.health, 5100.0);
        approx(found.strength, 1.72);
    }
}
