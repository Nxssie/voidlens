//! The BUILDS tab: pick a warframe, slot its aura, exilus and eight mods, set forma and the
//! reactor, and read the capacity and the stats they add up to. Offline: the mod data is WFCD's
//! export and the arithmetic is `calc`, so the tab never touches the game. Which mods are owned
//! comes from the last inventory sync, when there is one, only to filter the list.

use super::{
    ArcaneDef, Build, BuildData, FrameDef, ModDef, Polarity, SlotId, Slotted, calc, data,
    import::{self, GameBuilds, GameConfig},
    recommend::{Community, Proposal, WeaponKind},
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

mod builds_list;
mod card;
mod picker;
mod recommend;
mod slots;
mod stats;

use card::{Dragged, arcane_face, face};
use stats::issue_text;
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
        SlotId::Stance => "STANCE".into(),
        SlotId::General(index) => format!("RANURA {}", index + 1),
    }
}

fn slot_label(slot: SlotId) -> String {
    match slot {
        SlotId::Aura => tr!("AURA", "AURA").into(),
        SlotId::Exilus => tr!("EXILUS", "EXILUS").into(),
        SlotId::Stance => tr!("STANCE", "STANCE").into(),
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

    fn store(&mut self) {
        if let Some(build) = &self.build {
            self.saved.current = Some(build.item.clone());
            self.saved.builds.insert(build.item.clone(), build.clone());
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
                item: unique.clone(),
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
        self.build.as_ref()?.slot(slot)
    }

    fn slot_mut(build: &mut Build, slot: SlotId) -> Option<&mut Option<Slotted>> {
        build.slot_mut(slot)
    }

    fn forma_mut(build: &mut Build, slot: SlotId) -> Option<&mut Option<Polarity>> {
        build.forma_mut(slot)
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
        let Some(frame) = data.frame(&build.item).cloned() else {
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
                                item: build.item.clone(),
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
        if let Some(configs) = self.game_configs(&build.item, cx) {
            sheet = sheet.child(configs);
        }
        sheet = sheet.child(self.recommend_panel(&data, &build, cx));
        let (grid, grid_width) =
            self.board_grid(&data, &build, &frame, capacity.as_ref(), card, columns, cx);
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
        let (library, cards) = self.library_panel(&data, &build, &frame, library_width, cx);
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

/// Give a build with no arcanes and no shards those of the game config it was imported from: the
/// one with exactly its mods. Fills only what is empty, so nothing the player set is overwritten.
fn fill_from_game(build: &mut Build, game: &GameBuilds) -> bool {
    if build.arcanes.iter().any(Option::is_some) || build.shards.iter().any(Option::is_some) {
        return false;
    }
    let Some(config) = game.configs(&build.item).iter().find(|config| {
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
