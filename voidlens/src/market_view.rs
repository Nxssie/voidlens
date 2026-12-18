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
/// The room the view actually has: the viewport less the page gutter and the sidebar.
fn available_width(viewport: f32) -> f32 {
    content_width(viewport)
}

fn compact_layout(available: f32) -> bool {
    available < 1020.
}

#[derive(Clone, Copy)]
struct OrderColumns {
    price: f32,
    quantity: f32,
    value: f32,
    actions: f32,
    gap: f32,
}

fn order_columns(available: f32) -> OrderColumns {
    if compact_layout(available) {
        OrderColumns {
            price: 84.,
            quantity: 54.,
            value: 72.,
            actions: 296.,
            gap: 10.,
        }
    } else {
        OrderColumns {
            price: 108.,
            quantity: 64.,
            value: 92.,
            actions: 312.,
            gap: 14.,
        }
    }
}

/// Where an inline error belongs, so it appears beside the control that produced it.
#[derive(Clone, PartialEq, Eq)]
enum Slot {
    Link,
    Refresh,
    Unlink,
    Presence,
    Listing,
    Form,
    Order(String),
}

#[derive(Clone)]
struct Failure {
    slot: Slot,
    text: String,
}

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
    error: Option<Failure>,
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
    /// The sign-out asked once, waiting for the second press.
    unlink_armed: bool,
    /// The width left for the page, refreshed at each render.
    available: f32,
    /// The viewport is under the compact threshold, refreshed at each render.
    narrow: bool,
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
            unlink_armed: false,
            available: available_width(1110.),
            narrow: false,
        };
        view.run("CONSULTANDO…", Slot::Refresh, cx, |market| {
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
        self.unlink_armed = false;
        if self.busy.is_none() {
            self.run("LEYENDO…", Slot::Refresh, cx, |_| Ok(None));
        }
    }

    fn on_field(&mut self, field: Entity<TextField>, event: &FieldEvent, cx: &mut Context<Self>) {
        match event {
            FieldEvent::Changed => {
                if self
                    .error
                    .as_ref()
                    .is_some_and(|f| matches!(&f.slot, Slot::Link | Slot::Form))
                {
                    self.error = None;
                }
                cx.notify()
            }
            FieldEvent::Submitted => {
                if field == self.email || field == self.password || field == self.token {
                    self.link(cx)
                } else if field == self.price || field == self.quantity {
                    self.save(cx)
                }
            }
        }
    }

    fn fail(&mut self, slot: Slot, text: impl Into<String>) {
        self.error = Some(Failure {
            slot,
            text: text.into(),
        });
        self.notice = None;
    }

    fn clear_error_at(&mut self, slots: &[Slot]) {
        if self
            .error
            .as_ref()
            .is_some_and(|failure| slots.contains(&failure.slot))
        {
            self.error = None;
        }
    }

    fn error_for(&self, slot: &Slot) -> Option<Div> {
        let failure = self
            .error
            .as_ref()
            .filter(|failure| &failure.slot == slot)?;
        Some(alert(failure.text.clone()))
    }

    /// Run one market call off the window's thread and draw what the core holds afterwards.
    fn run<F>(&mut self, label: &'static str, slot: Slot, cx: &mut Context<Self>, work: F)
    where
        F: FnOnce(&Market) -> Result<Option<String>, String> + Send + 'static,
    {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label);
        self.error = None;
        self.notice = None;
        self.unlink_armed = false;
        self.armed = None;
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
                        Err(error) => v.error = Some(Failure { slot, text: error }),
                    }
                    cx.notify()
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn link(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        match self.mode {
            LinkMode::Credentials => {
                let email = self.email.read(cx).text().trim().to_owned();
                let password = self.password.read(cx).text().to_owned();
                if email.is_empty() || password.is_empty() {
                    self.fail(Slot::Link, "Escribe el correo y la contraseña");
                    return cx.notify();
                }
                // The password is used once and not kept, even in the field.
                self.password.update(cx, |field, cx| field.clear(cx));
                self.run("VINCULANDO…", Slot::Link, cx, move |market| {
                    market
                        .sign_in(&email, &password)
                        .map(|()| Some("Cuenta vinculada".into()))
                });
            }
            LinkMode::Token => {
                let token = self.token.read(cx).text().trim().to_owned();
                if token.is_empty() {
                    self.fail(Slot::Link, "Pega el token de warframe.market");
                    return cx.notify();
                }
                self.token.update(cx, |field, cx| field.clear(cx));
                self.run("VINCULANDO…", Slot::Link, cx, move |market| {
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
        self.unlink_armed = false;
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
        if self.busy.is_some() {
            return;
        }
        let Some((held, form)) = self.form_target() else {
            return;
        };
        let price = market::parse_price(self.price.read(cx).text());
        let quantity = market::parse_quantity(self.quantity.read(cx).text(), held);
        let (Ok(price), Ok(quantity)) = (price, quantity) else {
            self.fail(Slot::Form, "Revisa el precio y la cantidad");
            return cx.notify();
        };
        self.form = None;
        match form {
            Form::Edit { order_id } => {
                let slot = Slot::Order(order_id.clone());
                self.run("GUARDANDO…", slot, cx, move |market| {
                    market
                        .update(&order_id, price, quantity)
                        .map(|()| Some(format!("Orden actualizada · {price} pl × {quantity}")))
                });
            }
            Form::New { row_id: Some(row) } => {
                let visible = self.visible;
                self.run("PUBLICANDO…", Slot::Listing, cx, move |market| {
                    market
                        .create(&row, price, quantity, visible)
                        .map(|()| Some(format!("Publicada · {price} pl × {quantity}")))
                });
            }
            Form::New { row_id: None } => {}
        }
    }

    fn remove(&mut self, entry: &ReconciledOrder, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let id = entry.order.id.clone();
        // A flagged missing order's removal is the repair it asks for; anything else is asked
        // twice, in place, because it is currently selling.
        if entry.status != OrderStatus::Missing && self.armed.as_deref() != Some(id.as_str()) {
            self.armed = Some(id);
            return cx.notify();
        }
        self.armed = None;
        let slot = Slot::Order(id.clone());
        self.run("QUITANDO…", slot, cx, move |market| {
            market.remove(&id).map(|()| Some("Orden retirada".into()))
        });
    }

    fn confirm_unlink(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.unlink_armed = false;
        self.form = None;
        self.run("DESVINCULANDO…", Slot::Unlink, cx, |market| {
            market
                .sign_out()
                .map(|()| Some("Cuenta desvinculada".into()))
        });
    }

    fn presence(&mut self, wanted: Option<Presence>, auto: bool, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.run("ESTADO…", Slot::Presence, cx, move |market| {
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

fn alert(text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(10.))
        .py(px(7.))
        .bg(rgb(palette().plate))
        .border_l_2()
        .border_color(rgb(palette().oxblood))
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(palette().oxblood))
        .child(text.into())
}

fn platinum(size: f32) -> Img {
    img(PLATINUM_MARK.clone())
        .flex_none()
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
}

/// A button that is really inert while disabled: no pointer cursor, no hover wash and no click.
fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
) -> Stateful<Div> {
    action_stamp(id, label, enabled).px(px(11.)).py(px(7.))
}

/// A stamp that may be the one struck, as the presence row's choices are.
fn choice(id: impl Into<ElementId>, label: &'static str, on: bool, enabled: bool) -> Stateful<Div> {
    let surface = div()
        .id(id)
        .flex_none()
        .px(px(12.))
        .py(px(8.))
        .border_1()
        .when(on, |c| {
            c.bg(rgb(palette().gold)).border_color(rgb(palette().gold))
        })
        .when(!on, |c| {
            c.bg(rgb(palette().plate)).border_color(rgb(if enabled {
                palette().rule_control
            } else {
                palette().rule
            }))
        });
    let surface = if enabled {
        surface.cursor_pointer().hover(|style| {
            if on {
                style.border_color(rgb(palette().platinum))
            } else {
                style
                    .bg(rgb(palette().raised))
                    .border_color(rgb(palette().gold))
            }
        })
    } else {
        surface.cursor_default().opacity(0.55)
    };
    surface.child(register(
        label,
        9.,
        if on {
            palette().touchstone
        } else if enabled {
            palette().platinum
        } else {
            palette().platinum_deep
        },
    ))
}

/// A square toggle with its label, the register's checkbox.
fn toggle(id: &'static str, label: &'static str, on: bool, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .when(enabled, |t| t.cursor_pointer().hover(|s| s.opacity(0.88)))
        .when(!enabled, |t| t.cursor_default().opacity(0.55))
        .child(
            div()
                .size(px(12.))
                .border_1()
                .border_color(rgb(if on {
                    palette().gold
                } else if enabled {
                    palette().rule_control
                } else {
                    palette().rule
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
        .gap(px(5.))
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

fn band_cell(figure: Div, label: &'static str, note: String, first: bool, compact: bool) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .py(px(if compact { 10. } else { 12. }))
        .pr(px(if compact { 10. } else { 14. }))
        .when(!first, |cell| {
            cell.pl(px(if compact { 12. } else { 18. }))
                .border_l_1()
                .border_color(rgb(palette().rule))
        })
        .child(figure)
        .child(register(label, 9., palette().platinum_dim).mt(px(3.)))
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
        let credentials = choice(
            "mode-credentials",
            "CORREO Y CONTRASEÑA",
            self.mode == LinkMode::Credentials,
            !busy,
        );
        let credentials = if !busy {
            credentials.on_click(cx.listener(|v, _, window, cx| {
                v.mode = LinkMode::Credentials;
                if v.error.as_ref().is_some_and(|f| f.slot == Slot::Link) {
                    v.error = None;
                }
                window.focus(&v.email.focus_handle(cx));
                cx.notify()
            }))
        } else {
            credentials
        };
        let token = choice(
            "mode-token",
            "PEGAR UN TOKEN",
            self.mode == LinkMode::Token,
            !busy,
        );
        let token = if !busy {
            token.on_click(cx.listener(|v, _, window, cx| {
                v.mode = LinkMode::Token;
                if v.error.as_ref().is_some_and(|f| f.slot == Slot::Link) {
                    v.error = None;
                }
                window.focus(&v.token.focus_handle(cx));
                cx.notify()
            }))
        } else {
            token
        };
        let modes = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(credentials)
            .child(token);
        let fields = match self.mode {
            LinkMode::Credentials => div()
                .flex()
                .gap(px(10.))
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
        let link = action_button(
            "link",
            self.busy.unwrap_or(match self.mode {
                LinkMode::Credentials => "INICIAR SESIÓN",
                LinkMode::Token => "VINCULAR TOKEN",
            }),
            !busy,
        );
        let link = if !busy {
            link.on_click(cx.listener(|v, _, _, cx| v.link(cx)))
        } else {
            link
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(modes)
            .child(fields)
            .child(prose(note))
            .when_some(self.error_for(&Slot::Link), |f, error| f.child(error))
            .child(div().flex().items_center().gap(px(12.)).child(link))
    }

    fn unlinked(&self, cx: &mut Context<Self>) -> Div {
        let compact = compact_layout(self.available);
        let mut left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(if compact { 14. } else { 16. }))
            .child(register("VINCULAR CUENTA", 9., palette().gold))
            .child(mark(
                "SIN CUENTA VINCULADA",
                if compact { 24. } else { 26. },
                palette().platinum,
            ));
        if let Some(error) = self.error_for(&Slot::Refresh) {
            left = left.child(error);
        }
        left = left.child(self.link_forms(cx));
        div()
            .flex()
            .gap(px(if compact { 22. } else { 32. }))
            .border_t_1()
            .border_color(rgb(palette().rule))
            .pt(px(18.))
            .child(left)
            .child(
                div()
                    .w(px(if compact { 260. } else { 300. }))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(register(
                        "LO QUE HACE LA VINCULACIÓN",
                        9.,
                        palette().platinum,
                    ))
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
        let compact = compact_layout(self.available);
        let narrow = self.narrow;
        let figure_size = if compact { 28. } else { 32. };
        let mark_size = if compact { 22. } else { 24. };
        let half = ((self.available - 1.) / 2.).max(140.);
        let cell = move |index: usize, inner: Div| {
            if narrow {
                let width = if index == 2 { self.available } else { half };
                div().flex_none().w(px(width)).child(inner)
            } else {
                inner
            }
        };
        div()
            .flex()
            .when(narrow, |band| band.flex_wrap())
            .border_t_1()
            .border_b_1()
            .border_color(rgb(palette().rule))
            .child(cell(
                0,
                band_cell(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(mark(
                            account.listed_platinum.to_string(),
                            figure_size,
                            palette().platinum,
                        ))
                        .child(platinum(if compact { 20. } else { 22. })),
                    "PLATINO PUBLICADO",
                    format!(
                        "Solo ventas visibles · {}",
                        fetched_ago(account.fetched_at.as_deref())
                    ),
                    true,
                    compact,
                ),
            ))
            .child(cell(
                1,
                band_cell(
                    mark(
                        account.flagged.to_string(),
                        figure_size,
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
                    compact,
                ),
            ))
            .child(cell(
                2,
                band_cell(
                    mark(
                        if relink { "RECHAZADA" } else { "VINCULADA" },
                        mark_size,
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
                    narrow,
                    compact,
                ),
            ))
    }

    fn refresh_control(&self, cx: &mut Context<Self>) -> Div {
        let enabled = self.busy.is_none();
        let label = self.busy.unwrap_or("↻ ACTUALIZAR ÓRDENES");
        let button = action_button("refresh-orders", label, enabled);
        let button = if enabled {
            button.on_click(cx.listener(|v, _, _, cx| {
                v.run("CONSULTANDO…", Slot::Refresh, cx, |market| {
                    market.refresh().map(|()| None)
                });
            }))
        } else {
            button
        };
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(5.))
            .child(button)
            .when_some(self.error_for(&Slot::Refresh), |column, error| {
                column.child(error)
            })
    }

    fn unlink_control(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy.is_some();
        let control =
            if self.unlink_armed {
                let confirm = action_button("sign-out-confirm", "CONFIRMAR", !busy);
                let confirm = if !busy {
                    confirm.on_click(cx.listener(|v, _, _, cx| v.confirm_unlink(cx)))
                } else {
                    confirm
                };
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .child(register("¿DESVINCULAR?", 9., palette().oxblood))
                    .child(confirm)
                    .child(action_button("sign-out-cancel", "CANCELAR", true).on_click(
                        cx.listener(|v, _, _, cx| {
                            v.unlink_armed = false;
                            cx.notify()
                        }),
                    ))
            } else {
                let button = action_button("sign-out", "DESVINCULAR CUENTA", !busy);
                let button = if !busy {
                    button.on_click(cx.listener(|v, _, _, cx| {
                        v.unlink_armed = true;
                        if v.error.as_ref().is_some_and(|f| f.slot == Slot::Unlink) {
                            v.error = None;
                        }
                        cx.notify()
                    }))
                } else {
                    button
                };
                div().flex().child(button)
            };
        let mut column = div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(5.))
            .child(control);
        if self.unlink_armed {
            column = column.child(
                div()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(rgb(palette().platinum_deep))
                    .child("Se borrará la credencial guardada en esta máquina."),
            );
        }
        if let Some(error) = self.error_for(&Slot::Unlink) {
            column = column.child(error);
        }
        column
    }

    fn account_controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(8.))
            .child(self.refresh_control(cx))
            .child(self.unlink_control(cx))
    }

    fn presence_block(&self, cx: &mut Context<Self>) -> Div {
        let presence = self.snapshot.account.presence;
        let busy = self.busy.is_some();
        let choices_enabled = !presence.auto && !busy;
        let choices = [
            ("p-off", "DESCONECTADO", None),
            ("p-online", "EN LÍNEA", Some(Presence::Online)),
            ("p-ingame", "EN PARTIDA", Some(Presence::Ingame)),
            ("p-invisible", "INVISIBLE", Some(Presence::Invisible)),
        ]
        .map(|(id, label, value)| {
            let button = choice(id, label, presence.wanted == value, choices_enabled);
            if choices_enabled {
                button.on_click(cx.listener(move |v, _, _, cx| v.presence(value, false, cx)))
            } else {
                button
            }
        });
        let auto_enabled = !busy;
        let auto = toggle("p-auto", "SEGUIR EL JUEGO", presence.auto, auto_enabled);
        let auto = if auto_enabled {
            auto.on_click(cx.listener(move |v, _, _, cx| {
                let auto = !v.snapshot.account.presence.auto;
                let wanted = v.snapshot.account.presence.wanted;
                v.presence(if auto { None } else { wanted }, auto, cx)
            }))
        } else {
            auto
        };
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
        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(register("ESTADO EN EL MERCADO", 9., palette().platinum))
                    .children(choices)
                    .child(div().w(px(1.)).h(px(14.)).bg(rgb(palette().rule)))
                    .child(auto),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(rgb(palette().platinum_deep))
                    .child(note),
            );
        if let Some(error) = self.error_for(&Slot::Presence) {
            block = block.child(error);
        }
        block
    }

    fn account_panel(&self, cx: &mut Context<Self>) -> Div {
        let compact = compact_layout(self.available);
        let panel = div()
            .p(px(12.))
            .bg(rgb(palette().plate))
            .border_1()
            .border_color(rgb(palette().rule));
        if compact {
            panel
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(self.presence_block(cx))
                .child(div().w_full().h(px(1.)).bg(rgb(palette().rule)))
                .child(self.account_controls(cx))
        } else {
            panel
                .flex()
                .items_start()
                .justify_between()
                .gap(px(16.))
                .child(self.presence_block(cx).flex_1())
                .child(self.account_controls(cx))
        }
    }

    /// The price and quantity form, for an edit in a row or a new listing.
    fn sell_form(&self, title: String, held: u32, edit: bool, cx: &mut Context<Self>) -> Div {
        let (price_problem, count_problem) = self.form_problems(cx);
        let valid = price_problem.is_none() && count_problem.is_none();
        let busy = self.busy.is_some();
        let save_enabled = valid && !busy;
        let save_label = match (self.busy, edit) {
            (Some(label), _) => label,
            (None, true) => "GUARDAR ORDEN",
            (None, false) => "PUBLICAR",
        };
        let save = action_button("save", save_label, save_enabled);
        let save = if save_enabled {
            save.on_click(cx.listener(|v, _, _, cx| v.save(cx)))
        } else {
            save
        };
        let visible = toggle(
            "visible",
            "VISIBLE PARA LOS COMPRADORES",
            self.visible,
            !busy,
        );
        let visible = if !busy {
            visible.on_click(cx.listener(|v, _, _, cx| {
                v.visible = !v.visible;
                cx.notify()
            }))
        } else {
            visible
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .bg(rgb(palette().raised))
            .border_l_2()
            .border_color(rgb(palette().gold))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        register(title, 9., palette().platinum)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        register(format!("TIENES ×{held}"), 9., palette().platinum_deep)
                            .flex_none(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(labelled(
                        "PLATINO POR UNIDAD",
                        self.price.clone(),
                        price_problem,
                    ))
                    .child(labelled("CANTIDAD", self.quantity.clone(), count_problem)),
            )
            .when_some(self.error_for(&Slot::Form), |form, error| form.child(error))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .when(!edit, |row| row.child(visible))
                    .child(div().flex_1())
                    .child(save)
                    .child(
                        action_button("cancel", "CANCELAR", true).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.form = None;
                                v.clear_error_at(&[Slot::Form]);
                                cx.notify()
                            },
                        )),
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
        let busy = self.busy.is_some();
        let Some(Form::New { row_id }) = &self.form else {
            let enabled = !sellable.is_empty() && !busy;
            let button = action_button("new-listing", "+ NUEVA PUBLICACIÓN", enabled);
            let button = if enabled {
                button.on_click(cx.listener(|v, _, window, cx| {
                    v.open_form(Form::New { row_id: None }, window, cx)
                }))
            } else {
                button
            };
            let mut section = div().flex().flex_col().gap(px(8.)).child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(button)
                    .when(sellable.is_empty(), |row| {
                        row.child(prose(if self.snapshot.full {
                            "Ninguna pieza de tu inventario sincronizado se puede publicar todavía."
                        } else {
                            "Publicar desde tu colección necesita el acceso Completo y un inventario sincronizado."
                        }))
                    }),
            );
            if let Some(error) = self.error_for(&Slot::Listing) {
                section = section.child(error);
            }
            return Some(section);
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
                let enabled = !busy;
                let choice = div()
                    .id(SharedString::from(format!("match-{}", row.id)))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(8.))
                    .bg(rgb(palette().touchstone))
                    .child(
                        mark(row.name.to_uppercase(), 13., palette().platinum)
                            .flex_1()
                            .min_w_0()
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
                    ));
                if enabled {
                    choice
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(palette().plate)))
                        .on_click(cx.listener(move |v, _, window, cx| {
                            v.open_form(
                                Form::New {
                                    row_id: Some(id.clone()),
                                },
                                window,
                                cx,
                            )
                        }))
                } else {
                    choice.cursor_default().opacity(0.6)
                }
            })
            .collect::<Vec<_>>();
        let empty = matches.is_empty();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(14.))
                .bg(rgb(palette().raised))
                .border_l_2()
                .border_color(rgb(palette().gold))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(register(
                            "NUEVA PUBLICACIÓN · ELIGE UNA PIEZA",
                            9.,
                            palette().platinum,
                        ))
                        .child(action_button("cancel-new", "CANCELAR", true).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.form = None;
                                v.clear_error_at(&[Slot::Form, Slot::Listing]);
                                cx.notify()
                            }),
                        )),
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
        let busy = self.busy.is_some();
        let compact = compact_layout(self.available);
        let cols = order_columns(self.available);
        let narrow = self.narrow;
        let mut actions = div().flex().items_center().justify_end().gap(px(5.));
        actions = if narrow {
            actions.w_full().flex_wrap()
        } else {
            actions.w(px(cols.actions)).flex_none()
        };
        if let OrderStatus::Overshoot { owned } = entry.status
            && self.snapshot.full
        {
            let id = order.id.clone();
            let lower = action_button(("lower", index), format!("BAJAR A {owned}"), !busy);
            actions = actions.child(if !busy {
                lower.on_click(cx.listener(move |v, _, _, cx| {
                    let id = id.clone();
                    v.run("AJUSTANDO…", Slot::Order(id.clone()), cx, move |market| {
                        market
                            .lower(&id)
                            .map(|n| Some(format!("Cantidad ajustada a {n}")))
                    })
                }))
            } else {
                lower
            });
        }
        if editable.is_some() {
            let id = order.id.clone();
            let edit = action_button(("edit", index), "EDITAR", !busy);
            actions = actions.child(if !busy {
                edit.on_click(cx.listener(move |v, _, window, cx| {
                    v.open_form(
                        Form::Edit {
                            order_id: id.clone(),
                        },
                        window,
                        cx,
                    )
                }))
            } else {
                edit
            });
        }
        let target = entry.clone();
        let remove = choice(
            ("remove", index),
            if armed { "CONFIRMAR" } else { "QUITAR" },
            armed,
            !busy,
        );
        actions = actions.child(if !busy {
            remove.on_click(cx.listener(move |v, _, _, cx| v.remove(&target, cx)))
        } else {
            remove
        });
        let value = match market::order_value(order) {
            Some(value) => div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(3.))
                .child(mark(value.to_string(), 14., palette().platinum_dim))
                .child(platinum(13.)),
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
        let slot = Slot::Order(order.id.clone());
        let mut name_block = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                mark(name.to_uppercase(), 14., palette().platinum)
                    .truncate()
                    .when(flagged, |m| m.line_through()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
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
            );
        if !narrow {
            name_block = name_block.flex_1();
        }
        let cell = |width: f32, content: Div| {
            if narrow {
                content
            } else {
                content.w(px(width)).flex_none()
            }
        };
        let price = cell(
            cols.price,
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.))
                .child(mark(order.platinum.to_string(), 16., palette().platinum))
                .child(platinum(15.)),
        );
        let quantity_cell = cell(
            cols.quantity,
            div().flex().justify_end().child(register(
                format!("× {}", order.quantity),
                9.,
                palette().platinum_deep,
            )),
        );
        let value_cell = cell(cols.value, value);
        let frame = |d: Div| {
            d.min_h(px(if compact { 48. } else { 52. }))
                .py(px(8.))
                .pl(px(10.))
                .pr(px(10.))
                .border_l_2()
                .border_color(rgb(if flagged {
                    palette().oxblood
                } else {
                    palette().touchstone
                }))
        };
        let main = if narrow {
            frame(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(name_block)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(12.))
                            .child(price)
                            .child(quantity_cell)
                            .child(value_cell),
                    )
                    .child(actions),
            )
        } else {
            frame(
                div()
                    .flex()
                    .items_center()
                    .gap(px(cols.gap))
                    .child(name_block)
                    .child(price)
                    .child(quantity_cell)
                    .child(value_cell)
                    .child(actions),
            )
        };
        let mut row = div()
            .flex()
            .flex_col()
            .bg(rgb(palette().touchstone))
            .child(main)
            .when_some(self.error_for(&slot), |row, error| {
                row.child(div().px(px(12.)).pb(px(8.)).child(error))
            });
        row = row.when_some(editable.filter(|_| editing), |row, held| {
            row.child(div().px(px(12.)).pb(px(10.)).child(self.sell_form(
                format!("EDITAR {}", name.to_uppercase()),
                held.quantity,
                true,
                cx,
            )))
        });
        row
    }

    fn orders_header(&self, count: usize) -> Div {
        let cols = order_columns(self.available);
        let head = |label: &'static str, width: f32| {
            div()
                .w(px(width))
                .flex_none()
                .flex()
                .justify_end()
                .child(register(label, 9., palette().platinum_dim))
        };
        div()
            .flex()
            .items_center()
            .gap(px(cols.gap))
            .py(px(7.))
            .pl(px(12.))
            .pr(px(10.))
            .bg(rgb(palette().plate))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(palette().rule))
            .child(
                register(
                    format!(
                        "{count} {} · ARTÍCULO",
                        if count == 1 { "ORDEN" } else { "ÓRDENES" }
                    ),
                    9.,
                    palette().platinum,
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            )
            .child(head("PRECIO", cols.price))
            .child(head("CANT.", cols.quantity))
            .child(head("SUMA", cols.value))
            .child(head("ACCIONES", cols.actions))
    }

    fn linked(&self, cx: &mut Context<Self>) -> Div {
        let account = &self.snapshot.account;
        let relink = account.link == LinkState::NeedsRelink;
        let compact = compact_layout(self.available);
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(if compact { 10. } else { 12. }))
            .child(self.band());
        if relink {
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(14.))
                    .border_1()
                    .border_color(rgb(palette().oxblood))
                    .child(register("CREDENCIAL RECHAZADA", 9., palette().oxblood))
                    .child(prose(
                        "warframe.market rechazó la credencial guardada. Las órdenes de abajo son las últimas consultadas; vuelve a iniciar sesión o pega un token nuevo para ponerlas al día.",
                    ))
                    .child(self.link_forms(cx)),
            );
            page = page.child(div().flex().justify_end().child(self.account_controls(cx)));
        } else {
            page = page.child(self.account_panel(cx));
            if let Some(new) = self.new_listing(cx) {
                page = page.child(new);
            }
        }
        let orders = market::sort_orders(&account.orders);
        if !self.narrow {
            page = page.child(self.orders_header(orders.len()));
        }
        if orders.is_empty() {
            page.child(prose("No hay órdenes de venta publicadas en esta cuenta.").pt(px(4.)))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = available_width(f32::from(window.viewport_size().width));
        self.available = width;
        let narrow = crate::desktop::compact(f32::from(window.viewport_size().width));
        self.narrow = narrow;
        let compact = compact_layout(width);
        let linked = self.snapshot.account.link != LinkState::Unlinked;
        let refresh_error = self
            .error
            .as_ref()
            .is_some_and(|failure| matches!(&failure.slot, Slot::Refresh));
        // The market's own health line carries a failed fetch's reason.
        let show_health = !refresh_error
            && !self.snapshot.health.is_empty()
            // The healthy line repeats, in English, what the account card already says.
            && !self.snapshot.health.starts_with("warframe.market account linked")
            && linked;
        let notice = self.notice.clone();
        let mut head = div()
            .flex()
            .flex_col()
            .gap(px(if compact { 12. } else { 14. }))
            .child(
                div()
                    .flex()
                    .when(narrow, |head| head.flex_col().items_start())
                    .when(!narrow, |head| head.flex_row().items_end().justify_between())
                    .gap(px(if narrow {
                        6.
                    } else if compact {
                        20.
                    } else {
                        32.
                    }))
                    .child(title("Mercado", if narrow { 22. } else { 30. }))
                    .when(!narrow, |head| {
                        head.child(
                            div()
                                .max_w(px(if compact { 290. } else { 340. }))
                                .child(prose(
                                    "Tus órdenes de venta en warframe.market, comprobadas contra el inventario de esta máquina.",
                                )),
                        )
                    }),
            );
        if show_health || notice.is_some() {
            let mut messages = div().flex().flex_col().gap(px(4.));
            if show_health {
                messages = messages.child(register(
                    self.snapshot.health.clone(),
                    9.,
                    palette().platinum_deep,
                ));
            }
            if let Some(notice) = notice {
                messages = messages.child(register(notice.to_uppercase(), 9., palette().gold));
            }
            head = head.child(messages);
        }
        head.child(if linked {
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

    #[::core::prelude::v1::test]
    fn available_width_reserves_the_gutter_and_sidebar() {
        assert_eq!(available_width(990.), 926.);
        assert_eq!(available_width(1099.), 1035.);
        assert_eq!(available_width(1100.), 892.);
        assert_eq!(available_width(1299.), 1091.);
        assert_eq!(available_width(1300.), 1060.);
        assert_eq!(available_width(1920.), 1680.);
        assert!(compact_layout(902.));
        assert!(!compact_layout(1035.));
    }

    #[::core::prelude::v1::test]
    fn order_columns_leave_room_for_the_article_name() {
        for width in [892., 902., 926., 1035., 1060., 1680.] {
            let cols = order_columns(width);
            let fixed =
                cols.price + cols.quantity + cols.value + cols.actions + cols.gap * 4. + 24.;
            assert!(
                width - fixed >= 280.,
                "{width} leaves {} for the name",
                width - fixed
            );
        }
    }
}
