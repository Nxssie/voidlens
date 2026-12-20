use super::card::{computes, polarity_match, variant_family};
use super::*;
use crate::builds::{Category, compat};

/// How the library is ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SortBy {
    #[default]
    Name,
    Drain,
    Rarity,
}

impl SortBy {
    /// Arcanes have no drain, so that order falls back to name for them.
    fn for_arcanes(self) -> Self {
        match self {
            Self::Drain => Self::Name,
            other => other,
        }
    }
}

/// Why a mod cannot be dropped on a slot; translated when the board renders it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DropError {
    WrongSlot,
    NotForItem,
    Duplicate,
    SwapBlocked,
}

impl DropError {
    pub(super) fn text(self) -> String {
        match self {
            Self::WrongSlot => tr!(
                "Ese mod no va en esta ranura.",
                "That mod does not go in this slot."
            )
            .to_string(),
            Self::NotForItem => tr!(
                "Ese mod no es para este objeto.",
                "That mod is not for this item."
            )
            .to_string(),
            Self::Duplicate => tr!(
                "Ese mod ya está equipado, o una variante suya.",
                "That mod is already equipped, or a variant of it."
            )
            .to_string(),
            Self::SwapBlocked => tr!(
                "El mod que saldría no encaja en la ranura de origen.",
                "The mod being displaced does not fit the original slot."
            )
            .to_string(),
        }
    }
}

/// The mod being dragged, for the board's highlight and dim feedback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DragCtx {
    pub(super) unique: String,
    pub(super) from: Option<SlotId>,
}

/// A rejected drop, stored as the reason and the item it happened on so switching items does
/// not carry it along and the reason is translated when the board renders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Feedback {
    pub(super) error: DropError,
    pub(super) item: String,
}

/// The board and library UI state: filters, sorting, transient feedback. Kept here so this module
/// owns it; `BuildsView` only holds it.
#[derive(Default)]
pub(super) struct PickerState {
    pub(super) dragging: Option<DragCtx>,
    pub(super) feedback: Option<Feedback>,
    /// Only mods of this polarity, when one is chosen.
    pub(super) polarity: Option<Polarity>,
    /// Only mods of this kind or stance family, when one is chosen.
    pub(super) kind: Option<String>,
    pub(super) sort: SortBy,
}

impl PickerState {
    /// Note the dragged mod; true when it differs from the one already noted.
    pub(super) fn set_dragging(&mut self, unique: &str, from: Option<SlotId>) -> bool {
        let next = DragCtx {
            unique: unique.to_owned(),
            from,
        };
        if self.dragging.as_ref() == Some(&next) {
            return false;
        }
        self.dragging = Some(next);
        true
    }
}

/// Whether every word of the search is in the mod's name, unique name or last-rank lines.
fn text_matches(english: &str, unique: &str, lines: &[String], query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if words_match(&search_haystack(english, unique), query) {
        return true;
    }
    if lines
        .iter()
        .any(|line| words_match(&crate::names::normalize(line), query))
    {
        return true;
    }
    crate::names::with_text(unique, |text| {
        text.ranks.last().is_some_and(|lines| {
            lines
                .iter()
                .any(|line| words_match(&crate::names::normalize(line), query))
        })
    })
    .unwrap_or(false)
}

/// A weapon mod kind's chip label in the app's language.
fn kind_label(kind: &str) -> String {
    match kind {
        "Primary Mod" => tr!("PRIMARIA", "PRIMARY").to_string(),
        "Shotgun Mod" => tr!("ESCOPETA", "SHOTGUN").to_string(),
        "Secondary Mod" => tr!("SECUNDARIA", "SECONDARY").to_string(),
        "Melee Mod" => tr!("CUERPO A CUERPO", "MELEE").to_string(),
        "Stance Mod" => tr!("POSTURA", "STANCE").to_string(),
        "Warframe Mod" => tr!("WARFRAME", "WARFRAME").to_string(),
        "Peculiar Mod" => tr!("PECULIAR", "PECULIAR").to_string(),
        other => other.to_uppercase(),
    }
}

/// Rarity order, rarest first, for the rarity sort.
fn rarity_order(rarity: &str) -> u8 {
    match rarity {
        "Legendary" => 0,
        "Rare" => 1,
        "Uncommon" => 2,
        "Common" => 3,
        _ => 4,
    }
}

/// Whether the mod adds capacity instead of draining it in this slot (an aura or a stance).
fn mod_bonus(module: &ModDef, slot: SlotId) -> bool {
    matches!(slot, SlotId::Aura | SlotId::Stance) && module.base_drain < 0
}

/// The cost or capacity bonus shown on a library card, at the mod's max rank in the selected slot.
fn mod_cost_label(module: &ModDef, slot: SlotId, polarity: Option<Polarity>) -> String {
    if mod_bonus(module, slot) {
        format!("+{}", calc::aura_bonus(module, module.max_rank, polarity))
    } else {
        calc::drain(module, module.max_rank, polarity).to_string()
    }
}

/// The drain sort key: lower cost first, and for an aura or stance the bigger bonus first.
fn mod_sort_drain(module: &ModDef, slot: SlotId, polarity: Option<Polarity>) -> i32 {
    if mod_bonus(module, slot) {
        -calc::aura_bonus(module, module.max_rank, polarity)
    } else {
        calc::drain(module, module.max_rank, polarity)
    }
}

/// The mod kinds (or stance families) available for a weapon slot, and how to match them.
struct TypeFilter {
    family: bool,
    options: Vec<(String, String)>,
}

impl TypeFilter {
    fn key<'a>(&self, module: &'a ModDef) -> &'a str {
        if self.family {
            &module.compat
        } else {
            &module.kind
        }
    }

    fn matches(&self, module: &ModDef, selected: Option<&str>) -> bool {
        selected.is_none_or(|key| self.key(module) == key)
    }
}

/// For weapons, the mod types among the fitting mods: kinds such as Primary vs Shotgun, or the
/// stance families on a stance slot when there is more than one.
fn type_filter(fitting: &[&ModDef], category: Category, slot: SlotId) -> TypeFilter {
    if !category.is_weapon() {
        return TypeFilter {
            family: false,
            options: Vec::new(),
        };
    }
    let mut kinds: Vec<String> = Vec::new();
    for module in fitting {
        if !module.kind.is_empty() && !kinds.contains(&module.kind) {
            kinds.push(module.kind.clone());
        }
    }
    if kinds.len() <= 1 && slot == SlotId::Stance {
        let mut families: Vec<String> = Vec::new();
        for module in fitting {
            if !module.compat.is_empty() && !families.contains(&module.compat) {
                families.push(module.compat.clone());
            }
        }
        if families.len() > 1 {
            families.sort();
            let options = families
                .into_iter()
                .map(|family| {
                    let label = family.to_uppercase();
                    (family, label)
                })
                .collect();
            return TypeFilter {
                family: true,
                options,
            };
        }
    }
    kinds.sort();
    let options = kinds
        .into_iter()
        .map(|kind| {
            let label = kind_label(&kind);
            (kind, label)
        })
        .collect();
    TypeFilter {
        family: false,
        options,
    }
}

/// A candidate with its sort keys resolved once, so the comparator never resolves names again.
struct RankedMod<'a> {
    module: &'a ModDef,
    name: String,
    drain: i32,
    rarity: u8,
}

/// An arcane with its sort keys resolved once.
struct RankedArcane<'a> {
    arcane: &'a ArcaneDef,
    name: String,
    rarity: u8,
    computed: bool,
}

/// The variant families equipped on the build, leaving out `skip` (the slot the library is
/// filling, where a replacement or a variant may go).
fn equipped_families(build: &Build, data: &BuildData, skip: Option<SlotId>) -> HashSet<String> {
    build
        .slots()
        .filter(|slot| Some(*slot) != skip)
        .filter_map(|slot| build.slot(slot))
        .filter_map(|slotted| data.module(&slotted.unique))
        .map(|module| variant_family(&module.name))
        .collect()
}

impl BuildsView {
    /// What the library is filling: a mod slot, an arcane slot or a shard socket. An id that
    /// does not change with the language.
    pub(super) fn target_id(&self) -> String {
        let arcane = self.arcane_slot.filter(|index| {
            self.build
                .as_ref()
                .is_none_or(|build| usize::from(*index) < build.category.arcane_slots())
        });
        let shard = self.shard_slot.filter(|index| {
            self.build
                .as_ref()
                .is_none_or(|build| usize::from(*index) < build.category.shard_sockets())
        });
        match (arcane, shard) {
            (Some(index), _) => format!("ARCANO {}", index + 1),
            (None, Some(index)) => format!("FRAGMENTO {}", index + 1),
            (None, None) => slot_id(self.selected),
        }
    }

    /// What the library is filling: a mod slot, an arcane slot or a shard socket.
    pub(super) fn target_label(&self) -> String {
        let arcane = self.arcane_slot.filter(|index| {
            self.build
                .as_ref()
                .is_none_or(|build| usize::from(*index) < build.category.arcane_slots())
        });
        let shard = self.shard_slot.filter(|index| {
            self.build
                .as_ref()
                .is_none_or(|build| usize::from(*index) < build.category.shard_sockets())
        });
        match (arcane, shard) {
            (Some(index), _) => trf!("ARCANO {}", "ARCANE {}", index + 1),
            (None, Some(index)) => trf!("FRAGMENTO {}", "SHARD {}", index + 1),
            (None, None) => slot_label(self.selected),
        }
    }

    /// Put an arcane at its max rank in the arcane slot being edited, then move to the other
    /// slot when it is empty.
    pub(super) fn put_arcane(&mut self, unique: String, max_rank: u8, cx: &mut Context<Self>) {
        let Some(index) = self.arcane_slot else {
            return;
        };
        if self
            .build
            .as_ref()
            .is_some_and(|build| usize::from(index) >= build.category.arcane_slots())
        {
            return;
        }
        self.picker.feedback = None;
        self.edit(cx, |build| {
            build.arcanes[usize::from(index)] = Some(Slotted {
                unique,
                rank: max_rank,
            });
        });
        if let Some(build) = self.build.as_ref() {
            let count = build.category.arcane_slots();
            let start = usize::from(index);
            for step in 1..count {
                let place = (start + step) % count;
                if build.arcanes[place].is_none() {
                    self.arcane_slot = Some(place as u8);
                    break;
                }
            }
        }
        cx.notify();
    }

    /// Put a mod at its max rank in the selected slot, then advance to the next empty slot.
    pub(super) fn place_mod(&mut self, unique: String, max_rank: u8, cx: &mut Context<Self>) {
        let slot = self.selected;
        self.picker.feedback = None;
        self.put(unique, max_rank, cx);
        if let Some(build) = self.build.as_ref() {
            let slots: Vec<SlotId> = build.slots().collect();
            if let Some(position) = slots.iter().position(|candidate| *candidate == slot) {
                let next = (1..slots.len())
                    .map(|step| slots[(position + step) % slots.len()])
                    .find(|candidate| build.slot(*candidate).is_none());
                if let Some(next) = next {
                    self.selected = next;
                }
            }
        }
        cx.notify();
    }

    /// Arcanes for the library: those for this build, filtered by the search and ownership.
    fn arcane_candidates<'a>(
        &self,
        data: &'a BuildData,
        build: &Build,
        query: &str,
    ) -> Vec<&'a ArcaneDef> {
        let query = query.trim();
        let equipped: HashSet<&str> = build
            .arcanes
            .iter()
            .flatten()
            .map(|slotted| slotted.unique.as_str())
            .collect();
        let arcanes: Vec<&ArcaneDef> = data
            .arcanes
            .iter()
            .filter(|arcane| compat::arcane_fits(arcane, build, data))
            .filter(|arcane| !equipped.contains(arcane.unique.as_str()))
            .filter(|arcane| !self.owned_only || self.owned.contains(&arcane.name))
            .filter(|arcane| {
                let lines = arcane
                    .ranks
                    .last()
                    .map_or(&[][..], |rank| rank.text.as_slice());
                text_matches(&arcane.name, &arcane.unique, lines, query)
            })
            .collect();
        let sort = self.picker.sort.for_arcanes();
        let mut ranked: Vec<RankedArcane> = arcanes
            .into_iter()
            .map(|arcane| RankedArcane {
                arcane,
                name: shown_name(&arcane.unique, &arcane.name).to_lowercase(),
                rarity: rarity_order(&arcane.rarity),
                computed: computes(arcane),
            })
            .collect();
        match sort {
            SortBy::Rarity => ranked.sort_by(|a, b| {
                a.rarity
                    .cmp(&b.rarity)
                    .then_with(|| a.name.cmp(&b.name))
                    .then_with(|| b.computed.cmp(&a.computed))
            }),
            _ => ranked.sort_by(|a, b| {
                a.name
                    .cmp(&b.name)
                    .then_with(|| b.computed.cmp(&a.computed))
            }),
        }
        ranked.into_iter().map(|ranked| ranked.arcane).collect()
    }

    /// Mods that fit the selected slot on this build and item, before filters. The item is
    /// resolved once instead of looking it up for every mod.
    fn fitting_mods<'a>(&self, data: &'a BuildData, build: &Build) -> Vec<&'a ModDef> {
        let Some(target) = compat::Target::of(build, data) else {
            return Vec::new();
        };
        data.mods
            .iter()
            .filter(|module| target.fits(module, self.selected))
            .collect()
    }

    /// The library: what fits the selected slot, as cards to drag or click. Dropping a slotted
    /// mod here takes it off. Returns the panel and its cards, which the caller puts in a
    /// scroller when the window is wide.
    pub(super) fn library_panel(
        &self,
        data: &BuildData,
        build: &Build,
        library_width: f32,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>, Div) {
        let query = self.mod_search.read(cx).text().to_owned();
        let query = query.trim().to_owned();
        let arcane_mode = self
            .arcane_slot
            .is_some_and(|index| usize::from(index) < build.category.arcane_slots());
        let shard_mode = !arcane_mode
            && self
                .shard_slot
                .is_some_and(|index| usize::from(index) < build.category.shard_sockets());
        let slot = self.selected;
        let polarity = calc::polarity_at(build, data, slot);
        let sort = self.picker.sort;
        let shown_sort = if arcane_mode {
            sort.for_arcanes()
        } else {
            sort
        };

        // Mods: fitting the slot, without the variant families already equipped elsewhere.
        let fitting = if arcane_mode || shard_mode {
            Vec::new()
        } else {
            self.fitting_mods(data, build)
        };
        let type_filter = type_filter(&fitting, build.category, slot);
        let selected_kind = self
            .picker
            .kind
            .as_deref()
            .filter(|key| type_filter.options.iter().any(|(option, _)| option == key));
        let equipped_mods = equipped_families(build, data, Some(slot));
        let available: Vec<&ModDef> = fitting
            .iter()
            .copied()
            .filter(|module| !equipped_mods.contains(&variant_family(&module.name)))
            .collect();
        let candidates: Vec<&ModDef> = available
            .iter()
            .copied()
            .filter(|module| !self.owned_only || self.owned.contains(&module.name))
            .filter(|module| {
                self.picker
                    .polarity
                    .is_none_or(|chosen| module.polarity == Some(chosen))
            })
            .filter(|module| type_filter.matches(module, selected_kind))
            .filter(|module| {
                let lines = module
                    .ranks
                    .last()
                    .map_or(&[][..], |rank| rank.text.as_slice());
                text_matches(&module.name, &module.unique, lines, &query)
            })
            .collect();
        let mut ranked: Vec<RankedMod> = candidates
            .into_iter()
            .map(|module| RankedMod {
                name: shown_name(&module.unique, &module.name).to_lowercase(),
                drain: mod_sort_drain(module, slot, polarity),
                rarity: rarity_order(&module.rarity),
                module,
            })
            .collect();
        match sort {
            SortBy::Name => ranked.sort_by(|a, b| a.name.cmp(&b.name)),
            SortBy::Drain => {
                ranked.sort_by(|a, b| a.drain.cmp(&b.drain).then_with(|| a.name.cmp(&b.name)))
            }
            SortBy::Rarity => {
                ranked.sort_by(|a, b| a.rarity.cmp(&b.rarity).then_with(|| a.name.cmp(&b.name)))
            }
        }
        let candidates: Vec<&ModDef> = ranked.into_iter().map(|ranked| ranked.module).collect();

        // Arcanes: for this item's category.
        let arcane_fitting: Vec<&ArcaneDef> = if arcane_mode {
            data.arcanes
                .iter()
                .filter(|arcane| compat::arcane_fits(arcane, build, data))
                .collect()
        } else {
            Vec::new()
        };
        let equipped_arcanes: HashSet<&str> = build
            .arcanes
            .iter()
            .flatten()
            .map(|slotted| slotted.unique.as_str())
            .collect();
        let arcanes = if arcane_mode {
            self.arcane_candidates(data, build, &query)
        } else {
            Vec::new()
        };

        let total = if arcane_mode {
            arcanes.len()
        } else {
            candidates.len()
        };
        let empty_note: Option<String> = if shard_mode || total > 0 {
            None
        } else if arcane_mode {
            let available_count = arcane_fitting
                .iter()
                .filter(|arcane| !equipped_arcanes.contains(arcane.unique.as_str()))
                .count();
            let matching_without_owned = arcane_fitting
                .iter()
                .filter(|arcane| !equipped_arcanes.contains(arcane.unique.as_str()))
                .filter(|arcane| {
                    let lines = arcane
                        .ranks
                        .last()
                        .map_or(&[][..], |rank| rank.text.as_slice());
                    text_matches(&arcane.name, &arcane.unique, lines, &query)
                })
                .count();
            Some(if arcane_fitting.is_empty() {
                tr!(
                    "No hay arcanos para este objeto.",
                    "No arcanes are available for this item."
                )
                .to_string()
            } else if available_count == 0 {
                tr!(
                    "Todos los arcanos que encajan ya están equipados.",
                    "Every arcane that fits is already equipped."
                )
                .to_string()
            } else if self.owned_only && !self.owned.is_empty() && matching_without_owned > 0 {
                tr!(
                        "Ninguno de los arcanos que coinciden está en tu inventario; desactiva SOLO LOS QUE TENGO.",
                        "None of the matching arcanes is in your inventory; turn off ONLY OWNED."
                    )
                    .to_string()
            } else if !query.is_empty() {
                trf!(
                    "Ningún arcano coincide con «{}».",
                    "No arcane matches \"{}\".",
                    query
                )
            } else {
                tr!(
                    "Ningún arcano coincide con los filtros.",
                    "No arcane matches the filters."
                )
                .to_string()
            })
        } else {
            let matching_without_owned = available
                .iter()
                .filter(|module| {
                    self.picker
                        .polarity
                        .is_none_or(|chosen| module.polarity == Some(chosen))
                        && type_filter.matches(module, selected_kind)
                })
                .filter(|module| {
                    let lines = module
                        .ranks
                        .last()
                        .map_or(&[][..], |rank| rank.text.as_slice());
                    text_matches(&module.name, &module.unique, lines, &query)
                })
                .count();
            Some(if fitting.is_empty() {
                trf!(
                    "No hay mods que encajen en {} para este objeto.",
                    "No mods fit {} on this item.",
                    self.target_label()
                )
            } else if available.is_empty() {
                tr!(
                    "Todos los mods que encajan ya están equipados.",
                    "Every mod that fits is already equipped."
                )
                .to_string()
            } else if self.owned_only && !self.owned.is_empty() && matching_without_owned > 0 {
                tr!(
                        "Ninguno de los mods que coinciden está en tu inventario; desactiva SOLO LOS QUE TENGO.",
                        "None of the matching mods is in your inventory; turn off ONLY OWNED."
                    )
                    .to_string()
            } else if !query.is_empty() {
                trf!(
                    "Ningún mod coincide con «{}».",
                    "No mod matches \"{}\".",
                    query
                )
            } else {
                tr!(
                    "Ningún mod coincide con los filtros.",
                    "No mod matches the filters."
                )
                .to_string()
            })
        };

        // Two across at the least, in whatever width the library has.
        let library_card = ((library_width - 22. - 10.) / 2.).clamp(118., 150.);
        let mut library = div().flex().flex_wrap().gap(px(10.));
        for arcane in arcanes.iter().copied().take(LIST) {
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
        for module in candidates.iter().copied().take(LIST) {
            let unique = module.unique.clone();
            let max = module.max_rank;
            let bonus = mod_bonus(module, slot);
            let cost = mod_cost_label(module, slot, polarity);
            let relation = polarity_match(module.polarity, polarity);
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
                            v.place_mod(unique.clone(), max, cx);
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
                            relation,
                            bonus,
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
        let cards = if shard_mode {
            div().flex().flex_col().gap(px(10.)).child(prose(tr!(
                "Los fragmentos se eligen en los controles del tablero.",
                "Shards are chosen in the board controls."
            )))
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(library)
                .when_some(empty_note, |column, note| column.child(prose(note)))
                .when(total > LIST, |column| {
                    column.child(prose(trf!(
                        "Se muestran {LIST} de {total}. Escribe para acotar.",
                        "Showing {LIST} of {total}. Type to narrow down."
                    )))
                })
        };

        // Filters: search, ownership, polarity tiles for mods, type chips for weapons, and sort.
        let mut filters = div().flex().flex_col().gap(px(8.));
        if !arcane_mode && !shard_mode {
            let chosen = self.picker.polarity;
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .child(
                    register(tr!("POLARIDAD", "POLARITY"), 8., palette().platinum_deep).mr(px(2.)),
                )
                .child(
                    chip("filter-polarity-all", tr!("TODAS", "ANY"), chosen.is_none()).on_click(
                        cx.listener(|v, _, _, cx| {
                            v.picker.polarity = None;
                            cx.notify()
                        }),
                    ),
                );
            for option in POLARITIES {
                let on = chosen == Some(option);
                row = row.child(
                    div()
                        .id(SharedString::from(format!(
                            "filter-polarity-{}",
                            polarity_name(option)
                        )))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.))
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
                        .child(self.polarity_icon(Some(option), 18., false))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.picker.polarity = if v.picker.polarity == Some(option) {
                                None
                            } else {
                                Some(option)
                            };
                            cx.notify()
                        })),
                );
            }
            filters = filters.child(row);
        }
        if !shard_mode && type_filter.options.len() > 1 {
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(register(tr!("TIPO", "TYPE"), 8., palette().platinum_deep).mr(px(2.)))
                .child(
                    chip(
                        "filter-type-all",
                        tr!("TODOS", "ALL"),
                        selected_kind.is_none(),
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.picker.kind = None;
                        cx.notify()
                    })),
                );
            for (key, label) in &type_filter.options {
                let on = selected_kind == Some(key.as_str());
                let key = key.clone();
                row = row.child(
                    chip(
                        SharedString::from(format!("filter-type-{key}")),
                        label.clone(),
                        on,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.picker.kind = if v.picker.kind.as_deref() == Some(key.as_str()) {
                            None
                        } else {
                            Some(key.clone())
                        };
                        cx.notify()
                    })),
                );
            }
            filters = filters.child(row);
        }
        if !shard_mode {
            let mut sort_row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(register(tr!("ORDEN", "ORDER"), 8., palette().platinum_deep).mr(px(2.)));
            for (option, id, label) in [
                (SortBy::Name, "name", tr!("NOMBRE", "NAME")),
                (SortBy::Drain, "drain", tr!("DRENAJE", "DRAIN")),
                (SortBy::Rarity, "rarity", tr!("RAREZA", "RARITY")),
            ]
            .into_iter()
            .filter(|(option, _, _)| !arcane_mode || *option != SortBy::Drain)
            {
                sort_row = sort_row.child(
                    chip(
                        SharedString::from(format!("sort-{id}")),
                        label,
                        shown_sort == option,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.picker.sort = option;
                        cx.notify()
                    })),
                );
            }
            filters = filters.child(sort_row);
        }

        let header_label = if shard_mode {
            trf!("BIBLIOTECA · {}", "LIBRARY · {}", self.target_label())
        } else {
            trf!(
                "BIBLIOTECA · {} · {total}",
                "LIBRARY · {} · {total}",
                self.target_label()
            )
        };
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(register(header_label, 9., palette().gold))
            .when(!arcane_mode && !shard_mode, |row| {
                row.child(self.polarity_icon(polarity, 14., false))
            })
            .when(!self.owned.is_empty() && !shard_mode, |row| {
                row.child(
                    chip(
                        "owned-only",
                        tr!("SOLO LOS QUE TENGO", "ONLY OWNED"),
                        owned_only,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.owned_only = !owned_only;
                        cx.notify()
                    })),
                )
            });

        let mut panel = div()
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
            .on_drag_move::<Dragged>(cx.listener(Self::drag_moved))
            .drag_over::<Dragged>(|style, dragged, _, _| {
                if dragged.from.is_some() {
                    style.border_color(rgb(palette().oxblood))
                } else {
                    style
                }
            })
            .on_drop(cx.listener(|v, dragged: &Dragged, _, cx| {
                v.picker.dragging = None;
                if let Some(source) = dragged.from {
                    v.picker.feedback = None;
                    v.edit(cx, |build| {
                        if let Some(place) = Self::slot_mut(build, source) {
                            *place = None;
                        }
                    });
                }
            }))
            .child(header);
        if !shard_mode {
            panel = panel
                .child(
                    div()
                        .w(px((library_width - 22.).min(420.)))
                        .max_w_full()
                        .child(self.mod_search.clone()),
                )
                .child(filters);
        }

        (panel, cards)
    }
}
