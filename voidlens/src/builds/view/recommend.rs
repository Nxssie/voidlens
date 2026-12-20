use super::*;

use crate::builds::recommend as overframe;

impl BuildsView {
    /// Read the open frame's community builds (cache, else Overframe) and the classes of the
    /// weapons it is carried with, off the window's thread, then propose.
    fn recommend(&mut self, cx: &mut Context<Self>) {
        let (Some(build), Some(data)) = (self.build.as_ref(), self.data.as_ref()) else {
            return;
        };
        if build.category.is_weapon() {
            self.proposal = None;
            self.proposal_id = None;
            return;
        }
        let Some(frame) = data.frame(&build.item) else {
            return;
        };
        let unique = build.item.clone();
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
            let community = overframe::community(&dir, &name).map_err(|error| error.to_string());
            (community, overframe::weapon_kinds(&dir, &weapons))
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
        if build.category.is_weapon() {
            self.proposal = None;
            self.proposal_id = None;
            return;
        }
        let Some(Ok(community)) = self.community.get(&build.item) else {
            self.proposal = None;
            self.proposal_id = None;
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
            .get(&build.item)
            .into_iter()
            .flatten()
            .filter_map(|path| self.kinds.get(path).copied())
            .collect();
        let owned = &self.owned;
        let only_owned = !self.aim_any && !owned.is_empty();
        let usable = |module: &ModDef| !only_owned || owned.contains(&module.name);
        self.proposal = Some(overframe::complete(data, build, &target, &usable, &weapons));
        self.proposal_id = self.build_id;
    }

    /// The recommendation: a button until asked, then the target, what it would add and the
    /// result, to apply or dismiss.
    pub(super) fn recommend_panel(
        &self,
        data: &BuildData,
        build: &Build,
        cx: &mut Context<Self>,
    ) -> Div {
        if build.category.is_weapon() {
            return div();
        }
        let panel = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .bg(rgb(palette().well))
            .border_1()
            .border_color(rgb(palette().rule));
        if self.asking.as_deref() == Some(build.item.as_str()) {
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
            let failed = match self.community.get(&build.item) {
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
        let community = match self.community.get(&build.item) {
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
                let slotted = proposal.build.slot(*slot)?;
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
                                    if v.proposal_id == v.build_id
                                        && let Some(proposal) = v.proposal.take()
                                    {
                                        let mut next = proposal.build;
                                        if let Some(current) = v.build.as_ref() {
                                            next.name = current.name.clone();
                                        }
                                        v.build = Some(next);
                                        v.proposal_id = None;
                                        v.commit(cx);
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
                                v.proposal_id = None;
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
}
