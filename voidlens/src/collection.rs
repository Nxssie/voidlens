use crate::{
    chart,
    overlay_window::{self, Overlay},
    store,
    watcher::{self, Message},
};
use gpui::{prelude::*, *};
use std::{path::PathBuf, sync::mpsc, time::Duration};
use warframe_acquisition::{PriceHistoryHttp, RequestPacer, SellAdvice, SellVerdict, advise};
const PAGE: usize = 8;
const MINT: u32 = 0x77ddc6;
const GOLD: u32 = 0xffcf72;
const DIM: u32 = 0x9caebe;
const WHITE: u32 = 0xecf3f5;

#[derive(Debug)]
struct Part {
    name: String,
    quantity: u32,
    price: Option<u32>,
    advice: Option<SellAdvice>,
    loading: bool,
    requested: bool,
    failed: bool,
    vaulted: Option<bool>,
}
impl Part {
    fn spare(&self) -> u32 {
        self.quantity.saturating_sub(1)
    }
    fn verdict(&self) -> (&'static str, u32) {
        match self.advice.as_ref().map(|a| a.verdict) {
            Some(SellVerdict::SellNow) => ("Vender", GOLD),
            Some(SellVerdict::Hold) => ("Esperar", MINT),
            Some(SellVerdict::Neutral) => ("Normal", DIM),
            None if self.loading => ("…", DIM),
            None => ("—", DIM),
        }
    }
}
enum Update {
    Rows(Vec<Part>, String),
    History(String, Option<bool>, Result<Option<SellAdvice>, String>),
    PriceError(String),
    Error(String),
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Spare,
    Owned,
    Catalog,
}
pub struct Collection {
    dir: PathBuf,
    parts: Vec<Part>,
    page: usize,
    selected: usize,
    tab: Tab,
    focus: FocusHandle,
    query: String,
    prices: String,
    monitor: String,
    idle: &'static str,
    pacer: RequestPacer,
    epoch: u64,
    refreshing: bool,
    demo: mpsc::Sender<()>,
    overlay: Option<(u64, WindowHandle<Overlay>)>,
    serial: u64,
    requests: Option<mpsc::Sender<(String, Option<u32>)>>,
}
impl Collection {
    pub fn start(dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pacer = RequestPacer::new();
        let (tx, rx) = async_channel::unbounded();
        let demo = watcher::start(dir.clone(), pacer.clone(), tx);
        cx.spawn(async move |this, cx| {
            while let Ok(message) = rx.recv().await {
                if this.update(cx, |v, cx| v.on_message(message, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.on_release(|_, cx| cx.quit()).detach();
        let mut view = Self {
            dir,
            parts: vec![],
            page: 0,
            selected: 0,
            tab: Tab::Spare,
            focus: cx.focus_handle(),
            query: String::new(),
            prices: String::new(),
            monitor: "Preparando lector…".into(),
            idle: "Lector en espera",
            pacer,
            epoch: 0,
            refreshing: false,
            demo,
            overlay: None,
            serial: 0,
            requests: None,
        };
        window.focus(&view.focus);
        view.reload(cx);
        view
    }
    fn close_overlay(&mut self, cx: &mut App) {
        if let Some((_, handle)) = self.overlay.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
    fn on_message(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Idle(state) => {
                self.idle = state;
                if self.overlay.is_none() {
                    self.monitor = state.into();
                }
            }
            Message::Status(s) => self.monitor = s,
            Message::Hide(id) => {
                if self.overlay.is_some_and(|(active, _)| active == id) {
                    self.close_overlay(cx);
                    self.monitor = self.idle.into();
                }
            }
            Message::Show(id, rect, cards, demo) => {
                self.monitor = format!(
                    "{} recompensas · {} en vivo",
                    cards.len(),
                    cards.iter().filter(|c| c.live).count()
                );
                if let Some((old, handle)) = self.overlay
                    && old == id
                {
                    if !overlay_window::refresh(cx, handle, cards) {
                        self.overlay = None;
                        self.monitor = "Se cerró la ventana de recompensas".into();
                    }
                } else {
                    self.close_overlay(cx);
                    let weak = cx.weak_entity();
                    match overlay_window::show(cx, rect, cards, demo, move |app| {
                        let _ = weak.update(app, |view, cx| {
                            if view.overlay.is_some_and(|(active, _)| active == id) {
                                view.overlay = None;
                                view.monitor = "No se pudo activar el paso de clics en X11".into();
                                cx.notify();
                            }
                        });
                    }) {
                        Ok(handle) => {
                            self.overlay = Some((id, handle));
                            self.serial += 1;
                            let serial = self.serial;
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(Duration::from_secs(9)).await;
                                let _ = this.update(cx, |v, cx| {
                                    if serial == v.serial && v.overlay.is_some() {
                                        v.close_overlay(cx);
                                        v.monitor = v.idle.into();
                                        cx.notify()
                                    }
                                });
                            })
                            .detach();
                        }
                        Err(e) => self.monitor = format!("Overlay no disponible · {e}"),
                    }
                }
            }
        }
        cx.notify()
    }
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.epoch += 1;
        let epoch = self.epoch;
        let dir = self.dir.clone();
        let pacer = self.pacer.clone();
        self.prices = "Cargando precios…".into();
        let (tx, rx) = async_channel::bounded(12);
        let (send, requests) = mpsc::channel();
        self.requests = Some(send);
        std::thread::spawn(move || {
            if let Err(e) = load(dir, pacer, &tx, requests) {
                let _ = tx.send_blocking(Update::Error(e.to_string()));
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(update) = rx.recv().await {
                let current = this.update(cx, |v, cx| {
                    if v.epoch != epoch {
                        return false;
                    }
                    match update {
                        Update::Rows(parts, date) => {
                            v.refreshing = false;
                            v.parts = parts;
                            v.prices = format!("Precios del {date}");
                            v.page = 0;
                            v.selected = 0;
                            v.inspect(cx);
                        }
                        Update::PriceError(error) => v.prices = error,
                        Update::History(name, vaulted, result) => {
                            if let Some(row) = v.parts.iter_mut().find(|p| p.name == name) {
                                row.failed = result.is_err();
                                row.requested = result.is_ok();
                                row.vaulted = vaulted;
                                row.advice = result.ok().flatten();
                                row.loading = false;
                            }
                        }
                        Update::Error(error) => {
                            v.refreshing = false;
                            v.prices = error;
                            for part in &mut v.parts {
                                part.failed = part.advice.is_none();
                                part.loading = false
                            }
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(current, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify()
    }
    fn visible(&self) -> Vec<usize> {
        self.parts
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                (match self.tab {
                    Tab::Spare => p.spare() > 0,
                    Tab::Owned => p.quantity > 0,
                    Tab::Catalog => true,
                }) && p.name.to_lowercase().contains(&self.query)
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let len = self.visible().len();
        match key.key.as_str() {
            "up" | "down" if len > 0 => {
                self.selected = if key.key == "down" {
                    (self.selected + 1).min(len - 1)
                } else {
                    self.selected.saturating_sub(1)
                };
                self.page = self.selected / PAGE;
                self.inspect(cx);
                return;
            }
            "escape" => self.query.clear(),
            "backspace" => {
                self.query.pop();
            }
            "space" if self.query.len() < 40 => self.query.push(' '),
            k if k.len() == 1 && self.query.len() < 40 => self.query.push_str(&k.to_lowercase()),
            _ => return,
        }
        self.page = 0;
        self.selected = 0;
        cx.notify();
        let query = self.query.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.query == query {
                    v.inspect(cx)
                }
            });
        })
        .detach();
    }
    fn inspect(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(&i) = self.visible().get(self.selected) else {
            return;
        };
        let row = &mut self.parts[i];
        if !row.requested
            && row.advice.is_none()
            && let Some(sender) = &self.requests
        {
            row.requested = sender.send((row.name.clone(), row.price)).is_ok();
            row.loading = row.requested;
            row.failed = !row.requested;
        }
    }
    fn change(&mut self, index: usize, inc: bool, cx: &mut Context<Self>) {
        let part = &mut self.parts[index];
        let q = if inc {
            part.quantity.saturating_add(1)
        } else {
            part.quantity.saturating_sub(1)
        };
        if let Err(e) = store::set(&self.dir, &part.name, q) {
            self.prices = e.to_string()
        } else {
            part.quantity = q
        }
        let visible = self.visible();
        self.page = self.page.min(visible.len().saturating_sub(1) / PAGE);
        self.selected = visible
            .iter()
            .position(|&i| i == index)
            .unwrap_or(self.page * PAGE);
        self.inspect(cx)
    }
}

fn load(
    dir: PathBuf,
    pacer: RequestPacer,
    tx: &async_channel::Sender<Update>,
    chosen: mpsc::Receiver<(String, Option<u32>)>,
) -> anyhow::Result<()> {
    let prices = store::prices(&dir);
    // Quantity edits made during the network request belong in this snapshot.
    let raw = store::parts(&dir)?;
    let mut raw: std::collections::BTreeMap<_, _> = raw.into_iter().collect();
    if let Ok(table) = &prices {
        for name in table
            .quoted_names()
            .filter(|n| n.contains(" Prime ") && !n.ends_with(" Set"))
        {
            raw.entry(name.to_owned()).or_default();
        }
    }
    let mut rows: Vec<_> = raw
        .into_iter()
        .map(|(name, quantity)| {
            let price = prices.as_ref().ok().and_then(|p| p.price_for(&name));
            Part {
                name,
                quantity,
                price,
                advice: None,
                loading: quantity > 1,
                requested: false,
                failed: false,
                vaulted: None,
            }
        })
        .collect();
    rows.sort_by_key(|p| std::cmp::Reverse(p.price));
    let requests: Vec<_> = rows
        .iter()
        .filter(|p| p.loading)
        .map(|p| (p.name.clone(), p.price))
        .collect();
    tx.send_blocking(Update::Rows(
        rows,
        prices
            .as_ref()
            .map_or_else(|_| "—".into(), |p| p.dump_date().to_owned()),
    ))
    .ok();
    if let Err(e) = prices {
        let _ = tx.send_blocking(Update::PriceError(e.to_string()));
    }
    let http = PriceHistoryHttp::new(pacer)
        .map_err(|_| anyhow::anyhow!("No se pudo consultar el historial"))?;
    let mut index = crate::catalog::cached_relics(&dir);
    let mut finished = std::collections::HashSet::new();
    let mut pending = requests.into_iter();
    while let Some((name, price)) = chosen
        .try_recv()
        .ok()
        .or_else(|| pending.next())
        .or_else(|| chosen.recv().ok())
    {
        if tx.is_closed() {
            break;
        }
        if finished.contains(&name) {
            continue;
        }
        if index.is_none() {
            index = crate::catalog::cached_relics(&dir);
        }
        let vault = index.as_ref().and_then(|i| i.reward_vaulted(&name));
        let result = store::history(&dir, &http, &name)
            .map(|history| history.and_then(|h| advise(&h, price, vault)))
            .map_err(|e| e.to_string());
        if result.is_ok() {
            finished.insert(name.clone());
        }
        if tx
            .send_blocking(Update::History(name, vault, result))
            .is_err()
        {
            break;
        }
    }
    Ok(())
}

fn text(label: impl Into<SharedString>, color: u32) -> Div {
    div().text_color(rgb(color)).child(label.into())
}
fn button(id: &'static str, title: &'static str, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .rounded_sm()
        .px_3()
        .py_2()
        .bg(rgb(if selected { MINT } else { 0x192b39 }))
        .text_color(rgb(if selected { 0x09201f } else { WHITE }))
        .hover(|x| x.bg(rgb(0x355266)).text_color(rgb(WHITE)))
        .child(title)
}
impl Render for Collection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.visible();
        let count = visible.len();
        let pages = count.div_ceil(PAGE).max(1);
        let total: u64 = self
            .parts
            .iter()
            .map(|p| u64::from(p.spare()) * u64::from(p.price.unwrap_or_default()))
            .sum();
        let missing = self
            .parts
            .iter()
            .filter(|p| p.spare() > 0 && p.price.is_none())
            .count();
        let mut list = div()
            .flex_1()
            .min_w_0()
            .mr_6()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .mb_4()
                    .items_center()
                    .children(
                        [
                            ("spare", "Duplicados", Tab::Spare),
                            ("owned", "Colección", Tab::Owned),
                            ("catalog", "Catálogo", Tab::Catalog),
                        ]
                        .map(|(id, label, tab)| {
                            button(id, label, self.tab == tab).on_click(cx.listener(
                                move |v, _, _, cx| {
                                    v.tab = tab;
                                    v.page = 0;
                                    v.selected = 0;
                                    v.inspect(cx)
                                },
                            ))
                        }),
                    )
                    .child(
                        text(
                            if self.query.is_empty() {
                                format!("{count} · Escribe para filtrar")
                            } else {
                                format!("{count} · {}  ×", self.query)
                            },
                            DIM,
                        )
                        .id("filter")
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .on_click(cx.listener(|v, _, w, cx| {
                            w.focus(&v.focus);
                            v.query.clear();
                            v.selected = 0;
                            v.page = 0;
                            v.inspect(cx)
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .px_3()
                    .pb_2()
                    .text_xs()
                    .child(text("PIEZA PRIME", DIM).flex_1())
                    .child(text("COPIAS", DIM).w(px(102.)))
                    .child(text("UNIDAD", DIM).w(px(80.)))
                    .child(text("VENTA", DIM).w(px(80.))),
            );
        if count == 0 {
            list = list.child(
                text(
                    if !self.query.is_empty() {
                        "Sin coincidencias. Pulsa Esc para limpiar el filtro."
                    } else if self.parts.is_empty() {
                        "Importa una colección o añade piezas con vigia --set."
                    } else {
                        "Sin piezas en esta vista. Abre Catálogo y usa + para añadir copias."
                    },
                    DIM,
                )
                .p_4(),
            );
        }
        for (pos, &i) in visible.iter().enumerate().skip(self.page * PAGE).take(PAGE) {
            let part = &self.parts[i];
            let (label, color) = part.verdict();
            let selected = self.selected == pos;
            let mut row = div()
                .id(("part", i))
                .flex()
                .items_center()
                .h(px(49.))
                .px_3()
                .border_l_2()
                .border_color(rgb(if selected { MINT } else { 0x192a38 }))
                .bg(rgb(if selected { 0x1c3542 } else { 0x101f2a }))
                .mb(px(2.))
                .cursor_pointer()
                .hover(|x| x.bg(rgb(0x233d4b)))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.selected = pos;
                    v.inspect(cx)
                }))
                .child(text(part.name.clone(), WHITE).flex_1().min_w_0().truncate());
            let mut stepper = div().flex().items_center().w(px(102.));
            for inc in [false, true] {
                if inc {
                    stepper = stepper.child(
                        text(part.quantity.to_string(), WHITE)
                            .w(px(32.))
                            .text_center(),
                    );
                }
                stepper = stepper.child(
                    div()
                        .id((if inc { "inc" } else { "dec" }, i))
                        .text_color(rgb(MINT))
                        .px_2()
                        .py_1()
                        .hover(|s| s.bg(rgb(0x365466)))
                        .child(if inc { "+" } else { "−" })
                        .on_click(cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            v.change(i, inc, cx)
                        })),
                );
            }
            row = row
                .child(stepper)
                .child(
                    text(
                        part.price.map_or_else(|| "—".into(), |p| format!("{p} pl")),
                        WHITE,
                    )
                    .w(px(80.)),
                )
                .child(text(if part.spare() == 0 { "—" } else { label }, color).w(px(80.)));
            list = list.child(row);
        }
        list = list.child(
            div()
                .flex()
                .justify_between()
                .mt_3()
                .items_center()
                .child(
                    button("prev", "← Anterior", false).on_click(cx.listener(|v, _, _, cx| {
                        v.page = v.page.saturating_sub(1);
                        v.selected = v.page * PAGE;
                        v.inspect(cx)
                    })),
                )
                .child(text(format!("{} / {}", self.page + 1, pages), DIM))
                .child(button("next", "Siguiente →", false).on_click(cx.listener(
                    move |v, _, _, cx| {
                        v.page = (v.page + 1).min(pages - 1);
                        v.selected = v.page * PAGE;
                        v.inspect(cx)
                    },
                ))),
        );
        let detail = if let Some(&i) = visible.get(self.selected) {
            let p = &self.parts[i];
            chart::detail(
                &p.name,
                p.price,
                p.advice.as_ref(),
                p.loading,
                p.failed,
                p.vaulted,
            )
        } else {
            div()
                .w(px(324.))
                .child(text("Selecciona una pieza para ver su historial.", DIM))
        };
        div()
            .id("main")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(0x09131c))
            .text_color(rgb(WHITE))
            .text_sm()
            .p_6()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb_4()
                    .border_b_1()
                    .border_color(rgb(0x283944))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                text("V I G Í A", MINT)
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD),
                            )
                            .child(text(self.monitor.clone(), DIM)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("demo", "Probar overlay", false).on_click(cx.listener(
                                    |v, _, _, cx| {
                                        v.monitor = if v.demo.send(()).is_ok() {
                                            "Preparando prueba…"
                                        } else {
                                            "Lector no disponible"
                                        }
                                        .into();
                                        cx.notify()
                                    },
                                )),
                            )
                            .child(
                                button(
                                    "reload",
                                    if self.refreshing {
                                        "Actualizando…"
                                    } else {
                                        "Actualizar"
                                    },
                                    false,
                                )
                                .on_click(cx.listener(|v, _, _, cx| v.reload(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .py_5()
                    .child(
                        div()
                            .child(
                                text("Arsenal Prime", WHITE)
                                    .text_2xl()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(text("Se reserva una copia de cada pieza.", DIM)),
                    )
                    .child(
                        div()
                            .text_right()
                            .child(text(format!("{total} pl en duplicados"), GOLD).text_xl())
                            .child(text(format!("{} · {missing} sin precio", self.prices), DIM)),
                    ),
            )
            .child(div().flex().child(list).child(detail))
    }
}
