use super::card::*;
use super::*;

/// Whether a mod of this kind may sit in `slot`, as the game allows it.
fn accepts(slot: SlotId, aura: bool, exilus: bool) -> bool {
    match slot {
        SlotId::Aura => aura,
        SlotId::Exilus => exilus,
        SlotId::Stance => false,
        SlotId::General(_) => !aura,
    }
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
    pub(super) fn slot_card(
        &self,
        data: &BuildData,
        build: &Build,
        frame: &FrameDef,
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
            SlotId::Stance => build.forma_stance.is_some(),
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

    /// An arcane slot on the board: the arcane's face, or the slot's name when empty.
    pub(super) fn arcane_card(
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
    pub(super) fn shard_row(&self, build: &Build, width: f32, cx: &mut Context<Self>) -> Div {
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
    pub(super) fn shard_controls(&self, index: u8, cx: &mut Context<Self>) -> Div {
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

    /// The board's mod grid, laid out as the arsenal does: aura on the left and exilus on the
    /// right above the general slots, the capacity between them when four columns leave it room,
    /// on its own line above them when two do not; the arcanes and shards under them. Returns the
    /// grid and its width.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_grid(
        &self,
        data: &BuildData,
        build: &Build,
        frame: &FrameDef,
        capacity: Option<&calc::Capacity>,
        card: f32,
        columns: usize,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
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
        let aura = self.slot_card(data, build, frame, capacity, SlotId::Aura, card, cx);
        let exilus = self.slot_card(data, build, frame, capacity, SlotId::Exilus, card, cx);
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
                    data,
                    build,
                    frame,
                    capacity,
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
                .child(self.arcane_card(data, build, 0, arcane_width, cx))
                .child(self.arcane_card(data, build, 1, arcane_width, cx)),
        );
        grid = grid.child(self.shard_row(build, grid_width, cx));

        (grid, grid_width)
    }
}
