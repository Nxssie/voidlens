use super::*;

pub(super) fn issue_text(issue: &calc::Issue) -> String {
    match issue {
        calc::Issue::UnknownFrame => tr!(
            "Warframe desconocido en los datos actuales",
            "Unknown warframe in the current data"
        )
        .into(),
        calc::Issue::UnknownMod(slot) => {
            trf!("{}: mod desconocido", "{}: unknown mod", slot_label(*slot))
        }
        calc::Issue::OverCapacity(over) => {
            trf!("Te pasas de capacidad por {}", "Over capacity by {}", over)
        }
        calc::Issue::Duplicate(slot) => trf!(
            "{}: mod repetido o variante de otro equipado",
            "{}: duplicate mod or variant of another equipped",
            slot_label(*slot)
        ),
        calc::Issue::WrongSlot(slot) => trf!(
            "{}: este mod no va en esta ranura",
            "{}: this mod does not go in this slot",
            slot_label(*slot)
        ),
        calc::Issue::NotForFrame(slot) => trf!(
            "{}: aumento de otro warframe",
            "{}: augment for another warframe",
            slot_label(*slot)
        ),
        calc::Issue::RankTooHigh(slot) => trf!(
            "{}: rango por encima del máximo",
            "{}: rank above the maximum",
            slot_label(*slot)
        ),
    }
}

/// How a stat reads: a fraction shown as a percentage, a whole number, or a plain decimal.
#[derive(Clone, Copy)]
enum Format {
    Percent,
    Whole,
    Decimal,
}

impl Format {
    fn value(self, value: f32) -> String {
        match self {
            Self::Percent => percent(value),
            Self::Whole => crate::i18n::thousands(value.round() as u64),
            Self::Decimal => crate::i18n::decimal(format!("{value:.2}")),
        }
    }

    /// The signed change from the frame's base, in the stat's own unit.
    fn delta(self, delta: f32) -> String {
        let sign = if delta < 0. { "−" } else { "+" };
        let size = delta.abs();
        match self {
            Self::Percent => format!("{sign}{:.0}%", size * 100.),
            Self::Whole => format!("{sign}{}", crate::i18n::thousands(size.round() as u64)),
            Self::Decimal => format!("{sign}{}", crate::i18n::decimal(format!("{size:.2}"))),
        }
    }
}

/// One stat: its name, the frame's base, and when the mods change it, the result and the change.
fn stat_row(label: &'static str, base: f32, value: f32, format: Format, width: f32) -> Div {
    let delta = value - base;
    let changed = delta.abs() > 0.0005;
    let mut figures = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .when(changed, |row| {
            row.child(register(format.value(base), 9., palette().platinum_deep))
                .child(register("→", 9., palette().platinum_deep))
        })
        .child(register(
            format.value(value),
            11.,
            if changed {
                palette().platinum
            } else {
                palette().platinum_dim
            },
        ));
    if changed {
        figures = figures.child(div().w(px(46.)).flex().justify_end().child(register(
            format.delta(delta),
            9.,
            if delta < 0. {
                palette().oxblood
            } else {
                palette().gold
            },
        )));
    }
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .justify_between()
        .items_center()
        .gap(px(8.))
        .py(px(5.))
        .px(px(12.))
        .bg(rgb(palette().plate))
        .child(register(label, 9., palette().platinum_deep))
        .child(figures)
}

/// Whether an equipped arcane only works under a condition, at the rank it is slotted at.
fn has_conditional(build: &Build, data: &BuildData) -> bool {
    build.arcanes.iter().flatten().any(|slotted| {
        data.arcane(&slotted.unique).is_some_and(|arcane| {
            arcane
                .ranks
                .get(slotted.rank.min(arcane.max_rank) as usize)
                .is_some_and(|rank| rank.bonus.condition.is_some())
        })
    })
}

impl BuildsView {
    /// The frame's stats at rank 30 with this build, against its base without mods; two columns
    /// when there is room for them.
    pub(super) fn stats_panel(
        &self,
        data: &BuildData,
        build: &Build,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let empty = Build {
            item: build.item.clone(),
            ..Build::default()
        };
        let conditional = self.conditional;
        let (Some(stats), Some(base)) = (
            calc::stats_with(build, data, conditional),
            calc::stats(&empty, data),
        ) else {
            return div();
        };
        let columns = if width >= 600. { 2. } else { 1. };
        let row = (width - 4. * (columns - 1.)) / columns;
        let rows = [
            (
                tr!("FUERZA", "STRENGTH"),
                base.strength,
                stats.strength,
                Format::Percent,
            ),
            (
                tr!("DURACIÓN", "DURATION"),
                base.duration,
                stats.duration,
                Format::Percent,
            ),
            (
                tr!("RANGO", "RANGE"),
                base.range,
                stats.range,
                Format::Percent,
            ),
            (
                tr!("EFICIENCIA", "EFFICIENCY"),
                base.efficiency,
                stats.efficiency,
                Format::Percent,
            ),
            (
                tr!("VEL. DE LANZAMIENTO", "CAST SPEED"),
                base.casting_speed,
                stats.casting_speed,
                Format::Percent,
            ),
            (
                tr!("SALUD", "HEALTH"),
                base.health,
                stats.health,
                Format::Whole,
            ),
            (
                tr!("ESCUDOS", "SHIELDS"),
                base.shield,
                stats.shield,
                Format::Whole,
            ),
            (
                tr!("ARMADURA", "ARMOR"),
                base.armor,
                stats.armor,
                Format::Whole,
            ),
            (
                tr!("ENERGÍA", "ENERGY"),
                base.energy,
                stats.energy,
                Format::Whole,
            ),
            (
                tr!("VEL. DE CARRERA", "SPRINT SPEED"),
                base.sprint,
                stats.sprint,
                Format::Decimal,
            ),
        ];
        div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(register(
                        tr!("ESTADÍSTICAS · RANGO 30", "STATS · RANK 30"),
                        9.,
                        palette().gold,
                    ))
                    .child(div().flex_1())
                    .when(has_conditional(build, data), |line| {
                        line.child(
                            chip(
                                "stats-conditional",
                                tr!("ARCANOS CONDICIONALES", "CONDITIONAL ARCANES"),
                                conditional,
                            )
                            .on_click(cx.listener(
                                move |v, _, _, cx| {
                                    v.conditional = !conditional;
                                    cx.notify()
                                },
                            )),
                        )
                    }),
            )
            .child(
                div().flex().flex_wrap().gap(px(4.)).children(
                    rows.into_iter().map(|(label, base, value, format)| {
                        stat_row(label, base, value, format, row)
                    }),
                ),
            )
    }
}
