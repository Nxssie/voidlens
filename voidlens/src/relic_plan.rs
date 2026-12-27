//! Relic tables with their odds, and what a relic is worth to open. The RELIQUIAS planner and the
//! squad pool slip read the same figures. Pure, so it is tested without a window or a network.

use serde::Deserialize;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
    sync::Arc,
};
use warframe_acquisition::PriceTable;

const PROJECTIONS: &str = "/Lotus/Types/Game/Projections/";
const TIERS: [(&str, Refinement); 4] = [
    ("Bronze", Refinement::Intact),
    ("Silver", Refinement::Exceptional),
    ("Gold", Refinement::Flawless),
    ("Platinum", Refinement::Radiant),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Era {
    Lith,
    Meso,
    Neo,
    Axi,
    Requiem,
}

impl Era {
    pub const ALL: [Self; 5] = [Self::Lith, Self::Meso, Self::Neo, Self::Axi, Self::Requiem];

    fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|era| era.word() == word)
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Lith => "Lith",
            Self::Meso => "Meso",
            Self::Neo => "Neo",
            Self::Axi => "Axi",
            Self::Requiem => "Requiem",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lith => tr!("LITH", "LITH"),
            Self::Meso => tr!("MESO", "MESO"),
            Self::Neo => tr!("NEO", "NEO"),
            Self::Axi => tr!("AXI", "AXI"),
            Self::Requiem => tr!("RÉQUIEM", "REQUIEM"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Refinement {
    Intact,
    Exceptional,
    Flawless,
    Radiant,
}

impl Refinement {
    /// The English word the relic tables and warframe.market use.
    pub fn word(self) -> &'static str {
        match self {
            Self::Intact => "Intact",
            Self::Exceptional => "Exceptional",
            Self::Flawless => "Flawless",
            Self::Radiant => "Radiant",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Intact => tr!("INTACTA", "INTACT"),
            Self::Exceptional => tr!("EXCEPCIONAL", "EXCEPTIONAL"),
            Self::Flawless => tr!("IMPECABLE", "FLAWLESS"),
            Self::Radiant => tr!("RADIANTE", "RADIANT"),
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        TIERS
            .iter()
            .map(|(_, tier)| *tier)
            .find(|tier| tier.word() == word)
    }
}

/// The rarity the game draws a reward at, read from the intact odds, which never overlap
/// (25.33 / 11 / 2). Refined odds do overlap: a radiant uncommon (20) beats its common (16.67).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rarity {
    Common,
    Uncommon,
    Rare,
}

impl Rarity {
    fn from_intact(chance: f32) -> Self {
        if chance >= 20. {
            Self::Common
        } else if chance >= 8. {
            Self::Uncommon
        } else {
            Self::Rare
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Common => tr!("COMÚN", "COMMON"),
            Self::Uncommon => tr!("INFRECUENTE", "UNCOMMON"),
            Self::Rare => tr!("RARA", "RARE"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reward {
    /// As the relic tables spell it: `Knell Prime Blueprint`, `2X Forma Blueprint`.
    pub name: String,
    /// Percent, as the tables give it.
    pub chance: f32,
    pub rarity: Rarity,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Relic {
    pub path: String,
    /// `Lith S14`, without the refinement.
    pub name: String,
    pub era: Era,
    pub refinement: Refinement,
    pub vaulted: bool,
    pub rewards: Vec<Reward>,
}

impl Relic {
    /// The name warframe.market and the price table know it by: `Lith S14 Intact`.
    pub fn market_name(&self) -> String {
        format!("{} {}", self.name, self.refinement.word())
    }
}

#[derive(Deserialize)]
struct Record {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(default)]
    vaulted: bool,
    #[serde(default)]
    rewards: Vec<RecordReward>,
}

#[derive(Deserialize)]
struct RecordReward {
    chance: f32,
    item: RecordItem,
}

#[derive(Deserialize)]
struct RecordItem {
    name: String,
}

/// The path without its tier, and the tier: `…RevenantPrimeC`, Intact.
fn split_tier(path: &str) -> Option<(&str, Refinement)> {
    TIERS
        .iter()
        .find_map(|(suffix, tier)| Some((path.strip_suffix(suffix)?, *tier)))
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    relics: HashMap<String, Relic>,
}

impl Table {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let records: Vec<Record> = serde_json::from_slice(bytes).ok()?;
        let mut parsed = Vec::new();
        for record in records {
            if !record.unique_name.starts_with(PROJECTIONS) {
                continue;
            }
            let mut words = record.name.split_whitespace().collect::<Vec<_>>();
            let Some(refinement) = words.pop().and_then(Refinement::from_word) else {
                continue;
            };
            let Some(era) = words.first().copied().and_then(Era::from_word) else {
                continue;
            };
            let name = words.join(" ");
            parsed.push((record, name, era, refinement));
        }
        // Rarity comes from the intact sibling's odds, keyed by the path without its tier.
        let intact: HashMap<String, HashMap<String, f32>> = parsed
            .iter()
            .filter(|(_, _, _, refinement)| *refinement == Refinement::Intact)
            .filter_map(|(record, ..)| {
                let (stem, _) = split_tier(&record.unique_name)?;
                Some((
                    stem.to_owned(),
                    record
                        .rewards
                        .iter()
                        .map(|reward| (reward.item.name.trim().to_owned(), reward.chance))
                        .collect(),
                ))
            })
            .collect();
        let relics = parsed
            .into_iter()
            .map(|(record, name, era, refinement)| {
                let odds = split_tier(&record.unique_name).and_then(|(stem, _)| intact.get(stem));
                let rewards = record
                    .rewards
                    .into_iter()
                    .map(|reward| {
                        let name = reward.item.name.trim().to_owned();
                        let base = odds
                            .and_then(|odds| odds.get(&name))
                            .copied()
                            .unwrap_or(reward.chance);
                        Reward {
                            rarity: Rarity::from_intact(base),
                            chance: reward.chance,
                            name,
                        }
                    })
                    .collect();
                (
                    record.unique_name.clone(),
                    Relic {
                        path: record.unique_name,
                        name,
                        era,
                        refinement,
                        vaulted: record.vaulted,
                        rewards,
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        (!relics.is_empty()).then_some(Self { relics })
    }

    /// The relic table the reward reader already keeps on disk.
    pub fn load(dir: &Path) -> Option<Self> {
        Self::parse(&fs::read(dir.join("catalog/relics.json")).ok()?)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Relic> {
        self.relics.values()
    }

    pub fn get(&self, path: &str) -> Option<&Relic> {
        self.relics.get(path)
    }

    /// The same relic at another refinement.
    pub fn refined(&self, path: &str, to: Refinement) -> Option<&Relic> {
        let (stem, _) = split_tier(path)?;
        let suffix = TIERS.iter().find(|(_, tier)| *tier == to)?.0;
        self.get(&format!("{stem}{suffix}"))
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.relics.len()
    }
}

/// What a reward fetches. Implemented over the price table and the ducat list in the views, and
/// over fixed maps in the tests.
pub trait Valuer {
    fn platinum(&self, name: &str) -> Option<u32>;
    fn ducats(&self, name: &str) -> Option<u32>;
}

/// The daily price table the inventory values from, and the market's ducat list.
#[derive(Clone, Default)]
pub struct Market {
    pub prices: Option<Arc<PriceTable>>,
    pub ducats: BTreeMap<String, u32>,
}

impl Valuer for Market {
    fn platinum(&self, name: &str) -> Option<u32> {
        self.prices.as_ref()?.price_for(name)
    }

    fn ducats(&self, name: &str) -> Option<u32> {
        self.ducats
            .get(name)
            .or_else(|| self.ducats.get(name.strip_suffix(" Blueprint")?))
            .copied()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Valued {
    pub reward: Reward,
    pub platinum: Option<u32>,
    pub ducats: Option<u32>,
}

fn value(relic: &Relic, valuer: &impl Valuer) -> Vec<Valued> {
    let mut valued = relic
        .rewards
        .iter()
        .map(|reward| Valued {
            platinum: valuer.platinum(&reward.name),
            ducats: valuer.ducats(&reward.name),
            reward: reward.clone(),
        })
        .collect::<Vec<_>>();
    valued.sort_by(by_value);
    valued
}

/// Most platinum first, then most ducats; unpriced rewards last.
fn by_value(left: &Valued, right: &Valued) -> Ordering {
    right
        .platinum
        .cmp(&left.platinum)
        .then(right.ducats.cmp(&left.ducats))
        .then(left.reward.name.cmp(&right.reward.name))
}

/// The average a relic pays out in platinum and in ducats, opened alone.
pub fn expected(relic: &Relic, valuer: &impl Valuer) -> (f32, f32) {
    relic
        .rewards
        .iter()
        .fold((0., 0.), |(plat, ducats), reward| {
            let odds = reward.chance / 100.;
            (
                plat + odds * valuer.platinum(&reward.name).unwrap_or(0) as f32,
                ducats + odds * valuer.ducats(&reward.name).unwrap_or(0) as f32,
            )
        })
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanRow {
    pub path: String,
    pub name: String,
    pub era: Era,
    pub refinement: Refinement,
    pub vaulted: bool,
    pub count: u32,
    /// Average platinum and ducats per relic opened.
    pub platinum: f32,
    pub ducats: f32,
    /// The average platinum once refined to radiant, when this one is not radiant already.
    pub radiant: Option<f32>,
    /// What the relic pays opened intact and maxed to radiant, whatever this stack is refined to,
    /// so stacks compare on the same footing.
    pub intact: Payout,
    pub maxed: Payout,
    /// What the relic itself sells for.
    pub price: Option<u32>,
    /// Best first.
    pub rewards: Vec<Valued>,
}

/// A relic's average payout at one refinement, with its rewards best first.
#[derive(Clone, Debug, PartialEq)]
pub struct Payout {
    pub platinum: f32,
    pub ducats: f32,
    pub rewards: Vec<Valued>,
}

impl Payout {
    fn of(relic: &Relic, valuer: &impl Valuer) -> Self {
        let (platinum, ducats) = expected(relic, valuer);
        Self {
            platinum,
            ducats,
            rewards: value(relic, valuer),
        }
    }
}

/// The refinement every stack is valued at, so a radiant stack does not outrank an intact one
/// only for being refined.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Basis {
    #[default]
    Intact,
    Radiant,
}

impl PlanRow {
    pub fn payout(&self, basis: Basis) -> &Payout {
        match basis {
            Basis::Intact => &self.intact,
            Basis::Radiant => &self.maxed,
        }
    }
}

/// One row per relic stack held. `holdings` are inventory ids (the projection path) and counts.
pub fn plan(table: &Table, holdings: &[(String, u32)], valuer: &impl Valuer) -> Vec<PlanRow> {
    holdings
        .iter()
        .filter(|(_, count)| *count > 0)
        .filter_map(|(path, count)| {
            let relic = table.get(path)?;
            let (platinum, ducats) = expected(relic, valuer);
            let radiant = (relic.refinement != Refinement::Radiant)
                .then(|| table.refined(path, Refinement::Radiant))
                .flatten()
                .map(|radiant| expected(radiant, valuer).0);
            let at = |to: Refinement| Payout::of(table.refined(path, to).unwrap_or(relic), valuer);
            Some(PlanRow {
                intact: at(Refinement::Intact),
                maxed: at(Refinement::Radiant),
                path: path.clone(),
                name: relic.name.clone(),
                era: relic.era,
                refinement: relic.refinement,
                vaulted: relic.vaulted,
                count: *count,
                platinum,
                ducats,
                radiant,
                price: valuer.platinum(&relic.market_name()),
                rewards: value(relic, valuer),
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanSort {
    #[default]
    Platinum,
    Ducats,
    Count,
    Name,
}

impl PlanSort {
    pub const ALL: [Self; 4] = [Self::Platinum, Self::Ducats, Self::Count, Self::Name];

    pub fn label(self) -> &'static str {
        match self {
            Self::Platinum => tr!("PLATINO", "PLATINUM"),
            Self::Ducats => tr!("DUCADOS", "DUCATS"),
            Self::Count => tr!("CANTIDAD", "COUNT"),
            Self::Name => tr!("NOMBRE", "NAME"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Platinum => "platinum",
            Self::Ducats => "ducats",
            Self::Count => "count",
            Self::Name => "name",
        }
    }
}

pub fn sort(rows: &mut [PlanRow], by: PlanSort) {
    sort_then(rows, by, None, Basis::Intact)
}

/// Sort by `by`, settle its ties by `then` when given, and the rest by name. Count first and
/// platinum second answers which relics to open first: the ones held most, the richest of those.
/// Platinum and ducats are compared at `basis`.
pub fn sort_then(rows: &mut [PlanRow], by: PlanSort, then: Option<PlanSort>, basis: Basis) {
    let name = |a: &PlanRow, b: &PlanRow| {
        (a.era, &a.name, a.refinement).cmp(&(b.era, &b.name, b.refinement))
    };
    let key = |sort: PlanSort, a: &PlanRow, b: &PlanRow| match sort {
        PlanSort::Platinum => b
            .payout(basis)
            .platinum
            .total_cmp(&a.payout(basis).platinum),
        PlanSort::Ducats => b.payout(basis).ducats.total_cmp(&a.payout(basis).ducats),
        PlanSort::Count => b.count.cmp(&a.count),
        PlanSort::Name => name(a, b),
    };
    rows.sort_by(|a, b| {
        key(by, a, b)
            .then_with(|| then.map_or(std::cmp::Ordering::Equal, |then| key(then, a, b)))
            .then_with(|| name(a, b))
    });
}

#[derive(Clone, Debug, PartialEq)]
pub struct PoolLine {
    pub name: String,
    pub platinum: Option<u32>,
    pub ducats: Option<u32>,
    pub rarity: Rarity,
    /// Percent chance that at least one of the squad's relics turns this reward up.
    pub chance: f32,
    /// How many of the squad's relics can drop it.
    pub relics: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pool {
    /// The relics read, as `Axi B6 Intact`.
    pub relics: Vec<String>,
    /// Best first.
    pub lines: Vec<PoolLine>,
    /// The average platinum of the best card on the screen, which is the one worth picking.
    pub best_pick: f32,
}

/// The rewards the squad's relics can turn up, best first, and what the best card is worth on
/// average. Each relic opened turns up one reward independently of the others.
pub fn squad_pool(table: &Table, paths: &[String], valuer: &impl Valuer) -> Option<Pool> {
    let relics = paths
        .iter()
        .filter_map(|path| table.get(path))
        .collect::<Vec<_>>();
    if relics.is_empty() {
        return None;
    }
    let mut lines: Vec<(PoolLine, f32)> = Vec::new();
    for relic in &relics {
        for reward in &relic.rewards {
            let miss = 1. - reward.chance / 100.;
            match lines.iter_mut().find(|(line, _)| line.name == reward.name) {
                Some((line, misses)) => {
                    *misses *= miss;
                    line.relics += 1;
                    line.rarity = line.rarity.min(reward.rarity);
                }
                None => lines.push((
                    PoolLine {
                        name: reward.name.clone(),
                        platinum: valuer.platinum(&reward.name),
                        ducats: valuer.ducats(&reward.name),
                        rarity: reward.rarity,
                        chance: 0.,
                        relics: 1,
                    },
                    miss,
                )),
            }
        }
    }
    let mut lines = lines
        .into_iter()
        .map(|(mut line, misses)| {
            line.chance = (1. - misses) * 100.;
            line
        })
        .collect::<Vec<_>>();
    lines.sort_by(|a, b| {
        b.platinum
            .cmp(&a.platinum)
            .then(b.ducats.cmp(&a.ducats))
            .then(b.chance.total_cmp(&a.chance))
    });
    let mut names: Vec<(String, usize)> = Vec::new();
    for relic in &relics {
        let name = relic.market_name();
        match names.iter_mut().find(|(known, _)| *known == name) {
            Some((_, count)) => *count += 1,
            None => names.push((name, 1)),
        }
    }
    Some(Pool {
        relics: names
            .into_iter()
            .map(|(name, count)| {
                if count > 1 {
                    format!("{name} x{count}")
                } else {
                    name
                }
            })
            .collect(),
        best_pick: best_pick(&relics, valuer),
        lines,
    })
}

/// E[max] over the independent draws: the sum, over each price step, of the step times the
/// chance that some relic turns up a reward at least that dear.
fn best_pick(relics: &[&Relic], valuer: &impl Valuer) -> f32 {
    let draws = relics
        .iter()
        .map(|relic| {
            relic
                .rewards
                .iter()
                .map(|reward| {
                    (
                        valuer.platinum(&reward.name).unwrap_or(0),
                        reward.chance / 100.,
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut steps = draws
        .iter()
        .flatten()
        .map(|(price, _)| *price)
        .collect::<Vec<_>>();
    steps.sort_unstable();
    steps.dedup();
    let mut previous = 0;
    let mut total = 0.;
    for step in steps.into_iter().filter(|step| *step > 0) {
        let none_this_dear = draws
            .iter()
            .map(|draw| {
                1. - draw
                    .iter()
                    .filter(|(price, _)| *price >= step)
                    .map(|(_, odds)| odds)
                    .sum::<f32>()
            })
            .product::<f32>();
        total += (step - previous) as f32 * (1. - none_this_dear);
        previous = step;
    }
    total
}

/// A relic the game loaded into the mission: each squad member's relic is loaded by path as the
/// mission starts, once per relic.
pub fn loaded_projection(line: &str) -> Option<&str> {
    if !line.contains("ResourceLoader") {
        return None;
    }
    let start = line.find(PROJECTIONS)?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c == ')' || c.is_ascii_whitespace())
        .unwrap_or(rest.len());
    let path = &rest[..end];
    split_tier(path).map(|_| path)
}

/// Platinum for a figure under ten keeps a decimal, so a 4.5p relic does not read as 5p.
pub fn plat(value: f32) -> String {
    if value < 10. {
        crate::i18n::decimal(format!("{value:.1}"))
    } else {
        format!("{value:.0}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = r#"[
      {"uniqueName":"/Lotus/Types/Game/Projections/T1VoidProjectionRevenantPrimeCBronze","name":"Lith S14 Intact","vaulted":true,
       "rewards":[
        {"chance":2,"item":{"name":"Scourge Prime Blueprint"}},
        {"chance":11,"item":{"name":"Revenant Prime Neuroptics Blueprint"}},
        {"chance":11,"item":{"name":"Burston Prime Barrel"}},
        {"chance":25.33,"item":{"name":"Lex Prime Barrel"}},
        {"chance":25.33,"item":{"name":"Forma Blueprint"}},
        {"chance":25.33,"item":{"name":"Knell Prime Blueprint"}}]},
      {"uniqueName":"/Lotus/Types/Game/Projections/T1VoidProjectionRevenantPrimeCPlatinum","name":"Lith S14 Radiant","vaulted":true,
       "rewards":[
        {"chance":10,"item":{"name":"Scourge Prime Blueprint"}},
        {"chance":20,"item":{"name":"Revenant Prime Neuroptics Blueprint"}},
        {"chance":20,"item":{"name":"Burston Prime Barrel"}},
        {"chance":16.67,"item":{"name":"Lex Prime Barrel"}},
        {"chance":16.67,"item":{"name":"Forma Blueprint"}},
        {"chance":16.67,"item":{"name":"Knell Prime Blueprint"}}]},
      {"uniqueName":"/Lotus/Types/Game/Projections/T4VoidProjectionHildrynPrimeDBronze","name":"Axi B6 Intact","vaulted":false,
       "rewards":[
        {"chance":2,"item":{"name":"Hildryn Prime Chassis Blueprint"}},
        {"chance":11,"item":{"name":"Knell Prime Blueprint"}},
        {"chance":11,"item":{"name":"Akbronco Prime Link"}},
        {"chance":25.33,"item":{"name":"Forma Blueprint"}},
        {"chance":25.33,"item":{"name":"Lex Prime Barrel"}},
        {"chance":25.33,"item":{"name":"Paris Prime Grip"}}]},
      {"uniqueName":"/Lotus/Types/Recipes/Other","name":"Not A Relic","rewards":[]}
    ]"#;

    struct Prices;
    impl Valuer for Prices {
        fn platinum(&self, name: &str) -> Option<u32> {
            Some(match name {
                "Scourge Prime Blueprint" => 40,
                "Revenant Prime Neuroptics Blueprint" => 20,
                "Burston Prime Barrel" => 5,
                "Lex Prime Barrel" => 2,
                "Knell Prime Blueprint" => 10,
                "Hildryn Prime Chassis Blueprint" => 30,
                "Akbronco Prime Link" => 3,
                "Paris Prime Grip" => 1,
                "Lith S14 Intact" => 4,
                _ => return None,
            })
        }
        fn ducats(&self, name: &str) -> Option<u32> {
            Some(match name {
                "Scourge Prime Blueprint" => 100,
                "Revenant Prime Neuroptics Blueprint" => 45,
                "Knell Prime Blueprint" => 15,
                _ => return None,
            })
        }
    }

    fn table() -> Table {
        Table::parse(TABLE.as_bytes()).unwrap()
    }

    const S14: &str = "/Lotus/Types/Game/Projections/T1VoidProjectionRevenantPrimeCBronze";
    const B6: &str = "/Lotus/Types/Game/Projections/T4VoidProjectionHildrynPrimeDBronze";

    #[test]
    fn the_table_reads_relics_with_their_era_refinement_and_rarity() {
        let table = table();
        assert_eq!(table.len(), 3);
        let s14 = table.get(S14).unwrap();
        assert_eq!(s14.name, "Lith S14");
        assert_eq!(s14.era, Era::Lith);
        assert_eq!(s14.refinement, Refinement::Intact);
        assert_eq!(s14.market_name(), "Lith S14 Intact");
        assert!(s14.vaulted);
        let radiant = table.refined(S14, Refinement::Radiant).unwrap();
        // The radiant uncommon outdraws the radiant common; the rarity still comes from intact.
        let rarity = |name: &str| {
            radiant
                .rewards
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .rarity
        };
        assert_eq!(
            rarity("Revenant Prime Neuroptics Blueprint"),
            Rarity::Uncommon
        );
        assert_eq!(rarity("Lex Prime Barrel"), Rarity::Common);
        assert_eq!(rarity("Scourge Prime Blueprint"), Rarity::Rare);
    }

    #[test]
    fn a_plan_row_averages_the_payout_and_ranks_the_rewards() {
        let table = table();
        let rows = plan(&table, &[(S14.into(), 19), (B6.into(), 0)], &Prices);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.count, 19);
        // 0.02*40 + 0.11*20 + 0.11*5 + 0.2533*2 + 0.2533*10 = 6.5896
        assert!((row.platinum - 6.5896).abs() < 0.01, "{}", row.platinum);
        // 0.02*100 + 0.11*45 + 0.2533*15 = 10.7495
        assert!((row.ducats - 10.7495).abs() < 0.01, "{}", row.ducats);
        assert!(row.radiant.unwrap() > row.platinum);
        assert_eq!(row.price, Some(4));
        assert_eq!(row.rewards[0].reward.name, "Scourge Prime Blueprint");
        assert_eq!(row.rewards.last().unwrap().reward.name, "Forma Blueprint");
    }

    #[test]
    fn two_players_with_the_same_relic_draw_twice() {
        let table = table();
        let pool = squad_pool(&table, &[S14.into(), S14.into()], &Prices).unwrap();
        assert_eq!(pool.relics, ["Lith S14 Intact x2"]);
        let scourge = &pool.lines[0];
        assert_eq!(scourge.name, "Scourge Prime Blueprint");
        // 1 - 0.98^2
        assert!((scourge.chance - 3.96).abs() < 0.01, "{}", scourge.chance);
        let alone = expected(table.get(S14).unwrap(), &Prices).0;
        assert!(pool.best_pick > alone, "{}", pool.best_pick);
    }

    #[test]
    fn the_squad_pool_merges_shared_rewards_and_prices_the_best_pick() {
        let table = table();
        let pool = squad_pool(
            &table,
            &[S14.into(), B6.into(), "/Lotus/Unknown".into()],
            &Prices,
        )
        .unwrap();
        assert_eq!(pool.relics, ["Lith S14 Intact", "Axi B6 Intact"]);
        assert_eq!(pool.lines[0].name, "Scourge Prime Blueprint");
        assert_eq!(pool.lines[1].name, "Hildryn Prime Chassis Blueprint");
        let knell = pool
            .lines
            .iter()
            .find(|line| line.name == "Knell Prime Blueprint")
            .unwrap();
        assert_eq!(knell.relics, 2);
        // 1 - (1 - 0.2533)(1 - 0.11)
        assert!((knell.chance - 33.54).abs() < 0.05, "{}", knell.chance);
        assert_eq!(knell.rarity, Rarity::Common);
        // The best card is worth at least the better relic alone and at most the sum of both.
        let alone = expected(table.get(S14).unwrap(), &Prices).0;
        assert!(pool.best_pick > alone, "{}", pool.best_pick);
        assert!(pool.best_pick < alone + expected(table.get(B6).unwrap(), &Prices).0);
        assert_eq!(
            squad_pool(&table, &["/Lotus/Unknown".into()], &Prices),
            None
        );
    }

    #[test]
    fn a_single_relic_best_pick_is_its_average() {
        let table = table();
        let pool = squad_pool(&table, &[S14.into()], &Prices).unwrap();
        let alone = expected(table.get(S14).unwrap(), &Prices).0;
        assert!((pool.best_pick - alone).abs() < 0.001);
    }

    #[test]
    fn mission_relic_loads_are_read_from_the_log() {
        let line = "6540.358 Sys [Info]: ResourceLoader 0x27474690 (/Lotus/Types/Game/Projections/T4VoidProjectionHildrynPrimeDBronze) Found 19 items to load (0ms) [Heap: 1]";
        assert_eq!(loaded_projection(line), Some(B6));
        let started = "6540.567 Sys [Info]: Resloader 0x27474690 (/Lotus/Types/Game/Projections/T4VoidProjectionHildrynPrimeDBronze) starting";
        assert_eq!(loaded_projection(started), None);
        assert_eq!(
            loaded_projection("2430.347 Game [Error]: Net var VoidProjectionFlow not found"),
            None
        );
    }

    #[test]
    fn sorting_by_name_follows_the_eras() {
        let table = table();
        let mut rows = plan(&table, &[(S14.into(), 1), (B6.into(), 5)], &Prices);
        sort(&mut rows, PlanSort::Name);
        assert_eq!(rows[0].name, "Lith S14");
        sort(&mut rows, PlanSort::Count);
        assert_eq!(rows[0].name, "Axi B6");
    }

    #[test]
    fn stacks_compare_at_one_refinement_whatever_they_are_refined_to() {
        const S14_RADIANT: &str =
            "/Lotus/Types/Game/Projections/T1VoidProjectionRevenantPrimeCPlatinum";
        let table = table();
        let rows = plan(&table, &[(S14.into(), 1), (S14_RADIANT.into(), 1)], &Prices);
        let (intact, radiant) = (&rows[0], &rows[1]);
        assert!(radiant.platinum > intact.platinum, "own refinement differs");
        assert_eq!(intact.payout(Basis::Intact), radiant.payout(Basis::Intact));
        assert_eq!(
            intact.payout(Basis::Radiant),
            radiant.payout(Basis::Radiant)
        );
        assert!(intact.maxed.platinum > intact.intact.platinum);
    }

    #[test]
    fn a_second_order_settles_the_first_one_s_ties() {
        let table = table();
        let mut rows = plan(&table, &[(S14.into(), 2), (B6.into(), 2)], &Prices);
        sort_then(
            &mut rows,
            PlanSort::Count,
            Some(PlanSort::Platinum),
            Basis::Intact,
        );
        assert!(rows[0].platinum >= rows[1].platinum);
        sort_then(
            &mut rows,
            PlanSort::Count,
            Some(PlanSort::Name),
            Basis::Intact,
        );
        assert_eq!(rows[0].name, "Lith S14");
    }
}
