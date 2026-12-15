use crate::{
    backend::Shared,
    desktop::*,
    rivens::*,
    text_field::{FieldEvent, TextField},
};
use gpui::{prelude::*, *};
use std::{fs, path::PathBuf};

struct Row {
    class: String,
    rank: u32,
    qty: u32,
    used: u32,
    raw: bool,
    detail: Detail,
}
impl Row {
    fn quote<'a>(&self, market: &'a Market) -> Option<&'a Trade> {
        let rolled = if self.raw {
            false
        } else {
            self.detail.rolls? > 0
        };
        let name = if self.raw {
            None
        } else {
            Some(self.detail.weapon.as_ref()?)
        };
        market.trades.iter().find(|t| {
            t.class == self.class
                && t.rerolled == rolled
                && match (name, &t.compatibility) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                    _ => false,
                }
        })
    }
    fn suggestions(&self) -> String {
        let melee = self.class.starts_with("Melee") || self.class.starts_with("Zaw");
        let has = |s: &str| {
            self.detail
                .traits
                .iter()
                .any(|t| t.trim_start_matches(['+', '−']) == s)
        };
        RECIPES
            .iter()
            .filter(|(kind, a, b, _)| {
                (*kind == "Todos"
                    || (!self.class.starts_with("Companion")
                        && (*kind == "Cuerpo a cuerpo") == melee))
                    && has(a)
                    && has(b)
            })
            .map(|r| r.3)
            .collect::<Vec<_>>()
            .join(" / ")
    }
}
#[derive(Default)]
struct Stock {
    rows: Vec<Row>,
    splicers: u32,
    transmuters: u32,
    used: u32,
}
fn load(dir: PathBuf, backend: Shared) -> Stock {
    let mut stock = Stock::default();
    let Some(view) = backend.view() else {
        return stock;
    };
    let c = view.collection();
    let mut details = fs::read(dir.join("rivens.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok())
        .filter(|s| Some(s.at) == c.snapshot().map(|m| m.observed_at().unix_seconds()))
        .map(|s| s.mods)
        .unwrap_or_default();
    for i in c.items() {
        let qty = i.quantity();
        if i.name() == "Riven Splicer" {
            stock.splicers += qty
        }
        if i.name() == "Riven Transmuter" {
            stock.transmuters += qty
        }
        if !is_riven(i.id()) || qty == 0 {
            continue;
        }
        let used = i.equipped().unwrap_or_default();
        stock.used += used;
        let raw = i.id().contains("/Raw");
        let mut add = |detail, qty, used| {
            stock.rows.push(Row {
                class: i.name().into(),
                rank: i.rank().unwrap_or_default(),
                qty,
                used,
                raw,
                detail,
            })
        };
        if !raw && details.iter().filter(|d| d.group == i.id()).count() == qty as usize {
            for d in details.iter_mut().filter(|d| d.group == i.id()) {
                add(std::mem::take(d), 1, used)
            }
        } else {
            add(Detail::default(), qty, used)
        }
    }
    stock
}
#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Owned,
    Market,
    Splice,
    Transmute,
}
pub struct RivensView {
    dir: PathBuf,
    backend: Shared,
    stock: Stock,
    market: Option<Market>,
    status: String,
    search: Entity<TextField>,
    mode: Mode,
    sort: usize,
    page: usize,
    generation: u64,
}
impl RivensView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new("Buscar arma, clase o atributo", cx));
        cx.subscribe(&search, |v: &mut Self, _, _: &FieldEvent, cx| {
            v.page = 0;
            cx.notify()
        })
        .detach();
        Self {
            dir,
            backend,
            search,
            mode: Mode::Owned,
            sort: 0,
            page: 0,
            generation: 0,
            stock: Stock::default(),
            market: None,
            status: String::new(),
        }
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let (dir, backend) = (self.dir.clone(), self.backend.clone());
        let inventory = cx.background_spawn(async move { load(dir, backend) });
        let dir = self.dir.clone();
        if self.market.is_none() {
            self.status = "Consultando mercado semanal…".into()
        }
        let prices = cx.background_spawn(async move { market(&dir) });
        cx.spawn(async move |this, cx| {
            let stock = inventory.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    v.stock = stock;
                    cx.notify()
                }
            });
            let result = prices.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    match result {
                        Ok((m, cached)) => {
                            v.status = format!(
                                "DE · PC · {}{}",
                                m.date,
                                if cached {
                                    " · sin conexión, datos guardados"
                                } else {
                                    ""
                                }
                            );
                            v.market = Some(m)
                        }
                        Err(_) => v.status = "Mercado semanal no disponible".into(),
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }
}
fn line(cols: [String; 4], sub: String, heading: bool) -> Div {
    let p = palette();
    let mut row = div()
        .flex()
        .flex_col()
        .py(px(6.))
        .px(px(10.))
        .border_b_1()
        .border_color(rgb(p.rule))
        .when(heading, |r| r.bg(rgb(p.plate)));
    let mut cells = div().flex().items_center();
    for (i, s) in cols.into_iter().enumerate() {
        cells = cells.child(
            mark(
                s,
                if heading { 12. } else { 14. },
                if heading {
                    p.platinum_dim
                } else if i == 0 {
                    p.gold
                } else {
                    p.platinum
                },
            )
            .flex_1()
            .min_w_0(),
        )
    }
    row = row.child(cells);
    if !sub.is_empty() {
        row = row.child(mark(sub, 13., p.platinum_dim).mt(px(4.)))
    }
    row
}
fn stats(t: Option<&Trade>) -> [String; 2] {
    t.map(|t| [format!("{} pl", t.median), format!("{} / 100", t.pop)])
        .unwrap_or_else(|| ["—".into(), "—".into()])
}
fn class(s: &str) -> &str {
    s.trim_end_matches(" Riven Mod")
}
impl Render for RivensView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use Mode::*;
        let p = palette();
        let mode = self.mode;
        let mut nav = div().flex().gap(px(6.)).items_center();
        for (i, (m, s)) in [
            (Owned, "Mis Rivens"),
            (Market, "Ventas PC"),
            (Splice, "Empalme"),
            (Transmute, "Transmutación"),
        ]
        .into_iter()
        .enumerate()
        {
            nav = nav.child(
                stamp(("riven-mode", i), s)
                    .when(mode == m, |b| {
                        b.border_color(rgb(p.gold)).text_color(rgb(p.gold))
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.mode = m;
                        v.page = 0;
                        v.sort = 0;
                        v.search.update(cx, |s, cx| s.clear(cx));
                        cx.notify()
                    })),
            );
        }
        nav = nav.child(div().flex_1().ml(px(14.)).child(self.search.clone()));
        let q = self.search.read(cx).text().trim().to_lowercase();
        let stock = &self.stock;
        let total = stock.rows.iter().map(|r| r.qty).sum::<u32>();
        let mut bar = div().flex().gap(px(8.)).items_center().justify_between();
        let mut rows = Vec::new();
        let (heading, info, labels) = match mode {
            Owned => (
                format!("{total} Rivens · {} equipados", stock.used),
                "Mediana semanal por arma y ciclos. Sincroniza para desglosar grupos antiguos. Una raya indica que falta información.",
                ["Arma / clase", "Rango · ciclos", "Mediana", "Popularidad"],
            ),
            Market => (
                "Ventas semanales".into(),
                "Popularidad relativa al arma más negociada. La mediana agrupa atributos distintos y no predice cuánto tardarás en vender.",
                ["Arma / clase", "Ciclos", "Mediana", "Popularidad"],
            ),
            Splice => (
                format!("{} × Riven Splicer", stock.splicers),
                "Combina dos atributos del mismo Riven. Obtienes el resultado indicado y un atributo aleatorio, negativo si usaste uno negativo.",
                ["Tipo", "Atributo 1", "Atributo 2", "Resultado fijo"],
            ),
            Transmute => (
                format!("{} × Riven Transmuter", stock.transmuters),
                "Cuatro Rivens revelados y un transmutador dan un Riven velado. Cuatro de la misma clase garantizan esa clase. Revisa los equipados en el juego.",
                [
                    "Clase",
                    "Con arma identificada",
                    "Lotes teóricos",
                    "Sin identificar",
                ],
            ),
        };
        bar = bar.child(title(heading, 20.));
        if matches!(mode, Owned | Market) {
            bar = bar.child(register(self.status.clone(), 11., p.platinum_dim));
            for (i, s) in [
                "Popularidad",
                "Mediana",
                if mode == Owned { "Rango" } else { "Arma" },
            ]
            .into_iter()
            .enumerate()
            {
                bar = bar.child(
                    stamp(
                        ("riven-order", i),
                        if self.sort == i {
                            format!(
                                "{s} {}",
                                if mode == Market && i == 2 {
                                    "↑"
                                } else {
                                    "↓"
                                }
                            )
                        } else {
                            s.into()
                        },
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.sort = i;
                        v.page = 0;
                        cx.notify()
                    })),
                )
            }
        }
        let score = |t: Option<&Trade>| {
            t.map(|t| if self.sort == 0 { t.pop } else { t.median })
                .unwrap_or(-1.)
        };
        match mode {
            Owned => {
                for r in &stock.rows {
                    let d = &r.detail;
                    let kind = class(&r.class);
                    let name = match &d.weapon {
                        Some(w) => format!("{w} · {kind}"),
                        None => format!("{} × {kind}", r.qty),
                    };
                    let t = self.market.as_ref().and_then(|m| r.quote(m));
                    let mut sub = if r.raw && t.is_some_and(|t| t.pop <= 1.) {
                        "Velado · popularidad mínima, mediana poco representativa".into()
                    } else if r.raw {
                        "Velado".into()
                    } else if d.traits.is_empty() {
                        "Sin detalle de atributos".into()
                    } else {
                        d.traits.join("   ")
                    };
                    if r.used > 0 {
                        sub.push_str("   ·   Grupo con copias equipadas")
                    }
                    let combos = r.suggestions();
                    if !combos.is_empty() {
                        sub.push_str(&format!("   ·   Empalme posible → {combos}"))
                    }
                    if !format!("{name} {sub}").to_lowercase().contains(&q) {
                        continue;
                    }

                    let [price, pop] = stats(t);
                    rows.push((
                        if self.sort == 2 {
                            r.rank as f64
                        } else {
                            score(t)
                        },
                        [
                            name,
                            format!(
                                "R{}  ·  {}",
                                r.rank,
                                d.rolls.map(|r| r.to_string()).unwrap_or("—".into())
                            ),
                            price,
                            pop,
                        ],
                        sub,
                    ));
                }
            }
            Market => {
                if let Some(m) = &self.market {
                    for t in &m.trades {
                        let kind = class(&t.class);
                        let name = t
                            .compatibility
                            .as_ref()
                            .map(|s| format!("{s} · {kind}"))
                            .unwrap_or_else(|| format!("{kind} · velado"));
                        if !name.to_lowercase().contains(&q) {
                            continue;
                        }
                        let [price, pop] = stats(Some(t));
                        rows.push((
                            if self.sort == 2 { 0. } else { score(Some(t)) },
                            [
                                name,
                                if t.rerolled {
                                    "Con ciclos"
                                } else {
                                    "Sin ciclos"
                                }
                                .into(),
                                price,
                                pop,
                            ],
                            String::new(),
                        ))
                    }
                }
            }
            Splice => {
                for &(kind, a, b, result) in RECIPES {
                    if format!("{kind} {a} {b} {result}")
                        .to_lowercase()
                        .contains(&q)
                    {
                        rows.push((
                            0.,
                            [kind.into(), a.into(), b.into(), result.into()],
                            String::new(),
                        ))
                    }
                }
            }
            Transmute => {
                let mut classes = std::collections::BTreeMap::new();
                for r in &stock.rows {
                    let kind = class(&r.class);
                    if r.raw || !kind.to_lowercase().contains(&q) {
                        continue;
                    }
                    let (known, unknown) = classes.entry(kind).or_insert((0, 0));
                    if r.detail.weapon.is_some() {
                        *known += r.qty
                    } else {
                        *unknown += r.qty
                    }
                }
                for (kind, (n, u)) in classes {
                    rows.push((
                        n as f64,
                        [
                            kind.into(),
                            n.to_string(),
                            (n / 4).to_string(),
                            u.to_string(),
                        ],
                        String::new(),
                    ))
                }
            }
        }
        if mode != Splice {
            rows.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1[0].cmp(&b.1[0])));
        }
        let size = (((f32::from(window.viewport_size().height) - 365.)
            / if mode == Owned { 54. } else { 34. }) as usize)
            .max(3);
        let pages = rows.len().div_ceil(size).max(1);
        self.page = self.page.min(pages - 1);
        let mut table =
            div()
                .flex()
                .flex_col()
                .child(line(labels.map(String::from), String::new(), true));
        if rows.is_empty() {
            table = table.child(
                mark(
                    if !q.is_empty() {
                        "Sin coincidencias"
                    } else if mode == Market {
                        &self.status
                    } else {
                        "Sin Rivens en el inventario sincronizado"
                    }
                    .to_owned(),
                    14.,
                    p.platinum_dim,
                )
                .mt(px(16.)),
            )
        }
        for (_, cols, sub) in rows.into_iter().skip(self.page * size).take(size) {
            table = table.child(line(cols, sub, false))
        }
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                stamp("rv-prev", "‹ Anterior").on_click(cx.listener(|v, _, _, cx| {
                    v.page = v.page.saturating_sub(1);
                    cx.notify()
                })),
            )
            .child(register(
                format!("{} / {pages}", self.page + 1),
                12.,
                p.platinum,
            ))
            .child(
                stamp("rv-next", "Siguiente ›").on_click(cx.listener(move |v, _, _, cx| {
                    v.page = (v.page + 1).min(pages - 1);
                    cx.notify()
                })),
            );
        div()
            .id("riven-panel")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(
                [nav, bar, mark(info, 14., p.platinum_dim), table, footer].map(|el| el.flex_none()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Detail, Market, Row, Trade};
    fn rifle() -> Row {
        Row {
            class: "Rifle Riven Mod".into(),
            qty: 1,
            used: 0,
            rank: 8,
            raw: false,
            detail: Detail::default(),
        }
    }
    #[test]
    fn same_riven_can_offer_three_splices() {
        let mut r = rifle();
        r.detail.traits = vec!["+Calor".into(), "+Frío".into(), "−Toxina".into()];
        assert_eq!(r.suggestions(), "Gas / Viral / Explosión");
        r.detail.traits = vec!["+Daño".into(), "−Zoom".into()];
        assert_eq!(r.suggestions(), "Daño a puntos débiles");
        r.class = "Zaw Riven Mod".into();
        assert_eq!(r.suggestions(), "");
    }
    #[test]
    fn no_class_price_for_unidentified_or_different_rolls() {
        let mut r = rifle();
        let mut market = Market {
            date: String::new(),
            trades: vec![Trade {
                class: r.class.clone(),
                compatibility: None,
                rerolled: false,
                pop: 11.,
                median: 9.,
            }],
        };
        assert!(r.quote(&market).is_none());
        r.raw = true;
        assert_eq!(r.quote(&market).unwrap().median, 9.);
        r.raw = false;
        r.detail.weapon = Some("Paris".into());
        r.detail.rolls = Some(2);
        market.trades[0].compatibility = Some("PARIS".into());
        assert!(r.quote(&market).is_none());
        market.trades[0].rerolled = true;
        assert!(r.quote(&market).is_some());
    }
}
