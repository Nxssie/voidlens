use super::*;

/// Whether a build has no mod, forma or reactor in it: what opening a frame alone leaves.
fn is_blank(build: &Build) -> bool {
    *build
        == Build {
            item: build.item.clone(),
            ..Build::default()
        }
}

impl BuildsView {
    /// A game config as the editor's build: forma the frame already has innately is no forma.
    fn imported(&self, config: &GameConfig) -> Build {
        let mut build = config.build.clone();
        if let Some(frame) = self.data.as_ref().and_then(|data| data.frame(&build.item)) {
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
    pub(super) fn game_configs(&self, frame: &str, cx: &mut Context<Self>) -> Option<Div> {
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
    pub(super) fn shortcuts(&self, data: &BuildData, cx: &mut Context<Self>) -> Option<Div> {
        let equipped = self.equipped_config().and_then(|config| {
            let frame = data.frame(&config.build.item)?;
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
        let current = self.build.as_ref().map(|build| build.item.as_str());
        let mut builds = self
            .saved
            .builds
            .values()
            .filter(|build| Some(build.item.as_str()) == current || !is_blank(build))
            .filter_map(|build| Some((build, data.frame(&build.item)?)))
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
            let on = Some(build.item.as_str()) == current;
            let unique = build.item.clone();
            let mods = build
                .general
                .iter()
                .chain([&build.aura, &build.exilus])
                .flatten()
                .count();
            row = row.child(
                div()
                    .id(SharedString::from(format!("saved-{}", build.item)))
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
}
