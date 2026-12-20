//! The BUILDS tab: pick a warframe, slot its aura, exilus and eight mods, set forma and the
//! reactor, and read the capacity and the stats they add up to. Offline: the mod data is WFCD's
//! export and the arithmetic is `calc`, so the tab never touches the game. Which mods are owned
//! comes from the last inventory sync, when there is one, only to filter the list.

use super::{
    ArcaneDef, Build, BuildData, FrameDef, ModDef, Polarity, SlotId, Slotted, calc, data,
    import::{self, GameBuilds, GameConfig},
    recommend::{self, Community, Proposal, WeaponKind},
    shards::{self as shard_table, Color as ShardColor},
};
use crate::{
    backend::Shared,
    desktop::*,
    pages::prose,
    text_field::{FieldEvent, TextField},
};
use gpui::{prelude::*, *};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use warframe_domain::Category;

const FILE: &str = "builds.json";
/// WFCD's image folder, the one host `thumbs` fetches item art from.
const ART: &str = "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/img/";
/// The wiki's polarity icons, the one other host `thumbs` fetches from.
const WIKI_ICONS: &str = "https://wiki.warframe.com/images/";
/// Mod cards shown at once in the library; the search narrows the rest.
const LIST: usize = 90;
const POLARITIES: [Polarity; 8] = [
    Polarity::Madurai,
    Polarity::Vazarin,
    Polarity::Naramon,
    Polarity::Zenurik,
    Polarity::Unairu,
    Polarity::Penjaga,
    Polarity::Umbra,
    Polarity::Universal,
];

/// One build per warframe, and which warframe was open last.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    current: Option<String>,
    builds: BTreeMap<String, Build>,
}

impl Saved {
    fn load(dir: &Path) -> Self {
        fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) {
        let Ok(bytes) = serde_json::to_vec_pretty(self) else {
            return;
        };
        let temp = dir.join(format!("{FILE}.tmp"));
        if fs::write(&temp, bytes).is_ok() {
            let _ = fs::rename(temp, dir.join(FILE));
        }
    }
}

pub struct BuildsView {
    dir: PathBuf,
    backend: Shared,
    data: Option<Arc<BuildData>>,
    loading: bool,
    failed: Option<String>,
    saved: Saved,
    /// The open warframe's build, also kept in `saved`.
    build: Option<Build>,
    selected: SlotId,
    /// The arcane slot being edited, when one is: the library then offers arcanes.
    arcane_slot: Option<u8>,
    /// The Archon shard socket being edited, when one is.
    shard_slot: Option<u8>,
    /// Whether shards picked now are tauforged.
    tauforged: bool,
    /// Whether the stats count conditional arcanes as met; the Arsenal does not.
    conditional: bool,
    /// The narrow window's one visible section; wide windows show them all.
    pane: Pane,
    /// Whether the window is narrow enough for one section at a time, as the last render found.
    narrow: bool,
    /// The board column's scroller, so Page Up/Down can move it.
    board_scroll: ScrollHandle,
    frame_search: Entity<TextField>,
    mod_search: Entity<TextField>,
    owned_only: bool,
    /// Mod names held in the synced inventory.
    owned: HashSet<String>,
    /// The frames' configs as the game holds them, from the last Full sync.
    game: GameBuilds,
    /// The equipped frame's `unique` and the config its loadout uses, from the same sync.
    equipped: Option<(String, usize)>,
    /// The weapons each frame is carried with in the saved loadouts, primary first, the
    /// equipped loadout's before the rest.
    arsenal: HashMap<String, Vec<String>>,
    /// Each frame's community builds as read, or why they could not be.
    community: HashMap<String, Result<Community, String>>,
    /// The frame whose community builds are being read now.
    asking: Option<String>,
    /// Which community build the recommendation aims at; `None` is their consensus.
    aim: Option<usize>,
    /// Whether the recommendation may suggest mods the synced inventory does not hold.
    aim_any: bool,
    proposal: Option<Proposal>,
    /// Classes of the arsenal's weapons, read from the catalogue once.
    kinds: HashMap<String, WeaponKind>,
    /// Card art and portraits by URL, fetched once through `thumbs` and cached on disk.
    art: HashMap<String, Arc<Image>>,
    asked: RefCell<HashSet<String>>,
    thumbs: std::sync::mpsc::Sender<String>,
    /// A narrow window: cards drop the art strip and keep only a slim top bar.
    pub compact: bool,
}

/// The sections a narrow window shows one at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Board,
    Library,
    Stats,
}

fn polarity_name(polarity: Polarity) -> &'static str {
    match polarity {
        Polarity::Madurai => "MADURAI",
        Polarity::Vazarin => "VAZARIN",
        Polarity::Naramon => "NARAMON",
        Polarity::Zenurik => "ZENURIK",
        Polarity::Unairu => "UNAIRU",
        Polarity::Penjaga => "PENJAGA",
        Polarity::Umbra => "UMBRA",
        Polarity::Universal => "UNIVERSAL",
    }
}

fn polarity_short(polarity: Option<Polarity>) -> &'static str {
    match polarity {
        Some(Polarity::Madurai) => "V",
        Some(Polarity::Vazarin) => "D",
        Some(Polarity::Naramon) => "—",
        Some(Polarity::Zenurik) => "=",
        Some(Polarity::Unairu) => "Y",
        Some(Polarity::Penjaga) => "P",
        Some(Polarity::Umbra) => "U",
        Some(Polarity::Universal) => "*",
        None => "·",
    }
}

/// A mod's or arcane's name in the app's language, else the English one.
fn shown_name(unique: &str, english: &str) -> String {
    crate::names::text(unique).map_or_else(|| english.to_owned(), |text| text.name)
}

/// A warframe's name in the app's language, else the English one.
fn shown_frame_name(frame: &FrameDef) -> String {
    crate::names::text(&frame.unique)
        .map(|text| text.name)
        .unwrap_or_else(|| crate::names::item(&frame.name))
}

/// A mod's stat lines at `rank` in the app's language, else the English ones.
fn mod_lines(module: &ModDef, rank: u8) -> Vec<String> {
    let english = module
        .ranks
        .get(usize::from(rank))
        .map(|rank| rank.text.clone())
        .unwrap_or_default();
    crate::names::text(&module.unique)
        .and_then(|text| text.ranks.get(usize::from(rank)).cloned())
        .filter(|lines| !lines.is_empty())
        .unwrap_or(english)
}

/// An arcane's stat lines at `rank` in the app's language, else the English ones.
fn arcane_lines(arcane: &ArcaneDef, rank: u8) -> Vec<String> {
    let rank = rank.min(arcane.max_rank);
    let english = arcane
        .ranks
        .get(usize::from(rank))
        .map(|rank| rank.text.clone())
        .unwrap_or_default();
    crate::names::text(&arcane.unique)
        .and_then(|text| text.ranks.get(usize::from(rank)).cloned())
        .filter(|lines| !lines.is_empty())
        .unwrap_or(english)
}

/// Whether every word of `query` is in the normalized `haystack`.
fn words_match(haystack: &str, query: &str) -> bool {
    let query = crate::names::normalize(query);
    query.split_whitespace().all(|word| haystack.contains(word))
}

/// The English name, the item name and the uniqueName's own text, normalized.
fn search_haystack(english: &str, unique: &str) -> String {
    let mut hay = crate::names::searchable(english);
    if let Some(text) = crate::names::text(unique) {
        hay.push(' ');
        hay.push_str(&crate::names::normalize(&text.name));
    }
    hay
}

fn slot_id(slot: SlotId) -> String {
    match slot {
        SlotId::Aura => "AURA".into(),
        SlotId::Exilus => "EXILUS".into(),
        SlotId::General(index) => format!("RANURA {}", index + 1),
    }
}

fn slot_label(slot: SlotId) -> String {
    match slot {
        SlotId::Aura => tr!("AURA", "AURA").into(),
        SlotId::Exilus => tr!("EXILUS", "EXILUS").into(),
        SlotId::General(index) => trf!("RANURA {}", "SLOT {}", index + 1),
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

/// Whether the theme draws on a light ground, where the black polarity icons read.
fn light_ground() -> bool {
    let well = palette().well;
    let (r, g, b) = ((well >> 16) & 0xff, (well >> 8) & 0xff, well & 0xff);
    r * 299 + g * 587 + b * 114 > 128 * 1000
}

fn percent(value: f32) -> String {
    format!("{:.0}%", value * 100.)
}

impl BuildsView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let frame_search =
            cx.new(|cx| TextField::translated("Buscar warframe", "Search warframe", cx));
        let mod_search =
            cx.new(|cx| TextField::translated("Buscar mod o atributo", "Search mod or stat", cx));
        cx.subscribe(&frame_search, |_, _, _: &FieldEvent, cx| cx.notify())
            .detach();
        cx.subscribe(&mod_search, |_, _, _: &FieldEvent, cx| cx.notify())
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
        let saved = Saved::load(&dir);
        let build = saved
            .current
            .as_ref()
            .and_then(|current| saved.builds.get(current))
            .cloned();
        let mut view = Self {
            dir,
            backend,
            data: None,
            loading: false,
            failed: None,
            saved,
            build,
            selected: SlotId::General(0),
            arcane_slot: None,
            shard_slot: None,
            tauforged: false,
            conditional: false,
            pane: Pane::Board,
            narrow: false,
            board_scroll: ScrollHandle::new(),
            frame_search,
            mod_search,
            owned_only: false,
            owned: HashSet::new(),
            game: GameBuilds::default(),
            equipped: None,
            arsenal: HashMap::new(),
            community: HashMap::new(),
            asking: None,
            aim: None,
            aim_any: false,
            proposal: None,
            kinds: HashMap::new(),
            art: HashMap::new(),
            asked: RefCell::new(HashSet::new()),
            thumbs,
            compact: false,
        };
        view.refresh(cx);
        view
    }

    /// Page Up/Down, Home and End on the board column. False for any other key.
    pub fn key_scroll(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let scrolled = key_scroll(&self.board_scroll, key);
        if scrolled {
            cx.notify();
        }
        scrolled
    }

    /// Load the mod data (from cache, downloading when stale) and the owned mods.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let (dir, backend) = (self.dir.clone(), self.backend.clone());
        let read = cx.background_spawn(async move {
            let data = data::refresh(&dir).map_err(|error| error.to_string());
            let owned = backend
                .view()
                .map(|view| {
                    view.collection()
                        .items()
                        .iter()
                        .filter(|item| {
                            matches!(item.category(), Category::Mod | Category::Arcane)
                                && item.quantity() > 0
                        })
                        .map(|item| item.name().to_owned())
                        .collect::<HashSet<_>>()
                })
                .unwrap_or_default();
            let game = import::load(&dir);
            let equipped = {
                let backend = backend.lock();
                let loadouts = &backend.loadouts;
                loadouts
                    .current
                    .and_then(|slot| loadouts.get(slot))
                    .and_then(|preset| {
                        preset
                            .gear
                            .iter()
                            .find(|gear| gear.slot == crate::loadouts::Slot::Warframe)
                    })
                    .map(|gear| (gear.path.clone(), gear.config as usize))
            };
            let arsenal = {
                let backend = backend.lock();
                let loadouts = &backend.loadouts;
                let mut presets: Vec<&crate::loadouts::Preset> = loadouts.presets.iter().collect();
                // The equipped loadout first: what the frame is carried with now.
                presets.sort_by_key(|preset| Some(preset.slot) != loadouts.current);
                let mut arsenal: HashMap<String, Vec<String>> = HashMap::new();
                for preset in presets {
                    use crate::loadouts::Slot;
                    let Some(frame) = preset.gear.iter().find(|gear| gear.slot == Slot::Warframe)
                    else {
                        continue;
                    };
                    let weapons = arsenal.entry(frame.path.clone()).or_default();
                    for slot in [Slot::Primary, Slot::Secondary, Slot::Melee] {
                        if let Some(gear) = preset.gear.iter().find(|gear| gear.slot == slot)
                            && !weapons.contains(&gear.path)
                        {
                            weapons.push(gear.path.clone());
                        }
                    }
                }
                arsenal
            };
            (data, owned, game, equipped, arsenal)
        });
        cx.spawn(async move |this, cx| {
            let (data, owned, game, equipped, arsenal) = read.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match data {
                    Ok(data) => {
                        v.data = Some(Arc::new(data));
                        v.failed = None;
                    }
                    Err(error) => {
                        log::warn!("builds: no se pudieron cargar los datos de mods: {error}");
                        v.failed = Some(error);
                    }
                }
                v.owned = owned;
                v.game = game;
                v.equipped = equipped;
                v.arsenal = arsenal;
                // Builds imported before arcanes and shards were read get them now.
                let mut filled = false;
                for build in v.saved.builds.values_mut().chain(v.build.as_mut()) {
                    filled |= fill_from_game(build, &v.game);
                }
                if filled {
                    v.store();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The image for a WFCD file name, asking for it once when it is not loaded yet.
    fn art(&self, file: Option<&str>) -> Option<Arc<Image>> {
        self.fetched(format!("{ART}{}", file?))
    }

    fn fetched(&self, url: String) -> Option<Arc<Image>> {
        if let Some(image) = self.art.get(&url) {
            return Some(image.clone());
        }
        if self.asked.borrow_mut().insert(url.clone()) {
            let _ = self.thumbs.send(url);
        }
        None
    }

    /// The game's own polarity glyph, from the wiki's icons, or the slot's letter until it has
    /// loaded. An unpolarized slot shows a dot. `on_art` is the dark strip over a card's art, where
    /// the white icon reads in every theme; elsewhere the icon follows the theme's ground.
    fn polarity_icon(&self, polarity: Option<Polarity>, size: f32, on_art: bool) -> AnyElement {
        let dark = on_art || !light_ground();
        let icon = polarity.and_then(|polarity| {
            let name = match polarity {
                Polarity::Madurai => "Madurai",
                Polarity::Vazarin => "Vazarin",
                Polarity::Naramon => "Naramon",
                Polarity::Zenurik => "Zenurik",
                Polarity::Unairu => "Unairu",
                Polarity::Penjaga => "Penjaga",
                Polarity::Umbra => "Umbra",
                Polarity::Universal => "Any",
            };
            let shade = if dark { "White" } else { "Black" };
            self.fetched(format!("{WIKI_ICONS}{name}_Pol%28x{shade}%29.png"))
        });
        match icon {
            Some(icon) => img(icon)
                .size(px(size))
                .flex_none()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => register(
                polarity_short(polarity),
                size * 0.7,
                if on_art { 0xf5f2e6 } else { palette().platinum },
            )
            .into_any_element(),
        }
    }

    fn store(&mut self) {
        if let Some(build) = &self.build {
            self.saved.current = Some(build.frame.clone());
            self.saved.builds.insert(build.frame.clone(), build.clone());
        }
        self.saved.save(&self.dir);
    }

    fn open_frame(&mut self, unique: String, cx: &mut Context<Self>) {
        let build = self
            .saved
            .builds
            .get(&unique)
            .cloned()
            .unwrap_or_else(|| Build {
                frame: unique.clone(),
                ..Build::default()
            });
        self.build = Some(build);
        self.selected = SlotId::General(0);
        self.proposal = None;
        self.aim = None;
        self.arcane_slot = None;
        self.shard_slot = None;
        self.frame_search
            .update(cx, |field, cx| field.set_text("", cx));
        self.store();
        cx.notify();
    }

    fn slot(&self, slot: SlotId) -> Option<&Slotted> {
        let build = self.build.as_ref()?;
        match slot {
            SlotId::Aura => build.aura.as_ref(),
            SlotId::Exilus => build.exilus.as_ref(),
            SlotId::General(index) => build.general.get(index as usize)?.as_ref(),
        }
    }

    fn slot_mut(build: &mut Build, slot: SlotId) -> Option<&mut Option<Slotted>> {
        match slot {
            SlotId::Aura => Some(&mut build.aura),
            SlotId::Exilus => Some(&mut build.exilus),
            SlotId::General(index) => build.general.get_mut(index as usize),
        }
    }

    fn forma_mut(build: &mut Build, slot: SlotId) -> Option<&mut Option<Polarity>> {
        match slot {
            SlotId::Aura => Some(&mut build.forma_aura),
            SlotId::Exilus => Some(&mut build.forma_exilus),
            SlotId::General(index) => build.forma_general.get_mut(index as usize),
        }
    }

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Build)) {
        // A proposal is made against the build as it was.
        self.proposal = None;
        if let Some(build) = self.build.as_mut() {
            change(build);
            self.store();
            cx.notify();
        }
    }

    fn put(&mut self, unique: String, max_rank: u8, cx: &mut Context<Self>) {
        let slot = self.selected;
        self.edit(cx, |build| {
            if let Some(place) = Self::slot_mut(build, slot) {
                *place = Some(Slotted {
                    unique,
                    rank: max_rank,
                });
            }
        });
        // The next empty general slot is the likely next target.
        if let (SlotId::General(_), Some(build)) = (slot, self.build.as_ref())
            && let Some(free) = build.general.iter().position(Option::is_none)
        {
            self.selected = SlotId::General(free as u8);
        }
    }

    /// Read the open frame's community builds (cache, else Overframe) and the classes of the
    /// weapons it is carried with, off the window's thread, then propose.
    fn recommend(&mut self, cx: &mut Context<Self>) {
        let (Some(build), Some(data)) = (self.build.as_ref(), self.data.as_ref()) else {
            return;
        };
        let Some(frame) = data.frame(&build.frame) else {
            return;
        };
        let unique = build.frame.clone();
        if matches!(self.community.get(&unique), Some(Ok(_))) {
            self.propose();
            cx.notify();
            return;
        }
        if self.asking.is_some() {
            return;
        }
        self.asking = Some(unique.clone());
        let name = frame.name.clone();
        let dir = self.dir.clone();
        let weapons: Vec<String> = self
            .arsenal
            .values()
            .flatten()
            .filter(|path| !self.kinds.contains_key(*path))
            .cloned()
            .collect();
        let read = cx.background_spawn(async move {
            let community = recommend::community(&dir, &name).map_err(|error| error.to_string());
            (community, recommend::weapon_kinds(&dir, &weapons))
        });
        cx.spawn(async move |this, cx| {
            let (community, kinds) = read.await;
            let _ = this.update(cx, |v, cx| {
                v.asking = None;
                if let Err(error) = &community {
                    log::warn!("builds: recomendación sin datos de Overframe: {error}");
                }
                v.community.insert(unique, community);
                v.kinds.extend(kinds);
                v.propose();
                cx.notify();
            });
        })
        .detach();
    }

    /// Recompute the proposal for the open build, aimed at the chosen community build.
    fn propose(&mut self) {
        let (Some(build), Some(data)) = (self.build.as_ref(), self.data.as_ref()) else {
            return;
        };
        let Some(Ok(community)) = self.community.get(&build.frame) else {
            self.proposal = None;
            return;
        };
        let target = match self.aim.and_then(|index| community.builds.get(index)) {
            Some(chosen) => Some(chosen.target),
            None => community.consensus(),
        };
        let Some(target) = target else {
            return;
        };
        let weapons: Vec<WeaponKind> = self
            .arsenal
            .get(&build.frame)
            .into_iter()
            .flatten()
            .filter_map(|path| self.kinds.get(path).copied())
            .collect();
        let owned = &self.owned;
        let only_owned = !self.aim_any && !owned.is_empty();
        let usable = |module: &ModDef| !only_owned || owned.contains(&module.name);
        self.proposal = Some(recommend::complete(data, build, &target, &usable, &weapons));
    }

    /// The recommendation: a button until asked, then the target, what it would add and the
    /// result, to apply or dismiss.
    fn recommend_panel(&self, data: &BuildData, build: &Build, cx: &mut Context<Self>) -> Div {
        let panel = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .bg(rgb(palette().well))
            .border_1()
            .border_color(rgb(palette().rule));
        if self.asking.as_deref() == Some(build.frame.as_str()) {
            return panel.child(register(
                tr!(
                    "Consultando las builds más votadas en Overframe…",
                    "Checking the most voted builds on Overframe…"
                ),
                9.,
                palette().platinum_deep,
            ));
        }
        let Some(proposal) = &self.proposal else {
            let failed = match self.community.get(&build.frame) {
                Some(Err(error)) => Some(error.clone()),
                _ => None,
            };
            return panel
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            chip(
                                "recommend",
                                tr!("RECOMENDAR BUILD", "RECOMMEND BUILD"),
                                false,
                            )
                            .on_click(cx.listener(|v, _, _, cx| v.recommend(cx))),
                        )
                        .child(div().flex_1().min_w(px(200.)).child(prose(tr!(
                            "Completa las ranuras libres hacia lo que juega la comunidad con este warframe, con tus mods. Lo que ya has puesto se queda.",
                            "Fills the empty slots toward how the community plays this warframe, using your mods. What you have already placed stays."
                        )))),
                )
                .when_some(failed, |panel, error| {
                    panel.child(prose(trf!(
                        "Sin datos de Overframe: {error}",
                        "No Overframe data: {error}"
                    )))
                });
        };
        let community = match self.community.get(&build.frame) {
            Some(Ok(community)) => Some(community),
            _ => None,
        };
        let mut aims = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(register(tr!("OBJETIVO", "TARGET"), 8., palette().platinum_deep).mr(px(4.)));
        if let Some(community) = community {
            aims = aims.child(
                chip(
                    "aim-consensus",
                    trf!("CONSENSO DE {}", "CONSENSUS OF {}", community.builds.len()),
                    self.aim.is_none(),
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.aim = None;
                    v.propose();
                    cx.notify()
                })),
            );
            for (index, chosen) in community.builds.iter().enumerate() {
                let mut title: String = chosen.title.chars().take(34).collect();
                if chosen.title.chars().count() > 34 {
                    title.push('…');
                }
                aims = aims.child(
                    chip(
                        SharedString::from(format!("aim-{index}")),
                        format!(
                            "{} · {}",
                            title.to_uppercase(),
                            crate::i18n::thousands(chosen.score)
                        ),
                        self.aim == Some(index),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.aim = Some(index);
                        v.propose();
                        cx.notify()
                    })),
                );
            }
        }
        let target = proposal.target;
        let goal = trf!(
            "Fuerza {} · Duración {} · Rango {} · Eficiencia {}",
            "Strength {} · Duration {} · Range {} · Efficiency {}",
            percent(target.strength),
            percent(target.duration),
            percent(target.range),
            percent(target.efficiency)
        );
        let result = calc::stats(&proposal.build, data).map(|stats| {
            trf!(
                "Fuerza {} · Duración {} · Rango {} · Eficiencia {}",
                "Strength {} · Duration {} · Range {} · Efficiency {}",
                percent(stats.strength),
                percent(stats.duration),
                percent(stats.range),
                percent(stats.efficiency)
            )
        });
        let added: Vec<String> = proposal
            .added
            .iter()
            .filter_map(|slot| {
                let slotted = match slot {
                    SlotId::Aura => proposal.build.aura.as_ref(),
                    SlotId::Exilus => proposal.build.exilus.as_ref(),
                    SlotId::General(index) => proposal.build.general[*index as usize].as_ref(),
                }?;
                let module = data.module(&slotted.unique)?;
                Some(format!(
                    "{} ({})",
                    shown_name(&module.unique, &module.name),
                    slot_label(*slot).to_lowercase()
                ))
            })
            .collect();
        let only_owned = !self.aim_any && !self.owned.is_empty();
        // Free slots left with the capacity spent: forma, not mods, is what is missing.
        let free = proposal
            .build
            .general
            .iter()
            .filter(|slot| slot.is_none())
            .count();
        let spent =
            calc::capacity(&proposal.build, data).is_some_and(|capacity| capacity.remaining() < 4);
        let short = (free > 0 && spent).then(|| {
            if free == 1 {
                trf!(
                    "Quedan {free} ranuras libres sin capacidad para más: con forma que coincida con estos mods cabrían más.",
                    "{free} free slot remains with no capacity for more: Forma matching these mods would fit more."
                )
            } else {
                trf!(
                    "Quedan {free} ranuras libres sin capacidad para más: con forma que coincida con estos mods cabrían más.",
                    "{free} free slots remain with no capacity for more: Forma matching these mods would fit more."
                )
            }
        });
        panel
            .child(register(
                tr!(
                    "RECOMENDACIÓN · BUILDS MÁS VOTADAS EN OVERFRAME (NO OFICIAL)",
                    "RECOMMENDATION · MOST VOTED BUILDS ON OVERFRAME (UNOFFICIAL)"
                ),
                9.,
                palette().gold,
            ))
            .child(aims)
            .child(prose(trf!("Objetivo: {}", "Target: {}", goal)))
            .when_some(result, |panel, result| {
                panel.child(prose(trf!("Con la propuesta: {}", "With the proposal: {}", result)))
            })
            .child(prose(if added.is_empty() {
                tr!(
                    "Ningún mod calculable acerca más la build al objetivo: lo que falta es de fragmentos, arcanos o mods de utilidad.",
                    "No computable mod brings the build any closer to the target: what is missing comes from shards, arcanes or utility mods."
                )
                .to_string()
            } else {
                trf!("Añade {}.", "Adds {}.", added.join(", "))
            }))
            .when_some(proposal.aura_reason.clone(), |panel, why| {
                panel.child(prose(format!("Aura · {why}")))
            })
            .when_some(short, |panel, note| {
                panel.child(prose(note))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .when(!added.is_empty(), |row| {
                        row.child(
                            chip("apply-proposal", tr!("APLICAR", "APPLY"), true).on_click(
                                cx.listener(|v, _, _, cx| {
                                    if let Some(proposal) = v.proposal.take() {
                                        v.build = Some(proposal.build);
                                        v.store();
                                        cx.notify();
                                    }
                                }),
                            ),
                        )
                    })
                    .child(
                        chip("dismiss-proposal", tr!("DESCARTAR", "DISCARD"), false).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.proposal = None;
                                cx.notify()
                            }),
                        ),
                    )
                    .when(!self.owned.is_empty(), |row| {
                        row.child(
                            chip(
                                "proposal-owned",
                                tr!("SOLO MIS MODS", "ONLY MY MODS"),
                                only_owned,
                            )
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.aim_any = !v.aim_any;
                                v.propose();
                                cx.notify()
                            })),
                        )
                    }),
            )
            .child(prose(tr!(
                "Los objetivos incluyen fragmentos de Archon y arcanos que el editor no calcula: quedarse algo corto es normal.",
                "Targets include Archon shards and arcanes the editor does not compute: falling a little short is normal."
            )))
    }

    /// A game config as the editor's build: forma the frame already has innately is no forma.
    fn imported(&self, config: &GameConfig) -> Build {
        let mut build = config.build.clone();
        if let Some(frame) = self.data.as_ref().and_then(|data| data.frame(&build.frame)) {
            if build.forma_aura == frame.aura {
                build.forma_aura = None;
            }
            if build.forma_exilus == frame.exilus {
                build.forma_exilus = None;
            }
            for (index, forma) in build.forma_general.iter_mut().enumerate() {
                if *forma == frame.polarities.get(index).copied() {
                    *forma = None;
                }
            }
        }
        build
    }

    /// Replace the open build with one of the game's configs.
    fn import(&mut self, config: &GameConfig, cx: &mut Context<Self>) {
        self.build = Some(self.imported(config));
        self.proposal = None;
        self.arcane_slot = None;
        self.shard_slot = None;
        self.selected = SlotId::General(0);
        self.frame_search
            .update(cx, |field, cx| field.set_text("", cx));
        self.store();
        cx.notify();
    }

    /// The equipped frame's config in use, when the last sync read one.
    fn equipped_config(&self) -> Option<&GameConfig> {
        let (frame, index) = self.equipped.as_ref()?;
        self.game
            .configs(frame)
            .iter()
            .find(|config| config.index == *index)
    }

    /// The open frame's configs from the game, A, B, C..., the equipped one marked and the one
    /// matching the editor lit. A click loads it over the build.
    fn game_configs(&self, frame: &str, cx: &mut Context<Self>) -> Option<Div> {
        let configs = self.game.configs(frame);
        if configs.is_empty() {
            return None;
        }
        let equipped = self
            .equipped
            .as_ref()
            .filter(|(equipped, _)| equipped == frame)
            .map(|(_, index)| *index);
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.)).child(
            register(
                tr!("IMPORTAR DEL JUEGO", "IMPORT FROM GAME"),
                8.,
                palette().platinum_deep,
            )
            .mr(px(4.)),
        );
        for config in configs {
            let on = self.build.as_ref() == Some(&self.imported(config));
            let mut label = config.letter().to_string();
            if !config.build.name.is_empty() {
                label = format!("{label} · {}", config.build.name.to_uppercase());
            }
            if equipped == Some(config.index) {
                label = format!("{label} · {}", tr!("EQUIPADA", "EQUIPPED"));
            }
            let config = config.clone();
            row = row.child(
                chip(
                    SharedString::from(format!("game-config-{}", config.index)),
                    label,
                    on,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.import(&config, cx))),
            );
        }
        Some(row)
    }

    /// The equipped frame's build as one chip, then the saved builds.
    fn shortcuts(&self, data: &BuildData, cx: &mut Context<Self>) -> Option<Div> {
        let equipped = self.equipped_config().and_then(|config| {
            let frame = data.frame(&config.build.frame)?;
            let config = config.clone();
            Some(
                chip(
                    "open-equipped",
                    trf!(
                        "EQUIPADO EN EL JUEGO · {} · {}",
                        "EQUIPPED IN GAME · {} · {}",
                        shown_frame_name(frame).to_uppercase(),
                        config.letter()
                    ),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.import(&config, cx))),
            )
        });
        let saved = self.saved_builds(data, cx);
        if equipped.is_none() && saved.is_none() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(equipped.map(|chip| div().flex().child(chip)))
                .children(saved),
        )
    }

    /// The saved builds as portrait chips, the open one lit, so switching frames is one click.
    /// A build with nothing in it is left out unless it is the open one: opening a frame to look
    /// at it should not add it here.
    fn saved_builds(&self, data: &BuildData, cx: &mut Context<Self>) -> Option<Div> {
        let current = self.build.as_ref().map(|build| build.frame.as_str());
        let mut builds = self
            .saved
            .builds
            .values()
            .filter(|build| Some(build.frame.as_str()) == current || !is_blank(build))
            .filter_map(|build| Some((build, data.frame(&build.frame)?)))
            .collect::<Vec<_>>();
        if builds.len() < 2 {
            return None;
        }
        builds.sort_by(|a, b| a.1.name.cmp(&b.1.name));
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.)).child(
            register(
                tr!("TUS BUILDS", "YOUR BUILDS"),
                8.,
                palette().platinum_deep,
            )
            .mr(px(4.)),
        );
        for (build, frame) in builds {
            let on = Some(build.frame.as_str()) == current;
            let unique = build.frame.clone();
            let mods = build
                .general
                .iter()
                .chain([&build.aura, &build.exilus])
                .flatten()
                .count();
            row = row.child(
                div()
                    .id(SharedString::from(format!("saved-{}", build.frame)))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(4.))
                    .pr(px(10.))
                    .py(px(3.))
                    .cursor_pointer()
                    .bg(rgb(if on {
                        palette().raised
                    } else {
                        palette().plate
                    }))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().gold
                    } else {
                        palette().rule_control
                    }))
                    .hover(|style| style.border_color(rgb(palette().gold)))
                    .child(div().size(px(26.)).flex_none().when_some(
                        self.art(frame.image.as_deref()),
                        |slot, portrait| {
                            slot.child(img(portrait).size_full().object_fit(ObjectFit::Contain))
                        },
                    ))
                    .child(register(
                        shown_frame_name(frame).to_uppercase(),
                        9.,
                        if on {
                            palette().platinum
                        } else {
                            palette().platinum_dim
                        },
                    ))
                    .child(register(format!("{mods}/10"), 8., palette().platinum_deep))
                    .on_click(cx.listener(move |v, _, _, cx| v.open_frame(unique.clone(), cx))),
            );
        }
        Some(row)
    }

    /// Mods that fit the selected slot on this frame, filtered by the search.
    fn candidates<'a>(
        &self,
        data: &'a BuildData,
        frame_name: &str,
        query: &str,
    ) -> Vec<&'a ModDef> {
        let query = query.trim();
        let build = self.build.as_ref();
        let equipped: HashSet<&str> = build
            .map(|build| {
                build
                    .general
                    .iter()
                    .chain([&build.aura, &build.exilus])
                    .flatten()
                    .map(|slotted| slotted.unique.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let base = frame_name
            .trim_end_matches(" Prime")
            .trim_end_matches(" Umbra");
        let mut mods = data
            .mods
            .iter()
            .filter(|module| match self.selected {
                SlotId::Aura => module.aura,
                SlotId::Exilus => module.exilus,
                SlotId::General(_) => !module.aura,
            })
            .filter(|module| module.only_for.as_deref().is_none_or(|only| only == base))
            .filter(|module| !equipped.contains(module.unique.as_str()))
            .filter(|module| !self.owned_only || self.owned.contains(&module.name))
            .filter(|module| {
                if query.is_empty() {
                    return true;
                }
                if words_match(&search_haystack(&module.name, &module.unique), query) {
                    return true;
                }
                if module.ranks.last().is_some_and(|rank| {
                    rank.text
                        .iter()
                        .any(|line| words_match(&crate::names::normalize(line), query))
                }) {
                    return true;
                }
                crate::names::text(&module.unique)
                    .and_then(|text| text.ranks.last().cloned())
                    .is_some_and(|lines| {
                        lines
                            .iter()
                            .any(|line| words_match(&crate::names::normalize(line), query))
                    })
            })
            .collect::<Vec<_>>();
        // Augments for this frame first, then by name.
        mods.sort_by(|a, b| {
            b.only_for
                .is_some()
                .cmp(&a.only_for.is_some())
                .then_with(|| a.name.cmp(&b.name))
        });
        mods
    }
}

/// Whether a build has no mod, forma or reactor in it: what opening a frame alone leaves.
fn is_blank(build: &Build) -> bool {
    *build
        == Build {
            frame: build.frame.clone(),
            ..Build::default()
        }
}

/// Whether an equipped arcane only works under a condition, at the rank it is slotted at.
fn has_conditional(build: &Build, data: &BuildData) -> bool {
    build.arcanes.iter().flatten().any(|slotted| {
        data.arcane(&slotted.unique).is_some_and(|arcane| {
            arcane
                .ranks
                .get(slotted.rank.min(arcane.max_rank) as usize)
                .is_some_and(|rank| rank.bonus.condition.is_some())
        })
    })
}

/// Give a build with no arcanes and no shards those of the game config it was imported from: the
/// one with exactly its mods. Fills only what is empty, so nothing the player set is overwritten.
fn fill_from_game(build: &mut Build, game: &GameBuilds) -> bool {
    if build.arcanes.iter().any(Option::is_some) || build.shards.iter().any(Option::is_some) {
        return false;
    }
    let Some(config) = game.configs(&build.frame).iter().find(|config| {
        let theirs = &config.build;
        theirs.general == build.general
            && theirs.aura == build.aura
            && theirs.exilus == build.exilus
    }) else {
        return false;
    };
    let (arcanes, shards) = (config.build.arcanes.clone(), config.build.shards.clone());
    if arcanes.iter().all(Option::is_none) && shards.iter().all(Option::is_none) {
        return false;
    }
    build.arcanes = arcanes;
    build.shards = shards;
    true
}

fn issue_text(issue: &calc::Issue) -> String {
    match issue {
        calc::Issue::UnknownFrame => tr!(
            "Warframe desconocido en los datos actuales",
            "Unknown warframe in the current data"
        )
        .into(),
        calc::Issue::UnknownMod(slot) => {
            trf!("{}: mod desconocido", "{}: unknown mod", slot_label(*slot))
        }
        calc::Issue::OverCapacity(over) => {
            trf!("Te pasas de capacidad por {}", "Over capacity by {}", over)
        }
        calc::Issue::Duplicate(slot) => trf!(
            "{}: mod repetido o variante de otro equipado",
            "{}: duplicate mod or variant of another equipped",
            slot_label(*slot)
        ),
        calc::Issue::WrongSlot(slot) => trf!(
            "{}: este mod no va en esta ranura",
            "{}: this mod does not go in this slot",
            slot_label(*slot)
        ),
        calc::Issue::NotForFrame(slot) => trf!(
            "{}: aumento de otro warframe",
            "{}: augment for another warframe",
            slot_label(*slot)
        ),
        calc::Issue::RankTooHigh(slot) => trf!(
            "{}: rango por encima del máximo",
            "{}: rank above the maximum",
            slot_label(*slot)
        ),
    }
}

/// How a stat reads: a fraction shown as a percentage, a whole number, or a plain decimal.
#[derive(Clone, Copy)]
enum Format {
    Percent,
    Whole,
    Decimal,
}

impl Format {
    fn value(self, value: f32) -> String {
        match self {
            Self::Percent => percent(value),
            Self::Whole => crate::i18n::thousands(value.round() as u64),
            Self::Decimal => crate::i18n::decimal(format!("{value:.2}")),
        }
    }

    /// The signed change from the frame's base, in the stat's own unit.
    fn delta(self, delta: f32) -> String {
        let sign = if delta < 0. { "−" } else { "+" };
        let size = delta.abs();
        match self {
            Self::Percent => format!("{sign}{:.0}%", size * 100.),
            Self::Whole => format!("{sign}{}", crate::i18n::thousands(size.round() as u64)),
            Self::Decimal => format!("{sign}{}", crate::i18n::decimal(format!("{size:.2}"))),
        }
    }
}

/// One stat: its name, the frame's base, and when the mods change it, the result and the change.
fn stat_row(label: &'static str, base: f32, value: f32, format: Format, width: f32) -> Div {
    let delta = value - base;
    let changed = delta.abs() > 0.0005;
    let mut figures = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .when(changed, |row| {
            row.child(register(format.value(base), 9., palette().platinum_deep))
                .child(register("→", 9., palette().platinum_deep))
        })
        .child(register(
            format.value(value),
            11.,
            if changed {
                palette().platinum
            } else {
                palette().platinum_dim
            },
        ));
    if changed {
        figures = figures.child(div().w(px(46.)).flex().justify_end().child(register(
            format.delta(delta),
            9.,
            if delta < 0. {
                palette().oxblood
            } else {
                palette().gold
            },
        )));
    }
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .justify_between()
        .items_center()
        .gap(px(8.))
        .py(px(5.))
        .px(px(12.))
        .bg(rgb(palette().plate))
        .child(register(label, 9., palette().platinum_deep))
        .child(figures)
}

/// A mod on the move: from the library (`from: None`) or out of a slot.
#[derive(Clone)]
struct Dragged {
    from: Option<SlotId>,
    unique: String,
    rank: u8,
    name: String,
    rarity: String,
    aura: bool,
    exilus: bool,
    position: Point<Pixels>,
}

impl Dragged {
    fn of(module: &ModDef, rank: u8, from: Option<SlotId>) -> Self {
        Self {
            from,
            unique: module.unique.clone(),
            rank,
            name: shown_name(&module.unique, &module.name),
            rarity: module.rarity.clone(),
            aura: module.aura,
            exilus: module.exilus,
            position: Point::default(),
        }
    }
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.position.x - px(70.))
            .pt(self.position.y - px(30.))
            .child(
                div()
                    .w(px(140.))
                    .h(px(60.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(8.))
                    .bg(rgb(palette().raised))
                    .border_2()
                    .border_color(rgb(rarity_color(&self.rarity)))
                    .opacity(0.92)
                    .child(mark(self.name.clone(), 12., palette().platinum)),
            )
    }
}

/// Whether a mod of this kind may sit in `slot`, as the game allows it.
fn accepts(slot: SlotId, aura: bool, exilus: bool) -> bool {
    match slot {
        SlotId::Aura => aura,
        SlotId::Exilus => exilus,
        SlotId::General(_) => !aura,
    }
}

/// The card frame's colour, as the game tints mods by rarity.
fn rarity_color(rarity: &str) -> u32 {
    match rarity {
        "Common" => 0xa8754a,
        "Uncommon" => 0xb8bec8,
        "Rare" => palette().gold,
        "Legendary" => 0xece8f6,
        _ => palette().rule_control,
    }
}

/// Rank pips, filled up to `rank`.
fn pips(rank: u8, max: u8) -> Div {
    let mut row = div().flex().gap(px(2.)).justify_center();
    for index in 0..max {
        row = row.child(div().size(px(5.)).bg(rgb(if index < rank {
            palette().gold
        } else {
            palette().rule_control
        })));
    }
    row
}

/// The face every mod shows, in a slot and in the library: polarity and cost on top, the name,
/// its first effect, and the rank pips. Narrow windows drop the art strip and the effect line,
/// keeping a slim bar with the polarity and the cost.
fn face(
    module: &ModDef,
    rank: u8,
    polarity: AnyElement,
    cost: String,
    width: f32,
    art: Option<Arc<Image>>,
    compact: bool,
) -> Div {
    let line = mod_lines(module, rank)
        .into_iter()
        .next()
        .unwrap_or_default();
    let name = shown_name(&module.unique, &module.name);
    if compact {
        return div()
            .w(px(width))
            .h(px(COMPACT_CARD_HEIGHT))
            .flex()
            .flex_col()
            .justify_between()
            .pb(px(5.))
            .bg(rgb(palette().plate))
            .border_2()
            .border_color(rgb(rarity_color(&module.rarity)))
            .child(
                div()
                    .w_full()
                    .h(px(COMPACT_BAR_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(5.))
                    .bg(rgb(palette().raised))
                    .child(polarity)
                    .child(register(cost, 10., palette().gold)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(4.))
                    .overflow_hidden()
                    .child(
                        div()
                            .text_center()
                            .child(mark(name, 11., palette().platinum)),
                    ),
            )
            .child(pips(rank, module.max_rank));
    }
    // The art fills the top of the card, as the game's mod cards show it, with the polarity and
    // the cost over its corners.
    let picture = div()
        .relative()
        .w_full()
        .h(px(ART_HEIGHT))
        .flex_none()
        .overflow_hidden()
        .bg(rgb(palette().well))
        .when_some(art, |frame, art| {
            frame.child(
                img(art)
                    .absolute()
                    .inset_0()
                    .w_full()
                    .h_full()
                    .object_fit(ObjectFit::Cover),
            )
        })
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .justify_between()
                .px(px(5.))
                .py(px(2.))
                .bg(rgba(0x00000099))
                .items_center()
                .child(polarity)
                .child(register(cost, 10., palette().gold)),
        );
    div()
        .w(px(width))
        .h(px(CARD_HEIGHT))
        .flex()
        .flex_col()
        .justify_between()
        .pb(px(5.))
        .bg(rgb(palette().plate))
        .border_2()
        .border_color(rgb(rarity_color(&module.rarity)))
        .child(picture)
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .px(px(6.))
                .overflow_hidden()
                .child(
                    div()
                        .text_center()
                        .child(mark(name, 12., palette().platinum)),
                )
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .text_center()
                        .child(register(line, 7., palette().platinum_deep)),
                ),
        )
        .child(pips(rank, module.max_rank))
}

/// A shard's few-letter face for its socket: `+15% FUE`, `+225 SAL`, or its colour.
fn shard_short(shard: &shard_table::Shard, tauforged: bool) -> String {
    use super::Stat;
    let amount = shard.amount(tauforged);
    let tag = match shard.stat {
        Some(Stat::AbilityStrength) => tr!("FUE", "STR"),
        Some(Stat::AbilityDuration) => tr!("DUR", "DUR"),
        Some(Stat::CastingSpeed) => tr!("LANZ", "CAST"),
        Some(Stat::Health) => tr!("SAL", "HP"),
        Some(Stat::Shield) => tr!("ESC", "SHD"),
        Some(Stat::Energy) => tr!("ENE", "EN"),
        Some(Stat::Armor) => tr!("ARM", "ARM"),
        _ => return shard.color.label().to_string(),
    };
    let percent = matches!(
        shard.stat,
        Some(Stat::AbilityStrength | Stat::AbilityDuration | Stat::CastingSpeed)
    );
    if percent {
        format!("+{amount:.0}% {tag}")
    } else {
        format!("+{amount:.0} {tag}")
    }
}

/// Whether the editor computes anything of an arcane at its max rank.
fn computes(arcane: &ArcaneDef) -> bool {
    arcane.ranks.last().is_some_and(|rank| {
        !rank.bonus.effects.is_empty() || rank.bonus.strength_per_health.is_some()
    })
}

/// An arcane's face, on the board and in the library: its art, name, first line and rank.
fn arcane_face(
    arcane: &ArcaneDef,
    rank: u8,
    width: f32,
    height: f32,
    art: Option<Arc<Image>>,
) -> Div {
    let line = arcane_lines(arcane, rank)
        .into_iter()
        .next()
        .unwrap_or_default();
    let name = shown_name(&arcane.unique, &arcane.name);
    div()
        .w(px(width))
        .h(px(height))
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(6.))
        .overflow_hidden()
        .bg(rgb(palette().plate))
        .border_2()
        .border_color(rgb(rarity_color(&arcane.rarity)))
        .child(
            div()
                .size(px((height - 24.).clamp(32., 56.)))
                .flex_none()
                .when_some(art, |frame, art| {
                    frame.child(img(art).size_full().object_fit(ObjectFit::Contain))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .overflow_hidden()
                .child(mark(name, 11., palette().platinum))
                .child(register(line, 7., palette().platinum_deep))
                .child(pips(rank.min(arcane.max_rank), arcane.max_rank).justify_start()),
        )
}

const CARD_HEIGHT: f32 = 132.;
const ART_HEIGHT: f32 = 62.;
/// A narrow window's card: no art, just a slim bar over the name and the pips.
const COMPACT_CARD_HEIGHT: f32 = 76.;
const COMPACT_BAR_HEIGHT: f32 = 18.;

impl BuildsView {
    /// Drop `dragged` on `target`: from the library it replaces what is there; from another slot
    /// the two swap, unless what is displaced cannot go back where the dragged one came from.
    fn drop_on(&mut self, target: SlotId, dragged: &Dragged, cx: &mut Context<Self>) {
        if !accepts(target, dragged.aura, dragged.exilus) || dragged.from == Some(target) {
            return;
        }
        let data = self.data.clone();
        let incoming = Slotted {
            unique: dragged.unique.clone(),
            rank: dragged.rank,
        };
        let from = dragged.from;
        self.edit(cx, |build| {
            let displaced = Self::slot_mut(build, target).and_then(Option::take);
            if let Some(source) = from {
                let fits = displaced.as_ref().is_none_or(|slotted| {
                    data.as_ref()
                        .and_then(|data| data.module(&slotted.unique))
                        .is_some_and(|module| accepts(source, module.aura, module.exilus))
                });
                if !fits {
                    if let Some(place) = Self::slot_mut(build, target) {
                        *place = displaced;
                    }
                    return;
                }
                if let Some(place) = Self::slot_mut(build, source) {
                    *place = displaced;
                }
            }
            if let Some(place) = Self::slot_mut(build, target) {
                *place = Some(incoming);
            }
        });
        self.selected = target;
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn slot_card(
        &self,
        data: &BuildData,
        build: &Build,
        frame: &super::FrameDef,
        capacity: Option<&calc::Capacity>,
        slot: SlotId,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.selected == slot;
        let polarity = calc::slot_polarity(build, frame, slot);
        let forma = match slot {
            SlotId::Aura => build.forma_aura.is_some(),
            SlotId::Exilus => build.forma_exilus.is_some(),
            SlotId::General(index) => build.forma_general[index as usize].is_some(),
        };
        let slotted = self.slot(slot).cloned();
        let module = slotted
            .as_ref()
            .and_then(|slotted| data.module(&slotted.unique));
        let cost = capacity
            .and_then(|capacity| {
                capacity
                    .per_slot
                    .iter()
                    .find(|(id, _)| *id == slot)
                    .map(|(_, cost)| *cost)
            })
            .unwrap_or(0);
        let cost = match slot {
            SlotId::Aura if cost != 0 => format!("+{}", cost.abs()),
            _ if cost != 0 => cost.to_string(),
            _ => String::new(),
        };
        let inner = match (&slotted, module) {
            (Some(slotted), Some(module)) => face(
                module,
                slotted.rank,
                self.polarity_icon(polarity, 14., !self.compact),
                cost,
                width,
                self.art(module.image.as_deref()),
                self.compact,
            ),
            _ => div()
                .w(px(width))
                .h(px(if self.compact {
                    COMPACT_CARD_HEIGHT
                } else {
                    CARD_HEIGHT
                }))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .bg(rgb(palette().well))
                .border_1()
                .border_color(rgb(palette().rule_control))
                .child(div().opacity(0.7).child(self.polarity_icon(
                    polarity,
                    if self.compact { 20. } else { 30. },
                    false,
                )))
                .child(register(slot_label(slot), 8., palette().platinum_deep))
                .when(forma, |empty| {
                    empty.child(register("FORMA", 7., palette().gold))
                }),
        };
        let id = SharedString::from(format!("build-slot-{}", slot_id(slot)));
        let mut card = div()
            .id(id)
            .flex_none()
            .p(px(2.))
            .border_1()
            .border_color(rgb(if selected {
                palette().gold
            } else {
                palette().touchstone
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| {
                v.selected = slot;
                v.arcane_slot = None;
                v.shard_slot = None;
                // One section at a time: an empty slot wants a mod, so the library comes up.
                if v.narrow && v.slot(slot).is_none() {
                    v.pane = Pane::Library;
                }
                cx.notify()
            }))
            .drag_over::<Dragged>(move |style, dragged, _, _| {
                if accepts(slot, dragged.aura, dragged.exilus) {
                    style
                        .border_color(rgb(palette().gold))
                        .bg(rgb(palette().raised))
                } else {
                    style.border_color(rgb(palette().oxblood))
                }
            })
            .on_drop(cx.listener(move |v, dragged: &Dragged, _, cx| v.drop_on(slot, dragged, cx)))
            .child(inner);
        if let (Some(slotted), Some(module)) = (slotted, module) {
            card = card.on_drag(
                Dragged::of(module, slotted.rank, Some(slot)),
                |dragged: &Dragged, position, _, cx| {
                    let mut dragged = dragged.clone();
                    dragged.position = position;
                    cx.new(|_| dragged)
                },
            );
        }
        card
    }

    /// What the library is filling: a mod slot, or an arcane slot. An id that does not change
    /// with the language.
    fn target_id(&self) -> String {
        match self.arcane_slot {
            Some(index) => format!("ARCANO {}", index + 1),
            None => slot_id(self.selected),
        }
    }

    /// What the library is filling: a mod slot, or an arcane slot.
    fn target_label(&self) -> String {
        match self.arcane_slot {
            Some(index) => trf!("ARCANO {}", "ARCANE {}", index + 1),
            None => slot_label(self.selected),
        }
    }

    /// Put an arcane at its max rank in the arcane slot being edited, then move to the other
    /// slot when it is empty.
    fn put_arcane(&mut self, unique: String, max_rank: u8, cx: &mut Context<Self>) {
        let Some(index) = self.arcane_slot else {
            return;
        };
        self.edit(cx, |build| {
            build.arcanes[usize::from(index)] = Some(Slotted {
                unique,
                rank: max_rank,
            });
        });
        if let Some(build) = &self.build
            && let Some(free) = build.arcanes.iter().position(Option::is_none)
        {
            self.arcane_slot = Some(free as u8);
        }
    }

    /// Arcanes for the library, filtered by the search: those the editor computes first.
    fn arcane_candidates<'a>(&self, data: &'a BuildData, query: &str) -> Vec<&'a ArcaneDef> {
        let query = query.trim();
        let equipped: HashSet<&str> = self
            .build
            .iter()
            .flat_map(|build| build.arcanes.iter().flatten())
            .map(|slotted| slotted.unique.as_str())
            .collect();
        let mut arcanes: Vec<&ArcaneDef> = data
            .arcanes
            .iter()
            .filter(|arcane| !equipped.contains(arcane.unique.as_str()))
            .filter(|arcane| !self.owned_only || self.owned.contains(&arcane.name))
            .filter(|arcane| {
                if query.is_empty() {
                    return true;
                }
                if words_match(&search_haystack(&arcane.name, &arcane.unique), query) {
                    return true;
                }
                if arcane.ranks.last().is_some_and(|rank| {
                    rank.text
                        .iter()
                        .any(|line| words_match(&crate::names::normalize(line), query))
                }) {
                    return true;
                }
                crate::names::text(&arcane.unique)
                    .and_then(|text| text.ranks.last().cloned())
                    .is_some_and(|lines| {
                        lines
                            .iter()
                            .any(|line| words_match(&crate::names::normalize(line), query))
                    })
            })
            .collect();
        arcanes.sort_by(|a, b| {
            computes(b)
                .cmp(&computes(a))
                .then_with(|| a.name.cmp(&b.name))
        });
        arcanes
    }

    /// An arcane slot on the board: the arcane's face, or the slot's name when empty.
    fn arcane_card(
        &self,
        data: &BuildData,
        build: &Build,
        index: u8,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.arcane_slot == Some(index);
        let slotted = build.arcanes[usize::from(index)].clone();
        let arcane = slotted
            .as_ref()
            .and_then(|slotted| data.arcane(&slotted.unique));
        let height = if self.compact { 76. } else { 96. };
        let inner = match (&slotted, arcane) {
            (Some(slotted), Some(arcane)) => arcane_face(
                arcane,
                slotted.rank,
                width,
                height,
                self.art(arcane.image.as_deref()),
            ),
            _ => div()
                .w(px(width))
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(palette().well))
                .border_1()
                .border_color(rgb(palette().rule_control))
                .child(register(
                    trf!("ARCANO {}", "ARCANE {}", index + 1),
                    8.,
                    palette().platinum_deep,
                )),
        };
        div()
            .id(SharedString::from(format!("arcane-slot-{index}")))
            .flex_none()
            .p(px(2.))
            .border_1()
            .border_color(rgb(if selected {
                palette().gold
            } else {
                palette().touchstone
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| {
                v.arcane_slot = Some(index);
                v.shard_slot = None;
                let empty = v
                    .build
                    .as_ref()
                    .is_some_and(|build| build.arcanes[usize::from(index)].is_none());
                if v.narrow && empty {
                    v.pane = Pane::Library;
                }
                cx.notify()
            }))
            .child(inner)
    }

    /// The five Archon shard sockets, each its colour and what it adds, small.
    fn shard_row(&self, build: &Build, width: f32, cx: &mut Context<Self>) -> Div {
        let socket = ((width - 4. * 8.) / 5.).clamp(48., 110.);
        let mut row = div().flex().flex_wrap().items_center().gap(px(8.));
        for index in 0..5u8 {
            let parsed = build.shards[usize::from(index)]
                .as_deref()
                .and_then(shard_table::parse);
            let selected = self.shard_slot == Some(index);
            let (fill, label) = match parsed {
                Some((shard, tauforged)) => (shard.color.rgb(), shard_short(shard, tauforged)),
                None => (palette().well, trf!("FRAGMENTO {}", "SHARD {}", index + 1)),
            };
            row = row.child(
                div()
                    .id(SharedString::from(format!("shard-{index}")))
                    .w(px(socket))
                    .h(px(30.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(4.))
                    .cursor_pointer()
                    .bg(rgb(fill))
                    .border_1()
                    .border_color(rgb(if selected {
                        palette().gold
                    } else {
                        palette().rule_control
                    }))
                    .hover(|style| style.border_color(rgb(palette().gold)))
                    .when(parsed.is_some_and(|(_, tauforged)| tauforged), |socket| {
                        socket.border_2()
                    })
                    .child(register(
                        label,
                        8.,
                        if parsed.is_some() {
                            0xffffff
                        } else {
                            palette().platinum_deep
                        },
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.shard_slot = Some(index);
                        v.arcane_slot = None;
                        cx.notify()
                    })),
            );
        }
        row
    }

    /// The selected shard socket's picker: every shard by colour, tauforged or not.
    fn shard_controls(&self, index: u8, cx: &mut Context<Self>) -> Div {
        let place = usize::from(index);
        let current = self
            .build
            .as_ref()
            .and_then(|build| build.shards[place].as_deref())
            .and_then(shard_table::parse);
        let tauforged = self.tauforged;
        let mut controls = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .bg(rgb(palette().well))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(register(
                        trf!("FRAGMENTO {}", "SHARD {}", index + 1),
                        9.,
                        palette().gold,
                    ))
                    .child(mark(
                        current.map_or_else(
                            || tr!("Elige un fragmento", "Choose a shard").to_string(),
                            |(shard, tauforged)| {
                                let mut text = shard.describe(tauforged);
                                if tauforged {
                                    text.push_str(tr!(" · tauforjado", " · tauforged"));
                                }
                                text
                            },
                        ),
                        14.,
                        palette().platinum,
                    ))
                    .child(div().flex_1())
                    .child(
                        chip("shard-tauforged", tr!("TAUFORJADO", "TAUFORGED"), tauforged)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.tauforged = !tauforged;
                                // The socket's own shard follows, so the toggle reads on it at once.
                                v.edit(cx, |build| {
                                    if let Some((shard, _)) =
                                        build.shards[place].as_deref().and_then(shard_table::parse)
                                    {
                                        build.shards[place] =
                                            Some(shard_table::path(shard, !tauforged));
                                    }
                                });
                            })),
                    )
                    .when(current.is_some(), |row| {
                        row.child(stamp("remove-shard", tr!("Quitar", "Remove")).on_click(
                            cx.listener(move |v, _, _, cx| {
                                v.edit(cx, |build| build.shards[place] = None)
                            }),
                        ))
                    }),
            );
        for color in ShardColor::ALL {
            let mut line = div().flex().flex_wrap().items_center().gap(px(6.)).child(
                div()
                    .w(px(74.))
                    .flex_none()
                    .child(register(color.label(), 8., color.rgb())),
            );
            for (position, shard) in shard_table::SHARDS
                .iter()
                .enumerate()
                .filter(|(_, shard)| shard.color == color)
            {
                let on = current.is_some_and(|(chosen, _)| chosen.stem == shard.stem);
                line = line.child(
                    chip(
                        SharedString::from(format!("shard-pick-{position}")),
                        shard.describe(tauforged),
                        on,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        let shard = &shard_table::SHARDS[position];
                        let tauforged = v.tauforged;
                        v.edit(cx, |build| {
                            build.shards[place] = Some(shard_table::path(shard, tauforged));
                        });
                    })),
                );
            }
            controls = controls.child(line);
        }
        controls.child(prose(tr!(
            "Se calculan los de Fuerza, Duración, Velocidad de lanzamiento, Salud, Escudos, Energía y Armadura; el resto solo se muestra.",
            "Ability Strength, Duration, Casting Speed, Health, Shields, Energy and Armor are computed; the rest are only shown."
        )))
    }

    /// The selected arcane slot's controls: rank, removal, its words and its condition.
    fn arcane_controls(&self, data: &BuildData, index: u8, cx: &mut Context<Self>) -> Div {
        let slotted = self
            .build
            .as_ref()
            .and_then(|build| build.arcanes[usize::from(index)].clone());
        let arcane = slotted
            .as_ref()
            .and_then(|slotted| data.arcane(&slotted.unique))
            .cloned();
        let mut controls = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .bg(rgb(palette().well))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(register(
                        trf!("ARCANO {}", "ARCANE {}", index + 1),
                        9.,
                        palette().gold,
                    ))
                    .child(mark(
                        arcane.as_ref().map_or_else(
                            || {
                                tr!(
                                    "Elige un arcano de la lista",
                                    "Choose an arcane from the list"
                                )
                                .into()
                            },
                            |a| shown_name(&a.unique, &a.name),
                        ),
                        14.,
                        palette().platinum,
                    )),
            );
        let (Some(slotted), Some(arcane)) = (slotted, arcane) else {
            return controls;
        };
        let place = usize::from(index);
        let rank = slotted.rank.min(arcane.max_rank);
        let max = arcane.max_rank;
        controls = controls.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(register(tr!("RANGO", "RANK"), 8., palette().platinum_deep))
                .child(
                    action_stamp("arcane-down", "−", rank > 0).when(rank > 0, |b| {
                        b.on_click(cx.listener(move |v, _, _, cx| {
                            v.edit(cx, |build| {
                                if let Some(slotted) = build.arcanes[place].as_mut() {
                                    slotted.rank = rank - 1;
                                }
                            })
                        }))
                    }),
                )
                .child(register(format!("{rank} / {max}"), 11., palette().platinum))
                .child(
                    action_stamp("arcane-up", "+", rank < max).when(rank < max, |b| {
                        b.on_click(cx.listener(move |v, _, _, cx| {
                            v.edit(cx, |build| {
                                if let Some(slotted) = build.arcanes[place].as_mut() {
                                    slotted.rank = rank + 1;
                                }
                            })
                        }))
                    }),
                )
                .child(div().flex_1())
                .child(stamp("remove-arcane", tr!("Quitar", "Remove")).on_click(
                    cx.listener(move |v, _, _, cx| v.edit(cx, |build| build.arcanes[place] = None)),
                )),
        );
        let level = arcane.ranks.get(usize::from(rank));
        controls = controls.children(arcane_lines(&arcane, rank).into_iter().map(prose));
        let note = match level {
            Some(level)
                if level.bonus.effects.is_empty() && level.bonus.strength_per_health.is_none() =>
            {
                Some(
                    tr!(
                        "El editor no calcula este efecto: solo se muestra.",
                        "The editor does not compute this effect: it is only shown."
                    )
                    .to_string(),
                )
            }
            Some(level) => level.bonus.condition.as_ref().map(|condition| {
                trf!(
                    "Condicional ({condition}): el arsenal no lo cuenta. Actívalo en Estadísticas para verlo con la condición cumplida y todas sus acumulaciones.",
                    "Conditional ({condition}): the Arsenal does not count it. Enable it in Stats to see it with the condition met and all its stacks."
                )
            }),
            None => None,
        };
        controls.children(note.map(|note| register(note, 8., palette().platinum_deep)))
    }

    fn slot_controls(&self, data: &BuildData, cx: &mut Context<Self>) -> Div {
        let slot = self.selected;
        let slotted = self.slot(slot).cloned();
        let module = slotted
            .as_ref()
            .and_then(|slotted| data.module(&slotted.unique))
            .cloned();
        let mut forma = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(if self.compact { 4. } else { 6. }))
            .child(register("FORMA", 8., palette().platinum_deep).mr(px(4.)));
        let current = self.build.as_ref().and_then(|build| match slot {
            SlotId::Aura => build.forma_aura,
            SlotId::Exilus => build.forma_exilus,
            SlotId::General(index) => build.forma_general[index as usize],
        });
        forma = forma.child(
            chip(
                "forma-none",
                tr!("SIN FORMA", "NO FORMA"),
                current.is_none(),
            )
            .on_click(cx.listener(move |v, _, _, cx| {
                v.edit(cx, |build| {
                    if let Some(place) = Self::forma_mut(build, slot) {
                        *place = None;
                    }
                })
            })),
        );
        for polarity in POLARITIES {
            let on = current == Some(polarity);
            forma = forma.child(
                div()
                    .id(SharedString::from(format!(
                        "forma-{}",
                        polarity_name(polarity)
                    )))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(self.compact, |tile| tile.size(px(32.)))
                    .when(!self.compact, |tile| tile.w(px(62.)).py(px(5.)))
                    .cursor_pointer()
                    .bg(rgb(if on {
                        palette().raised
                    } else {
                        palette().plate
                    }))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().gold
                    } else {
                        palette().rule_control
                    }))
                    .hover(|style| style.border_color(rgb(palette().gold)))
                    .child(self.polarity_icon(
                        Some(polarity),
                        if self.compact { 20. } else { 22. },
                        false,
                    ))
                    .when(!self.compact, |tile| {
                        tile.child(register(
                            polarity_name(polarity),
                            6.,
                            if on {
                                palette().gold
                            } else {
                                palette().platinum_deep
                            },
                        ))
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.edit(cx, |build| {
                            if let Some(place) = Self::forma_mut(build, slot) {
                                *place = Some(polarity);
                            }
                        })
                    })),
            );
        }
        let mut controls = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .bg(rgb(palette().well))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(register(slot_label(slot), 9., palette().gold))
                    .child(mark(
                        module.as_ref().map_or_else(
                            || tr!("Elige un mod de la lista", "Choose a mod from the list").into(),
                            |m| shown_name(&m.unique, &m.name),
                        ),
                        14.,
                        palette().platinum,
                    )),
            );
        if let (Some(slotted), Some(module)) = (slotted, module.as_ref()) {
            let rank = slotted.rank;
            let max = module.max_rank;
            controls =
                controls
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(register(tr!("RANGO", "RANK"), 8., palette().platinum_deep))
                            .child(
                                action_stamp("rank-down", "−", rank > 0).when(rank > 0, |b| {
                                    b.on_click(cx.listener(move |v, _, _, cx| {
                                        v.edit(cx, |build| {
                                            if let Some(Some(place)) = Self::slot_mut(build, slot) {
                                                place.rank = rank - 1;
                                            }
                                        })
                                    }))
                                }),
                            )
                            .child(register(format!("{rank} / {max}"), 11., palette().platinum))
                            .child(
                                action_stamp("rank-up", "+", rank < max).when(rank < max, |b| {
                                    b.on_click(cx.listener(move |v, _, _, cx| {
                                        v.edit(cx, |build| {
                                            if let Some(Some(place)) = Self::slot_mut(build, slot) {
                                                place.rank = rank + 1;
                                            }
                                        })
                                    }))
                                }),
                            )
                            .child(div().flex_1())
                            .child(stamp("remove-mod", tr!("Quitar", "Remove")).on_click(
                                cx.listener(move |v, _, _, cx| {
                                    v.edit(cx, |build| {
                                        if let Some(place) = Self::slot_mut(build, slot) {
                                            *place = None;
                                        }
                                    })
                                }),
                            )),
                    )
                    .children(mod_lines(module, rank).into_iter().map(prose));
        }
        controls.child(forma)
    }

    /// The frame's stats at rank 30 with this build, against its base without mods; two columns
    /// when there is room for them.
    fn stats_panel(
        &self,
        data: &BuildData,
        build: &Build,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let empty = Build {
            frame: build.frame.clone(),
            ..Build::default()
        };
        let conditional = self.conditional;
        let (Some(stats), Some(base)) = (
            calc::stats_with(build, data, conditional),
            calc::stats(&empty, data),
        ) else {
            return div();
        };
        let columns = if width >= 600. { 2. } else { 1. };
        let row = (width - 4. * (columns - 1.)) / columns;
        let rows = [
            (
                tr!("FUERZA", "STRENGTH"),
                base.strength,
                stats.strength,
                Format::Percent,
            ),
            (
                tr!("DURACIÓN", "DURATION"),
                base.duration,
                stats.duration,
                Format::Percent,
            ),
            (
                tr!("RANGO", "RANGE"),
                base.range,
                stats.range,
                Format::Percent,
            ),
            (
                tr!("EFICIENCIA", "EFFICIENCY"),
                base.efficiency,
                stats.efficiency,
                Format::Percent,
            ),
            (
                tr!("VEL. DE LANZAMIENTO", "CAST SPEED"),
                base.casting_speed,
                stats.casting_speed,
                Format::Percent,
            ),
            (
                tr!("SALUD", "HEALTH"),
                base.health,
                stats.health,
                Format::Whole,
            ),
            (
                tr!("ESCUDOS", "SHIELDS"),
                base.shield,
                stats.shield,
                Format::Whole,
            ),
            (
                tr!("ARMADURA", "ARMOR"),
                base.armor,
                stats.armor,
                Format::Whole,
            ),
            (
                tr!("ENERGÍA", "ENERGY"),
                base.energy,
                stats.energy,
                Format::Whole,
            ),
            (
                tr!("VEL. DE CARRERA", "SPRINT SPEED"),
                base.sprint,
                stats.sprint,
                Format::Decimal,
            ),
        ];
        div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(register(
                        tr!("ESTADÍSTICAS · RANGO 30", "STATS · RANK 30"),
                        9.,
                        palette().gold,
                    ))
                    .child(div().flex_1())
                    .when(has_conditional(build, data), |line| {
                        line.child(
                            chip(
                                "stats-conditional",
                                tr!("ARCANOS CONDICIONALES", "CONDITIONAL ARCANES"),
                                conditional,
                            )
                            .on_click(cx.listener(
                                move |v, _, _, cx| {
                                    v.conditional = !conditional;
                                    cx.notify()
                                },
                            )),
                        )
                    }),
            )
            .child(
                div().flex().flex_wrap().gap(px(4.)).children(
                    rows.into_iter().map(|(label, base, value, format)| {
                        stat_row(label, base, value, format, row)
                    }),
                ),
            )
    }
}

impl Render for BuildsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = f32::from(window.viewport_size().width);
        let content = content_width(viewport);
        // Wide enough, the library sits beside the board, each in its own column with its own
        // scroll. Narrower, one section shows at a time under a switch, in one scroll. Either
        // way no scroller sits inside another: GPUI moves every scroller under the pointer.
        let side = content >= 900.;
        let narrow_page = compact(viewport);
        self.narrow = !side;
        self.compact = content < 640.;
        let library_width = if side {
            (content * 0.4).clamp(340., 700.)
        } else {
            content
        };
        let board = if side {
            content - library_width - 24.
        } else {
            content
        }
        .min(900.);
        let min_card = if self.compact { 92. } else { 128. };
        let columns = if board >= 4. * min_card + 3. * 10. + 4. * 6. {
            4
        } else {
            2
        };
        let card = ((board - 10. * (columns as f32 - 1.) - 6. * columns as f32) / columns as f32)
            .clamp(min_card, 200.);

        let board_scroll = self.board_scroll.clone();
        let column = move |inner: Div| {
            div()
                .id("build-board")
                .track_scroll(&board_scroll)
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scroll()
                .child(inner)
        };
        let mut sheet = div()
            .flex()
            .flex_col()
            .gap(px(if narrow_page { 10. } else { 14. }))
            .pb(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .justify_between()
                    .gap(px(18.))
                    .child(title("Builds", if narrow_page { 22. } else { 30. }))
                    .when(!narrow_page, |row| {
                        row.child(div().max_w(px(460.)).child(prose(tr!(
                            "Arrastra los mods de la biblioteca a las ranuras, o entre ranuras para cambiarlos de sitio; suelta uno en la biblioteca para quitarlo. Todo se calcula aquí, sin tocar el juego.",
                            "Drag mods from the library to the slots, or between slots to move them; drop one on the library to remove it. Everything is computed here, without touching the game."
                        ))))
                    }),
            );
        let Some(data) = self.data.clone() else {
            let note = match &self.failed {
                Some(error) => trf!(
                    "No se pudieron descargar los datos de mods: {error}",
                    "Could not download the mod data: {error}"
                ),
                None => tr!(
                    "Cargando los datos de warframes y mods…",
                    "Loading warframe and mod data…"
                )
                .into(),
            };
            return column(sheet.child(prose(note))).into_any_element();
        };
        // Frame picker.
        let query = self.frame_search.read(cx).text().trim().to_owned();
        let mut picker = div().flex().flex_col().gap(px(8.)).child(
            div()
                .w(px(content.min(360.)))
                .child(self.frame_search.clone()),
        );
        if !query.is_empty() {
            let mut matches = div().flex().flex_wrap().gap(px(6.));
            for frame in data
                .frames
                .iter()
                .filter(|frame| words_match(&search_haystack(&frame.name, &frame.unique), &query))
                .take(16)
            {
                let unique = frame.unique.clone();
                matches = matches.child(
                    chip(
                        SharedString::from(format!("frame-{}", frame.unique)),
                        shown_frame_name(frame).to_uppercase(),
                        false,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| v.open_frame(unique.clone(), cx))),
                );
            }
            picker = picker.child(matches);
        } else {
            picker = picker.children(self.shortcuts(&data, cx));
        }
        sheet = sheet.child(picker);
        let Some(build) = self.build.clone() else {
            return column(sheet.child(prose(tr!(
                "Busca un warframe para empezar su build.",
                "Search for a warframe to start its build."
            ))))
            .into_any_element();
        };
        let Some(frame) = data.frame(&build.frame).cloned() else {
            return column(sheet.child(prose(tr!(
                "El warframe de esta build ya no está en los datos. Elige otro.",
                "The warframe of this build is no longer in the data. Choose another."
            ))))
            .into_any_element();
        };
        let capacity = calc::capacity(&build, &data);
        let issues = calc::issues(&build, &data);
        let reactor = build.reactor;
        let mut head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(if narrow_page { 10. } else { 18. }))
            .when_some(self.art(frame.image.as_deref()), |head, portrait| {
                head.child(
                    img(portrait)
                        .size(px(if narrow_page { 40. } else { 64. }))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(mark(
                shown_frame_name(&frame),
                if narrow_page { 18. } else { 26. },
                palette().platinum,
            ))
            .child(
                chip("reactor", tr!("REACTOR OROKIN", "OROKIN REACTOR"), reactor).on_click(
                    cx.listener(move |v, _, _, cx| v.edit(cx, |build| build.reactor = !reactor)),
                ),
            )
            .child(
                stamp("clear-build", tr!("Vaciar build", "Clear build")).on_click(cx.listener(
                    |v, _, _, cx| {
                        v.edit(cx, |build| {
                            *build = Build {
                                frame: build.frame.clone(),
                                reactor: build.reactor,
                                ..Build::default()
                            }
                        })
                    },
                )),
            );
        if !frame.abilities.is_empty() && !narrow_page {
            head = head.child(register(
                frame.abilities.join(" · ").to_uppercase(),
                9.,
                palette().platinum_deep,
            ));
        }
        sheet = sheet.child(head);
        if let Some(configs) = self.game_configs(&build.frame, cx) {
            sheet = sheet.child(configs);
        }
        sheet = sheet.child(self.recommend_panel(&data, &build, cx));
        // The board, laid out as the arsenal does: aura on the left and exilus on the right above
        // the general slots, the capacity between them when four columns leave it room, on its
        // own line above them when two do not.
        let grid_width = card * columns as f32 + 6. * columns as f32 + 10. * (columns as f32 - 1.);
        let capacity_figure = capacity.as_ref().map(|capacity| {
            let remaining = capacity.remaining();
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(columns == 4, |figure| figure.flex_col().gap(px(2.)))
                .child(register(
                    tr!("CAPACIDAD", "CAPACITY"),
                    8.,
                    palette().platinum_deep,
                ))
                .child(register(
                    format!("{} / {}", capacity.total - capacity.used, capacity.total),
                    16.,
                    if remaining < 0 {
                        palette().oxblood
                    } else {
                        palette().gold
                    },
                ))
        });
        let aura = self.slot_card(
            &data,
            &build,
            &frame,
            capacity.as_ref(),
            SlotId::Aura,
            card,
            cx,
        );
        let exilus = self.slot_card(
            &data,
            &build,
            &frame,
            capacity.as_ref(),
            SlotId::Exilus,
            card,
            cx,
        );
        let mut grid = div().flex().flex_col().gap(px(10.));
        if columns == 4 {
            grid = grid.child(
                div()
                    .w(px(grid_width))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(aura)
                    .children(capacity_figure)
                    .child(exilus),
            );
        } else {
            grid = grid
                .children(capacity_figure)
                .child(div().flex().gap(px(10.)).child(aura).child(exilus));
        }
        for row in 0..(8 / columns) {
            let mut line = div().flex().gap(px(10.));
            for column in 0..columns {
                line = line.child(self.slot_card(
                    &data,
                    &build,
                    &frame,
                    capacity.as_ref(),
                    SlotId::General((row * columns + column) as u8),
                    card,
                    cx,
                ));
            }
            grid = grid.child(line);
        }
        // The arcanes under the mods, two across the grid's width.
        let arcane_width = (grid_width - 10. - 12.) / 2.;
        grid = grid.child(
            div()
                .flex()
                .gap(px(10.))
                .child(self.arcane_card(&data, &build, 0, arcane_width, cx))
                .child(self.arcane_card(&data, &build, 1, arcane_width, cx)),
        );
        grid = grid.child(self.shard_row(&build, grid_width, cx));
        let board_width = grid_width.max(board.min(content));
        let mut board_column = div()
            .w(px(board_width))
            .max_w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(grid)
            .child(match (self.arcane_slot, self.shard_slot) {
                (Some(index), _) => self.arcane_controls(&data, index, cx),
                (None, Some(index)) => self.shard_controls(index, cx),
                (None, None) => self.slot_controls(&data, cx),
            });
        if !issues.is_empty() {
            let mut list = div().flex().flex_col().gap(px(4.));
            for issue in &issues {
                list = list.child(register(issue_text(issue), 9., palette().oxblood));
            }
            board_column = board_column.child(list);
        }
        let stats = self.stats_panel(&data, &build, board_width.min(content), cx);
        // The library: what fits the selected slot, as cards to drag or click. Dropping a slotted
        // mod here takes it off.
        let mod_query = self.mod_search.read(cx).text().to_owned();
        let arcane_candidates = self
            .arcane_slot
            .map(|_| self.arcane_candidates(&data, &mod_query));
        let candidates = if arcane_candidates.is_some() {
            Vec::new()
        } else {
            self.candidates(&data, &frame.name, &mod_query)
        };
        let total = arcane_candidates
            .as_ref()
            .map_or(candidates.len(), Vec::len);
        let polarity = calc::slot_polarity(&build, &frame, self.selected);
        // Two across at the least, in whatever width the library has.
        let library_card = ((library_width - 22. - 10.) / 2.).clamp(118., 150.);
        let mut library = div().flex().flex_wrap().gap(px(10.));
        for arcane in arcane_candidates.into_iter().flatten().take(LIST) {
            let unique = arcane.unique.clone();
            let max = arcane.max_rank;
            let owned = self.owned.is_empty() || self.owned.contains(&arcane.name);
            library = library.child(
                div()
                    .id(SharedString::from(format!("arcane-{}", arcane.unique)))
                    .cursor_pointer()
                    .when(!owned, |card| card.opacity(0.55))
                    .hover(|style| style.opacity(1.))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.put_arcane(unique.clone(), max, cx);
                        if v.narrow {
                            v.pane = Pane::Board;
                        }
                    }))
                    .child(arcane_face(
                        arcane,
                        max,
                        library_card * 2. + 10.,
                        72.,
                        self.art(arcane.image.as_deref()),
                    )),
            );
        }
        for module in candidates.into_iter().take(LIST) {
            let unique = module.unique.clone();
            let max = module.max_rank;
            let cost = if module.aura {
                format!("+{}", calc::aura_bonus(module, max, polarity))
            } else {
                calc::drain(module, max, polarity).to_string()
            };
            let owned = self.owned.is_empty() || self.owned.contains(&module.name);
            library =
                library.child(
                    div()
                        .id(SharedString::from(format!("mod-{}", module.unique)))
                        .relative()
                        .cursor_grab()
                        .when(!owned, |card| card.opacity(0.55))
                        .hover(|style| style.opacity(1.))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.put(unique.clone(), max, cx);
                            // One section at a time: back to the board to see it in its slot.
                            if v.narrow {
                                v.pane = Pane::Board;
                            }
                        }))
                        .on_drag(
                            Dragged::of(module, max, None),
                            |dragged: &Dragged, position, _, cx| {
                                let mut dragged = dragged.clone();
                                dragged.position = position;
                                cx.new(|_| dragged)
                            },
                        )
                        .child(face(
                            module,
                            max,
                            self.polarity_icon(module.polarity, 14., true),
                            cost,
                            library_card,
                            self.art(module.image.as_deref()),
                            false,
                        ))
                        .when(module.only_for.is_some(), |card| {
                            card.child(div().absolute().bottom(px(14.)).right(px(6.)).child(
                                hallmark(
                                    tr!("AUMENTO", "AUGMENT"),
                                    palette().touchstone,
                                    rgb(palette().gold_dim),
                                ),
                            ))
                        }),
                );
        }
        let owned_only = self.owned_only;
        let cards =
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(library)
                .when(total > LIST, |column| {
                    column.child(prose(trf!(
                        "Se muestran {LIST} de {total}. Escribe para acotar.",
                        "Showing {LIST} of {total}. Type to narrow down."
                    )))
                });
        let library = div()
            .id("build-library")
            .w(px(library_width))
            .max_w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(10.))
            .border_1()
            .border_color(rgb(palette().rule))
            .drag_over::<Dragged>(|style, dragged, _, _| {
                if dragged.from.is_some() {
                    style.border_color(rgb(palette().oxblood))
                } else {
                    style
                }
            })
            .on_drop(cx.listener(|v, dragged: &Dragged, _, cx| {
                if let Some(source) = dragged.from {
                    v.edit(cx, |build| {
                        if let Some(place) = Self::slot_mut(build, source) {
                            *place = None;
                        }
                    })
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(register(
                        trf!(
                            "BIBLIOTECA · {} · {total}",
                            "LIBRARY · {} · {total}",
                            self.target_label()
                        ),
                        9.,
                        palette().gold,
                    ))
                    .when(!self.owned.is_empty(), |row| {
                        row.child(
                            chip(
                                "owned-only",
                                tr!("SOLO LOS QUE TENGO", "ONLY OWNED"),
                                owned_only,
                            )
                            .on_click(cx.listener(
                                move |v, _, _, cx| {
                                    v.owned_only = !owned_only;
                                    cx.notify()
                                },
                            )),
                        )
                    }),
            )
            .child(
                div()
                    .w(px((library_width - 22.).min(420.)))
                    .max_w_full()
                    .child(self.mod_search.clone()),
            );
        if side {
            // The library's cards scroll on their own, beside the board's column: siblings, not
            // nested, and both as tall as the pane.
            let library = library.child(
                div()
                    .id("build-library-cards")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(cards),
            );
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .gap(px(24.))
                .child(column(sheet.child(board_column).child(stats)))
                .child(library)
                .into_any_element();
        }
        // One section at a time, under a switch.
        let pane = self.pane;
        let switch = div().flex().flex_wrap().gap(px(6.)).children(
            [
                (
                    Pane::Board,
                    "TABLERO".to_string(),
                    tr!("TABLERO", "BOARD").to_string(),
                ),
                (
                    Pane::Library,
                    format!("BIBLIOTECA · {}", self.target_id()),
                    trf!("BIBLIOTECA · {}", "LIBRARY · {}", self.target_label()),
                ),
                (
                    Pane::Stats,
                    "ESTADÍSTICAS".to_string(),
                    tr!("ESTADÍSTICAS", "STATS").to_string(),
                ),
            ]
            .into_iter()
            .map(|(target, id, label)| {
                chip(
                    SharedString::from(format!("build-pane-{id}")),
                    label,
                    pane == target,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.pane = target;
                    cx.notify()
                }))
            }),
        );
        sheet = sheet.child(switch);
        sheet = match pane {
            Pane::Board => sheet.child(board_column),
            Pane::Library => sheet.child(library.child(cards)),
            Pane::Stats => sheet.child(stats),
        };
        column(sheet).into_any_element()
    }
}
