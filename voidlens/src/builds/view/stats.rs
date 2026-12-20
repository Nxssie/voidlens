use super::*;

use crate::builds::{Attack, Category, DamageType};

pub(super) fn issue_text(issue: &calc::Issue) -> String {
    match issue {
        calc::Issue::UnknownFrame => tr!(
            "Objeto desconocido en los datos actuales",
            "Unknown item in the current data"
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
            "{}: no es para este objeto",
            "{}: not for this item",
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
    /// A fraction as a whole percentage (warframe stats).
    Percent,
    /// A fraction with one decimal, where the decimal says something (crit, status).
    Percent1,
    Whole,
    /// Two fixed decimals (warframe sprint).
    Decimal,
    /// Up to two decimals, trailing zeros trimmed (multishot, status/s).
    Factor,
    /// One decimal with a `x` suffix (crit multiplier, matching the other attacks).
    Multiplier,
    /// Up to one decimal with thousands grouped (damage, average hit, DPS).
    Number,
    /// Up to two decimals with a `/s` unit (fire rate, attack speed).
    Rate,
    /// Up to two decimals with a seconds unit (reload).
    Seconds,
}

/// A float with `decimals` figures, no trailing zeros, and the language's decimal mark.
fn trimmed(value: f32, decimals: usize) -> String {
    let text = format!("{:.*}", decimals, value);
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    };
    crate::i18n::decimal(text)
}

/// A non-negative float with `decimals` figures, trailing zeros trimmed, thousands grouped.
fn grouped(value: f32, decimals: usize) -> String {
    let text = format!("{:.*}", decimals, value.abs());
    let (whole, frac) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let frac = frac.trim_end_matches('0');
    let mut out = crate::i18n::thousands(whole.parse::<u64>().unwrap_or(0));
    if !frac.is_empty() {
        out.push_str(&crate::i18n::decimal("."));
        out.push_str(frac);
    }
    out
}

impl Format {
    fn value(self, value: f32) -> String {
        match self {
            Self::Percent => percent(value),
            Self::Percent1 => format!("{}%", crate::i18n::decimal(format!("{:.1}", value * 100.))),
            Self::Whole => crate::i18n::thousands(value.round() as u64),
            Self::Decimal => crate::i18n::decimal(format!("{value:.2}")),
            Self::Factor => trimmed(value, 2),
            Self::Multiplier => format!("{}x", crate::i18n::decimal(format!("{value:.1}"))),
            Self::Number => grouped(value, 1),
            Self::Rate => format!("{}/s", trimmed(value, 2)),
            Self::Seconds => format!("{} s", trimmed(value, 2)),
        }
    }

    /// The signed change from the base, in the stat's own unit.
    fn delta(self, delta: f32) -> String {
        let sign = if delta < 0. { "−" } else { "+" };
        let size = delta.abs();
        match self {
            Self::Percent => format!("{sign}{:.0}%", size * 100.),
            Self::Percent1 => format!(
                "{sign}{}%",
                crate::i18n::decimal(format!("{:.1}", size * 100.))
            ),
            Self::Whole => format!("{sign}{}", crate::i18n::thousands(size.round() as u64)),
            Self::Decimal => format!("{sign}{}", crate::i18n::decimal(format!("{size:.2}"))),
            Self::Factor => format!("{sign}{}", trimmed(size, 2)),
            Self::Multiplier => format!("{sign}{}x", crate::i18n::decimal(format!("{size:.1}"))),
            Self::Number => format!("{sign}{}", grouped(size, 1)),
            Self::Rate => format!("{sign}{}/s", trimmed(size, 2)),
            Self::Seconds => format!("{sign}{} s", trimmed(size, 2)),
        }
    }

    /// Whether a change is large enough to show at this format's precision.
    fn changed(self, delta: f32) -> bool {
        match self {
            Self::Percent | Self::Percent1 | Self::Whole | Self::Decimal => delta.abs() > 0.0005,
            Self::Number | Self::Multiplier => delta.abs() >= 0.05,
            Self::Factor | Self::Rate | Self::Seconds => delta.abs() >= 0.005,
        }
    }
}

/// One stat: its name, the base, and when the mods change it, the result and the change.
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

/// A green that reads on both the dark themes and the light one.
fn better_color() -> u32 {
    match crate::theme::current() {
        crate::theme::Theme::Tenno => 0x3e7a4e,
        _ => 0x9bd08a,
    }
}

/// Whether a change is an improvement: for reload time, lower is better.
fn improves(delta: f32, lower_is_better: bool) -> bool {
    if lower_is_better {
        delta < 0.
    } else {
        delta > 0.
    }
}

/// The colour of a signed change: green when it improves the weapon, red when it hurts it.
fn delta_color(delta: f32, lower_is_better: bool) -> u32 {
    if improves(delta, lower_is_better) {
        better_color()
    } else {
        palette().oxblood
    }
}

/// One weapon stat: its name, the base, and when the mods change it, the result and the change.
/// Wraps inside a grid cell without overflowing a narrow column.
fn weapon_row(
    label: &'static str,
    base: f32,
    value: f32,
    format: Format,
    lower_is_better: bool,
) -> Div {
    let delta = value - base;
    let changed = format.changed(delta);
    let mut figures = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(6.));
    if changed && base.abs() > 0.0005 {
        figures = figures
            .child(register(format.value(base), 9., palette().platinum_deep))
            .child(register("→", 9., palette().platinum_deep));
    }
    figures = figures.child(register(
        format.value(value),
        11.,
        if changed {
            palette().platinum
        } else {
            palette().platinum_dim
        },
    ));
    if changed {
        figures = figures.child(register(
            format.delta(delta),
            9.,
            delta_color(delta, lower_is_better),
        ));
    }
    div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .py(px(5.))
        .px(px(10.))
        .bg(rgb(palette().plate))
        .child(register(label, 9., palette().platinum_deep))
        .child(figures)
}

/// A colour swatch and bar tone for each damage type, muted enough for both dark and light plates.
fn damage_color(damage: DamageType) -> u32 {
    match damage {
        DamageType::Impact => 0x6f8b9c,
        DamageType::Puncture => 0x4f7093,
        DamageType::Slash => 0xa86f68,
        DamageType::Heat => 0xc95f32,
        DamageType::Cold => 0x3f8fb5,
        DamageType::Electricity => 0x7766c9,
        DamageType::Toxin => 0x57913f,
        DamageType::Blast => 0xc06a32,
        DamageType::Radiation => 0x9a9b2e,
        DamageType::Gas => 0x6f9c3a,
        DamageType::Magnetic => 0x8c55b5,
        DamageType::Viral => 0x3f9362,
        DamageType::Corrosive => 0xa8a82c,
        DamageType::Void => 0x7d5fbf,
        DamageType::Tau => 0xb08a3a,
        DamageType::True => 0x9a8f80,
    }
}

/// The six elements that two primary elements combine into.
fn is_combined(damage: DamageType) -> bool {
    !damage.is_physical()
        && !damage.is_primary_element()
        && !matches!(
            damage,
            DamageType::Void | DamageType::Tau | DamageType::True
        )
}

/// Text that may wrap inside a narrow panel, unlike the single-line register labels.
fn wrapped(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    let size = scaled(size);
    div()
        .min_w_0()
        .font_family(REGISTER)
        .text_size(px(size))
        .line_height(px(size + 4.))
        .text_color(rgb(color))
        .child(text.into())
}

fn section(title: &'static str, body: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(register(title, 9., palette().gold_dim))
        .child(body)
}

/// One damage type in the breakdown: swatch, name, share bar, value and change.
fn damage_type_row(damage: DamageType, base: f32, value: f32, total: f32) -> Div {
    let color = damage_color(damage);
    let share = if total > 0. {
        (value / total).clamp(0., 1.)
    } else {
        0.
    };
    let delta = value - base;
    let format = Format::Number;
    let changed = format.changed(delta);
    let mut figures = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(6.));
    if changed && base > 0.0005 {
        figures = figures
            .child(register(format.value(base), 9., palette().platinum_deep))
            .child(register("→", 9., palette().platinum_deep));
    }
    figures = figures.child(register(
        format.value(value),
        11.,
        if changed {
            palette().platinum
        } else {
            palette().platinum_dim
        },
    ));
    if changed {
        figures = figures.child(register(format.delta(delta), 9., delta_color(delta, false)));
    }
    let mut name = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().w(px(8.)).h(px(8.)).flex_none().bg(rgb(color)))
        .child(register(damage.label(), 9., palette().platinum_dim));
    if is_combined(damage) {
        name = name.child(
            div()
                .px(px(4.))
                .py(px(1.))
                .bg(rgb(palette().raised))
                .child(register(
                    tr!("COMBINADO", "COMBINED"),
                    8.,
                    palette().platinum_deep,
                )),
        );
    }
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .py(px(5.))
        .px(px(10.))
        .bg(rgb(palette().plate))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(name)
                .child(figures),
        )
        .child(
            div()
                .h(px(3.))
                .w_full()
                .bg(rgb(palette().raised))
                .child(div().h_full().w(relative(share)).bg(rgb(color))),
        )
}

fn damage_of(stats: &calc::weapon::WeaponStats, damage: DamageType) -> f32 {
    stats
        .damage
        .iter()
        .find(|(kind, _)| *kind == damage)
        .map_or(0.0, |(_, value)| *value)
}

/// One alternate attack in the unmodded summary: name, then a compact line of its numbers.
fn attack_row(attack: &Attack, melee: bool) -> Div {
    let name = if attack.name.trim().is_empty() {
        tr!("ATAQUE", "ATTACK").to_string()
    } else {
        attack.name.trim().to_uppercase()
    };
    let mut parts = vec![trf!(
        "daño {}",
        "damage {}",
        Format::Number.value(attack.total_damage())
    )];
    for (damage, value) in &attack.damage {
        if *value > 0.0005 {
            parts.push(format!(
                "{} {}",
                damage.label(),
                Format::Number.value(*value)
            ));
        }
    }
    parts.push(trf!(
        "crítico {} {}",
        "crit {} {}",
        Format::Percent1.value(attack.crit_chance),
        Format::Multiplier.value(attack.crit_mult)
    ));
    parts.push(trf!(
        "estado {}",
        "status {}",
        Format::Percent1.value(attack.status_chance)
    ));
    let rate_label = if melee {
        tr!("vel. ataque", "attack speed")
    } else {
        tr!("cadencia", "fire rate")
    };
    parts.push(format!(
        "{} {} /s",
        rate_label,
        trimmed(attack.fire_rate, 2)
    ));
    // Alternate attacks always carry multishot 1.0 (WFCD has no field for them), so it is not
    // shown here.
    if let Some(charge) = attack.charge_time.filter(|charge| *charge > 0.) {
        parts.push(trf!("carga {} s", "charge {} s", trimmed(charge, 2)));
    }
    div()
        .min_w_0()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.))
        .py(px(5.))
        .px(px(10.))
        .bg(rgb(palette().plate))
        .child(wrapped(name, 9., palette().platinum))
        .child(wrapped(parts.join(" · "), 9., palette().platinum_dim))
}

/// Strips the game's colour tags from a stat line, as the weapon calculator reads it.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// A rank's stat lines split the way the weapon calculator splits them.
fn split_lines(texts: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in texts {
        let normalized = raw.replace("\\n", "\n");
        for part in normalized.split('\n') {
            let line = strip_tags(part);
            if !line.is_empty() {
                lines.push(line);
            }
        }
    }
    lines
}

/// Conditional lines in the app's language when the mod's rank text is translated, else the
/// English game text.
fn shown_conditional(lines: &[String], build: &Build, data: &BuildData) -> Vec<String> {
    lines
        .iter()
        .map(|line| translate_line(line, build, data).unwrap_or_else(|| line.clone()))
        .collect()
}

/// The translated rank line matching an English conditional line, when the mod's own rank has a
/// translation with the same line layout.
fn translate_line(line: &str, build: &Build, data: &BuildData) -> Option<String> {
    for slotted in build.exilus.iter().chain(build.general.iter().flatten()) {
        let Some(module) = data.module(&slotted.unique) else {
            continue;
        };
        let rank = usize::from(slotted.rank.min(module.max_rank));
        let Some(rank_def) = module.ranks.get(rank) else {
            continue;
        };
        let english = split_lines(&rank_def.text);
        let Some(index) = english.iter().position(|candidate| candidate == line) else {
            continue;
        };
        let Some(translated) = crate::names::with_text(&module.unique, |text| {
            text.ranks.get(rank).map(|lines| split_lines(lines))
        })
        .flatten() else {
            continue;
        };
        if let Some(found) = translated.get(index) {
            return Some(found.clone());
        }
    }
    None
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
        if build.category.is_weapon() {
            return self.weapon_stats_panel(data, build, width, cx);
        }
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

    /// A weapon's numbers with its mods, against the unmodded weapon; damage breakdown, the
    /// derived hit and DPS figures, its conditional mod lines and its other attacks.
    fn weapon_stats_panel(
        &self,
        data: &BuildData,
        build: &Build,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let empty = Build::new(build.category, build.item.clone());
        let (Some(stats), Some(base)) = (
            calc::weapon::weapon_stats(build, data),
            calc::weapon::weapon_stats(&empty, data),
        ) else {
            return div();
        };
        let Some(weapon) = data.weapon(&build.item) else {
            return div();
        };
        let melee = build.category == Category::Melee;
        let columns: u16 = if width >= 600. { 2 } else { 1 };
        let grid = |rows: Vec<Div>| div().grid().grid_cols(columns).gap(px(4.)).children(rows);

        let total: f32 = stats.damage.iter().map(|(_, value)| *value).sum();
        let base_total: f32 = base.damage.iter().map(|(_, value)| *value).sum();
        let mut damage_rows = vec![weapon_row(
            tr!("DAÑO TOTAL", "TOTAL DAMAGE"),
            base_total,
            total,
            Format::Number,
            false,
        )];
        for &(damage, value) in &stats.damage {
            let base_value = damage_of(&base, damage);
            if value <= 0.0005 && base_value <= 0.0005 {
                continue;
            }
            damage_rows.push(damage_type_row(damage, base_value, value, total));
        }
        // Base types that vanished into a combined element still count: show them at zero so
        // their loss against the unmodded weapon is visible.
        for &(damage, base_value) in &base.damage {
            if base_value <= 0.0005 || stats.damage.iter().any(|(kind, _)| *kind == damage) {
                continue;
            }
            damage_rows.push(damage_type_row(damage, base_value, 0.0, total));
        }

        let mut attribute_rows = vec![
            weapon_row(
                tr!("MULTIDISPARO", "MULTISHOT"),
                base.multishot,
                stats.multishot,
                Format::Factor,
                false,
            ),
            weapon_row(
                tr!("PROB. CRÍTICA", "CRIT CHANCE"),
                base.crit_chance,
                stats.crit_chance,
                Format::Percent1,
                false,
            ),
            weapon_row(
                tr!("MULT. CRÍTICO", "CRIT MULT"),
                base.crit_mult,
                stats.crit_mult,
                Format::Multiplier,
                false,
            ),
            weapon_row(
                tr!("PROB. ESTADO", "STATUS CHANCE"),
                base.status_chance,
                stats.status_chance,
                Format::Percent1,
                false,
            ),
            weapon_row(
                if melee {
                    tr!("VEL. DE ATAQUE", "ATTACK SPEED")
                } else {
                    tr!("CADENCIA", "FIRE RATE")
                },
                base.fire_rate,
                stats.fire_rate,
                Format::Rate,
                false,
            ),
        ];
        if !melee && let (Some(base_magazine), Some(magazine)) = (base.magazine, stats.magazine) {
            attribute_rows.push(weapon_row(
                tr!("CARGADOR", "MAGAZINE"),
                base_magazine as f32,
                magazine as f32,
                Format::Whole,
                false,
            ));
        }
        if !melee && let (Some(base_reload), Some(reload)) = (base.reload, stats.reload) {
            attribute_rows.push(weapon_row(
                tr!("RECARGA", "RELOAD"),
                base_reload,
                reload,
                Format::Seconds,
                true,
            ));
        }

        let mut dps_rows = vec![weapon_row(
            tr!("GOLPE MEDIO", "AVERAGE HIT"),
            base.average_hit,
            stats.average_hit,
            Format::Number,
            false,
        )];
        dps_rows.push(weapon_row(
            tr!("DPS RÁFAGA", "BURST DPS"),
            base.burst_dps,
            stats.burst_dps,
            Format::Number,
            false,
        ));
        if !melee {
            dps_rows.push(weapon_row(
                tr!("DPS SOSTENIDO", "SUSTAINED DPS"),
                base.sustained_dps,
                stats.sustained_dps,
                Format::Number,
                false,
            ));
        }
        dps_rows.push(weapon_row(
            tr!("ESTADO/S", "STATUS/S"),
            base.status_per_second,
            stats.status_per_second,
            Format::Factor,
            false,
        ));

        let mut panel = div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(register(
                tr!("ESTADÍSTICAS · ARMA", "STATS · WEAPON"),
                9.,
                palette().gold,
            ))
            .child(section(tr!("DAÑO", "DAMAGE"), grid(damage_rows)))
            .child(section(
                tr!("ATRIBUTOS", "ATTRIBUTES"),
                grid(attribute_rows),
            ))
            .child(section(tr!("GOLPE Y DPS", "HIT & DPS"), grid(dps_rows)));

        if !stats.conditional.is_empty() {
            let count = stats.conditional.len();
            let open = self.stats_ui.conditional_open;
            let mut block = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(register(
                            tr!("CONDICIONALES", "CONDITIONAL"),
                            9.,
                            palette().gold_dim,
                        ))
                        .child(div().flex_1())
                        .child(
                            chip(
                                "stats-weapon-conditional",
                                trf!("MOSTRAR · {}", "SHOW · {}", count),
                                open,
                            )
                            .on_click(cx.listener(
                                move |v, _, _, cx| {
                                    v.stats_ui.conditional_open = !open;
                                    cx.notify()
                                },
                            )),
                        ),
                )
                .child(register(
                    tr!("TEXTO DEL JUEGO SIN TRADUCIR", "UNTRANSLATED GAME TEXT"),
                    7.,
                    palette().platinum_deep,
                ));
            if open {
                block = block.child(
                    div().flex().flex_col().gap(px(4.)).children(
                        shown_conditional(&stats.conditional, build, data)
                            .into_iter()
                            .map(|line| {
                                div()
                                    .min_w_0()
                                    .py(px(4.))
                                    .px(px(10.))
                                    .bg(rgb(palette().plate))
                                    .child(wrapped(line, 9., palette().platinum_dim))
                            }),
                    ),
                );
            }
            panel = panel.child(block);
        }

        if !weapon.attacks.is_empty() {
            let count = weapon.attacks.len();
            let open = self.stats_ui.attacks_open;
            let mut block = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(register(
                            tr!("OTROS ATAQUES · SIN MODS", "OTHER ATTACKS · UNMODDED"),
                            9.,
                            palette().gold_dim,
                        ))
                        .child(div().flex_1())
                        .child(
                            chip(
                                "stats-weapon-attacks",
                                trf!("MOSTRAR · {}", "SHOW · {}", count),
                                open,
                            )
                            .on_click(cx.listener(
                                move |v, _, _, cx| {
                                    v.stats_ui.attacks_open = !open;
                                    cx.notify()
                                },
                            )),
                        ),
                )
                .child(register(
                    tr!("TEXTO DEL JUEGO SIN TRADUCIR", "UNTRANSLATED GAME TEXT"),
                    7.,
                    palette().platinum_deep,
                ));
            if open {
                block = block.child(
                    div().flex().flex_col().gap(px(4.)).children(
                        weapon
                            .attacks
                            .iter()
                            .map(|attack| attack_row(attack, melee)),
                    ),
                );
            }
            panel = panel.child(block);
        }
        panel
    }
}

/// The stats panel UI state. Kept here so this module owns it; `BuildsView` only holds it.
pub(super) struct StatsState {
    /// Whether the weapon's conditional mod lines are listed.
    conditional_open: bool,
    /// Whether the weapon's other attacks are listed.
    attacks_open: bool,
}

impl Default for StatsState {
    fn default() -> Self {
        Self {
            conditional_open: false,
            attacks_open: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Format, SlotId, calc, improves, issue_text};
    use crate::i18n::{self, Lang};

    #[test]
    fn weapon_formats_group_and_keep_one_decimal() {
        i18n::apply(Lang::En);
        assert_eq!(Format::Number.value(1043.252), "1,043.3");
        assert_eq!(Format::Number.value(100.0), "100");
        assert_eq!(Format::Number.delta(746.5), "+746.5");
        assert_eq!(Format::Percent1.value(0.25), "25.0%");
        assert_eq!(Format::Percent1.delta(0.15), "+15.0%");
        assert_eq!(Format::Rate.value(8.0), "8/s");
        assert_eq!(Format::Seconds.value(2.0), "2 s");
        assert_eq!(Format::Seconds.delta(-0.5), "−0.5 s");
        assert_eq!(Format::Factor.value(1.9), "1.9");
        assert_eq!(Format::Multiplier.value(2.0), "2.0x");
        assert_eq!(Format::Multiplier.delta(-0.4), "−0.4x");
        assert!(Format::Percent1.changed(0.001));
        assert!(!Format::Percent1.changed(0.0004));
        i18n::apply(Lang::Es);
        assert_eq!(Format::Number.value(1043.252), "1.043,3");
        assert_eq!(Format::Percent1.value(0.25), "25,0%");
        assert_eq!(Format::Seconds.value(2.0), "2 s");
    }

    #[test]
    fn a_lower_reload_is_an_improvement() {
        assert!(improves(-0.3, true));
        assert!(!improves(0.3, true));
        assert!(improves(0.3, false));
        assert!(!improves(-0.3, false));
    }

    #[test]
    fn an_item_mismatch_is_worded_without_a_warframe() {
        i18n::apply(Lang::En);
        let text = issue_text(&calc::Issue::NotForFrame(SlotId::General(0)));
        assert_eq!(text, "SLOT 1: not for this item");
        i18n::apply(Lang::Es);
        let text = issue_text(&calc::Issue::NotForFrame(SlotId::General(0)));
        assert_eq!(text, "RANURA 1: no es para este objeto");
    }
}
