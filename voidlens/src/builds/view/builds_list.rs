use super::*;

/// How many deleted builds can be restored in one session.
const UNDO_LIMIT: usize = 5;

/// Whether a build has no mod, forma or reactor in it: what opening an item alone leaves.
pub(super) fn is_blank(build: &Build) -> bool {
    *build == Build::new(build.category, build.item.clone())
}

/// A deleted build kept so a misclick can be undone: its original stable id and content.
pub(super) struct Undo {
    item: String,
    id: u64,
    build: Build,
    filled_from_game: bool,
}

/// The last deleted builds, newest last, at most `UNDO_LIMIT` kept.
#[derive(Default)]
pub(super) struct UndoStack {
    entries: Vec<Undo>,
}

impl UndoStack {
    fn push(&mut self, undo: Undo) {
        if self.entries.len() >= UNDO_LIMIT {
            self.entries.remove(0);
        }
        self.entries.push(undo);
    }

    fn last(&self) -> Option<&Undo> {
        self.entries.last()
    }

    fn pop(&mut self) -> Option<Undo> {
        self.entries.pop()
    }
}

/// What deleting a build leaves behind: the undo record and the next build of the same category
/// to open, if any.
struct Deleted {
    undo: Undo,
    next: Option<SavedEntry>,
}

/// Add a new build under a fresh stable id and make it active.
fn insert_entry(saved: &mut Saved, item: String, build: Build) -> SavedEntry {
    let id = saved.fresh_id();
    let entry = SavedEntry {
        id,
        build,
        filled_from_game: true,
    };
    let entries = saved.builds.entry(item.clone()).or_default();
    entries.push(entry.clone());
    entries.sort_by_key(|entry| entry.id);
    saved.active.insert(item, id);
    entry
}

/// Remove the build `id` of `item`, keeping it for undo, and choose the next build of the same
/// category. Never addresses builds by position: only the id identifies the build.
fn delete_entry(saved: &mut Saved, item: &str, id: u64) -> Option<Deleted> {
    let (removed, next, empty) = {
        let builds = saved.builds.get_mut(item)?;
        let position = builds.iter().position(|entry| entry.id == id)?;
        let category = builds[position].build.category;
        let removed = builds.remove(position);
        let next = builds
            .iter()
            .skip(position)
            .find(|entry| entry.build.category == category)
            .or_else(|| {
                builds
                    .iter()
                    .rev()
                    .find(|entry| entry.build.category == category)
            })
            .cloned();
        (removed, next, builds.is_empty())
    };
    if empty {
        saved.builds.remove(item);
    }
    match &next {
        Some(entry) => {
            saved.active.insert(item.to_owned(), entry.id);
        }
        None => {
            saved.active.remove(item);
        }
    }
    Some(Deleted {
        undo: Undo {
            item: item.to_owned(),
            id,
            build: removed.build,
            filled_from_game: removed.filled_from_game,
        },
        next,
    })
}

/// Put a deleted build back under its original stable id, re-applying name uniqueness among the
/// item's builds of that category, and make it active again.
///
/// A deleted build's id is free by construction; if it is taken now (the file was reloaded after a
/// broken read, with ids of its own), the restored build takes a fresh id instead of replacing the
/// build that holds it.
fn restore_deleted(saved: &mut Saved, mut undo: Undo) -> SavedEntry {
    if saved
        .builds
        .values()
        .flatten()
        .any(|entry| entry.id == undo.id)
    {
        undo.id = saved.fresh_id();
    }
    let entry = {
        let entries = saved.builds.entry(undo.item.clone()).or_default();
        let mut build = undo.build;
        if !build.name.trim().is_empty() {
            let existing: Vec<String> = entries
                .iter()
                .filter(|entry| entry.id != undo.id && entry.build.category == build.category)
                .map(|entry| entry.build.name.clone())
                .collect();
            build.name = unique_name(&existing, &build.name);
        }
        let entry = SavedEntry {
            id: undo.id,
            build,
            filled_from_game: undo.filled_from_game,
        };
        entries.push(entry.clone());
        entries.sort_by_key(|entry| entry.id);
        entry
    };
    saved.next_id = saved.next_id.max(undo.id.saturating_add(1)).max(1);
    saved.active.insert(undo.item, undo.id);
    entry
}

/// Rename the build `id` of `item` in place, keeping the new name unique among the item's other
/// builds of the same category; whitespace alone keeps the old name.
fn rename_entry(
    saved: &mut Saved,
    item: &str,
    id: u64,
    category: Category,
    typed: &str,
) -> Option<bool> {
    let (current, existing) = {
        let entries = saved.builds.get(item)?;
        let entry = entries.iter().find(|entry| entry.id == id)?;
        let existing: Vec<String> = entries
            .iter()
            .filter(|other| other.id != id && other.build.category == category)
            .map(|other| other.build.name.clone())
            .collect();
        (entry.build.name.clone(), existing)
    };
    let name = renamed_name(&existing, &current, typed);
    if name == current {
        return Some(false);
    }
    let entry = saved
        .builds
        .get_mut(item)?
        .iter_mut()
        .find(|entry| entry.id == id)?;
    entry.build.name = name;
    Some(true)
}

/// Two builds with the same contents, whatever they are called.
pub(super) fn same_build_contents(a: &Build, b: &Build) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    a.name.clear();
    b.name.clear();
    a == b
}

/// A build's name, or its position when it has none (for display only).
fn build_label(build: &Build, position: usize) -> String {
    let name = build.name.trim();
    if name.is_empty() {
        trf!("BUILD {}", "BUILD {}", position + 1)
    } else {
        name.to_uppercase()
    }
}

/// A language-independent id for a category, for element ids.
fn category_id(category: Category) -> &'static str {
    match category {
        Category::Warframe => "warframe",
        Category::Primary => "primary",
        Category::Secondary => "secondary",
        Category::Melee => "melee",
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// A name without a trailing ` N`, so numbering a copy of `Núcleo 2` goes on to `Núcleo 3`.
fn numbered_base(name: &str) -> &str {
    let name = name.trim();
    if let Some((head, tail)) = name.rsplit_once(' ')
        && !head.is_empty()
        && !tail.is_empty()
        && tail.chars().all(|ch| ch.is_ascii_digit())
    {
        head
    } else {
        name
    }
}

/// A name not already taken by `existing`; a collision gets the next free number.
fn unique_name(existing: &[String], desired: &str) -> String {
    let desired = desired.trim();
    if desired.is_empty() {
        return String::new();
    }
    if !existing.iter().any(|name| same_name(name, desired)) {
        return desired.to_owned();
    }
    let base = numbered_base(desired);
    let mut number = 2u32;
    loop {
        let candidate = format!("{base} {number}");
        if !existing.iter().any(|name| same_name(name, &candidate)) {
            return candidate;
        }
        number += 1;
    }
}

/// A neutral name for a copy: the original's base with the next free number, or empty for an
/// unnamed build, whose label is computed from its position.
fn copy_name(existing: &[String], original: &str) -> String {
    let original = original.trim();
    if original.is_empty() {
        return String::new();
    }
    let base = numbered_base(original);
    let mut number = 2u32;
    loop {
        let candidate = format!("{base} {number}");
        if !existing.iter().any(|name| same_name(name, &candidate)) {
            return candidate;
        }
        number += 1;
    }
}

/// The name a rename commits: the typed text, trimmed and kept unique among the other builds;
/// whitespace alone keeps the old name.
fn renamed_name(existing: &[String], current: &str, typed: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() {
        current.to_owned()
    } else {
        unique_name(existing, typed)
    }
}

impl BuildsView {
    /// A game config as the editor's build: forma the item already has innately is no forma.
    fn imported(&self, config: &GameConfig) -> Build {
        let mut build = config.build.clone();
        let Some(data) = self.data.as_ref() else {
            return build;
        };
        if let Some(frame) = data.frame(&build.item) {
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
        } else if let Some(weapon) = data.weapon(&build.item) {
            if build.forma_exilus == weapon.exilus {
                build.forma_exilus = None;
            }
            if build.forma_stance == weapon.stance {
                build.forma_stance = None;
            }
            for (index, forma) in build.forma_general.iter_mut().enumerate() {
                if *forma == weapon.polarities.get(index).copied() {
                    *forma = None;
                }
            }
            build.forma_aura = None;
        }
        build
    }

    /// Load a game config as a build of its item, named after the config. A blank active build
    /// is filled; a non-blank one is never overwritten: the config becomes a new build.
    fn import(&mut self, config: &GameConfig, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let imported = self.imported(config);
        let item = imported.item.clone();
        let category = imported.category;
        let fill_blank = self.saved.active_id(&item).filter(|id| {
            self.saved
                .entry(&item, *id)
                .is_some_and(|entry| entry.build.category == category && is_blank(&entry.build))
        });
        let config_name = if imported.name.trim().is_empty() {
            format!("Config {}", config.letter())
        } else {
            imported.name.trim().to_owned()
        };
        let existing: Vec<String> = self
            .saved
            .entries_of(&item)
            .iter()
            .filter(|entry| entry.build.category == category && Some(entry.id) != fill_blank)
            .map(|entry| entry.build.name.clone())
            .collect();
        let mut build = imported;
        build.name = unique_name(&existing, &config_name);
        let entry = match fill_blank {
            Some(id) => SavedEntry {
                id,
                build,
                filled_from_game: true,
            },
            None => insert_entry(&mut self.saved, item, build),
        };
        self.item_search
            .update(cx, |field, cx| field.set_text("", cx));
        self.show_build(entry.build, entry.id, cx);
    }

    /// The equipped frame's config in use, when the last sync read one.
    fn equipped_config(&self) -> Option<&GameConfig> {
        let (frame, index) = self.equipped.as_ref()?;
        self.game
            .configs(frame)
            .iter()
            .find(|config| config.index == *index)
    }

    /// The open item's configs from the game, A, B, C..., the equipped one marked and the one
    /// matching the editor lit by its contents, not its name. A click loads it as a new build
    /// (or fills a blank one).
    pub(super) fn game_configs(&self, item: &str, cx: &mut Context<Self>) -> Option<Div> {
        let configs = self.game.configs(item);
        if configs.is_empty() {
            return None;
        }
        let equipped = self
            .equipped
            .as_ref()
            .filter(|(equipped, _)| equipped == item)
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
            let on = self
                .build
                .as_ref()
                .is_some_and(|build| same_build_contents(build, &self.imported(config)));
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

    /// The equipped frame's build as one chip, then the saved builds of the chosen category.
    pub(super) fn shortcuts(&self, data: &BuildData, cx: &mut Context<Self>) -> Option<Div> {
        let equipped = (self.category == Category::Warframe)
            .then(|| self.equipped_config())
            .flatten()
            .and_then(|config| {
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

    /// The saved builds of the chosen category as chips, the open one lit, so switching items or
    /// builds is one click. A build with nothing in it is left out unless it is the open one:
    /// opening an item to look at it should not add it here.
    fn saved_builds(&self, data: &BuildData, cx: &mut Context<Self>) -> Option<Div> {
        let open = self
            .build
            .as_ref()
            .zip(self.build_id)
            .map(|(build, id)| (build.item.as_str(), id));
        let mut entries = Vec::new();
        for (item, builds) in &self.saved.builds {
            let Some(english) = data.item_name(item) else {
                continue;
            };
            for entry in builds {
                if entry.build.category != self.category {
                    continue;
                }
                let is_open = open == Some((item.as_str(), entry.id));
                if !is_open && is_blank(&entry.build) {
                    continue;
                }
                entries.push((entry, item.as_str(), english.to_owned()));
            }
        }
        if entries.is_empty() {
            return None;
        }
        entries.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.id.cmp(&b.0.id)));
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.)).child(
            register(
                tr!("TUS BUILDS", "YOUR BUILDS"),
                8.,
                palette().platinum_deep,
            )
            .mr(px(4.)),
        );
        for (entry, item, english) in entries {
            let on = open == Some((item, entry.id));
            let item_name = shown_item_name(item, &english).to_uppercase();
            let label = if entry.build.name.trim().is_empty() {
                item_name
            } else {
                format!("{item_name} · {}", entry.build.name.trim().to_uppercase())
            };
            let picture = item_image(data, item).map(str::to_owned);
            let icon = self.art(picture.as_deref());
            let mods = entry
                .build
                .slots()
                .filter(|slot| entry.build.slot(*slot).is_some())
                .count();
            let total = entry.build.slots().count();
            let unique = item.to_owned();
            let id = entry.id;
            row = row.child(
                div()
                    .id(SharedString::from(format!(
                        "saved-{}-{item}-{id}",
                        category_id(entry.build.category)
                    )))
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
                    .child(
                        div()
                            .size(px(26.))
                            .flex_none()
                            .when_some(icon, |slot, icon| {
                                slot.child(img(icon).size_full().object_fit(ObjectFit::Contain))
                            }),
                    )
                    .child(capped_label(
                        label,
                        if on {
                            palette().platinum
                        } else {
                            palette().platinum_dim
                        },
                        220.,
                    ))
                    .child(register(
                        format!("{mods}/{total}"),
                        8.,
                        palette().platinum_deep,
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| v.open_at(unique.clone(), id, cx))),
            );
        }
        Some(row)
    }

    /// The category chips that drive the item picker: warframe, primary, secondary or melee.
    pub(super) fn categories(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.category;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .children(Category::ALL.into_iter().map(|category| {
                chip(
                    SharedString::from(format!("build-category-{}", category_id(category))),
                    category.label().to_uppercase(),
                    category == selected,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.select_category(category, cx)))
            }))
    }

    /// Switch category: reopen the build remembered for it, or close the open build and show
    /// only the picker.
    pub(super) fn select_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category == category {
            return;
        }
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        self.category = category;
        self.item_search
            .update(cx, |field, cx| field.set_text("", cx));
        let open = self
            .saved
            .remembered
            .get(&category)
            .copied()
            .and_then(|id| {
                self.saved
                    .entry_by_id(id)
                    .filter(|(_, entry)| entry.build.category == category)
                    .map(|(_, entry)| entry)
                    .cloned()
            });
        if let Some(entry) = open {
            self.show_build(entry.build, entry.id, cx);
        } else {
            self.close_build(cx);
        }
    }

    /// Close the open build, leaving only the picker.
    fn close_build(&mut self, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        self.build = None;
        self.build_id = None;
        self.selected = SlotId::General(0);
        self.arcane_slot = None;
        self.shard_slot = None;
        self.proposal = None;
        self.proposal_id = None;
        self.aim = None;
        self.rename = None;
        self.commit(cx);
        cx.notify();
    }

    /// The search box and, below it, either the matching items of the chosen category or the
    /// equipped and saved shortcuts when the search is empty.
    pub(super) fn item_picker(
        &self,
        data: &BuildData,
        content: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.item_search.read(cx).text().trim().to_owned();
        let picker = div().flex().flex_col().gap(px(8.)).child(
            div()
                .w(px(content.min(360.)))
                .child(self.item_search.clone()),
        );
        if query.is_empty() {
            return picker.children(self.shortcuts(data, cx));
        }
        let mut matches = div().flex().flex_wrap().gap(px(6.));
        let mut found = 0;
        for (unique, name) in data.items(self.category) {
            if !words_match(&search_haystack(name, unique), &query) {
                continue;
            }
            if found >= 16 {
                break;
            }
            found += 1;
            let label = shown_item_name(unique, name).to_uppercase();
            let picture = item_image(data, unique).map(str::to_owned);
            let icon = self.art(picture.as_deref());
            let id = unique.to_owned();
            matches = matches.child(
                item_chip(
                    SharedString::from(format!("item-{unique}")),
                    label,
                    icon,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.open_item(id.clone(), cx))),
            );
        }
        if found == 0 {
            picker.child(prose(tr!(
                "Ningún objeto coincide con la búsqueda.",
                "No item matches the search."
            )))
        } else {
            picker.child(matches)
        }
    }

    /// The newest deleted build, as a chip that says which build it brings back.
    pub(super) fn undo_row(&self, data: &BuildData, cx: &mut Context<Self>) -> Option<Div> {
        let undo = self.undo.last()?;
        let item = data
            .item_name(&undo.item)
            .map(|english| shown_item_name(&undo.item, english))
            .unwrap_or_else(|| undo.item.clone())
            .to_uppercase();
        let name = undo.build.name.trim();
        let label = if name.is_empty() {
            trf!("DESHACER BORRADO · {}", "UNDO DELETE · {}", item)
        } else {
            trf!(
                "DESHACER BORRADO · {} · {}",
                "UNDO DELETE · {} · {}",
                item,
                name.to_uppercase()
            )
        };
        Some(
            div().flex().child(
                chip("undo-delete", label, false)
                    .on_click(cx.listener(|v, _, _, cx| v.undo_delete(cx))),
            ),
        )
    }

    /// The open item's builds as chips, the current one lit, and the actions on them: new,
    /// duplicate, rename inline and delete, with the subtle saved mark after a successful write.
    pub(super) fn build_bar(&self, build: &Build, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.)).child(
            register(
                tr!("BUILDS DE ESTE OBJETO", "BUILDS FOR THIS ITEM"),
                8.,
                palette().platinum_deep,
            )
            .mr(px(4.)),
        );
        let mut position = 0;
        for entry in self.saved.entries_of(&build.item) {
            if entry.build.category != build.category {
                continue;
            }
            let on = Some(entry.id) == self.build_id;
            let label = build_label(&entry.build, position);
            position += 1;
            let id = entry.id;
            row = row.child(
                chip(SharedString::from(format!("item-build-{id}")), label, on)
                    .on_click(cx.listener(move |v, _, _, cx| v.select_build(id, cx))),
            );
        }
        row = row
            .child(
                stamp("build-new", tr!("NUEVA", "NEW"))
                    .on_click(cx.listener(|v, _, _, cx| v.new_build(cx))),
            )
            .child(
                stamp("build-duplicate", tr!("DUPLICAR", "DUPLICATE"))
                    .on_click(cx.listener(|v, _, _, cx| v.duplicate_build(cx))),
            )
            .child(
                stamp("build-rename", tr!("RENOMBRAR", "RENAME"))
                    .on_click(cx.listener(|v, _, _, cx| v.start_rename(cx))),
            )
            .child(
                stamp("build-delete", tr!("BORRAR", "DELETE"))
                    .on_click(cx.listener(|v, _, _, cx| v.delete_build(cx))),
            );
        if let Some(field) = &self.rename {
            row = row.child(div().w(px(220.)).child(field.clone())).child(
                stamp("rename-done", tr!("LISTO", "DONE"))
                    .on_click(cx.listener(|v, _, _, cx| v.finish_rename(cx))),
            );
        }
        if self.store_error.is_some() {
            row = row.child(register(
                tr!("SIN GUARDAR", "NOT SAVED"),
                8.,
                palette().oxblood,
            ));
        } else if self.saved_at.is_some() {
            row = row.child(register(tr!("GUARDADO", "SAVED"), 8., palette().gold_dim));
        }
        row
    }

    /// Show `build` as the open build under its stable `id`, save it, and clear transient editing
    /// state. A pending rename is committed first, before the copy changes.
    fn show_build(&mut self, build: Build, id: u64, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        self.category = build.category;
        self.build = Some(build);
        self.build_id = Some(id);
        self.selected = SlotId::General(0);
        self.arcane_slot = None;
        self.shard_slot = None;
        self.proposal = None;
        self.proposal_id = None;
        self.aim = None;
        self.rename = None;
        self.picker.feedback = None;
        self.commit(cx);
        cx.notify();
    }

    /// Open an item in the chosen category: its active saved build of that category, or a new
    /// blank one, which stays in memory until it has content or a name.
    pub(super) fn open_item(&mut self, unique: String, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let category = self.category;
        let selected = self
            .saved
            .active_id(&unique)
            .and_then(|id| self.saved.entry(&unique, id))
            .filter(|entry| entry.build.category == category)
            .or_else(|| {
                self.saved
                    .entries_of(&unique)
                    .iter()
                    .find(|entry| entry.build.category == category)
            })
            .cloned();
        let entry = match selected {
            Some(entry) => entry,
            None => insert_entry(
                &mut self.saved,
                unique.clone(),
                Build::new(category, unique),
            ),
        };
        self.item_search
            .update(cx, |field, cx| field.set_text("", cx));
        self.show_build(entry.build, entry.id, cx);
    }

    /// Open one specific saved build of an item by its id, only when it belongs to the chosen
    /// category.
    pub(super) fn open_at(&mut self, item: String, id: u64, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let Some(entry) = self.saved.entry(&item, id).cloned() else {
            return;
        };
        if entry.build.category != self.category {
            return;
        }
        self.item_search
            .update(cx, |field, cx| field.set_text("", cx));
        self.show_build(entry.build, entry.id, cx);
    }

    /// Switch the open item to another of its saved builds, by id, of the same category.
    pub(super) fn select_build(&mut self, id: u64, cx: &mut Context<Self>) {
        // Confirm a pending rename first so the copy we load is the renamed one.
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let Some(open) = self.build.as_ref() else {
            return;
        };
        let (item, category) = (open.item.clone(), open.category);
        let Some(entry) = self.saved.entry(&item, id).cloned() else {
            return;
        };
        if entry.build.category != category {
            return;
        }
        self.show_build(entry.build, entry.id, cx);
    }

    /// Add a new blank build for the open item and open it.
    pub(super) fn new_build(&mut self, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let Some(build) = self.build.as_ref() else {
            return;
        };
        let (item, category) = (build.item.clone(), build.category);
        let entry = insert_entry(
            &mut self.saved,
            item,
            Build::new(category, build.item.clone()),
        );
        self.show_build(entry.build, entry.id, cx);
    }

    /// Copy the open build with a neutral unique name and open the copy.
    pub(super) fn duplicate_build(&mut self, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let Some(build) = self.build.clone() else {
            return;
        };
        let names: Vec<String> = self
            .saved
            .entries_of(&build.item)
            .iter()
            .filter(|entry| entry.build.category == build.category)
            .map(|entry| entry.build.name.clone())
            .collect();
        let mut copy = build.clone();
        copy.name = copy_name(&names, &build.name);
        let entry = insert_entry(&mut self.saved, build.item.clone(), copy);
        self.show_build(entry.build, entry.id, cx);
    }

    /// Remove the open build, keeping it in the undo stack by its id, and open the next build
    /// of the same category when there is one.
    pub(super) fn delete_build(&mut self, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let Some(build) = self.build.clone() else {
            return;
        };
        let Some(id) = self.build_id else {
            return;
        };
        let Some(deleted) = delete_entry(&mut self.saved, &build.item, id) else {
            return;
        };
        self.undo.push(deleted.undo);
        if let Some(next) = deleted.next {
            self.show_build(next.build, next.id, cx);
        } else {
            self.close_build(cx);
        }
    }

    /// Put the newest deleted build back under its original id and open it.
    pub(super) fn undo_delete(&mut self, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.commit_rename(cx);
        }
        let Some(undo) = self.undo.pop() else {
            return;
        };
        let entry = restore_deleted(&mut self.saved, undo);
        self.item_search
            .update(cx, |field, cx| field.set_text("", cx));
        self.show_build(entry.build, entry.id, cx);
    }

    /// Start editing the open build's name inline. The new name is committed on Enter or Done.
    pub(super) fn start_rename(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.build.as_ref().map(|build| build.name.clone()) else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field =
                TextField::translated("Nombre de la build", "Build name", cx).max_chars(60);
            field.set_text(&name, cx);
            field
        });
        cx.subscribe(&field, |view, _field, event: &FieldEvent, cx| match event {
            FieldEvent::Changed => cx.notify(),
            FieldEvent::Submitted => view.commit_rename(cx),
        })
        .detach();
        self.rename = Some(field);
        cx.notify();
    }

    /// Commit the inline rename by the open build's id: whitespace alone keeps the old name,
    /// and a taken name gets the next free number.
    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.rename.take() else {
            return;
        };
        let typed = field.read(cx).text().to_owned();
        let Some(build) = self.build.as_ref() else {
            cx.notify();
            return;
        };
        let (item, category) = (build.item.clone(), build.category);
        let Some(id) = self.build_id else {
            cx.notify();
            return;
        };
        let Some(changed) = rename_entry(&mut self.saved, &item, id, category, &typed) else {
            cx.notify();
            return;
        };
        if changed {
            self.build = self.saved.entry(&item, id).map(|entry| entry.build.clone());
            self.proposal = None;
            self.proposal_id = None;
            self.commit(cx);
        }
        cx.notify();
    }

    /// Stop inline renaming, committing what was typed.
    pub(super) fn finish_rename(&mut self, cx: &mut Context<Self>) {
        self.commit_rename(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEM: &str = "/Lotus/Powersuits/Wisp/WispPrime";

    fn named(category: Category, name: &str) -> Build {
        let mut build = Build::new(category, ITEM);
        build.name = name.to_string();
        build
    }

    /// An undo kept from before a reload must not replace the reloaded build that now holds its
    /// id: it comes back under a fresh id and both builds survive.
    #[::core::prelude::v1::test]
    fn undo_after_a_reload_never_replaces_another_build() {
        let mut saved = Saved::default();
        let kept = insert_entry(
            &mut saved,
            ITEM.to_string(),
            named(Category::Warframe, "Disk"),
        );
        let undo = Undo {
            item: ITEM.to_string(),
            id: kept.id,
            build: named(Category::Warframe, "Deleted"),
            filled_from_game: false,
        };
        let restored = restore_deleted(&mut saved, undo);
        assert_ne!(restored.id, kept.id);
        let names: Vec<&str> = saved.builds[ITEM]
            .iter()
            .map(|entry| entry.build.name.as_str())
            .collect();
        assert_eq!(names, ["Disk", "Deleted"]);
    }

    #[::core::prelude::v1::test]
    fn ids_survive_delete_undo_and_rename() {
        let mut saved = Saved::default();
        let a = insert_entry(&mut saved, ITEM.to_string(), named(Category::Warframe, "A"));
        let b = insert_entry(&mut saved, ITEM.to_string(), named(Category::Warframe, "B"));
        let c = insert_entry(&mut saved, ITEM.to_string(), named(Category::Warframe, "C"));
        assert_ne!(a.id, b.id);
        assert_ne!(b.id, c.id);

        let mut stack = UndoStack::default();
        let deleted = delete_entry(&mut saved, ITEM, a.id).unwrap();
        assert_eq!(deleted.next.as_ref().unwrap().id, b.id);
        stack.push(deleted.undo);

        // C is opened and renaming starts while A is still deleted.
        saved.active.insert(ITEM.to_string(), c.id);
        let renaming = c.id;
        // Undo reinserts A before B and C; C's stable id still points at C, not at a shifted
        // position, so the pending rename lands on C and B is untouched.
        let restored = restore_deleted(&mut saved, stack.pop().unwrap());
        assert_eq!(restored.id, a.id);
        assert_eq!(
            rename_entry(&mut saved, ITEM, renaming, Category::Warframe, "C nueva"),
            Some(true)
        );

        let entries: Vec<(u64, &str)> = saved
            .entries_of(ITEM)
            .iter()
            .map(|entry| (entry.id, entry.build.name.as_str()))
            .collect();
        assert_eq!(
            entries,
            vec![(a.id, "A"), (b.id, "B"), (c.id, "C nueva")],
            "B keeps its name and C is renamed by its own id"
        );
        assert_eq!(saved.active_id(ITEM), Some(a.id));
    }

    #[::core::prelude::v1::test]
    fn undo_stack_keeps_five_deletions() {
        let mut stack = UndoStack::default();
        for index in 0..7u8 {
            stack.push(Undo {
                item: ITEM.to_string(),
                id: u64::from(index) + 1,
                build: named(Category::Warframe, &format!("Build {index}")),
                filled_from_game: true,
            });
        }
        assert_eq!(stack.last().unwrap().build.name, "Build 6");
        let mut popped = Vec::new();
        while let Some(undo) = stack.pop() {
            popped.push(undo.build.name.clone());
        }
        assert_eq!(
            popped,
            vec!["Build 6", "Build 5", "Build 4", "Build 3", "Build 2"]
        );
    }

    #[::core::prelude::v1::test]
    fn undo_restores_name_uniqueness_and_delete_picks_same_category() {
        let mut saved = Saved::default();
        let a = insert_entry(
            &mut saved,
            ITEM.to_string(),
            named(Category::Warframe, "Núcleo"),
        );
        let p = insert_entry(
            &mut saved,
            ITEM.to_string(),
            named(Category::Primary, "Arma"),
        );
        let b = insert_entry(
            &mut saved,
            ITEM.to_string(),
            named(Category::Warframe, "Otra"),
        );

        // Deleting a warframe build skips a primary build with the same item path.
        let deleted = delete_entry(&mut saved, ITEM, a.id).unwrap();
        assert_eq!(deleted.next.as_ref().unwrap().id, b.id);
        assert_ne!(deleted.next.as_ref().unwrap().id, p.id);

        // Another build takes the deleted name before the undo.
        assert_eq!(
            rename_entry(&mut saved, ITEM, b.id, Category::Warframe, "Núcleo"),
            Some(true)
        );
        let restored = restore_deleted(&mut saved, deleted.undo);
        assert_eq!(restored.id, a.id);
        assert_eq!(restored.build.name, "Núcleo 2");
    }

    #[::core::prelude::v1::test]
    fn copies_and_renames_use_neutral_unique_names() {
        let existing = vec!["Núcleo".to_string(), "Núcleo 2".to_string()];
        assert_eq!(copy_name(&existing, "Núcleo"), "Núcleo 3");
        assert_eq!(copy_name(&["Núcleo 2".to_string()], "Núcleo 2"), "Núcleo 3");
        assert_eq!(copy_name(&existing, "   "), "");
        assert_eq!(unique_name(&existing, "Crítico"), "Crítico");
        assert_eq!(unique_name(&existing, "Núcleo"), "Núcleo 3");
        assert_eq!(renamed_name(&existing, "Núcleo", "   "), "Núcleo");
        assert_eq!(renamed_name(&existing, "Núcleo", "Crítico"), "Crítico");
        assert_eq!(renamed_name(&existing, "Núcleo", "Núcleo 2"), "Núcleo 3");
    }

    #[::core::prelude::v1::test]
    fn matching_imported_configs_ignores_the_name() {
        let mut saved = Build::new(Category::Primary, ITEM);
        saved.name = "Mía".to_string();
        saved.reactor = true;
        let mut config = saved.clone();
        config.name = "Perforante".to_string();
        assert!(same_build_contents(&saved, &config));
        config.reactor = false;
        assert!(!same_build_contents(&saved, &config));
    }
}
