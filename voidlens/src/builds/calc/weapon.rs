//! A weapon's numbers after its mods: damage per type, crit, status, fire rate, magazine, and the
//! average hit and damage per second they add up to.
//!
//! Formulas follow the WARFRAME Wiki:
//! * Damage: base damage mods add to one `B` multiplier over the weapon's base damage; physical
//!   mods multiply only their own type after `B`; elemental mods add their listed percentage of
//!   the modded base total (<https://wiki.warframe.com/w/Damage#Modding>).
//! * Element order: primary elements combine following the mod layout hierarchy from top-left to
//!   bottom-right, with the weapon's innate elements last
//!   (<https://wiki.warframe.com/w/Damage#Elemental_Damage>). This module visits the exilus slot
//!   first, then general slots 0-7, each mod's stat lines in card order, and appends the
//!   weapon's innate primary elements last. Same-element entries stack at their first position,
//!   and distinct primary elements pair up in that order via [`DamageType::combine`]. No
//!   current weapon exilus mod adds elemental damage, so in practice the hierarchy is the
//!   general slots 0-7 in order, then the innate elements.
//! * Crit chance, crit damage, multishot, status chance, fire rate, magazine and reload use the
//!   wiki's additive formulas (<https://wiki.warframe.com/w/Critical_Hit>,
//!   <https://wiki.warframe.com/w/Multishot>, <https://wiki.warframe.com/w/Status_Chance>). A
//!   line marked `(x2 for Bows)` doubles its value on a weapon of class `Bow`; a
//!   `(x2 for Heavy Attacks)` marker is stripped because heavy attacks are not modelled, so the
//!   listed percentage still applies to normal attacks.
//! * Average hit, burst DPS and sustained DPS follow
//!   <https://wiki.warframe.com/w/Damage/Calculation#Average_Shot/Hit> and the sections after
//!   it. A `Charge` trigger fires at `1 / (charge_time / max(0.1, 1 + fire_rate_bonus) + 1 /
//!   fire_rate)` when the charge time is known: fire rate bonuses shorten the charge
//!   (<https://wiki.warframe.com/w/Fire_Rate>).
//!
//! Mod effects are parsed here from each rank's English stat lines (`Rank::text`), not from the
//! warframe oracle in `data.rs`. `+N% Base Damage` is an alias for `+N% Damage`. Conditional
//! lines (`On Kill:`, `On Headshot`, `when Aiming`, stacks, durations) are ignored for the
//! numbers and returned in [`WeaponStats::conditional`] for the UI to list; a line ending in `:`
//! makes every following line of that mod rank conditional too. Computed values are clamped
//! non-negative (fire rate keeps a small positive floor) and never NaN or infinite.

use crate::builds::{Build, BuildData, Category, DamageType, Slotted};

/// A weapon's arsenal numbers after mods.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeaponStats {
    /// Damage per projectile by type, after mods and element combination.
    pub damage: Vec<(DamageType, f32)>,
    pub multishot: f32,
    pub crit_chance: f32,
    pub crit_mult: f32,
    pub status_chance: f32,
    pub fire_rate: f32,
    pub magazine: Option<u32>,
    pub reload: Option<f32>,
    /// Average damage of one trigger pull or swing, crits included.
    pub average_hit: f32,
    /// Damage per second while firing, without reloads.
    pub burst_dps: f32,
    /// Damage per second including reloads.
    pub sustained_dps: f32,
    /// Approximate status procs per second: status chance times multishot times fire rate.
    pub status_per_second: f32,
    /// Mod stat lines left out because they need a condition, in slot order.
    pub conditional: Vec<String>,
}

/// Strips the export's markup tags (such as `<DT_FIRE_COLOR>`) from a stat line.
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

/// A stat named by a plain `+N% ...` / `-N% ...` mod line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineStat {
    Damage,
    MeleeDamage,
    Physical(DamageType),
    /// A non-physical damage type; primary elements combine, combined ones add directly.
    Element(DamageType),
    Multishot,
    CriticalChance,
    CriticalDamage,
    StatusChance,
    FireRate,
    AttackSpeed,
    MagazineCapacity,
    ReloadSpeed,
}

/// One parsed mod stat line: its stat, signed fraction (`+15%` = `0.15`) and bow marker.
struct ParsedLine {
    stat: LineStat,
    value: f32,
    bow_doubles: bool,
}

fn damage_type_named(name: &str) -> Option<DamageType> {
    DamageType::ALL
        .into_iter()
        .find(|damage| damage.english() == name)
}

/// Whether `part` is a valid comma-grouped integer: no comma accepts any digit count, with
/// commas the first group is 1-3 digits and every following group is exactly 3.
fn valid_integer_digits(part: &str) -> bool {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit() || b == b',') {
        return false;
    }
    if !part.contains(',') {
        return true;
    }
    let mut groups = part.split(',');
    let first = groups.next().unwrap_or("");
    if first.is_empty() || first.len() > 3 {
        return false;
    }
    groups.all(|group| group.len() == 3)
}

/// Reads the number before `%`: a comma followed by exactly 1-2 digits is a decimal separator
/// (`12,5` -> `12.5`); otherwise commas must group thousands (`1,234` -> `1234`). Malformed
/// grouping such as `1,,234` and non-finite values are rejected.
fn parse_percent_number(digits: &str) -> Option<f32> {
    if digits.is_empty()
        || !digits
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b',')
    {
        return None;
    }
    let normalized = if digits.contains('.') {
        let (whole, fraction) = digits.split_once('.')?;
        if fraction.is_empty()
            || fraction.contains('.')
            || !fraction.bytes().all(|b| b.is_ascii_digit())
            || !valid_integer_digits(whole)
        {
            return None;
        }
        format!("{}.{}", whole.replace(',', ""), fraction)
    } else {
        match digits.rsplit_once(',') {
            Some((before, after))
                if (1..=2).contains(&after.len())
                    && after.bytes().all(|b| b.is_ascii_digit())
                    && valid_integer_digits(before) =>
            {
                format!("{}.{}", before.replace(',', ""), after)
            }
            _ => {
                if !valid_integer_digits(digits) {
                    return None;
                }
                digits.replace(',', "")
            }
        }
    };
    let value: f32 = normalized.parse().ok()?;
    value.is_finite().then_some(value)
}

/// Parses a plain `+N% Stat` line, accepting `(x2 for Bows)` and stripping
/// `(x2 for Heavy Attacks)` since heavy attacks are not modelled.
///
/// Anything with a condition prefix, trailing clause (`per Status Type`, `stacks with Combo
/// Multiplier`, `for Slide Attack`, `Damage to Grineer`) or an uncomputed stat (`Accuracy`,
/// `Zoom`, `Blast Range`) returns `None`, so it is never applied to the numbers.
fn parse_line(line: &str) -> Option<ParsedLine> {
    let line = line.trim();
    let (negative, signed) = match *line.as_bytes().first()? {
        b'+' => (false, &line[1..]),
        b'-' => (true, &line[1..]),
        _ => return None,
    };
    let percent = signed.find('%')?;
    let magnitude = parse_percent_number(&signed[..percent])?;
    let value = if negative { -magnitude } else { magnitude } / 100.0;

    let rest = signed[percent + 1..].strip_prefix(' ')?;
    let (rest, bow_doubles) = match rest.strip_suffix(" (x2 for Bows)") {
        Some(stripped) => (stripped, true),
        None => (rest, false),
    };
    let phrase = rest.strip_suffix(" (x2 for Heavy Attacks)").unwrap_or(rest);
    let stat = match phrase {
        "Damage" | "Base Damage" => LineStat::Damage,
        "Melee Damage" => LineStat::MeleeDamage,
        "Multishot" => LineStat::Multishot,
        "Critical Chance" => LineStat::CriticalChance,
        "Critical Damage" => LineStat::CriticalDamage,
        "Status Chance" => LineStat::StatusChance,
        "Fire Rate" => LineStat::FireRate,
        "Attack Speed" => LineStat::AttackSpeed,
        "Magazine Capacity" => LineStat::MagazineCapacity,
        "Reload Speed" => LineStat::ReloadSpeed,
        name => {
            let damage = damage_type_named(name)?;
            if damage.is_physical() {
                LineStat::Physical(damage)
            } else {
                LineStat::Element(damage)
            }
        }
    };
    Some(ParsedLine {
        stat,
        value,
        bow_doubles,
    })
}

/// Whether a line that did not parse as a plain stat needs a condition, so the UI lists it.
fn is_conditional(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const PREFIXES: [&str; 7] = [
        "on ", "while ", "when ", "after ", "upon ", "during ", "for ",
    ];
    if PREFIXES.iter().any(|prefix| lower.starts_with(prefix)) {
        return true;
    }
    const MARKERS: [&str; 24] = [
        "on kill",
        "on melee kill",
        "on headshot",
        "on weak point",
        "on hit",
        "on critical",
        "on status",
        "on reload",
        "on slam",
        "on slide",
        "on ability",
        "on finisher",
        "when aiming",
        "while aiming",
        "when holstered",
        "while holstered",
        "when equipped",
        "while airborne",
        "while blocking",
        "stacks",
        "stack up",
        "per ",
        "each ",
        " for ",
    ];
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// Clamps a computed value to a finite non-negative number: NaN becomes 0 and infinity is
/// capped at `f32::MAX`.
fn non_negative(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, f32::MAX)
    }
}

/// A `1 + sum` multiplier factor clamped to a finite non-negative value.
fn factor(bonus: f32) -> f32 {
    non_negative(1.0 + bonus)
}

/// Minimum divisor/multiplier used when a fire-rate or reload-speed factor is zero or negative.
const MIN_SPEED_FACTOR: f32 = 0.01;

/// A `1 + sum` fire-rate or reload-speed factor.
///
/// A factor at or below zero (a -100% or worse penalty) would stop firing or reloading
/// entirely, or flip the sign, so the factor never drops below that of a -99% penalty. The
/// floor is continuous: a worse penalty never makes the weapon faster.
fn speed_factor(bonus: f32) -> f32 {
    let value = 1.0 + bonus;
    if value.is_nan() || value <= MIN_SPEED_FACTOR {
        MIN_SPEED_FACTOR
    } else if value.is_infinite() {
        f32::MAX
    } else {
        value
    }
}

/// Adds damage of one type to an ordered list, merging with an existing entry of the same type.
fn add_damage(list: &mut Vec<(DamageType, f32)>, damage_type: DamageType, amount: f32) {
    if let Some(entry) = list.iter_mut().find(|(ty, _)| *ty == damage_type) {
        entry.1 += amount;
    } else {
        list.push((damage_type, amount));
    }
}

/// Sums the build's mods into additive bonuses and an ordered list of primary elements.
#[derive(Default)]
struct Totals {
    base_bonus: f32,
    /// Impact, Puncture, Slash in that order.
    physical_bonus: [f32; 3],
    /// Primary elements from mods in slot and line order, in pre-`(1 + B)` damage units.
    primary: Vec<(DamageType, f32)>,
    /// Combined and special elements (Viral, Magnetic, Void...) in pre-`(1 + B)` damage units.
    direct: Vec<(DamageType, f32)>,
    multishot_bonus: f32,
    crit_chance_bonus: f32,
    crit_damage_bonus: f32,
    status_bonus: f32,
    fire_rate_bonus: f32,
    magazine_bonus: f32,
    reload_bonus: f32,
    conditional: Vec<String>,
}

impl Totals {
    fn apply(&mut self, parsed: ParsedLine, category: Category, bow: bool, base_total: f32) {
        let mut value = parsed.value;
        if parsed.bow_doubles && bow {
            value *= 2.0;
        }
        match parsed.stat {
            LineStat::Damage if category != Category::Melee => self.base_bonus += value,
            LineStat::MeleeDamage if category == Category::Melee => self.base_bonus += value,
            LineStat::Physical(damage_type) => {
                let index = match damage_type {
                    DamageType::Impact => 0,
                    DamageType::Puncture => 1,
                    DamageType::Slash => 2,
                    _ => return,
                };
                self.physical_bonus[index] += value;
            }
            LineStat::Element(damage_type) => {
                let amount = value * base_total;
                if damage_type.is_primary_element() {
                    self.primary.push((damage_type, amount));
                } else {
                    add_damage(&mut self.direct, damage_type, amount);
                }
            }
            LineStat::Multishot => self.multishot_bonus += value,
            LineStat::CriticalChance => self.crit_chance_bonus += value,
            LineStat::CriticalDamage => self.crit_damage_bonus += value,
            LineStat::StatusChance => self.status_bonus += value,
            LineStat::FireRate if category != Category::Melee => self.fire_rate_bonus += value,
            LineStat::AttackSpeed if category == Category::Melee => self.fire_rate_bonus += value,
            LineStat::MagazineCapacity => self.magazine_bonus += value,
            LineStat::ReloadSpeed => self.reload_bonus += value,
            _ => {}
        }
    }
}

/// Groups primary element entries by type at the first position each type appears, nets the
/// contributions of each type and drops any whose net is zero or negative so a cancelled
/// element does not take part in combinations.
///
/// A net within f32 noise of zero (`+60% +30% -90%` leaving `6e-8`) counts as cancelled: the
/// threshold is relative to the largest contribution of that type.
fn group_primary(entries: &[(DamageType, f32)]) -> Vec<(DamageType, f32)> {
    // (type, net, largest single contribution)
    let mut grouped: Vec<(DamageType, f32, f32)> = Vec::new();
    for &(damage_type, amount) in entries {
        if let Some(entry) = grouped.iter_mut().find(|(ty, _, _)| *ty == damage_type) {
            entry.1 += amount;
            entry.2 = entry.2.max(amount.abs());
        } else {
            grouped.push((damage_type, amount, amount.abs()));
        }
    }
    grouped
        .into_iter()
        .filter(|(_, net, largest)| *net > largest * 1e-4)
        .map(|(damage_type, net, _)| (damage_type, net))
        .collect()
}

/// The weapon's occupied stat-bearing slots in elemental hierarchy order: exilus, then general.
fn stat_slots(build: &Build) -> impl Iterator<Item = &Slotted> + '_ {
    build.exilus.iter().chain(build.general.iter().flatten())
}

fn physical_bonus(totals: &Totals, damage_type: DamageType) -> f32 {
    match damage_type {
        DamageType::Impact => totals.physical_bonus[0],
        DamageType::Puncture => totals.physical_bonus[1],
        DamageType::Slash => totals.physical_bonus[2],
        _ => 0.0,
    }
}

/// The weapon's numbers for a build, or `None` when it is not a known weapon.
///
/// Stance mods add capacity but do not change the weapon's stats, so they are not read here.
/// Ranks are clamped to each mod's `max_rank`; unknown mods and missing ranks are skipped.
pub fn weapon_stats(build: &Build, data: &BuildData) -> Option<WeaponStats> {
    let weapon = data.weapon(&build.item)?;
    let base = &weapon.base;
    let base_total = base.total_damage();
    let bow = weapon.class.eq_ignore_ascii_case("Bow");

    let mut totals = Totals::default();
    for slotted in stat_slots(build) {
        let Some(module) = data.module(&slotted.unique) else {
            continue;
        };
        let rank = slotted.rank.min(module.max_rank) as usize;
        let Some(rank_def) = module.ranks.get(rank) else {
            continue;
        };
        let mut conditional_block = false;
        for raw in &rank_def.text {
            let normalized = raw.replace("\\n", "\n");
            for part in normalized.split('\n') {
                let line = strip_markup(part);
                if line.is_empty() {
                    continue;
                }
                if conditional_block {
                    totals.conditional.push(line);
                    continue;
                }
                if let Some(parsed) = parse_line(&line) {
                    totals.apply(parsed, weapon.category, bow, base_total);
                } else if line.ends_with(':') {
                    totals.conditional.push(line);
                    conditional_block = true;
                } else if is_conditional(&line) {
                    totals.conditional.push(line);
                }
            }
        }
    }

    let base_factor = factor(totals.base_bonus);

    // Primary elements combine in hierarchy order (mods first, innate elements last).
    let mut primary_entries = totals.primary.clone();
    for &(damage_type, value) in &base.damage {
        if damage_type.is_primary_element() {
            primary_entries.push((damage_type, value));
        }
    }
    let grouped = group_primary(&primary_entries);
    let mut combined: Vec<(DamageType, f32)> = Vec::new();
    let mut index = 0;
    while index < grouped.len() {
        if index + 1 < grouped.len() {
            let (first, first_amount) = grouped[index];
            let (second, second_amount) = grouped[index + 1];
            match DamageType::combine(first, second) {
                Some(element) => add_damage(
                    &mut combined,
                    element,
                    (first_amount + second_amount) * base_factor,
                ),
                None => {
                    add_damage(&mut combined, first, first_amount * base_factor);
                    add_damage(&mut combined, second, second_amount * base_factor);
                }
            }
            index += 2;
        } else {
            let (first, first_amount) = grouped[index];
            add_damage(&mut combined, first, first_amount * base_factor);
            index += 1;
        }
    }

    let mut damage: Vec<(DamageType, f32)> = Vec::new();
    for &(damage_type, value) in &base.damage {
        if damage_type.is_physical() {
            let bonus = physical_bonus(&totals, damage_type);
            add_damage(
                &mut damage,
                damage_type,
                value * base_factor * factor(bonus),
            );
        } else if !damage_type.is_primary_element() {
            add_damage(&mut damage, damage_type, value * base_factor);
        }
    }
    for (damage_type, value) in combined {
        add_damage(&mut damage, damage_type, value);
    }
    for &(damage_type, value) in &totals.direct {
        add_damage(&mut damage, damage_type, value * base_factor);
    }

    for (_, value) in &mut damage {
        *value = non_negative(*value);
    }

    let base_multishot = if base.multishot == 0.0 {
        1.0
    } else {
        base.multishot
    };
    let multishot = non_negative(base_multishot * factor(totals.multishot_bonus));
    let crit_chance = non_negative(base.crit_chance * factor(totals.crit_chance_bonus));
    let crit_mult = non_negative(base.crit_mult * factor(totals.crit_damage_bonus));
    let status_chance = non_negative(base.status_chance * factor(totals.status_bonus));
    let fire_rate = non_negative(base.fire_rate * speed_factor(totals.fire_rate_bonus));
    let magazine = weapon.magazine.map(|base_magazine| {
        let scaled = base_magazine as f64 * factor(totals.magazine_bonus) as f64;
        // f32 percentages leave 19.999998 for 20 or 324.99998 for 325: round to a thousandth
        // first, so the floor only drops real fractions like 6.5.
        let rounded = ((scaled * 1000.0).round() / 1000.0).floor();
        if !rounded.is_finite() || rounded <= 0.0 {
            0
        } else {
            rounded.min(u32::MAX as f64) as u32
        }
    });
    let reload = weapon
        .reload
        .map(|base_reload| non_negative(base_reload / speed_factor(totals.reload_bonus)));

    let effective_fire_rate = if weapon.trigger.eq_ignore_ascii_case("charge") {
        match base.charge_time {
            Some(charge_time) if charge_time > 0.0 && fire_rate > 0.0 => {
                let charge = charge_time / (1.0 + totals.fire_rate_bonus).max(0.1);
                non_negative(1.0 / (charge + 1.0 / fire_rate))
            }
            _ => fire_rate,
        }
    } else {
        fire_rate
    };

    let total: f32 = damage.iter().map(|(_, value)| value).sum();
    let crit_factor = non_negative(1.0 + crit_chance * (crit_mult - 1.0));
    let average_hit = non_negative(total * multishot * crit_factor);
    let burst_dps = non_negative(average_hit * effective_fire_rate);
    let sustained_dps = match (weapon.category, magazine, reload) {
        (Category::Melee, _, _) => burst_dps,
        (_, Some(0), _) => 0.0,
        (_, Some(magazine), Some(reload)) if effective_fire_rate > 0.0 => {
            let firing = magazine as f32 / effective_fire_rate;
            let cycle = firing + reload;
            if cycle > 0.0 && cycle.is_finite() {
                non_negative(burst_dps * firing / cycle)
            } else {
                0.0
            }
        }
        _ => burst_dps,
    };
    let status_per_second = non_negative(status_chance * multishot * effective_fire_rate);

    Some(WeaponStats {
        damage,
        multishot,
        crit_chance,
        crit_mult,
        status_chance,
        fire_rate,
        magazine,
        reload,
        average_hit,
        burst_dps,
        sustained_dps,
        status_per_second,
        conditional: totals.conditional,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::{Attack, ModDef, Polarity, Rank, SlotId, WeaponDef};

    fn approx(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "expected {expected}, got {actual}"
        );
    }

    fn number(value: f32) -> String {
        if (value - value.round()).abs() < 1e-6 {
            format!("{}", value.round() as i64)
        } else {
            format!("{value}")
        }
    }

    fn mod_base(unique: &str, max_rank: u8, ranks: Vec<Rank>) -> ModDef {
        ModDef {
            unique: unique.to_string(),
            name: unique.to_string(),
            polarity: Some(Polarity::Madurai),
            base_drain: 4,
            max_rank,
            rarity: "Rare".to_string(),
            aura: false,
            exilus: false,
            only_for: None,
            set: None,
            kind: "Primary Mod".to_string(),
            compat: "Rifle".to_string(),
            ranks,
            image: None,
        }
    }

    fn text_rank(lines: &[&str]) -> Rank {
        Rank {
            effects: Vec::new(),
            text: lines.iter().map(|line| line.to_string()).collect(),
        }
    }

    /// A mod whose value grows linearly from `step` at rank 0 to `step * (max_rank + 1)`.
    fn linear_mod(unique: &str, max_rank: u8, template: &str, step: f32) -> ModDef {
        let ranks = (0..=max_rank)
            .map(|rank| {
                let line = template.replace("{v}", &number(step * (rank as f32 + 1.0)));
                Rank {
                    effects: Vec::new(),
                    text: vec![line],
                }
            })
            .collect();
        mod_base(unique, max_rank, ranks)
    }

    /// A mod with the same lines at every rank.
    fn lines_mod(unique: &str, max_rank: u8, lines: &[&str]) -> ModDef {
        let ranks = (0..=max_rank).map(|_| text_rank(lines)).collect();
        mod_base(unique, max_rank, ranks)
    }

    fn attack(
        damage: &[(DamageType, f32)],
        crit_chance: f32,
        crit_mult: f32,
        status_chance: f32,
        fire_rate: f32,
        multishot: f32,
    ) -> Attack {
        Attack {
            name: String::new(),
            damage: damage.iter().map(|(ty, value)| (*ty, *value)).collect(),
            crit_chance,
            crit_mult,
            status_chance,
            fire_rate,
            multishot,
            charge_time: None,
        }
    }

    fn weapon(unique: &str, category: Category, class: &str, base: Attack) -> WeaponDef {
        WeaponDef {
            unique: unique.to_string(),
            name: unique.to_string(),
            category,
            class: class.to_string(),
            stance_classes: Vec::new(),
            polarities: Vec::new(),
            exilus: None,
            stance: None,
            mastery: 0,
            base,
            attacks: Vec::new(),
            magazine: None,
            reload: None,
            trigger: "Auto".to_string(),
            range: None,
            image: None,
        }
    }

    fn put(build: &mut Build, slot: SlotId, unique: &str, rank: u8) {
        *build.slot_mut(slot).unwrap() = Some(Slotted {
            unique: unique.to_string(),
            rank,
        });
    }

    fn slot(unique: &str, rank: u8) -> Option<Slotted> {
        Some(Slotted {
            unique: unique.to_string(),
            rank,
        })
    }

    fn data_with(weapons: Vec<WeaponDef>, mods: Vec<ModDef>) -> BuildData {
        BuildData {
            frames: Vec::new(),
            mods,
            arcanes: Vec::new(),
            weapons,
        }
    }

    fn damage_of(stats: &WeaponStats, damage_type: DamageType) -> f32 {
        stats
            .damage
            .iter()
            .find(|(ty, _)| *ty == damage_type)
            .map(|(_, value)| *value)
            .unwrap_or(0.0)
    }

    fn has_damage(stats: &WeaponStats, damage_type: DamageType) -> bool {
        stats.damage.iter().any(|(ty, _)| *ty == damage_type)
    }

    /// Braton-like rifle: 10 Impact, 10 Puncture, 20 Slash (40 total), 10% crit x2, 5% status,
    /// 8 rounds/s, 30 magazine, 2s reload. With Serration 165%, Split Chamber 90%, Point Strike
    /// 150%, Vital Sense 120%, Infected Clip 90% Toxin and Hellfire 90% Heat:
    /// - B = 1.65, base factor 2.65 -> Impact 26.5, Puncture 26.5, Slash 53.
    /// - Toxin 90% then Heat 90% combine to Gas 180% of 40 * 2.65 = 190.8.
    /// - Total per projectile 296.8; multishot 1.9; crit chance 0.10 * 2.5 = 0.25;
    ///   crit mult 2.0 * 2.2 = 4.4; average hit 296.8 * 1.9 * (1 + 0.25 * 3.4) = 1043.252.
    #[test]
    fn braton_like_crit_multishot_and_gas() {
        let base = attack(
            &[
                (DamageType::Impact, 10.0),
                (DamageType::Puncture, 10.0),
                (DamageType::Slash, 20.0),
            ],
            0.10,
            2.0,
            0.05,
            8.0,
            1.0,
        );
        let mut braton = weapon("braton", Category::Primary, "Rifle", base);
        braton.magazine = Some(30);
        braton.reload = Some(2.0);
        let data = data_with(
            vec![braton],
            vec![
                linear_mod("serration", 10, "+{v}% Damage", 15.0),
                linear_mod("split_chamber", 5, "+{v}% Multishot", 15.0),
                linear_mod("point_strike", 5, "+{v}% Critical Chance", 25.0),
                linear_mod("vital_sense", 5, "+{v}% Critical Damage", 20.0),
                linear_mod("infected_clip", 5, "+{v}% Toxin", 15.0),
                linear_mod("hellfire", 5, "+{v}% Heat", 15.0),
            ],
        );
        let mut build = Build::new(Category::Primary, "braton");
        put(&mut build, SlotId::General(0), "serration", 10);
        put(&mut build, SlotId::General(1), "split_chamber", 5);
        put(&mut build, SlotId::General(2), "point_strike", 5);
        put(&mut build, SlotId::General(3), "vital_sense", 5);
        put(&mut build, SlotId::General(4), "infected_clip", 5);
        put(&mut build, SlotId::General(5), "hellfire", 5);

        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Impact), 26.5);
        approx(damage_of(&stats, DamageType::Puncture), 26.5);
        approx(damage_of(&stats, DamageType::Slash), 53.0);
        approx(damage_of(&stats, DamageType::Gas), 190.8);
        assert!(!has_damage(&stats, DamageType::Toxin));
        assert!(!has_damage(&stats, DamageType::Heat));
        assert_eq!(stats.damage.len(), 4);

        approx(stats.multishot, 1.9);
        approx(stats.crit_chance, 0.25);
        approx(stats.crit_mult, 4.4);
        approx(stats.status_chance, 0.05);
        approx(stats.fire_rate, 8.0);
        assert_eq!(stats.magazine, Some(30));
        assert_eq!(stats.reload, Some(2.0));
        approx(stats.average_hit, 1043.252);
        approx(stats.burst_dps, 8346.016);
        approx(stats.sustained_dps, 8346.016 * 15.0 / 23.0);
        approx(stats.status_per_second, 0.76);
        assert!(stats.conditional.is_empty());
    }

    /// Physical mods scale their own type only, after the base damage bonus:
    /// Serration 165%, "+90% Impact", "-50% Puncture" gives Impact 10 * 2.65 * 1.9 = 50.35,
    /// Puncture 10 * 2.65 * 0.5 = 13.25, Slash 20 * 2.65 = 53.
    #[test]
    fn base_and_physical_bonuses() {
        let base = attack(
            &[
                (DamageType::Impact, 10.0),
                (DamageType::Puncture, 10.0),
                (DamageType::Slash, 20.0),
            ],
            0.0,
            1.0,
            0.05,
            5.0,
            1.0,
        );
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                linear_mod("serration", 10, "+{v}% Damage", 15.0),
                lines_mod("impact_mod", 0, &["+90% Impact"]),
                lines_mod("puncture_mod", 0, &["-50% Puncture"]),
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "serration", 10);
        put(&mut build, SlotId::General(1), "impact_mod", 0);
        put(&mut build, SlotId::General(2), "puncture_mod", 0);

        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Impact), 50.35);
        approx(damage_of(&stats, DamageType::Puncture), 13.25);
        approx(damage_of(&stats, DamageType::Slash), 53.0);
        approx(stats.average_hit, 116.6);
    }

    /// Primary elements combine in mod hierarchy order, general slots 0-7:
    /// Heat (slot 0), Toxin (slot 1), Cold (slot 2) -> Gas + Cold, each 90% of 10 = 9 pre-B,
    /// so Gas 18 and Cold 9. Reordered Cold, Toxin, Heat (slots 0-2) -> Viral 18 + Heat 9.
    #[test]
    fn element_order_follows_general_slots() {
        let base = attack(&[(DamageType::Slash, 10.0)], 0.0, 1.0, 0.1, 1.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                lines_mod("heat", 0, &["+90% Heat"]),
                lines_mod("toxin", 0, &["+90% Toxin"]),
                lines_mod("cold", 0, &["+90% Cold"]),
            ],
        );

        let mut first = Build::new(Category::Primary, "rifle");
        put(&mut first, SlotId::General(0), "heat", 0);
        put(&mut first, SlotId::General(1), "toxin", 0);
        put(&mut first, SlotId::General(2), "cold", 0);
        let stats = weapon_stats(&first, &data).unwrap();
        approx(damage_of(&stats, DamageType::Gas), 18.0);
        approx(damage_of(&stats, DamageType::Cold), 9.0);
        approx(damage_of(&stats, DamageType::Slash), 10.0);
        assert!(!has_damage(&stats, DamageType::Heat));
        assert!(!has_damage(&stats, DamageType::Toxin));
        assert_eq!(stats.damage.len(), 3);

        let mut second = Build::new(Category::Primary, "rifle");
        put(&mut second, SlotId::General(0), "cold", 0);
        put(&mut second, SlotId::General(1), "toxin", 0);
        put(&mut second, SlotId::General(2), "heat", 0);
        let stats = weapon_stats(&second, &data).unwrap();
        approx(damage_of(&stats, DamageType::Viral), 18.0);
        approx(damage_of(&stats, DamageType::Heat), 9.0);
        assert!(!has_damage(&stats, DamageType::Gas));
    }

    /// Innate elements combine last, and same-element mods stack at their first position.
    /// Base: Slash 10 + innate Electricity 15 (25 total), each mod 90% of 25 = 22.5.
    #[test]
    fn innate_element_combines_last() {
        let base = attack(
            &[(DamageType::Slash, 10.0), (DamageType::Electricity, 15.0)],
            0.0,
            1.0,
            0.1,
            1.0,
            1.0,
        );
        let data = data_with(
            vec![weapon("amp", Category::Primary, "Rifle", base)],
            vec![
                lines_mod("heat", 0, &["+90% Heat"]),
                lines_mod("cold", 0, &["+90% Cold"]),
                lines_mod("electricity", 0, &["+90% Electricity"]),
            ],
        );

        // Mod Heat + innate Electricity -> Radiation 22.5 + 15 = 37.5.
        let mut build = Build::new(Category::Primary, "amp");
        put(&mut build, SlotId::General(0), "heat", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Radiation), 37.5);
        approx(damage_of(&stats, DamageType::Slash), 10.0);
        assert!(!has_damage(&stats, DamageType::Heat));
        assert!(!has_damage(&stats, DamageType::Electricity));

        // Mods Heat + Cold -> Blast 45; innate Electricity stays alone at 15.
        let mut build = Build::new(Category::Primary, "amp");
        put(&mut build, SlotId::General(0), "heat", 0);
        put(&mut build, SlotId::General(1), "cold", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Blast), 45.0);
        approx(damage_of(&stats, DamageType::Electricity), 15.0);
        assert!(!has_damage(&stats, DamageType::Radiation));

        // Mod Electricity stacks with innate Electricity first, then Heat -> Radiation 60.
        let mut build = Build::new(Category::Primary, "amp");
        put(&mut build, SlotId::General(0), "electricity", 0);
        put(&mut build, SlotId::General(1), "heat", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Radiation), 60.0);
        assert!(!has_damage(&stats, DamageType::Electricity));
    }

    /// Combined elements written directly on a mod add on their own and do not pair with
    /// primary elements: 60% Magnetic and 90% Heat on 20 base damage give 12 and 18.
    #[test]
    fn combined_element_mods_add_directly() {
        let base = attack(
            &[(DamageType::Impact, 10.0), (DamageType::Slash, 10.0)],
            0.0,
            1.0,
            0.1,
            1.0,
            1.0,
        );
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                lines_mod("magnetic", 0, &["+60% Magnetic"]),
                lines_mod("heat", 0, &["+90% Heat"]),
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "magnetic", 0);
        put(&mut build, SlotId::General(1), "heat", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Magnetic), 12.0);
        approx(damage_of(&stats, DamageType::Heat), 18.0);
        assert!(!has_damage(&stats, DamageType::Radiation));
        assert!(!has_damage(&stats, DamageType::Gas));
    }

    /// Melee uses Melee Damage and Attack Speed, negatives count, multishot defaults to 1 and
    /// sustained DPS equals burst DPS. Pressure Point 120% + Spoiled Strike 100% and -20%
    /// Attack Speed + Fury 30%: B = 2.2 (factor 3.2), Slash 100 * 3.2 = 320, attack speed
    /// 1.0 * (1 - 0.2 + 0.3) = 1.1. A gun's Fire Rate line is ignored on melee.
    #[test]
    fn melee_negative_stats_and_attack_speed() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.2, 2.0, 0.2, 1.0, 0.0);
        let data = data_with(
            vec![weapon("blade", Category::Melee, "Melee", base)],
            vec![
                lines_mod("pressure_point", 0, &["+120% Melee Damage"]),
                lines_mod(
                    "spoiled_strike",
                    0,
                    &["+100% Melee Damage", "-20% Attack Speed"],
                ),
                lines_mod("fury", 0, &["+30% Attack Speed"]),
                lines_mod("rifle_only", 0, &["+50% Fire Rate", "+50% Damage"]),
            ],
        );
        let mut build = Build::new(Category::Melee, "blade");
        put(&mut build, SlotId::General(0), "pressure_point", 0);
        put(&mut build, SlotId::General(1), "spoiled_strike", 0);
        put(&mut build, SlotId::General(2), "fury", 0);
        put(&mut build, SlotId::General(3), "rifle_only", 0);
        // A stance mod does not change stats.
        put(&mut build, SlotId::Stance, "pressure_point", 0);

        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Slash), 320.0);
        approx(stats.fire_rate, 1.1);
        approx(stats.multishot, 1.0);
        approx(stats.crit_chance, 0.2);
        approx(stats.crit_mult, 2.0);
        approx(stats.status_chance, 0.2);
        assert_eq!(stats.magazine, None);
        assert_eq!(stats.reload, None);
        approx(stats.average_hit, 384.0);
        approx(stats.burst_dps, 422.4);
        approx(stats.sustained_dps, 422.4);
        approx(stats.status_per_second, 0.22);
    }

    /// Bows double `(x2 for Bows)` lines, and fire rate bonuses shorten the charge time:
    /// effective charge = charge_time / max(0.1, 1 + fire_rate_bonus)
    /// (<https://wiki.warframe.com/w/Fire_Rate>).
    /// Base 0.5 fire rate, charge 0.5s, Damage 100, 20% crit x2: Speed Trigger +60% and
    /// Critical Delay -20% on a bow double to +120% and -40%, so the bonus is +80%:
    /// fire rate 0.5 * 1.8 = 0.9; charge 0.5 / 1.8 = 0.27778s; per-shot cycle
    /// 0.27778 + 1 / 0.9 = 1.38889s -> effective 0.72 shots/s; average hit 100 * 1.2 = 120,
    /// burst DPS 120 * 0.72 = 86.4. On a rifle the same lines give 0.5 * 1.4 = 0.7, burst 84.
    #[test]
    fn bow_doubles_fire_rate_and_charge_time() {
        let base = attack(&[(DamageType::Puncture, 100.0)], 0.2, 2.0, 0.1, 0.5, 1.0);
        let mut bow = weapon("bow", Category::Primary, "Bow", base.clone());
        bow.trigger = "Charge".to_string();
        bow.base.charge_time = Some(0.5);
        bow.magazine = Some(1);
        bow.reload = Some(0.3);
        let mut rifle = weapon("rifle", Category::Primary, "Rifle", base);
        rifle.magazine = Some(1);
        rifle.reload = Some(0.3);
        let mods = vec![
            lines_mod("speed_trigger", 0, &["+60% Fire Rate (x2 for Bows)"]),
            lines_mod("critical_delay", 0, &["-20% Fire Rate (x2 for Bows)"]),
        ];
        let data = data_with(vec![bow, rifle], mods);

        let mut build = Build::new(Category::Primary, "bow");
        put(&mut build, SlotId::General(0), "speed_trigger", 0);
        put(&mut build, SlotId::General(1), "critical_delay", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.fire_rate, 0.9);
        let charge = 0.5 / 1.8;
        let effective = 1.0 / (charge + 1.0 / 0.9);
        approx(effective, 0.72);
        let average_hit = 100.0 * (1.0 + 0.2 * (2.0 - 1.0));
        let burst = average_hit * effective;
        approx(average_hit, 120.0);
        approx(stats.average_hit, average_hit);
        approx(stats.burst_dps, 86.4);
        approx(stats.burst_dps, burst);
        let firing = 1.0 / effective;
        approx(stats.sustained_dps, burst * firing / (firing + 0.3));

        let mut rifle_build = Build::new(Category::Primary, "rifle");
        put(&mut rifle_build, SlotId::General(0), "speed_trigger", 0);
        put(&mut rifle_build, SlotId::General(1), "critical_delay", 0);
        let stats = weapon_stats(&rifle_build, &data).unwrap();
        approx(stats.fire_rate, 0.7);
        approx(stats.burst_dps, average_hit * 0.7);
        approx(stats.burst_dps, 84.0);
    }

    /// Magazine floors, reload divides by (1 + reload bonus) and negative bonuses count:
    /// base magazine 5 * 1.3 = 6.5 -> 6; reload 2.0 / (1 + 0.3 - 0.5) = 2.5.
    /// Malignant Force "+60% Toxin" + "+60% Status Chance": Toxin 24, status 0.05 * 1.6.
    #[test]
    fn magazine_reload_and_status_chance() {
        let base = attack(&[(DamageType::Slash, 40.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let mut rifle = weapon("rifle", Category::Primary, "Rifle", base);
        rifle.magazine = Some(5);
        rifle.reload = Some(2.0);
        let data = data_with(
            vec![rifle],
            vec![
                lines_mod("magazine_warp", 0, &["+30% Magazine Capacity"]),
                lines_mod("fast_hands", 0, &["+30% Reload Speed"]),
                lines_mod("negative_reload", 0, &["-50% Reload Speed"]),
                lines_mod("malignant_force", 0, &["+60% Toxin", "+60% Status Chance"]),
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "magazine_warp", 0);
        put(&mut build, SlotId::General(1), "fast_hands", 0);
        put(&mut build, SlotId::General(2), "negative_reload", 0);
        put(&mut build, SlotId::General(3), "malignant_force", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        assert_eq!(stats.magazine, Some(6));
        approx(stats.reload.unwrap(), 2.5);
        approx(stats.status_chance, 0.08);
        approx(damage_of(&stats, DamageType::Toxin), 24.0);
        approx(stats.status_per_second, 0.08 * 1.0 * 4.0);
    }

    /// Conditional lines are ignored in the numbers and listed in `conditional`.
    #[test]
    fn conditional_lines_are_reported() {
        let base = attack(&[(DamageType::Slash, 40.0)], 0.10, 2.0, 0.05, 8.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                lines_mod(
                    "galvanized_chamber",
                    0,
                    &[
                        "+60% Multishot",
                        "On Kill:\\n+30% Multishot for 20s. Stacks up to 5x.",
                    ],
                ),
                lines_mod(
                    "blood_rush",
                    0,
                    &[
                        "+40% Critical Chance stacks with Combo Multiplier",
                        "On Headshot: +135% Critical Chance when Aiming for 9s",
                        "+15% Status Chance",
                    ],
                ),
                lines_mod("accuracy_only", 0, &["-55% Accuracy"]),
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "galvanized_chamber", 0);
        put(&mut build, SlotId::General(1), "blood_rush", 0);
        put(&mut build, SlotId::General(2), "accuracy_only", 0);

        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.multishot, 1.6);
        approx(stats.crit_chance, 0.10);
        approx(stats.status_chance, 0.05 * 1.15);
        assert_eq!(
            stats.conditional,
            vec![
                "On Kill:".to_string(),
                "+30% Multishot for 20s. Stacks up to 5x.".to_string(),
                "+40% Critical Chance stacks with Combo Multiplier".to_string(),
                "On Headshot: +135% Critical Chance when Aiming for 9s".to_string(),
            ]
        );
    }

    /// A line ending in `:` makes the rest of that mod rank conditional, whether the newline is
    /// a real `\n` or WFCD's literal `\\n`; the next mod is unaffected.
    #[test]
    fn conditional_header_spans_following_lines() {
        let base = attack(&[(DamageType::Slash, 40.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                lines_mod(
                    "real_newlines",
                    0,
                    &["While Aiming:\n+60% Critical Chance\n+30% Damage"],
                ),
                lines_mod(
                    "literal_newlines",
                    0,
                    &["On Kill:\\n+40% Multishot\\n+20% Fire Rate"],
                ),
                lines_mod("normal", 0, &["+50% Damage"]),
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "real_newlines", 0);
        put(&mut build, SlotId::General(1), "literal_newlines", 0);
        put(&mut build, SlotId::General(2), "normal", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        // Only the normal mod's +50% Damage applies; everything after a ":" header is ignored.
        approx(damage_of(&stats, DamageType::Slash), 60.0);
        approx(stats.multishot, 1.0);
        approx(stats.fire_rate, 4.0);
        approx(stats.crit_chance, 0.0);
        assert_eq!(
            stats.conditional,
            vec![
                "While Aiming:".to_string(),
                "+60% Critical Chance".to_string(),
                "+30% Damage".to_string(),
                "On Kill:".to_string(),
                "+40% Multishot".to_string(),
                "+20% Fire Rate".to_string(),
            ]
        );
    }

    /// `+N% Base Damage` is an alias of Damage, while faction and slide-attack suffixes are
    /// not counted; the comma in `+12,5%` is a decimal separator (12.5%, not 125%).
    #[test]
    fn base_damage_alias_faction_and_slide_not_counted() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.10, 1.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![lines_mod(
                "bonuses",
                0,
                &[
                    "+100% Base Damage",
                    "+100% Damage to Grineer",
                    "+100% Damage for Slide Attack",
                    "+12,5% Critical Chance",
                ],
            )],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "bonuses", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        // Only Base Damage (100%) counts: 100 * 2 = 200. Crit 10% * (1 + 0.125) = 11.25%.
        approx(damage_of(&stats, DamageType::Slash), 200.0);
        approx(stats.crit_chance, 0.1125);
        assert!(
            stats
                .conditional
                .iter()
                .any(|line| line.contains("Slide Attack"))
        );
        assert!(
            !stats
                .conditional
                .iter()
                .any(|line| line.contains("Grineer"))
        );
    }

    /// `(x2 for Heavy Attacks)` is stripped from critical chance lines so the normal percentage
    /// still applies to normal attacks: 10% * (1 + 120%) = 22%.
    #[test]
    fn heavy_attack_suffix_keeps_normal_bonus() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.1, 2.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("blade", Category::Melee, "Melee", base)],
            vec![lines_mod(
                "sacrificial_steel",
                0,
                &["+120% Critical Chance (x2 for Heavy Attacks)"],
            )],
        );
        let mut build = Build::new(Category::Melee, "blade");
        put(&mut build, SlotId::General(0), "sacrificial_steel", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.crit_chance, 0.22);
        assert!(stats.conditional.is_empty());
    }

    /// Extreme penalties clamp at zero (and reload at a small positive factor); magazine zero
    /// cannot fire, so sustained DPS is zero rather than burst DPS.
    #[test]
    fn extreme_penalties_clamp() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.2, 2.0, 0.1, 1.0, 1.0);
        let mut rifle = weapon("rifle", Category::Primary, "Rifle", base);
        rifle.magazine = Some(10);
        rifle.reload = Some(1.0);
        let data = data_with(
            vec![rifle],
            vec![lines_mod(
                "curses",
                0,
                &[
                    "-500% Damage",
                    "-500% Multishot",
                    "-500% Critical Chance",
                    "-500% Critical Damage",
                    "-500% Status Chance",
                    "-500% Fire Rate",
                    "-500% Magazine Capacity",
                    "-500% Reload Speed",
                ],
            )],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "curses", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        assert!(stats.damage.iter().all(|(_, value)| *value == 0.0));
        approx(stats.multishot, 0.0);
        approx(stats.crit_chance, 0.0);
        approx(stats.crit_mult, 0.0);
        approx(stats.status_chance, 0.0);
        // Fire rate floor is 1% of base, as at -99%: 1.0 * 0.01 = 0.01.
        approx(stats.fire_rate, 0.01);
        // Magazine reduced to 0, sustained DPS is 0 even though burst DPS is 0 here too.
        assert_eq!(stats.magazine, Some(0));
        // Reload factor clamps at 0.01: 1.0 / 0.01 = 100.
        approx(stats.reload.unwrap(), 100.0);
        approx(stats.average_hit, 0.0);
        approx(stats.burst_dps, 0.0);
        approx(stats.sustained_dps, 0.0);
        approx(stats.status_per_second, 0.0);

        // A non-cursed weapon reduced to a zero magazine still reports sustained DPS 0.
        let base = attack(&[(DamageType::Slash, 100.0)], 0.2, 2.0, 0.1, 4.0, 1.0);
        let mut rifle = weapon("rifle", Category::Primary, "Rifle", base);
        rifle.magazine = Some(10);
        rifle.reload = Some(1.0);
        let data = data_with(
            vec![rifle],
            vec![lines_mod("empty_mag", 0, &["-100% Magazine Capacity"])],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "empty_mag", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        assert_eq!(stats.magazine, Some(0));
        // 100 damage, 20% crit x2 -> average hit 120, burst 120 * 4 = 480; cannot fire, so
        // sustained DPS is 0.
        approx(stats.burst_dps, 480.0);
        approx(stats.sustained_dps, 0.0);
    }

    /// Zero base fire rate, reload and magazine produce finite numbers, never NaN or infinity.
    #[test]
    fn zero_fire_rate_reload_and_magazine_are_finite() {
        let base = attack(&[(DamageType::Slash, 10.0)], 0.5, 2.0, 0.5, 0.0, 1.0);
        let mut gun = weapon("gun", Category::Primary, "Rifle", base.clone());
        gun.trigger = "Charge".to_string();
        gun.base.charge_time = Some(0.5);
        gun.magazine = Some(0);
        gun.reload = Some(0.0);
        let mut melee = weapon("melee", Category::Melee, "Melee", base);
        melee.magazine = None;
        melee.reload = None;
        let data = data_with(vec![gun, melee], Vec::new());

        for (item, category) in [("gun", Category::Primary), ("melee", Category::Melee)] {
            let build = Build::new(category, item);
            let stats = weapon_stats(&build, &data).unwrap();
            for value in [
                stats.multishot,
                stats.crit_chance,
                stats.crit_mult,
                stats.status_chance,
                stats.fire_rate,
                stats.average_hit,
                stats.burst_dps,
                stats.sustained_dps,
                stats.status_per_second,
            ] {
                assert!(value.is_finite(), "non-finite value {value}");
            }
            assert!(stats.damage.iter().all(|(_, value)| value.is_finite()));
            assert!(stats.reload.is_none_or(f32::is_finite));
            approx(stats.fire_rate, 0.0);
            approx(stats.burst_dps, 0.0);
            approx(stats.sustained_dps, 0.0);
        }
    }

    /// A fractional base multishot stays fractional; only a missing/zero base defaults to 1.
    #[test]
    fn fractional_base_multishot_is_kept() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.1, 2.0, 0.5);
        let data = data_with(
            vec![weapon("gun", Category::Primary, "Rifle", base)],
            vec![lines_mod("chamber", 0, &["+100% Multishot"])],
        );
        let plain = weapon_stats(&Build::new(Category::Primary, "gun"), &data).unwrap();
        approx(plain.multishot, 0.5);
        approx(plain.average_hit, 50.0);

        let mut build = Build::new(Category::Primary, "gun");
        put(&mut build, SlotId::General(0), "chamber", 0);
        let boosted = weapon_stats(&build, &data).unwrap();
        approx(boosted.multishot, 1.0);
        approx(boosted.average_hit, 100.0);
    }

    /// Duplicate lines stack, and malformed or unrecognised lines are ignored without
    /// panicking or producing non-finite numbers.
    #[test]
    fn duplicate_and_malformed_rank_texts() {
        let base = attack(&[(DamageType::Slash, 40.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![lines_mod(
                "messy",
                0,
                &[
                    "+25% Damage",
                    "+25% Damage",
                    "",
                    "   ",
                    "+% Damage",
                    "+abc% Damage",
                    "++10% Damage",
                    "+10%% Damage",
                    "+10% Unknown Stat",
                    "<DT_FIRE_COLOR>",
                ],
            )],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "messy", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        // The two +25% Damage lines add up to +50%: 40 * 1.5 = 60.
        approx(damage_of(&stats, DamageType::Slash), 60.0);
        assert!(stats.average_hit.is_finite());
        assert!(stats.burst_dps.is_finite());
        assert!(stats.sustained_dps.is_finite());
    }

    /// Two penalties over 100% must not multiply negative factors into a positive damage:
    /// 100 Slash with -200% Damage (factor clamped 0) and -200% Slash (factor clamped 0) is 0.
    #[test]
    fn over_100_penalties_do_not_flip_damage() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                lines_mod("curse_damage", 0, &["-200% Damage"]),
                lines_mod("curse_slash", 0, &["-200% Slash"]),
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "curse_damage", 0);
        put(&mut build, SlotId::General(1), "curse_slash", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        assert!(stats.damage.iter().all(|(_, value)| *value == 0.0));
        approx(stats.average_hit, 0.0);
        approx(stats.burst_dps, 0.0);
    }

    /// Elements are netted before combining: +90% Heat, -90% Heat cancels Heat, so +90% Cold
    /// stays Cold instead of pairing with a zero Heat into Blast.
    #[test]
    fn net_zero_elements_drop_out_of_combinations() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![lines_mod(
                "cancelled_heat",
                0,
                &["+90% Heat", "-90% Heat", "+90% Cold"],
            )],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "cancelled_heat", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Slash), 100.0);
        approx(damage_of(&stats, DamageType::Cold), 90.0);
        assert!(!has_damage(&stats, DamageType::Blast));
        assert!(!has_damage(&stats, DamageType::Heat));
        approx(stats.average_hit, 190.0);
    }

    /// A net left by f32 noise (+60% +30% -90% Heat on base 1 leaves ~6e-8) is still
    /// cancelled: the Cold after it stays Cold.
    #[test]
    fn rounding_noise_does_not_keep_a_cancelled_element() {
        let base = attack(&[(DamageType::Slash, 1.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![lines_mod(
                "noisy_heat",
                0,
                &["+60% Heat", "+30% Heat", "-90% Heat", "+90% Cold"],
            )],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "noisy_heat", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        assert!(!has_damage(&stats, DamageType::Blast));
        approx(damage_of(&stats, DamageType::Cold), 0.9);
    }

    /// 250 rounds with +30% is 325, not 324 (f32 leaves 324.99998).
    #[test]
    fn magazine_bonus_keeps_the_last_round() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let mut rifle = weapon("rifle", Category::Primary, "Rifle", base);
        rifle.magazine = Some(250);
        rifle.reload = Some(1.0);
        let data = data_with(
            vec![rifle],
            vec![lines_mod("mag_bonus", 0, &["+30% Magazine Capacity"])],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "mag_bonus", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        assert_eq!(stats.magazine, Some(325));
    }

    /// Magazine flooring rounds to a thousandth first so f32 percentages do not lose a round:
    /// 100 with -80% Magazine Capacity is 20, not 19.
    #[test]
    fn magazine_floor_handles_f32_percentage_rounding() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let mut rifle = weapon("rifle", Category::Primary, "Rifle", base);
        rifle.magazine = Some(100);
        rifle.reload = Some(1.0);
        let data = data_with(
            vec![rifle],
            vec![lines_mod("mag_penalty", 0, &["-80% Magazine Capacity"])],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "mag_penalty", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        assert_eq!(stats.magazine, Some(20));
    }

    /// `+1,234%` is one thousand two hundred thirty-four percent (thousands grouping), while
    /// malformed grouping, multiple dots and non-finite numbers are rejected outright and not
    /// reported as conditional.
    #[test]
    fn thousands_and_malformed_numbers() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![lines_mod(
                "numbers",
                0,
                &[
                    "+1,234% Damage",
                    "+1,,234% Damage",
                    "+12.3.4% Damage",
                    "+1,23,4% Damage",
                    "+999999999999999999999999999999999999999999999999999999999999999999999999% Damage",
                ],
            )],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "numbers", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        // Only "+1,234%" applies: 1234% = 12.34, factor 13.34 -> 100 * 13.34 = 1334.
        approx(damage_of(&stats, DamageType::Slash), 1334.0);
        assert!(stats.conditional.is_empty());
    }

    /// -99% is a real factor of 0.01, and -100% or worse stays there: never faster.
    #[test]
    fn fire_rate_and_reload_penalties_at_99_and_100_percent() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.05, 1.0, 1.0);
        let mut rifle = weapon("rifle", Category::Primary, "Rifle", base);
        rifle.magazine = Some(10);
        rifle.reload = Some(1.0);
        let data = data_with(
            vec![rifle],
            vec![
                lines_mod("fr_99", 0, &["-99% Fire Rate"]),
                lines_mod("fr_100", 0, &["-100% Fire Rate"]),
                lines_mod("rl_99", 0, &["-99% Reload Speed"]),
                lines_mod("rl_100", 0, &["-100% Reload Speed"]),
            ],
        );

        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "fr_99", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.fire_rate, 0.01);
        approx(stats.reload.unwrap(), 1.0);

        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "fr_100", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.fire_rate, 0.01);
        approx(stats.reload.unwrap(), 1.0);

        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "rl_99", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.fire_rate, 1.0);
        approx(stats.reload.unwrap(), 100.0);

        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "rl_100", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.fire_rate, 1.0);
        approx(stats.reload.unwrap(), 100.0);
    }

    /// Duplicate rank entries past max_rank are ignored and the clamped rank's duplicated line
    /// applies once per line (+20% twice = +40%, not double-counted by the rank list).
    #[test]
    fn duplicate_ranks_and_extra_rank_entries_are_bounded() {
        let base = attack(&[(DamageType::Slash, 100.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let module = mod_base(
            "dupe",
            1,
            vec![
                text_rank(&["+10% Damage"]),
                text_rank(&["+20% Damage", "+20% Damage"]),
                text_rank(&["+999% Damage"]),
                text_rank(&["+999% Damage"]),
            ],
        );
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![module],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "dupe", 99);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Slash), 140.0);
    }

    /// Crit chance over 100% still uses 1 + c * (m - 1), and status per second scales with
    /// multishot and fire rate. Base 10 damage, crit 0.75 * 2 = 1.5, crit mult 2 * 2 = 4,
    /// multishot 2: average hit 10 * 2 * (1 + 1.5 * 3) = 110, burst 110 * 4 = 440, status per
    /// second 0.5 * 2 * 4 = 4.
    #[test]
    fn crit_over_100_and_status_per_second() {
        let base = attack(&[(DamageType::Slash, 10.0)], 0.75, 2.0, 0.5, 4.0, 1.0);
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                lines_mod("point_strike", 0, &["+100% Critical Chance"]),
                lines_mod("vital_sense", 0, &["+100% Critical Damage"]),
                lines_mod("split_chamber", 0, &["+100% Multishot"]),
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "point_strike", 0);
        put(&mut build, SlotId::General(1), "vital_sense", 0);
        put(&mut build, SlotId::General(2), "split_chamber", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(stats.crit_chance, 1.5);
        approx(stats.crit_mult, 4.0);
        approx(stats.multishot, 2.0);
        approx(stats.average_hit, 10.0 * 2.0 * (1.0 + 1.5 * 3.0));
        approx(stats.burst_dps, 55.0 * 2.0 * 4.0);
        approx(stats.status_per_second, 0.5 * 2.0 * 4.0);
    }

    /// Ranks clamp to max_rank, unknown mods and weapons are handled, and a mod whose ranks are
    /// empty is skipped without panicking.
    #[test]
    fn rank_clamping_and_unknown_items() {
        let base = attack(&[(DamageType::Slash, 40.0)], 0.0, 1.0, 0.05, 4.0, 1.0);
        let mut empty = mod_base("empty", 5, Vec::new());
        empty.max_rank = 5;
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![
                linear_mod("serration", 10, "+{v}% Damage", 15.0),
                linear_mod("split_chamber", 5, "+{v}% Multishot", 15.0),
                empty,
            ],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "serration", 99);
        put(&mut build, SlotId::General(1), "split_chamber", 255);
        put(&mut build, SlotId::General(2), "empty", 0);
        put(&mut build, SlotId::General(3), "ghost", 0);
        build.exilus = slot("ghost", 0);

        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Slash), 40.0 * 2.65);
        approx(stats.multishot, 1.9);

        let unknown = Build::new(Category::Primary, "nope");
        assert!(weapon_stats(&unknown, &data).is_none());
    }

    /// Lines with markup tags strip cleanly, and a build with no mods returns the base numbers.
    #[test]
    fn unmodded_and_markup_lines() {
        let base = attack(
            &[(DamageType::Slash, 20.0), (DamageType::Heat, 10.0)],
            0.1,
            2.0,
            0.05,
            2.0,
            1.0,
        );
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![lines_mod("toxin", 0, &["+90% <DT_POISON_COLOR>Toxin"])],
        );
        let unmodded = weapon_stats(&Build::new(Category::Primary, "rifle"), &data).unwrap();
        approx(damage_of(&unmodded, DamageType::Slash), 20.0);
        approx(damage_of(&unmodded, DamageType::Heat), 10.0);
        approx(unmodded.average_hit, 30.0 * 1.1);
        approx(unmodded.burst_dps, 30.0 * 1.1 * 2.0);

        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "toxin", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        // Innate Heat combines with mod Toxin last: Gas 27 + 10 = 37.
        approx(damage_of(&stats, DamageType::Gas), 37.0);
        assert!(!has_damage(&stats, DamageType::Heat));
    }

    /// Malformed or duplicate-rank guards: a mod with no text on rank 0 does nothing.
    #[test]
    fn rank_without_text_is_noop() {
        let base = attack(&[(DamageType::Slash, 10.0)], 0.0, 1.0, 0.1, 1.0, 1.0);
        let mut module = linear_mod("serration", 1, "+{v}% Damage", 10.0);
        module.ranks[0] = Rank::default();
        let data = data_with(
            vec![weapon("rifle", Category::Primary, "Rifle", base)],
            vec![module],
        );
        let mut build = Build::new(Category::Primary, "rifle");
        put(&mut build, SlotId::General(0), "serration", 0);
        let stats = weapon_stats(&build, &data).unwrap();
        approx(damage_of(&stats, DamageType::Slash), 10.0);
    }
}
