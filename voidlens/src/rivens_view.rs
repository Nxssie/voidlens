use crate::{
    backend::Shared,
    desktop::*,
    rivens::*,
    text_field::{FieldEvent, TextField},
};
use gpui::{prelude::*, *};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::{Arc, mpsc},
};

struct Row {
    class: String,
    rank: u32,
    qty: u32,
    used: u32,
    raw: bool,
    single: bool,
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
    fn suggestions(&self) -> Vec<&'static Recipe> {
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
            .collect()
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
        let mut add = |mut detail: Detail, qty, used| {
            detail.image=detail.image.map(|file|format!("https://raw.githubusercontent.com/WFCD/warframe-items/master/data/img/{file}")).or_else(||i.image_url().map(str::to_owned));
            stock.rows.push(Row {
                class: i.name().into(),
                rank: i.rank().unwrap_or_default(),
                qty,
                used,
                raw,
                single: i.quantity() == 1,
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
    images: HashMap<String, Arc<Image>>,
    requests: mpsc::Sender<String>,
    requested: HashSet<String>,
    dir: PathBuf,
    backend: Shared,
    stock: Stock,
    market: Option<Market>,
    status: String,
    search: Entity<TextField>,
    mode: Mode,
    only_splices: bool,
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
        let (requests, answers) = crate::thumbs::start(dir.clone());
        cx.spawn(async move |this, cx| {
            while let Ok((url, bytes)) = answers.recv().await {
                if this
                    .update(cx, |v, cx| {
                        if let Some(image) = bytes.and_then(crate::thumbs::image) {
                            v.images.insert(url, image);
                            cx.notify();
                        } else {
                            v.requested.remove(&url);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            images: HashMap::new(),
            requested: HashSet::new(),
            requests,
            dir,
            backend,
            search,
            mode: Mode::Owned,
            only_splices: false,
            sort: 2,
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
                    for url in stock.rows.iter().filter_map(|r| r.detail.image.as_ref()) {
                        if v.requested.insert(url.clone()) {
                            let _ = v.requests.send(url.clone());
                        }
                    }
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
fn line(cols: [String; 4], heading: bool) -> Div {
    let p = palette();
    let row = div()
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
    row.child(cells)
}
fn stats(t: Option<&Trade>) -> [String; 2] {
    t.map(|t| [format!("{} pl", t.median), format!("{} / 100", t.pop)])
        .unwrap_or_else(|| ["—".into(), "—".into()])
}
fn class(s: &str) -> &str {
    s.trim_end_matches(" Riven Mod")
}
type Recipe = (&'static str, &'static str, &'static str, &'static str);
fn owned_columns(width: f32, identity: Div, traits: Div, splices: Div, sales: Div) -> Div {
    let wide = width >= 1300.;
    div()
        .flex()
        .items_center()
        .gap(px(if wide { 24. } else { 12. }))
        .px(px(12.))
        .child(identity.w(px(if wide { 340. } else { 268. })).flex_none())
        .child(traits.flex_1().min_w_0())
        .child(splices.flex_1().min_w_0())
        .child(sales.w(px(if wide { 184. } else { 132. })).flex_none())
}

impl Row {
    fn metadata(&self) -> String {
        let d = &self.detail;
        let mut parts = vec![format!("Rango {}/8", self.rank)];
        if let Some(n) = d.rolls {
            parts.push(match n {
                0 => "Sin ciclos".into(),
                1 => "1 ciclo".into(),
                _ => format!("{n} ciclos"),
            });
        }
        if let Some(mr) = d.mastery {
            parts.push(format!("MR {mr}"))
        }
        if let Some(pol) = d.polarity.as_deref() {
            parts.push(
                match pol {
                    "AP_ATTACK" => "Madurai",
                    "AP_DEFENSE" => "Vazarin",
                    "AP_TACTIC" => "Naramon",
                    "AP_ANY" => "Sin polaridad",
                    other => other,
                }
                .to_owned(),
            );
        }
        parts.join("  ·  ")
    }
    fn display_name(&self) -> String {
        let kind = match class(&self.class) {
            "Pistol" => "Pistola",
            "Melee" => "Cuerpo a cuerpo",
            "Shotgun" => "Escopeta",
            "Archgun" => "Archcañón",
            s => s,
        };
        match &self.detail.weapon {
            Some(w) => format!("{w} · {kind}"),
            None => format!("{} × {kind}", self.qty),
        }
    }
    fn matches_query(&self, q: &str) -> bool {
        q.is_empty()
            || format!(
                "{} {} {} {} {} {}",
                self.display_name(),
                self.class,
                self.metadata(),
                self.detail.traits.join(" "),
                self.suggestions()
                    .iter()
                    .map(|r| r.3)
                    .collect::<Vec<_>>()
                    .join(" "),
                if self.raw { "velado" } else { "" }
            )
            .to_lowercase()
            .contains(q)
    }
    fn render_owned(&self, width: f32, image: Option<&Arc<Image>>, trade: Option<&Trade>) -> Div {
        let p = palette();
        let d = &self.detail;
        let art_size = if width >= 1300. { 80. } else { 58. };
        let art = div()
            .flex_none()
            .size(px(art_size))
            .flex()
            .items_center()
            .justify_center();
        let art = match image {
            Some(image) => art.child(
                img(image.clone())
                    .size(px(art_size))
                    .object_fit(ObjectFit::Contain),
            ),
            None => art.child(mark("RIVEN", 11., p.platinum_dim)),
        };
        let mut identity = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .flex_1()
            .min_w_0()
            .child(mark(self.display_name(), 16., p.gold).font_weight(FontWeight::MEDIUM))
            .child(mark(self.metadata(), 13., p.platinum));
        if self.used > 0 {
            identity = identity.child(mark(
                if self.used == 1 && self.qty == 1 && self.single {
                    "Equipado"
                } else {
                    "Hay copias equipadas"
                },
                12.,
                p.platinum_dim,
            ));
        }
        let identity = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(art)
            .child(identity);
        let mut traits = div().flex().flex_col().gap(px(4.));
        if d.traits.is_empty() {
            traits = traits.child(mark(
                if self.raw {
                    "Velado · revela el mod en el juego"
                } else if d.group.is_empty() {
                    "Pendiente de sincronización"
                } else {
                    "Sin atributos revelados"
                },
                14.,
                p.platinum_dim,
            ));
        }
        for (i, tag) in d.traits.iter().enumerate() {
            let value = d
                .values
                .get(i)
                .and_then(Option::as_deref)
                .unwrap_or_else(|| if tag.starts_with('−') { "−" } else { "+" });
            traits = traits.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        register(
                            value.to_owned(),
                            13.,
                            if tag.starts_with('−') {
                                p.gold
                            } else {
                                p.platinum
                            },
                        )
                        .w(px(74.))
                        .flex_none()
                        .text_right()
                        .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        mark(
                            tag.trim_start_matches(['+', '−']).to_owned(),
                            14.,
                            p.platinum,
                        )
                        .flex_1()
                        .min_w_0(),
                    ),
            );
        }
        let mut splices = div().flex().flex_col().gap(px(7.));
        let recipes = self.suggestions();
        if recipes.is_empty() {
            splices = splices.child(mark(
                if d.traits.is_empty() {
                    "—"
                } else {
                    "Sin combinación conocida"
                },
                13.,
                p.platinum_dim,
            ));
        }
        for &(_, a, b, result) in recipes {
            splices = splices.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .border_l_2()
                    .border_color(rgb(p.gold))
                    .pl(px(10.))
                    .child(mark(result, 16., p.gold).font_weight(FontWeight::MEDIUM))
                    .child(mark(format!("{a} + {b}"), 14., p.platinum)),
            );
        }
        let mut sales = div().flex().flex_col().gap(px(5.));
        if let Some(t) = trade {
            sales = sales
                .child(
                    mark(format!("{} pl", t.median), 17., p.platinum)
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(mark(
                    format!("Popularidad {} / 100", t.pop),
                    13.,
                    p.platinum_dim,
                ));
            if t.pop <= 1. {
                sales = sales.child(mark("Poca actividad", 12., p.platinum_dim));
            }
        } else {
            sales = sales.child(mark("Sin referencia", 13., p.platinum_dim));
        }
        owned_columns(width, identity, traits, splices, sales)
            .py(px(10.))
            .border_b_1()
            .border_color(rgb(p.rule))
    }
}
impl Render for RivensView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use Mode::*;
        let p = palette();
        let mode = self.mode;
        let width = f32::from(window.viewport_size().width);
        let mut nav = div().flex().gap(px(6.)).items_center();
        for (i, (m, s)) in [
            (Owned, "Mis Rivens"),
            (Market, "Ventas PC"),
            (Splice, "Guía de fusiones"),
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
                        v.sort = if m == Owned { 2 } else { 0 };
                        v.search.update(cx, |s, cx| s.clear(cx));
                        cx.notify()
                    })),
            );
        }
        nav = nav.child(div().flex_1()).child(
            div()
                .w(px((width * 0.36).min(510.)))
                .child(self.search.clone()),
        );
        let q = self.search.read(cx).text().trim().to_lowercase();
        let stock = &self.stock;
        let total = stock.rows.iter().map(|r| r.qty).sum::<u32>();
        let mut bar = div().flex().gap(px(8.)).items_center();
        let mut rows = Vec::new();
        let (heading, info, labels) = match mode {
            Owned => (
                format!("{total} Rivens · {} equipados", stock.used),
                if stock
                    .rows
                    .iter()
                    .any(|r| !r.raw && r.detail.group.is_empty())
                {
                    "Inventario antiguo · Pulsa SINCRONIZAR con Warframe abierto para ver armas y atributos individuales."
                } else {
                    "La fusión de atributos combina dos atributos del mismo Riven y añade otro aleatorio. Las cifras corresponden al arma base."
                },
                ["Arma / clase", "Rango · ciclos", "Mediana", "Popularidad"],
            ),
            Market => (
                "Ventas semanales".into(),
                "Popularidad relativa al arma más negociada. La mediana agrupa atributos distintos y no predice cuánto tardarás en vender.",
                ["Arma / clase", "Ciclos", "Mediana", "Popularidad"],
            ),
            Splice => (
                format!(
                    "Fusión de atributos · Riven Splicer disponibles ({})",
                    stock.splicers
                ),
                "Combina dos atributos del mismo Riven. Obtienes el resultado indicado y un atributo aleatorio, negativo si usaste uno negativo.",
                [
                    "Resultado fijo",
                    "Combina estos atributos",
                    "Tipo de arma",
                    "En tu colección",
                ],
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
        bar = bar.child(title(heading, 19.));
        if mode == Owned {
            let count = stock
                .rows
                .iter()
                .filter(|r| !r.suggestions().is_empty())
                .count();
            bar = bar.child(
                stamp(
                    "only-splices",
                    if self.only_splices {
                        format!("✓ Fusionables ({count})")
                    } else {
                        format!("Fusionables ({count})")
                    },
                )
                .when(self.only_splices, |e| {
                    e.border_color(rgb(p.gold)).text_color(rgb(p.gold))
                })
                .on_click(cx.listener(|v, _, _, cx| {
                    v.only_splices = !v.only_splices;
                    v.page = 0;
                    cx.notify()
                })),
            );
        }
        bar = bar.child(div().flex_1());
        if matches!(mode, Owned | Market) {
            bar = bar.child(register("Ordenar por", 12., p.platinum_dim));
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
                    .when(self.sort == i, |e| {
                        e.border_color(rgb(p.gold)).text_color(rgb(p.gold))
                    })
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
                    if (self.only_splices && r.suggestions().is_empty()) || !r.matches_query(&q) {
                        continue;
                    }
                    let t = self.market.as_ref().and_then(|m| r.quote(m));
                    rows.push((
                        if self.sort == 2 {
                            r.rank as f64
                        } else {
                            score(t)
                        },
                        [
                            r.display_name(),
                            String::new(),
                            String::new(),
                            String::new(),
                        ],
                        Some(r),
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
                            None,
                        ))
                    }
                }
            }
            Splice => {
                for recipe @ &(kind, a, b, result) in RECIPES {
                    let names = stock
                        .rows
                        .iter()
                        .filter(|r| r.suggestions().contains(&recipe))
                        .map(|r| {
                            r.detail
                                .weapon
                                .as_deref()
                                .unwrap_or_else(|| class(&r.class))
                        })
                        .collect::<Vec<_>>();
                    let owned = names.join(", ");
                    if format!("{kind} {a} {b} {result} {owned}")
                        .to_lowercase()
                        .contains(&q)
                    {
                        rows.push((
                            names.len() as f64,
                            [
                                result.to_owned(),
                                format!("{a} + {b}"),
                                kind.to_owned(),
                                if owned.is_empty() {
                                    "—".to_owned()
                                } else {
                                    owned
                                },
                            ],
                            None,
                        ));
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
                        None,
                    ))
                }
            }
        }
        if mode == Splice {
            rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        } else {
            rows.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1[0].cmp(&b.1[0])));
        }
        let size = (((f32::from(window.viewport_size().height) - 365.)
            / match mode {
                Owned => 108.,
                Splice => 44.,
                _ => 34.,
            }) as usize)
            .max(2);
        let pages = rows.len().div_ceil(size).max(1);
        self.page = self.page.min(pages - 1);
        let mut table = div().flex().flex_col().child(if mode == Owned {
            let label = |s| register(s, 12., p.platinum_dim).font_weight(FontWeight::MEDIUM);
            owned_columns(
                width,
                label("Arma y rango"),
                label("Atributos estimados"),
                label("Fusiones disponibles"),
                label("Mediana semanal"),
            )
            .bg(rgb(p.plate))
            .py(px(8.))
        } else {
            line(labels.map(String::from), true)
        });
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
        for (_, cols, owned) in rows.into_iter().skip(self.page * size).take(size) {
            table = table.child(if let Some(r) = owned {
                r.render_owned(
                    width,
                    r.detail.image.as_ref().and_then(|k| self.images.get(k)),
                    self.market.as_ref().and_then(|m| r.quote(m)),
                )
            } else {
                line(cols, false)
            });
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
        let info = div()
            .flex()
            .gap(px(12.))
            .items_center()
            .child(mark(info, 13., p.platinum_dim).flex_1())
            .when(matches!(mode, Owned | Market), |e| {
                e.child(register(self.status.clone(), 11., p.platinum_dim))
            });
        div()
            .id("riven-panel")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children([nav, bar, info, table].map(|el| el.flex_none()))
            .when(pages > 1, |e| e.child(footer.flex_none()))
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
            single: true,
            detail: Detail::default(),
        }
    }
    #[test]
    fn same_riven_can_offer_three_splices() {
        let mut r = rifle();
        r.detail.traits = vec!["+Calor".into(), "+Frío".into(), "−Toxina".into()];
        assert_eq!(
            r.suggestions().iter().map(|r| r.3).collect::<Vec<_>>(),
            ["Gas", "Viral", "Explosión"]
        );
        assert!(r.matches_query("viral"));
        r.detail.traits = vec!["+Daño".into(), "−Zoom".into()];
        assert_eq!(
            r.suggestions(),
            [&("A distancia", "Daño", "Zoom", "Daño a puntos débiles")]
        );
        r.class = "Zaw Riven Mod".into();
        assert!(r.suggestions().is_empty());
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
