//! The CÓDICE tab: a search over everything the drop tables name, grouped by family (`Nokko`
//! gathers its blueprint and parts). A family opens onto the best place for each part, then every
//! place it drops at with the odds per try, the tries one expects to need and those after which it
//! is nearly guaranteed. A prime part's relics lead on to where those relics drop.

use super::{
    data::{self, Codex, Drop, Kind},
    wiki,
};
use crate::{
    collection::prose,
    desktop::*,
    text_field::{FieldEvent, TextField},
};
use gpui::{prelude::*, *};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

const ART: &str = "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/img/";
/// Families offered under the search at once.
const MATCHES: usize = 24;
/// Rows of the drop table shown before "more".
const ROWS: usize = 40;
/// Places shown for where a relic drops.
const RELIC_PLACES: usize = 4;
/// Below this content width the table becomes a list of cards.
const TABLE_WIDTH: f32 = 640.;

pub struct CodexView {
    dir: PathBuf,
    codex: Option<Arc<Codex>>,
    /// Item name -> WFCD image file, from the cached catalog.
    images: Arc<HashMap<String, String>>,
    /// Item name -> where the catalog says it is found.
    locations: Arc<HashMap<String, Found>>,
    loading: bool,
    failed: Option<String>,
    search: Entity<TextField>,
    /// The family open, when one is.
    open: Option<String>,
    /// Only these kinds of place, when any are chosen.
    kinds: BTreeSet<Kind>,
    /// Only this part of the family, when one is chosen.
    part: Option<String>,
    hide_vaulted: bool,
    hide_events: bool,
    shown: usize,
    /// The rows opened onto where their relic drops or their enemy is met.
    expanded: HashSet<String>,
    art: HashMap<String, Arc<Image>>,
    asked: RefCell<HashSet<String>>,
    thumbs: mpsc::Sender<String>,
    /// The wiki's Acquisition lines per family: `None` while it loads.
    wiki: HashMap<String, Option<Vec<String>>>,
    /// Where each enemy asked about is met: `None` while the wiki is read.
    enemies: HashMap<String, Option<Located>>,
}

/// An enemy's whereabouts, its nodes matched to the star chart places the tables name.
struct Located {
    facts: Vec<(&'static str, String)>,
    /// Each node with its places (`Mot` -> `Void/Mot (Survival)`); none for an open world.
    nodes: Vec<(String, Vec<String>)>,
    notes: Vec<String>,
}

/// A wiki fact's label (`planet`, `mission`, `level`) in the app's language.
fn fact_label(key: &str) -> &'static str {
    match key {
        "planet" => tr!("PLANETA", "PLANET"),
        "mission" => tr!("MISIÓN", "MISSION"),
        _ => tr!("NIVEL", "LEVEL"),
    }
}

/// Whether a drop's source is something met in a mission (an enemy, or a container the tables
/// list by who carries it), so it can say where that is.
fn met_in_missions(drop: &Drop) -> bool {
    matches!(drop.kind, Kind::Enemy | Kind::Container)
}

/// The source's name, for its wiki page.
fn source_name(drop: &Drop) -> String {
    drop.source.replace("<b>", "").replace("</b>", "")
}

/// Catalog categories worth finding in the Códice even without a drop table.
const FINDABLE: &[&str] = &[
    "Resources",
    "Misc",
    "Mods",
    "Arcanes",
    "Warframes",
    "Primary",
    "Secondary",
    "Melee",
    "Arch-Gun",
    "Arch-Melee",
    "Archwing",
    "Sentinels",
    "Pets",
    "Fish",
    "Gear",
    "Railjack",
];

/// Catalog entries that are internal names, not things a player looks for: `Zarimandogtag`,
/// `Plantitem`, `Genericdojocolorpigment`.
fn internal(name: &str) -> bool {
    if name.contains(' ') {
        return false;
    }
    let lower = name.to_lowercase();
    ["dogtag", "item", "base", "pigment"]
        .iter()
        .any(|word| lower.ends_with(word))
}

/// What the catalog knows of the items, for the Códice.
#[derive(Default)]
struct Catalog {
    /// Item name -> image file: every item, and every component under its parent's name
    /// (`Nokko Chassis` for Nokko's `Chassis`).
    images: HashMap<String, String>,
    /// Names worth finding (see [`FINDABLE`]).
    names: Vec<String>,
    /// Item name -> where it is found, from its description's `Location:` line, with the item's
    /// `uniqueName` to find the translated line.
    locations: HashMap<String, Found>,
}

/// Where the catalog says an item is found.
#[derive(Clone)]
struct Found {
    english: String,
    unique: Option<String>,
}

impl Found {
    /// The line in the app's language: the translated description's own line when it has one.
    fn shown(&self) -> String {
        self.unique
            .as_deref()
            .and_then(crate::names::text)
            .and_then(|text| text.description)
            .and_then(|description| location(&description))
            .unwrap_or_else(|| self.english.clone())
    }
}

/// The `Location:` line of a catalog description.
fn location(description: &str) -> Option<String> {
    let line = description
        .lines()
        .find_map(|line| {
            let line = line.trim();
            line.strip_prefix("Location:")
                .or_else(|| line.strip_prefix("Ubicación:"))
        })?
        .trim();
    (!line.is_empty()).then(|| line.to_string())
}

fn catalog(dir: &Path) -> Catalog {
    let (images, names, locations) = images(dir);
    Catalog {
        images,
        names,
        locations,
    }
}

type Read = (HashMap<String, String>, Vec<String>, HashMap<String, Found>);

fn images(dir: &Path) -> Read {
    let Ok(bytes) = std::fs::read(dir.join("catalog/items.json")) else {
        return Default::default();
    };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_slice(&bytes) else {
        return Default::default();
    };
    let mut map = HashMap::new();
    let mut names = Vec::new();
    let mut locations = HashMap::new();
    for item in &items {
        let name = item.get("name").and_then(|v| v.as_str());
        if let (Some(name), Some(category)) = (name, item.get("category").and_then(|v| v.as_str()))
            && FINDABLE.contains(&category)
            && !internal(name)
        {
            names.push(name.to_string());
        }
        if let (Some(name), Some(found)) = (
            name,
            item.get("description")
                .and_then(|v| v.as_str())
                .and_then(location),
        ) {
            let unique = item
                .get("uniqueName")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            locations.entry(name.to_string()).or_insert(Found {
                english: found,
                unique,
            });
        }
        let (Some(name), Some(image)) = (
            item.get("name").and_then(|v| v.as_str()),
            item.get("imageName").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        map.entry(name.to_string())
            .or_insert_with(|| image.to_string());
        for component in item
            .get("components")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            let (Some(part), Some(image)) = (
                component.get("name").and_then(|v| v.as_str()),
                component.get("imageName").and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            map.entry(format!("{name} {part}"))
                .or_insert_with(|| image.to_string());
        }
    }
    (map, names, locations)
}

/// `10%`, `2,5%`, `0,25%`: as many decimals as small odds need, Spanish style.
fn percent(chance: f32) -> String {
    let value = chance * 100.;
    let text = if (value - value.round()).abs() < 0.005 {
        format!("{value:.0}")
    } else if value >= 1. {
        format!("{value:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        format!("{value:.3}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    };
    format!("{}%", crate::i18n::decimal(text))
}

fn expected(drop: &Drop) -> String {
    let tries = drop.expected();
    if !tries.is_finite() {
        return "—".into();
    }
    format!("~ {} {}", tries.round().max(1.) as u32, drop.kind.unit())
}

fn guaranteed(drop: &Drop) -> String {
    match drop.nearly_guaranteed() {
        Some((1, 0)) => tr!("Garantizado", "Guaranteed").into(),
        Some((tries, spread)) => format!("{tries} ± {spread} {}", drop.kind.unit()),
        None => "—".into(),
    }
}

/// How hard a drop is, for the chance's colour: easy, fair, grindy.
fn ease_color(chance: f32) -> u32 {
    if chance >= 0.1 {
        0x7cc98a
    } else if chance >= 0.03 {
        palette().gold
    } else {
        palette().oxblood
    }
}

/// The source without the tables' markup, and the try within it.
fn place(drop: &Drop) -> String {
    let source = crate::names::place(&source_name(drop));
    match (drop.kind, drop.rotation.is_empty()) {
        (_, true) => source,
        (Kind::Relic, false) => format!("{source} · {}", refinement(&drop.rotation)),
        (Kind::Syndicate, false) => format!("{source} · {}", drop.rotation),
        (_, false) => format!("{source} / {}", drop.rotation),
    }
}

fn refinement(state: &str) -> &str {
    match state {
        "Intact" => tr!("Intacta", "Intact"),
        "Exceptional" => tr!("Excepcional", "Exceptional"),
        "Flawless" => tr!("Impecable", "Flawless"),
        "Radiant" => tr!("Radiante", "Radiant"),
        other => other,
    }
}

/// The part's name within its family, or the item when it is its own family.
/// The part as drawn: the item's own translated name when the language has one (`Plano de Chasis
/// de Nova`), else its part name. [`part_label`] stays the filter's key.
fn part_shown(item: &str) -> String {
    let local = crate::names::item(item);
    if local != item {
        local
    } else {
        part_label(item)
    }
}

fn part_label(item: &str) -> String {
    let (_, part) = data::family(item);
    // A quantity says what one drop gives: keep it.
    if part.is_empty() || data::strip_quantity(item).is_some() {
        item.to_string()
    } else {
        part.to_string()
    }
}

impl CodexView {
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextField::translated(
                "Buscar objeto, pieza, mod, arcano, recurso…",
                "Search item, part, mod, arcane, resource…",
                cx,
            )
        });
        cx.subscribe(&search, |v: &mut Self, _, _: &FieldEvent, cx| {
            v.shown = ROWS;
            cx.notify()
        })
        .detach();
        let (thumbs, answers) = crate::thumbs::start(dir.clone());
        cx.spawn(async move |this, cx| {
            while let Ok((url, bytes)) = answers.recv().await {
                let image = bytes.and_then(crate::thumbs::image);
                if this
                    .update(cx, |v, cx| {
                        if let Some(image) = image {
                            v.art.insert(url, image);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            dir,
            codex: None,
            images: Arc::new(HashMap::new()),
            locations: Arc::new(HashMap::new()),
            loading: false,
            failed: None,
            search,
            open: None,
            kinds: BTreeSet::new(),
            part: None,
            hide_vaulted: true,
            hide_events: false,
            shown: ROWS,
            expanded: HashSet::new(),
            art: HashMap::new(),
            asked: RefCell::new(HashSet::new()),
            thumbs,
            wiki: HashMap::new(),
            enemies: HashMap::new(),
        }
    }

    /// Load the tables (from cache, downloading when stale) the first time the tab is shown.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.codex.is_some() {
            return;
        }
        self.loading = true;
        self.failed = None;
        let dir = self.dir.clone();
        let read = cx.background_spawn(async move {
            let catalog = catalog(&dir);
            let codex = data::refresh(&dir)
                .map(|mut codex| {
                    codex.add_names(catalog.names.iter().cloned());
                    codex
                })
                .map_err(|error| format!("{error:#}"));
            (codex, catalog)
        });
        cx.spawn(async move |this, cx| {
            let (codex, catalog) = read.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match codex {
                    Ok(codex) => v.codex = Some(Arc::new(codex)),
                    Err(error) => {
                        log::warn!("codex: {error}");
                        v.failed = Some(error);
                    }
                }
                v.images = Arc::new(catalog.images);
                v.locations = Arc::new(catalog.locations);
                cx.notify();
            });
        })
        .detach();
    }

    /// Give the keyboard to the search when the tab opens.
    pub fn focus(&self, window: &mut Window, cx: &App) {
        window.focus(&self.search.focus_handle(cx));
    }

    fn icon(&self, item: &str, size: f32) -> Div {
        // `2X Argon Crystal` is drawn as Argon Crystal.
        let item = data::strip_quantity(item).unwrap_or(item);
        let mut file = self.images.get(item);
        if file.is_none() {
            let (family, part) = data::family(item);
            let part = part.strip_suffix(" Blueprint").unwrap_or(part);
            let part = if part.is_empty() { "Blueprint" } else { part };
            file = self.images.get(&format!("{family} {part}"));
        }
        let image = file.and_then(|file| {
            let url = format!("{ART}{file}");
            if let Some(image) = self.art.get(&url) {
                return Some(image.clone());
            }
            if self.asked.borrow_mut().insert(url.clone()) {
                let _ = self.thumbs.send(url);
            }
            None
        });
        let frame = div()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        match image {
            Some(image) => frame.child(img(image).size(px(size)).object_fit(ObjectFit::Contain)),
            None => frame.bg(rgb(palette().well)),
        }
    }

    fn open(&mut self, family: &str, cx: &mut Context<Self>) {
        self.open = Some(family.to_string());
        self.kinds.clear();
        self.part = None;
        self.shown = ROWS;
        self.expanded.clear();
        if !self.wiki.contains_key(family) {
            self.wiki.insert(family.to_string(), None);
            let name = family.to_string();
            let read = cx.background_spawn(async move {
                wiki::acquisition(&name).unwrap_or_else(|error| {
                    log::warn!("codex wiki {name}: {error:#}");
                    Vec::new()
                })
            });
            let family = family.to_string();
            cx.spawn(async move |this, cx| {
                let lines = read.await;
                let _ = this.update(cx, |v, cx| {
                    v.wiki.insert(family, Some(lines));
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Read where an enemy is met from the wiki, once per session.
    fn ask_enemy(&mut self, name: String, cx: &mut Context<Self>) {
        if self.enemies.contains_key(&name) {
            return;
        }
        self.enemies.insert(name.clone(), None);
        let asked = name.clone();
        let read = cx.background_spawn(async move {
            wiki::enemy(&asked).unwrap_or_else(|error| {
                log::warn!("codex wiki enemy {asked}: {error:#}");
                wiki::Whereabouts::default()
            })
        });
        cx.spawn(async move |this, cx| {
            let found = read.await;
            let _ = this.update(cx, |v, cx| {
                let nodes = found
                    .nodes
                    .into_iter()
                    .map(|node| {
                        let places = v.codex.as_ref().map_or_else(Vec::new, |codex| {
                            codex
                                .node_sources(&node)
                                .into_iter()
                                .map(str::to_owned)
                                .collect()
                        });
                        (node, places)
                    })
                    .collect();
                v.enemies.insert(
                    name,
                    Some(Located {
                        facts: found.facts,
                        nodes,
                        notes: found.notes,
                    }),
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// Open or close a row's detail; an enemy's is read from the wiki the first time.
    fn toggle(&mut self, key: String, enemy: Option<String>, cx: &mut Context<Self>) {
        if !self.expanded.remove(&key) {
            self.expanded.insert(key);
            if let Some(enemy) = enemy {
                self.ask_enemy(enemy, cx);
            }
        }
        cx.notify()
    }

    /// Where an enemy is met, under its row: the wiki's planet, missions and level, and the
    /// nodes it lists as star chart places.
    fn enemy_places(&self, enemy: &str, indent: f32) -> Div {
        let list = div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .pl(px(indent))
            .pr(px(8.))
            .py(px(6.))
            .bg(rgb(palette().well))
            .child(register(
                trf!(
                    "DÓNDE ENCONTRAR {}",
                    "WHERE TO FIND {}",
                    enemy.to_uppercase()
                ),
                8.,
                palette().gold_dim,
            ));
        let Some(Some(found)) = self.enemies.get(enemy) else {
            return list.child(register(
                tr!("Consultando el wiki…", "Reading the wiki…"),
                8.,
                palette().platinum_deep,
            ));
        };
        if found.facts.is_empty() && found.nodes.is_empty() && found.notes.is_empty() {
            return list.child(register(
                tr!(
                    "El wiki no dice dónde aparece.",
                    "The wiki does not say where it appears."
                ),
                8.,
                palette().platinum_deep,
            ));
        }
        let mut list = list;
        for (label, value) in &found.facts {
            list = list.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(register(fact_label(label), 7., palette().platinum_deep))
                    .child(mark(value.clone(), 12., palette().platinum_dim)),
            );
        }
        if !found.nodes.is_empty() {
            list = list.child(register(tr!("NODOS", "NODES"), 7., palette().platinum_deep));
            for (node, places) in &found.nodes {
                let text = if places.is_empty() {
                    node.clone()
                } else {
                    places.join(" · ")
                };
                list = list.child(mark(text, 12., palette().platinum));
            }
        }
        for line in &found.notes {
            list = list.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(rgb(palette().platinum_dim))
                    .child(line.clone()),
            );
        }
        list
    }

    /// How the wiki says to get it, for what the tables leave out.
    fn wiki_section(&self, family: &str) -> Option<Div> {
        let lines = self.wiki.get(family)?;
        let body = match lines {
            None => register(
                tr!("Consultando el wiki…", "Reading the wiki…"),
                8.,
                palette().platinum_deep,
            ),
            Some(lines) if lines.is_empty() => return None,
            Some(lines) => lines
                .iter()
                .fold(div().flex().flex_col().gap(px(4.)), |list, line| {
                    list.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(rgb(palette().platinum_dim))
                            .child(line.clone()),
                    )
                }),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .bg(rgb(palette().plate))
                .border_1()
                .border_color(rgb(palette().rule))
                .child(register(
                    tr!("CÓMO SE CONSIGUE · WIKI", "HOW TO GET IT · WIKI"),
                    9.,
                    palette().gold,
                ))
                .child(body),
        )
    }

    /// The family's drops after the filters, relics folded to one row each (their best
    /// refinement for this item), most likely first.
    fn rows<'a>(&self, codex: &'a Codex, family: &str) -> Vec<&'a Drop> {
        let mut best_relic: HashMap<(&str, &str), &Drop> = HashMap::new();
        let mut rows = Vec::new();
        for drop in codex.family_drops(family) {
            if !self.kinds.is_empty() && !self.kinds.contains(&drop.kind) {
                continue;
            }
            if self
                .part
                .as_deref()
                .is_some_and(|part| part != part_label(&drop.item))
            {
                continue;
            }
            if self.hide_events && drop.event {
                continue;
            }
            if let Some(relic) = drop.relic() {
                if self.hide_vaulted && codex.vaulted(relic) {
                    continue;
                }
                let best = best_relic
                    .entry((drop.item.as_str(), relic))
                    .or_insert(drop);
                if drop.chance > best.chance {
                    *best = drop;
                }
                continue;
            }
            rows.push(drop);
        }
        rows.extend(best_relic.into_values());
        rows.sort_by(|a, b| {
            b.chance
                .total_cmp(&a.chance)
                .then(a.item.cmp(&b.item))
                .then(a.source.cmp(&b.source))
        });
        rows
    }

    /// For each part, the likeliest place to get it: the answer to "where do I go".
    fn best_places(&self, codex: &Codex, family: &str, width: f32, cx: &mut Context<Self>) -> Div {
        let items: Vec<&String> = codex.dropping(family).collect();
        let card = if width >= 700. {
            (width - 8.) / 2.
        } else {
            width
        };
        let mut grid = div().flex().flex_wrap().gap(px(8.));
        for item in items {
            let best = codex
                .drops_of(item)
                .filter(|drop| !drop.relic().is_some_and(|relic| codex.vaulted(relic)))
                .filter(|drop| !drop.event)
                .max_by(|a, b| a.chance.total_cmp(&b.chance));
            let enemy = best.filter(|drop| met_in_missions(drop)).map(source_name);
            let key = format!("best|{item}");
            let opened = enemy.is_some() && self.expanded.contains(&key);
            let body = match best {
                Some(drop) => div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(register(part_shown(item), 9., palette().gold))
                            .child(register(percent(drop.chance), 10., ease_color(drop.chance))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(mark(place(drop), 13., palette().platinum))
                            .when(enemy.is_some(), |line| {
                                line.child(register(
                                    if opened {
                                        tr!("▾ DÓNDE ESTÁ", "▾ WHERE IT IS")
                                    } else {
                                        tr!("▸ DÓNDE ESTÁ", "▸ WHERE IT IS")
                                    },
                                    7.,
                                    palette().gold_dim,
                                ))
                            }),
                    )
                    .child(register(
                        trf!(
                            "{} · casi seguro en {}",
                            "{} · near-certain in {}",
                            expected(drop),
                            guaranteed(drop)
                        ),
                        8.,
                        palette().platinum_dim,
                    )),
                None => div()
                    .flex()
                    .flex_col()
                    .child(register(part_shown(item), 9., palette().gold))
                    .child(register(
                        tr!(
                            "Solo en reliquias vaulteadas o eventos",
                            "Only in vaulted relics or events"
                        ),
                        8.,
                        palette().oxblood,
                    )),
            };
            let mut tile = div()
                .id(SharedString::from(format!("codex-best-{item}")))
                .w(px(card))
                .flex()
                .flex_col()
                .bg(rgb(palette().plate))
                .border_1()
                .border_color(rgb(palette().rule))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .p(px(10.))
                        .child(self.icon(item, 36.))
                        .child(body),
                );
            if let Some(enemy) = enemy {
                if opened {
                    tile = tile.child(self.enemy_places(&enemy, 56.));
                }
                tile = tile
                    .cursor_pointer()
                    .hover(|style| style.border_color(rgb(palette().gold)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.toggle(key.clone(), Some(enemy.clone()), cx)
                    }));
            }
            grid = grid.child(tile);
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(register(
                tr!(
                    "DÓNDE IR · MEJOR OPCIÓN POR PIEZA",
                    "WHERE TO GO · BEST PLACE PER PART"
                ),
                9.,
                palette().gold,
            ))
            .child(grid)
    }

    fn filters(&self, codex: &Codex, family: &str, cx: &mut Context<Self>) -> Div {
        let drops = codex.family_drops(family);
        let kinds: BTreeSet<Kind> = drops.iter().map(|drop| drop.kind).collect();
        // Filter key -> what the chip shows.
        let parts: std::collections::BTreeMap<String, String> = codex
            .dropping(family)
            .map(|i| (part_label(i), part_shown(i)))
            .collect();
        let has_relics = kinds.contains(&Kind::Relic);
        let has_events = drops.iter().any(|drop| drop.event);
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
        if kinds.len() > 1 {
            for kind in kinds {
                let on = self.kinds.contains(&kind);
                row = row.child(
                    chip(
                        SharedString::from(format!("codex-kind-{kind:?}")),
                        kind.label(),
                        on,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !v.kinds.remove(&kind) {
                            v.kinds.insert(kind);
                        }
                        v.shown = ROWS;
                        cx.notify()
                    })),
                );
            }
        }
        if parts.len() > 1 {
            row = row.child(div().w(px(6.)));
            for (part, shown) in parts {
                let on = self.part.as_deref() == Some(part.as_str());
                let chosen = part.clone();
                row = row.child(
                    chip(
                        SharedString::from(format!("codex-part-{part}")),
                        shown.to_uppercase(),
                        on,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.part = if on { None } else { Some(chosen.clone()) };
                        v.shown = ROWS;
                        cx.notify()
                    })),
                );
            }
        }
        if has_relics {
            let on = self.hide_vaulted;
            row = row.child(div().w(px(6.))).child(
                chip("codex-vaulted", tr!("SIN VAULTEADAS", "NO VAULTED"), on).on_click(
                    cx.listener(move |v, _, _, cx| {
                        v.hide_vaulted = !on;
                        cx.notify()
                    }),
                ),
            );
        }
        if has_events {
            let on = self.hide_events;
            row = row.child(
                chip("codex-events", tr!("SIN EVENTOS", "NO EVENTS"), on).on_click(cx.listener(
                    move |v, _, _, cx| {
                        v.hide_events = !on;
                        cx.notify()
                    },
                )),
            );
        }
        row
    }

    /// The tags after a place: vaulted, event, standing cost.
    fn tags(&self, codex: &Codex, drop: &Drop) -> Div {
        let mut tags = div().flex().flex_wrap().gap(px(4.));
        if drop.relic().is_some_and(|relic| codex.vaulted(relic)) {
            tags = tags.child(hallmark(
                tr!("VAULTEADA", "VAULTED"),
                palette().touchstone,
                rgb(palette().oxblood),
            ));
        }
        if drop.event {
            tags = tags.child(hallmark(
                tr!("EVENTO", "EVENT"),
                palette().touchstone,
                rgb(palette().gold_dim),
            ));
        }
        if let Some(standing) = drop.standing {
            tags = tags.child(register(
                trf!("{standing} reputación", "{standing} standing"),
                8.,
                palette().platinum_dim,
            ));
        }
        tags
    }

    /// Where a relic drops, under its row.
    fn relic_places(&self, codex: &Codex, relic: &str) -> Div {
        let sources = codex.relic_sources(relic);
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .pl(px(46.))
            .py(px(6.))
            .bg(rgb(palette().well));
        if sources.is_empty() {
            return list.child(register(
                tr!(
                    "Vaulteada: ya no cae en ninguna misión. Solo por intercambio.",
                    "Vaulted: no mission drops it any more. Trade only."
                ),
                8.,
                palette().oxblood,
            ));
        }
        list = list.child(register(
            trf!(
                "DÓNDE CAE {}",
                "WHERE {} DROPS",
                crate::names::item(relic).to_uppercase()
            ),
            8.,
            palette().gold_dim,
        ));
        for drop in sources.iter().take(RELIC_PLACES) {
            list = list.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(register(percent(drop.chance), 9., ease_color(drop.chance)))
                    .child(mark(place(drop), 12., palette().platinum_dim))
                    .child(register(expected(drop), 8., palette().platinum_deep)),
            );
        }
        if sources.len() > RELIC_PLACES {
            list = list.child(register(
                trf!(
                    "y {} sitios más",
                    "and {} more places",
                    sources.len() - RELIC_PLACES
                ),
                8.,
                palette().platinum_deep,
            ));
        }
        list
    }

    fn row(
        &self,
        codex: &Codex,
        drop: &Drop,
        index: usize,
        wide: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let relic = drop.relic().map(str::to_owned);
        let enemy = met_in_missions(drop).then(|| source_name(drop));
        let key = format!("{}|{}", drop.item, drop.source);
        let opens = relic.is_some() || enemy.is_some();
        let opened = opens && self.expanded.contains(&key);
        let hint = enemy.is_some().then(|| {
            register(
                if opened {
                    tr!("▾ DÓNDE ESTÁ", "▾ WHERE IT IS")
                } else {
                    tr!("▸ DÓNDE ESTÁ", "▸ WHERE IT IS")
                },
                7.,
                palette().gold_dim,
            )
        });
        let ground = if index.is_multiple_of(2) {
            palette().plate
        } else {
            palette().touchstone
        };
        let chance = register(percent(drop.chance), 10., ease_color(drop.chance));
        let line = if wide {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(8.))
                .py(px(5.))
                .child(
                    div()
                        .w(px(200.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.icon(&drop.item, 24.))
                        .child(register(part_shown(&drop.item), 9., palette().platinum)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(mark(place(drop), 13., palette().platinum))
                        .child(register(drop.kind.label(), 7., palette().platinum_deep))
                        .child(self.tags(codex, drop))
                        .children(hint),
                )
                .child(div().w(px(70.)).flex_none().child(chance))
                .child(div().w(px(120.)).flex_none().child(register(
                    expected(drop),
                    9.,
                    palette().platinum_dim,
                )))
                .child(div().w(px(150.)).flex_none().child(register(
                    guaranteed(drop),
                    9.,
                    palette().platinum_dim,
                )))
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(6.))
                .child(self.icon(&drop.item, 28.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(register(part_shown(&drop.item), 9., palette().gold))
                                .child(chance)
                                .child(register(drop.kind.label(), 7., palette().platinum_deep)),
                        )
                        .child(mark(place(drop), 12., palette().platinum))
                        .child(self.tags(codex, drop).children(hint))
                        .child(register(
                            format!("{} · {}", expected(drop), guaranteed(drop)),
                            8.,
                            palette().platinum_dim,
                        )),
                )
        };
        let mut row = div()
            .id(SharedString::from(format!("codex-row-{index}")))
            .flex()
            .flex_col()
            .bg(rgb(ground))
            .child(line);
        if opened {
            if let Some(relic) = &relic {
                row = row.child(self.relic_places(codex, relic));
            } else if let Some(enemy) = &enemy {
                row = row.child(self.enemy_places(enemy, 46.));
            }
        }
        if opens {
            row = row
                .cursor_pointer()
                .hover(|style| style.bg(rgb(palette().raised)))
                .on_click(cx.listener(move |v, _, _, cx| v.toggle(key.clone(), enemy.clone(), cx)));
        }
        row.into_any_element()
    }

    fn table(&self, codex: &Codex, family: &str, width: f32, cx: &mut Context<Self>) -> Div {
        let rows = self.rows(codex, family);
        let wide = width >= TABLE_WIDTH;
        let total = rows.len();
        let mut table = div().flex().flex_col().gap(px(1.));
        if wide {
            let head = |text: &'static str, w: Option<f32>| {
                let cell = register(text, 8., palette().gold_dim);
                match w {
                    Some(w) => div().w(px(w)).flex_none().child(cell),
                    None => div().flex_1().child(cell),
                }
            };
            table = table.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .px(px(8.))
                    .py(px(4.))
                    .child(head(tr!("PIEZA", "PART"), Some(200.)))
                    .child(head(tr!("FUENTE / ROTACIÓN", "SOURCE / ROTATION"), None))
                    .child(head(tr!("PROB.", "CHANCE"), Some(70.)))
                    .child(head(tr!("ESPERADO", "EXPECTED"), Some(120.)))
                    .child(head(tr!("CASI GARANTIZADO", "NEAR-CERTAIN"), Some(150.))),
            );
        }
        for (index, drop) in rows.iter().take(self.shown).enumerate() {
            table = table.child(self.row(codex, drop, index, wide, cx));
        }
        if total == 0 {
            table = table.child(prose(tr!(
                "Nada con estos filtros.",
                "Nothing with these filters."
            )));
        }
        if total > self.shown {
            table = table.child(
                div().pt(px(6.)).child(
                    stamp(
                        "codex-more",
                        trf!(
                            "Ver más ({} de {total})",
                            "Show more ({} of {total})",
                            self.shown
                        ),
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.shown += ROWS * 2;
                        cx.notify()
                    })),
                ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(register(
                trf!("TODAS LAS FUENTES · {total}", "ALL SOURCES · {total}"),
                9.,
                palette().gold,
            ))
            .child(table)
    }

    fn matches(&self, codex: &Codex, query: &str, cx: &mut Context<Self>) -> Div {
        let found = codex.find(query, MATCHES);
        let mut row = div().flex().flex_wrap().gap(px(6.));
        if found.is_empty() {
            return row.child(prose(tr!(
                "Nada coincide. Prueba con otro nombre, en español o en inglés.",
                "Nothing matches. Try another name."
            )));
        }
        for family in found {
            let on = self.open.as_deref() == Some(family);
            let name = family.to_string();
            let parts = codex.items(family).len();
            let shown = crate::names::item(family);
            let label = if parts > 1 {
                format!("{shown} · {parts}")
            } else {
                shown
            };
            row = row.child(
                div()
                    .id(SharedString::from(format!("codex-family-{family}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(4.))
                    .cursor_pointer()
                    .bg(rgb(if on {
                        palette().platinum
                    } else {
                        palette().raised
                    }))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().platinum
                    } else {
                        palette().rule_control
                    }))
                    .hover(|style| style.border_color(rgb(palette().gold)))
                    .child(self.icon(family, 20.))
                    .child(register(
                        label,
                        9.,
                        if on {
                            palette().touchstone
                        } else {
                            palette().platinum_dim
                        },
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| v.open(&name, cx))),
            );
        }
        row
    }
}

fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(10.))
        .py(px(6.))
        .bg(rgb(if on {
            palette().platinum
        } else {
            palette().raised
        }))
        .border_1()
        .border_color(rgb(if on {
            palette().platinum
        } else {
            palette().rule_control
        }))
        .hover(|style| style.border_color(rgb(palette().gold)))
        .child(register(
            label,
            9.,
            if on {
                palette().touchstone
            } else {
                palette().platinum_dim
            },
        ))
}

impl Render for CodexView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = f32::from(window.viewport_size().width);
        let width = content_width(viewport);
        let small = compact(viewport);
        let mut page = div().w(px(width)).flex().flex_col().gap(px(14.));
        page = page.child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(px(12.))
                .child(title(tr!("Códice", "Codex"), if small { 20. } else { 28. }))
                .when_some(self.codex.as_ref(), |row, codex| {
                    row.child(register(
                        trf!(
                            "{} objetos · {} fuentes · tablas oficiales de DE",
                            "{} items · {} sources · DE's official tables",
                            codex.family_count(),
                            codex.len()
                        ),
                        8.,
                        palette().platinum_deep,
                    ))
                }),
        );
        page = page.child(self.search.clone());
        let Some(codex) = self.codex.clone() else {
            return page.child(match &self.failed {
                Some(error) => register(
                    trf!(
                        "No se pudieron cargar las tablas de drops: {error}",
                        "Could not load the drop tables: {error}"
                    ),
                    9.,
                    palette().oxblood,
                ),
                None => register(
                    tr!("Cargando las tablas de drops…", "Loading the drop tables…"),
                    9.,
                    palette().platinum_dim,
                ),
            });
        };
        let query = self.search.read(cx).text().to_string();
        if query.trim().is_empty() && self.open.is_none() {
            return page.child(prose(
                tr!(
                    "Busca cualquier cosa que caiga en el juego: una pieza, un warframe, un mod, un arcano, un recurso o una reliquia. Verás dónde se consigue, con qué probabilidad por intento y cuántos intentos hacen falta. Las reliquias se abren para ver dónde caen, y los enemigos para ver dónde aparecen.",
                    "Search anything the game drops: a part, a warframe, a mod, an arcane, a resource or a relic. See where to get it, the chance per try and how many tries it takes. Relics open onto where they drop, and enemies onto where they appear."
                ),
            ));
        }
        if !query.trim().is_empty() {
            page = page.child(self.matches(&codex, &query, cx));
        }
        if let Some(family) = self.open.clone() {
            page = page
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .pt(px(4.))
                        .child(self.icon(&family, if small { 40. } else { 56. }))
                        .child(title(
                            crate::names::item(&family),
                            if small { 18. } else { 24. },
                        )),
                )
                .when_some(self.locations.get(&family).map(Found::shown), |page, found| {
                    page.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .p(px(10.))
                            .bg(rgb(palette().plate))
                            .border_1()
                            .border_color(rgb(palette().rule))
                            .child(register(tr!("DÓNDE SE ENCUENTRA", "WHERE IT IS FOUND"), 9., palette().gold))
                            .child(mark(found, 13., palette().platinum)),
                    )
                })
                .when(codex.family_drops(&family).is_empty(), |page| {
                    page.child(prose(
                        tr!(
                            "No aparece en las tablas de drops de DE: se consigue como recompensa fija, en una tienda o fabricándolo.",
                            "Not in DE's drop tables: it comes as a fixed reward, from a vendor or by crafting it."
                        ),
                    ))
                })
                .when(!codex.family_drops(&family).is_empty(), |page| {
                    page.child(self.best_places(&codex, &family, width, cx))
                })
                .when_some(self.wiki_section(&family), |page, section| page.child(section))
                .when(!codex.family_drops(&family).is_empty(), |page| {
                    page.child(self.filters(&codex, &family, cx))
                        .child(self.table(&codex, &family, width, cx))
                })
                .child(register(
                    tr!(
                        "Probabilidad por intento. «Casi garantizado»: intentos para tenerlo con un 99,9% de seguridad (± lo que va del 99% al 99,99%).",
                        "Chance per try. \"Near-certain\": tries to have it with 99.9% certainty (± the span from 99% to 99.99%)."
                    ),
                    8.,
                    palette().platinum_deep,
                ));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's prelude has its own `test` attribute.
    use super::{internal, location, part_label, percent};

    #[test]
    fn odds_read_in_spanish() {
        assert_eq!(percent(0.1), "10%");
        assert_eq!(percent(0.025), "2,5%");
        assert_eq!(percent(0.2581), "25,81%");
        assert_eq!(percent(0.0025), "0,25%");
        assert_eq!(percent(1.0), "100%");
        assert_eq!(part_label("Nokko Chassis Blueprint"), "Chassis Blueprint");
        assert_eq!(part_label("Vitality"), "Vitality");
        assert_eq!(part_label("300X Ferrite"), "300X Ferrite");
        assert!(internal("Zarimandogtag") && internal("Plantitem"));
        assert!(!internal("Ferrite") && !internal("Voidplume Quill"));
        assert_eq!(
            location("Alloy pellets.\n\nLocation: Mercury, Earth").as_deref(),
            Some("Mercury, Earth")
        );
    }
}
