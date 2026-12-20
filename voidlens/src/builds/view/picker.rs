use super::card::computes;
use super::*;

impl BuildsView {
    /// What the library is filling: a mod slot, or an arcane slot. An id that does not change
    /// with the language.
    pub(super) fn target_id(&self) -> String {
        match self.arcane_slot {
            Some(index) => format!("ARCANO {}", index + 1),
            None => slot_id(self.selected),
        }
    }

    /// What the library is filling: a mod slot, or an arcane slot.
    pub(super) fn target_label(&self) -> String {
        match self.arcane_slot {
            Some(index) => trf!("ARCANO {}", "ARCANE {}", index + 1),
            None => slot_label(self.selected),
        }
    }

    /// Put an arcane at its max rank in the arcane slot being edited, then move to the other
    /// slot when it is empty.
    pub(super) fn put_arcane(&mut self, unique: String, max_rank: u8, cx: &mut Context<Self>) {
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
    pub(super) fn arcane_candidates<'a>(
        &self,
        data: &'a BuildData,
        query: &str,
    ) -> Vec<&'a ArcaneDef> {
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

    /// Mods that fit the selected slot on this frame, filtered by the search.
    pub(super) fn candidates<'a>(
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
            .filter(|module| {
                self.build.as_ref().is_some_and(|build| {
                    crate::builds::compat::fits(module, self.selected, build, data)
                })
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

    /// The library: what fits the selected slot, as cards to drag or click. Dropping a slotted
    /// mod here takes it off. Returns the panel and its cards, which the caller puts in a
    /// scroller when the window is wide.
    pub(super) fn library_panel(
        &self,
        data: &BuildData,
        build: &Build,
        frame: &FrameDef,
        library_width: f32,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>, Div) {
        let mod_query = self.mod_search.read(cx).text().to_owned();
        let arcane_candidates = self
            .arcane_slot
            .map(|_| self.arcane_candidates(data, &mod_query));
        let candidates = if arcane_candidates.is_some() {
            Vec::new()
        } else {
            self.candidates(data, &frame.name, &mod_query)
        };
        let total = arcane_candidates
            .as_ref()
            .map_or(candidates.len(), Vec::len);
        let polarity = calc::slot_polarity(build, frame, self.selected);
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

        (library, cards)
    }
}
