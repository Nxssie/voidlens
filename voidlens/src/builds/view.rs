//! The BUILDS tab: pick a warframe, slot its aura, exilus and eight mods, set forma and the
//! reactor, and read the capacity and the stats they add up to. Offline: the mod data is WFCD's
//! export and the arithmetic is `calc`, so the tab never touches the game. Which mods are owned
//! comes from the last inventory sync, when there is one, only to filter the list.

use super::{Build, BuildData, ModDef, Polarity, SlotId, Slotted, calc, data};
use crate::{
    backend::Shared,
    pages::prose,
    desktop::*,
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
/// Rows of the mod list shown at once; the search narrows the rest.
const LIST: usize = 60;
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
    frame_search: Entity<TextField>,
    mod_search: Entity<TextField>,
    owned_only: bool,
    /// Mod names held in the synced inventory.
    owned: HashSet<String>,
    /// Card art and portraits by URL, fetched once through `thumbs` and cached on disk.
    art: HashMap<String, Arc<Image>>,
    asked: RefCell<HashSet<String>>,
    thumbs: std::sync::mpsc::Sender<String>,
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

fn slot_label(slot: SlotId) -> String {
    match slot {
        SlotId::Aura => "AURA".into(),
        SlotId::Exilus => "EXILUS".into(),
        SlotId::General(index) => format!("RANURA {}", index + 1),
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

fn percent(value: f32) -> String {
    format!("{:.0}%", value * 100.)
}

impl BuildsView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let frame_search = cx.new(|cx| TextField::new("Buscar warframe", cx));
        let mod_search = cx.new(|cx| TextField::new("Buscar mod o atributo", cx));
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
            frame_search,
            mod_search,
            owned_only: false,
            owned: HashSet::new(),
            art: HashMap::new(),
            asked: RefCell::new(HashSet::new()),
            thumbs,
        };
        view.refresh(cx);
        view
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
                        .filter(|item| item.category() == Category::Mod && item.quantity() > 0)
                        .map(|item| item.name().to_owned())
                        .collect::<HashSet<_>>()
                })
                .unwrap_or_default();
            (data, owned)
        });
        cx.spawn(async move |this, cx| {
            let (data, owned) = read.await;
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

    /// The game's own polarity glyph, from the wiki's white icons, or the slot's letter until it
    /// has loaded. An unpolarized slot shows a dot.
    fn polarity_icon(&self, polarity: Option<Polarity>, size: f32) -> AnyElement {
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
            self.fetched(format!("{WIKI_ICONS}{name}_Pol%28xWhite%29.png"))
        });
        match icon {
            Some(icon) => img(icon)
                .size(px(size))
                .flex_none()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => register(polarity_short(polarity), size * 0.7, palette().platinum)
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

    /// Mods that fit the selected slot on this frame, filtered by the search.
    fn candidates<'a>(
        &self,
        data: &'a BuildData,
        frame_name: &str,
        query: &str,
    ) -> Vec<&'a ModDef> {
        let query = query.trim().to_lowercase();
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
                query.is_empty()
                    || module.name.to_lowercase().contains(&query)
                    || module.ranks.last().is_some_and(|rank| {
                        rank.text
                            .iter()
                            .any(|line| line.to_lowercase().contains(&query))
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


fn issue_text(issue: &calc::Issue) -> String {
    match issue {
        calc::Issue::UnknownFrame => "Warframe desconocido en los datos actuales".into(),
        calc::Issue::UnknownMod(slot) => format!("{}: mod desconocido", slot_label(*slot)),
        calc::Issue::OverCapacity(over) => format!("Te pasas de capacidad por {over}"),
        calc::Issue::Duplicate(slot) => {
            format!("{}: mod repetido o variante de otro equipado", slot_label(*slot))
        }
        calc::Issue::WrongSlot(slot) => format!("{}: este mod no va en esta ranura", slot_label(*slot)),
        calc::Issue::NotForFrame(slot) => {
            format!("{}: aumento de otro warframe", slot_label(*slot))
        }
        calc::Issue::RankTooHigh(slot) => format!("{}: rango por encima del máximo", slot_label(*slot)),
    }
}

fn stat_row(label: &'static str, value: String, changed: bool) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .py(px(5.))
        .px(px(12.))
        .bg(rgb(palette().plate))
        .child(register(label, 9., palette().platinum_deep))
        .child(register(
            value,
            11.,
            if changed {
                palette().gold
            } else {
                palette().platinum
            },
        ))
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
            name: module.name.clone(),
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
/// its first effect, and the rank pips.
fn face(
    module: &ModDef,
    rank: u8,
    polarity: AnyElement,
    cost: String,
    width: f32,
    art: Option<Arc<Image>>,
) -> Div {
    let line = module
        .ranks
        .get(rank as usize)
        .and_then(|rank| rank.text.first().cloned())
        .unwrap_or_default();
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
                        .child(mark(module.name.clone(), 12., palette().platinum)),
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

const CARD_HEIGHT: f32 = 132.;
const ART_HEIGHT: f32 = 62.;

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
                self.polarity_icon(polarity, 14.),
                cost,
                width,
                self.art(module.image.as_deref()),
            ),
            _ => div()
                .w(px(width))
                .h(px(CARD_HEIGHT))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .bg(rgb(palette().well))
                .border_1()
                .border_color(rgb(palette().rule_control))
                .child(div().opacity(0.7).child(self.polarity_icon(polarity, 30.)))
                .child(register(slot_label(slot), 8., palette().platinum_deep))
                .when(forma, |empty| {
                    empty.child(register("FORMA", 7., palette().gold))
                }),
        };
        let id = SharedString::from(format!("build-slot-{}", slot_label(slot)));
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
                cx.notify()
            }))
            .drag_over::<Dragged>(move |style, dragged, _, _| {
                if accepts(slot, dragged.aura, dragged.exilus) {
                    style.border_color(rgb(palette().gold)).bg(rgb(palette().raised))
                } else {
                    style.border_color(rgb(palette().oxblood))
                }
            })
            .on_drop(cx.listener(move |v, dragged: &Dragged, _, cx| {
                v.drop_on(slot, dragged, cx)
            }))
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
            .gap(px(6.))
            .child(register("FORMA", 8., palette().platinum_deep).mr(px(4.)));
        let current = self.build.as_ref().and_then(|build| match slot {
            SlotId::Aura => build.forma_aura,
            SlotId::Exilus => build.forma_exilus,
            SlotId::General(index) => build.forma_general[index as usize],
        });
        forma = forma.child(
            chip("forma-none", "SIN FORMA", current.is_none()).on_click(cx.listener(
                move |v, _, _, cx| {
                    v.edit(cx, |build| {
                        if let Some(place) = Self::forma_mut(build, slot) {
                            *place = None;
                        }
                    })
                },
            )),
        );
        for polarity in POLARITIES {
            let on = current == Some(polarity);
            forma = forma.child(
                div()
                    .id(SharedString::from(format!("forma-{}", polarity_name(polarity))))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(3.))
                    .w(px(62.))
                    .py(px(5.))
                    .cursor_pointer()
                    .bg(rgb(if on { palette().raised } else { palette().plate }))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().gold
                    } else {
                        palette().rule_control
                    }))
                    .hover(|style| style.border_color(rgb(palette().gold)))
                    .child(self.polarity_icon(Some(polarity), 22.))
                    .child(register(
                        polarity_name(polarity),
                        6.,
                        if on {
                            palette().gold
                        } else {
                            palette().platinum_deep
                        },
                    ))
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
                        module
                            .as_ref()
                            .map_or_else(|| "Elige un mod de la lista".into(), |m| m.name.clone()),
                        14.,
                        palette().platinum,
                    )),
            );
        if let (Some(slotted), Some(module)) = (slotted, module.as_ref()) {
            let rank = slotted.rank;
            let max = module.max_rank;
            controls = controls
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(register("RANGO", 8., palette().platinum_deep))
                        .child(action_stamp("rank-down", "−", rank > 0).when(rank > 0, |b| {
                            b.on_click(cx.listener(move |v, _, _, cx| {
                                v.edit(cx, |build| {
                                    if let Some(Some(place)) = Self::slot_mut(build, slot) {
                                        place.rank = rank - 1;
                                    }
                                })
                            }))
                        }))
                        .child(register(format!("{rank} / {max}"), 11., palette().platinum))
                        .child(action_stamp("rank-up", "+", rank < max).when(rank < max, |b| {
                            b.on_click(cx.listener(move |v, _, _, cx| {
                                v.edit(cx, |build| {
                                    if let Some(Some(place)) = Self::slot_mut(build, slot) {
                                        place.rank = rank + 1;
                                    }
                                })
                            }))
                        }))
                        .child(div().flex_1())
                        .child(stamp("remove-mod", "Quitar").on_click(cx.listener(
                            move |v, _, _, cx| {
                                v.edit(cx, |build| {
                                    if let Some(place) = Self::slot_mut(build, slot) {
                                        *place = None;
                                    }
                                })
                            },
                        ))),
                )
                .children(
                    module
                        .ranks
                        .get(rank as usize)
                        .map(|rank| rank.text.clone())
                        .unwrap_or_default()
                        .into_iter()
                        .map(prose),
                );
        }
        controls.child(forma)
    }

    fn stats_panel(&self, data: &BuildData, build: &Build, width: f32) -> Div {
        let empty = Build {
            frame: build.frame.clone(),
            ..Build::default()
        };
        let (Some(stats), Some(base)) = (calc::stats(build, data), calc::stats(&empty, data))
        else {
            return div();
        };
        let differs = |a: f32, b: f32| (a - b).abs() > 0.0005;
        div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(register("ESTADÍSTICAS · RANGO 30", 9., palette().gold).mb(px(6.)))
            .child(stat_row(
                "FUERZA",
                percent(stats.strength),
                differs(stats.strength, base.strength),
            ))
            .child(stat_row(
                "DURACIÓN",
                percent(stats.duration),
                differs(stats.duration, base.duration),
            ))
            .child(stat_row(
                "RANGO",
                percent(stats.range),
                differs(stats.range, base.range),
            ))
            .child(stat_row(
                "EFICIENCIA",
                percent(stats.efficiency),
                differs(stats.efficiency, base.efficiency),
            ))
            .child(stat_row(
                "VEL. DE LANZAMIENTO",
                percent(stats.casting_speed),
                differs(stats.casting_speed, base.casting_speed),
            ))
            .child(stat_row(
                "SALUD",
                format!("{:.0}", stats.health),
                differs(stats.health, base.health),
            ))
            .child(stat_row(
                "ESCUDOS",
                format!("{:.0}", stats.shield),
                differs(stats.shield, base.shield),
            ))
            .child(stat_row(
                "ARMADURA",
                format!("{:.0}", stats.armor),
                differs(stats.armor, base.armor),
            ))
            .child(stat_row(
                "ENERGÍA",
                format!("{:.0}", stats.energy),
                differs(stats.energy, base.energy),
            ))
            .child(stat_row(
                "VEL. DE CARRERA",
                format!("{:.2}", stats.sprint),
                differs(stats.sprint, base.sprint),
            ))
    }
}

impl Render for BuildsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The sheet's own width: the window, less the navigation rail and the sheet's padding.
        let viewport = f32::from(window.viewport_size().width);
        let content = (viewport - navigation_width(viewport) - 64.).max(320.);
        let stats_beside = content >= 1180.;
        let stats_width = if stats_beside { 290. } else { content.min(520.) };
        let board = if stats_beside {
            content - stats_width - 28.
        } else {
            content
        }
        .min(900.);
        let columns = if board >= 4. * 150. + 3. * 10. { 4 } else { 2 };
        let card = ((board - 10. * (columns as f32 - 1.) - 6. * columns as f32)
            / columns as f32)
            .clamp(128., 200.);
        let mut sheet = div().flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .justify_between()
                .gap(px(18.))
                .child(title("Builds", 30.))
                .child(div().max_w(px(460.)).child(prose(
                    "Arrastra los mods de la biblioteca a las ranuras, o entre ranuras para cambiarlos de sitio; suelta uno en la biblioteca para quitarlo. Todo se calcula aquí, sin tocar el juego.",
                ))),
        );
        let Some(data) = self.data.clone() else {
            let note = match &self.failed {
                Some(error) => format!("No se pudieron descargar los datos de mods: {error}"),
                None => "Cargando los datos de warframes y mods…".into(),
            };
            return sheet.child(prose(note));
        };
        // Frame picker.
        let query = self.frame_search.read(cx).text().trim().to_lowercase();
        let mut picker = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().w(px(content.min(360.))).child(self.frame_search.clone()));
        if !query.is_empty() {
            let mut matches = div().flex().flex_wrap().gap(px(6.));
            for frame in data
                .frames
                .iter()
                .filter(|frame| frame.name.to_lowercase().contains(&query))
                .take(16)
            {
                let unique = frame.unique.clone();
                matches = matches.child(
                    chip(
                        SharedString::from(format!("frame-{}", frame.unique)),
                        frame.name.to_uppercase(),
                        false,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| v.open_frame(unique.clone(), cx))),
                );
            }
            picker = picker.child(matches);
        }
        sheet = sheet.child(picker);
        let Some(build) = self.build.clone() else {
            return sheet.child(prose("Busca un warframe para empezar su build."));
        };
        let Some(frame) = data.frame(&build.frame).cloned() else {
            return sheet.child(prose(
                "El warframe de esta build ya no está en los datos. Elige otro.",
            ));
        };
        let capacity = calc::capacity(&build, &data);
        let issues = calc::issues(&build, &data);
        let reactor = build.reactor;
        let mut head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(18.))
            .when_some(self.art(frame.image.as_deref()), |head, portrait| {
                head.child(
                    img(portrait)
                        .size(px(64.))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(mark(frame.name.clone(), 26., palette().platinum))
            .child(
                chip("reactor", "REACTOR OROKIN", reactor).on_click(cx.listener(
                    move |v, _, _, cx| v.edit(cx, |build| build.reactor = !reactor),
                )),
            )
            .child(
                stamp("clear-build", "Vaciar build").on_click(cx.listener(|v, _, _, cx| {
                    v.edit(cx, |build| {
                        *build = Build {
                            frame: build.frame.clone(),
                            reactor: build.reactor,
                            ..Build::default()
                        }
                    })
                })),
            );
        if !frame.abilities.is_empty() {
            head = head.child(register(
                frame.abilities.join(" · ").to_uppercase(),
                9.,
                palette().platinum_deep,
            ));
        }
        sheet = sheet.child(head);
        // The board, laid out as the arsenal does: aura on the left and exilus on the right above
        // the general slots, the capacity between them.
        let grid_width = card * columns as f32 + 6. * columns as f32 + 10. * (columns as f32 - 1.);
        let mut top = div()
            .w(px(grid_width))
            .flex()
            .items_center()
            .justify_between()
            .child(self.slot_card(&data, &build, &frame, capacity.as_ref(), SlotId::Aura, card, cx));
        if let Some(capacity) = &capacity {
            let remaining = capacity.remaining();
            top = top.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.))
                    .child(register("CAPACIDAD", 8., palette().platinum_deep))
                    .child(register(
                        format!("{} / {}", capacity.total - capacity.used, capacity.total),
                        16.,
                        if remaining < 0 {
                            palette().oxblood
                        } else {
                            palette().gold
                        },
                    )),
            );
        }
        top = top.child(self.slot_card(
            &data,
            &build,
            &frame,
            capacity.as_ref(),
            SlotId::Exilus,
            card,
            cx,
        ));
        let mut grid = div().flex().flex_col().gap(px(10.)).child(top);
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
        let mut board_column = div()
            .w(px(grid_width.max(board.min(content))))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(grid)
            .child(self.slot_controls(&data, cx));
        if !issues.is_empty() {
            let mut list = div().flex().flex_col().gap(px(4.));
            for issue in &issues {
                list = list.child(register(issue_text(issue), 9., palette().oxblood));
            }
            board_column = board_column.child(list);
        }
        let stats = self.stats_panel(&data, &build, stats_width);
        sheet = sheet.child(if stats_beside {
            div()
                .flex()
                .gap(px(28.))
                .items_start()
                .child(board_column)
                .child(stats)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(18.))
                .child(board_column)
                .child(stats)
        });
        // The library: what fits the selected slot, as cards to drag or click. Dropping a slotted
        // mod here takes it off.
        let mod_query = self.mod_search.read(cx).text().to_owned();
        let candidates = self.candidates(&data, &frame.name, &mod_query);
        let total = candidates.len();
        let polarity = calc::slot_polarity(&build, &frame, self.selected);
        let library_card = 150.;
        let mut library = div().flex().flex_wrap().gap(px(10.));
        for module in candidates.into_iter().take(LIST) {
            let unique = module.unique.clone();
            let max = module.max_rank;
            let cost = if module.aura {
                format!("+{}", calc::aura_bonus(module, max, polarity))
            } else {
                calc::drain(module, max, polarity).to_string()
            };
            let owned = self.owned.is_empty() || self.owned.contains(&module.name);
            library = library.child(
                div()
                    .id(SharedString::from(format!("mod-{}", module.unique)))
                    .relative()
                    .cursor_grab()
                    .when(!owned, |card| card.opacity(0.55))
                    .hover(|style| style.opacity(1.))
                    .on_click(cx.listener(move |v, _, _, cx| v.put(unique.clone(), max, cx)))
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
                        self.polarity_icon(module.polarity, 14.),
                        cost,
                        library_card,
                        self.art(module.image.as_deref()),
                    ))
                    .when(module.only_for.is_some(), |card| {
                        card.child(
                            div()
                                .absolute()
                                .bottom(px(14.))
                                .right(px(6.))
                                .child(hallmark(
                                    "AUMENTO",
                                    palette().touchstone,
                                    rgb(palette().gold_dim),
                                )),
                        )
                    }),
            );
        }
        let owned_only = self.owned_only;
        sheet.child(
            div()
                .id("build-library")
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
                            format!("BIBLIOTECA · {} · {total}", slot_label(self.selected)),
                            9.,
                            palette().gold,
                        ))
                        .child(div().w(px(content.min(320.))).child(self.mod_search.clone()))
                        .when(!self.owned.is_empty(), |row| {
                            row.child(
                                chip("owned-only", "SOLO LOS QUE TENGO", owned_only).on_click(
                                    cx.listener(move |v, _, _, cx| {
                                        v.owned_only = !owned_only;
                                        cx.notify()
                                    }),
                                ),
                            )
                        }),
                )
                .child(library)
                .when(total > LIST, |column| {
                    column.child(prose(format!(
                        "Se muestran {LIST} de {total}. Escribe para acotar."
                    )))
                }),
        )
    }
}
