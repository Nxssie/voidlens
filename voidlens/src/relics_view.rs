//! The RELIQUIAS tab: every relic stack in the synced inventory, with what it pays out on average
//! in platinum and ducats, its best reward, whether radiant is worth the traces and what the relic
//! itself sells for. A row opens onto its six rewards. A switch turns it to Varzia's rotations.

use crate::{
    backend::Shared,
    catalog,
    collection::{prose, thousands},
    desktop::*,
    relic_plan::{self, Basis, Era, Market, PlanRow, PlanSort, Rarity, Table},
    varzia_view::VarziaView,
};
use gpui::{prelude::*, *};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use warframe_domain::Category;

const PAGE: usize = 30;

pub struct RelicsView {
    dir: PathBuf,
    backend: Shared,
    table: Option<Arc<Table>>,
    rows: Vec<PlanRow>,
    owned: HashMap<String, u32>,
    sort: PlanSort,
    /// The order that settles the first one's ties, if any.
    then: Option<PlanSort>,
    /// Every stack valued intact, or as if maxed to radiant.
    basis: Basis,
    era: Option<Era>,
    vaulted_only: bool,
    page: usize,
    /// Rows per page, fitted to the window height at each render.
    page_size: usize,
    open: Option<String>,
    loading: bool,
    loaded: bool,
    varzia: Entity<VarziaView>,
    /// Varzia's rotations instead of the relics held.
    show_varzia: bool,
}

struct Loaded {
    table: Option<Arc<Table>>,
    rows: Vec<PlanRow>,
    owned: HashMap<String, u32>,
}

/// The planner's facts, read off the window's thread: the relic table (once), the collection and
/// the prices the inventory values from.
fn load(dir: PathBuf, backend: Shared, table: Option<Arc<Table>>) -> Loaded {
    let table = table.or_else(|| Table::load(&dir).map(Arc::new));
    let market = Market {
        prices: backend.lock().core.collection_prices(),
        ducats: catalog::cached_ducats(&dir),
    };
    let items = backend
        .view()
        .map(|view| view.collection().items().to_vec())
        .unwrap_or_default();
    let holdings = items
        .iter()
        .filter(|item| item.category() == Category::Relic)
        .map(|item| (item.id().to_owned(), item.quantity()))
        .collect::<Vec<_>>();
    let owned = items
        .iter()
        .filter(|item| item.category() != Category::Relic && item.quantity() > 0)
        .map(|item| (item.name().to_owned(), item.quantity()))
        .collect();
    let rows = table
        .as_deref()
        .map(|table| relic_plan::plan(table, &holdings, &market))
        .unwrap_or_default();
    Loaded { table, rows, owned }
}

impl RelicsView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let varzia = cx.new(|_| VarziaView::new(dir.clone(), backend.clone()));
        cx.observe(&varzia, |_, _, cx| cx.notify()).detach();
        let mut view = Self {
            dir,
            backend,
            table: None,
            rows: Vec::new(),
            owned: HashMap::new(),
            sort: PlanSort::default(),
            then: None,
            basis: Basis::default(),
            era: None,
            vaulted_only: false,
            page: 0,
            page_size: PAGE,
            open: None,
            loading: false,
            loaded: false,
            varzia,
            show_varzia: false,
        };
        view.refresh(cx);
        view
    }

    /// Relic stacks held, for the tab's count.
    pub fn count(&self) -> usize {
        self.rows.len()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.show_varzia {
            self.varzia.update(cx, |varzia, cx| varzia.refresh(cx));
        }
        if self.loading {
            return;
        }
        self.loading = true;
        let (dir, backend, table) = (self.dir.clone(), self.backend.clone(), self.table.clone());
        let read = cx.background_spawn(async move { load(dir, backend, table) });
        cx.spawn(async move |this, cx| {
            let loaded = read.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                v.loaded = true;
                v.table = loaded.table;
                v.rows = loaded.rows;
                v.owned = loaded.owned;
                relic_plan::sort_then(&mut v.rows, v.sort, v.then, v.basis);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_varzia(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_varzia != show {
            self.show_varzia = show;
            self.refresh(cx);
        }
        cx.notify()
    }

    fn owned(&self, reward: &str) -> u32 {
        self.owned
            .get(reward)
            .or_else(|| self.owned.get(reward.strip_suffix(" Blueprint")?))
            .copied()
            .unwrap_or(0)
    }

    fn visible(&self) -> Vec<&PlanRow> {
        self.rows
            .iter()
            .filter(|row| self.era.is_none_or(|era| row.era == era))
            .filter(|row| !self.vaulted_only || row.vaulted)
            .collect()
    }

    fn set_sort(&mut self, sort: PlanSort, then: Option<PlanSort>, cx: &mut Context<Self>) {
        self.sort = sort;
        // A second order equal to the first adds nothing.
        self.then = then.filter(|then| *then != sort);
        self.page = 0;
        relic_plan::sort_then(&mut self.rows, self.sort, self.then, self.basis);
        cx.notify()
    }

    fn set_basis(&mut self, basis: Basis, cx: &mut Context<Self>) {
        self.basis = basis;
        self.page = 0;
        relic_plan::sort_then(&mut self.rows, self.sort, self.then, self.basis);
        cx.notify()
    }

    fn set_era(&mut self, era: Option<Era>, cx: &mut Context<Self>) {
        self.era = era;
        self.page = 0;
        cx.notify()
    }
}

fn chip(id: impl Into<ElementId>, label: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(12.))
        .py(px(7.))
        .bg(rgb(if on {
            palette().platinum
        } else {
            palette().raised
        }))
        .border_1()
        .border_color(rgb(if on {
            palette().platinum
        } else {
            palette().rule_control
        }))
        .hover(|style| style.border_color(rgb(palette().gold)))
        .child(register(
            label,
            9.,
            if on {
                palette().touchstone
            } else {
                palette().platinum_dim
            },
        ))
}

pub(crate) fn rarity_color(rarity: Rarity) -> u32 {
    match rarity {
        Rarity::Common if current() == Theme::Tenno => 0x774624,
        Rarity::Uncommon if current() == Theme::Tenno => 0x495568,
        Rarity::Common => 0xb07a4a,
        Rarity::Uncommon => 0xb8bec8,
        Rarity::Rare => palette().gold,
    }
}

fn figure(value: Option<u32>, suffix: &str) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value}{suffix}"))
}

pub(crate) fn cell(width: f32, content: Div) -> Div {
    div().w(px(width)).flex_none().child(content)
}

fn heading_row() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(14.))
        .py(px(8.))
        .bg(rgb(palette().plate))
        .child(div().flex_1().child(register(
            tr!("RELIQUIA", "RELIC"),
            8.,
            palette().platinum_deep,
        )))
        .child(cell(
            54.,
            register(tr!("CANT.", "QTY."), 8., palette().platinum_deep),
        ))
        .child(cell(
            78.,
            register(tr!("MEDIA P", "AVG P"), 8., palette().platinum_deep),
        ))
        .child(cell(
            70.,
            register(tr!("MEDIA D", "AVG D"), 8., palette().platinum_deep),
        ))
        .child(cell(
            250.,
            register(
                tr!("MEJOR RECOMPENSA", "BEST REWARD"),
                8.,
                palette().platinum_deep,
            ),
        ))
        .child(cell(
            86.,
            register(tr!("RADIANTE", "RADIANT"), 8., palette().platinum_deep),
        ))
        .child(cell(
            62.,
            register(tr!("VENTA", "SELL"), 8., palette().platinum_deep),
        ))
}

impl RelicsView {
    fn row(&self, row: &PlanRow, cx: &mut Context<Self>, narrow: bool) -> AnyElement {
        let open = self.open.as_deref() == Some(row.path.as_str());
        let path = row.path.clone();
        let payout = row.payout(self.basis);
        let best = payout.rewards.first();
        let gain = row.maxed.platinum - row.intact.platinum;
        let name_cell = move |row: &PlanRow| {
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(if narrow { 6. } else { 10. }))
                .child(mark(
                    crate::names::item(&row.name),
                    if narrow { 13. } else { 15. },
                    palette().platinum,
                ))
                .child(register(row.refinement.name(), 8., palette().platinum_deep))
                .when(row.vaulted, |name| {
                    name.child(hallmark(
                        tr!("BÓVEDA", "VAULTED"),
                        palette().touchstone,
                        rgb(palette().gold_dim),
                    ))
                })
        };
        let best_cell = div()
            .flex()
            .gap(px(8.))
            .overflow_hidden()
            .child(register(
                best.map_or_else(String::new, |best| crate::names::item(&best.reward.name)),
                9.,
                palette().platinum_dim,
            ))
            .child(register(
                figure(best.and_then(|best| best.platinum), "p"),
                9.,
                palette().platinum,
            ));
        let gain_cell = register(
            format!("+{}p", relic_plan::plat(gain.max(0.))),
            9.,
            if gain >= 5. {
                palette().gold
            } else {
                palette().platinum_deep
            },
        );
        let price_cell = register(figure(row.price, "p"), 9., palette().platinum_dim);
        let base = div()
            .id(SharedString::from(format!("relic-{}", row.path)))
            .cursor_pointer()
            .bg(rgb(if open {
                palette().raised
            } else {
                palette().touchstone
            }))
            .hover(|style| style.bg(rgb(palette().raised)))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.open = if v.open.as_deref() == Some(path.as_str()) {
                    None
                } else {
                    Some(path.clone())
                };
                cx.notify()
            }));
        let line = if narrow {
            // A window docked beside the game: the relic and its count above, the four figures
            // and the radiant gain below.
            base.flex()
                .flex_col()
                .gap(px(4.))
                .px(px(10.))
                .py(px(7.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(name_cell(row))
                        .child(register(
                            format!("×{}", row.count),
                            10.,
                            palette().platinum_dim,
                        ))
                        .child(price_cell),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.))
                        .child(register(
                            format!("{}p", relic_plan::plat(payout.platinum)),
                            11.,
                            palette().gold,
                        ))
                        .child(register(
                            format!("{:.0}d", payout.ducats),
                            10.,
                            palette().platinum_dim,
                        ))
                        .child(best_cell)
                        .child(gain_cell),
                )
        } else {
            base.flex()
                .items_center()
                .gap(px(14.))
                .px(px(14.))
                .py(px(9.))
                .child(name_cell(row))
                .child(cell(
                    54.,
                    register(format!("×{}", row.count), 10., palette().platinum_dim),
                ))
                .child(cell(
                    78.,
                    register(
                        format!("{}p", relic_plan::plat(payout.platinum)),
                        11.,
                        palette().gold,
                    ),
                ))
                .child(cell(
                    70.,
                    register(
                        format!("{:.0}d", payout.ducats),
                        10.,
                        palette().platinum_dim,
                    ),
                ))
                .child(cell(250., best_cell))
                .child(cell(86., gain_cell))
                .child(cell(62., price_cell))
        };
        let mut block = div().flex().flex_col().child(line);
        if open {
            let mut detail = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .pl(px(28.))
                .pr(px(14.))
                .py(px(8.))
                .bg(rgb(palette().well));
            for valued in &payout.rewards {
                let owned = self.owned(&valued.reward.name);
                detail = detail.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .py(px(4.))
                        .child(
                            div()
                                .size(px(8.))
                                .flex_none()
                                .bg(rgb(rarity_color(valued.reward.rarity))),
                        )
                        .child(cell(
                            90.,
                            register(valued.reward.rarity.name(), 8., palette().platinum_deep),
                        ))
                        .child(div().flex_1().min_w(px(0.)).child(mark(
                            crate::names::item(&valued.reward.name),
                            13.,
                            palette().platinum,
                        )))
                        .child(cell(
                            70.,
                            register(
                                crate::i18n::decimal(format!("{:.2}%", valued.reward.chance)),
                                9.,
                                palette().platinum_dim,
                            ),
                        ))
                        .child(cell(
                            60.,
                            register(figure(valued.platinum, "p"), 10., palette().gold),
                        ))
                        .child(cell(
                            60.,
                            register(figure(valued.ducats, "d"), 9., palette().platinum_dim),
                        ))
                        .child(cell(
                            90.,
                            register(
                                if owned > 0 {
                                    trf!("TIENES {owned}", "YOU HAVE {owned}")
                                } else {
                                    tr!("NO LA TIENES", "YOU DON'T HAVE IT").to_owned()
                                },
                                8.,
                                if owned > 0 {
                                    palette().platinum_deep
                                } else {
                                    palette().gold_dim
                                },
                            ),
                        )),
                );
            }
            block = block.child(detail);
        }
        block.into_any_element()
    }
}

impl Render for RelicsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Masthead, title, the Varzia switch, filters, table head and pager; a row stands 37 px.
        let width = f32::from(window.viewport_size().width);
        let narrow = compact(width);
        let content = content_width(width);
        let height = f32::from(window.viewport_size().height)
            - if narrow {
                344.
            } else if content < 1300. {
                464.
            } else {
                416.
            };
        // A two-line row stands about 62 px; the table's heading is gone in a docked window.
        let rows = if narrow {
            ((height.max(0.) / 62.).floor() as usize).clamp(2, 60)
        } else {
            ((height.max(0.) / 37.).floor() as usize).clamp(3, 60)
        };
        if rows != self.page_size {
            self.page = self.page * self.page_size / rows;
            self.page_size = rows;
        }
        let mut sheet = div().flex().flex_col().gap(px(12.)).child(
            div()
                .flex()
                .when(narrow, |head| head.flex_col().items_start())
                .when(!narrow, |head| head.flex_row().items_end().justify_between())
                .gap(px(if narrow { 6. } else { 32. }))
                .child(title(
                    tr!("Reliquias", "Relics"),
                    if narrow { 22. } else { 30. },
                ))
                .when(!narrow && !self.show_varzia, |head| {
                    head.child(div().max_w(px(420.)).child(prose(tr!(
                        "Todas se valoran con el mismo refinamiento: intactas, o maxeadas a radiante. Radiante indica cuánto sube el valor medio al refinar. Selecciona una para ver sus recompensas.",
                        "All are valued at the same refinement: intact, or maxed to radiant. Radiant shows how much the average value rises when refining. Select one to see its rewards."
                    ))))
                }),
        );
        let mut switch = div().flex().gap(px(6.));
        for (varzia, key, label) in [
            (false, "held", tr!("MIS RELIQUIAS", "MY RELICS")),
            (true, "varzia", tr!("VARZIA", "VARZIA")),
        ] {
            switch = switch.child(
                chip(
                    SharedString::from(format!("relics-{key}")),
                    label,
                    self.show_varzia == varzia,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.set_varzia(varzia, cx))),
            );
        }
        sheet = sheet.child(switch);
        if self.show_varzia {
            return sheet.child(self.varzia.clone());
        }
        if self.rows.is_empty() {
            let note = if !self.loaded || self.loading {
                tr!("Leyendo tus reliquias…", "Reading your relics…")
            } else if self.table.is_none() {
                tr!(
                    "Aún no está la tabla de reliquias. Se descarga con el catálogo; vuelve en un momento.",
                    "The relic table is not here yet. It downloads with the catalogue; come back in a moment."
                )
            } else {
                tr!(
                    "No hay reliquias en el inventario. Se leen al sincronizar con el acceso Completo y Warframe abierto.",
                    "There are no relics in the inventory. They are read when syncing with Full access and Warframe open."
                )
            };
            return sheet.child(div().py(px(28.)).child(prose(note)));
        }
        let held = self.rows.iter().map(|row| row.count as u64).sum::<u64>();
        let total = |basis: Basis| {
            self.rows.iter().fold((0f32, 0f32), |(plat, ducats), row| {
                let payout = row.payout(basis);
                let count = row.count as f32;
                (
                    plat + payout.platinum * count,
                    ducats + payout.ducats * count,
                )
            })
        };
        let (platinum, ducats) = total(self.basis);
        let gain = total(Basis::Radiant).0 - total(Basis::Intact).0;
        let mut basis = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(register(tr!("VALOR", "VALUE"), 8., palette().platinum_deep).mr(px(4.)));
        for (choice, key, label) in [
            (Basis::Intact, "INTACTAS", tr!("INTACTAS", "INTACT")),
            (Basis::Radiant, "MAXEADAS", tr!("MAXEADAS", "RADIANT")),
        ] {
            basis = basis.child(
                chip(
                    SharedString::from(format!("basis-{key}")),
                    label,
                    self.basis == choice,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.set_basis(choice, cx))),
            );
        }
        sheet = sheet.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(if narrow { 12. } else { 28. }))
                .child(register(
                    trf!(
                        "{} RELIQUIAS · {} TIPOS",
                        "{} RELICS · {} TYPES",
                        thousands(held),
                        self.rows.len()
                    ),
                    10.,
                    palette().platinum_dim,
                ))
                .child(register(
                    trf!(
                        "ABRIRLAS TODAS · ~{}p",
                        "OPEN THEM ALL · ~{}p",
                        thousands(platinum.round() as u64)
                    ),
                    10.,
                    palette().gold,
                ))
                .child(register(
                    trf!(
                        "~{} DUCADOS",
                        "~{} DUCATS",
                        thousands(ducats.round() as u64)
                    ),
                    10.,
                    palette().platinum_dim,
                ))
                .when(self.basis == Basis::Radiant, |line| {
                    line.child(register(
                        trf!(
                            "+{}p FRENTE A INTACTAS",
                            "+{}p VS INTACT",
                            thousands(gain.max(0.).round() as u64)
                        ),
                        10.,
                        palette().platinum_dim,
                    ))
                })
                .child(div().flex_1())
                .child(basis),
        );
        let mut eras = div().flex().flex_wrap().gap(px(6.)).child(
            chip("era-all", tr!("TODAS", "ALL"), self.era.is_none())
                .on_click(cx.listener(|v, _, _, cx| v.set_era(None, cx))),
        );
        for (era, key) in Era::ALL
            .into_iter()
            .zip(["LITH", "MESO", "NEO", "AXI", "RÉQUIEM"])
        {
            eras = eras.child(
                chip(
                    SharedString::from(format!("era-{key}")),
                    era.label(),
                    self.era == Some(era),
                )
                .on_click(cx.listener(move |v, _, _, cx| v.set_era(Some(era), cx))),
            );
        }
        eras = eras.child(div().w(px(10.))).child(
            chip(
                "vaulted",
                tr!("SOLO BÓVEDA", "VAULTED ONLY"),
                self.vaulted_only,
            )
            .on_click(cx.listener(|v, _, _, cx| {
                v.vaulted_only = !v.vaulted_only;
                v.page = 0;
                cx.notify()
            })),
        );
        let mut sorts = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .flex_wrap()
            .child(register(tr!("ORDEN", "SORT"), 8., palette().platinum_deep).mr(px(4.)));
        for sort in PlanSort::ALL {
            sorts = sorts.child(
                chip(
                    SharedString::from(format!("sort-{}", sort.key())),
                    sort.label(),
                    self.sort == sort,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.set_sort(sort, v.then, cx))),
            );
        }
        // Ties under the first order, settled by a second: count, then platinum, says which relics
        // to open first. Name already breaks the last ties, so it is not offered here.
        sorts = sorts.child(
            register(tr!("LUEGO", "THEN"), 8., palette().platinum_deep)
                .ml(px(10.))
                .mr(px(4.)),
        );
        for then in [None]
            .into_iter()
            .chain(
                PlanSort::ALL
                    .into_iter()
                    .filter(|s| *s != PlanSort::Name)
                    .map(Some),
            )
            .filter(|then| *then != Some(self.sort))
        {
            sorts = sorts.child(
                chip(
                    SharedString::from(format!("then-{}", then.map_or("none", PlanSort::key))),
                    then.map_or("—", PlanSort::label),
                    self.then == then,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.set_sort(v.sort, then, cx))),
            );
        }
        sheet = sheet.child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .gap(px(12.))
                .child(eras)
                .child(sorts),
        );
        let visible = self.visible();
        if visible.is_empty() {
            return sheet.child(
                div()
                    .flex()
                    .gap(px(12.))
                    .items_center()
                    .child(mark(
                        tr!(
                            "Ninguna reliquia coincide con los filtros.",
                            "No relic matches the filters."
                        ),
                        14.,
                        palette().platinum_dim,
                    ))
                    .child(
                        stamp("clear-relics", tr!("Limpiar filtros", "Clear filters")).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.vaulted_only = false;
                                v.set_era(None, cx);
                            }),
                        ),
                    ),
            );
        }
        let pages = visible.len().div_ceil(self.page_size).max(1);
        let page = self.page.min(pages - 1);
        let mut table = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule))
            .when(!narrow, |table| table.child(heading_row()));
        let shown = visible
            .iter()
            .skip(page * self.page_size)
            .take(self.page_size)
            .map(|row| (*row).clone())
            .collect::<Vec<_>>();
        let count = visible.len();
        for row in &shown {
            table = table.child(self.row(row, cx, narrow));
        }
        sheet = sheet.child(table);
        if pages > 1 {
            sheet = sheet.child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(10.))
                    .child(register(
                        trf!(
                            "{}–{} DE {count}",
                            "{}–{} OF {count}",
                            page * self.page_size + 1,
                            (page * self.page_size + self.page_size).min(count)
                        ),
                        9.,
                        palette().platinum_deep,
                    ))
                    .child(
                        action_stamp("relics-prev", tr!("‹ Anterior", "‹ Previous"), page > 0)
                            .when(page > 0, |b| {
                                b.on_click(cx.listener(move |v, _, _, cx| {
                                    v.page = page.saturating_sub(1);
                                    cx.notify()
                                }))
                            }),
                    )
                    .child(
                        action_stamp(
                            "relics-next",
                            tr!("Siguiente ›", "Next ›"),
                            page + 1 < pages,
                        )
                        .when(page + 1 < pages, |b| {
                            b.on_click(cx.listener(move |v, _, _, cx| {
                                v.page = (page + 1).min(pages - 1);
                                cx.notify()
                            }))
                        }),
                    ),
            );
        }
        sheet
    }
}
