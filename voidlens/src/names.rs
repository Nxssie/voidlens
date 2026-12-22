//! Game names in the app's language, for display only: everything inside Void Lens (the
//! collection, prices, OCR, the drop tables, the build calculator) keeps the English name or the
//! game's `uniqueName`, and only what is drawn goes through here.
//!
//! Sources, joined on the game's `uniqueName`:
//! - WFCD's `data/json/i18n/<lang>.json`: names, mod and arcane stat lines and descriptions,
//!   warframes, resources, relics, components and star chart nodes.
//! - WFCD's `Node.json`, for the English node and planet names the drop tables use.
//! - The WFCD item catalogue (`catalog/items.json`) already on disk, for the English names.
//! - warframe.market's item list (`catalog/market.json`), for full tradable names (`Nova Prime Set`).
//!
//! Enemies and the wiki have no translation and stay in English. Mission types come from a fixed
//! table. Without the data (offline, first launch) every name is drawn in English.

use crate::i18n::{self, Lang};
use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, RwLock},
    time::Duration,
};

const I18N: &str = "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/i18n/";
const NODES: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Node.json";
const MAX_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// A mod's, arcane's or warframe's own text in the language.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub name: String,
    pub description: Option<String>,
    /// Index = rank: the stat lines at that rank.
    pub ranks: Vec<Vec<String>>,
}

/// Everything needed to draw game names in one language.
#[derive(Default)]
pub struct Names {
    lang: Lang,
    /// English item name -> its name in the language.
    items: HashMap<String, String>,
    /// `uniqueName` -> its text in the language.
    unique: HashMap<String, Text>,
    /// English node name -> in the language.
    nodes: HashMap<String, String>,
    /// English planet name -> in the language.
    planets: HashMap<String, String>,
}

static ACTIVE: RwLock<Option<Arc<Names>>> = RwLock::new(None);
/// Bumped by every [`activate`]: a load that finishes after a newer one started is dropped, so a
/// slow Spanish load cannot land over a later switch to English.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Loads run one at a time, so two never write the same cache file at once.
static LOADING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Draw names from these from now on; `None` draws them in English.
pub fn install(names: Option<Names>) {
    if let Ok(mut active) = ACTIVE.write() {
        *active = names.map(Arc::new);
    }
}

/// The names for the active language, when they are loaded and it is not English.
fn active() -> Option<Arc<Names>> {
    let names = ACTIVE.read().ok()?.clone()?;
    (names.lang == i18n::current()).then_some(names)
}

/// An item, part, mod, resource or relic name in the app's language, or as given.
pub fn item(english: &str) -> String {
    match active() {
        Some(names) => names.item(english).into_owned(),
        None => english.to_owned(),
    }
}

/// A mod's, arcane's or warframe's text in the app's language, by its `uniqueName`.
pub fn text(unique: &str) -> Option<Text> {
    active()?.unique.get(unique).cloned()
}

/// Runs `visit` with a mod's, arcane's or warframe's text in the app's language, when the data has
/// it, without cloning the whole text.
pub fn with_text<R>(unique: &str, visit: impl FnOnce(&Text) -> R) -> Option<R> {
    let names = active()?;
    names.unique.get(unique).map(visit)
}

/// A star chart node in the app's language.
pub fn node(english: &str) -> String {
    active()
        .and_then(|names| names.nodes.get(english).cloned())
        .unwrap_or_else(|| english.to_owned())
}

/// A planet (or the Void, the Kuva Fortress...) in the app's language.
pub fn planet(english: &str) -> String {
    active()
        .and_then(|names| names.planets.get(english).cloned())
        .unwrap_or_else(|| english.to_owned())
}

/// A mission type (`Survival`) in the app's language. Needs no download.
pub fn mission(english: &str) -> Cow<'_, str> {
    if i18n::current() == Lang::En {
        return Cow::Borrowed(english);
    }
    MISSIONS
        .iter()
        .find(|(en, _)| en.eq_ignore_ascii_case(english))
        .map_or(Cow::Borrowed(english), |(_, es)| Cow::Borrowed(*es))
}

/// A drop table place (`Mercury/Apollodorus (Survival)`, `Axi A17 Relic`) in the app's language.
/// Enemies, bounties and other free text stay as they are.
pub fn place(english: &str) -> String {
    if let Some((planet_name, rest)) = english.split_once('/') {
        let (node_name, mode) = match rest.split_once(" (") {
            Some((node_name, mode)) => (node_name, mode.strip_suffix(')')),
            None => (rest, None),
        };
        let mut out = format!("{}/{}", planet(planet_name), node(node_name));
        if let Some(mode) = mode {
            out.push_str(&format!(" ({})", mission(mode)));
        }
        return out;
    }
    item(english)
}

/// Lowercase without accents, for matching what is typed against a name.
pub fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// A name as search text: the English one and, when it differs, the one drawn, normalized. A
/// query typed in either language matches it.
pub fn searchable(english: &str) -> String {
    let local = item(english);
    if local == english {
        normalize(english)
    } else {
        normalize(&format!("{english} {local}"))
    }
}

/// Whether every word of a typed query is in the name, in English or as drawn.
pub fn matches(english: &str, query: &str) -> bool {
    let query = normalize(query);
    let hay = searchable(english);
    query.split_whitespace().all(|word| hay.contains(word))
}

impl Names {
    /// See [`item`].
    pub fn item<'a>(&self, english: &'a str) -> Cow<'a, str> {
        if let Some(local) = self.items.get(english) {
            return Cow::Owned(local.clone());
        }
        // `2X Argon Crystal`: the quantity stays, the name is translated.
        if let Some(rest) = crate::codex::data::strip_quantity(english)
            && let Some(local) = self.items.get(rest)
        {
            let count = &english[..english.len() - rest.len()];
            return Cow::Owned(format!("{count}{local}"));
        }
        if let Some(stem) = english.strip_suffix(" Blueprint")
            && let Some(local) = self.items.get(stem)
        {
            return Cow::Owned(blueprint(self.lang, local));
        }
        Cow::Borrowed(english)
    }
}

fn blueprint(lang: Lang, local: &str) -> String {
    match lang {
        Lang::Es => format!("Plano de {local}"),
        Lang::En => format!("{local} Blueprint"),
    }
}

/// Mission types as the Spanish client names them.
const MISSIONS: &[(&str, &str)] = &[
    ("Survival", "Supervivencia"),
    ("Defense", "Defensa"),
    ("Mobile Defense", "Defensa móvil"),
    ("Mirror Defense", "Defensa espejo"),
    ("Exterminate", "Exterminio"),
    ("Capture", "Captura"),
    ("Rescue", "Rescate"),
    ("Spy", "Espionaje"),
    ("Sabotage", "Sabotaje"),
    ("Interception", "Intercepción"),
    ("Excavation", "Excavación"),
    ("Assassination", "Asesinato"),
    ("Hijack", "Secuestro"),
    ("Disruption", "Disrupción"),
    ("Defection", "Deserción"),
    ("Infested Salvage", "Rescate infestado"),
    ("Hive", "Colmena"),
    ("Hive Sabotage", "Sabotaje de colmena"),
    ("Assault", "Asalto"),
    ("Rush", "Carrera"),
    ("Skirmish", "Escaramuza"),
    ("Volatile", "Volátil"),
    ("Orphix", "Orphix"),
    ("Pursuit", "Persecución"),
    ("Arena", "Arena"),
    ("Caches", "Alijos"),
    ("Conclave", "Cónclave"),
    ("Alchemy", "Alquimia"),
    ("Void Flood", "Inundación del Vacío"),
    ("Void Cascade", "Cascada del Vacío"),
    ("Void Armageddon", "Armagedón del Vacío"),
    ("Ascension", "Ascensión"),
    ("Free Roam", "Exploración libre"),
    ("Bounty", "Contrato"),
    ("Netracells", "Netracélulas"),
    ("Legacyte Harvest", "Cosecha de Legacyte"),
    ("Assassinate", "Asesinato"),
];

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn joined(self) -> String {
        match self {
            Self::One(text) => text,
            Self::Many(lines) => lines.join("\n"),
        }
    }
}

#[derive(Deserialize)]
struct LevelStats {
    #[serde(default)]
    stats: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<OneOrMany>,
    #[serde(default)]
    level_stats: Vec<LevelStats>,
    #[serde(default)]
    system_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    unique_name: String,
    name: String,
    #[serde(default)]
    system_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    unique_name: Option<String>,
    #[serde(default)]
    components: Vec<Component>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Component {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    unique_name: Option<String>,
}

/// Game text without its colour tags (`<DT_PUNCTURE_COLOR>`) and carriage returns.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            '\r' => {}
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Build the names from the raw files: the language's i18n, WFCD's nodes, the item catalogue and
/// warframe.market's list (each may be missing).
pub fn build(
    lang: Lang,
    i18n: &[u8],
    nodes: Option<&[u8]>,
    items: Option<&[u8]>,
    market: Option<&[u8]>,
) -> Result<Names> {
    let entries: HashMap<String, Entry> =
        serde_json::from_slice(i18n).context("reading the translations")?;
    let mut names = Names {
        lang,
        ..Names::default()
    };

    // warframe.market first: the catalogue's own names, below, win where both have one.
    if let Some(Ok(Value::Object(root))) = market.map(serde_json::from_slice::<Value>)
        && let Some(Value::Array(data)) = root.get("data")
    {
        for item in data {
            let i18n = item.get("i18n");
            let name = |code: &str| {
                i18n.and_then(|i| i.get(code))
                    .and_then(|n| n.get("name"))
                    .and_then(Value::as_str)
            };
            if let (Some(en), Some(local)) = (name("en"), name(lang.code()))
                && en != local
            {
                names.items.insert(en.to_owned(), local.to_owned());
            }
        }
    }

    let local_name = |unique: &str| {
        entries
            .get(unique)
            .and_then(|entry| entry.name.as_deref())
            .filter(|name| !name.is_empty())
    };

    if let Some(Ok(items)) = items.map(serde_json::from_slice::<Vec<Item>>) {
        for item in &items {
            let (Some(name), Some(unique)) = (&item.name, &item.unique_name) else {
                continue;
            };
            if let Some(local) = local_name(unique) {
                names.items.insert(name.clone(), local.to_owned());
                names
                    .items
                    .entry(format!("{name} Blueprint"))
                    .or_insert_with(|| blueprint(lang, local));
            }
            for component in &item.components {
                let (Some(part), Some(unique)) = (&component.name, &component.unique_name) else {
                    continue;
                };
                if part == "Blueprint" {
                    continue;
                }
                let Some(local) = local_name(unique) else {
                    continue;
                };
                // A component that is an item of its own (`Bronco Prime` in Akbronco Prime) keeps
                // its own name; a part (`Chassis`) is named with its parent (`Chasis de Nova`).
                let full = format!("{name} {part}");
                names.items.insert(full.clone(), local.to_owned());
                names
                    .items
                    .insert(format!("{full} Blueprint"), blueprint(lang, local));
            }
        }
    }

    if let Some(Ok(nodes)) = nodes.map(serde_json::from_slice::<Vec<Node>>) {
        for node in nodes {
            let Some(entry) = entries.get(&node.unique_name) else {
                continue;
            };
            if let Some(local) = entry.name.as_deref().filter(|n| !n.is_empty()) {
                names.nodes.insert(node.name.clone(), local.to_owned());
            }
            if let (Some(en), Some(local)) = (&node.system_name, &entry.system_name) {
                names.planets.insert(en.clone(), local.clone());
            }
        }
    }

    for (unique, entry) in entries {
        let Some(name) = entry.name.filter(|name| !name.is_empty()) else {
            continue;
        };
        let ranks = entry
            .level_stats
            .into_iter()
            .map(|level| level.stats.iter().map(|line| clean(line)).collect())
            .collect();
        names.unique.insert(
            unique,
            Text {
                name,
                description: entry
                    .description
                    .map(OneOrMany::joined)
                    .map(|text| clean(&text))
                    .filter(|text| !text.is_empty()),
                ranks,
            },
        );
    }
    Ok(names)
}

/// Read a cached download when younger than three days, else fetch it again; a failed fetch
/// falls back to the stale copy.
fn cached(dir: &Path, file: &str, url: &str) -> Result<Vec<u8>> {
    let path = dir.join("catalog").join(file);
    let fresh = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && let Ok(bytes) = fs::read(&path) {
        return Ok(bytes);
    }
    let fetched = (|| -> Result<Vec<u8>> {
        let client = reqwest::blocking::Client::builder()
            .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(90))
            .build()?;
        let bytes = client.get(url).send()?.error_for_status()?.bytes()?;
        serde_json::from_slice::<Value>(&bytes).context("not JSON")?;
        Ok(bytes.to_vec())
    })();
    match fetched {
        Ok(bytes) => {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp = path.with_extension("tmp");
            if fs::write(&tmp, &bytes).is_ok() {
                let _ = fs::rename(tmp, &path);
            }
            Ok(bytes)
        }
        Err(error) => fs::read(&path).map_err(|_| error),
    }
}

/// The names for a language, from disk or the network. `None` for English, which needs none.
/// Blocking: call it off the UI thread.
pub fn load(dir: &Path, lang: Lang) -> Option<Names> {
    if lang == Lang::En {
        return None;
    }
    let code = lang.code();
    let i18n = match cached(
        dir,
        &format!("i18n-{code}.json"),
        &format!("{I18N}{code}.json"),
    ) {
        Ok(bytes) => bytes,
        Err(error) => {
            log::warn!("names: no `{code}` translations: {error:#}");
            return None;
        }
    };
    let nodes = cached(dir, "wfcd-nodes.json", NODES)
        .map_err(|error| log::warn!("names: no node list: {error:#}"))
        .ok();
    let items = fs::read(dir.join("catalog/items.json")).ok();
    let market = fs::read(dir.join("catalog/market.json")).ok();
    match build(
        lang,
        &i18n,
        nodes.as_deref(),
        items.as_deref(),
        market.as_deref(),
    ) {
        Ok(names) => {
            log::info!(
                "names: `{code}` loaded ({} items, {} entries, {} nodes)",
                names.items.len(),
                names.unique.len(),
                names.nodes.len()
            );
            Some(names)
        }
        Err(error) => {
            log::warn!("names: `{code}` translations unreadable: {error:#}");
            None
        }
    }
}

/// Apply a language setting: labels switch at once, game names as soon as they load (in the
/// background, from disk or the network). Windows are redrawn when they land.
pub fn activate(dir: std::path::PathBuf, setting: crate::settings::Language, cx: &mut gpui::App) {
    use gpui::AppContext as _;
    let lang = i18n::chosen(setting);
    i18n::apply(lang);
    use std::sync::atomic::Ordering;
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    // English needs no data: switch at once, without queueing behind a slow load.
    if lang == Lang::En {
        install(None);
        cx.refresh_windows();
        return;
    }
    let load = cx.background_spawn(async move {
        let _one_at_a_time = LOADING.lock();
        // A newer switch already superseded this one: skip the work.
        if GENERATION.load(Ordering::SeqCst) != generation {
            return None;
        }
        Some(load(&dir, lang))
    });
    cx.spawn(async move |cx| {
        let Some(names) = load.await else {
            return;
        };
        if GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        install(names);
        let _ = cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    const I18N_ES: &str = r#"{
        "/Lotus/Upgrades/Mods/Serration": {"name": "Sierra", "levelStats": [{"stats": ["+15% de daño"]}, {"stats": ["+30% de daño"]}]},
        "/Lotus/Upgrades/Mods/Amanata": {"name": "Presión Amanata", "description": ["Cuando <DT_FIRE_COLOR>arde", "x"]},
        "/Lotus/Powersuits/Nova": {"name": "Nova", "description": "Siembra caos."},
        "/Lotus/Recipes/NovaChassisComponent": {"name": "Chasis de Nova"},
        "/Lotus/Misc/Argon": {"name": "Cristal de Argón"},
        "SolNode409": {"name": "Mot", "systemName": "Vacío"},
        "SolNode94": {"name": "Apolodoro", "systemName": "Mercurio"}
    }"#;
    const NODES_EN: &str = r#"[
        {"uniqueName": "SolNode409", "name": "Mot", "systemName": "Void"},
        {"uniqueName": "SolNode94", "name": "Apollodorus", "systemName": "Mercury"}
    ]"#;
    const ITEMS_EN: &str = r#"[
        {"name": "Serration", "uniqueName": "/Lotus/Upgrades/Mods/Serration"},
        {"name": "Argon Crystal", "uniqueName": "/Lotus/Misc/Argon"},
        {"name": "Nova", "uniqueName": "/Lotus/Powersuits/Nova", "components": [
            {"name": "Blueprint", "uniqueName": "/Lotus/Recipes/NovaBlueprint"},
            {"name": "Chassis", "uniqueName": "/Lotus/Recipes/NovaChassisComponent"}
        ]}
    ]"#;
    const MARKET: &str = r#"{"data": [
        {"i18n": {"en": {"name": "Nova Prime Set"}, "es": {"name": "Set de Nova Prime"}}},
        {"i18n": {"en": {"name": "Serration"}, "es": {"name": "Sierra (mercado)"}}}
    ]}"#;

    fn names() -> Names {
        build(
            Lang::Es,
            I18N_ES.as_bytes(),
            Some(NODES_EN.as_bytes()),
            Some(ITEMS_EN.as_bytes()),
            Some(MARKET.as_bytes()),
        )
        .unwrap()
    }

    #[test]
    fn items_parts_and_quantities_translate() {
        let names = names();
        assert_eq!(names.item("Serration"), "Sierra", "the catalogue wins");
        assert_eq!(names.item("Nova Prime Set"), "Set de Nova Prime");
        assert_eq!(names.item("Nova Chassis"), "Chasis de Nova");
        assert_eq!(
            names.item("Nova Chassis Blueprint"),
            "Plano de Chasis de Nova"
        );
        assert_eq!(names.item("Nova Blueprint"), "Plano de Nova");
        assert_eq!(names.item("2X Argon Crystal"), "2X Cristal de Argón");
        assert_eq!(names.item("Corrupted Vor"), "Corrupted Vor", "enemies stay");
        assert_eq!(names.nodes["Apollodorus"], "Apolodoro");
        assert_eq!(names.planets["Void"], "Vacío");
    }

    #[test]
    fn mod_text_keeps_ranks_without_markup() {
        let names = names();
        let serration = &names.unique["/Lotus/Upgrades/Mods/Serration"];
        assert_eq!(serration.ranks[1], ["+30% de daño"]);
        let amanata = &names.unique["/Lotus/Upgrades/Mods/Amanata"];
        assert_eq!(amanata.description.as_deref(), Some("Cuando arde\nx"));
    }

    #[test]
    fn places_and_search_use_the_active_names() {
        install(Some(names()));
        assert_eq!(
            place("Mercury/Apollodorus (Survival)"),
            "Mercurio/Apolodoro (Supervivencia)"
        );
        assert_eq!(place("Axi A17 Relic"), "Axi A17 Relic");
        assert!(matches("Serration", "sierra"));
        assert!(matches("Serration", "serra"));
        assert!(matches("Argon Crystal", "argon cristal"));
        assert!(!matches("Serration", "nova"));
        assert_eq!(normalize("Presión ÁÉ"), "presion ae");
    }

    #[test]
    #[ignore = "reads the local data dir and may download the translations"]
    fn live_spanish_names() {
        let dir =
            std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/voidlens");
        let names = load(&dir, Lang::Es).unwrap();
        for name in [
            "Serration",
            "Nova Prime Chassis Blueprint",
            "Nova Chassis Blueprint",
            "Argon Crystal",
            "2X Argon Crystal",
            "Axi A17 Relic",
            "Orokin Cell",
            "Vitality",
            "Arcane Energize",
        ] {
            println!("{name} -> {}", names.item(name));
        }
        install(Some(names));
        println!("{}", place("Void/Mot (Survival)"));
    }
}
