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
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use warframe_domain::Category;

const FILE: &str = "builds.json";
/// Rows of the mod list shown at once; the search narrows the rest.
const LIST: usize = 40;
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

impl BuildsView {
    fn slot_card(
        &self,
        data: &BuildData,
        build: &Build,
        frame: &super::FrameDef,
        capacity: Option<&calc::Capacity>,
        slot: SlotId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.selected == slot;
        let polarity = calc::slot_polarity(build, frame, slot);
        let forma = match slot {
            SlotId::Aura => build.forma_aura.is_some(),
            SlotId::Exilus => build.forma_exilus.is_some(),
            SlotId::General(index) => build.forma_general[index as usize].is_some(),
        };
        let slotted = self.slot(slot);
        let module = slotted.and_then(|slotted| data.module(&slotted.unique));
        let cost = capacity.and_then(|capacity| {
            capacity
                .per_slot
                .iter()
                .find(|(id, _)| *id == slot)
                .map(|(_, cost)| *cost)
        });
        let id = SharedString::from(format!("build-slot-{}", slot_label(slot)));
        div()
            .id(id)
            .w(px(168.))
            .h(px(78.))
            .flex_none()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(8.))
            .cursor_pointer()
            .bg(rgb(if selected {
                palette().raised
            } else {
                palette().plate
            }))
            .border_1()
            .border_color(rgb(if selected {
                palette().gold
            } else {
                palette().rule_control
            }))
            .hover(|style| style.border_color(rgb(palette().gold_dim)))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.selected = slot;
                cx.notify()
            }))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(register(slot_label(slot), 8., palette().platinum_deep))
                    .child(register(
                        polarity_short(polarity),
                        10.,
                        if forma {
                            palette().gold
                        } else {
                            palette().platinum_dim
                        },
                    )),
            )
            .child(
                div().overflow_hidden().child(mark(
                    module.map_or_else(
                        || {
                            if slotted.is_some() {
                                "Desconocido".to_owned()
                            } else {
                                "Vacía".to_owned()
                            }
                        },
                        |module| module.name.clone(),
                    ),
                    12.,
                    if module.is_some() {
                        palette().platinum
                    } else {
                        palette().platinum_deep
                    },
                )),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(register(
                        match (slotted, module) {
                            (Some(slotted), Some(module)) => {
                                format!("R{}/{}", slotted.rank, module.max_rank)
                            }
                            _ => String::new(),
                        },
                        8.,
                        palette().platinum_deep,
                    ))
                    .child(register(
                        match (cost, slot) {
                            (Some(cost), SlotId::Aura) if cost != 0 => format!("+{}", cost.abs()),
                            (Some(cost), _) if cost != 0 => cost.to_string(),
                            _ => String::new(),
                        },
                        9.,
                        palette().gold,
                    )),
            )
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
            forma = forma.child(
                chip(
                    SharedString::from(format!("forma-{}", polarity_name(polarity))),
                    polarity_name(polarity),
                    current == Some(polarity),
                )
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

    fn stats_panel(&self, data: &BuildData, build: &Build) -> Div {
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
            .w(px(300.))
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut sheet = div().flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(32.))
                .child(title("Builds", 30.))
                .child(div().max_w(px(460.)).child(prose(
                    "Monta un warframe como en Overframe: aura, exilus, ocho mods, forma y reactor. Todo se calcula aquí, sin tocar el juego. Cada warframe guarda su última build.",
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
            .child(div().w(px(360.)).child(self.frame_search.clone()));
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
            .items_center()
            .gap(px(18.))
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
        if let Some(capacity) = &capacity {
            let remaining = capacity.remaining();
            head = head.child(div().flex_1()).child(register(
                format!("CAPACIDAD {} / {}", capacity.used, capacity.total),
                12.,
                if remaining < 0 {
                    palette().oxblood
                } else {
                    palette().gold
                },
            ));
        }
        sheet = sheet.child(head);
        if !frame.abilities.is_empty() {
            sheet = sheet.child(register(
                frame.abilities.join(" · ").to_uppercase(),
                9.,
                palette().platinum_deep,
            ));
        }
        // Slots: aura and exilus, then the eight general slots in two rows.
        let mut top = div().flex().gap(px(8.));
        for slot in [SlotId::Aura, SlotId::Exilus] {
            top = top.child(self.slot_card(&data, &build, &frame, capacity.as_ref(), slot, cx));
        }
        let mut rows = div().flex().flex_col().gap(px(8.)).child(top);
        for row in 0..2u8 {
            let mut line = div().flex().gap(px(8.));
            for column in 0..4u8 {
                line = line.child(self.slot_card(
                    &data,
                    &build,
                    &frame,
                    capacity.as_ref(),
                    SlotId::General(row * 4 + column),
                    cx,
                ));
            }
            rows = rows.child(line);
        }
        let mut left = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(rows)
            .child(self.slot_controls(&data, cx));
        if !issues.is_empty() {
            let mut list = div().flex().flex_col().gap(px(4.));
            for issue in &issues {
                list = list.child(register(issue_text(issue), 9., palette().oxblood));
            }
            left = left.child(list);
        }
        sheet = sheet.child(
            div()
                .flex()
                .gap(px(28.))
                .items_start()
                .child(left)
                .child(self.stats_panel(&data, &build)),
        );
        // The mod list for the selected slot.
        let mod_query = self.mod_search.read(cx).text().to_owned();
        let candidates = self.candidates(&data, &frame.name, &mod_query);
        let total = candidates.len();
        let polarity = calc::slot_polarity(&build, &frame, self.selected);
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule));
        for module in candidates.into_iter().take(LIST) {
            let unique = module.unique.clone();
            let max = module.max_rank;
            let cost = if module.aura {
                format!("+{}", calc::aura_bonus(module, max, polarity))
            } else {
                calc::drain(module, max, polarity).to_string()
            };
            let summary = module
                .ranks
                .get(max as usize)
                .map(|rank| rank.text.join(" · "))
                .unwrap_or_default();
            let owned = self.owned.contains(&module.name);
            list = list.child(
                div()
                    .id(SharedString::from(format!("mod-{}", module.unique)))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(12.))
                    .py(px(7.))
                    .cursor_pointer()
                    .bg(rgb(palette().touchstone))
                    .hover(|style| style.bg(rgb(palette().raised)))
                    .on_click(cx.listener(move |v, _, _, cx| v.put(unique.clone(), max, cx)))
                    .child(
                        div()
                            .w(px(220.))
                            .flex_none()
                            .overflow_hidden()
                            .child(mark(module.name.clone(), 13., palette().platinum)),
                    )
                    .child(
                        div()
                            .w(px(30.))
                            .flex_none()
                            .child(register(polarity_short(module.polarity), 10., palette().platinum_dim)),
                    )
                    .child(
                        div()
                            .w(px(40.))
                            .flex_none()
                            .child(register(cost, 10., palette().gold)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .child(register(summary, 9., palette().platinum_dim)),
                    )
                    .when(module.only_for.is_some(), |row| {
                        row.child(hallmark("AUMENTO", palette().touchstone, rgb(palette().gold_dim)))
                    })
                    .when(!self.owned.is_empty(), |row| {
                        row.child(register(
                            if owned { "LO TIENES" } else { "NO LO TIENES" },
                            8.,
                            if owned {
                                palette().platinum_deep
                            } else {
                                palette().gold_dim
                            },
                        ))
                    }),
            );
        }
        let owned_only = self.owned_only;
        sheet.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(register(
                            format!("MODS PARA {} · {total}", slot_label(self.selected)),
                            9.,
                            palette().gold,
                        ))
                        .child(div().w(px(320.)).child(self.mod_search.clone()))
                        .when(!self.owned.is_empty(), |row| {
                            row.child(chip("owned-only", "SOLO LOS QUE TENGO", owned_only).on_click(
                                cx.listener(move |v, _, _, cx| {
                                    v.owned_only = !owned_only;
                                    cx.notify()
                                }),
                            ))
                        }),
                )
                .child(list)
                .when(total > LIST, |column| {
                    column.child(prose(format!(
                        "Se muestran {LIST} de {total}. Escribe para acotar."
                    )))
                }),
        )
    }
}
