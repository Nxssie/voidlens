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
            let community = overframe::community(&dir, &name);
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
                Some(Err(error)) => Some(community_error_text(error)),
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
                .when_some(failed, |panel, error| panel.child(prose(error)));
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
        let short = (free > 0 && spent).then(|| free_slots_note(free));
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
            .when_some(proposal.aura_reason.as_ref(), |panel, reason| {
                let module = shown_name(&reason.module, &reason.name);
                let why = match reason.why {
                    AuraWhy::Weapon(kind) => kind.reason(),
                    AuraWhy::CorrosiveProjection => tr!(
                        "reduce la armadura enemiga para todo tu arsenal",
                        "reduces enemy armor for your whole arsenal"
                    ),
                };
                panel.child(prose(trf!("Aura · {module}: {why}", "Aura · {module}: {why}")))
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

/// The note about free slots with no capacity, worded for one or many in both languages.
fn free_slots_note(free: usize) -> String {
    if free == 1 {
        trf!(
            "Queda {free} ranura libre sin capacidad para más: con forma que coincida con estos mods cabrían más.",
            "{free} free slot remains with no capacity for more: Forma matching these mods would fit more."
        )
    } else {
        trf!(
            "Quedan {free} ranuras libres sin capacidad para más: con forma que coincida con estos mods cabrían más.",
            "{free} free slots remain with no capacity for more: Forma matching these mods would fit more."
        )
    }
}

/// A community read failure worded in the app's language.
fn community_error_text(error: &CommunityError) -> String {
    match error {
        CommunityError::NoBuilds(frame) => trf!(
            "Overframe no tiene builds de {}",
            "Overframe has no builds for {}",
            crate::names::item(frame)
        ),
        CommunityError::Other(detail) => trf!(
            "Sin datos de Overframe: {detail}",
            "No Overframe data: {detail}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::free_slots_note;
    use crate::i18n::{self, Lang};

    #[test]
    fn free_slots_note_agrees_with_the_count_in_both_languages() {
        i18n::apply(Lang::Es);
        assert!(free_slots_note(1).starts_with("Queda 1 ranura libre"));
        assert!(free_slots_note(2).starts_with("Quedan 2 ranuras libres"));
        i18n::apply(Lang::En);
        assert!(free_slots_note(1).starts_with("1 free slot remains"));
        assert!(free_slots_note(2).starts_with("2 free slots remain"));
    }
}
