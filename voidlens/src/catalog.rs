use anyhow::{Context, Result};
use serde::Deserialize;
use std::sync::Arc;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use warframe_acquisition::{
    MARKET_MIN_GAP, RelicCatalogSource, RelicRewardIndex, RequestPacer, RewardCatalogEntry,
    WfcdRelicCatalogHttp, fetch_market_items,
};

pub struct Catalog {
    pub entries: Vec<RewardCatalogEntry>,
    pub relics: Arc<RelicRewardIndex>,
}
#[derive(Deserialize)]
struct Items {
    data: Vec<Item>,
}
#[derive(Deserialize)]
struct Item {
    ducats: Option<u32>,
    i18n: Names,
}
#[derive(Deserialize)]
struct Names {
    en: Option<Translation>,
}
#[derive(Deserialize)]
struct Translation {
    name: String,
}
fn market(bytes: &[u8]) -> Option<BTreeMap<String, u32>> {
    let items: Items = serde_json::from_slice(bytes).ok()?;
    let map: BTreeMap<_, _> = items
        .data
        .into_iter()
        .filter_map(|i| Some((i.i18n.en?.name, i.ducats?)))
        .collect();
    (!map.is_empty()).then_some(map)
}
/// Ducats by market name from the cached item list, without touching the network.
pub fn cached_ducats(dir: &Path) -> BTreeMap<String, u32> {
    fs::read(dir.join("catalog/market.json"))
        .ok()
        .and_then(|bytes| market(&bytes))
        .unwrap_or_default()
}
fn canonical<'a>(name: &'a str, values: &BTreeMap<String, u32>) -> &'a str {
    if values.contains_key(name) {
        return name;
    }
    name.strip_suffix(" Blueprint")
        .filter(|base| values.contains_key(*base))
        .unwrap_or(name)
}
impl Catalog {
    fn new(relics: Arc<RelicRewardIndex>, values: BTreeMap<String, u32>) -> Self {
        let entries = relics
            .reward_names()
            .map(|name| canonical(name, &values))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|name| RewardCatalogEntry {
                name: name.into(),
                ducats: values.get(name).copied().unwrap_or_default(),
            })
            .collect();
        Self { entries, relics }
    }
    pub fn pool(&self, paths: &[String]) -> Vec<RewardCatalogEntry> {
        let names: BTreeSet<_> = paths
            .iter()
            .flat_map(|p| self.relics.names_for_projection(p))
            .collect();
        self.entries
            .iter()
            .filter(|e| {
                names
                    .iter()
                    .any(|n| warframe_acquisition::reward_name_matches(&e.name, n))
            })
            .cloned()
            .collect()
    }
}
fn fresh(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age.as_secs() < 86400)
}

// The collection can use yesterday's local snapshot immediately, even while
// the capture worker is downloading today's public table.
pub fn cached_relics(dir: &Path) -> Option<RelicRewardIndex> {
    let bytes = fs::read(dir.join("catalog/relics.json")).ok()?;
    RelicRewardIndex::from_wfcd_json(&bytes)
        .ok()
        .filter(|idx| !idx.is_empty())
}
fn relics(dir: &Path) -> Result<Arc<RelicRewardIndex>> {
    let root = dir.join("catalog");
    let path = root.join("relics.json");
    fs::create_dir_all(&root)?;
    let parse = |bytes: &[u8]| {
        RelicRewardIndex::from_wfcd_json(bytes)
            .ok()
            .filter(|idx| !idx.is_empty())
    };
    let mut result = cached_relics(dir);
    if (!fresh(&path) || result.is_none())
        && let Ok(client) = WfcdRelicCatalogHttp::new()
        && let Ok(bytes) = client.fetch()
        && let Some(index) = parse(&bytes)
    {
        let tmp = root.join(format!(".relics-{}.tmp", std::process::id()));
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(tmp, &path);
        }
        result = Some(index)
    }
    let index = Arc::new(result.context(tr!(
        "Catálogo de reliquias no disponible",
        "Relic catalog unavailable"
    ))?);

    Ok(index)
}
pub fn load(dir: &Path, pacer: &RequestPacer) -> Result<Catalog> {
    let root = dir.join("catalog");
    let relics = relics(dir)?;
    let path = root.join("market.json");
    let recent = fresh(&path);
    let cached = fs::read(&path).ok().and_then(|b| market(&b));
    let mut values = cached;
    if !recent || values.is_none() {
        pacer.take_slot(MARKET_MIN_GAP);
        if let Ok(bytes) = fetch_market_items("es")
            && let Some(map) = market(&bytes)
        {
            let tmp = root.join(format!(".market-{}.tmp", std::process::id()));
            if fs::write(&tmp, bytes).is_ok() {
                let _ = fs::rename(tmp, path);
            }
            values = Some(map)
        }
    }
    Ok(Catalog::new(relics, values.unwrap_or_default()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blueprints_match_market_and_deduplicate() {
        let path = "/Lotus/Types/Game/Projections/Test";
        let relics=RelicRewardIndex::from_wfcd_json(br#"[{"uniqueName":"/Lotus/Types/Game/Projections/Test","rewards":[{"item":{"name":"A Prime Systems Blueprint"}},{"item":{"name":"B Prime Blueprint"}}]}]"#).unwrap();
        let c = Catalog::new(
            Arc::new(relics),
            BTreeMap::from([
                ("A Prime Systems".into(), 15),
                ("B Prime Blueprint".into(), 45),
            ]),
        );
        let pool = c.pool(&[path.into(), path.into()]);
        assert_eq!(pool.len(), 2);
        assert_eq!(pool[0].name, "A Prime Systems");
        assert_eq!(pool[1].ducats, 45);
    }
}
