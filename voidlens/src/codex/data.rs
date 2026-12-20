//! The CÓDICE tab's data: DE's official drop tables, as WFCD publishes them in JSON at
//! `drops.warframestat.us/data/all.json`, flattened into one row per item and place and indexed
//! by item and by family (`Nokko` gathers `Nokko Blueprint`, `Nokko Chassis Blueprint`...).
//!
//! The download is about 7 MB; the flattened table is cached in `catalog/codex-1.json` for three
//! days (drop tables change with game updates). A failed download falls back to a stale cache.

use anyhow::{Context as _, Result};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
    time::Duration,
};

const URL: &str = "https://drops.warframestat.us/data/all.json";
const FILE: &str = "codex-1.json";
const MAX_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// What kind of place pays the drop, which also says what one attempt is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum Kind {
    /// A star chart node's rotation reward.
    Mission,
    /// A Void relic, at one refinement.
    Relic,
    /// An open world or lab bounty, per stage.
    Bounty,
    /// A special objective: Arbitrations, Duviri, Nokko's jobs, Void Storms...
    Special,
    /// A derelict or quest key mission's rotation.
    Key,
    /// Sortie's final reward.
    Sortie,
    /// An enemy's drop, per kill.
    Enemy,
    /// An object or container in the level, per one broken or opened.
    Container,
    /// A syndicate offering, bought with standing.
    Syndicate,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mission => tr!("MISIÓN", "MISSION"),
            Self::Relic => tr!("RELIQUIA", "RELIC"),
            Self::Bounty => tr!("BOUNTY", "BOUNTY"),
            Self::Special => tr!("ESPECIAL", "SPECIAL"),
            Self::Key => tr!("LLAVE", "KEY"),
            Self::Sortie => tr!("INCURSIÓN", "SORTIE"),
            Self::Enemy => tr!("ENEMIGO", "ENEMY"),
            Self::Container => tr!("CONTENEDOR", "CONTAINER"),
            Self::Syndicate => tr!("SINDICATO", "SYNDICATE"),
        }
    }

    /// What one try is, plural, for "~ 10 rotaciones".
    pub fn unit(self) -> &'static str {
        match self {
            Self::Mission | Self::Key => tr!("rotaciones", "rotations"),
            Self::Special => tr!("intentos", "tries"),
            Self::Relic => tr!("reliquias", "relics"),
            Self::Bounty => tr!("etapas", "stages"),
            Self::Sortie => tr!("incursiones", "sorties"),
            Self::Enemy => tr!("bajas", "kills"),
            Self::Container => tr!("objetos", "objects"),
            Self::Syndicate => tr!("compras", "purchases"),
        }
    }
}

/// One place an item drops at, with its odds per try.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drop {
    pub item: String,
    pub kind: Kind,
    /// Where: `Mercury/Apollodorus (Survival)`, `Axi A17 Relic`, `Nokko: Weed The Gardens Rewards`.
    pub source: String,
    /// The rotation (`A`, `B`, `C`), the bounty stage, the relic's refinement, or empty.
    pub rotation: String,
    /// `Common`, `Uncommon`, `Rare`, `Legendary`, as the tables say.
    pub rarity: String,
    /// Odds per try as a fraction: an enemy's already include its chance to drop anything.
    pub chance: f32,
    /// Standing cost, for syndicate offerings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<u32>,
    /// An event node, which may not be running now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub event: bool,
}

impl Drop {
    /// Tries one is expected to need: `1 / chance`.
    pub fn expected(&self) -> f32 {
        if self.chance <= 0. {
            f32::INFINITY
        } else {
            1. / self.chance
        }
    }

    /// Tries after which the drop is nearly guaranteed (99.9% sure), with how far that moves
    /// between 99% and 99.99% sure: the wiki's "65 ± 21" for a 10% drop.
    pub fn nearly_guaranteed(&self) -> Option<(u32, u32)> {
        tries_for(self.chance)
    }

    /// The relic's name without the refinement (`Axi A17 Relic`), for a relic drop.
    pub fn relic(&self) -> Option<&str> {
        (self.kind == Kind::Relic).then_some(self.source.as_str())
    }
}

/// See [`Drop::nearly_guaranteed`].
pub fn tries_for(chance: f32) -> Option<(u32, u32)> {
    if chance >= 1. {
        return Some((1, 0));
    }
    if chance <= 0. {
        return None;
    }
    let miss = f64::from(1. - chance).ln();
    let tries = |sure: f64| (1. - sure).ln() / miss;
    let spread = (tries(0.9999) - tries(0.99)) / 2.;
    Some((tries(0.999).floor() as u32, spread.floor() as u32))
}

/// The whole table and its indexes.
#[derive(Default, Serialize, Deserialize)]
pub struct Codex {
    pub drops: Vec<Drop>,
    #[serde(skip)]
    by_item: HashMap<String, Vec<usize>>,
    /// Family name -> its items, sorted.
    #[serde(skip)]
    families: BTreeMap<String, Vec<String>>,
    /// Family name lowercased, for the search, in the same order as `families`.
    #[serde(skip)]
    search: Vec<(String, String)>,
    /// Catalog items the tables never name (fixed rewards, vendors, crafting): searchable, with
    /// no drops of their own.
    #[serde(skip)]
    extra: Vec<String>,
}

/// Part names a family's items end with, longest first so `Neuroptics Blueprint` wins over
/// `Blueprint`.
const PARTS: &[&str] = &[
    " Neuroptics Blueprint",
    " Chassis Blueprint",
    " Systems Blueprint",
    " Harness Blueprint",
    " Wings Blueprint",
    " Cerebrum Blueprint",
    " Carapace Blueprint",
    " Barrel Blueprint",
    " Receiver Blueprint",
    " Stock Blueprint",
    " Blade Blueprint",
    " Handle Blueprint",
    " Hilt Blueprint",
    " Grip Blueprint",
    " String Blueprint",
    " Link Blueprint",
    " Head Blueprint",
    " Upper Limb Blueprint",
    " Lower Limb Blueprint",
    " Guard Blueprint",
    " Chain Blueprint",
    " Pouch Blueprint",
    " Stars Blueprint",
    " Disc Blueprint",
    " Ornament Blueprint",
    " Gauntlet Blueprint",
    " Boot Blueprint",
    " Band Blueprint",
    " Buckle Blueprint",
    " Neuroptics",
    " Chassis",
    " Systems",
    " Harness",
    " Wings",
    " Cerebrum",
    " Carapace",
    " Barrel",
    " Receiver",
    " Stock",
    " Blade",
    " Handle",
    " Hilt",
    " Grip",
    " String",
    " Link",
    " Head",
    " Upper Limb",
    " Lower Limb",
    " Guard",
    " Chain",
    " Pouch",
    " Stars",
    " Disc",
    " Ornament",
    " Gauntlet",
    " Boot",
    " Band",
    " Buckle",
    " Blueprint",
];

/// The family an item belongs to (`Nokko` for `Nokko Chassis Blueprint`) and its part's name
/// (`Chassis Blueprint`), or the item itself as its own family with an empty part.
pub fn family(item: &str) -> (&str, &str) {
    // `300X Ferrite` is Ferrite, `2X Forma Blueprint` Forma's blueprint.
    let item = strip_quantity(item).unwrap_or(item);
    for part in PARTS {
        if let Some(stem) = item.strip_suffix(part)
            && !stem.is_empty()
        {
            return (stem, &part[1..]);
        }
    }
    (item, "")
}

/// The name after a quantity the tables put before it (`300X Ferrite` -> `Ferrite`).
pub fn strip_quantity(item: &str) -> Option<&str> {
    let (count, rest) = item.split_once("X ")?;
    (!count.is_empty() && count.chars().all(|c| c.is_ascii_digit() || c == ',') && !rest.is_empty())
        .then_some(rest)
}

impl Codex {
    pub fn new(drops: Vec<Drop>) -> Self {
        let mut codex = Self {
            drops,
            ..Self::default()
        };
        codex.index();
        codex
    }

    fn index(&mut self) {
        self.by_item.clear();
        self.families.clear();
        for (position, drop) in self.drops.iter().enumerate() {
            self.by_item
                .entry(drop.item.clone())
                .or_default()
                .push(position);
        }
        for item in self.by_item.keys().chain(&self.extra) {
            let (family, _) = family(item);
            self.families
                .entry(family.to_string())
                .or_default()
                .push(item.clone());
        }
        for items in self.families.values_mut() {
            items.sort();
            items.dedup();
        }
        self.search = self
            .families
            .keys()
            .map(|family| (crate::names::normalize(family), family.clone()))
            .collect();
    }

    /// Add catalog names the tables do not have, so the search finds them too.
    pub fn add_names(&mut self, names: impl IntoIterator<Item = String>) {
        self.extra = names
            .into_iter()
            .filter(|name| !self.by_item.contains_key(name))
            .collect();
        self.index();
    }

    /// Families matching every word of `query`, in English or in the app's language, without
    /// minding accents, best first: an exact name, then those starting with it, then by name
    /// length. At most `limit`.
    pub fn find(&self, query: &str, limit: usize) -> Vec<&str> {
        let query = crate::names::normalize(query.trim());
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return Vec::new();
        }
        let rank_of = |name: &str| -> Option<(u8, usize)> {
            if !words.iter().all(|word| name.contains(word)) {
                return None;
            }
            let rank = if name == query {
                0
            } else if name.starts_with(&query) {
                1
            } else if name.split_whitespace().any(|w| w.starts_with(words[0])) {
                2
            } else {
                3
            };
            Some((rank, name.len()))
        };
        let mut found: Vec<(u8, usize, &str)> = self
            .search
            .iter()
            .filter_map(|(lower, family)| {
                let local = crate::names::item(family);
                let translated = (local != *family)
                    .then(|| rank_of(&crate::names::normalize(&local)))
                    .flatten();
                let best = match (rank_of(lower), translated) {
                    (Some(a), Some(b)) => a.min(b),
                    (a, b) => a.or(b)?,
                };
                Some((best.0, best.1, family.as_str()))
            })
            .collect();
        found.sort();
        found.into_iter().take(limit).map(|(_, _, f)| f).collect()
    }

    /// The items of a family, sorted by name.
    pub fn items(&self, family: &str) -> &[String] {
        self.families.get(family).map_or(&[], Vec::as_slice)
    }

    /// The family's items the tables name: those with somewhere to drop.
    pub fn dropping(&self, family: &str) -> impl Iterator<Item = &String> {
        self.items(family)
            .iter()
            .filter(|item| self.by_item.contains_key(item.as_str()))
    }

    /// Every drop of an item.
    pub fn drops_of(&self, item: &str) -> impl Iterator<Item = &Drop> {
        self.by_item
            .get(item)
            .into_iter()
            .flatten()
            .map(|&position| &self.drops[position])
    }

    /// Every drop of a family's items, most likely per try first.
    pub fn family_drops(&self, family: &str) -> Vec<&Drop> {
        let mut drops: Vec<&Drop> = self
            .items(family)
            .iter()
            .flat_map(|item| self.drops_of(item))
            .collect();
        drops.sort_by(|a, b| b.chance.total_cmp(&a.chance).then(a.item.cmp(&b.item)));
        drops
    }

    /// Where a relic (`Axi A17 Relic`) drops, most likely first. Empty when it is vaulted.
    pub fn relic_sources(&self, relic: &str) -> Vec<&Drop> {
        let mut drops: Vec<&Drop> = self.drops_of(relic).collect();
        drops.sort_by(|a, b| b.chance.total_cmp(&a.chance));
        drops
    }

    /// The star chart places a node name stands for (`Mot` -> `Void/Mot (Survival)`), for where
    /// an enemy is met. Empty when the tables have no such node (an open world, a hub).
    pub fn node_sources(&self, node: &str) -> Vec<&str> {
        let mut found: Vec<&str> = self
            .drops
            .iter()
            .filter(|drop| drop.kind == Kind::Mission)
            .map(|drop| drop.source.as_str())
            .filter(|source| {
                source.split_once('/').is_some_and(|(_, rest)| {
                    let name = rest.split_once(" (").map_or(rest, |(name, _)| name);
                    name.eq_ignore_ascii_case(node)
                })
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Whether a relic drops nowhere now.
    pub fn vaulted(&self, relic: &str) -> bool {
        !self.by_item.contains_key(relic)
    }

    pub fn len(&self) -> usize {
        self.drops.len()
    }

    pub fn family_count(&self) -> usize {
        self.families.len()
    }
}

/// A chance the tables give as a number or as a string (`"5.00"`), in percent.
fn percent<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Number(number) => number.as_f64().unwrap_or(0.) as f32,
        Value::String(text) => text.trim().parse().unwrap_or(0.),
        _ => 0.,
    })
}

#[derive(Deserialize)]
struct Reward {
    #[serde(alias = "modName", alias = "item")]
    #[serde(rename = "itemName")]
    item: Option<String>,
    #[serde(default)]
    rarity: String,
    #[serde(deserialize_with = "percent", default)]
    chance: f32,
    #[serde(default)]
    rotation: Option<String>,
    #[serde(default)]
    stage: Option<String>,
    #[serde(default)]
    place: Option<String>,
    #[serde(default)]
    standing: Option<u32>,
}

/// Rewards by rotation (`{"A": [...]}`) or one list for a mission with none.
#[derive(Deserialize)]
#[serde(untagged)]
enum Rotations {
    By(BTreeMap<String, Vec<Reward>>),
    One(Vec<Reward>),
}

impl Rotations {
    fn each(self) -> Vec<(String, Reward)> {
        match self {
            Self::By(map) => map
                .into_iter()
                .flat_map(|(rotation, rewards)| {
                    rewards.into_iter().map(move |r| (rotation.clone(), r))
                })
                .collect(),
            Self::One(rewards) => rewards.into_iter().map(|r| (String::new(), r)).collect(),
        }
    }
}

fn no_rewards() -> Rotations {
    Rotations::One(Vec::new())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mission {
    #[serde(default)]
    game_mode: String,
    #[serde(default)]
    is_event: bool,
    #[serde(default = "no_rewards")]
    rewards: Rotations,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Relic {
    #[serde(default)]
    tier: String,
    #[serde(default)]
    relic_name: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    rewards: Vec<Reward>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Named {
    #[serde(
        alias = "keyName",
        alias = "bountyLevel",
        alias = "enemyName",
        alias = "source"
    )]
    #[serde(default)]
    objective_name: String,
    #[serde(default)]
    rewards: Option<Rotations>,
    #[serde(default)]
    items: Option<Vec<Reward>>,
    #[serde(default)]
    mods: Option<Vec<Reward>>,
    #[serde(default, deserialize_with = "percent")]
    enemy_mod_drop_chance: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct All {
    #[serde(default)]
    mission_rewards: BTreeMap<String, BTreeMap<String, Mission>>,
    #[serde(default)]
    relics: Vec<Relic>,
    #[serde(default)]
    transient_rewards: Vec<Named>,
    #[serde(default)]
    key_rewards: Vec<Named>,
    #[serde(default)]
    sortie_rewards: Vec<Reward>,
    #[serde(default)]
    enemy_mod_tables: Vec<Named>,
    #[serde(default)]
    enemy_blueprint_tables: Vec<Named>,
    #[serde(default)]
    cetus_bounty_rewards: Vec<Named>,
    #[serde(default)]
    solaris_bounty_rewards: Vec<Named>,
    #[serde(default)]
    deimos_rewards: Vec<Named>,
    #[serde(default)]
    zariman_rewards: Vec<Named>,
    #[serde(default)]
    entrati_lab_rewards: Vec<Named>,
    #[serde(default)]
    hex_rewards: Vec<Named>,
    #[serde(default)]
    syndicates: BTreeMap<String, Vec<Reward>>,
    #[serde(default)]
    resource_by_avatar: Vec<Named>,
    #[serde(default)]
    additional_item_by_avatar: Vec<Named>,
}

/// Collapses runs of spaces (`Level  55 - 60` in the tables).
fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Flattens WFCD's `all.json` into drops.
pub fn parse(bytes: &[u8]) -> Result<Vec<Drop>> {
    let all: All = serde_json::from_slice(bytes).context("reading the drop tables")?;
    let mut drops = Vec::new();
    let mut push = |item: Option<String>,
                    kind: Kind,
                    source: String,
                    rotation: String,
                    reward: &Reward,
                    chance: f32,
                    event: bool| {
        let Some(item) = item.map(|item| tidy(&item)).filter(|item| !item.is_empty()) else {
            return;
        };
        drops.push(Drop {
            item,
            kind,
            source,
            rotation,
            rarity: reward.rarity.clone(),
            chance: (chance / 100.).clamp(0., 1.),
            standing: reward.standing,
            event,
        });
    };

    for (planet, nodes) in all.mission_rewards {
        for (node, mission) in nodes {
            let node = tidy(&node);
            let source = if mission.game_mode.is_empty() || node.contains('(') {
                format!("{planet}/{node}")
            } else {
                format!("{planet}/{node} ({})", mission.game_mode)
            };
            for (rotation, reward) in mission.rewards.each() {
                let chance = reward.chance;
                push(
                    reward.item.clone(),
                    Kind::Mission,
                    source.clone(),
                    rotation,
                    &reward,
                    chance,
                    mission.is_event,
                );
            }
        }
    }

    for relic in all.relics {
        let source = tidy(&format!("{} {} Relic", relic.tier, relic.relic_name));
        for reward in &relic.rewards {
            push(
                reward.item.clone(),
                Kind::Relic,
                source.clone(),
                relic.state.clone(),
                reward,
                reward.chance,
                false,
            );
        }
    }

    let rotated =
        |tables: Vec<Named>,
         kind: Kind,
         drops: &mut Vec<(Option<String>, Kind, String, String, Reward)>| {
            for table in tables {
                let source = tidy(&table.objective_name);
                for (rotation, reward) in table.rewards.map(Rotations::each).unwrap_or_default() {
                    let rotation = match (reward.rotation.as_deref(), reward.stage.as_deref()) {
                        (_, Some(stage)) if !rotation.is_empty() => format!("{rotation} · {stage}"),
                        (_, Some(stage)) => stage.to_string(),
                        (Some(own), None) if rotation.is_empty() => own.to_string(),
                        _ => rotation,
                    };
                    drops.push((reward.item.clone(), kind, source.clone(), rotation, reward));
                }
            }
        };
    let mut staged = Vec::new();
    rotated(all.transient_rewards, Kind::Special, &mut staged);
    rotated(all.key_rewards, Kind::Key, &mut staged);
    for tables in [
        all.cetus_bounty_rewards,
        all.solaris_bounty_rewards,
        all.deimos_rewards,
        all.zariman_rewards,
        all.entrati_lab_rewards,
        all.hex_rewards,
    ] {
        rotated(tables, Kind::Bounty, &mut staged);
    }
    for (item, kind, source, rotation, reward) in staged {
        let chance = reward.chance;
        push(item, kind, source, rotation, &reward, chance, false);
    }

    for reward in &all.sortie_rewards {
        push(
            reward.item.clone(),
            Kind::Sortie,
            "Sortie".to_string(),
            String::new(),
            reward,
            reward.chance,
            false,
        );
    }

    for table in all.enemy_mod_tables {
        let source = tidy(&table.objective_name);
        let any = table.enemy_mod_drop_chance;
        for reward in table.mods.iter().flatten() {
            push(
                reward.item.clone(),
                Kind::Enemy,
                source.clone(),
                String::new(),
                reward,
                reward.chance * any / 100.,
                false,
            );
        }
    }
    for table in all.enemy_blueprint_tables {
        let source = tidy(&table.objective_name);
        for reward in table.items.iter().flatten() {
            push(
                reward.item.clone(),
                Kind::Enemy,
                source.clone(),
                String::new(),
                reward,
                reward.chance,
                false,
            );
        }
    }
    for table in all
        .resource_by_avatar
        .into_iter()
        .chain(all.additional_item_by_avatar)
    {
        let source = tidy(&table.objective_name);
        for reward in table.items.iter().flatten() {
            push(
                reward.item.clone(),
                Kind::Container,
                source.clone(),
                String::new(),
                reward,
                reward.chance,
                false,
            );
        }
    }

    for (syndicate, offerings) in all.syndicates {
        for reward in &offerings {
            let rank = reward
                .place
                .as_deref()
                .and_then(|place| place.split_once(", "))
                .map(|(_, rank)| tidy(rank))
                .unwrap_or_default();
            push(
                reward.item.clone(),
                Kind::Syndicate,
                syndicate.clone(),
                rank,
                reward,
                reward.chance,
                false,
            );
        }
    }

    // The tables repeat some rows (keys list a reward twice): keep one.
    let mut seen = std::collections::HashSet::new();
    drops.retain(|drop| {
        seen.insert((
            drop.item.clone(),
            drop.source.clone(),
            drop.rotation.clone(),
            drop.chance.to_bits(),
        ))
    });
    Ok(drops)
}

/// Reads only the cached table; no network.
pub fn load(dir: &Path) -> Option<Codex> {
    let bytes = fs::read(dir.join("catalog").join(FILE)).ok()?;
    let mut codex: Codex = serde_json::from_slice(&bytes).ok()?;
    codex.index();
    Some(codex)
}

/// The cached table when younger than three days, else downloaded again. A failed download
/// falls back to the stale cache when there is one.
pub fn refresh(dir: &Path) -> Result<Codex> {
    let path = dir.join("catalog").join(FILE);
    let fresh = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && let Some(codex) = load(dir) {
        return Ok(codex);
    }
    match download() {
        Ok(drops) => {
            let codex = Codex::new(drops);
            if let Err(error) = write_cache(&path, &codex) {
                log::warn!("could not write the drop table cache: {error}");
            }
            Ok(codex)
        }
        Err(error) => load(dir).ok_or(error),
    }
}

fn download() -> Result<Vec<Drop>> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(90))
        .build()?;
    let bytes = client
        .get(URL)
        .send()?
        .error_for_status()?
        .bytes()
        .context("downloading the drop tables")?;
    parse(&bytes)
}

fn write_cache(path: &Path, codex: &Codex) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(codex)?)?;
    fs::rename(temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &str = r#"{
        "missionRewards": {
            "Jupiter": {
                "The Ropalolyst": {"gameMode": "Assassination", "isEvent": false, "rewards": [
                    {"itemName": "Wisp Neuroptics Blueprint", "rarity": "Uncommon", "chance": 25.81}
                ]},
                "Io": {"gameMode": "Defense", "isEvent": false, "rewards": {
                    "A": [{"itemName": "Axi A17 Relic", "rarity": "Rare", "chance": 10}],
                    "C": [{"itemName": "Axi A17 Relic", "rarity": "Rare", "chance": 20}]
                }}
            }
        },
        "relics": [
            {"tier": "Axi", "relicName": "A17", "state": "Intact", "rewards": [
                {"itemName": "Wisp Prime Systems Blueprint", "rarity": "Uncommon", "chance": 25.33}
            ]},
            {"tier": "Axi", "relicName": "B7", "state": "Radiant", "rewards": [
                {"itemName": "Wisp Prime Systems Blueprint", "rarity": "Uncommon", "chance": 16.67}
            ]}
        ],
        "transientRewards": [
            {"objectiveName": "Nokko: Weed The Gardens Rewards", "rewards": [
                {"rotation": "C", "itemName": "Nokko Neuroptics Blueprint", "rarity": "Uncommon", "chance": 10},
                {"rotation": "B", "itemName": "Nokko Neuroptics Blueprint", "rarity": "Rare", "chance": 2.5},
                {"rotation": "C", "itemName": "Nokko Blueprint", "rarity": "Rare", "chance": 5}
            ]}
        ],
        "keyRewards": [
            {"keyName": "Recover The Orokin Archive", "rewards": {"A": [
                {"itemName": "Vitality", "rarity": "Uncommon", "chance": 15.18},
                {"itemName": "Vitality", "rarity": "Uncommon", "chance": 15.18}
            ]}}
        ],
        "sortieRewards": [{"itemName": "Riven Mod", "rarity": "Rare", "chance": 8}],
        "enemyModTables": [
            {"enemyName": "Scaldra Screamer", "enemyModDropChance": "50.00", "mods": [
                {"modName": "Arcane Bellicose", "rarity": "Uncommon", "chance": 12.5}
            ]}
        ],
        "enemyBlueprintTables": [
            {"enemyName": "Aurax Atloc Raknoid", "items": [
                {"itemName": "Ambassador Barrel Blueprint", "rarity": "Common", "chance": 33.33}
            ], "mods": []}
        ],
        "cetusBountyRewards": [
            {"bountyLevel": "Level  5 - 15 Cetus Bounty", "rewards": {"A": [
                {"itemName": "Redirection", "rarity": "Uncommon", "chance": 20, "stage": "Stage 1"}
            ]}}
        ],
        "syndicates": {"Steel Meridian": [
            {"item": "Armada Sigil", "chance": 100, "rarity": "Common", "place": "Steel Meridian, Brave", "standing": 5000}
        ]},
        "resourceByAvatar": [
            {"source": "Techrot Motherboard Cluster", "items": [
                {"item": "Techrot Motherboard", "rarity": "Common", "chance": 100}
            ]}
        ]
    }"#;

    fn codex() -> Codex {
        Codex::new(parse(ALL.as_bytes()).unwrap())
    }

    #[test]
    fn every_table_flattens_with_its_odds() {
        let codex = codex();
        let find = |item: &str| codex.drops_of(item).collect::<Vec<_>>();

        let wisp = find("Wisp Neuroptics Blueprint");
        assert_eq!(wisp[0].source, "Jupiter/The Ropalolyst (Assassination)");
        assert_eq!(wisp[0].rotation, "");
        assert!((wisp[0].chance - 0.2581).abs() < 1e-6);

        let systems = find("Wisp Prime Systems Blueprint");
        assert_eq!(systems.len(), 2);
        assert_eq!(systems[0].kind, Kind::Relic);
        assert_eq!(systems[0].source, "Axi A17 Relic");
        assert_eq!(systems[0].rotation, "Intact");

        let nokko = find("Nokko Neuroptics Blueprint");
        assert_eq!(nokko.len(), 2);
        assert_eq!(nokko[0].kind, Kind::Special);
        assert_eq!(nokko[0].rotation, "C");

        // Duplicates are dropped.
        assert_eq!(find("Vitality").len(), 1);
        assert_eq!(find("Vitality")[0].rotation, "A");

        // An enemy's mod odds include its chance to drop one.
        assert!((find("Arcane Bellicose")[0].chance - 0.0625).abs() < 1e-6);
        assert_eq!(find("Ambassador Barrel Blueprint")[0].kind, Kind::Enemy);

        let redirection = find("Redirection");
        assert_eq!(redirection[0].source, "Level 5 - 15 Cetus Bounty");
        assert_eq!(redirection[0].rotation, "A · Stage 1");
        assert_eq!(redirection[0].kind, Kind::Bounty);

        let sigil = find("Armada Sigil");
        assert_eq!(sigil[0].standing, Some(5000));
        assert_eq!(sigil[0].rotation, "Brave");
        assert_eq!(find("Riven Mod")[0].kind, Kind::Sortie);
        assert_eq!(find("Techrot Motherboard")[0].kind, Kind::Container);
    }

    #[test]
    fn families_gather_parts_and_search_finds_them() {
        let codex = codex();
        assert_eq!(
            codex.items("Nokko"),
            ["Nokko Blueprint", "Nokko Neuroptics Blueprint"]
        );
        assert_eq!(
            family("Wisp Prime Systems Blueprint"),
            ("Wisp Prime", "Systems Blueprint")
        );
        assert_eq!(family("Vitality"), ("Vitality", ""));
        assert_eq!(family("300X Ferrite"), ("Ferrite", ""));
        assert_eq!(family("2X Forma Blueprint"), ("Forma", "Blueprint"));
        assert_eq!(family("Lex Prime"), ("Lex Prime", ""));
        assert_eq!(strip_quantity("Excalibur X Ray"), None);
        assert_eq!(codex.find("nok", 10), ["Nokko"]);
        assert_eq!(codex.find("wisp", 10), ["Wisp", "Wisp Prime"]);
        assert_eq!(codex.find("prime wisp", 10), ["Wisp Prime"]);
        assert!(codex.find("  ", 10).is_empty());
        let drops = codex.family_drops("Nokko");
        assert_eq!(drops.len(), 3);
        assert!(drops[0].chance >= drops[1].chance);
    }

    #[test]
    fn catalog_names_without_drops_are_found() {
        let mut codex = codex();
        codex.add_names(["Voidplume Quill".to_string(), "Nokko Blueprint".to_string()]);
        assert_eq!(codex.find("quill", 10), ["Voidplume Quill"]);
        assert!(codex.family_drops("Voidplume Quill").is_empty());
        assert_eq!(codex.items("Nokko").len(), 2);
        codex.add_names(["Nokko".to_string()]);
        assert_eq!(codex.items("Nokko").len(), 3);
        assert_eq!(codex.dropping("Nokko").count(), 2);
    }

    #[test]
    fn relics_lead_to_where_they_drop() {
        let codex = codex();
        let sources = codex.relic_sources("Axi A17 Relic");
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].rotation, "C");
        assert!(!codex.vaulted("Axi A17 Relic"));
        assert!(codex.vaulted("Axi B7 Relic"));
    }

    #[test]
    fn nodes_lead_to_their_star_chart_places() {
        let codex = codex();
        assert_eq!(codex.node_sources("io"), ["Jupiter/Io (Defense)"]);
        assert_eq!(
            codex.node_sources("The Ropalolyst"),
            ["Jupiter/The Ropalolyst (Assassination)"]
        );
        assert!(codex.node_sources("Orb Vallis").is_empty());
    }

    #[test]
    fn odds_read_like_the_wiki() {
        // 10%: ~10 tries, 65 ± 21 nearly guaranteed; 2.5%: 272 ± 90.
        assert_eq!(tries_for(0.10), Some((65, 21)));
        assert_eq!(tries_for(0.025), Some((272, 90)));
        assert_eq!(tries_for(1.0), Some((1, 0)));
        assert_eq!(tries_for(0.0), None);
    }

    #[test]
    fn cache_round_trips_with_its_indexes() {
        let dir = std::env::temp_dir().join(format!("voidlens-codex-{}", std::process::id()));
        let path = dir.join("catalog").join(FILE);
        write_cache(&path, &codex()).unwrap();
        let read = load(&dir).unwrap();
        assert_eq!(read.items("Nokko").len(), 2);
        assert_eq!(read.len(), codex().len());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "downloads the live drop tables"]
    fn live_tables_parse() {
        let drops = download().unwrap();
        let codex = Codex::new(drops);
        println!("{} drops, {} families", codex.len(), codex.family_count());
        for drop in codex.family_drops("Nokko") {
            println!("{drop:?}");
        }
        assert!(codex.len() > 30_000);
    }
}
