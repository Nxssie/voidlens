use super::card::*;
use super::picker::{DropError, Feedback};
use super::*;
use crate::builds::{Category, compat};

/// Whether `unique` may be dropped on `slot`, and why not when it may not. Mirrors the issue
/// rules in `calc`: a mod for another item says that, one for this item in the wrong slot says
/// that, a duplicate (or variant of an equipped mod) says that, and a swap whose displaced mod
/// cannot return to the source slot is refused too.
fn drop_verdict(
    data: &BuildData,
    build: &Build,
    slot: SlotId,
    unique: &str,
    from: Option<SlotId>,
) -> Result<(), DropError> {
    let Some(module) = data.module(unique) else {
        return Err(DropError::WrongSlot);
    };
    let for_item = match build.category {
        Category::Warframe => data
            .frame(&build.item)
            .is_some_and(|frame| compat::fits_frame(module, frame)),
        _ => data.weapon(&build.item).is_some_and(|weapon| {
            compat::fits_weapon(module, weapon)
                || (module.kind.eq_ignore_ascii_case("Stance Mod")
                    && compat::fits(module, SlotId::Stance, build, data))
        }),
    };
    if !for_item {
        return Err(DropError::NotForItem);
    }
    if !compat::fits(module, slot, build, data) {
        return Err(DropError::WrongSlot);
    }
    let family = variant_family(&module.name);
    for other in build.slots() {
        if Some(other) == from || other == slot {
            continue;
        }
        if let Some(other_module) = build
            .slot(other)
            .and_then(|slotted| data.module(&slotted.unique))
            && variant_family(&other_module.name) == family
        {
            return Err(DropError::Duplicate);
        }
    }
    if let Some(source) = from
        && source != slot
        && let Some(displaced_module) = build
            .slot(slot)
            .and_then(|slotted| data.module(&slotted.unique))
    {
        if !compat::fits(displaced_module, source, build, data) {
            return Err(DropError::SwapBlocked);
        }
        let displaced_family = variant_family(&displaced_module.name);
        for other in build.slots() {
            if other == source || other == slot {
                continue;
            }
            if let Some(other_module) = build
                .slot(other)
                .and_then(|slotted| data.module(&slotted.unique))
                && variant_family(&other_module.name) == displaced_family
            {
                return Err(DropError::Duplicate);
            }
        }
    }
    Ok(())
}

/// A shard's few-letter face for its socket: `+15% FUE`, `+225 SAL`, or its colour.
fn shard_short(shard: &shard_table::Shard, tauforged: bool) -> String {
    use crate::builds::Stat;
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

impl BuildsView {
    /// Note the mod being dragged, so the board can light the slots that take it and dim the
    /// rest.
    pub(super) fn drag_moved(
        &mut self,
        event: &DragMoveEvent<Dragged>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dragged) = event.dragged_item().downcast_ref::<Dragged>() else {
            return;
        };
        if self.picker.set_dragging(&dragged.unique, dragged.from) {
            self.picker.feedback = None;
            cx.notify();
        }
    }

    /// Drop `dragged` on `target`: from the library it replaces what is there; from another slot
    /// the two swap, unless what is displaced cannot go back where the dragged one came from.
    fn drop_on(&mut self, target: SlotId, dragged: &Dragged, cx: &mut Context<Self>) {
        self.picker.dragging = None;
        if dragged.from == Some(target) {
            cx.notify();
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(build) = self.build.as_ref() else {
            return;
        };
        if let Err(error) = drop_verdict(&data, build, target, &dragged.unique, dragged.from) {
            self.picker.feedback = Some(Feedback {
                error,
                item: build.item.clone(),
            });
            cx.notify();
            return;
        }
        let incoming = Slotted {
            unique: dragged.unique.clone(),
            rank: dragged.rank,
        };
        let from = dragged.from;
        self.edit(cx, |build| {
            let displaced = Self::slot_mut(build, target).and_then(Option::take);
            if let Some(source) = from
                && let Some(place) = Self::slot_mut(build, source)
            {
                *place = displaced;
            }
            if let Some(place) = Self::slot_mut(build, target) {
                *place = Some(incoming);
            }
        });
        self.selected = target;
        self.arcane_slot = None;
        self.shard_slot = None;
        self.picker.feedback = None;
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn slot_card(
        &self,
        data: &BuildData,
        build: &Build,
        capacity: Option<&calc::Capacity>,
        slot: SlotId,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected =
            self.selected == slot && self.arcane_slot.is_none() && self.shard_slot.is_none();
        let polarity = calc::polarity_at(build, data, slot);
        let forma = match slot {
            SlotId::Aura => build.forma_aura.is_some(),
            SlotId::Exilus => build.forma_exilus.is_some(),
            SlotId::Stance => build.forma_stance.is_some(),
            SlotId::General(index) => build.forma_general[index as usize].is_some(),
        };
        let slotted = build.slot(slot).cloned();
        let module = slotted
            .as_ref()
            .and_then(|slotted| data.module(&slotted.unique));
        let bonus_slot = (slot == SlotId::Aura && build.category.has_aura())
            || (slot == SlotId::Stance && build.category.has_stance());
        let bonus = bonus_slot && module.is_some_and(|module| module.base_drain < 0);
        let cost = capacity
            .and_then(|capacity| {
                capacity
                    .per_slot
                    .iter()
                    .find(|(id, _)| *id == slot)
                    .map(|(_, cost)| *cost)
            })
            .unwrap_or(0);
        let cost = match cost {
            0 => String::new(),
            cost if bonus => format!("+{}", cost.abs()),
            cost => cost.to_string(),
        };
        let inner = match (&slotted, module) {
            (Some(slotted), Some(module)) => {
                let relation = polarity_match(module.polarity, polarity);
                face(
                    module,
                    slotted.rank,
                    self.polarity_icon(polarity, 14., !self.compact),
                    cost,
                    relation,
                    bonus,
                    width,
                    self.art(module.image.as_deref()),
                    self.compact,
                )
            }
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
        // While a mod is dragged, a slot that takes it lights up and the rest dim.
        let active = cx.has_active_drag();
        let dragging = self.picker.dragging.as_ref().filter(|_| active);
        let verdict = dragging.and_then(|drag| {
            if drag.from == Some(slot) {
                None
            } else {
                Some(drop_verdict(data, build, slot, &drag.unique, drag.from))
            }
        });
        let dim = matches!(verdict, Some(Err(_)));
        let accepts_drag = matches!(verdict, Some(Ok(())));
        let data_arc = self.data.clone();
        let build_for_drag = build.clone();
        let id = SharedString::from(format!("build-slot-{}", slot_id(slot)));
        let mut card = div()
            .id(id)
            .flex_none()
            .p(px(2.))
            .border_1()
            .border_color(rgb(if selected || accepts_drag {
                palette().gold
            } else {
                palette().touchstone
            }))
            .when(selected || accepts_drag, |card| {
                card.bg(rgb(palette().raised))
            })
            .when(dim, |card| card.opacity(0.45))
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| {
                v.picker.feedback = None;
                v.picker.dragging = None;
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
                if dragged.from == Some(slot) {
                    return style;
                }
                let fits = data_arc.as_ref().is_some_and(|data| {
                    drop_verdict(data, &build_for_drag, slot, &dragged.unique, dragged.from).is_ok()
                });
                if fits {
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

    /// An arcane slot on the board: the arcane's face, or the slot's name when empty.
    pub(super) fn arcane_card(
        &self,
        data: &BuildData,
        build: &Build,
        index: u8,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.arcane_slot == Some(index) && self.shard_slot.is_none();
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
        let mod_dragging = self.picker.dragging.is_some() && cx.has_active_drag();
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
            .when(selected, |card| card.bg(rgb(palette().raised)))
            .when(mod_dragging, |card| card.opacity(0.45))
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| {
                v.picker.feedback = None;
                v.picker.dragging = None;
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

    /// The Archon shard sockets (warframes only), each its colour and what it adds, small.
    pub(super) fn shard_row(&self, build: &Build, width: f32, cx: &mut Context<Self>) -> Div {
        let count = build.category.shard_sockets();
        if count == 0 {
            return div();
        }
        let count_u8 = count as u8;
        let socket = ((width - (count as f32 - 1.) * 8.) / count as f32).clamp(48., 110.);
        let mod_dragging = self.picker.dragging.is_some() && cx.has_active_drag();
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .when(mod_dragging, |row| row.opacity(0.45));
        for index in 0..count_u8 {
            let parsed = build.shards[usize::from(index)]
                .as_deref()
                .and_then(shard_table::parse);
            let selected = self.shard_slot == Some(index) && self.arcane_slot.is_none();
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
                        v.picker.feedback = None;
                        v.picker.dragging = None;
                        if let Some((_, tauforged)) = v
                            .build
                            .as_ref()
                            .and_then(|build| build.shards[usize::from(index)].as_deref())
                            .and_then(shard_table::parse)
                        {
                            v.tauforged = tauforged;
                        }
                        v.shard_slot = Some(index);
                        v.arcane_slot = None;
                        cx.notify()
                    })),
            );
        }
        row
    }

    /// The selected shard socket's picker: every shard by colour, tauforged or not.
    pub(super) fn shard_controls(&self, index: u8, cx: &mut Context<Self>) -> Div {
        let place = usize::from(index);
        let current = self
            .build
            .as_ref()
            .and_then(|build| build.shards[place].as_deref())
            .and_then(shard_table::parse);
        // An equipped shard dictates the toggle; the remembered choice only seeds empty sockets.
        let tauforged = current.map_or(self.tauforged, |(_, tauforged)| tauforged);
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
                                let next = !tauforged;
                                v.tauforged = next;
                                // Flip the equipped shard from its own state, not the remembered one.
                                v.edit(cx, |build| {
                                    if let Some((shard, current)) =
                                        build.shards[place].as_deref().and_then(shard_table::parse)
                                    {
                                        build.shards[place] =
                                            Some(shard_table::path(shard, !current));
                                    }
                                });
                            })),
                    )
                    .when(current.is_some(), |row| {
                        row.child(stamp("remove-shard", tr!("Quitar", "Remove")).on_click(
                            cx.listener(move |v, _, _, cx| {
                                if let Some((_, tauforged)) = v
                                    .build
                                    .as_ref()
                                    .and_then(|build| build.shards[place].as_deref())
                                    .and_then(shard_table::parse)
                                {
                                    v.tauforged = tauforged;
                                }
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
                        let tauforged = v
                            .build
                            .as_ref()
                            .and_then(|build| build.shards[place].as_deref())
                            .and_then(shard_table::parse)
                            .map_or(v.tauforged, |(_, tauforged)| tauforged);
                        v.tauforged = tauforged;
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
    pub(super) fn arcane_controls(
        &self,
        data: &BuildData,
        index: u8,
        cx: &mut Context<Self>,
    ) -> Div {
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

    pub(super) fn slot_controls(&self, data: &BuildData, cx: &mut Context<Self>) -> Div {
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
            SlotId::Stance => build.forma_stance,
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

    /// The board's mod grid for any category: the special slots the category has (aura and
    /// exilus on a warframe, stance and exilus on a melee, exilus on a gun) above the general
    /// slots, the capacity beside them when four columns leave it room, on its own line when two
    /// do not; the arcanes the category has, and Archon shard sockets on a warframe, under them.
    /// Returns the grid and its width.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_grid(
        &self,
        data: &BuildData,
        build: &Build,
        capacity: Option<&calc::Capacity>,
        card: f32,
        columns: usize,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>, f32) {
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
        let specials = build.category.special_slots();
        let mut grid = div().flex().flex_col().gap(px(10.));
        if columns == 4 && specials.len() == 2 {
            grid = grid.child(
                div()
                    .w(px(grid_width))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(self.slot_card(data, build, capacity, specials[0], card, cx))
                    .children(capacity_figure)
                    .child(self.slot_card(data, build, capacity, specials[1], card, cx)),
            );
        } else if columns == 4 && specials.len() == 1 {
            grid = grid.child(
                div()
                    .w(px(grid_width))
                    .flex()
                    .items_center()
                    .justify_between()
                    .children(capacity_figure)
                    .child(self.slot_card(data, build, capacity, specials[0], card, cx)),
            );
        } else {
            grid = grid.children(capacity_figure);
            if !specials.is_empty() {
                let mut line = div().flex().gap(px(10.));
                for slot in specials {
                    line = line.child(self.slot_card(data, build, capacity, *slot, card, cx));
                }
                grid = grid.child(line);
            }
        }
        let general: Vec<SlotId> = build
            .slots()
            .filter(|slot| matches!(slot, SlotId::General(_)))
            .collect();
        for row in general.chunks(columns) {
            let mut line = div().flex().gap(px(10.));
            for slot in row {
                line = line.child(self.slot_card(data, build, capacity, *slot, card, cx));
            }
            grid = grid.child(line);
        }
        // The arcanes under the mods: two across on a warframe, one across on a weapon.
        let arcane_count = build.category.arcane_slots();
        if arcane_count > 0 {
            let arcane_width = if arcane_count == 1 {
                grid_width
            } else {
                (grid_width - 10. - 12.) / arcane_count as f32
            };
            let mut row = div().flex().gap(px(10.));
            for index in 0..arcane_count as u8 {
                row = row.child(self.arcane_card(data, build, index, arcane_width, cx));
            }
            grid = grid.child(row);
        }
        if build.category.shard_sockets() > 0 {
            grid = grid.child(self.shard_row(build, grid_width, cx));
        }
        if let Some(feedback) = self
            .picker
            .feedback
            .as_ref()
            .filter(|feedback| feedback.item == build.item)
        {
            grid = grid.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .bg(rgb(palette().well))
                    .border_1()
                    .border_color(rgb(palette().oxblood))
                    .child(register(feedback.error.text(), 9., palette().oxblood)),
            );
        }
        let grid = grid
            .id("build-grid")
            .on_drag_move::<Dragged>(cx.listener(Self::drag_moved));
        (grid, grid_width)
    }
}
