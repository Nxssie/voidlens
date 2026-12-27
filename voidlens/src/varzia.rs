//! Varzia's Prime Resurgence: what she sells for Aya now, what comes next and what she has sold
//! before, from warframestat.us. Cached under `catalog/varzia.json`; the relics of each rotation
//! come from the relic table already on disk, whose paths carry the rotation's frames.

use crate::relic_plan::{Rarity, Refinement, Relic, Table};
use serde::Deserialize;
use std::{collections::HashMap, fs, io::Read, path::Path, time::Duration};
use warframe_domain::MasteryMark;

const URL: &str = "https://api.warframestat.us/pc/vaultTrader?language=en";
const FILE: &str = "catalog/varzia.json";
const MAX_AGE: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_BYTES: u64 = 2_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// The frames whose Prime sets are on sale, as the pack names them.
    Frames(Vec<String>),
    /// The end-of-year event, which brings several old rotations back at once.
    LastChance,
    Other(String),
}

impl Offer {
    fn read(path: &str, item: &str) -> Self {
        let file = path.rsplit('/').next().unwrap_or_default();
        if file.starts_with("LastChance") {
            return Self::LastChance;
        }
        file.strip_prefix("MPV")
            .and_then(|pack| {
                pack.strip_suffix("PrimeDualPack")
                    .or_else(|| pack.strip_suffix("PrimeSinglePack"))
            })
            .map(words)
            .filter(|frames| !frames.is_empty())
            .map_or_else(|| Self::Other(item.to_owned()), Self::Frames)
    }

    pub fn label(&self) -> String {
        match self {
            Self::Frames(frames) => frames.join(" + "),
            Self::LastChance => tr!("Evento Last Chance", "Last Chance event").to_owned(),
            Self::Other(name) => name.clone(),
        }
    }
}

/// `SevagothHydroid` as `Sevagoth`, `Hydroid`.
fn words(joined: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for c in joined.chars() {
        match words.last_mut() {
            Some(word) if !c.is_uppercase() => word.push(c),
            _ => words.push(c.to_string()),
        }
    }
    words
}

/// Dates are the feed's own `2027-01-07T19:20:00.000Z`, which compare in order as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rotation {
    pub start: String,
    pub end: String,
    pub offer: Offer,
}

#[derive(Clone, Debug, Default)]
pub struct Schedule {
    /// Oldest first.
    rotations: Vec<Rotation>,
    /// The relics on sale when the feed was read, and when that offer ends.
    relics: Vec<String>,
    relics_end: String,
}

#[derive(Deserialize)]
struct Feed {
    expiry: String,
    #[serde(rename = "initialStart")]
    initial_start: String,
    #[serde(default)]
    inventory: Vec<FeedItem>,
    schedule: Vec<FeedRotation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedItem {
    unique_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedRotation {
    expiry: String,
    #[serde(default)]
    item: String,
    #[serde(default)]
    unique_name: String,
}

impl Schedule {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut feed: Feed = serde_json::from_slice(bytes).ok()?;
        feed.schedule.sort_by(|a, b| a.expiry.cmp(&b.expiry));
        // The feed only says when each rotation ends: it starts when the one before it does.
        let mut start = feed.initial_start;
        let rotations = feed
            .schedule
            .into_iter()
            .map(|entry| Rotation {
                start: std::mem::replace(&mut start, entry.expiry.clone()),
                offer: Offer::read(&entry.unique_name, &entry.item),
                end: entry.expiry,
            })
            .collect::<Vec<_>>();
        (!rotations.is_empty()).then(|| Self {
            rotations,
            relics: feed
                .inventory
                .into_iter()
                .filter(|item| item.unique_name.contains("/Projections/"))
                .map(|item| item.unique_name.replacen("/StoreItems/", "/", 1))
                .collect(),
            relics_end: feed.expiry,
        })
    }

    pub fn current(&self, now: &str) -> Option<&Rotation> {
        self.rotations
            .iter()
            .find(|r| r.start.as_str() <= now && now < r.end.as_str())
    }

    pub fn next(&self, now: &str) -> Option<&Rotation> {
        self.rotations.iter().find(|r| r.start.as_str() > now)
    }

    /// Each set she has sold before, the most recent first, with every time she sold it. The
    /// events are left out: the feed does not say what they carried.
    pub fn past(&self, now: &str) -> Vec<Past> {
        let mut past: Vec<Past> = Vec::new();
        for rotation in self
            .rotations
            .iter()
            .rev()
            .filter(|r| r.end.as_str() <= now)
        {
            let Offer::Frames(frames) = &rotation.offer else {
                continue;
            };
            let run = (rotation.start.clone(), rotation.end.clone());
            match past.iter_mut().find(|p| same_set(&p.frames, frames)) {
                Some(known) => known.runs.push(run),
                None => past.push(Past {
                    frames: frames.clone(),
                    runs: vec![run],
                }),
            }
        }
        past
    }

    /// The intact relics of a rotation: what the feed lists for the one it was read in, and the
    /// relic table's match by frames for any other.
    pub fn relics<'a>(&self, rotation: &Rotation, table: &'a Table) -> Vec<&'a Relic> {
        if rotation.end == self.relics_end && !self.relics.is_empty() {
            return self
                .relics
                .iter()
                .filter_map(|path| table.refined(path, Refinement::Intact))
                .collect();
        }
        match &rotation.offer {
            Offer::Frames(frames) => set_relics(frames, table),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Past {
    pub frames: Vec<String>,
    /// Start and end of each time, the most recent first.
    pub runs: Vec<(String, String)>,
}

/// The pack and the relics can name the same two frames in either order.
fn same_set(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|frame| b.contains(frame))
}

/// The resurgence relics of these frames: `…T1VoidProjectionSevagothHydroidVaultABronze`.
pub fn set_relics<'a>(frames: &[String], table: &'a Table) -> Vec<&'a Relic> {
    table
        .iter()
        .filter(|relic| relic.refinement == Refinement::Intact)
        .filter(|relic| {
            relic
                .path
                .split_once("VoidProjection")
                .and_then(|(_, rest)| rest.split_once("Vault"))
                .is_some_and(|(set, _)| same_set(&words(set), frames))
        })
        .collect()
}

/// What the player holds, to tell the parts they lack.
#[derive(Default)]
pub struct Holdings {
    /// Everything but relics, by name.
    pub items: HashMap<String, u32>,
    /// Relics by name without refinement: `Lith S20`.
    pub relics: HashMap<String, u32>,
}

impl Holdings {
    fn count(&self, reward: &str) -> u32 {
        self.items
            .get(reward)
            .or_else(|| self.items.get(reward.strip_suffix(" Blueprint")?))
            .copied()
            .unwrap_or(0)
    }

    /// Whether the player still needs this reward. Mastery decides when it is known; otherwise
    /// a part counts as lacking when neither it nor the finished item is held.
    fn lacks(&self, reward: &str, mark: Option<&MasteryMark>) -> bool {
        // Forma and the like are not part of any set.
        let Some((item, _)) = reward.split_once(" Prime ") else {
            return false;
        };
        match mark {
            Some(MasteryMark::Mastered | MasteryMark::Built { .. } | MasteryMark::InFoundry) => {
                false
            }
            Some(MasteryMark::Unmastered {
                subject: None,
                parts,
                ..
            }) => parts
                .iter()
                .find(|part| part.this)
                .map_or_else(|| self.count(reward) == 0, |part| part.held < part.uses),
            // Needed as an ingredient of something else: another whole copy has to be built.
            Some(MasteryMark::Unmastered { .. }) => self.count(reward) == 0,
            _ => self.count(reward) == 0 && self.count(&format!("{item} Prime")) == 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub name: String,
    pub rarity: Rarity,
    pub chance: f32,
    pub lacking: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub name: String,
    /// Copies of the relic held, at any refinement.
    pub held: u32,
    /// Rarest first.
    pub lines: Vec<Line>,
}

impl Card {
    pub fn lacking(&self) -> usize {
        self.lines.iter().filter(|line| line.lacking).count()
    }
}

/// The relics with the most parts the player lacks first.
pub fn cards(
    mut relics: Vec<&Relic>,
    holdings: &Holdings,
    mark: impl Fn(&str) -> Option<MasteryMark>,
) -> Vec<Card> {
    relics.sort_by(|a, b| (a.era, &a.name).cmp(&(b.era, &b.name)));
    let mut cards = relics
        .into_iter()
        .map(|relic| {
            let mut lines = relic
                .rewards
                .iter()
                .map(|reward| Line {
                    lacking: holdings.lacks(&reward.name, mark(&reward.name).as_ref()),
                    name: reward.name.clone(),
                    rarity: reward.rarity,
                    chance: reward.chance,
                })
                .collect::<Vec<_>>();
            lines.sort_by_key(|line| std::cmp::Reverse(line.rarity));
            Card {
                held: holdings.relics.get(&relic.name).copied().unwrap_or(0),
                name: relic.name.clone(),
                lines,
            }
        })
        .collect::<Vec<_>>();
    cards.sort_by_key(|card| std::cmp::Reverse(card.lacking()));
    cards
}

/// Now, in the feed's format as far as it matters for comparing.
pub fn now() -> String {
    crate::report::utc_civil(crate::report::now())
        .chars()
        .take(19)
        .collect::<String>()
        .replace(' ', "T")
}

/// Whole days from one date to another; the time of day is ignored.
pub fn days_between(from: &str, to: &str) -> Option<i64> {
    Some(day_number(to)? - day_number(from)?)
}

fn day_number(date: &str) -> Option<i64> {
    let mut fields = date.get(..10)?.split('-').map(|f| f.parse::<i64>().ok());
    let (year, month, day) = (fields.next()??, fields.next()??, fields.next()??);
    let year = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    Some(365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + of_year)
}

pub fn cached(dir: &Path) -> Option<Schedule> {
    Schedule::parse(&fs::read(dir.join(FILE)).ok()?)
}

/// The cached schedule while it is fresh and its rotation still stands, else a download, else
/// whatever cache there is.
pub fn load(dir: &Path) -> Option<Schedule> {
    load_with(dir, &now(), download)
}

fn load_with(
    dir: &Path,
    now: &str,
    download: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<Schedule> {
    let path = dir.join(FILE);
    let cache = cached(dir);
    let fresh = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && cache.as_ref().is_some_and(|c| now < c.relics_end.as_str()) {
        return cache;
    }
    let Some((bytes, schedule)) = download().and_then(|bytes| {
        let schedule = Schedule::parse(&bytes)?;
        Some((bytes, schedule))
    }) else {
        return cache;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let temp = path.with_extension("tmp");
    if fs::write(&temp, &bytes).is_ok() {
        let _ = fs::rename(temp, &path);
    }
    Some(schedule)
}

fn download() -> Option<Vec<u8>> {
    let response = reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()
        .ok()?
        .get(URL)
        .send()
        .ok()?
        .error_for_status()
        .ok()?;
    let mut bytes = Vec::new();
    response.take(MAX_BYTES).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use warframe_domain::SetPart;

    const FEED: &str = r#"{
      "expiry":"2027-01-07T19:20:00.000Z","initialStart":"2026-01-01T00:00:00.000Z",
      "inventory":[
        {"uniqueName":"/Lotus/StoreItems/Powersuits/Wraith/SevagothPrime","item":"Sevagoth Prime"},
        {"uniqueName":"/Lotus/StoreItems/Types/Game/Projections/T1VoidProjectionSevagothHydroidVaultABronze","item":"T1"}],
      "schedule":[
        {"expiry":"2026-02-01T18:00:00.000Z","item":"a","uniqueName":"/Lotus/x/MPVEquinoxWukongPrimeDualPack"},
        {"expiry":"2026-03-01T18:00:00.000Z","item":"b","uniqueName":"/Lotus/x/LastChanceItemC"},
        {"expiry":"2026-11-26T19:00:00.000Z","item":"c","uniqueName":"/Lotus/x/MPVEquinoxWukongPrimeDualPack"},
        {"expiry":"2027-01-07T19:20:00.000Z","item":"d","uniqueName":"/Lotus/x/MPVSevagothHydroidPrimeDualPack"},
        {"expiry":"2027-02-04T19:00:00.000Z","item":"e","uniqueName":"/Lotus/x/LastChanceItemC"}]}"#;

    const TABLE: &str = r#"[
      {"uniqueName":"/Lotus/Types/Game/Projections/T1VoidProjectionSevagothHydroidVaultABronze","name":"Lith S20 Intact","rewards":[
        {"chance":25.33,"item":{"name":"Forma Blueprint"}},
        {"chance":11,"item":{"name":"Sevagoth Prime Blueprint"}},
        {"chance":2,"item":{"name":"Sevagoth Prime Chassis Blueprint"}}]},
      {"uniqueName":"/Lotus/Types/Game/Projections/T1VoidProjectionSevagothHydroidVaultAPlatinum","name":"Lith S20 Radiant","rewards":[]},
      {"uniqueName":"/Lotus/Types/Game/Projections/T4VoidProjectionWukongEquinoxVaultABronze","name":"Axi W9 Intact","rewards":[]},
      {"uniqueName":"/Lotus/Types/Game/Projections/T4VoidProjectionHildrynPrimeDBronze","name":"Axi B6 Intact","rewards":[]}]"#;

    const NOW: &str = "2026-12-27T12:00:00";

    fn schedule() -> Schedule {
        Schedule::parse(FEED.as_bytes()).unwrap()
    }

    fn table() -> Table {
        Table::parse(TABLE.as_bytes()).unwrap()
    }

    #[test]
    fn the_schedule_splits_into_now_next_and_past() {
        let schedule = schedule();
        let current = schedule.current(NOW).unwrap();
        assert_eq!(current.offer.label(), "Sevagoth + Hydroid");
        assert_eq!(current.start, "2026-11-26T19:00:00.000Z");
        assert_eq!(schedule.next(NOW).unwrap().offer, Offer::LastChance);
        let past = schedule.past(NOW);
        assert_eq!(past.len(), 1, "the event is not a set");
        assert_eq!(past[0].runs.len(), 2);
        assert_eq!(past[0].runs[0].1, "2026-11-26T19:00:00.000Z");
    }

    #[test]
    fn the_minute_a_rotation_ends_the_next_one_stands() {
        let schedule = schedule();
        let at = |now: &str| schedule.current(now).unwrap().offer.clone();
        assert_ne!(at("2027-01-07T19:19:59"), Offer::LastChance);
        assert_eq!(at("2027-01-07T19:20:01"), Offer::LastChance);
        assert_eq!(schedule.current("2027-03-01T00:00:00"), None);
    }

    #[test]
    fn relics_come_from_the_feed_now_and_from_the_table_before() {
        let (schedule, table) = (schedule(), table());
        let names = |relics: Vec<&Relic>| {
            relics
                .iter()
                .map(|relic| relic.name.clone())
                .collect::<Vec<_>>()
        };
        let current = schedule.current(NOW).unwrap();
        assert_eq!(names(schedule.relics(current, &table)), ["Lith S20"]);
        // The table names the pair the other way round.
        let past = &schedule.past(NOW)[0];
        assert_eq!(names(set_relics(&past.frames, &table)), ["Axi W9"]);
        // An event whose relics the feed has not listed yet claims none.
        let next = schedule.next(NOW).unwrap();
        assert!(schedule.relics(next, &table).is_empty());
    }

    #[test]
    fn without_mastery_a_part_is_lacking_until_it_or_the_item_is_held() {
        let table = table();
        let relics = || set_relics(&["Hydroid".into(), "Sevagoth".into()], &table);
        let mut holdings = Holdings::default();
        holdings.relics.insert("Lith S20".into(), 3);
        let card = &cards(relics(), &holdings, |_| None)[0];
        assert_eq!((card.held, card.lacking()), (3, 2), "Forma never counts");
        assert_eq!(card.lines[0].name, "Sevagoth Prime Chassis Blueprint");
        holdings.items.insert("Sevagoth Prime Chassis".into(), 1);
        assert_eq!(cards(relics(), &holdings, |_| None)[0].lacking(), 1);
        holdings.items.insert("Sevagoth Prime".into(), 1);
        assert_eq!(cards(relics(), &holdings, |_| None)[0].lacking(), 0);
    }

    #[test]
    fn mastery_decides_over_the_count() {
        let holdings = Holdings::default();
        let part = "Kronen Prime Handle";
        assert!(!holdings.lacks(part, Some(&MasteryMark::Mastered)));
        assert!(!holdings.lacks(part, Some(&MasteryMark::InFoundry)));
        assert!(holdings.lacks(part, Some(&MasteryMark::Unknown)));
        let one_of_two = |held| MasteryMark::Unmastered {
            subject: None,
            parts: vec![SetPart {
                name: "Handle".into(),
                image: None,
                uses: 2,
                held,
                this: true,
            }],
            missing: true,
            completes: false,
        };
        assert!(holdings.lacks(part, Some(&one_of_two(1))));
        assert!(!holdings.lacks(part, Some(&one_of_two(2))));
    }

    #[test]
    fn days_cross_months_and_years() {
        assert_eq!(
            days_between("2026-12-27T12:00:00", "2027-01-07T19:20"),
            Some(11)
        );
        assert_eq!(days_between("2028-02-28", "2028-03-01"), Some(2));
        assert_eq!(days_between("nope", "2028-03-01"), None);
    }

    #[test]
    fn the_cache_spares_downloads_and_survives_offline() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(load_with(dir, NOW, || None).is_none());
        assert!(load_with(dir, NOW, || Some(FEED.into())).is_some());
        assert!(load_with(dir, NOW, || panic!("still fresh")).is_some());
        // Once its rotation is over the cache is asked about again, and kept if nothing answers.
        let mut asked = false;
        let kept = load_with(dir, "2027-01-08T00:00:00", || {
            asked = true;
            Some(b"not json".to_vec())
        });
        assert!(asked && kept.is_some());
        assert!(cached(dir).is_some(), "a bad answer does not replace it");
    }
}
