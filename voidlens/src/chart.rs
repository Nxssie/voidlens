//! Panel lateral de detalle: precio, gráfica de 90 días y recomendación de venta.
//!
//! `detail` compone un panel de 324 px de ancho. La gráfica se pinta con `gpui::canvas` y
//! `PathBuilder`; la geometría vive en funciones puras para poder probarla sin abrir ventana.

use crate::desktop::{self as theme, REGISTER, Theme, current, palette};
use gpui::{
    Bounds, Div, FontWeight, ParentElement, PathBuilder, Pixels, Point, Styled, StyledImage,
    Window, canvas, div, point, prelude::*, px, relative, rgb, rgba,
};
use warframe_acquisition::{SellAdvice, SellReason, SellVerdict};

const PANEL_WIDTH: f32 = 324.;

const CHART_HEIGHT: f32 = 92.;

pub struct Portrait<'a> {
    pub name: &'a str,
    pub image: Option<std::sync::Arc<gpui::Image>>,
    pub quantity: u32,
    pub ducats: Option<u32>,
    /// A window docked beside the game: the panel takes the full width under the list.
    pub narrow: bool,
}

/// Panel de detalle de una pieza. `price` manda sobre `advice.current` cuando existe.
pub fn detail(
    portrait: Portrait<'_>,
    price: Option<u32>,
    advice: Option<&SellAdvice>,
    loading: bool,
    failed: bool,
    vaulted: Option<bool>,
    lowest: Option<Option<u32>>,
) -> (Div, Div) {
    let narrow = portrait.narrow;
    let price = price.filter(|price| *price > 0);
    let reference = price.or_else(|| advice.map(|advice| advice.current));
    let history = advice
        .map(|advice| advice.history.as_slice())
        .unwrap_or(&[]);
    let chart = if history.len() >= 2 {
        history_chart(history, reference)
    } else {
        placeholder_chart(loading, failed)
    };

    let orokin = current() == Theme::Orokin;
    let portrait_view = header(&portrait, vaulted, narrow);
    let prices = div()
        .flex()
        .justify_around()
        .items_center()
        .py(px(9.))
        .border_y_1()
        .border_color(rgb(palette().rule_control))
        .child(price_block(price, advice, loading))
        .when_some(portrait.ducats, |row, d| {
            row.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.))
                    .child(theme::register(
                        tr!("Ducados por pieza", "Ducats per part"),
                        11.,
                        palette().platinum_dim,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::mark(d.to_string(), 24., palette().gold))
                            .child(
                                gpui::img(theme::DUCAT_MARK.clone())
                                    .size(px(21.))
                                    .object_fit(gpui::ObjectFit::Contain),
                            ),
                    ),
            )
        });
    let analysis = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .min_w_0()
        .child(chart)
        .child(recommendation(advice, loading, failed, lowest))
        .child(footer(vaulted, loading));
    if orokin {
        let hero = div().flex().flex_col().items_center();
        let hero = if narrow {
            hero.child(portrait_view.w_full()).child(prices.w_full())
        } else {
            hero.child(portrait_view.w(px(520.)))
                .child(prices.w(px(440.)))
        };
        return (hero, analysis);
    }
    let panel = div()
        .flex()
        .flex_col()
        .when(narrow, |x| x.w_full().p(px(12.)).gap(px(8.)))
        .when(!narrow, |x| {
            x.w(px(PANEL_WIDTH)).flex_none().p(px(14.)).gap(px(10.))
        })
        .when(current() == Theme::Tenno, |x| x.bg(rgb(palette().plate)))
        .when(current() == Theme::Orbiter, |x| {
            x.bg(gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(rgba(0x040d1600), 0.),
                gpui::linear_color_stop(rgba(0x040d16cc), 0.66),
            ))
        })
        .child(portrait_view)
        .child(prices)
        .child(analysis);
    (panel, div())
}

fn header(portrait: &Portrait, vaulted: Option<bool>, narrow: bool) -> Div {
    let (label, color) = vault_badge(vaulted);
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(REGISTER)
                        .text_size(px(11.))
                        .text_color(rgb(palette().gold))
                        .child(trf!(
                            "En tu inventario  × {}",
                            "In your inventory  × {}",
                            portrait.quantity
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().w(px(5.)).h(px(5.)).rounded_full().bg(rgb(color)))
                        .child(
                            div()
                                .font_family(REGISTER)
                                .text_size(px(11.))
                                .text_color(rgb(color))
                                .child(label),
                        ),
                ),
        )
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .h(px(if narrow { 104. } else { 181. }))
                .child(match &portrait.image {
                    Some(art) => gpui::img(art.clone())
                        .size(px(if narrow { 96. } else { 174. }))
                        .object_fit(gpui::ObjectFit::Contain)
                        .into_any_element(),
                    None => theme::glyph(
                        crate::reward_set::glyph_for(portrait.name),
                        if narrow { 52. } else { 78. },
                        0.85,
                    ),
                }),
        )
        .child(match current() {
            Theme::Orokin => {
                theme::title(portrait.name.to_string(), if narrow { 19. } else { 25. })
                    .text_center()
            }
            Theme::Orbiter => theme::mark(
                portrait.name.to_uppercase(),
                if narrow { 18. } else { 23. },
                palette().platinum,
            )
            .font_weight(FontWeight::LIGHT)
            .text_right(),
            Theme::Tenno => {
                theme::title(portrait.name.to_string(), if narrow { 18. } else { 24. }).text_left()
            }
        })
}

fn price_block(price: Option<u32>, advice: Option<&SellAdvice>, loading: bool) -> Div {
    let (value, label, color) = match price {
        Some(price) => (
            price.to_string(),
            tr!("Precio de referencia", "Reference price"),
            palette().platinum,
        ),
        None if loading => (
            "—".to_owned(),
            tr!("Cargando precio", "Loading price"),
            palette().platinum_deep,
        ),
        None => match advice {
            Some(advice) => (
                advice.current.to_string(),
                tr!("Último cierre", "Last close"),
                palette().platinum,
            ),
            None => (
                "—".to_owned(),
                tr!("Precio de referencia", "Reference price"),
                palette().platinum_deep,
            ),
        },
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.))
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().platinum_deep))
                .child(label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(theme::mark(value, 24., color))
                .child(
                    gpui::img(theme::PLATINUM_MARK.clone())
                        .flex_none()
                        .w(px(25.))
                        .h(px(24.))
                        .object_fit(gpui::ObjectFit::Contain),
                ),
        )
}

fn history_chart(history: &[u32], reference: Option<u32>) -> Div {
    let range = chart_range(history, reference);
    let values = history.to_vec();
    let days = history.len();
    let min = history.iter().copied().min().unwrap_or(0);
    let max = history.iter().copied().max().unwrap_or(0);
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(chart_header(days, Some((min, max))))
        .child(
            div().w_full().h(px(CHART_HEIGHT)).child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        paint_chart(window, bounds, &values, reference, range)
                    },
                )
                .size_full(),
            ),
        )
        .child(chart_legend(min, max, reference))
}

fn placeholder_chart(loading: bool, failed: bool) -> Div {
    let (title, detail) = if failed {
        (
            tr!("Historial no disponible", "History unavailable"),
            tr!(
                "Selecciona la pieza para reintentar",
                "Select the part to retry"
            ),
        )
    } else if loading {
        (
            tr!("Cargando historial…", "Loading history…"),
            tr!(
                "Consultando 90 días de ventas cerradas",
                "Checking 90 days of closed sales"
            ),
        )
    } else {
        (
            tr!("Sin historial de mercado", "No market history"),
            tr!(
                "Hacen falta 14 días de ventas cerradas",
                "14 days of closed sales are needed"
            ),
        )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(chart_header(90, None))
        .child(
            div()
                .w_full()
                .h(px(CHART_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(palette().well))
                .border_1()
                .border_color(rgb(palette().rule))
                .child(
                    div()
                        .font_family(REGISTER)
                        .text_size(px(11.))
                        .text_color(rgb(palette().platinum_deep))
                        .child(title),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(REGISTER)
                        .text_size(px(11.))
                        .text_color(rgb(palette().platinum_deep))
                        .child(detail),
                )
                .child(
                    div()
                        .font_family(REGISTER)
                        .text_size(px(11.))
                        .text_color(rgb(palette().platinum_deep))
                        .child(tr!("90 días", "90 days")),
                ),
        )
}

fn chart_header(days: usize, extremes: Option<(u32, u32)>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().platinum_deep))
                .child(if extremes.is_some() {
                    trf!("{days} DÍAS CON VENTAS", "{days} DAYS WITH SALES")
                } else {
                    tr!("HISTÓRICO · 90 DÍAS", "HISTORY · 90 DAYS").into()
                }),
        )
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().platinum_deep))
                .child(extremes.map_or_else(String::new, |(min, max)| format!("{min}–{max} pl"))),
        )
}

fn chart_legend(min: u32, max: u32, reference: Option<u32>) -> Div {
    let reference = reference.map_or_else(
        || tr!("sin referencia", "no reference").to_owned(),
        |price| trf!("ref. {price} pl", "ref. {price} pl"),
    );
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().platinum_deep))
                .child(trf!("mín {min} pl", "min {min} pl")),
        )
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().gold))
                .child(reference),
        )
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().platinum_deep))
                .child(trf!("máx {max} pl", "max {max} pl")),
        )
}

/// The verdict, its reason and, once asked, the cheapest seller in the game right now: the price
/// to match to sell at once. `lowest` is `Some(None)` when nobody in the game is selling.
fn recommendation(
    advice: Option<&SellAdvice>,
    loading: bool,
    failed: bool,
    lowest: Option<Option<u32>>,
) -> Div {
    let (title, color, body) = match advice {
        Some(advice) => (
            advice_title(advice.verdict),
            advice_color(advice.verdict),
            advice_reason(advice),
        ),
        None if failed => (
            tr!("Sin recomendación", "No recommendation"),
            palette().platinum_deep,
            tr!(
                "No se pudo consultar o guardar el historial de mercado.",
                "Could not read or save the market history."
            )
            .to_owned(),
        ),
        None if loading => (
            tr!("Cargando historial", "Loading history"),
            palette().platinum_deep,
            tr!(
                "Consultando el precio y los últimos 90 días de ventas cerradas.",
                "Checking the price and the last 90 days of closed sales."
            )
            .to_owned(),
        ),
        None => (
            tr!("Sin datos suficientes", "Not enough data"),
            palette().platinum_deep,
            tr!(
                "Necesito al menos 14 días de ventas cerradas para recomendar.",
                "Need at least 14 days of closed sales to recommend."
            )
            .to_owned(),
        ),
    };
    let mut block = div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(title),
                )
                .child(
                    div()
                        .font_family(REGISTER)
                        .text_size(px(11.))
                        .text_color(rgb(palette().platinum_deep))
                        .child(advice.map(trend_text).unwrap_or_default()),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(palette().platinum_dim))
                .line_height(relative(1.35))
                .child(body),
        )
        .when_some(lowest, |block, lowest| {
            block.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .px(px(10.))
                    .py(px(7.))
                    .border_1()
                    .border_color(rgb(palette().rule_control))
                    .child(
                        div()
                            .font_family(REGISTER)
                            .text_size(px(12.))
                            .text_color(rgb(palette().platinum_dim))
                            .child(match lowest {
                                Some(_) => {
                                    tr!(
                                        "Venta más baja ahora, en el juego",
                                        "Lowest sale right now, in game"
                                    )
                                }
                                None => tr!(
                                    "Nadie lo vende ahora en el juego",
                                    "Nobody is selling it right now in game"
                                ),
                            }),
                    )
                    .when_some(lowest, |row, price| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(theme::mark(price.to_string(), 18., palette().gold))
                                .child(
                                    gpui::img(theme::PLATINUM_MARK.clone())
                                        .size(px(16.))
                                        .object_fit(gpui::ObjectFit::Contain),
                                ),
                        )
                    }),
            )
        });
    if let Some(advice) = advice {
        block = block.child(stats(advice));
    }
    block
}

fn stats(advice: &SellAdvice) -> Div {
    div()
        .flex()
        .gap(px(16.))
        .border_t_1()
        .border_color(rgb(palette().rule))
        .pt(px(7.))
        .child(stat(
            tr!("VENTAS / DÍA", "SALES / DAY"),
            volume_text(advice.daily_volume),
            palette().platinum,
        ))
        .child(stat(
            tr!("TENDENCIA 7 D", "7 D TREND"),
            signed_percent(advice.trend_percent),
            palette().platinum,
        ))
        .child(stat(
            tr!("OBJETIVO", "TARGET"),
            format!("{} pl", advice.good),
            palette().gold,
        ))
}

fn stat(label: &str, value: String, color: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().platinum_deep))
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .child(value),
        )
}

fn footer(vaulted: Option<bool>, loading: bool) -> Div {
    let (label, color) = match vaulted {
        Some(true) => (tr!("Fuera de rotación", "Vaulted"), palette().gold),
        Some(false) => (tr!("En rotación", "In rotation"), palette().platinum),
        None if loading => (
            tr!("Consultando rotación…", "Checking rotation…"),
            palette().platinum_deep,
        ),
        None => (
            tr!("Rotación desconocida", "Rotation unknown"),
            palette().platinum_deep,
        ),
    };
    div()
        .flex()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(rgb(palette().rule))
        .pt(px(7.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(5.)).h(px(5.)).rounded_full().bg(rgb(color)))
                .child(
                    div()
                        .font_family(REGISTER)
                        .text_size(px(11.))
                        .text_color(rgb(color))
                        .child(label),
                ),
        )
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(11.))
                .text_color(rgb(palette().platinum_deep))
                .child("warframe.market"),
        )
}

fn vault_badge(vaulted: Option<bool>) -> (&'static str, u32) {
    match vaulted {
        Some(true) => (tr!("EN BÓVEDA", "VAULTED"), palette().gold),
        Some(false) => (tr!("EN ROTACIÓN", "IN ROTATION"), palette().platinum),
        None => (tr!("SIN DATOS", "NO DATA"), palette().platinum_deep),
    }
}

fn advice_title(verdict: SellVerdict) -> &'static str {
    match verdict {
        SellVerdict::SellNow => tr!("Vende ahora", "Sell now"),
        SellVerdict::Hold => tr!("Espera", "Wait"),
        SellVerdict::Neutral => tr!("Normal", "Normal"),
    }
}

fn advice_color(verdict: SellVerdict) -> u32 {
    match verdict {
        SellVerdict::SellNow => palette().gold,
        SellVerdict::Hold => palette().platinum,
        SellVerdict::Neutral => palette().platinum_dim,
    }
}

fn advice_reason(advice: &SellAdvice) -> String {
    let percentile = advice.percentile;
    let volume = volume_text(advice.daily_volume);
    match advice.reason {
        SellReason::HighForItsHistory => trf!(
            "El {percentile} % de los días cerró a este precio o por debajo.",
            "The {percentile} % of days closed at this price or below."
        ),
        SellReason::Falling => trf!(
            "La media semanal bajó un {} % frente a los 23 días anteriores.",
            "The weekly average fell {} % versus the previous 23 days.",
            advice.trend_percent.abs()
        ),
        SellReason::SlowToSell => trf!(
            "Se vende poco ({volume} ventas al día). Un pico de precio puede quedarse sin comprador.",
            "It sells slowly ({volume} sales per day). A price spike may find no buyer."
        ),
        SellReason::LowAndVaulted => tr!(
            "El precio es bajo y sus reliquias están fuera de la rotación habitual.",
            "The price is low and its relics are out of the usual rotation."
        )
        .to_owned(),
        SellReason::LowForItsHistory => trf!(
            "Está bajo y tiene salida ({volume} ventas al día). Espera un día cerca de {} pl.",
            "It is low and moves ({volume} sales per day). Wait a day near {} pl.",
            advice.good
        ),
        SellReason::Rising => trf!(
            "Sube un {} % en la última semana. Puedes esperar a {} pl.",
            "It is up {} % in the last week. You can wait for {} pl.",
            advice.trend_percent,
            advice.good
        ),
        SellReason::Typical => tr!(
            "Precio normal en su histórico. Ni urge vender ni compensa esperar.",
            "A normal price for its history. Neither urgent to sell nor worth waiting."
        )
        .to_owned(),
    }
}

fn trend_text(advice: &SellAdvice) -> String {
    format!(
        "{} · {}",
        trend_word(advice.trend_percent),
        signed_percent(advice.trend_percent)
    )
}

fn trend_word(percent: i32) -> &'static str {
    if percent >= 10 {
        tr!("sube", "up")
    } else if percent <= -10 {
        tr!("baja", "down")
    } else {
        tr!("estable", "stable")
    }
}

fn signed_percent(percent: i32) -> String {
    format!("{}{} %", if percent > 0 { "+" } else { "" }, percent)
}

fn volume_text(volume: f32) -> String {
    crate::i18n::decimal(format!("{volume:.1}"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ValueRange {
    low: f32,
    high: f32,
}

/// Rango del eje vertical: incluye la referencia actual y deja aire arriba y abajo.
fn chart_range(history: &[u32], reference: Option<u32>) -> ValueRange {
    let mut low = history.iter().copied().min().unwrap_or(0);
    let mut high = history.iter().copied().max().unwrap_or(0);
    if let Some(reference) = reference {
        low = low.min(reference);
        high = high.max(reference);
    }
    let span = high.saturating_sub(low).max(1) as f32;
    let padding = (span * 0.08).max(0.75);
    ValueRange {
        low: (low as f32 - padding).max(0.0),
        high: high as f32 + padding,
    }
}

/// Deja un píxel a cada lado para que el trazo no se recorte en el borde del canvas.
fn plot_x(index: usize, count: usize, width: f32) -> f32 {
    let inner = (width - 2.0).max(0.0);
    let fraction = if count <= 1 {
        0.5
    } else {
        index as f32 / (count - 1) as f32
    };
    1.0 + inner * fraction
}

fn value_y(value: f32, range: ValueRange, height: f32) -> f32 {
    let fraction = ((value - range.low) / (range.high - range.low)).clamp(0.0, 1.0);
    height - fraction * height
}

fn plot_point(
    index: usize,
    count: usize,
    value: f32,
    range: ValueRange,
    width: f32,
    height: f32,
) -> (f32, f32) {
    (plot_x(index, count, width), value_y(value, range, height))
}

fn paint_chart(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    history: &[u32],
    reference: Option<u32>,
    range: ValueRange,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 2.0 || height <= 1.0 || history.len() < 2 {
        return;
    }
    let points = history
        .iter()
        .enumerate()
        .map(|(index, value)| plot_point(index, history.len(), *value as f32, range, width, height))
        .collect::<Vec<_>>();

    for step in 0..=2 {
        let y = height * step as f32 / 2.0;
        let mut grid = PathBuilder::stroke(px(1.0));
        grid.move_to(point(px(1.0), px(y)));
        grid.line_to(point(px(width - 1.0), px(y)));
        grid.translate(bounds.origin);
        if let Ok(path) = grid.build() {
            window.paint_path(path, rgb(palette().rule));
        }
    }

    if let (Some(first), Some(last)) = (points.first(), points.last()) {
        let mut area = PathBuilder::fill();
        area.move_to(point(px(first.0), px(first.1)));
        for &(x, y) in &points[1..] {
            area.line_to(point(px(x), px(y)));
        }
        area.line_to(point(px(last.0), px(height)));
        area.line_to(point(px(first.0), px(height)));
        area.close();
        area.translate(bounds.origin);
        if let Ok(path) = area.build() {
            window.paint_path(path, rgba(0xe4c78c0d));
        }

        let mut line = PathBuilder::stroke(px(1.5));
        line.move_to(point(px(first.0), px(first.1)));
        for &(x, y) in &points[1..] {
            line.line_to(point(px(x), px(y)));
        }
        line.translate(bounds.origin);
        if let Ok(path) = line.build() {
            window.paint_path(path, rgb(palette().gold));
        }

        let mut dot = PathBuilder::fill();
        dot.add_polygon(&circle(last.0, last.1, 2.5), true);
        dot.translate(bounds.origin);
        if let Ok(path) = dot.build() {
            window.paint_path(path, rgb(palette().gold));
        }
    }

    if let Some(reference) = reference {
        let y = value_y(reference as f32, range, height);
        let mut line = PathBuilder::stroke(px(1.0)).dash_array(&[px(4.0), px(3.0)]);
        line.move_to(point(px(1.0), px(y)));
        line.line_to(point(px(width - 1.0), px(y)));
        line.translate(bounds.origin);
        if let Ok(path) = line.build() {
            window.paint_path(
                path,
                gpui::Hsla::from(rgb(palette().platinum_dim)).opacity(0.65),
            );
        }
    }
}

fn circle(center_x: f32, center_y: f32, radius: f32) -> Vec<Point<Pixels>> {
    (0..16)
        .map(|step| {
            let angle = step as f32 * std::f32::consts::TAU / 16.0;
            point(
                px(center_x + radius * angle.cos()),
                px(center_y + radius * angle.sin()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_includes_the_reference_and_pads_both_sides() {
        let range = chart_range(&[10, 20], Some(30));
        assert!((range.low - 8.4).abs() < 0.001);
        assert!((range.high - 31.6).abs() < 0.001);
    }

    #[test]
    fn range_expands_flat_history_and_never_goes_below_zero() {
        let flat = chart_range(&[10, 10, 10], None);
        assert_eq!(flat.low, 9.25);
        assert_eq!(flat.high, 10.75);

        let zero = chart_range(&[0, 0], Some(0));
        assert_eq!(zero.low, 0.0);
        assert_eq!(zero.high, 0.75);
    }

    #[test]
    fn history_maps_left_to_right_and_low_to_bottom() {
        let range = ValueRange {
            low: 0.0,
            high: 100.0,
        };
        assert_eq!(plot_point(0, 3, 0.0, range, 100.0, 50.0), (1.0, 50.0));
        assert_eq!(plot_point(2, 3, 100.0, range, 100.0, 50.0), (99.0, 0.0));
        let (x, y) = plot_point(1, 3, 50.0, range, 100.0, 50.0);
        assert!((x - 50.0).abs() < 0.001);
        assert!((y - 25.0).abs() < 0.001);
    }

    #[test]
    fn a_single_day_sits_in_the_horizontal_middle() {
        assert_eq!(plot_x(0, 1, 100.0), 50.0);
    }

    #[test]
    fn formatting_is_spanish_and_signed() {
        assert_eq!(volume_text(1.46), "1,5");
        assert_eq!(signed_percent(12), "+12 %");
        assert_eq!(signed_percent(0), "0 %");
        assert_eq!(signed_percent(-14), "-14 %");
        assert_eq!(trend_word(12), "sube");
        assert_eq!(trend_word(-14), "baja");
        assert_eq!(trend_word(9), "estable");
    }
}
