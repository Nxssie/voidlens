use crate::desktop::{mark, palette};
use gpui::{prelude::*, *};

use super::Row;

const ATTRIBUTE_WIDTH: f32 = 84.;
const DELTA_WIDTH: f32 = 52.;
const COLUMN_GAP: f32 = 6.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Percent,
    Seconds,
    Meters,
    Flat,
    Multiplier,
}

#[derive(Debug, Clone, PartialEq)]
struct Number {
    value: f64,
    unit: Unit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Attribute,
    Fusion,
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cell {
    text: String,
    missing: bool,
    negative: bool,
}

impl Cell {
    fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            missing: false,
            negative: false,
        }
    }

    fn missing(negative: bool) -> Self {
        Self {
            text: "—".into(),
            missing: true,
            negative,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MatrixRow {
    label: String,
    left: Cell,
    right: Cell,
    delta: String,
    kind: RowKind,
}

fn parse_number(raw: &str) -> Option<Number> {
    let raw = raw.trim();
    let with_unit = |suffix: &str, unit: Unit| {
        raw.strip_suffix(suffix)
            .and_then(parse_finite)
            .map(|value| Number { value, unit })
    };
    if raw.ends_with('%') {
        return with_unit(" %", Unit::Percent);
    }
    if raw.ends_with('s') {
        return with_unit(" s", Unit::Seconds);
    }
    if raw.ends_with('m') {
        return with_unit(" m", Unit::Meters);
    }
    if let Some(rest) = raw.strip_prefix('×') {
        return parse_finite(rest).map(|value| Number {
            value,
            unit: Unit::Multiplier,
        });
    }
    parse_finite(raw).map(|value| Number {
        value,
        unit: Unit::Flat,
    })
}

fn parse_finite(raw: &str) -> Option<f64> {
    let normalized = raw.trim().replace('−', "-");
    let value = normalized.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn format_delta(diff: f64, unit: Unit) -> String {
    let (decimals, suffix): (usize, &str) = match unit {
        Unit::Percent => (1, " pp"),
        Unit::Seconds => (1, " s"),
        Unit::Meters => (1, " m"),
        Unit::Flat => (1, ""),
        Unit::Multiplier => (2, " ×"),
    };
    let scale = 10_f64.powi(decimals as i32);
    let rounded = (diff * scale).round() / scale;
    if rounded == 0. {
        format!("{:.*}{suffix}", decimals, 0.)
    } else {
        format!("{:+.*}{suffix}", decimals, rounded)
    }
}

fn trait_name(tag: &str) -> &str {
    tag.trim_start_matches(['+', '−', '-']).trim()
}

fn is_negative_tag(tag: &str) -> bool {
    tag.trim_start().starts_with(['−', '-'])
}

fn find_trait(row: &Row, name: &str) -> Option<usize> {
    row.detail
        .traits
        .iter()
        .position(|tag| trait_name(tag) == name)
}

fn trait_cell(row: &Row, index: Option<usize>) -> Cell {
    let Some(index) = index else {
        return Cell::missing(false);
    };
    let negative = row
        .detail
        .traits
        .get(index)
        .is_some_and(|tag| is_negative_tag(tag));
    match row.detail.values.get(index).and_then(Option::as_deref) {
        Some(value) if !value.trim().is_empty() => {
            let mut cell = Cell::text(value);
            cell.negative = negative;
            cell
        }
        _ => Cell::missing(negative),
    }
}

fn attribute_rows(left: &Row, right: &Row) -> Vec<MatrixRow> {
    let mut names = Vec::new();
    for row in [left, right] {
        for tag in &row.detail.traits {
            let name = trait_name(tag);
            if !name.is_empty() && !names.iter().any(|known| known == name) {
                names.push(name.to_owned());
            }
        }
    }
    names
        .into_iter()
        .map(|name| {
            let left_index = find_trait(left, &name);
            let right_index = find_trait(right, &name);
            let left_cell = trait_cell(left, left_index);
            let right_cell = trait_cell(right, right_index);
            let delta = match (left_index, right_index) {
                (Some(_), None) => tr!("solo izq.", "left only").into(),
                (None, Some(_)) => tr!("solo der.", "right only").into(),
                (Some(li), Some(ri)) => {
                    let lhs = left
                        .detail
                        .values
                        .get(li)
                        .and_then(Option::as_deref)
                        .and_then(parse_number);
                    let rhs = right
                        .detail
                        .values
                        .get(ri)
                        .and_then(Option::as_deref)
                        .and_then(parse_number);
                    match (lhs, rhs) {
                        (Some(lhs), Some(rhs)) if lhs.unit == rhs.unit => {
                            format_delta(lhs.value - rhs.value, lhs.unit)
                        }
                        _ => "—".into(),
                    }
                }
                (None, None) => "—".into(),
            };
            MatrixRow {
                label: crate::rivens::stat_label(&name),
                left: left_cell,
                right: right_cell,
                delta,
                kind: RowKind::Attribute,
            }
        })
        .collect()
}

fn fusion_results(row: &Row) -> Vec<&'static str> {
    let mut results: Vec<&'static str> = Vec::new();
    for recipe in row.suggestions() {
        if !results.contains(&recipe.3) {
            results.push(recipe.3);
        }
    }
    results
}

fn same_results(left: &[&str], right: &[&str]) -> bool {
    left.len() == right.len() && left.iter().all(|result| right.contains(result))
}

fn fusion_row(left: &Row, right: &Row) -> MatrixRow {
    let lhs = fusion_results(left);
    let rhs = fusion_results(right);
    let delta = match (lhs.is_empty(), rhs.is_empty()) {
        (true, true) => "—",
        (false, true) => tr!("solo izq.", "left only"),
        (true, false) => tr!("solo der.", "right only"),
        (false, false) if same_results(&lhs, &rhs) => tr!("igual", "same"),
        (false, false) => tr!("difiere", "differs"),
    };
    let show = |results: &[&str]| {
        results
            .iter()
            .map(|result| crate::rivens::stat_label(result))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    MatrixRow {
        label: tr!("Fusiones", "Splices").into(),
        left: if lhs.is_empty() {
            Cell::missing(false)
        } else {
            Cell::text(show(&lhs))
        },
        right: if rhs.is_empty() {
            Cell::missing(false)
        } else {
            Cell::text(show(&rhs))
        },
        delta: delta.into(),
        kind: RowKind::Fusion,
    }
}

fn signed_integer(diff: i128) -> String {
    if diff == 0 {
        "0".into()
    } else {
        format!("{diff:+}")
    }
}

fn polarity_label(value: &str) -> &str {
    match value {
        "AP_ATTACK" => "Madurai",
        "AP_DEFENSE" => "Vazarin",
        "AP_TACTIC" => "Naramon",
        "AP_ANY" => tr!("Sin polaridad", "No polarity"),
        other => other,
    }
}

fn metadata_rows(left: &Row, right: &Row) -> Vec<MatrixRow> {
    let rank_delta = signed_integer(i128::from(left.rank) - i128::from(right.rank));
    let rolls = (left.detail.rolls, right.detail.rolls);
    let rolls_delta = match rolls {
        (Some(lhs), Some(rhs)) => signed_integer(i128::from(lhs) - i128::from(rhs)),
        _ => "—".into(),
    };
    let left_polarity = left.detail.polarity.as_deref().filter(|s| !s.is_empty());
    let right_polarity = right.detail.polarity.as_deref().filter(|s| !s.is_empty());
    let polarity_delta = match (left_polarity, right_polarity) {
        (Some(lhs), Some(rhs)) => {
            if polarity_label(lhs) == polarity_label(rhs) {
                tr!("igual", "same")
            } else {
                tr!("difiere", "differs")
            }
        }
        _ => "—",
    };
    let mastery = (left.detail.mastery, right.detail.mastery);
    let mastery_delta = match mastery {
        (Some(lhs), Some(rhs)) => signed_integer(i128::from(lhs) - i128::from(rhs)),
        _ => "—".into(),
    };
    vec![
        MatrixRow {
            label: tr!("Rango", "Rank").into(),
            left: Cell::text(format!("{}/8", left.rank)),
            right: Cell::text(format!("{}/8", right.rank)),
            delta: rank_delta,
            kind: RowKind::Meta,
        },
        MatrixRow {
            label: tr!("Ciclos", "Cycles").into(),
            left: rolls
                .0
                .map(|rolls| Cell::text(rolls.to_string()))
                .unwrap_or_else(|| Cell::missing(false)),
            right: rolls
                .1
                .map(|rolls| Cell::text(rolls.to_string()))
                .unwrap_or_else(|| Cell::missing(false)),
            delta: rolls_delta,
            kind: RowKind::Meta,
        },
        MatrixRow {
            label: tr!("Polaridad", "Polarity").into(),
            left: left_polarity
                .map(|polarity| Cell::text(polarity_label(polarity)))
                .unwrap_or_else(|| Cell::missing(false)),
            right: right_polarity
                .map(|polarity| Cell::text(polarity_label(polarity)))
                .unwrap_or_else(|| Cell::missing(false)),
            delta: polarity_delta.into(),
            kind: RowKind::Meta,
        },
        MatrixRow {
            label: "MR".into(),
            left: mastery
                .0
                .map(|mastery| Cell::text(mastery.to_string()))
                .unwrap_or_else(|| Cell::missing(false)),
            right: mastery
                .1
                .map(|mastery| Cell::text(mastery.to_string()))
                .unwrap_or_else(|| Cell::missing(false)),
            delta: mastery_delta,
            kind: RowKind::Meta,
        },
    ]
}

fn matrix_rows(left: &Row, right: &Row) -> Vec<MatrixRow> {
    let mut rows = attribute_rows(left, right);
    rows.push(fusion_row(left, right));
    rows.extend(metadata_rows(left, right));
    rows
}

fn kind_label(class: &str) -> &str {
    crate::rivens::kind_label(class)
}

fn heading(left: &Row, right: &Row) -> String {
    let kind = kind_label(&left.class);
    match (
        left.detail.weapon.as_deref(),
        right.detail.weapon.as_deref(),
    ) {
        (Some(lhs), Some(rhs)) if lhs.eq_ignore_ascii_case(rhs) && !lhs.is_empty() => {
            format!("{} · {kind}", crate::names::item(lhs))
        }
        (Some(lhs), None) if !lhs.is_empty() => format!("{} · {kind}", crate::names::item(lhs)),
        (None, Some(rhs)) if !rhs.is_empty() => format!("{} · {kind}", crate::names::item(rhs)),
        _ => kind.to_owned(),
    }
}

fn text(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    mark(text, size, color).whitespace_normal().min_w_0()
}

fn value_color(row: &MatrixRow, cell: &Cell) -> u32 {
    let p = palette();
    if cell.missing {
        p.platinum_deep
    } else {
        match row.kind {
            RowKind::Attribute if cell.negative => p.gold,
            RowKind::Attribute => p.platinum,
            RowKind::Fusion => p.gold,
            RowKind::Meta => p.platinum,
        }
    }
}

fn delta_color(delta: &str) -> u32 {
    let p = palette();
    if delta == "—" {
        p.platinum_deep
    } else {
        p.platinum_dim
    }
}

fn column_header(label: &'static str, color: u32) -> Div {
    text(label, 11., color).font_weight(FontWeight::BOLD)
}

fn matrix_row(row: MatrixRow) -> Div {
    let p = palette();
    let left_color = value_color(&row, &row.left);
    let right_color = value_color(&row, &row.right);
    let delta_color = delta_color(&row.delta);
    div()
        .flex()
        .items_start()
        .gap(px(COLUMN_GAP))
        .py(px(4.))
        .border_b_1()
        .border_color(rgb(p.rule))
        .child(
            text(row.label, 12., p.platinum_dim)
                .w(px(ATTRIBUTE_WIDTH))
                .flex_none(),
        )
        .child(text(row.left.text, 12., left_color).flex_1().min_w_0())
        .child(
            text(row.delta, 11., delta_color)
                .w(px(DELTA_WIDTH))
                .flex_none()
                .text_center(),
        )
        .child(text(row.right.text, 12., right_color).flex_1().min_w_0())
}

/// One attribute's two sides one over the other, for a narrow inspector.
fn stacked_row(row: MatrixRow) -> Div {
    let p = palette();
    let left_color = value_color(&row, &row.left);
    let right_color = value_color(&row, &row.right);
    let delta_color = delta_color(&row.delta);
    let side = |label: &'static str, cell: &Cell, color: u32| {
        div()
            .flex()
            .items_start()
            .gap(px(COLUMN_GAP))
            .child(text(label, 10., p.platinum_deep).w(px(32.)).flex_none())
            .child(text(cell.text.clone(), 12., color).flex_1().min_w_0())
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .py(px(4.))
        .border_b_1()
        .border_color(rgb(p.rule))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(COLUMN_GAP))
                .child(text(row.label, 12., p.platinum_dim).flex_1().min_w_0())
                .child(text(row.delta.clone(), 11., delta_color).flex_none()),
        )
        .child(side(tr!("Izq.", "Left"), &row.left, left_color))
        .child(side(tr!("Der.", "Right"), &row.right, right_color))
}

/// Inspector panel comparing two Rivens of the same weapon. A narrow inspector stacks each
/// attribute's two sides instead of setting the matrix side by side.
pub(super) fn panel(left: &super::Row, right: &super::Row, width: f32) -> gpui::Div {
    let p = palette();
    let heading = heading(left, right);
    let rows = matrix_rows(left, right);
    let wide = width >= 560.;
    let mut table = div().flex().flex_col().w_full().min_w_0();
    if wide {
        table = table.child(
            div()
                .flex()
                .items_end()
                .gap(px(COLUMN_GAP))
                .pb(px(5.))
                .border_b_1()
                .border_color(rgb(p.rule))
                .child(
                    column_header(tr!("Atributo", "Attribute"), p.platinum_deep)
                        .w(px(ATTRIBUTE_WIDTH))
                        .flex_none(),
                )
                .child(
                    column_header(tr!("Izq.", "Left"), p.platinum_deep)
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    column_header("Δ", p.platinum_deep)
                        .w(px(DELTA_WIDTH))
                        .flex_none()
                        .text_center(),
                )
                .child(
                    column_header(tr!("Der.", "Right"), p.platinum_deep)
                        .flex_1()
                        .min_w_0(),
                ),
        );
        for row in rows {
            table = table.child(matrix_row(row));
        }
    } else {
        for row in rows {
            table = table.child(stacked_row(row));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .w_full()
        .min_w_0()
        .px(px(12.))
        .py(px(10.))
        .bg(rgb(p.well))
        .border_y_1()
        .border_color(rgb(p.rule_control))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(
                    text(tr!("Comparación directa", "Direct comparison"), 11., p.gold)
                        .font_weight(FontWeight::BOLD),
                )
                .child(text(heading, 14., p.platinum).font_weight(FontWeight::BOLD)),
        )
        .child(text(
            tr!(
                "Δ = izquierda − derecha · pp = puntos porcentuales",
                "Δ = left − right · pp = percentage points"
            ),
            11.,
            p.platinum_deep,
        ))
        .child(table)
}

#[cfg(test)]
mod tests {
    use super::super::Row;
    use super::{
        MatrixRow, Number, Unit, attribute_rows, format_delta, fusion_row, heading, matrix_rows,
        metadata_rows, parse_number,
    };
    use crate::rivens::Detail;

    fn row() -> Row {
        Row {
            class: "Rifle Riven Mod".into(),
            rank: 8,
            qty: 1,
            used: 0,
            raw: false,
            single: true,
            detail: Detail {
                weapon: Some("Phenmor".into()),
                group: "group".into(),
                rolls: Some(10),
                mastery: Some(12),
                polarity: Some("AP_ATTACK".into()),
                ..Default::default()
            },
        }
    }

    fn with_traits(traits: &[&str], values: &[Option<&str>]) -> Row {
        let mut row = row();
        row.detail.traits = traits.iter().map(|tag| (*tag).into()).collect();
        row.detail.values = values
            .iter()
            .map(|value| value.map(str::to_owned))
            .collect();
        row
    }

    fn find<'a>(rows: &'a [MatrixRow], label: &str) -> &'a MatrixRow {
        rows.iter()
            .find(|row| row.label == label)
            .unwrap_or_else(|| panic!("missing row {label}"))
    }

    #[test]
    fn parses_reliable_values_and_units() {
        assert_eq!(
            parse_number("+109.1 %"),
            Some(Number {
                value: 109.1,
                unit: Unit::Percent
            })
        );
        assert_eq!(
            parse_number("−50.0 %"),
            Some(Number {
                value: -50.,
                unit: Unit::Percent
            })
        );
        assert_eq!(
            parse_number("-50.0 %"),
            Some(Number {
                value: -50.,
                unit: Unit::Percent
            })
        );
        assert_eq!(
            parse_number("+1.2 s"),
            Some(Number {
                value: 1.2,
                unit: Unit::Seconds
            })
        );
        assert_eq!(
            parse_number("-0.4 m"),
            Some(Number {
                value: -0.4,
                unit: Unit::Meters
            })
        );
        assert_eq!(
            parse_number("+0.5"),
            Some(Number {
                value: 0.5,
                unit: Unit::Flat
            })
        );
        assert_eq!(
            parse_number("×1.25"),
            Some(Number {
                value: 1.25,
                unit: Unit::Multiplier
            })
        );
        assert_eq!(parse_number("—"), None);
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("NaN %"), None);
        assert_eq!(parse_number("inf s"), None);
        assert_eq!(
            parse_number("12.0"),
            Some(Number {
                value: 12.,
                unit: Unit::Flat
            })
        );
    }

    #[test]
    fn aligns_attributes_by_name_and_deltas_only_when_units_match() {
        let left = with_traits(
            &["+Daño", "+Multidisparo", "−Zoom"],
            &[Some("+205.1 %"), Some("+109.1 %"), None],
        );
        let right = with_traits(
            &["+Daño", "+Cadencia", "−Zoom"],
            &[Some("+150.0 %"), Some("+74.8 %"), Some("-30.0 %")],
        );
        let rows = attribute_rows(&left, &right);
        assert_eq!(
            rows.iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            ["Daño", "Multidisparo", "Zoom", "Cadencia"]
        );

        let damage = find(&rows, "Daño");
        assert_eq!(damage.delta, "+55.1 pp");
        assert_eq!(damage.left.text, "+205.1 %");
        assert_eq!(damage.right.text, "+150.0 %");

        let multishot = find(&rows, "Multidisparo");
        assert_eq!(multishot.left.text, "+109.1 %");
        assert!(multishot.right.missing);
        assert_eq!(multishot.delta, "solo izq.");

        let fire_rate = find(&rows, "Cadencia");
        assert!(fire_rate.left.missing);
        assert_eq!(fire_rate.right.text, "+74.8 %");
        assert_eq!(fire_rate.delta, "solo der.");

        let zoom = find(&rows, "Zoom");
        assert!(zoom.left.missing);
        assert!(zoom.left.negative);
        assert_eq!(zoom.right.text, "-30.0 %");
        assert_eq!(zoom.delta, "—");
    }

    #[test]
    fn skips_deltas_for_incompatible_units_and_unreliable_values() {
        let left = with_traits(
            &["+Daño", "+Alcance", "+Crítico", "+Plano"],
            &[
                Some("+50.0 %"),
                Some("+1.0 m"),
                Some("+10.0 %"),
                Some("+0.5"),
            ],
        );
        let right = with_traits(
            &["+Daño", "+Alcance", "+Crítico", "+Plano"],
            &[Some("+1.2 s"), Some("+0.5 m"), None, Some("+0.2")],
        );
        let rows = attribute_rows(&left, &right);

        let damage = find(&rows, "Daño");
        assert_eq!(damage.delta, "—");
        assert_eq!(damage.left.text, "+50.0 %");
        assert_eq!(damage.right.text, "+1.2 s");

        let range = find(&rows, "Alcance");
        assert_eq!(range.delta, "+0.5 m");

        let crit = find(&rows, "Crítico");
        assert_eq!(crit.delta, "—");
        assert!(crit.right.missing);

        let flat = find(&rows, "Plano");
        assert_eq!(flat.delta, "+0.3");
    }

    #[test]
    fn formats_deltas_without_negative_zero() {
        assert_eq!(format_delta(0.0, Unit::Percent), "0.0 pp");
        assert_eq!(format_delta(-0.04, Unit::Percent), "0.0 pp");
        assert_eq!(format_delta(-12.34, Unit::Percent), "-12.3 pp");
        assert_eq!(format_delta(0.25, Unit::Multiplier), "+0.25 ×");
    }

    #[test]
    fn compares_fusions_using_row_suggestions() {
        let left = with_traits(&["+Daño", "+Zoom"], &[Some("+100.0 %"), Some("+50.0 %")]);
        let right = with_traits(
            &["+Cadencia", "+Toxina"],
            &[Some("+60.0 %"), Some("+80.0 %")],
        );
        let row = fusion_row(&left, &right);
        assert_eq!(row.left.text, "Daño a puntos débiles");
        assert!(row.right.missing);
        assert_eq!(row.delta, "solo izq.");

        let same = fusion_row(&left, &left);
        assert_eq!(same.delta, "igual");

        let none = fusion_row(&right, &right);
        assert!(none.left.missing);
        assert!(none.right.missing);
        assert_eq!(none.delta, "—");
    }

    #[test]
    fn metadata_reports_missing_fields_without_inventing_values() {
        let mut left = with_traits(&[], &[]);
        left.rank = 8;
        left.detail.rolls = Some(77);
        left.detail.mastery = Some(15);
        left.detail.polarity = Some("AP_DEFENSE".into());

        let mut right = with_traits(&[], &[]);
        right.rank = 6;
        right.detail.rolls = None;
        right.detail.mastery = None;
        right.detail.polarity = None;

        let rows = matrix_rows(&left, &right);
        let rank = find(&rows, "Rango");
        assert_eq!(rank.left.text, "8/8");
        assert_eq!(rank.right.text, "6/8");
        assert_eq!(rank.delta, "+2");

        let cycles = find(&rows, "Ciclos");
        assert_eq!(cycles.left.text, "77");
        assert!(cycles.right.missing);
        assert_eq!(cycles.delta, "—");

        let polarity = find(&rows, "Polaridad");
        assert_eq!(polarity.left.text, "Vazarin");
        assert!(polarity.right.missing);
        assert_eq!(polarity.delta, "—");

        let mastery = find(&rows, "MR");
        assert_eq!(mastery.left.text, "15");
        assert!(mastery.right.missing);
        assert_eq!(mastery.delta, "—");

        right.detail.rolls = Some(72);
        right.detail.mastery = Some(11);
        right.detail.polarity = Some("AP_TACTIC".into());
        let rows = metadata_rows(&left, &right);
        assert_eq!(find(&rows, "Ciclos").delta, "+5");
        assert_eq!(find(&rows, "MR").delta, "+4");
        assert_eq!(find(&rows, "Polaridad").delta, "difiere");
        assert_eq!(find(&rows, "Polaridad").right.text, "Naramon");
    }

    #[test]
    fn heading_names_same_weapon_and_falls_back_to_class() {
        let left = row();
        let right = row();
        assert_eq!(heading(&left, &right), "Phenmor · Rifle");

        let mut left = with_traits(&[], &[]);
        let mut right = row();
        right.detail.weapon = None;
        left.detail.weapon = None;
        assert_eq!(heading(&left, &right), "Rifle");
    }
}
