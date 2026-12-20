//! The linked warframe.market account, as Void Lens holds it: the credential, the item table, the
//! presence socket and the order writes, joined to `app-core` the way TennoScope's Tauri commands
//! joined them (`app/src-tauri/src/lib.rs` and `market_account.rs`).
//!
//! Every call here is blocking and network-bound, so the window runs them off its own thread. The
//! session sits behind its own mutex rather than inside `Backend`: a fetch holds it only to read
//! the credential and to publish what came back, never across the network, and the backend lock
//! is only ever taken inside it, never the other way round.

use crate::{
    backend::Shared,
    settings::{Access, Settings},
};
use app_core::{MarketAccountView, OrderStatus, ReconciledOrder, reconcile_orders};
use local_store::SnapshotMeta;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use warframe_acquisition::RequestPacer;
use warframe_domain::Collection;
use warframe_market::{
    CredentialBacking, CredentialStore, Listing, MarketError, MarketHttp, MarketItems, MarketOrder,
    MarketToken, MarketTransport, NewSellOrder, OrderKind,
};
use warframe_status::{Presence, StatusLink};

/// What the interface says about a failure. None names a credential or an address.
pub fn failure_message(error: MarketError) -> &'static str {
    match error {
        MarketError::Unreachable => tr!(
            "No se pudo contactar con warframe.market",
            "Could not reach warframe.market"
        ),
        MarketError::RateLimited => tr!(
            "warframe.market está limitando las peticiones; prueba en un momento",
            "warframe.market is rate limiting requests; try again in a moment"
        ),
        MarketError::Unauthorized => tr!(
            "La cuenta vinculada necesita iniciar sesión de nuevo",
            "The linked account needs to sign in again"
        ),
        MarketError::Rejected => tr!(
            "warframe.market no aceptó esos datos",
            "warframe.market did not accept those details"
        ),
        MarketError::SigninUnavailable => tr!(
            "El inicio de sesión desde la app no está disponible; vincula pegando un token",
            "Signing in from the app is unavailable; link by pasting a token"
        ),
        MarketError::Malformed => tr!(
            "warframe.market envió una respuesta que Void Lens no entiende",
            "warframe.market sent a response Void Lens does not understand"
        ),
        MarketError::CredentialUnavailable => tr!(
            "No se pudo guardar la credencial en esta máquina",
            "The credential could not be stored on this machine"
        ),
    }
}

pub fn order_not_held() -> &'static str {
    tr!(
        "Esa orden no está en la lista actual",
        "That order is not in the current list"
    )
}

pub fn order_not_overshoot() -> &'static str {
    tr!(
        "Esa orden no supera lo que tienes",
        "That order does not exceed what you have"
    )
}

pub fn order_not_on_a_row() -> &'static str {
    tr!(
        "Esa orden no corresponde a una pieza de tu colección",
        "That order does not match a piece of your collection"
    )
}

pub fn order_not_a_sell() -> &'static str {
    tr!(
        "Solo se pueden editar órdenes de venta",
        "Only sell orders can be edited"
    )
}

pub fn order_exceeds_holding() -> &'static str {
    tr!(
        "Es más de lo que tiene tu colección",
        "That is more than your collection holds"
    )
}

pub fn item_not_owned() -> &'static str {
    tr!(
        "Tu colección no tiene esa pieza",
        "Your collection does not have that piece"
    )
}

pub fn item_not_listable() -> &'static str {
    tr!(
        "Esa pieza no se puede publicar desde Void Lens: warframe.market pide datos que no se conocen",
        "That piece cannot be listed from Void Lens: warframe.market asks for details that are not known"
    )
}

pub fn needs_full() -> &'static str {
    tr!(
        "Los cambios que dependen de tu inventario necesitan el acceso Completo",
        "Changes that depend on your inventory need Full access"
    )
}

pub fn not_linked() -> &'static str {
    tr!(
        "No hay ninguna cuenta de warframe.market vinculada",
        "No warframe.market account is linked"
    )
}

pub fn no_items() -> &'static str {
    tr!(
        "La tabla de objetos de warframe.market aún no se ha cargado",
        "warframe.market's item table has not loaded yet"
    )
}

/// The market's own bounds on a price.
pub const MAX_PLATINUM: u32 = 900_000;

/// A typed price, or the sentence naming the bound it crossed.
pub fn parse_price(text: &str) -> Result<u32, String> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|price| (1..=MAX_PLATINUM).contains(price))
        .ok_or_else(|| {
            trf!(
                "El platino debe ser un número entero de 1 a {}",
                "Platinum must be a whole number from 1 to {}",
                crate::i18n::thousands(u64::from(MAX_PLATINUM))
            )
        })
}

/// A typed count, bounded by what the collection holds: offering more than that is the very
/// overshoot the order list exists to flag.
pub fn parse_quantity(text: &str, held: u32) -> Result<u32, String> {
    let max = held.max(1);
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|quantity| (1..=max).contains(quantity))
        .ok_or_else(|| {
            trf!(
                "La cantidad debe ser un número entero de 1 a {max}",
                "The quantity must be a whole number from 1 to {max}"
            )
        })
}

/// Whether the reconciliation is making a claim about this order rather than declining to.
pub fn is_flagged(status: OrderStatus) -> bool {
    matches!(status, OrderStatus::Missing | OrderStatus::Overshoot { .. })
}

/// What the row says about the order against the collection, or `None` when it matches.
pub fn status_label(entry: &ReconciledOrder) -> Option<String> {
    match entry.status {
        OrderStatus::Missing => Some(tr!("YA NO LA TIENES", "YOU NO LONGER HAVE IT").into()),
        OrderStatus::Overshoot { owned } => Some(trf!(
            "TIENES {owned} DE {} PUBLICADAS",
            "YOU HAVE {owned} OF {} LISTED",
            entry.order.quantity
        )),
        OrderStatus::Unverifiable => Some(tr!("SIN VERIFICAR", "UNVERIFIED").into()),
        OrderStatus::Ok => None,
    }
}

/// One order's share of the listed total: `platinum` prices one trade of `per_trade` units.
pub fn order_value(order: &MarketOrder) -> Option<u32> {
    (order.visible && order.kind == OrderKind::Sell)
        .then(|| order.platinum * (order.quantity / order.per_trade.max(1)))
}

/// Why a row adds nothing to the total, for the rows that do not.
pub fn uncounted_reason(order: &MarketOrder) -> Option<&'static str> {
    if order.kind != OrderKind::Sell {
        Some(tr!("COMPRA", "BUY"))
    } else if !order.visible {
        Some(tr!("OCULTA", "HIDDEN"))
    } else {
        None
    }
}

/// Flagged rows first, then the rest in the order the market sent. Stable, so a refresh after a
/// write does not move the button under the pointer.
pub fn sort_orders(orders: &[ReconciledOrder]) -> Vec<&ReconciledOrder> {
    let mut sorted = orders.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|entry| !is_flagged(entry.status));
    sorted
}

/// The visible sell listing for a collection row, matched on the row the reconciliation resolved,
/// never on the market's opaque item id.
pub fn listed_order_for<'a>(
    orders: &'a [ReconciledOrder],
    row_id: &str,
) -> Option<&'a MarketOrder> {
    orders
        .iter()
        .find(|entry| {
            entry.row_id.as_deref() == Some(row_id)
                && entry.order.visible
                && entry.order.kind == OrderKind::Sell
        })
        .map(|entry| &entry.order)
}

pub fn backing_label(backing: Option<CredentialBacking>) -> &'static str {
    match backing {
        Some(CredentialBacking::Keyring) => {
            tr!("el llavero del sistema", "the system keyring")
        }
        Some(CredentialBacking::Database) => {
            tr!("la base de datos local", "the local database")
        }
        None => tr!("ningún sitio", "nowhere"),
    }
}

pub fn find_order<'a>(view: &'a MarketAccountView, order_id: &str) -> Option<&'a ReconciledOrder> {
    view.orders.iter().find(|entry| entry.order.id == order_id)
}

/// Only an id the held view lists may reach a delete.
pub fn authorize_removal(view: &MarketAccountView, order_id: &str) -> Result<(), &'static str> {
    find_order(view, order_id)
        .map(|_| ())
        .ok_or_else(order_not_held)
}

/// The only quantity a repair may send: the collection's own count on an overshoot.
pub fn authorize_quantity_write(
    view: &MarketAccountView,
    order_id: &str,
) -> Result<u32, &'static str> {
    match find_order(view, order_id).map(|entry| entry.status) {
        Some(OrderStatus::Overshoot { owned }) => Ok(owned),
        _ => Err(order_not_overshoot()),
    }
}

fn held(collection: &Collection, row_id: &str) -> Option<u32> {
    collection
        .entries()
        .find(|entry| entry.item.id.as_str() == row_id)
        .filter(|entry| entry.quantity > 0)
        .map(|entry| entry.quantity)
}

/// An edit is bounded by the holding of the row the order names.
pub fn authorize_update(
    view: &MarketAccountView,
    collection: &Collection,
    order_id: &str,
    quantity: u32,
) -> Result<(), &'static str> {
    let entry = find_order(view, order_id).ok_or_else(order_not_held)?;
    if entry.order.kind != OrderKind::Sell {
        return Err(order_not_a_sell());
    }
    let row_id = entry.row_id.as_deref().ok_or_else(order_not_on_a_row)?;
    if quantity > held(collection, row_id).ok_or_else(item_not_owned)? {
        return Err(order_exceeds_holding());
    }
    Ok(())
}

/// The listing a sell may publish: a held row, resolved through the item table, which alone
/// answers the rank, subtype and per-trade size the create body needs.
pub fn authorize_sell<'a>(
    items: &'a MarketItems,
    collection: &Collection,
    row_id: &str,
) -> Result<Listing<'a>, &'static str> {
    let entry = collection
        .entries()
        .find(|entry| entry.item.id.as_str() == row_id)
        .filter(|entry| entry.quantity > 0)
        .ok_or_else(item_not_owned)?;
    items
        .listing_for(row_id, entry.at_max_rank().unwrap_or(false))
        .ok_or_else(item_not_listable)
}

/// Which credential a read belongs to, so a reply that lands after a sign-out or a write is
/// dropped rather than resurrecting what was discarded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Generation(u64);

pub struct MarketSession {
    store: Box<dyn CredentialStore + Send + Sync>,
    /// 1.6 MB and one request: fetched once per launch.
    items: Option<Arc<MarketItems>>,
    generation: Generation,
}

impl MarketSession {
    pub fn new(store: Box<dyn CredentialStore + Send + Sync>) -> Self {
        Self {
            store,
            items: None,
            generation: Generation(0),
        }
    }

    fn token(&self) -> Result<Option<MarketToken>, MarketError> {
        self.store.load()
    }

    fn adopt(&mut self, token: MarketToken) -> Result<(), MarketError> {
        self.store
            .store(&token)
            .inspect_err(|error| log::warn!("market: credential not stored: {error}"))
    }

    fn forget(&mut self) -> Result<(), MarketError> {
        self.items = None;
        self.advance();
        self.store.clear()
    }

    fn advance(&mut self) {
        self.generation = Generation(self.generation.0.wrapping_add(1));
    }
}

/// The presence socket, whether it follows the game, and what it was last asked to hold.
#[derive(Default)]
pub struct PresenceHold {
    /// Open only while a status is held. Dropping it is going offline: the server has no
    /// settable `offline`.
    link: Option<StatusLink>,
    automatic: bool,
    wanted: Option<Presence>,
}

impl PresenceHold {
    fn request(
        &mut self,
        wanted: Option<Presence>,
        automatic: bool,
        token: impl FnOnce() -> Result<String, String>,
    ) -> Result<(), String> {
        self.automatic = automatic;
        match wanted {
            None => self.release(),
            Some(status) => {
                match &self.link {
                    Some(link) => link.set(status),
                    None => self.link = Some(StatusLink::connect(token()?, status)),
                }
                self.wanted = Some(status);
            }
        }
        Ok(())
    }

    fn follow(&mut self, derived: Presence) {
        if !self.automatic || self.wanted == Some(derived) {
            return;
        }
        self.wanted = Some(derived);
        if let Some(link) = &self.link {
            link.set(derived);
        }
    }

    fn sign_out(&mut self) {
        self.release();
        self.automatic = false;
    }

    fn view(&self) -> app_core::PresenceView {
        app_core::PresenceView {
            status: self.link.as_ref().and_then(StatusLink::committed),
            wanted: self.wanted,
            auto: self.automatic,
        }
    }

    fn release(&mut self) {
        self.link = None;
        self.wanted = None;
    }
}

type Connect = Box<dyn Fn() -> Result<Box<dyn MarketTransport>, MarketError> + Send + Sync>;
type OpenStore = Box<dyn Fn() -> Box<dyn CredentialStore + Send + Sync> + Send + Sync>;
type GameRunning = Box<dyn Fn() -> bool + Send + Sync>;

/// A collection row the sell form can offer.
#[derive(Clone, Debug)]
pub struct HeldRow {
    pub id: String,
    pub name: String,
    pub quantity: u32,
    pub platinum: Option<u32>,
}

/// What the market tab draws, read from the core in one go.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub account: MarketAccountView,
    pub rows: Vec<HeldRow>,
    /// The health row's message, which carries a failed fetch's reason.
    pub health: String,
    pub full: bool,
}

pub struct Market {
    backend: Shared,
    connect: Connect,
    open_store: OpenStore,
    game_running: GameRunning,
    /// Opened on first use, off the window's thread: probing the keyring talks to D-Bus.
    session: Mutex<Option<MarketSession>>,
    presence: Mutex<PresenceHold>,
}

fn now_unix() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string()
}

impl Market {
    pub fn new(backend: Shared, database: PathBuf, pacer: RequestPacer) -> Self {
        Self::with_parts(
            backend,
            Box::new(move || {
                MarketHttp::new(pacer.clone())
                    .map(|transport| Box::new(transport) as Box<dyn MarketTransport>)
            }),
            Box::new(move || warframe_market::open_credential_store(database.clone())),
            Box::new(|| crate::backend::game_pid().is_some()),
        )
    }

    fn with_parts(
        backend: Shared,
        connect: Connect,
        open_store: OpenStore,
        game_running: GameRunning,
    ) -> Self {
        Self {
            backend,
            connect,
            open_store,
            game_running,
            session: Mutex::new(None),
            presence: Mutex::new(PresenceHold::default()),
        }
    }

    fn session(&self) -> MutexGuard<'_, Option<MarketSession>> {
        let mut guard = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.is_none() {
            *guard = Some(MarketSession::new((self.open_store)()));
        }
        guard
    }

    fn with_session<R>(&self, work: impl FnOnce(&mut MarketSession) -> R) -> R {
        let mut guard = self.session();
        work(guard.as_mut().expect("opened just above"))
    }

    fn presence(&self) -> MutexGuard<'_, PresenceHold> {
        self.presence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn full(settings: &Settings) -> bool {
        settings.access == Some(Access::Full)
    }

    fn transport(&self) -> Result<Box<dyn MarketTransport>, String> {
        (self.connect)().map_err(|error| failure_message(error).to_owned())
    }

    /// The tab's state as the core now holds it.
    pub fn snapshot(&self) -> Snapshot {
        let presence = self.presence().view();
        let mut backend = self.backend.lock();
        let _ = backend.core.set_presence(presence);
        let full = Self::full(&backend.settings);
        let Ok(view) = backend.core.current_view() else {
            return Snapshot::default();
        };
        Snapshot {
            rows: view
                .collection()
                .items()
                .iter()
                .filter(|item| item.quantity() > 0)
                .map(|item| HeldRow {
                    id: item.id().to_owned(),
                    name: item.name().to_owned(),
                    quantity: item.quantity(),
                    platinum: item.platinum(),
                })
                .collect(),
            health: view.health().market_account().message().to_owned(),
            account: view.market_account().clone(),
            full,
        }
    }

    /// Fetch the account and publish it. A failed fetch keeps the orders already held and says
    /// why in the health row.
    pub fn refresh(&self) -> Result<(), String> {
        let (token, backing, cached, generation) = self.with_session(|session| {
            (
                session.token(),
                session.store.backing(),
                session.items.clone(),
                session.generation,
            )
        });
        let token = token.map_err(|error| failure_message(error).to_owned())?;
        let Some(token) = token else {
            let guard = self.session();
            if guard.as_ref().is_some_and(|s| s.generation == generation) {
                let _ = self
                    .backend
                    .lock()
                    .core
                    .set_market_account(MarketAccountView::unlinked(), None);
            }
            return Ok(());
        };
        let (full, collection, snapshot) = {
            let backend = self.backend.lock();
            let full = Self::full(&backend.settings);
            let collection = backend.core.collection_for_reconciliation().map_err(|_| {
                tr!(
                    "No se pudo leer la colección",
                    "Could not read the collection"
                )
                .to_owned()
            })?;
            let snapshot = if full {
                backend.core.latest_snapshot_meta().ok().flatten()
            } else {
                None
            };
            (full, collection, snapshot)
        };
        let transport = self.transport()?;
        let evidence = full.then_some((&collection, snapshot.as_ref()));
        let outcome = fetch_account(
            transport.as_ref(),
            &token,
            backing,
            cached,
            evidence,
            &now_unix(),
        );
        let mut guard = self.session();
        let session = guard.as_mut().expect("opened just above");
        if session.generation != generation {
            return Ok(());
        }
        let mut backend = self.backend.lock();
        match outcome {
            Ok(fetched) => {
                session.items = Some(Arc::clone(&fetched.items));
                match session.adopt(fetched.renewed) {
                    Ok(()) => {
                        let _ = backend
                            .core
                            .set_market_account(fetched.view, Some(fetched.items));
                        Ok(())
                    }
                    Err(error) => {
                        let message = failure_message(error);
                        let _ = backend.core.record_market_account_failure(message);
                        Err(message.to_owned())
                    }
                }
            }
            Err(error) => {
                let message = failure_message(error);
                let _ = backend.core.record_market_account_failure(message);
                Err(message.to_owned())
            }
        }
    }

    pub fn sign_in(&self, email: &str, password: &str) -> Result<(), String> {
        let transport = self.transport()?;
        let token = warframe_market::sign_in(transport.as_ref(), email.trim(), password)
            .map_err(|error| failure_message(error).to_owned())?;
        self.adopt_and_refresh(token)
    }

    pub fn link_token(&self, token: &str) -> Result<(), String> {
        let token = token.trim();
        let token = token
            .strip_prefix("JWT ")
            .or_else(|| token.strip_prefix("Bearer "))
            .unwrap_or(token);
        let transport = self.transport()?;
        let verified =
            warframe_market::verify_token(transport.as_ref(), &MarketToken::new(token.to_owned()))
                .map_err(|error| failure_message(error).to_owned())?;
        self.adopt_and_refresh(verified)
    }

    fn adopt_and_refresh(&self, token: MarketToken) -> Result<(), String> {
        self.with_session(|session| {
            session.advance();
            session.adopt(token)
        })
        .map_err(|error| failure_message(error).to_owned())?;
        log::info!("market: linked");
        self.refresh()
    }

    pub fn sign_out(&self) -> Result<(), String> {
        let cleared = self.with_session(MarketSession::forget);
        self.presence().sign_out();
        let _ = self
            .backend
            .lock()
            .core
            .set_market_account(MarketAccountView::unlinked(), None);
        cleared.map_err(|error| failure_message(error).to_owned())
    }

    /// Run one write with the stored credential, keep the renewed token and refresh, so the list
    /// shows what the account now holds.
    fn write<F>(&self, kind: &'static str, write: F) -> Result<(), String>
    where
        F: FnOnce(&dyn MarketTransport, &MarketToken) -> Result<MarketToken, MarketError>,
    {
        let token = self
            .with_session(|session| session.token())
            .map_err(|error| failure_message(error).to_owned())?
            .ok_or_else(|| failure_message(MarketError::Unauthorized).to_owned())?;
        let transport = self.transport()?;
        let renewed = write(transport.as_ref(), &token).map_err(|error| {
            log::warn!("market: order {kind} failed: {error}");
            failure_message(error).to_owned()
        })?;
        log::info!("market: order {kind} ok");
        let _ = self.with_session(|session| {
            session.advance();
            session.adopt(renewed)
        });
        self.refresh()
    }

    fn require_full(&self) -> Result<(), String> {
        if Self::full(&self.backend.lock().settings) {
            Ok(())
        } else {
            Err(needs_full().to_owned())
        }
    }

    pub fn remove(&self, order_id: &str) -> Result<(), String> {
        authorize_removal(self.backend.lock().core.market_account(), order_id)
            .map_err(str::to_owned)?;
        self.write("remove", |transport, token| {
            warframe_market::delete_order(transport, token, order_id)
        })
    }

    pub fn lower(&self, order_id: &str) -> Result<u32, String> {
        self.require_full()?;
        let quantity =
            authorize_quantity_write(self.backend.lock().core.market_account(), order_id)
                .map_err(str::to_owned)?;
        self.write("quantity", |transport, token| {
            warframe_market::set_order_quantity(transport, token, order_id, quantity)
        })?;
        Ok(quantity)
    }

    pub fn update(&self, order_id: &str, platinum: u32, quantity: u32) -> Result<(), String> {
        self.require_full()?;
        {
            let backend = self.backend.lock();
            let collection = backend.core.collection_for_reconciliation().map_err(|_| {
                tr!(
                    "No se pudo leer la colección",
                    "Could not read the collection"
                )
                .to_owned()
            })?;
            authorize_update(
                backend.core.market_account(),
                &collection,
                order_id,
                quantity,
            )
            .map_err(str::to_owned)?;
        }
        self.write("update", |transport, token| {
            warframe_market::update_order(transport, token, order_id, platinum, quantity)
        })
    }

    pub fn create(
        &self,
        row_id: &str,
        platinum: u32,
        quantity: u32,
        visible: bool,
    ) -> Result<(), String> {
        self.require_full()?;
        let items = self
            .with_session(|session| session.items.clone())
            .ok_or_else(|| no_items().to_owned())?;
        let collection = self
            .backend
            .lock()
            .core
            .collection_for_reconciliation()
            .map_err(|_| {
                tr!(
                    "No se pudo leer la colección",
                    "Could not read the collection"
                )
                .to_owned()
            })?;
        let held = held(&collection, row_id).ok_or_else(|| item_not_owned().to_owned())?;
        if quantity > held {
            return Err(order_exceeds_holding().to_owned());
        }
        let listing = authorize_sell(&items, &collection, row_id).map_err(str::to_owned)?;
        self.write("create", |transport, token| {
            warframe_market::create_order(
                transport,
                token,
                NewSellOrder::from_listing(listing, platinum, quantity, visible),
            )
        })
    }

    /// Hold a status, go offline (`None`), or follow the game (`auto`).
    pub fn set_presence(&self, wanted: Option<Presence>, auto: bool) -> Result<(), String> {
        let wanted = if auto { Some(self.derived()) } else { wanted };
        let mut presence = self.presence();
        presence.request(wanted, auto, || {
            self.with_session(|session| session.token())
                .map_err(|error| failure_message(error).to_owned())?
                .map(|token| token.expose().to_owned())
                .ok_or_else(|| not_linked().to_owned())
        })
    }

    /// Move an automatic hold onto what the game says now. Cheap when nothing changed.
    pub fn follow_game(&self) {
        let mut presence = self.presence();
        if presence.automatic {
            presence.follow(self.derived());
        }
    }

    /// What the socket holds now, after following the game if that is what was asked for.
    pub fn presence_view(&self) -> app_core::PresenceView {
        self.follow_game();
        self.presence().view()
    }

    fn derived(&self) -> Presence {
        if (self.game_running)() {
            Presence::Ingame
        } else {
            Presence::Online
        }
    }
}

/// What one unlocked fetch produced.
pub struct Fetched {
    pub items: Arc<MarketItems>,
    pub renewed: MarketToken,
    pub view: MarketAccountView,
}

/// The network half of a refresh. Without inventory evidence (below Full access) orders reconcile
/// against an empty collection and no snapshot, so every one is unverifiable and none is accused.
/// A refused credential is the account's own state, not an error.
pub fn fetch_account(
    transport: &dyn MarketTransport,
    token: &MarketToken,
    backing: CredentialBacking,
    cached: Option<Arc<MarketItems>>,
    evidence: Option<(&Collection, Option<&SnapshotMeta>)>,
    now: &str,
) -> Result<Fetched, MarketError> {
    let items = match cached {
        Some(items) => items,
        None => Arc::new(MarketItems::fetch(transport)?),
    };
    match warframe_market::list_mine(transport, token) {
        Ok((orders, renewed)) => {
            let empty = Collection::default();
            let (collection, snapshot) = evidence.unwrap_or((&empty, None));
            let reconciled = reconcile_orders(&orders, &items, collection, snapshot);
            Ok(Fetched {
                items,
                renewed,
                view: MarketAccountView::linked(backing, reconciled, now.to_owned()),
            })
        }
        Err(MarketError::Unauthorized) => Ok(Fetched {
            items,
            renewed: token.clone(),
            view: MarketAccountView::needs_relink(),
        }),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::LinkState;
    use local_store::SnapshotInstant;
    use std::collections::VecDeque;
    use warframe_domain::{CatalogItem, Category, InventoryEntry, InventorySnapshot, ItemId};
    use warframe_market::{DatabaseStore, MarketRequest, MarketResponse, Method};

    const CHASSIS: &str = "/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeChassisComponent";
    const HELMET: &str = "/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeHelmetComponent";

    const ITEMS: &str = r#"{"data":[
        {"id":"chassis","gameRef":"/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeChassisComponent","i18n":{"en":{"name":"Saryn Prime Chassis Blueprint"}}},
        {"id":"helmet","gameRef":"/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeHelmetComponent","i18n":{"en":{"name":"Saryn Prime Neuroptics Blueprint"}}},
        {"id":"systems","gameRef":"/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeSystemsComponent","i18n":{"en":{"name":"Saryn Prime Systems Blueprint"}}}
    ]}"#;

    /// Three sell orders, all older than any snapshot taken now: one the collection covers, one
    /// it holds fewer of, one it holds none of.
    const ORDERS: &str = r#"{"data":[
        {"id":"o-ok","itemId":"chassis","type":"sell","platinum":10,"quantity":1,"visible":true,"updatedAt":"2001-01-01T00:00:00Z"},
        {"id":"o-over","itemId":"helmet","type":"sell","platinum":20,"quantity":5,"visible":true,"updatedAt":"2001-01-01T00:00:00Z"},
        {"id":"o-gone","itemId":"systems","type":"sell","platinum":7,"quantity":1,"visible":false,"updatedAt":"2001-01-01T00:00:00Z"}
    ]}"#;

    /// Each request as method, path and body.
    type Seen = Arc<Mutex<Vec<(Method, String, Option<String>)>>>;

    /// Answers by route and remembers what was asked, with the token kept out of the record.
    #[derive(Clone, Default)]
    struct Fake {
        seen: Seen,
        failures: Arc<Mutex<VecDeque<u16>>>,
    }

    impl Fake {
        fn seen(&self) -> Vec<(Method, String, Option<String>)> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl MarketTransport for Fake {
        fn send(&self, request: MarketRequest) -> Result<MarketResponse, MarketError> {
            let route = request.url.rsplit_once(".market/").unwrap().1.to_owned();
            self.seen
                .lock()
                .unwrap()
                .push((request.method, route.clone(), request.body.clone()));
            if let Some(status) = self.failures.lock().unwrap().pop_front() {
                return Ok(MarketResponse {
                    status,
                    authorization: None,
                    body: Vec::new(),
                });
            }
            let body = match route.as_str() {
                "v2/items" => ITEMS,
                "v2/orders/my" => ORDERS,
                _ => "{}",
            };
            Ok(MarketResponse {
                status: 200,
                authorization: Some("JWT renewed".into()),
                body: body.as_bytes().to_vec(),
            })
        }
    }

    struct Rig {
        _dir: tempfile::TempDir,
        market: Market,
        fake: Fake,
    }

    fn rig(access: Access) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let backend = Shared::open(dir.path()).unwrap();
        {
            let mut held = backend.lock();
            held.settings.access = Some(access);
            held.core.set_reads_inventory(access == Access::Full);
            let entry = |path: &str, name: &str, quantity| {
                InventoryEntry::new(
                    CatalogItem::new(ItemId::new(path).unwrap(), name, Category::PrimePart)
                        .unwrap(),
                    quantity,
                )
            };
            let snapshot = InventorySnapshot::coherent(vec![
                entry(CHASSIS, "Saryn Prime Chassis Blueprint", 2),
                entry(HELMET, "Saryn Prime Neuroptics Blueprint", 3),
            ])
            .unwrap();
            let meta = SnapshotMeta::new(
                SnapshotInstant::from_system_time(SystemTime::now()).unwrap(),
                "test".into(),
                "test".into(),
            )
            .unwrap();
            held.core.apply_inventory_snapshot(snapshot, meta).unwrap();
        }
        let fake = Fake::default();
        let transport = fake.clone();
        let database = dir.path().join(crate::store::DATABASE);
        let market = Market::with_parts(
            backend,
            Box::new(move || Ok(Box::new(transport.clone()) as Box<dyn MarketTransport>)),
            Box::new(move || Box::new(DatabaseStore::new(database.clone()))),
            Box::new(|| true),
        );
        Rig {
            _dir: dir,
            market,
            fake,
        }
    }

    fn status_of(snapshot: &Snapshot, id: &str) -> OrderStatus {
        find_order(&snapshot.account, id).unwrap().status
    }

    #[test]
    fn an_unlinked_account_asks_the_network_nothing() {
        let rig = rig(Access::Full);
        rig.market.refresh().unwrap();
        assert!(rig.fake.seen().is_empty());
        assert_eq!(rig.market.snapshot().account.link, LinkState::Unlinked);
    }

    #[test]
    fn signing_in_links_and_reconciles_against_the_collection() {
        let rig = rig(Access::Full);
        rig.market.sign_in(" tenno@example.com ", "secret").unwrap();
        let snapshot = rig.market.snapshot();
        assert_eq!(snapshot.account.link, LinkState::Linked);
        assert_eq!(snapshot.account.backing, Some(CredentialBacking::Database));
        assert_eq!(status_of(&snapshot, "o-ok"), OrderStatus::Ok);
        assert_eq!(
            status_of(&snapshot, "o-over"),
            OrderStatus::Overshoot { owned: 3 }
        );
        assert_eq!(status_of(&snapshot, "o-gone"), OrderStatus::Missing);
        // The hidden order adds nothing: 10 × 1 + 20 × 5.
        assert_eq!(snapshot.account.listed_platinum, 110);
        assert_eq!(snapshot.account.flagged, 2);
        let flagged_first = sort_orders(&snapshot.account.orders)
            .iter()
            .map(|entry| entry.order.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(flagged_first, ["o-over", "o-gone", "o-ok"]);
        assert_eq!(
            snapshot.account.listable.len(),
            2,
            "both held rows resolve to a listing"
        );
        let routes = rig.fake.seen();
        assert_eq!(routes[0].1, "v1/auth/signin");
        assert_eq!(routes[1].1, "v2/items");
        assert_eq!(routes[2].1, "v2/orders/my");
    }

    #[test]
    fn below_full_access_nothing_is_accused_and_nothing_inventory_bound_is_written() {
        let rig = rig(Access::Companion);
        rig.market.link_token("JWT pasted").unwrap();
        let snapshot = rig.market.snapshot();
        assert!(
            snapshot
                .account
                .orders
                .iter()
                .all(|entry| entry.status == OrderStatus::Unverifiable)
        );
        assert_eq!(snapshot.account.flagged, 0);
        assert!(snapshot.account.listable.is_empty());
        assert_eq!(rig.market.lower("o-over"), Err(needs_full().to_owned()));
        assert_eq!(
            rig.market.create(CHASSIS, 10, 1, true),
            Err(needs_full().to_owned())
        );
        // Removal needs no inventory.
        rig.market.remove("o-ok").unwrap();
    }

    #[test]
    fn writes_are_checked_against_the_held_view_before_any_request() {
        let rig = rig(Access::Full);
        rig.market.sign_in("tenno@example.com", "secret").unwrap();
        let before = rig.fake.seen().len();
        assert_eq!(
            rig.market.remove("forged"),
            Err(order_not_held().to_owned())
        );
        assert_eq!(
            rig.market.lower("o-ok"),
            Err(order_not_overshoot().to_owned())
        );
        assert_eq!(
            rig.market.update("o-ok", 12, 3),
            Err(order_exceeds_holding().to_owned())
        );
        assert_eq!(
            rig.market.create(CHASSIS, 12, 3, true),
            Err(order_exceeds_holding().to_owned())
        );
        assert_eq!(
            rig.market.create("/Lotus/Nothing", 12, 1, true),
            Err(item_not_owned().to_owned())
        );
        assert_eq!(rig.fake.seen().len(), before);
    }

    #[test]
    fn each_write_sends_its_own_body_then_refreshes() {
        let rig = rig(Access::Full);
        rig.market.sign_in("tenno@example.com", "secret").unwrap();
        assert_eq!(rig.market.lower("o-over"), Ok(3));
        rig.market.update("o-ok", 15, 2).unwrap();
        rig.market.create(HELMET, 30, 2, false).unwrap();
        rig.market.remove("o-gone").unwrap();
        let writes = rig
            .fake
            .seen()
            .into_iter()
            .filter(|(_, route, _)| route.starts_with("v2/order") && route != "v2/orders/my")
            .collect::<Vec<_>>();
        assert_eq!(
            writes,
            [
                (
                    Method::Patch,
                    "v2/order/o-over".into(),
                    Some(r#"{"quantity":3}"#.into())
                ),
                (
                    Method::Patch,
                    "v2/order/o-ok".into(),
                    Some(r#"{"platinum":15,"quantity":2}"#.into())
                ),
                (
                    Method::Post,
                    "v2/order".into(),
                    Some(
                        r#"{"itemId":"helmet","type":"sell","platinum":30,"quantity":2,"visible":false}"#
                            .into()
                    )
                ),
                (Method::Delete, "v2/order/o-gone".into(), None),
            ]
        );
    }

    #[test]
    fn a_refused_credential_is_a_relink_and_a_sign_out_forgets_it() {
        let rig = rig(Access::Full);
        rig.market.sign_in("tenno@example.com", "secret").unwrap();
        rig.fake.failures.lock().unwrap().push_back(401);
        rig.market.refresh().unwrap();
        assert_eq!(rig.market.snapshot().account.link, LinkState::NeedsRelink);
        rig.market.sign_out().unwrap();
        assert_eq!(rig.market.snapshot().account.link, LinkState::Unlinked);
        let before = rig.fake.seen().len();
        rig.market.refresh().unwrap();
        assert_eq!(rig.fake.seen().len(), before, "no credential, no request");
    }

    #[test]
    fn a_failed_fetch_keeps_the_orders_and_says_why() {
        let rig = rig(Access::Full);
        rig.market.sign_in("tenno@example.com", "secret").unwrap();
        rig.fake.failures.lock().unwrap().push_back(429);
        assert_eq!(
            rig.market.refresh(),
            Err(failure_message(MarketError::RateLimited).to_owned())
        );
        let snapshot = rig.market.snapshot();
        assert_eq!(snapshot.account.orders.len(), 3);
        assert_eq!(snapshot.health, failure_message(MarketError::RateLimited));
    }

    #[test]
    fn a_bad_sign_in_stores_nothing() {
        let rig = rig(Access::Full);
        rig.fake.failures.lock().unwrap().push_back(401);
        assert_eq!(
            rig.market.sign_in("tenno@example.com", "wrong"),
            Err(failure_message(MarketError::Rejected).to_owned())
        );
        assert_eq!(rig.market.snapshot().account.link, LinkState::Unlinked);
    }

    #[test]
    fn presence_offline_needs_no_socket_and_auto_follows_the_game() {
        let rig = rig(Access::Full);
        rig.market.set_presence(None, false).unwrap();
        assert_eq!(rig.market.snapshot().account.presence.wanted, None);
        assert_eq!(
            rig.market.set_presence(Some(Presence::Online), false),
            Err(not_linked().to_owned())
        );
    }

    #[test]
    fn typed_figures_are_bounded() {
        assert_eq!(parse_price(" 25 "), Ok(25));
        assert!(parse_price("0").is_err());
        assert!(parse_price("900001").is_err());
        assert!(parse_price("12.5").is_err());
        assert!(parse_price("").is_err());
        assert_eq!(parse_quantity("3", 3), Ok(3));
        assert_eq!(
            parse_quantity("4", 3),
            Err("La cantidad debe ser un número entero de 1 a 3".into())
        );
        assert_eq!(parse_quantity("1", 0), Ok(1));
        assert!(parse_quantity("-1", 5).is_err());
    }

    #[test]
    fn a_row_says_what_it_adds_to_the_total() {
        let order = |kind, visible, quantity, per_trade| MarketOrder {
            id: "o".into(),
            item_id: "i".into(),
            kind,
            platinum: 18,
            quantity,
            per_trade,
            rank: None,
            subtype: None,
            visible,
            updated_at: None,
        };
        assert_eq!(order_value(&order(OrderKind::Sell, true, 12, 6)), Some(36));
        assert_eq!(order_value(&order(OrderKind::Sell, false, 1, 1)), None);
        assert_eq!(
            uncounted_reason(&order(OrderKind::Sell, false, 1, 1)),
            Some("OCULTA")
        );
        assert_eq!(
            uncounted_reason(&order(OrderKind::Buy, true, 1, 1)),
            Some("COMPRA")
        );
        assert_eq!(uncounted_reason(&order(OrderKind::Sell, true, 1, 1)), None);
    }
}
