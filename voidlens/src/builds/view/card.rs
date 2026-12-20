use super::*;

impl BuildsView {
    /// The image for a WFCD file name, asking for it once when it is not loaded yet.
    pub(super) fn art(&self, file: Option<&str>) -> Option<Arc<Image>> {
        self.fetched(format!("{ART}{}", file?))
    }

    pub(super) fn fetched(&self, url: String) -> Option<Arc<Image>> {
        if let Some(image) = self.art.get(&url) {
            return Some(image.clone());
        }
        if self.asked.borrow_mut().insert(url.clone()) {
            let _ = self.thumbs.send(url);
        }
        None
    }

    /// The game's own polarity glyph, from the wiki's icons, or the slot's letter until it has
    /// loaded. An unpolarized slot shows a dot. `on_art` is the dark strip over a card's art, where
    /// the white icon reads in every theme; elsewhere the icon follows the theme's ground.
    pub(super) fn polarity_icon(
        &self,
        polarity: Option<Polarity>,
        size: f32,
        on_art: bool,
    ) -> AnyElement {
        let dark = on_art || !light_ground();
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
            let shade = if dark { "White" } else { "Black" };
            self.fetched(format!("{WIKI_ICONS}{name}_Pol%28x{shade}%29.png"))
        });
        match icon {
            Some(icon) => img(icon)
                .size(px(size))
                .flex_none()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => register(
                polarity_short(polarity),
                size * 0.7,
                if on_art { 0xf5f2e6 } else { palette().platinum },
            )
            .into_any_element(),
        }
    }
}

/// A mod on the move: from the library (`from: None`) or out of a slot.
#[derive(Clone)]
pub(super) struct Dragged {
    pub(super) from: Option<SlotId>,
    pub(super) unique: String,
    pub(super) rank: u8,
    pub(super) name: String,
    pub(super) rarity: String,
    pub(super) position: Point<Pixels>,
}

impl Dragged {
    pub(super) fn of(module: &ModDef, rank: u8, from: Option<SlotId>) -> Self {
        Self {
            from,
            unique: module.unique.clone(),
            rank,
            name: shown_name(&module.unique, &module.name),
            rarity: module.rarity.clone(),
            position: Point::default(),
        }
    }
}

/// The canonical family of a mod's name: a normal mod and its Primed, Archon, Flawed, Umbral,
/// Galvanized, Amalgam or Sacrificial variant cannot be equipped together. Kept in step with
/// `calc`'s duplicate rule so the board rejects a duplicate before it reaches the issue list.
pub(super) fn variant_family(name: &str) -> String {
    let stripped = [
        "Primed ",
        "Flawed ",
        "Archon ",
        "Umbral ",
        "Galvanized ",
        "Amalgam ",
        "Sacrificial ",
    ]
    .iter()
    .find_map(|prefix| name.strip_prefix(prefix))
    .unwrap_or(name);
    let stripped = if name.starts_with("Umbral ") && stripped == "Fiber" {
        "Steel Fiber"
    } else {
        stripped
    };
    stripped.to_ascii_lowercase()
}

/// How a mod's polarity relates to the slot it is in, following `calc`'s rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PolarityMatch {
    Match,
    Mismatch,
    Neutral,
}

pub(super) fn polarity_match(module: Option<Polarity>, slot: Option<Polarity>) -> PolarityMatch {
    let (Some(module), Some(slot)) = (module, slot) else {
        return PolarityMatch::Neutral;
    };
    if module == slot {
        return PolarityMatch::Match;
    }
    match (module, slot) {
        // An Omni Forma slot halves any polarity except Umbra, which it leaves neutral.
        (_, Polarity::Universal) => {
            if module == Polarity::Umbra {
                PolarityMatch::Neutral
            } else {
                PolarityMatch::Match
            }
        }
        // A Universal mod matches any slot except Umbra.
        (Polarity::Universal, _) => {
            if slot == Polarity::Umbra {
                PolarityMatch::Mismatch
            } else {
                PolarityMatch::Match
            }
        }
        _ => PolarityMatch::Mismatch,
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

/// Rank pips with a tighter gap for a narrow card, where ten pips and the rank text share 92px.
fn tight_pips(rank: u8, max: u8) -> Div {
    let mut row = div().flex().gap(px(1.)).justify_center();
    for index in 0..max {
        row = row.child(div().size(px(5.)).bg(rgb(if index < rank {
            palette().gold
        } else {
            palette().rule_control
        })));
    }
    row
}

/// The rank pips with the rank spelled out (`R5/10`) so it reads at a glance.
fn rank_row(rank: u8, max: u8, compact: bool) -> Div {
    let rank = rank.min(max);
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(if compact { 3. } else { 4. }))
        .child(if compact {
            tight_pips(rank, max)
        } else {
            pips(rank, max)
        })
        .child(register(
            format!("R{rank}/{max}"),
            if compact { 6. } else { 7. },
            palette().platinum_deep,
        ))
}

/// The small mark beside the cost saying how the mod's polarity meets the slot's: a match halves
/// the drain (or doubles an aura or stance's capacity), a mismatch raises it, and neutral changes
/// nothing.
fn match_mark(relation: PolarityMatch, bonus: bool, on_art: bool) -> AnyElement {
    let (label, color) = match (relation, bonus) {
        (PolarityMatch::Match, true) => ("×2", palette().gold),
        (PolarityMatch::Match, false) => ("½", palette().gold),
        (PolarityMatch::Mismatch, true) => ("×0.8", palette().oxblood),
        (PolarityMatch::Mismatch, false) => ("+25%", palette().oxblood),
        (PolarityMatch::Neutral, _) => (
            "—",
            if on_art {
                0xf5f2e6
            } else {
                palette().platinum_deep
            },
        ),
    };
    register(label, 7., color).into_any_element()
}

/// The face every mod shows, in a slot and in the library: polarity, polarity match and cost on
/// top, the name, its first effect, and the rank pips with its rank. Narrow windows drop the art
/// strip and the effect line, keeping a slim bar with the polarity, the match and the cost.
#[allow(clippy::too_many_arguments)]
pub(super) fn face(
    module: &ModDef,
    rank: u8,
    polarity: AnyElement,
    cost: String,
    relation: PolarityMatch,
    bonus: bool,
    width: f32,
    art: Option<Arc<Image>>,
    compact: bool,
) -> Div {
    let line = mod_lines(module, rank)
        .into_iter()
        .next()
        .unwrap_or_default();
    let name = shown_name(&module.unique, &module.name);
    if compact {
        return div()
            .w(px(width))
            .h(px(COMPACT_CARD_HEIGHT))
            .flex()
            .flex_col()
            .justify_between()
            .pb(px(5.))
            .bg(rgb(palette().plate))
            .border_2()
            .border_color(rgb(rarity_color(&module.rarity)))
            .child(
                div()
                    .w_full()
                    .h(px(COMPACT_BAR_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(5.))
                    .bg(rgb(palette().raised))
                    .child(polarity)
                    .child(match_mark(relation, bonus, false))
                    .child(register(cost, 10., palette().gold)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(4.))
                    .overflow_hidden()
                    .child(
                        div()
                            .text_center()
                            .child(mark(name, 11., palette().platinum)),
                    ),
            )
            .child(rank_row(rank, module.max_rank, true));
    }
    // The art fills the top of the card, as the game's mod cards show it, with the polarity, the
    // match and the cost over its top edge.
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
                .child(match_mark(relation, bonus, true))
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
                        .child(mark(name, 12., palette().platinum)),
                )
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .text_center()
                        .child(register(line, 7., palette().platinum_deep)),
                ),
        )
        .child(rank_row(rank, module.max_rank, false))
}

/// Whether the editor computes anything of an arcane at its max rank.
pub(super) fn computes(arcane: &ArcaneDef) -> bool {
    arcane.ranks.last().is_some_and(|rank| {
        !rank.bonus.effects.is_empty() || rank.bonus.strength_per_health.is_some()
    })
}

/// An arcane's face, on the board and in the library: its art, name, first line and rank.
pub(super) fn arcane_face(
    arcane: &ArcaneDef,
    rank: u8,
    width: f32,
    height: f32,
    art: Option<Arc<Image>>,
) -> Div {
    let line = arcane_lines(arcane, rank)
        .into_iter()
        .next()
        .unwrap_or_default();
    let name = shown_name(&arcane.unique, &arcane.name);
    div()
        .w(px(width))
        .h(px(height))
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(6.))
        .overflow_hidden()
        .bg(rgb(palette().plate))
        .border_2()
        .border_color(rgb(rarity_color(&arcane.rarity)))
        .child(
            div()
                .size(px((height - 24.).clamp(32., 56.)))
                .flex_none()
                .when_some(art, |frame, art| {
                    frame.child(img(art).size_full().object_fit(ObjectFit::Contain))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .overflow_hidden()
                .child(mark(name, 11., palette().platinum))
                .child(register(line, 7., palette().platinum_deep))
                .child(pips(rank.min(arcane.max_rank), arcane.max_rank).justify_start()),
        )
}

pub(super) const CARD_HEIGHT: f32 = 132.;
pub(super) const ART_HEIGHT: f32 = 62.;
/// A narrow window's card: no art, just a slim bar over the name and the pips.
pub(super) const COMPACT_CARD_HEIGHT: f32 = 76.;
pub(super) const COMPACT_BAR_HEIGHT: f32 = 18.;
