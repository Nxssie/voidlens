//! The MERCADO tab: the linked warframe.market account, its sell orders checked against the
//! collection, the forms that publish, edit and take them down, and the presence switch.
//!
//! TennoScope's `OrdersView.tsx` and `SellForm.tsx`, drawn in the register's vocabulary. Every
//! network call runs on its own thread through [`Market`]; the view only ever draws a
//! [`Snapshot`] it was handed back.

use crate::{
    backend::Shared,
    desktop::*,
    market::{self, HeldRow, Market, Snapshot},
    text_field::{FieldEvent, TextField},
};
use app_core::{LinkState, OrderStatus, ReconciledOrder};
use gpui::{prelude::*, *};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use warframe_acquisition::RequestPacer;
use warframe_status::Presence;

/// How often the presence switch re-reads the socket and, when following, the game.
const PRESENCE_POLL: Duration = Duration::from_secs(3);
/// How many matches the new-listing picker offers at once.
const MATCHES: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkMode {
    Credentials,
    Token,
}

/// The one sell form open, if any: an edit of a listed order, or a new listing.
#[derive(Clone, PartialEq, Eq)]
enum Form {
    Edit { order_id: String },
    New { row_id: Option<String> },
}

pub struct MarketView {
    market: Arc<Market>,
    snapshot: Snapshot,
    /// What is running, said on its button; nothing else starts meanwhile.
    busy: Option<&'static str>,
    error: Option<String>,
    notice: Option<String>,
    mode: LinkMode,
    email: Entity<TextField>,
    password: Entity<TextField>,
    token: Entity<TextField>,
    query: Entity<TextField>,
    price: Entity<TextField>,
    quantity: Entity<TextField>,
    form: Option<Form>,
    visible: bool,
    /// A removal asked once, waiting for the second press.
    armed: Option<String>,
}

impl MarketView {
    pub fn new(
        backend: Shared,
        database: PathBuf,
        pacer: RequestPacer,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| TextField::new(placeholder, cx))
        };
        let email = field("CORREO DE WARFRAME.MARKET", cx);
        let password = cx.new(|cx| TextField::new("CONTRASEÑA", cx).masked());
        let token = cx.new(|cx| {
            TextField::new("PEGA EL TOKEN JWT (CTRL+V)", cx)
                .masked()
                .max_chars(4096)
        });
        let query = field("ESCRIBE EL NOMBRE DE LA PIEZA…", cx);
        let price = cx.new(|cx| TextField::new("PLATINO", cx).max_chars(6));
        let quantity = cx.new(|cx| TextField::new("CANTIDAD", cx).max_chars(4));
        for field in [&email, &password, &token, &query, &price, &quantity] {
            cx.subscribe(field, Self::on_field).detach();
        }
        let mut view = Self {
            market: Arc::new(Market::new(backend, database, pacer)),
            snapshot: Snapshot::default(),
            busy: None,
            error: None,
            notice: None,
            mode: LinkMode::Credentials,
            email,
            password,
            token,
            query,
            price,
            quantity,
            form: None,
            visible: true,
            armed: None,
        };
        view.run("CONSULTANDO…", cx, |market| {
            market.refresh().map(|()| None)
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PRESENCE_POLL).await;
                let Ok(market) = this.read_with(cx, |v, _| {
                    (v.snapshot.account.presence.wanted.is_some()).then(|| v.market.clone())
                }) else {
                    break;
                };
                let Some(market) = market else { continue };
                let presence = cx
                    .background_executor()
                    .spawn(async move { market.presence_view() })
                    .await;
                if this
                    .update(cx, |v, cx| {
                        if v.snapshot.account.presence != presence {
                            v.snapshot.account.presence = presence;
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        view
    }

    /// The orders on a linked account, for the tab's count.
    pub fn badge(&self) -> usize {
        match self.snapshot.account.link {
            LinkState::Linked => self.snapshot.account.orders.len(),
            _ => 0,
        }
    }

    /// Whether a piece of the collection can be sold from here, and whether it is already listed:
    /// `None` when the account is not linked, access is not Full or the piece is not listable.
    pub fn listing(&self, name: &str) -> Option<bool> {
        let row = self.listable_row(name)?;
        Some(market::listed_order_for(&self.snapshot.account.orders, &row.id).is_some())
    }

    /// Open the sell form for a piece of the collection, or the edit of its listing.
    pub fn sell(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row_id) = self.listable_row(name).map(|row| row.id.clone()) {
            self.error = None;
            self.open_form(
                Form::New {
                    row_id: Some(row_id),
                },
                window,
                cx,
            );
        }
    }

    fn listable_row(&self, name: &str) -> Option<&HeldRow> {
        let account = &self.snapshot.account;
        if account.link != LinkState::Linked {
            return None;
        }
        self.snapshot
            .rows
            .iter()
            .find(|row| row.name.eq_ignore_ascii_case(name) && account.listable.contains(&row.id))
    }

    /// The tab was opened: re-read what the core holds, which the access level may have changed,
    /// without asking the network anything.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            self.run("LEYENDO…", cx, |_| Ok(None));
        }
    }

    fn on_field(&mut self, field: Entity<TextField>, event: &FieldEvent, cx: &mut Context<Self>) {
        match event {
            FieldEvent::Changed => cx.notify(),
            FieldEvent::Submitted => {
                if field == self.email || field == self.password || field == self.token {
                    self.link(cx)
                } else if field == self.price || field == self.quantity {
                    self.save(cx)
                }
            }
        }
    }

    /// Run one market call off the window's thread and draw what the core holds afterwards.
    fn run<F>(&mut self, label: &'static str, cx: &mut Context<Self>, work: F)
    where
        F: FnOnce(&Market) -> Result<Option<String>, String> + Send + 'static,
    {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label);
        self.error = None;
        self.notice = None;
        let market = self.market.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let outcome = work(&market);
            let _ = tx.send_blocking((outcome, market.snapshot()));
        });
        cx.spawn(async move |this, cx| {
            if let Ok((outcome, snapshot)) = rx.recv().await {
                let _ = this.update(cx, |v, cx| {
                    v.busy = None;
                    v.snapshot = snapshot;
                    match outcome {
                        Ok(notice) => v.notice = notice,
                        Err(error) => v.error = Some(error),
                    }
                    cx.notify()
                });
            }
        })
        .detach();
        cx.notify()
    }

    fn link(&mut self, cx: &mut Context<Self>) {
        match self.mode {
            LinkMode::Credentials => {
                let email = self.email.read(cx).text().trim().to_owned();
                let password = self.password.read(cx).text().to_owned();
                if email.is_empty() || password.is_empty() {
                    self.error = Some("Escribe el correo y la contraseña".into());
                    return cx.notify();
                }
                // The password is used once and not kept, even in the field.
                self.password.update(cx, |field, cx| field.clear(cx));
                self.run("VINCULANDO…", cx, move |market| {
                    market
                        .sign_in(&email, &password)
                        .map(|()| Some("Cuenta vinculada".into()))
                });
            }
            LinkMode::Token => {
                let token = self.token.read(cx).text().trim().to_owned();
                if token.is_empty() {
                    self.error = Some("Pega el token de warframe.market".into());
                    return cx.notify();
                }
                self.token.update(cx, |field, cx| field.clear(cx));
                self.run("VINCULANDO…", cx, move |market| {
                    market
                        .link_token(&token)
                        .map(|()| Some("Cuenta vinculada".into()))
                });
            }
        }
    }

    fn held(&self, row_id: &str) -> Option<&HeldRow> {
        self.snapshot.rows.iter().find(|row| row.id == row_id)
    }

    /// The row an order's edit is bounded by: a sell order naming a held row, at Full access.
    fn editable(&self, entry: &ReconciledOrder) -> Option<&HeldRow> {
        if !self.snapshot.full || entry.order.kind != warframe_market::OrderKind::Sell {
            return None;
        }
        self.held(entry.row_id.as_deref()?)
    }

    fn open_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        let (price, quantity) = match &form {
            Form::Edit { order_id } => market::find_order(&self.snapshot.account, order_id)
                .map(|entry| (Some(entry.order.platinum), entry.order.quantity))
                .unwrap_or((None, 1)),
            Form::New { row_id: Some(row) } => {
                match market::listed_order_for(&self.snapshot.account.orders, row) {
                    // One sell order per item: a listed row opens as an edit of that listing.
                    Some(order) => {
                        let order_id = order.id.clone();
                        return self.open_form(Form::Edit { order_id }, window, cx);
                    }
                    None => (self.held(row).and_then(|row| row.platinum), 1),
                }
            }
            Form::New { row_id: None } => (None, 1),
        };
        let price = price.map(|p| p.to_string()).unwrap_or_default();
        self.price
            .update(cx, |field, cx| field.set_text(&price, cx));
        self.quantity
            .update(cx, |field, cx| field.set_text(&quantity.to_string(), cx));
        let focus = if matches!(form, Form::New { row_id: None }) {
            self.query.update(cx, |field, cx| field.clear(cx));
            self.query.focus_handle(cx)
        } else {
            self.price.focus_handle(cx)
        };
        window.focus(&focus);
        self.visible = true;
        self.form = Some(form);
        self.error = None;
        cx.notify()
    }

    /// The bound a form's quantity is checked against, and the row or order it acts on.
    fn form_target(&self) -> Option<(u32, Form)> {
        let form = self.form.clone()?;
        let held = match &form {
            Form::Edit { order_id } => {
                let entry = market::find_order(&self.snapshot.account, order_id)?;
                self.editable(entry)?.quantity
            }
            Form::New { row_id } => self.held(row_id.as_deref()?)?.quantity,
        };
        Some((held, form))
    }

    fn form_problems(&self, cx: &App) -> (Option<String>, Option<String>) {
        let held = self.form_target().map_or(1, |(held, _)| held);
        (
            market::parse_price(self.price.read(cx).text()).err(),
            market::parse_quantity(self.quantity.read(cx).text(), held).err(),
        )
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((held, form)) = self.form_target() else {
            return;
        };
        let price = market::parse_price(self.price.read(cx).text());
        let quantity = market::parse_quantity(self.quantity.read(cx).text(), held);
        let (Ok(price), Ok(quantity)) = (price, quantity) else {
            self.error = Some("Revisa el precio y la cantidad".into());
            return cx.notify();
        };
        self.form = None;
        match form {
            Form::Edit { order_id } => self.run("GUARDANDO…", cx, move |market| {
                market
                    .update(&order_id, price, quantity)
                    .map(|()| Some(format!("Orden actualizada · {price} pl × {quantity}")))
            }),
            Form::New { row_id: Some(row) } => {
                let visible = self.visible;
                self.run("PUBLICANDO…", cx, move |market| {
                    market
                        .create(&row, price, quantity, visible)
                        .map(|()| Some(format!("Publicada · {price} pl × {quantity}")))
                })
            }
            Form::New { row_id: None } => {}
        }
    }

    fn remove(&mut self, entry: &ReconciledOrder, cx: &mut Context<Self>) {
        let id = entry.order.id.clone();
        // A flagged missing order's removal is the repair it asks for; anything else is asked
        // twice, in place, because it is currently selling.
        if entry.status != OrderStatus::Missing && self.armed.as_deref() != Some(id.as_str()) {
            self.armed = Some(id);
            return cx.notify();
        }
        self.armed = None;
        self.run("QUITANDO…", cx, move |market| {
            market.remove(&id).map(|()| Some("Orden retirada".into()))
        });
    }

    fn presence(&mut self, wanted: Option<Presence>, auto: bool, cx: &mut Context<Self>) {
        self.run("ESTADO…", cx, move |market| {
            market.set_presence(wanted, auto).map(|()| None)
        });
    }
}

fn prose(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(19.))
        .text_color(rgb(palette().platinum_dim))
        .child(text.into())
}

fn platinum(size: f32) -> Img {
    img(PLATINUM_MARK.clone())
        .flex_none()
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
}

/// A stamp that may be the one struck, as the presence row's choices are.
fn choice(id: impl Into<ElementId>, label: &'static str, on: bool) -> Stateful<Div> {
    if on {
        div()
            .id(id)
            .flex_none()
            .px(px(14.))
            .py(px(9.))
            .bg(rgb(palette().gold))
            .border_1()
            .border_color(rgb(palette().gold))
            .child(register(label, 9., palette().touchstone))
    } else {
        stamp(id, label)
    }
}

/// A square toggle with its label, the register's checkbox.
fn toggle(id: &'static str, label: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .child(
            div()
                .size(px(12.))
                .border_1()
                .border_color(rgb(if on {
                    palette().gold
                } else {
                    palette().rule_control
                }))
                .bg(rgb(if on { palette().gold } else { palette().well })),
        )
        .child(register(
            label,
            9.,
            if on {
                palette().platinum
            } else {
                palette().platinum_deep
            },
        ))
}

fn labelled(label: &'static str, field: Entity<TextField>, problem: Option<String>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(register(label, 8., palette().platinum_deep))
        .child(field)
        .when_some(problem, |slot, problem| {
            slot.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette().oxblood))
                    .child(problem),
            )
        })
}

fn band_cell(figure: Div, label: &'static str, note: String, first: bool) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .py(px(13.))
        .pr(px(14.))
        .when(!first, |cell| {
            cell.pl(px(20.))
                .border_l_1()
                .border_color(rgb(palette().rule))
        })
        .child(figure)
        .child(register(label, 9., palette().platinum_dim).mt(px(4.)))
        .child(
            div()
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(rgb(palette().platinum_deep))
                .child(note),
        )
}

/// "hace 3 min", from the unix seconds a fetch was stamped with.
fn fetched_ago(stamp: Option<&str>) -> String {
    let Some(then) = stamp.and_then(|s| s.parse::<u64>().ok()) else {
        return "Sin consultar todavía".into();
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    match now.saturating_sub(then) {
        0..60 => "Consultado ahora mismo".into(),
        s @ 60..3600 => format!("Consultado hace {} min", s / 60),
        s => format!("Consultado hace {} h", s / 3600),
    }
}

fn presence_word(status: Option<Presence>) -> &'static str {
    match status {
        Some(Presence::Online) => "en línea",
        Some(Presence::Ingame) => "en partida",
        Some(Presence::Invisible) => "invisible",
        None => "desconectado",
    }
}

impl MarketView {
    fn link_forms(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy.is_some();
        let modes = div()
            .flex()
            .gap(px(4.))
            .child(
                choice(
                    "mode-credentials",
                    "CORREO Y CONTRASEÑA",
                    self.mode == LinkMode::Credentials,
                )
                .cursor_pointer()
                .on_click(cx.listener(|v, _, window, cx| {
                    v.mode = LinkMode::Credentials;
                    window.focus(&v.email.focus_handle(cx));
                    cx.notify()
                })),
            )
            .child(
                choice("mode-token", "PEGAR UN TOKEN", self.mode == LinkMode::Token)
                    .cursor_pointer()
                    .on_click(cx.listener(|v, _, window, cx| {
                        v.mode = LinkMode::Token;
                        window.focus(&v.token.focus_handle(cx));
                        cx.notify()
                    })),
            );
        let fields = match self.mode {
            LinkMode::Credentials => div()
                .flex()
                .gap(px(12.))
                .child(labelled("CORREO", self.email.clone(), None))
                .child(labelled("CONTRASEÑA", self.password.clone(), None)),
            LinkMode::Token => div()
                .flex()
                .child(labelled("TOKEN JWT", self.token.clone(), None)),
        };
        let note = match self.mode {
            LinkMode::Credentials => {
                "La contraseña se envía una sola vez a warframe.market para obtener un token y no se guarda. Si el inicio de sesión no está disponible, pega un token."
            }
            LinkMode::Token => {
                "El token se comprueba contra warframe.market antes de guardarlo. Lo encuentras en la cookie JWT de una sesión abierta en el navegador."
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(modes)
            .child(fields)
            .child(prose(note))
            .child(
                div().flex().items_center().gap(px(14.)).child(
                    stamp(
                        "link",
                        self.busy.unwrap_or(match self.mode {
                            LinkMode::Credentials => "INICIAR SESIÓN",
                            LinkMode::Token => "VINCULAR TOKEN",
                        }),
                    )
                    .when(busy, |s| s.opacity(0.5))
                    .on_click(cx.listener(|v, _, _, cx| v.link(cx))),
                ),
            )
    }

    fn unlinked(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(32.))
            .border_t_1()
            .border_color(rgb(palette().rule))
            .pt(px(22.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(register("VINCULAR CUENTA", 9., palette().gold))
                    .child(mark("SIN CUENTA VINCULADA", 26., palette().platinum))
                    .child(self.link_forms(cx)),
            )
            .child(
                div()
                    .w(px(300.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(register("LO QUE HACE LA VINCULACIÓN", 9., palette().platinum))
                    .child(prose(
                        "Lista tus órdenes de venta y las compara con tu inventario sincronizado: avisa de las que ya no puedes cubrir y de las que superan lo que tienes.",
                    ))
                    .child(prose(
                        "Publica, edita y retira órdenes, y fija tu estado en el mercado. Es opcional: Void Lens funciona igual sin cuenta.",
                    ))
                    .child(prose(
                        "La credencial se guarda en el llavero del sistema si hay uno disponible, y si no, en la base de datos local.",
                    )),
            )
    }

    fn band(&self) -> Div {
        let account = &self.snapshot.account;
        let relink = account.link == LinkState::NeedsRelink;
        let unverifiable = account
            .orders
            .iter()
            .any(|entry| entry.status == OrderStatus::Unverifiable);
        div()
            .flex()
            .border_t_1()
            .border_b_1()
            .border_color(rgb(palette().rule))
            .child(band_cell(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(mark(
                        account.listed_platinum.to_string(),
                        32.,
                        palette().platinum,
                    ))
                    .child(platinum(22.)),
                "PLATINO PUBLICADO",
                format!(
                    "Solo ventas visibles · {}",
                    fetched_ago(account.fetched_at.as_deref())
                ),
                true,
            ))
            .child(band_cell(
                mark(
                    account.flagged.to_string(),
                    32.,
                    if account.flagged > 0 {
                        palette().oxblood
                    } else {
                        palette().platinum_dim
                    },
                ),
                "REQUIEREN ATENCIÓN",
                if account.flagged > 0 {
                    "Publicadas por encima de lo que tienes".into()
                } else if !self.snapshot.full && !account.orders.is_empty() {
                    "Sin acceso Completo no se comprueba el inventario".into()
                } else if unverifiable {
                    "No todas se pudieron comprobar".into()
                } else {
                    "Todas coinciden con la colección".into()
                },
                false,
            ))
            .child(band_cell(
                mark(
                    if relink { "RECHAZADA" } else { "VINCULADA" },
                    24.,
                    if relink {
                        palette().oxblood
                    } else {
                        palette().platinum
                    },
                ),
                "CUENTA",
                if relink {
                    "Vuelve a iniciar sesión o pega un token nuevo".into()
                } else {
                    format!(
                        "Credencial guardada en {}",
                        market::backing_label(account.backing)
                    )
                },
                false,
            ))
    }

    fn presence_switch(&self, cx: &mut Context<Self>) -> Div {
        let presence = self.snapshot.account.presence;
        let busy = self.busy.is_some();
        let choices = [
            ("p-off", "DESCONECTADO", None),
            ("p-online", "EN LÍNEA", Some(Presence::Online)),
            ("p-ingame", "EN PARTIDA", Some(Presence::Ingame)),
            ("p-invisible", "INVISIBLE", Some(Presence::Invisible)),
        ]
        .map(|(id, label, value)| {
            choice(id, label, presence.wanted == value)
                .when(presence.auto || busy, |c| c.opacity(0.6))
                .when(!presence.auto, |c| {
                    c.cursor_pointer()
                        .on_click(cx.listener(move |v, _, _, cx| v.presence(value, false, cx)))
                })
        });
        let note = if presence.status != presence.wanted {
            "Esperando respuesta de warframe.market…".to_owned()
        } else if presence.auto {
            format!(
                "Sigue al proceso de Warframe en esta máquina. Te ven {}.",
                presence_word(presence.wanted)
            )
        } else if presence.wanted.is_some() {
            "Se mantiene mientras Void Lens esté abierto.".into()
        } else {
            "Desconectado no anuncia nada a warframe.market.".into()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .bg(rgb(palette().plate))
            .border_1()
            .border_color(rgb(palette().rule))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(register("ESTADO EN EL MERCADO", 9., palette().platinum))
                    .child(toggle("p-auto", "SEGUIR EL JUEGO", presence.auto).on_click(
                        cx.listener(move |v, _, _, cx| {
                            let auto = !v.snapshot.account.presence.auto;
                            let wanted = v.snapshot.account.presence.wanted;
                            v.presence(if auto { None } else { wanted }, auto, cx)
                        }),
                    )),
            )
            .child(div().flex().gap(px(4.)).children(choices))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette().platinum_deep))
                    .child(note),
            )
    }

    /// The price and quantity form, for an edit in a row or a new listing.
    fn sell_form(&self, title: String, held: u32, edit: bool, cx: &mut Context<Self>) -> Div {
        let (price_problem, count_problem) = self.form_problems(cx);
        let valid = price_problem.is_none() && count_problem.is_none();
        let busy = self.busy.is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .bg(rgb(palette().raised))
            .border_l_2()
            .border_color(rgb(palette().gold))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(register(title, 9., palette().platinum))
                    .child(register(
                        format!("TIENES ×{held}"),
                        9.,
                        palette().platinum_deep,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(labelled(
                        "PLATINO POR UNIDAD",
                        self.price.clone(),
                        price_problem,
                    ))
                    .child(labelled("CANTIDAD", self.quantity.clone(), count_problem)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(!edit, |row| {
                        row.child(
                            toggle("visible", "VISIBLE PARA LOS COMPRADORES", self.visible)
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.visible = !v.visible;
                                    cx.notify()
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        stamp(
                            "save",
                            match (self.busy, edit) {
                                (Some(label), _) => label,
                                (None, true) => "GUARDAR ORDEN",
                                (None, false) => "PUBLICAR",
                            },
                        )
                        .when(!valid || busy, |s| s.opacity(0.5))
                        .on_click(cx.listener(|v, _, _, cx| v.save(cx))),
                    )
                    .child(
                        stamp("cancel", "CANCELAR").on_click(cx.listener(|v, _, _, cx| {
                            v.form = None;
                            cx.notify()
                        })),
                    ),
            )
    }

    /// Publishing from the orders tab: a typed name answered by the few listable rows that match.
    fn new_listing(&self, cx: &mut Context<Self>) -> Option<Div> {
        let account = &self.snapshot.account;
        let sellable = self
            .snapshot
            .rows
            .iter()
            .filter(|row| account.listable.contains(&row.id))
            .collect::<Vec<_>>();
        let Some(Form::New { row_id }) = &self.form else {
            return Some(
                div().flex().items_center().gap(px(14.)).child(
                    stamp("new-listing", "+ NUEVA PUBLICACIÓN")
                        .when(sellable.is_empty(), |s| s.opacity(0.5))
                        .on_click(cx.listener(|v, _, window, cx| {
                            v.open_form(Form::New { row_id: None }, window, cx)
                        })),
                )
                .when(sellable.is_empty(), |row| {
                    row.child(prose(if self.snapshot.full {
                        "Ninguna pieza de tu inventario sincronizado se puede publicar todavía."
                    } else {
                        "Publicar desde tu colección necesita el acceso Completo y un inventario sincronizado."
                    }))
                }),
            );
        };
        if let Some(row) = row_id.as_deref().and_then(|id| self.held(id)) {
            return Some(self.sell_form(
                format!("PUBLICAR {}", row.name.to_uppercase()),
                row.quantity,
                false,
                cx,
            ));
        }
        let query = self.query.read(cx).text().trim().to_lowercase();
        let matches = sellable
            .iter()
            .filter(|row| !query.is_empty() && row.name.to_lowercase().contains(&query))
            .take(MATCHES)
            .map(|row| {
                let id = row.id.clone();
                let listed = market::listed_order_for(&account.orders, &row.id).is_some();
                div()
                    .id(SharedString::from(format!("match-{}", row.id)))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(8.))
                    .bg(rgb(palette().touchstone))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(palette().plate)))
                    .child(
                        mark(row.name.to_uppercase(), 13., palette().platinum)
                            .flex_1()
                            .truncate(),
                    )
                    .when(listed, |r| {
                        r.child(hallmark(
                            "YA PUBLICADA",
                            palette().gold,
                            rgb(palette().raised),
                        ))
                    })
                    .child(hallmark(
                        format!("TIENES ×{}", row.quantity),
                        palette().platinum,
                        rgb(palette().raised),
                    ))
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.open_form(
                            Form::New {
                                row_id: Some(id.clone()),
                            },
                            window,
                            cx,
                        )
                    }))
            })
            .collect::<Vec<_>>();
        let empty = matches.is_empty();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(16.))
                .bg(rgb(palette().raised))
                .border_l_2()
                .border_color(rgb(palette().gold))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(register(
                            "NUEVA PUBLICACIÓN · ELIGE UNA PIEZA",
                            9.,
                            palette().platinum,
                        ))
                        .child(stamp("cancel-new", "CANCELAR").on_click(cx.listener(
                            |v, _, _, cx| {
                                v.form = None;
                                cx.notify()
                            },
                        ))),
                )
                .child(self.query.clone())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .bg(rgb(palette().rule))
                        .children(matches),
                )
                .when(empty, |panel| {
                    panel.child(prose(if query.is_empty() {
                        format!(
                            "{} piezas se pueden publicar. Escribe parte del nombre.",
                            sellable.len()
                        )
                    } else {
                        "Ninguna pieza publicable coincide.".into()
                    }))
                }),
        )
    }

    fn order_row(&self, entry: &ReconciledOrder, index: usize, cx: &mut Context<Self>) -> Div {
        let flagged = market::is_flagged(entry.status);
        let order = &entry.order;
        let name = entry.name.clone().unwrap_or_else(|| order.item_id.clone());
        let editable = self.editable(entry);
        let editing = self.form
            == Some(Form::Edit {
                order_id: order.id.clone(),
            });
        let armed = self.armed.as_deref() == Some(order.id.as_str());
        let mut actions = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(6.))
            .w(px(330.))
            .flex_none();
        if let OrderStatus::Overshoot { owned } = entry.status
            && self.snapshot.full
        {
            let id = order.id.clone();
            actions = actions.child(
                stamp(("lower", index), format!("BAJAR A {owned}")).on_click(cx.listener(
                    move |v, _, _, cx| {
                        let id = id.clone();
                        v.run("AJUSTANDO…", cx, move |market| {
                            market
                                .lower(&id)
                                .map(|n| Some(format!("Cantidad ajustada a {n}")))
                        })
                    },
                )),
            );
        }
        if editable.is_some() {
            let id = order.id.clone();
            actions = actions.child(stamp(("edit", index), "EDITAR").on_click(cx.listener(
                move |v, _, window, cx| {
                    v.open_form(
                        Form::Edit {
                            order_id: id.clone(),
                        },
                        window,
                        cx,
                    )
                },
            )));
        }
        let target = entry.clone();
        actions = actions.child(
            choice(
                ("remove", index),
                if armed { "CONFIRMAR" } else { "QUITAR" },
                armed,
            )
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| v.remove(&target, cx))),
        );
        let value = match market::order_value(order) {
            Some(value) => div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.))
                .child(mark(value.to_string(), 14., palette().platinum_dim))
                .child(platinum(14.)),
            None => div().flex().justify_end().child(register(
                market::uncounted_reason(order).unwrap_or("—"),
                8.,
                palette().platinum_deep,
            )),
        };
        let claim = market::status_label(entry).map(|label| {
            let (ink, ground) = match entry.status {
                OrderStatus::Missing | OrderStatus::Overshoot { .. } => {
                    (palette().touchstone, rgb(palette().oxblood))
                }
                _ => (palette().platinum_deep, rgb(palette().plate)),
            };
            hallmark(label, ink, ground)
        });
        div()
            .flex()
            .flex_col()
            .bg(rgb(palette().touchstone))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .h(px(58.))
                    .px(px(12.))
                    .border_l_2()
                    .border_color(rgb(if flagged {
                        palette().oxblood
                    } else {
                        palette().touchstone
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                mark(name.to_uppercase(), 14., palette().platinum)
                                    .truncate()
                                    .when(flagged, |m| m.line_through()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .when(order.kind == warframe_market::OrderKind::Buy, |r| {
                                        r.child(hallmark(
                                            "COMPRA",
                                            palette().platinum,
                                            rgb(palette().raised),
                                        ))
                                    })
                                    .when(!order.visible, |r| {
                                        r.child(hallmark(
                                            "OCULTA",
                                            palette().platinum_deep,
                                            rgb(palette().plate),
                                        ))
                                    })
                                    .children(claim),
                            ),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(4.))
                            .child(mark(order.platinum.to_string(), 16., palette().platinum))
                            .child(platinum(16.))
                            .child(register(
                                format!("× {}", order.quantity),
                                9.,
                                palette().platinum_deep,
                            )),
                    )
                    .child(div().w(px(80.)).flex_none().child(value))
                    .child(actions),
            )
            .when_some(editable.filter(|_| editing), |row, held| {
                row.child(div().px(px(12.)).pb(px(12.)).child(self.sell_form(
                    format!("EDITAR {}", name.to_uppercase()),
                    held.quantity,
                    true,
                    cx,
                )))
            })
    }

    fn linked(&self, cx: &mut Context<Self>) -> Div {
        let account = &self.snapshot.account;
        let relink = account.link == LinkState::NeedsRelink;
        let busy = self.busy.is_some();
        let mut page = div().flex().flex_col().gap(px(18.)).child(self.band());
        if relink {
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .p(px(18.))
                    .border_1()
                    .border_color(rgb(palette().oxblood))
                    .child(register("CREDENCIAL RECHAZADA", 9., palette().oxblood))
                    .child(prose(
                        "warframe.market rechazó la credencial guardada. Las órdenes de abajo son las últimas consultadas; vuelve a iniciar sesión o pega un token nuevo para ponerlas al día.",
                    ))
                    .child(self.link_forms(cx)),
            );
        }
        page = page.child(
            div()
                .flex()
                .justify_between()
                .child(
                    stamp(
                        "refresh-orders",
                        self.busy.unwrap_or("↻ ACTUALIZAR ÓRDENES"),
                    )
                    .when(busy, |s| s.opacity(0.5))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.run("CONSULTANDO…", cx, |market| {
                            market.refresh().map(|()| None)
                        })
                    })),
                )
                .child(
                    stamp("sign-out", "DESVINCULAR CUENTA").on_click(cx.listener(|v, _, _, cx| {
                        v.form = None;
                        v.run("DESVINCULANDO…", cx, |market| {
                            market
                                .sign_out()
                                .map(|()| Some("Cuenta desvinculada".into()))
                        })
                    })),
                ),
        );
        if !relink {
            page = page.child(self.presence_switch(cx));
            if let Some(new) = self.new_listing(cx) {
                page = page.child(new);
            }
        }
        let orders = market::sort_orders(&account.orders);
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .pb(px(10.))
                .border_b_1()
                .border_color(rgb(palette().rule))
                .child(register(
                    format!("{} ÓRDENES", orders.len()),
                    9.,
                    palette().platinum_deep,
                ))
                .child(div().w(px(1.)).h(px(12.)).bg(rgb(palette().rule)))
                .child(register(
                    "PRECIO × CANTIDAD · SUMA",
                    9.,
                    palette().platinum_deep,
                )),
        );
        if orders.is_empty() {
            page.child(prose("No hay órdenes de venta publicadas en esta cuenta."))
        } else {
            let mut rows = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .p(px(1.))
                .bg(rgb(palette().rule));
            for (index, entry) in orders.into_iter().enumerate() {
                rows = rows.child(self.order_row(entry, index, cx));
            }
            page.child(rows)
        }
    }
}

impl Render for MarketView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let linked = self.snapshot.account.link != LinkState::Unlinked;
        let messages = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .when_some(self.error.clone(), |m, error| {
                m.child(
                    div()
                        .px(px(14.))
                        .py(px(10.))
                        .border_1()
                        .border_color(rgb(palette().oxblood))
                        .text_size(px(12.))
                        .text_color(rgb(palette().oxblood))
                        .child(error),
                )
            })
            // The market's own health line carries a failed fetch's reason.
            .when(
                self.error.is_none()
                    && !self.snapshot.health.is_empty()
                    // The healthy line repeats, in English, what the account card already says.
                    && !self.snapshot.health.starts_with("warframe.market account linked")
                    && linked,
                |m| {
                    m.child(register(
                        self.snapshot.health.clone(),
                        9.,
                        palette().platinum_deep,
                    ))
                },
            )
            .when_some(self.notice.clone(), |m, notice| {
                m.child(register(notice.to_uppercase(), 9., palette().gold))
            });
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap(px(32.))
                    .child(mark("MERCADO", 44., palette().platinum))
                    .child(div().max_w(px(330.)).child(prose(
                        "Tus órdenes de venta en warframe.market, comprobadas contra el inventario de esta máquina.",
                    ))),
            )
            .child(messages)
            .child(if linked {
                self.linked(cx)
            } else {
                self.unlinked(cx)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_fetch_reads_its_age_in_spanish() {
        assert_eq!(fetched_ago(None), "Sin consultar todavía");
        assert_eq!(fetched_ago(Some("not a time")), "Sin consultar todavía");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(
            fetched_ago(Some(&(now - 125).to_string())),
            "Consultado hace 2 min"
        );
        assert_eq!(presence_word(Some(Presence::Ingame)), "en partida");
    }
}
