use crate::{
    about_view::AboutView,
    arsenal_view::ArsenalView,
    backend::{self, Shared, SyncOutcome},
    chart,
    desktop::{self as theme, *},
    diagnostics_view::{DiagnosticsView, Signals},
    hint_window::{self, HintSlip},
    inventory_view::{InventoryView, OpenAccess},
    kiosk_window,
    market_view::MarketView,
    mission::{Mission, Scope, Selection},
    overlay_window::{self, Overlay},
    pool_window::{self, PoolSlip},
    relics_view::RelicsView,
    reward_set,
    settings::{Access, always_off},
    settings_view::{SettingsEvent, SettingsView},
    store, thumbs, updater,
    watcher::{self, Idle, Message, StatusKind},
};
use gpui::{prelude::*, *};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use warframe_acquisition::{
    MARKET_MIN_GAP, MarketPriceSource, PriceHistoryHttp, PriceLookup, RequestPacer, SellAdvice,
    SellVerdict, WarframeMarketHttp, advise,
};
use warframe_domain::{Category, MasteryMark};
/// How long a picked row's cheapest seller stands before picking it again asks once more.
const LOWEST_FRESH: Duration = Duration::from_secs(5 * 60);
/// Pieces per page before the first render measures the window.
const PAGE: usize = 8;

/// What the collection's header says the log follower is doing, drawn in the active language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Monitor {
    PreparingReader,
    Idle(Idle),
    Activity(StatusKind),
    Rewards {
        cards: usize,
        live: usize,
    },
    PreparingDemo,
    ReaderUnavailable,
    OverlayUnavailable(String),
    ClickThroughFailed,
    OverlayClosed,
    /// A line written elsewhere (the Ducat Kiosk), drawn as it comes.
    External(String),
}

#[derive(Clone, Copy)]
enum Tone {
    Working,
    Problem,
    ReaderOff,
    Listening,
    Waiting,
}

impl Monitor {
    pub fn text(&self) -> String {
        match self {
            Self::PreparingReader => tr!("Preparando lector…", "Preparing reader…").to_owned(),
            Self::Idle(idle) => idle.text().to_owned(),
            Self::Activity(kind) => kind.text(),
            Self::Rewards { cards, live } => trf!(
                "{cards} recompensas · {live} en vivo",
                "{cards} rewards · {live} live"
            ),
            Self::PreparingDemo => tr!("Preparando prueba…", "Preparing demo…").to_owned(),
            Self::ReaderUnavailable => tr!("Lector no disponible", "Reader unavailable").to_owned(),
            Self::OverlayUnavailable(error) => trf!(
                "Overlay no disponible · {error}",
                "Overlay unavailable · {error}"
            ),
            Self::ClickThroughFailed => tr!(
                "No se pudo activar el paso de clics en X11",
                "Could not enable click-through on X11"
            )
            .to_owned(),
            Self::OverlayClosed => tr!(
                "Se cerró la ventana de recompensas",
                "Rewards window closed"
            )
            .to_owned(),
            Self::External(line) => line.clone(),
        }
    }

    pub fn overlay_problem(&self) -> bool {
        match self {
            Self::OverlayUnavailable(_) | Self::ClickThroughFailed => true,
            Self::External(line) => {
                line.contains("Overlay no disponible")
                    || line.contains("Overlay unavailable")
                    || line.contains("paso de clics")
                    || line.contains("click-through")
            }
            _ => false,
        }
    }

    fn tone(&self) -> Tone {
        match self {
            Self::PreparingReader | Self::Rewards { .. } | Self::PreparingDemo => Tone::Working,
            Self::Idle(Idle::Standby | Idle::WaitingLog) => Tone::Waiting,
            Self::Idle(Idle::ReaderOff) => Tone::ReaderOff,
            Self::Idle(Idle::ListeningLog) => Tone::Listening,
            Self::Activity(
                StatusKind::CatalogOffline
                | StatusKind::CardsNotAllRead
                | StatusKind::GameWindowNotFound,
            ) => Tone::Problem,
            Self::Activity(StatusKind::External(line)) | Self::External(line) => tone_of_text(line),
            Self::Activity(_) => Tone::Working,
            Self::ReaderUnavailable
            | Self::OverlayUnavailable(_)
            | Self::ClickThroughFailed
            | Self::OverlayClosed => Tone::Problem,
        }
    }
}

/// Classifies an external status line stored as text because another module owns it: the kiosk
/// window returns already-translated lines (`Monitor::External`), and the watcher's OCR/capture
/// reasons arrive as plain strings (`StatusKind::External`). Neither source is typed or editable
/// from here, so until they return structured state the only remaining text classification is
/// this one.
fn tone_of_text(text: &str) -> Tone {
    if text.contains("no disponible")
        || text.contains("unavailable")
        || text.contains("sin conexión")
        || text.contains("offline")
        || text.starts_with("No ")
        || text.contains("Se cerró")
        || text.contains("closed")
    {
        Tone::Problem
    } else if text.starts_with("Lector apagado") || text.starts_with("Reader off") {
        Tone::ReaderOff
    } else if text.starts_with("Escuchando") || text.starts_with("Listening") {
        Tone::Listening
    } else if text.starts_with("Esperando")
        || text.starts_with("Waiting")
        || text.contains("espera")
        || text.contains("waiting")
    {
        Tone::Waiting
    } else {
        Tone::Working
    }
}

/// The price summary the register is priced from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PricesState {
    #[default]
    Empty,
    Loading,
    Dated(String),
    Error(String),
}

impl PricesState {
    pub fn text(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Loading => tr!("Cargando precios…", "Loading prices…").to_owned(),
            Self::Dated(date) => trf!("PRECIOS DEL {}", "PRICES FROM {}", dump_date(date)),
            Self::Error(error) => error.clone(),
        }
    }
}

/// What the inventory sync says in the header and the diagnostics page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncState {
    LoadingCatalog,
    CatalogReady,
    FullReady,
    NoSync,
    Syncing,
    Synced { entries: usize, parts: usize },
    Failed(String),
    Refused(String),
    Error(String),
    AccessError(String),
}

impl SyncState {
    pub fn text(&self) -> String {
        match self {
            Self::LoadingCatalog => {
                tr!("Cargando catálogo de objetos…", "Loading item catalog…").to_owned()
            }
            Self::CatalogReady => tr!(
                "Catálogo listo · sincroniza al abrir Warframe",
                "Catalog ready · syncs when Warframe opens"
            )
            .to_owned(),
            Self::FullReady => tr!(
                "Acceso Completo · sincroniza al abrir Warframe",
                "Full access · syncs when Warframe opens"
            )
            .to_owned(),
            Self::NoSync => tr!(
                "Sin sincronización · acceso Completo desactivado",
                "No sync · Full access is off"
            )
            .to_owned(),
            Self::Syncing => tr!("Sincronizando inventario…", "Syncing inventory…").to_owned(),
            Self::Synced { entries, parts } => trf!(
                "Inventario sincronizado · {parts} piezas Prime de {entries} objetos",
                "Inventory synced · {parts} Prime parts from {entries} items"
            ),
            Self::Failed(error) => {
                trf!("Sincronización fallida · {error}", "Sync failed · {error}")
            }
            Self::Refused(reason) => reason.clone(),
            Self::Error(error) => error.clone(),
            Self::AccessError(error) => trf!(
                "No se pudo guardar el acceso · {error}",
                "Could not save access · {error}"
            ),
        }
    }
}

/// The access level's name as the diagnostics report writes it.
pub fn access_name(access: Option<Access>) -> &'static str {
    access.map_or(tr!("sin confirmar", "unconfirmed"), Access::name)
}

fn navigation_tab(id: &'static str, active: bool) -> Stateful<Div> {
    let accent = palette().gold;
    let border = if active {
        rgb(accent)
    } else {
        rgba(0x00000000)
    };
    div()
        .id(id)
        .relative()
        .cursor_pointer()
        .border_color(border)
        .hover(|t| t.bg(rgb(palette().plate)))
        .when(active, |tab| {
            tab.bg(linear_gradient(
                90.,
                linear_color_stop(Hsla::from(rgb(accent)).opacity(0.14), 0.),
                linear_color_stop(Hsla::from(rgb(accent)).opacity(0.0), 1.),
            ))
        })
}

#[derive(Clone, Copy, PartialEq)]
enum NavigationLayout {
    Rail(f32),
    Compact,
}

impl NavigationLayout {
    fn for_width(width: f32) -> Self {
        let rail = crate::desktop::navigation_width(width);
        if rail > 0. {
            Self::Rail(rail)
        } else {
            Self::Compact
        }
    }

    fn rail_width(self) -> Option<f32> {
        match self {
            Self::Rail(width) => Some(width),
            Self::Compact => None,
        }
    }

    fn is_compact(self) -> bool {
        self.rail_width().is_none()
    }
}

fn office_action(id: &'static str, label: impl Into<SharedString>, quiet: bool) -> Stateful<Div> {
    let p = palette();
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(8.))
        .py(px(4.))
        .border_1()
        .border_color(rgb(if quiet { p.rule } else { p.rule_control }))
        .bg(rgb(if quiet { p.touchstone } else { p.well }))
        .hover(|style| style.bg(rgb(p.raised)).border_color(rgb(p.gold)))
        .child(register(
            label,
            9.,
            if quiet { p.platinum_dim } else { p.platinum },
        ))
}

// Missing quotes belong at the end in both directions.
fn sort_key(value: Option<u32>, descending: bool) -> (bool, Option<u32>) {
    (
        value.is_none(),
        value.map(|n| if descending { u32::MAX - n } else { n }),
    )
}

#[derive(Debug)]
struct Part {
    name: String,
    quantity: u32,
    price: Option<u32>,
    ducats: Option<u32>,
    advice: Option<SellAdvice>,
    loading: bool,
    requested: bool,
    failed: bool,
    vaulted: Option<bool>,
    category: Category,
    /// A Prime part of the local collection, whose count can be set by hand. Everything else
    /// comes from the last inventory read and only changes with the next one.
    editable: bool,
    mastered: bool,
    rank: Option<String>,
    equipped: Option<u32>,
    /// The inventory id warframe.market can be asked about, for rows that have one.
    priceable: Option<String>,
    /// The cheapest in-game seller when the row was last picked: `Some(None)` when nobody is
    /// selling, `None` until asked.
    lowest: Option<Option<u32>>,
}
impl Part {
    /// Copies beyond the one kept. Resource stacks and relics are counted, not duplicated: a
    /// stack of Endo has no copy to spare, and relics have their own tab.
    fn spare(&self) -> u32 {
        if self.stacks() || self.name.ends_with(" Riven Mod") {
            return 0;
        }
        self.quantity.saturating_sub(1)
    }
    fn stacks(&self) -> bool {
        matches!(self.category, Category::Resource | Category::Relic)
    }
    /// The verdict as a struck mark: label, ink and ground.
    fn verdict(&self) -> Option<(&'static str, u32, u32)> {
        match self.advice.as_ref().map(|a| a.verdict) {
            Some(SellVerdict::SellNow) => {
                Some((tr!("VENDER", "SELL"), palette().touchstone, palette().gold))
            }
            Some(SellVerdict::Hold) => Some((
                tr!("ESPERAR", "HOLD"),
                palette().touchstone,
                palette().platinum,
            )),
            Some(SellVerdict::Neutral) => None,
            None if self.loading => Some((
                tr!("TASANDO…", "PRICING…"),
                palette().platinum_deep,
                palette().plate,
            )),
            None => None,
        }
    }
}
enum Update {
    Rows(Vec<Part>, String),
    Lowest(String, Option<u32>),
    History(String, Option<bool>, Result<Option<SellAdvice>, String>),
    PriceError(String),
    Error(String),
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Column {
    Price,
    Ducats,
    Quantity,
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Inventory,
    Market,
    Arsenal,
    Relics,
    Rivens,
    Builds,
    Codex,
}
/// The finer filters of the INVENTARIO tab. Each narrows on its own and they combine.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Narrow {
    mastered: bool,
    tradeable: bool,
    unequipped: bool,
    unranked: bool,
    min_price: u32,
}
impl Narrow {
    fn keeps(self, part: &Part) -> bool {
        (!self.mastered || part.mastered)
            && (!self.tradeable || part.price.is_some())
            // An unknown count never passes: gear used by a loadout rather than a slot must not
            // be offered as spare.
            && (!self.unequipped || part.equipped.is_some_and(|e| e < part.quantity))
            && (!self.unranked
                || (part.rank.is_none() && matches!(part.category, Category::Mod | Category::Arcane)))
            && (self.min_price == 0 || part.price.is_some_and(|p| p >= self.min_price))
    }
}
/// What the INVENTARIO tab lists: the old Duplicados, Colección and Catálogo tabs as one switch.
#[derive(PartialEq, Eq, Clone, Copy)]
enum View {
    Spare,
    Owned,
    Missing,
    All,
}
impl View {
    const ALL: [Self; 4] = [Self::Spare, Self::Owned, Self::Missing, Self::All];
    fn key(self) -> &'static str {
        match self {
            Self::Spare => "DUPLICADOS",
            Self::Owned => "TENGO",
            Self::Missing => "ME FALTA",
            Self::All => "TODO",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Spare => tr!("DUPLICADOS", "DUPLICATES"),
            Self::Owned => tr!("TENGO", "OWNED"),
            Self::Missing => tr!("ME FALTA", "MISSING"),
            Self::All => tr!("TODO", "ALL"),
        }
    }
    fn keeps(self, part: &Part) -> bool {
        match self {
            Self::Spare => part.spare() > 0,
            Self::Owned => part.quantity > 0,
            Self::Missing => part.quantity == 0,
            Self::All => true,
        }
    }
}
/// The support pages that replace the register under the masthead.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Screen {
    Diagnostics,
    Settings,
    About,
}
pub struct Collection {
    dir: PathBuf,
    parts: Vec<Part>,
    page: usize,
    /// Pieces per page and per grid row, fitted to the window at each render.
    page_size: usize,
    grid_columns: usize,
    /// The window's width at the last render, so the masthead lays itself out for a small window.
    viewport_width: f32,
    selected: usize,
    tab: Tab,
    view: View,
    category: Option<Category>,
    narrow: Narrow,
    filters_open: bool,
    sort: (Column, bool),
    focus: FocusHandle,
    query: String,
    prices: PricesState,
    monitor: Monitor,
    idle: Idle,
    pacer: RequestPacer,
    epoch: u64,
    refreshing: bool,
    demo: mpsc::Sender<()>,
    overlay: Option<(u64, WindowHandle<Overlay>)>,
    kiosk: kiosk_window::Controller,
    serial: u64,
    requests: Option<mpsc::Sender<(String, Option<u32>)>>,
    thumbs: HashMap<String, Arc<Image>>,
    asked: HashSet<String>,
    thumb_requests: mpsc::Sender<String>,
    backend: Shared,
    /// The access level's say over the log follower.
    watching: Arc<AtomicBool>,
    /// A level the player is looking at in the access panel, not yet confirmed.
    proposed: Option<Access>,
    sync_line: SyncState,
    syncing: Arc<AtomicBool>,
    events: async_channel::Sender<BackendEvent>,
    /// Mastery marks by part name, rebuilt when the rows, the catalogue or the inventory change.
    marks: HashMap<String, MasteryMark>,
    /// The INVENTARIO tab: the full synced inventory, its own entity.
    inventory: Entity<InventoryView>,
    /// The MERCADO tab, its own entity so the market's state stays out of this one.
    market: Entity<MarketView>,
    /// The ARSENAL tab: saved loadouts and which one each mission type is played with.
    arsenal: Entity<ArsenalView>,
    builds: Entity<crate::builds::view::BuildsView>,
    codex: Entity<crate::codex::view::CodexView>,
    /// The page scroller every tab but Builds and Rivens sits in; those lay out their own panes.
    body_scroll: ScrollHandle,
    /// The RELIQUIAS tab: the relic planner.
    relics: Entity<RelicsView>,
    rivens: Entity<crate::rivens_view::RivensView>,
    /// The loadout hint over the game, while one is up, and the serial that retires it.
    hint: Option<WindowHandle<HintSlip>>,
    hint_serial: u64,
    /// The squad pool over the game as a fissure loads, and the serial that retires it.
    pool: Option<WindowHandle<PoolSlip>>,
    pool_serial: u64,
    /// Bumped by every star chart pick and mission load, so a slow hint for an older pick is
    /// dropped.
    selection_serial: u64,
    /// A support page in place of the register, if one is open.
    screen: Option<Screen>,
    diagnostics: Entity<DiagnosticsView>,
    preferences: Entity<SettingsView>,
    about: Entity<AboutView>,
    updater: Entity<updater::Updater>,
}

enum BackendEvent {
    Items(Result<(), String>),
    Synced(SyncOutcome),
}

/// How often the sync watcher looks for a new game session.
const SYNC_POLL: Duration = Duration::from_secs(20);
/// How long the squad's relics must stop loading before the pool goes up, and how long it stays.
const POOL_SETTLE: Duration = Duration::from_millis(2500);
const POOL_SHOWN: Duration = Duration::from_secs(15);
/// How long a star chart pick must hold before the hint goes up.
const PICK_SETTLE: Duration = Duration::from_millis(800);

/// The hint for a picked node, from what the backend holds now. The equipped loadout is the one the
/// session's sync read: the game is read once per session, never per pick.
fn selection_hint(backend: &Shared, location: &str) -> Option<hint_window::Hint> {
    let backend = backend.lock();
    let node = backend
        .nodes
        .as_ref()
        .and_then(|nodes| nodes.get(location))
        .cloned();
    let kind = backend
        .rules
        .node_kind(location, node.as_ref().and_then(|node| node.kind))?;
    let mission = Mission {
        kind,
        location: location.to_owned(),
    };
    if !mission.learnable() {
        return None;
    }
    let scope = Scope::new(&mission.kind, node.as_ref().and_then(|node| node.faction));
    let current = backend
        .loadouts_at
        .is_some()
        .then_some(backend.loadouts.current)
        .flatten();
    hint_window::hint_for(
        &mission,
        node.as_ref(),
        backend.rules.suggest(scope),
        &backend.loadouts,
        current,
    )
}

impl Collection {
    pub fn start(
        dir: PathBuf,
        backend: Shared,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pacer = backend.pacer();
        let (tx, rx) = async_channel::unbounded();
        let access = backend.lock().settings.access;
        let watching = Arc::new(AtomicBool::new(access.is_some_and(Access::watches_game)));
        let demo = watcher::start(
            dir.clone(),
            pacer.clone(),
            tx,
            watching.clone(),
            Some(backend.clone()),
        );
        let syncing = Arc::new(AtomicBool::new(false));
        let (events, events_rx) = async_channel::unbounded();
        start_items(dir.clone(), backend.clone(), events.clone());
        start_sync_watch(
            dir.clone(),
            backend.clone(),
            syncing.clone(),
            events.clone(),
        );
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events_rx.recv().await {
                if this.update(cx, |v, cx| v.on_backend(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(message) = rx.recv().await {
                if this.update(cx, |v, cx| v.on_message(message, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (thumb_requests, thumb_answers) = thumbs::start(dir.clone());
        cx.spawn(async move |this, cx| {
            while let Ok((name, bytes)) = thumb_answers.recv().await {
                let stored = this.update(cx, |v, cx| {
                    // warframe.market serves some thumbnails as WebP behind a .png name, so the
                    // format comes from the bytes, never the file name.
                    if let Some(image) = bytes.and_then(thumbs::image) {
                        v.thumbs.insert(name, image);
                        cx.notify();
                    }
                });
                if stored.is_err() {
                    break;
                }
            }
        })
        .detach();
        // The collection goes when its window does. A close from the window manager runs inside
        // GPUI's X11 event handler, which still holds the client's state, and quitting from there
        // borrows it again ("RefCell already borrowed"). Quit on the next turn of the loop instead.
        cx.on_release(|_, cx| {
            cx.spawn(async |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        })
        .detach();
        let inventory = cx.new(|cx| InventoryView::new(dir.clone(), backend.clone(), cx));
        cx.subscribe(&inventory, |v, _, _: &OpenAccess, cx| {
            v.proposed = Some(Access::Full);
            cx.notify()
        })
        .detach();
        // Whatever the inventory read holds beyond Prime parts joins the register.
        cx.observe(&inventory, |v, _, cx| v.merge_inventory(cx))
            .detach();
        inventory.update(cx, |inventory, cx| inventory.refresh(cx));
        let database = dir.join(crate::store::DATABASE);
        let market = cx.new(|cx| MarketView::new(backend.clone(), database, pacer.clone(), cx));
        cx.observe(&market, |_, _, cx| cx.notify()).detach();
        let arsenal = cx.new(|_| ArsenalView::new(dir.clone(), backend.clone()));
        let builds =
            cx.new(|cx| crate::builds::view::BuildsView::new(dir.clone(), backend.clone(), cx));
        let relics = cx.new(|cx| RelicsView::new(dir.clone(), backend.clone(), cx));
        let codex = cx.new(|cx| crate::codex::view::CodexView::new(dir.clone(), cx));
        let rivens =
            cx.new(|cx| crate::rivens_view::RivensView::new(dir.clone(), backend.clone(), cx));
        cx.observe(&relics, |_, _, cx| cx.notify()).detach();
        let auto_check = backend.lock().settings.check_updates;
        let updater = updater::start(auto_check, cx);
        cx.observe(&updater, |_, _, cx| cx.notify()).detach();
        let diagnostics = cx.new(|cx| DiagnosticsView::new(dir.clone(), backend.clone(), cx));
        let preferences =
            cx.new(|cx| SettingsView::new(dir.clone(), backend.clone(), updater.clone(), cx));
        cx.subscribe(&preferences, |v: &mut Self, _, event, cx| {
            if let SettingsEvent::OpenAccess = event {
                v.proposed = Some(v.access().unwrap_or(Access::Full));
            }
            cx.notify()
        })
        .detach();
        let about = cx.new(|_| AboutView);
        let mut view = Self {
            dir,
            parts: vec![],
            page: 0,
            page_size: PAGE,
            grid_columns: 4,
            viewport_width: 1110.,
            selected: 0,
            tab: Tab::Inventory,
            view: View::Owned,
            category: None,
            narrow: Narrow::default(),
            filters_open: false,
            sort: (Column::Price, true),
            focus: cx.focus_handle(),
            query: String::new(),
            prices: PricesState::Empty,
            monitor: Monitor::PreparingReader,
            idle: Idle::Standby,
            pacer,
            epoch: 0,
            refreshing: false,
            demo,
            overlay: None,
            kiosk: kiosk_window::Controller::default(),
            serial: 0,
            requests: None,
            thumbs: HashMap::new(),
            asked: HashSet::new(),
            thumb_requests,
            backend,
            watching,
            // First run preselects Complete, as TennoScope did, and starts nothing until confirmed.
            proposed: access.is_none().then_some(Access::Full),
            sync_line: SyncState::LoadingCatalog,
            syncing,
            events,
            marks: HashMap::new(),
            inventory,
            relics,
            rivens,
            market,
            arsenal,
            builds,
            codex,
            body_scroll: ScrollHandle::new(),
            hint: None,
            hint_serial: 0,
            pool: None,
            pool_serial: 0,
            selection_serial: 0,
            screen: None,
            diagnostics,
            preferences,
            about,
            updater,
        };
        window.focus(&view.focus);
        view.reload(cx);
        view.open_debug_page(cx);
        if view.tab == Tab::Rivens {
            view.rivens.read(cx).focus_view(window);
        }
        view
    }

    /// Debug builds only: `VOIDLENS_PAGE` opens a tab or support page at start, so the screens can
    /// be captured without pointer input.
    fn open_debug_page(&mut self, cx: &mut Context<Self>) {
        if !cfg!(debug_assertions) {
            return;
        }
        let Ok(page) = std::env::var("VOIDLENS_PAGE") else {
            return;
        };
        match page.as_str() {
            "owned" => self.view = View::Owned,
            "catalog" => self.view = View::All,
            "market" => {
                self.tab = Tab::Market;
                self.market.update(cx, |market, cx| market.shown(cx));
            }
            "arsenal" => self.tab = Tab::Arsenal,
            "builds" => self.tab = Tab::Builds,
            "codex" => {
                self.tab = Tab::Codex;
                self.codex.update(cx, |codex, cx| codex.refresh(cx));
            }
            "relics" => {
                self.tab = Tab::Relics;
                self.relics.update(cx, |relics, cx| relics.refresh(cx));
            }
            "rivens" => {
                self.tab = Tab::Rivens;
                self.rivens.update(cx, |rivens, cx| rivens.refresh(cx));
            }
            "diagnostics" => self.screen = Some(Screen::Diagnostics),
            "settings" => self.screen = Some(Screen::Settings),
            "about" => self.screen = Some(Screen::About),
            _ => {}
        }
    }
    fn on_backend(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Items(Ok(())) => {
                self.refresh_marks();
                if matches!(&self.sync_line, SyncState::LoadingCatalog) {
                    self.sync_line = match self.access() {
                        Some(Access::Full) => SyncState::CatalogReady,
                        _ => SyncState::NoSync,
                    };
                }
            }
            BackendEvent::Items(Err(error)) => self.sync_line = SyncState::Error(error),
            BackendEvent::Synced(SyncOutcome::Synced { entries, parts }) => {
                self.sync_line = SyncState::Synced { entries, parts };
                self.reload(cx);
                // The sync rewrote the game's builds: the editor's import reads them again.
                self.builds.update(cx, |builds, cx| builds.refresh(cx));
                if self.tab == Tab::Rivens {
                    self.rivens.update(cx, |v, cx| v.refresh(cx));
                }
            }
            BackendEvent::Synced(SyncOutcome::Refused(reason)) => {
                self.sync_line = SyncState::Refused(reason.to_owned())
            }
            BackendEvent::Synced(SyncOutcome::Failed(error)) => {
                self.sync_line = SyncState::Failed(error)
            }
        }
        self.inventory
            .update(cx, |inventory, cx| inventory.refresh(cx));
        self.relics.update(cx, |relics, cx| relics.refresh(cx));
        self.arsenal.update(cx, |_, cx| cx.notify());
        cx.notify()
    }

    /// A mission is loading: its loadout is set now, so learn from it. The hint came earlier,
    /// when the node was picked.
    fn on_mission(&mut self, mission: Mission, cx: &mut Context<Self>) {
        log::info!(
            "misión cargando: {} en {:?}",
            mission.kind,
            mission.location
        );
        self.selection_serial += 1;
        self.close_hint(cx);
        if !mission.learnable() {
            return;
        }
        let (dir, backend) = (self.dir.clone(), self.backend.clone());
        let task = cx.background_spawn(async move {
            // The game is read once per session, so the equipped loadout is not known at mission
            // load: only the node's mission kind is learned here, never a loadout choice.
            let mut backend = backend.lock();
            backend.rules.learn_node(&mission.location, &mission.kind);
            if let Err(error) = backend.rules.save(&dir) {
                log::warn!("No se pudieron guardar las reglas de configuración: {error}");
            }
        });
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |v, cx| v.arsenal.update(cx, |_, cx| cx.notify()));
        })
        .detach();
    }

    /// A node was picked on the star chart: once the pick has held a moment, say which loadout
    /// suits it if that is not the one equipped, as of the session's sync. The game is not read
    /// again for a pick. A cancelled pick takes the hint down.
    fn on_selection(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.selection_serial += 1;
        let serial = self.selection_serial;
        let Selection::Node {
            location,
            difficulty,
        } = selection
        else {
            self.close_hint(cx);
            return;
        };
        log::info!("nodo elegido: {location} (dificultad {difficulty})");
        let backend = self.backend.clone();
        cx.spawn(async move |this, cx| {
            // Browsing passes over nodes; only a pick that stays is worth a hint.
            cx.background_executor().timer(PICK_SETTLE).await;
            let still = |this: &WeakEntity<Self>, cx: &mut AsyncApp| {
                this.read_with(cx, |v, _| v.selection_serial == serial)
                    .unwrap_or(false)
            };
            if !still(&this, cx) {
                return;
            }
            let Some(game) = cx
                .background_spawn(async { crate::reward_capture::game_rect() })
                .await
            else {
                log::info!("sugerencia: no se encontró la ventana de Warframe");
                return;
            };
            let hint = selection_hint(&backend, &location);
            log::info!("sugerencia para {location}: {hint:?}");
            if let Some(hint) = hint {
                let _ = this.update(cx, |v, cx| v.show_hint(game, hint, cx));
            }
        })
        .detach();
    }

    fn show_hint(
        &mut self,
        game: overlay_window::WindowRect,
        hint: hint_window::Hint,
        cx: &mut Context<Self>,
    ) {
        self.close_hint(cx);
        match hint_window::show(cx, game, hint) {
            Ok(handle) => {
                self.hint = Some(handle);
                self.hint_serial += 1;
                let serial = self.hint_serial;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_secs(10))
                        .await;
                    let _ = this.update(cx, |v, cx| {
                        if v.hint_serial == serial {
                            v.close_hint(cx);
                        }
                    });
                })
                .detach();
            }
            Err(error) => log::warn!("No se pudo abrir la sugerencia de configuración: {error}"),
        }
    }

    /// The squad's relics are loading. Each relic retires the wait the previous one started, so
    /// the slip goes up once the last has loaded.
    fn on_squad_relics(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if !self.backend.lock().settings.squad_pool {
            return;
        }
        self.pool_serial += 1;
        let serial = self.pool_serial;
        let (dir, backend) = (self.dir.clone(), self.backend.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(POOL_SETTLE).await;
            if !this
                .read_with(cx, |v, _| v.pool_serial == serial)
                .unwrap_or(false)
            {
                return;
            }
            let found = cx
                .background_spawn(async move {
                    let table = crate::relic_plan::Table::load(&dir)?;
                    let market = crate::relic_plan::Market {
                        prices: backend.lock().core.collection_prices(),
                        ducats: crate::catalog::cached_ducats(&dir),
                    };
                    let pool = crate::relic_plan::squad_pool(&table, &paths, &market)?;
                    Some((pool, crate::reward_capture::game_rect()?))
                })
                .await;
            let Some((pool, game)) = found else {
                log::info!("pool de la squad: sin tabla de reliquias o sin ventana de Warframe");
                return;
            };
            log::info!(
                "pool de la squad: {} · mejor carta ~{:.1}p",
                pool.relics.join(", "),
                pool.best_pick
            );
            let _ = this.update(cx, |v, cx| {
                if v.pool_serial != serial {
                    return;
                }
                v.close_pool(cx);
                match pool_window::show(cx, game, pool) {
                    Ok(handle) => v.pool = Some(handle),
                    Err(error) => log::warn!("No se pudo abrir el pool de la squad: {error}"),
                }
            });
            cx.background_executor().timer(POOL_SHOWN).await;
            let _ = this.update(cx, |v, cx| {
                if v.pool_serial == serial {
                    v.close_pool(cx);
                }
            });
        })
        .detach();
    }

    fn close_pool(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.pool.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    fn close_hint(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.hint.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// One mastery snapshot for every row, so a render never reloads the collection.
    fn refresh_marks(&mut self) {
        let Ok(view) = self.backend.lock().core.mastery_view() else {
            return;
        };
        self.marks = self
            .parts
            .iter()
            .filter_map(|part| Some((part.name.clone(), view.reward_mark(&part.name)?)))
            .collect();
    }

    fn access(&self) -> Option<Access> {
        self.backend.lock().settings.access
    }

    /// Sync now, off the window's thread. A sync already running is not doubled.
    fn sync_now(&mut self, cx: &mut Context<Self>) {
        if self.syncing.swap(true, Ordering::SeqCst) {
            return;
        }
        self.sync_line = SyncState::Syncing;
        let (dir, backend, syncing, events) = (
            self.dir.clone(),
            self.backend.clone(),
            self.syncing.clone(),
            self.events.clone(),
        );
        std::thread::spawn(move || {
            let outcome = backend::sync(&dir, &backend);
            syncing.store(false, Ordering::SeqCst);
            let _ = events.send_blocking(BackendEvent::Synced(outcome));
        });
        cx.notify()
    }

    /// Make a confirmed level effective. A lower level retires what it no longer permits before
    /// the switch completes: the log follower lets go and the inventory facts are dropped.
    fn confirm_access(&mut self, access: Access, cx: &mut Context<Self>) {
        {
            let mut backend = self.backend.lock();
            backend.settings.access = Some(access);
            if let Err(error) = backend.settings.save(&self.dir) {
                self.sync_line = SyncState::AccessError(error.to_string());
            }
            backend.core.set_reads_inventory(access == Access::Full);
            if access != Access::Full {
                backend.core.clear_mastery_facts();
                backend.synced_pid = None;
            }
        }
        self.watching.store(access.watches_game(), Ordering::SeqCst);
        self.proposed = None;
        if access == Access::Full {
            if backend::game_pid().is_some() {
                self.sync_now(cx);
            } else {
                self.sync_line = SyncState::FullReady;
            }
        } else {
            self.sync_line = SyncState::NoSync;
        }
        self.inventory
            .update(cx, |inventory, cx| inventory.refresh(cx));
        cx.notify()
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
                if self.overlay.is_none() && !self.kiosk.is_up() {
                    self.monitor = Monitor::Idle(state);
                }
            }
            // Plain text is for consumers outside the window; the window draws `Activity`.
            Message::Status(_) => {}
            Message::Activity(kind) => self.monitor = Monitor::Activity(kind),
            Message::Mission(mission) => self.on_mission(mission, cx),
            Message::Selection(selection) => self.on_selection(selection, cx),
            Message::SquadRelics(paths) => self.on_squad_relics(paths, cx),
            // The inventory is read once per session (and on demand); a finished mission does not
            // trigger another read. Its rewards show up at the next session or a manual sync.
            Message::MissionBooked => {}
            Message::Kiosk(event) => match self.kiosk.on_event(event, cx) {
                Some(line) => self.monitor = Monitor::External(line),
                None if !self.kiosk.is_up() && self.overlay.is_none() => {
                    self.monitor = Monitor::Idle(self.idle)
                }
                None => {}
            },
            Message::Hide(id) => {
                if self.overlay.is_some_and(|(active, _)| active == id) {
                    self.close_overlay(cx);
                    self.monitor = Monitor::Idle(self.idle);
                }
            }
            Message::Show(id, rect, cards, demo) => {
                self.monitor = Monitor::Rewards {
                    cards: cards.len(),
                    live: cards.iter().filter(|c| c.live).count(),
                };
                if let Some((old, handle)) = self.overlay
                    && old == id
                {
                    if !overlay_window::refresh(cx, handle, cards) {
                        self.overlay = None;
                        self.monitor = Monitor::OverlayClosed;
                    }
                } else {
                    self.close_overlay(cx);
                    let weak = cx.weak_entity();
                    match overlay_window::show(cx, rect, cards, demo, move |app| {
                        let _ = weak.update(app, |view, cx| {
                            if view.overlay.is_some_and(|(active, _)| active == id) {
                                view.overlay = None;
                                view.monitor = Monitor::ClickThroughFailed;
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
                                        v.monitor = Monitor::Idle(v.idle);
                                        cx.notify()
                                    }
                                });
                            })
                            .detach();
                        }
                        Err(e) => self.monitor = Monitor::OverlayUnavailable(e.to_string()),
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
        self.prices = PricesState::Loading;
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
                            v.merge_inventory(cx);
                            v.refresh_marks();
                            v.prices = PricesState::Dated(date);
                            v.page = 0;
                            v.selected = 0;
                            v.inspect(cx);
                        }
                        Update::PriceError(error) => v.prices = PricesState::Error(error),
                        Update::Lowest(name, lowest) => {
                            for row in v.parts.iter_mut().filter(|p| p.name == name) {
                                row.lowest = Some(lowest);
                            }
                        }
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
                            v.prices = PricesState::Error(error);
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
    /// Join the inventory read to the register: every item that is not a Prime part, which the
    /// local collection already counts. Advice already fetched for a row survives the rejoin.
    fn merge_inventory(&mut self, cx: &mut Context<Self>) {
        use crate::inventory::{Row, rank_label};
        let mut kept: HashMap<(String, Option<String>), Part> = HashMap::new();
        let mut parts = Vec::with_capacity(self.parts.len());
        for part in std::mem::take(&mut self.parts) {
            if part.editable {
                parts.push(part);
            } else {
                kept.insert((part.name.clone(), part.rank.clone()), part);
            }
        }
        for item in self.inventory.read(cx).items() {
            if item.category() == Category::PrimePart {
                continue;
            }
            let rank = rank_label(item);
            let old = kept.remove(&(item.name().to_owned(), rank.clone()));
            parts.push(Part {
                name: item.name().to_owned(),
                quantity: item.quantity(),
                price: item
                    .platinum()
                    .filter(|_| !crate::rivens::is_riven(item.id())),
                ducats: Row::ducats(item).filter(|d| *d > 0),
                advice: old.as_ref().and_then(|o| o.advice.clone()),
                loading: old.as_ref().is_some_and(|o| o.loading),
                requested: old.as_ref().is_some_and(|o| o.requested),
                failed: old.as_ref().is_some_and(|o| o.failed),
                vaulted: old.as_ref().and_then(|o| o.vaulted),
                category: item.category(),
                editable: false,
                mastered: item.mastered(),
                rank,
                equipped: Row::equipped(item),
                priceable: (item.priceable() && !crate::rivens::is_riven(item.id()))
                    .then(|| item.id().to_owned()),
                lowest: old.as_ref().and_then(|o| o.lowest),
            });
        }
        self.parts = parts;
        // The rejoin can move the selection onto another row; that row is the one now picked.
        self.inspect(cx);
    }

    /// The INVENTARIO switch and the category chips above the register.
    fn filters(&self, cx: &mut Context<Self>) -> Div {
        let mut switch = div()
            .flex()
            .border_1()
            .border_color(rgb(palette().rule_control));
        for view in View::ALL {
            let on = self.view == view;
            let label = view.label();
            switch = switch.child(
                div()
                    .id(view.key())
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(14.))
                    .py(px(8.))
                    .when(on, |x| x.bg(rgb(palette().gold)))
                    .when(!on, |x| x.hover(|x| x.bg(rgb(palette().raised))))
                    .child(register(
                        label,
                        10.,
                        if on {
                            palette().touchstone
                        } else {
                            palette().platinum
                        },
                    ))
                    .child(register(
                        thousands(self.count(view) as u64),
                        8.,
                        if on {
                            palette().plate
                        } else {
                            palette().platinum_deep
                        },
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.view = view;
                        v.page = 0;
                        v.selected = 0;
                        v.inspect(cx)
                    })),
            );
        }
        let present: HashSet<Category> = self.parts.iter().map(|p| p.category).collect();
        let mut chips = div().flex().flex_wrap().items_center().gap(px(4.));
        let all = std::iter::once((None, "TODAS", tr!("TODAS", "ALL"))).chain(
            crate::inventory::CATEGORIES
                .iter()
                .filter(|(c, _, _)| present.contains(c))
                .map(|(c, _, key)| (Some(*c), *key, crate::inventory::category_label(*c))),
        );
        for (category, key, label) in all {
            let on = self.category == category;
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("cat-{key}")))
                    .cursor_pointer()
                    .px(px(10.))
                    .py(px(6.))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().gold
                    } else {
                        palette().touchstone
                    }))
                    .when(!on, |x| x.border_color(gpui::transparent_black()))
                    .hover(|x| {
                        x.bg(rgb(palette().raised))
                            .border_color(rgb(palette().gold))
                    })
                    .child(register(
                        label,
                        10.,
                        if on {
                            palette().gold
                        } else {
                            palette().platinum_dim
                        },
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.category = category;
                        v.page = 0;
                        v.selected = 0;
                        v.inspect(cx)
                    })),
            );
        }
        let toggle = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .cursor_pointer()
                .px(px(10.))
                .py(px(6.))
                .border_1()
                .border_color(rgb(if on { palette().gold } else { palette().rule }))
                .when(on, |x| x.bg(rgb(palette().raised)))
                .hover(|x| {
                    x.bg(rgb(palette().raised))
                        .border_color(rgb(palette().gold))
                })
                .child(register(
                    label,
                    10.,
                    if on {
                        palette().gold
                    } else {
                        palette().platinum_dim
                    },
                ))
        };
        let n = self.narrow;
        let equip_data = self.parts.iter().any(|p| p.equipped.is_some());
        let active_narrow = usize::from(n.mastered)
            + usize::from(n.tradeable)
            + usize::from(equip_data && n.unequipped)
            + usize::from(n.unranked)
            + usize::from(n.min_price != 0);
        let trigger = div()
            .id("more-filters")
            .cursor_pointer()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(7.))
            .border_1()
            .border_color(rgb(if self.filters_open || active_narrow > 0 {
                palette().gold
            } else {
                palette().rule_control
            }))
            .bg(rgb(if self.filters_open {
                palette().raised
            } else {
                palette().touchstone
            }))
            .hover(|x| {
                x.bg(rgb(palette().raised))
                    .border_color(rgb(palette().gold))
            })
            .child(register(
                if active_narrow == 0 {
                    tr!("FILTROS", "FILTERS").to_owned()
                } else {
                    trf!("FILTROS · {active_narrow}", "FILTERS · {active_narrow}")
                },
                10.,
                if self.filters_open || active_narrow > 0 {
                    palette().gold
                } else {
                    palette().platinum_dim
                },
            ))
            .child(register(
                if self.filters_open { "▴" } else { "▾" },
                10.,
                palette().platinum_deep,
            ))
            .on_click(cx.listener(|v, _, _, cx| {
                v.filters_open = !v.filters_open;
                cx.notify()
            }));

        let mut secondary = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                toggle("f-mastered", tr!("DOMINADO", "MASTERED"), n.mastered).on_click(
                    cx.listener(|v, _, _, cx| {
                        v.narrow.mastered ^= true;
                        v.refilter(cx)
                    }),
                ),
            )
            .child(
                toggle("f-tradeable", tr!("COMERCIABLE", "TRADEABLE"), n.tradeable).on_click(
                    cx.listener(|v, _, _, cx| {
                        v.narrow.tradeable ^= true;
                        v.refilter(cx)
                    }),
                ),
            )
            .when(equip_data, |row| {
                row.child(
                    toggle(
                        "f-unequipped",
                        tr!("SIN EQUIPAR", "UNEQUIPPED"),
                        n.unequipped,
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.narrow.unequipped ^= true;
                        v.refilter(cx)
                    })),
                )
            })
            .child(
                toggle("f-unranked", tr!("SIN RANGO", "UNRANKED"), n.unranked).on_click(
                    cx.listener(|v, _, _, cx| {
                        v.narrow.unranked ^= true;
                        v.refilter(cx)
                    }),
                ),
            );
        let mut prices = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(register(
                tr!("PRECIO MÍN.", "MIN PRICE"),
                9.,
                palette().platinum_deep,
            ));
        for step in crate::inventory::MIN_PRICE_STEPS {
            let label = if step == 0 {
                tr!("CUALQUIERA", "ANY").to_owned()
            } else {
                format!("{step}+ pl")
            };
            let id = SharedString::from(format!("f-min-{step}"));
            let on = n.min_price == step;
            prices = prices.child(
                div()
                    .id(id)
                    .cursor_pointer()
                    .px(px(9.))
                    .py(px(6.))
                    .border_1()
                    .border_color(rgb(if on { palette().gold } else { palette().rule }))
                    .when(on, |x| x.bg(rgb(palette().raised)))
                    .hover(|x| {
                        x.bg(rgb(palette().raised))
                            .border_color(rgb(palette().gold))
                    })
                    .child(register(
                        label,
                        10.,
                        if on {
                            palette().gold
                        } else {
                            palette().platinum_dim
                        },
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.narrow.min_price = step;
                        v.refilter(cx)
                    })),
            );
        }
        secondary = secondary.child(prices);
        let panel = div()
            .id("more-filters-panel")
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .bg(rgb(palette().plate))
            .border_1()
            .border_color(rgb(palette().rule_control))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(register(
                        trf!(
                            "FILTROS SECUNDARIOS · {active_narrow} ACTIVOS",
                            "SECONDARY FILTERS · {active_narrow} ACTIVE"
                        ),
                        9.,
                        palette().platinum_deep,
                    ))
                    .child(
                        action_stamp("clear-narrow", tr!("LIMPIAR", "CLEAR"), active_narrow > 0)
                            .when(active_narrow > 0, |button| {
                                button.on_click(cx.listener(|v, _, _, cx| {
                                    v.narrow = Narrow::default();
                                    v.filters_open = false;
                                    v.refilter(cx)
                                }))
                            }),
                    ),
            )
            .child(secondary);

        // Live prices for the rows on this page, through the inventory's own pass.
        let ids = self.page_priceable();
        let (progress, line) = self.inventory.read(cx).pricing_state();
        let assay = match progress {
            Some(at) => register(
                trf!("TASANDO {}/{}…", "PRICING {}/{}…", at.done, at.total),
                10.,
                palette().platinum_deep,
            )
            .into_any_element(),
            None if ids.is_empty() => div().into_any_element(),
            None => stamp(
                "assay-page",
                trf!("TASAR ESTOS {}", "PRICE THESE {}", ids.len()),
            )
            .on_click(cx.listener(move |v, _, _, cx| {
                let ids = v.page_priceable();
                v.inventory
                    .update(cx, |inventory, cx| inventory.price_ids(ids, cx))
            }))
            .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(switch)
                    .child(trigger)
                    .child(div().flex_1())
                    .when_some(line.map(|line| line.text()), |row, line| {
                        row.child(register(line, 9., palette().platinum_deep))
                    })
                    .child(assay),
            )
            .child(chips)
            .when(self.filters_open, |column| column.child(panel))
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.page = 0;
        self.selected = 0;
        self.inspect(cx)
    }

    /// The inventory ids on the page shown that warframe.market can be asked about.
    fn page_priceable(&self) -> Vec<String> {
        self.visible()
            .into_iter()
            .skip(self.page * self.page_size)
            .take(self.page_size)
            .filter_map(|i| self.parts[i].priceable.clone())
            .collect()
    }

    fn visible(&self) -> Vec<usize> {
        let mut rows: Vec<_> = self
            .parts
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                self.tab == Tab::Inventory
                    && self.view.keeps(p)
                    && self.narrow.keeps(p)
                    && self.category.is_none_or(|c| p.category == c)
                    && (self.query.is_empty() || crate::names::matches(&p.name, &self.query))
            })
            .map(|(i, _)| i)
            .collect();
        // The inventory's rows join after the collection's, so every order is applied here.
        let (column, descending) = self.sort;
        rows.sort_by_key(|&i| {
            let p = &self.parts[i];
            let value = match column {
                Column::Price => p.price,
                Column::Ducats => p.ducats,
                Column::Quantity => Some(p.quantity),
            };
            sort_key(value, descending)
        });
        rows
    }

    fn columns(&self, cx: &mut Context<Self>) -> Div {
        let order = [
            (Column::Price, "Platino", tr!("Platino", "Platinum"), 78.),
            (Column::Ducats, "Ducados", tr!("Ducados", "Ducats"), 62.),
            (
                Column::Quantity,
                "Cantidad",
                tr!("Cantidad", "Quantity"),
                76.,
            ),
        ];
        if compact(self.viewport_width) {
            // A docked window has no room for the fixed column headings: the same sort order
            // becomes a line of chips that wraps.
            let mut chips = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .py(px(4.))
                .child(register(
                    tr!("ORDENAR", "SORT"),
                    8.,
                    palette().platinum_deep,
                ));
            for (column, key, label, _) in order {
                let active = self.sort.0 == column;
                let text = if active {
                    format!("{label} {}", if self.sort.1 { "↓" } else { "↑" })
                } else {
                    label.to_owned()
                };
                chips = chips.child(
                    div()
                        .id(SharedString::from(format!("sort-chip-{key}")))
                        .cursor_pointer()
                        .px(px(8.))
                        .py(px(4.))
                        .border_1()
                        .border_color(rgb(if active {
                            palette().gold
                        } else {
                            palette().rule
                        }))
                        .when(active, |x| x.bg(rgb(palette().raised)))
                        .hover(|x| {
                            x.bg(rgb(palette().raised))
                                .border_color(rgb(palette().gold))
                        })
                        .child(register(
                            text,
                            10.,
                            if active {
                                palette().gold
                            } else {
                                palette().platinum_dim
                            },
                        ))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.sort = (column, v.sort.0 != column || !v.sort.1);
                            v.page = 0;
                            v.selected = 0;
                            v.inspect(cx);
                        })),
                );
            }
            return chips;
        }
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(10.))
            .h(px(30.))
            .child(
                register(
                    if current() == Theme::Orbiter {
                        tr!("Pieza", "Piece")
                    } else {
                        tr!("Ordenar por", "Sort by")
                    },
                    12.,
                    palette().platinum_dim,
                )
                .flex_1()
                .when(current() == Theme::Orbiter, |label| label.pl(px(66.))),
            );
        for (column, key, label, width) in order {
            let active = self.sort.0 == column;
            // Keep the label anchored when the sort indicator moves between columns.
            row = row.child(
                div()
                    .id(key)
                    .flex_none()
                    .w(px(width))
                    .flex()
                    .items_center()
                    .justify_end()
                    .font_family(REGISTER)
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .whitespace_nowrap()
                    .text_color(rgb(if active {
                        palette().gold
                    } else {
                        palette().platinum_dim
                    }))
                    .child(label)
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.))
                            .text_center()
                            .when(active, |slot| {
                                slot.child(if self.sort.1 { "↓" } else { "↑" })
                            }),
                    )
                    .cursor_pointer()
                    .hover(|x| x.text_color(rgb(palette().gold)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.sort = (column, v.sort.0 != column || !v.sort.1);
                        v.page = 0;
                        v.selected = 0;
                        v.inspect(cx);
                    })),
            );
        }
        row
    }
    fn section_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if !mods.control || mods.alt || mods.shift || mods.platform {
            return;
        }
        let tab = match key.key.as_str() {
            "1" => Tab::Inventory,
            "2" => Tab::Market,
            "3" => Tab::Arsenal,
            "4" => Tab::Relics,
            "5" => Tab::Rivens,
            "6" => Tab::Builds,
            "7" => Tab::Codex,
            _ => return,
        };
        cx.stop_propagation();
        self.select_tab(tab, window, cx);
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        // Page Up/Down, Home and End scroll the page, or in Builds its board.
        if !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform {
            let scrolled = if self.screen.is_none() && self.tab == Tab::Builds {
                self.builds
                    .update(cx, |builds, cx| builds.key_scroll(&key.key, cx))
            } else if self.screen.is_some() || !self.own_panes() {
                key_scroll(&self.body_scroll, &key.key)
            } else {
                false
            };
            if scrolled {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if self.screen.is_some()
            || self.tab != Tab::Inventory
            || key.modifiers.control
            || key.modifiers.alt
            || key.modifiers.platform
        {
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
                self.page = self.selected / self.page_size;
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
    /// Fit the register to the window: as many rows as the height leaves room for, and in the
    /// grid and the carousel as many pieces across as the width does. The selection keeps its
    /// page when the size changes.
    fn fit_page(&mut self, viewport: Size<Pixels>) {
        let viewport_width = f32::from(viewport.width);
        self.viewport_width = viewport_width;
        let narrow = compact(viewport_width);
        let width = content_width(viewport_width);
        // The header takes at most 108 px; below it sit the figures band, filters, search,
        // sort line, pager and price line. A docked window drops the side detail and the
        // filters wrap into two lines, so less height is spent on furniture.
        let height = f32::from(viewport.height) - if narrow { 300. } else { 440. };
        let fit = |space: f32, step: f32, low: usize, high: usize| {
            ((space / step).floor().max(0.) as usize).clamp(low, high)
        };
        let (columns, size) = match current() {
            // A list beside the detail card: one row per piece; in a docked window the rows are
            // two lines and the detail moves under the list.
            Theme::Orbiter => (
                1,
                if narrow {
                    fit(height, 84., 2, 40)
                } else {
                    fit(height, 59., 3, 40)
                },
            ),
            // A grid beside the detail card.
            Theme::Tenno => {
                let columns = if narrow {
                    fit(width, 190., 1, 2)
                } else {
                    fit(width - 270., 250., 3, 12)
                };
                // A tile with its stepper stands about 212 px; the pager stays above the grid.
                let rows = if narrow {
                    fit(height, 212., 2, 10)
                } else {
                    fit(height, 212., 1, 10)
                };
                (columns, columns * rows)
            }
            // One carousel row under the showcase.
            Theme::Orokin => {
                let columns = if narrow {
                    fit(width, 190., 1, 2)
                } else {
                    fit(width, 215., 6, 16)
                };
                (columns, columns)
            }
        };
        if (columns, size) != (self.grid_columns, self.page_size) {
            self.grid_columns = columns;
            self.page_size = size;
            self.page = self.selected / size;
        }
    }
    fn inspect(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(&i) = self.visible().get(self.selected) else {
            return;
        };
        let row = &mut self.parts[i];
        let Some(sender) = &self.requests else {
            return;
        };
        if !row.requested && row.advice.is_none() {
            row.requested = sender.send((row.name.clone(), row.price)).is_ok();
            row.loading = row.requested;
            row.failed = !row.requested;
        } else {
            // Picked again: the worker asks for the cheapest seller, unless it did recently.
            let _ = sender.send((row.name.clone(), row.price));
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
            self.prices = PricesState::Error(e.to_string())
        } else {
            part.quantity = q
        }
        let visible = self.visible();
        self.page = self
            .page
            .min(visible.len().saturating_sub(1) / self.page_size);
        self.selected = visible
            .iter()
            .position(|&i| i == index)
            .unwrap_or(self.page * self.page_size);
        self.page = self.selected / self.page_size;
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
    let ducats = crate::catalog::cached_ducats(&dir);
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
                ducats: ducats.get(&name).copied().filter(|d| *d > 0),
                name,
                quantity,
                price,
                advice: None,
                loading: quantity > 1,
                requested: false,
                failed: false,
                vaulted: None,
                category: Category::PrimePart,
                editable: true,
                mastered: false,
                rank: None,
                equipped: None,
                priceable: None,
                lowest: None,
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
    let http = PriceHistoryHttp::new(pacer.clone()).map_err(|_| {
        anyhow::anyhow!(tr!(
            "No se pudo consultar el historial",
            "Could not query price history"
        ))
    })?;
    let mut index = crate::catalog::cached_relics(&dir);
    let mut finished = std::collections::HashSet::new();
    let mut pending = requests.into_iter();
    // A picked row also asks warframe.market for its cheapest in-game seller, through the pacer
    // every other market request shares, and at most once per row every few minutes.
    let market = WarframeMarketHttp::new();
    let mut asked: HashMap<String, std::time::Instant> = HashMap::new();
    while let Some((name, mut price, picked)) = chosen
        .try_recv()
        .ok()
        .map(|(n, p)| (n, p, true))
        .or_else(|| pending.next().map(|(n, p)| (n, p, false)))
        .or_else(|| chosen.recv().ok().map(|(n, p)| (n, p, true)))
    {
        if tx.is_closed() {
            break;
        }
        let fresh = asked
            .get(&name)
            .is_some_and(|at| at.elapsed() < LOWEST_FRESH);
        if picked
            && !fresh
            && let Some(market) = &market
        {
            pacer.take_slot(MARKET_MIN_GAP);
            let lowest = match market.lowest_sell(&name) {
                PriceLookup::Priced(p) => Some(Some(p)),
                PriceLookup::NoSellers => Some(None),
                PriceLookup::Unavailable | PriceLookup::Oversize => None,
            };
            if let Some(lowest) = lowest {
                asked.insert(name.clone(), std::time::Instant::now());
                if tx
                    .send_blocking(Update::Lowest(name.clone(), lowest))
                    .is_err()
                {
                    break;
                }
                // The verdict weighs the price a sale would get now, not the daily summary.
                if let Some(live) = lowest {
                    price = Some(live);
                    finished.remove(&name);
                }
            }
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

/// Load the item catalogue off the window's thread: ducat values, mastery recipes and the sync
/// all wait on it, the window does not.
fn start_items(dir: PathBuf, backend: Shared, events: async_channel::Sender<BackendEvent>) {
    std::thread::spawn(move || {
        let result = backend::load_items(&dir)
            .map(|items| backend::install_items(&backend, items))
            .map_err(|error| error.to_string());
        let _ = events.send_blocking(BackendEvent::Items(result));
        // The star chart only names nodes and factions for the loadout hint; without it the hint
        // falls back to the mission type.
        match crate::nodes::load(&dir) {
            Some(nodes) => {
                log::info!("nodos: {} del mapa estelar", nodes.len());
                backend.lock().nodes = Some(Arc::new(nodes));
            }
            None => log::warn!("No se pudo cargar la tabla de nodos del mapa estelar"),
        }
    });
}

/// TennoScope's Full mode synced when the game started. This watches for a game session the
/// last sync did not read, and only at Full access with the catalogue loaded.
fn start_sync_watch(
    dir: PathBuf,
    backend: Shared,
    syncing: Arc<AtomicBool>,
    events: async_channel::Sender<BackendEvent>,
) {
    std::thread::spawn(move || {
        while !events.is_closed() {
            std::thread::sleep(SYNC_POLL);
            let ready = {
                let backend = backend.lock();
                backend.settings.access == Some(Access::Full) && backend.items.is_some()
            };
            if !ready {
                continue;
            }
            let Some(pid) = backend::game_pid() else {
                continue;
            };
            if backend.lock().synced_pid == Some(pid) || syncing.swap(true, Ordering::SeqCst) {
                continue;
            }
            let outcome = backend::sync(&dir, &backend);
            syncing.store(false, Ordering::SeqCst);
            let failed = !matches!(outcome, SyncOutcome::Synced { .. });
            let _ = events.send_blocking(BackendEvent::Synced(outcome));
            if failed {
                // A fresh login takes a while to hold its nonce; do not scan every tick.
                std::thread::sleep(SYNC_POLL * 2);
            }
        }
    });
}

const MONTHS_ES: [&str; 12] = [
    "ENE", "FEB", "MAR", "ABR", "MAY", "JUN", "JUL", "AGO", "SEP", "OCT", "NOV", "DIC",
];
const MONTHS_EN: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// "2026-12-11" -> "11 DIC" in Spanish, "DEC 11" in English. Anything else is shown as it came.
pub(crate) fn dump_date(date: &str) -> String {
    let mut fields = date.split('-');
    match (fields.next(), fields.next(), fields.next()) {
        (Some(_), Some(month), Some(day)) => match (month.parse::<usize>(), day.parse::<u32>()) {
            (Ok(month @ 1..=12), Ok(day)) => {
                if crate::i18n::is_en() {
                    format!("{} {day}", MONTHS_EN[month - 1])
                } else {
                    format!("{day} {}", MONTHS_ES[month - 1])
                }
            }
            _ => date.to_owned(),
        },
        _ => date.to_owned(),
    }
}

/// 32421 -> "32.421" in Spanish, "32,421" in English.
pub(crate) fn thousands(value: u64) -> String {
    crate::i18n::thousands(value)
}

pub(crate) fn prose(text: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(19.))
        .text_color(rgb(palette().platinum_dim))
        .child(text)
}

/// One cell of the certificate band: a figure at display scale, its metal, its label and a note.
pub(crate) fn band_cell(
    figure: String,
    color: u32,
    metal: Option<(Arc<Image>, f32)>,
    label: &'static str,
    note: String,
    first: bool,
) -> Div {
    let mut figure_row = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(mark(figure, 24., color));
    if let Some((image, width)) = metal {
        figure_row = figure_row.child(
            img(image)
                .flex_none()
                .w(px(width))
                .h(px(22.))
                .object_fit(ObjectFit::Contain),
        );
    }
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .py(px(7.))
        .pr(px(14.))
        .when(!first, |cell| {
            cell.pl(px(20.))
                .border_l_1()
                .border_color(rgb(palette().rule))
        })
        .child(figure_row)
        .child(register(label, 9., palette().platinum_dim))
        .child(
            div()
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(rgb(palette().platinum_deep))
                .child(note),
        )
}

/// A small magnifier, drawn so the search slot needs no icon font.
pub(crate) fn magnifier() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let o = bounds.origin;
            let mut lens = PathBuilder::stroke(px(1.4));
            for step in 0..=24 {
                let angle = step as f32 * std::f32::consts::TAU / 24.;
                let at = point(px(6. + 4.5 * angle.cos()), px(6. + 4.5 * angle.sin()));
                if step == 0 {
                    lens.move_to(at);
                } else {
                    lens.line_to(at);
                }
            }
            lens.move_to(point(px(9.4), px(9.4)));
            lens.line_to(point(px(13.), px(13.)));
            lens.translate(o);
            if let Ok(path) = lens.build() {
                window.paint_path(path, rgb(palette().platinum_deep));
            }
        },
    )
    .flex_none()
    .size(px(14.))
}

impl Collection {
    /// Ask for the thumbnails of the rows on screen, each once.
    fn request_thumbs(&mut self, rows: &[usize]) {
        for &index in rows {
            let name = &self.parts[index].name;
            if self.asked.insert(name.clone()) {
                let _ = self.thumb_requests.send(name.clone());
            }
        }
    }

    fn assay_state(&self) -> (u32, &'static str) {
        if self.overlay.is_some() || self.kiosk.is_up() {
            (
                palette().gold,
                tr!("LECTURA EN PANTALLA", "READING ON SCREEN"),
            )
        } else {
            match self.monitor.tone() {
                Tone::Problem => (palette().oxblood, tr!("INCIDENCIA", "ISSUE")),
                Tone::ReaderOff => (palette().platinum_deep, tr!("LECTOR APAGADO", "READER OFF")),
                Tone::Listening => (palette().platinum, tr!("LECTOR LISTO", "READER READY")),
                Tone::Waiting => (palette().platinum_deep, tr!("EN ESPERA", "WAITING")),
                Tone::Working => (palette().gold, tr!("TRABAJANDO", "WORKING")),
            }
        }
    }

    fn collection_tabs(
        &self,
        cx: &mut Context<Self>,
    ) -> [(&'static str, &'static str, Tab, usize); 7] {
        let inventory = self.parts.iter().filter(|p| p.quantity > 0).count();
        let market = self.market.read(cx).badge();
        let arsenal = self.arsenal.read(cx).count();
        let relics = self.relics.read(cx).count();
        let rivens = self
            .inventory
            .read(cx)
            .items()
            .iter()
            .filter(|i| crate::rivens::is_riven(i.id()))
            .map(|i| i.quantity() as usize)
            .sum();
        [
            (
                "inventory",
                tr!("Inventario", "Inventory"),
                Tab::Inventory,
                inventory,
            ),
            ("market", tr!("Mercado", "Market"), Tab::Market, market),
            ("arsenal", "Arsenal", Tab::Arsenal, arsenal),
            ("relics", tr!("Reliquias", "Relics"), Tab::Relics, relics),
            ("rivens", "Rivens", Tab::Rivens, rivens),
            ("builds", "Builds", Tab::Builds, 0),
            ("codex", tr!("Códice", "Codex"), Tab::Codex, 0),
        ]
    }

    /// Whether the open tab lays out its own scrolling panes in the window's height, so the page
    /// around it must not scroll too: GPUI moves every scroller under the pointer at once.
    fn own_panes(&self) -> bool {
        self.screen.is_none() && matches!(self.tab, Tab::Builds | Tab::Rivens)
    }

    fn select_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let entering = self.tab != tab || self.screen.is_some();
        if !entering {
            return;
        }
        self.screen = None;
        self.tab = tab;
        window.focus(&self.focus);
        match tab {
            Tab::Inventory => {
                self.inventory
                    .update(cx, |inventory, cx| inventory.refresh(cx));
            }
            Tab::Relics => {
                self.relics.update(cx, |relics, cx| relics.refresh(cx));
            }
            Tab::Rivens => {
                self.rivens.read(cx).focus_view(window);
                self.rivens.update(cx, |rivens, cx| rivens.refresh(cx));
            }
            // The market's own fields take focus when it is shown.
            Tab::Market => {
                self.market.update(cx, |market, cx| market.shown(cx));
            }
            Tab::Arsenal => {}
            Tab::Builds => {
                self.builds.update(cx, |builds, cx| builds.refresh(cx));
            }
            Tab::Codex => {
                self.codex.read(cx).focus(window, cx);
                self.codex.update(cx, |codex, cx| codex.refresh(cx));
            }
        }
        if tab == Tab::Inventory {
            self.inspect(cx)
        } else {
            cx.notify()
        }
    }

    fn nav_item(
        &self,
        id: &'static str,
        label: &'static str,
        tab: Tab,
        count: usize,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.screen.is_none() && self.tab == tab;
        let gold = palette().gold;
        let label_color = if active {
            palette().platinum
        } else {
            palette().platinum_dim
        };
        let count_color = if active {
            gold
        } else {
            palette().platinum_deep
        };
        let labels = div()
            .flex()
            .items_center()
            .gap(px(if compact { 4. } else { 8. }))
            .child(register(label, 11., label_color))
            .when(active, |row| row.child(register("◆", 7., gold)))
            .when(!compact, |row| row.flex_1().min_w_0());
        navigation_tab(id, active)
            .flex()
            .items_center()
            .justify_between()
            .when(compact, |item| {
                let tight = crate::desktop::compact(self.viewport_width);
                item.flex_none()
                    .px(px(if tight { 5. } else { 8. }))
                    .py(px(if tight { 4. } else { 6. }))
                    .gap(px(if tight { 3. } else { 5. }))
                    .border_b_2()
            })
            .when(!compact, |item| {
                item.w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .gap(px(8.))
                    .border_l_2()
            })
            .child(labels)
            .child(register(count.to_string(), 8., count_color))
            .on_click(cx.listener(move |v, _, window, cx| v.select_tab(tab, window, cx)))
    }

    fn rail(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let mut tabs = Vec::with_capacity(5);
        for (id, label, tab, count) in self.collection_tabs(cx) {
            tabs.push(self.nav_item(id, label, tab, count, false, cx));
        }
        let utilities = self
            .support_tabs(cx)
            .map(|tab| tab.w_full().px(px(10.)).py(px(8.)).border_l_2());
        div()
            .w(px(width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(p.touchstone))
            .border_r_1()
            .border_color(rgb(p.rule))
            .pt(px(10.))
            .pb(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .pb(px(8.))
                    .child(register(
                        tr!("COLECCIÓN", "COLLECTION"),
                        8.,
                        p.platinum_deep,
                    ))
                    .child(div().flex_1().h(px(1.)).bg(rgb(p.rule))),
            )
            .child(div().flex().flex_col().children(tabs))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(rgb(p.rule))
                    .pt(px(8.))
                    .child(div().px(px(12.)).pb(px(4.)).child(register(
                        tr!("UTILIDADES", "UTILITIES"),
                        8.,
                        p.platinum_deep,
                    )))
                    .children(utilities),
            )
    }

    fn office(&self, layout: NavigationLayout, cx: &mut Context<Self>) -> Div {
        let (state_color, state) = self.assay_state();
        let p = palette();
        // A window docked beside the game: the masthead drops its secondary lines and wraps.
        let narrow = compact(self.viewport_width);
        let brand = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_none()
            .when(!narrow, |row| {
                row.pr(px(14.)).border_r_1().border_color(rgb(p.rule))
            })
            .child(register("◆", 9., p.gold))
            .child(register("VOID LENS", 10., p.platinum))
            .when(!layout.is_compact(), |row| {
                row.child(div().w(px(1.)).h(px(12.)).bg(rgb(p.rule)))
                    .child(register("TENNO", 8., p.platinum_deep))
            });

        let monitor_width = if layout.is_compact() { 200. } else { 320. };
        let status = div()
            .flex()
            .items_center()
            .gap(px(if narrow { 8. } else { 16. }))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(div().flex_none().size(px(8.)).bg(rgb(state_color)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(register(state, 8., p.platinum))
                            .when(!narrow, |col| {
                                col.child(
                                    div()
                                        .max_w(px(monitor_width))
                                        .truncate()
                                        .text_size(px(11.))
                                        .line_height(px(14.))
                                        .text_color(rgb(p.platinum_deep))
                                        .child(self.monitor.text()),
                                )
                            }),
                    ),
            )
            .when(!narrow, |row| {
                row.child(div().flex_none().w(px(1.)).h(px(24.)).bg(rgb(p.rule)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(register(tr!("INVENTARIO", "INVENTORY"), 8., p.platinum))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .line_height(px(14.))
                                    .text_color(rgb(p.platinum_deep))
                                    .child(self.sync_line.text()),
                            ),
                    )
            });

        let access_label: SharedString = if narrow {
            tr!("ACCESO", "ACCESS").into()
        } else {
            trf!(
                "ACCESO · {}",
                "ACCESS · {}",
                self.access().map_or("—", Access::name)
            )
            .into()
        };
        let sync_label = if self.syncing.load(Ordering::SeqCst) {
            tr!("SINCRONIZANDO…", "SYNCING…")
        } else {
            tr!("SINCRONIZAR", "SYNC")
        };
        let reload_label = if self.refreshing {
            if narrow {
                tr!("…", "…")
            } else {
                tr!("ACTUALIZANDO…", "REFRESHING…")
            }
        } else if narrow {
            "↻"
        } else {
            tr!("↻ ACTUALIZAR", "↻ REFRESH")
        };

        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .flex_none()
            .child(
                office_action("access", access_label, false).on_click(cx.listener(
                    |v, _, _, cx| {
                        v.proposed = Some(v.access().unwrap_or(Access::Full));
                        cx.notify()
                    },
                )),
            )
            .when(self.access() == Some(Access::Full), |row| {
                row.child(
                    office_action("sync", sync_label, false)
                        .on_click(cx.listener(|v, _, _, cx| v.sync_now(cx))),
                )
            })
            .when(!narrow, |row| {
                row.child(
                    office_action("demo", tr!("PROBAR OVERLAY", "TEST OVERLAY"), true).on_click(
                        cx.listener(|v, _, _, cx| {
                            v.monitor = if v.demo.send(()).is_ok() {
                                Monitor::PreparingDemo
                            } else {
                                Monitor::ReaderUnavailable
                            };
                            cx.notify()
                        }),
                    ),
                )
            })
            .child(
                office_action("reload", reload_label, true)
                    .on_click(cx.listener(|v, _, _, cx| v.reload(cx))),
            );

        let mut header = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(p.plate))
            .border_b_1()
            .border_color(rgb(p.rule_control));
        if narrow {
            // Docked beside the game: the brand and state on one line, the actions wrapping below.
            header = header
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(6.))
                        .child(brand)
                        .child(status),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.))
                        .px(px(12.))
                        .pb(px(6.))
                        .child(actions),
                );
        } else {
            header = header.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .px(px(20.))
                    .py(px(8.))
                    .child(brand)
                    .child(status)
                    .child(actions),
            );
        }

        if layout.is_compact() {
            let mut tabs = Vec::with_capacity(5);
            for (id, label, tab, count) in self.collection_tabs(cx) {
                tabs.push(self.nav_item(id, label, tab, count, true, cx));
            }
            let utilities = self
                .support_tabs(cx)
                .map(|tab| tab.flex_none().px(px(8.)).py(px(6.)).border_b_2());
            header = header.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(2.))
                    .px(px(if narrow { 8. } else { 16. }))
                    .border_t_1()
                    .border_color(rgb(p.rule))
                    .bg(rgb(p.touchstone))
                    .children(tabs)
                    .when(!narrow, |row| row.child(div().flex_1()))
                    .children(utilities),
            );
        }
        header
    }

    /// DIAGNÓSTICO, AJUSTES and ACERCA DE, struck like the register's own tabs. A pending update
    /// marks AJUSTES in gold.
    fn support_tabs(&self, cx: &mut Context<Self>) -> [Stateful<Div>; 3] {
        let update = self.updater.read(cx).pending().is_some();
        let narrow = compact(self.viewport_width);
        [
            (
                "diagnostics",
                tr!("Diagnóstico", "Diagnostics"),
                Screen::Diagnostics,
            ),
            ("settings", tr!("Ajustes", "Settings"), Screen::Settings),
            ("about", tr!("Acerca de", "About"), Screen::About),
        ]
        .map(|(id, label, screen)| {
            let active = self.screen == Some(screen);
            navigation_tab(id, active)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(if narrow { 4. } else { 7. }))
                        .child(register(
                            label,
                            if narrow { 11. } else { 13. },
                            if active {
                                palette().gold
                            } else {
                                palette().platinum_dim
                            },
                        ))
                        .when(update && screen == Screen::Settings, |tab| {
                            tab.child(div().size(px(6.)).bg(rgb(palette().gold)))
                        }),
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.screen = Some(screen);
                    cx.notify()
                }))
        })
    }

    /// What the diagnostics page needs from this window.
    fn signals(&self) -> Signals {
        Signals {
            monitor: self.monitor.clone(),
            idle: self.idle,
            overlay: self.overlay.is_some(),
            prices: self.prices.clone(),
            sync_line: self.sync_line.clone(),
            syncing: self.syncing.load(Ordering::SeqCst),
            histories: self.parts.iter().filter(|p| p.advice.is_some()).count(),
            history_failures: self.parts.iter().filter(|p| p.failed).count(),
            parts: self.parts.iter().filter(|p| p.quantity > 0).count(),
            copies: self.parts.iter().map(|p| u64::from(p.quantity)).sum(),
        }
    }

    /// TennoScope's access selector: three levels on one rail, what the chosen one adds, and what
    /// no level ever does. Nothing observes the game until a level is confirmed.
    fn access_panel(&self, proposed: Access, cx: &mut Context<Self>) -> Stateful<Div> {
        let effective = self.access();
        let stops = Access::ALL.map(|access| {
            let selected = access == proposed;
            let included = access.level() <= proposed.level();
            div()
                .id(access.name())
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(14.))
                .cursor_pointer()
                .bg(rgb(if selected {
                    palette().raised
                } else {
                    palette().touchstone
                }))
                .border_t_2()
                .border_color(rgb(if included {
                    palette().platinum
                } else {
                    palette().rule
                }))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(mark(
                            access.name(),
                            16.,
                            if included {
                                palette().platinum
                            } else {
                                palette().platinum_dim
                            },
                        ))
                        .when(effective == Some(access), |row| {
                            row.child(hallmark(
                                tr!("EN VIGOR", "IN EFFECT"),
                                palette().touchstone,
                                rgb(palette().platinum),
                            ))
                        }),
                )
                .child(register(access.boundary(), 8., palette().platinum_deep))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.proposed = Some(access);
                    cx.notify()
                }))
        });
        let grants = Access::ALL
            .into_iter()
            .filter(|access| access.level() <= proposed.level())
            .flat_map(|access| access.adds().iter().copied());
        let list = |items: Vec<&'static str>, ink: u32| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(items.into_iter().map(move |item| {
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(div().mt(px(6.)).flex_none().size(px(5.)).bg(rgb(ink)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(rgb(palette().platinum_dim))
                                .child(item),
                        )
                }))
        };
        div()
            .id("access-panel")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_y_scroll()
            .bg(Hsla::from(rgb(palette().touchstone)).opacity(0.98))
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(760.))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .py(px(44.))
                    .child(register(
                        tr!("ACCESO A WARFRAME", "WARFRAME ACCESS"),
                        9.,
                        palette().gold,
                    ))
                    .child(mark(
                        tr!(
                            "¿QUÉ PUEDE OBSERVAR VOID LENS?",
                            "WHAT CAN VOID LENS OBSERVE?"
                        ),
                        32.,
                        palette().platinum,
                    ))
                    .child(prose(tr!(
                        "Elige hasta dónde llega Void Lens antes de que observe el juego. Puedes cambiarlo cuando quieras, y bajar de nivel retira al momento lo que el nuevo ya no permite.",
                        "Choose how far Void Lens goes before it observes the game. You can change it whenever you like, and lowering the level immediately removes what the new one no longer permits."
                    )))
                    .child(div().flex().gap(px(2.)).children(stops))
                    .child(
                        div()
                            .flex()
                            .gap(px(24.))
                            .pt(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(register(
                                        trf!(
                                            "LO QUE PERMITE {}",
                                            "WHAT {} ALLOWS",
                                            proposed.name()
                                        ),
                                        9.,
                                        palette().platinum,
                                    ))
                                    .child(list(grants.collect(), palette().platinum)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(register(
                                        tr!(
                                            "SIEMPRE PROHIBIDO, EN CUALQUIER NIVEL",
                                            "ALWAYS FORBIDDEN, AT ANY LEVEL"
                                        ),
                                        9.,
                                        palette().oxblood,
                                    ))
                                    .child(list(always_off().to_vec(), palette().oxblood)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .pt(px(8.))
                            .child(
                                stamp(
                                    "confirm-access",
                                    trf!("CONFIRMAR {}", "CONFIRM {}", proposed.name()),
                                )
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.confirm_access(proposed, cx)
                                })),
                            )
                            .when(effective.is_some(), |row| {
                                row.child(
                                    stamp("cancel-access", tr!("CANCELAR", "CANCEL"))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.proposed = None;
                                            cx.notify()
                                        })),
                                )
                            }),
                    ),
            )
    }

    /// Rows a view keeps under the current category, for the switch's counts.
    fn count(&self, view: View) -> usize {
        self.parts
            .iter()
            .filter(|p| {
                view.keeps(p)
                    && self.narrow.keeps(p)
                    && self.category.is_none_or(|c| p.category == c)
            })
            .count()
    }

    fn band(&self) -> Div {
        let (floor, hide_ducats) = {
            let settings = &self.backend.lock().settings;
            (settings.floor(), settings.hide_ducats)
        };
        let owned = self.parts.iter().filter(|p| p.quantity > 0).count();
        let copies: u64 = self
            .parts
            .iter()
            .filter(|p| !p.stacks())
            .map(|p| u64::from(p.quantity))
            .sum();
        let spare_parts = self.parts.iter().filter(|p| p.spare() > 0).count();
        let spare: u64 = self.parts.iter().map(|p| u64::from(p.spare())).sum();
        let worth: u64 = self
            .parts
            .iter()
            .filter(|p| p.price.unwrap_or_default() >= floor)
            .map(|p| u64::from(p.spare()) * u64::from(p.price.unwrap_or_default()))
            .sum();
        let under_floor = self
            .parts
            .iter()
            .filter(|p| p.spare() > 0 && p.price.is_some_and(|price| price < floor))
            .count();
        let ducats: u64 = self
            .parts
            .iter()
            .map(|p| u64::from(p.spare()) * u64::from(p.ducats.unwrap_or_default()))
            .sum();
        let missing = self
            .parts
            .iter()
            .filter(|p| p.spare() > 0 && p.price.is_none())
            .count();
        let narrow = compact(self.viewport_width);
        let cells = vec![
            band_cell(
                thousands(owned as u64),
                palette().platinum,
                None,
                tr!("OBJETOS QUE TIENES", "ITEMS YOU OWN"),
                trf!(
                    "{} copias sin contar recursos ni reliquias",
                    "{} copies, not counting resources or relics",
                    thousands(copies)
                ),
                true,
            ),
            band_cell(
                thousands(spare),
                palette().platinum,
                None,
                tr!("COPIAS DE SOBRA", "SPARE COPIES"),
                trf!(
                    "{spare_parts} objetos con duplicados",
                    "{spare_parts} items with duplicates"
                ),
                false,
            ),
            band_cell(
                thousands(worth),
                palette().platinum,
                Some((PLATINUM_MARK.clone(), 23.)),
                tr!("VALOR DE LOS DUPLICADOS", "VALUE OF DUPLICATES"),
                if under_floor > 0 {
                    trf!(
                        "Sin {under_floor} objetos bajo el suelo de {floor} pl",
                        "Excluding {under_floor} items below the {floor} pl floor"
                    )
                } else if missing == 0 {
                    tr!(
                        "A precio de referencia del mercado",
                        "At market reference price"
                    )
                    .to_owned()
                } else {
                    trf!(
                        "{missing} duplicados sin precio",
                        "{missing} duplicates without a price"
                    )
                },
                narrow,
            ),
        ];
        let mut cells = cells;
        if !hide_ducats {
            cells.push(band_cell(
                thousands(ducats),
                palette().gold,
                Some((DUCAT_MARK.clone(), 18.)),
                tr!("DUCADOS EN JUEGO", "DUCATS IN GAME"),
                tr!(
                    "Los duplicados al precio de Baro Ki'Teer",
                    "Duplicates at Baro Ki'Teer's price"
                )
                .to_owned(),
                false,
            ));
        }
        let band = div()
            .flex()
            .min_w_0()
            .overflow_hidden()
            .border_t_1()
            .border_b_1()
            .border_color(rgb(palette().rule));
        if narrow {
            // A docked window folds the four figures into two rows of two.
            let mut rows = Vec::new();
            let mut iter = cells.into_iter();
            while let Some(first) = iter.next() {
                let mut row = div().flex().min_w_0().when(!rows.is_empty(), |row| {
                    row.border_t_1().border_color(rgb(palette().rule))
                });
                row = row.child(first);
                if let Some(second) = iter.next() {
                    row = row.child(second);
                }
                rows.push(row);
            }
            band.flex_col().children(rows)
        } else {
            band.flex_row().children(cells)
        }
    }

    fn entry(&self, index: usize, pos: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let part = &self.parts[index];
        let selected = self.selected == pos;
        let held = part.quantity > 0;
        let tile = current() != Theme::Orbiter;
        let highlighted = selected && !tile;
        let ink = if highlighted {
            palette().touchstone
        } else {
            palette().platinum
        };
        let secondary = if highlighted {
            palette().plate
        } else {
            palette().platinum_dim
        };
        let size = match current() {
            Theme::Tenno => 76.,
            Theme::Orokin => 63.,
            Theme::Orbiter => 46.,
        };
        let well = match self.thumbs.get(&part.name) {
            Some(thumb) => img(thumb.clone())
                .size(px(size))
                .object_fit(ObjectFit::Contain)
                .when(!held, |img| img.grayscale(true).opacity(0.55))
                .into_any_element(),
            None => theme::glyph(reward_set::glyph_for(&part.name), size * 0.68, 0.55),
        };
        let shown = crate::names::item(&part.name);
        let (subject, component) = if shown == part.name {
            part.name.split_once(" Prime ").map_or_else(
                || (shown.clone(), None),
                |(base, component)| (format!("{base} Prime"), Some(component.to_owned())),
            )
        } else {
            (shown, None)
        };
        let mut marks = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_hidden()
            .when(tile, |row| row.flex_col().gap(px(2.)))
            .when_some(component, |row, text| {
                row.child(
                    register(text, 12., if tile && selected { ink } else { secondary })
                        .max_w_full()
                        .truncate(),
                )
            });
        if part.spare() > 0
            && let Some((label, ink, ground)) = part.verdict()
        {
            marks = marks.child(hallmark(label, ink, rgb(ground)));
        }
        if let Some(mark) = self.marks.get(&part.name)
            && let Some(word) = ledger_word(mark)
        {
            let (ink, ground) = match rule_for(mark) {
                Rule::Double => (palette().touchstone, rgb(palette().platinum)),
                Rule::Single => (palette().platinum, rgb(palette().raised)),
                Rule::None if matches!(mark, MasteryMark::Mastered) => {
                    (palette().gold, rgb(palette().raised))
                }
                Rule::None => (palette().platinum_deep, rgb(palette().plate)),
            };
            marks = marks.child(hallmark(word, ink, ground));
        }
        if !part.editable {
            if part.category != Category::PrimePart {
                marks = marks.child(register(
                    crate::inventory::category_name(part.category),
                    9.,
                    if tile && selected { ink } else { secondary },
                ));
            }
            if part.mastered {
                marks = marks.child(hallmark(
                    tr!("DOMINADO", "MASTERED"),
                    palette().gold,
                    rgb(palette().raised),
                ));
            }
            if let Some(rank) = &part.rank {
                marks = marks.child(hallmark(
                    rank.clone(),
                    palette().platinum,
                    rgb(palette().raised),
                ));
            }
            if let Some(equipped) = part.equipped.filter(|e| *e > 0) {
                marks = marks.child(hallmark(
                    trf!("EQUIPADO ×{equipped}", "EQUIPPED ×{equipped}"),
                    palette().platinum,
                    rgb(palette().raised),
                ));
            }
        }
        // A count set by hand is overwritten by the next read at Full access, so only the local
        // collection below Full takes the steppers; everything else shows its count.
        let editable = part.editable && self.access() != Some(Access::Full);
        let mut stepper = div()
            .flex()
            .items_center()
            .flex_none()
            .w(px(76.))
            .justify_end();
        if !editable {
            stepper = stepper.child(mark(format!("×{}", part.quantity), 14., ink));
        }
        for inc in [false, true].into_iter().filter(|_| editable) {
            if inc {
                stepper = stepper.child(
                    mark(part.quantity.to_string(), 14., ink)
                        .w(px(26.))
                        .text_center(),
                );
            }
            stepper = stepper.child(
                div()
                    .id((if inc { "inc" } else { "dec" }, index))
                    .cursor_pointer()
                    .px(px(7.))
                    .py(px(3.))
                    .border_1()
                    .border_color(rgb(if highlighted {
                        palette().touchstone
                    } else {
                        palette().rule
                    }))
                    .hover(move |s| {
                        s.bg(if highlighted {
                            Hsla::from(rgb(palette().touchstone)).opacity(0.14)
                        } else {
                            Hsla::from(rgb(palette().plate))
                        })
                        .border_color(rgb(if highlighted {
                            palette().touchstone
                        } else {
                            palette().gold
                        }))
                    })
                    .child(register(
                        if inc { "+" } else { "−" },
                        11.,
                        if highlighted {
                            palette().touchstone
                        } else {
                            secondary
                        },
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.change(index, inc, cx)
                    })),
            );
        }
        let narrow = compact(self.viewport_width);
        let price_view = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .when(!narrow, |x| x.w(px(78.)).justify_end())
            .child(
                img(PLATINUM_MARK.clone())
                    .flex_none()
                    .w(px(19.))
                    .h(px(18.))
                    .object_fit(ObjectFit::Contain)
                    .opacity(if part.price.is_some() { 1. } else { 0.5 }),
            )
            .child(match part.price {
                Some(price) => mark(price.to_string(), 16., ink),
                None => mark("—", 16., secondary),
            });
        let ducat_view = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .when(!narrow, |x| x.w(px(62.)).justify_end())
            .child(
                img(DUCAT_MARK.clone())
                    .flex_none()
                    .w(px(14.))
                    .h(px(18.))
                    .object_fit(ObjectFit::Contain)
                    .opacity(if part.ducats.is_some() { 1. } else { 0.5 }),
            )
            .child(match part.ducats {
                Some(ducats) => mark(
                    ducats.to_string(),
                    14.,
                    if selected { ink } else { palette().gold },
                ),
                None => mark("—", 14., secondary),
            });
        let item = div()
            .id(("part", index))
            .flex()
            .items_center()
            .cursor_pointer()
            .when(!selected, |x| {
                x.hover(|x| {
                    x.bg(rgb(palette().raised))
                        .border_color(rgb(palette().rule_control))
                })
            })
            .on_click(cx.listener(move |v, _, _, cx| {
                v.selected = pos;
                v.inspect(cx)
            }));
        if tile {
            return item
                .flex_col()
                .justify_center()
                .w_full()
                .h_full()
                .py(px(6.))
                .gap(px(3.))
                .border_1()
                .border_color(rgb(if selected {
                    palette().gold
                } else {
                    palette().rule
                }))
                .when(selected, |x| x.bg(rgb(palette().raised)))
                .child(well)
                .child(
                    mark(subject, 13., if selected { palette().gold } else { ink })
                        .max_w_full()
                        .truncate(),
                )
                // Component, sale advice and mastery each take 15 px, with two 2 px gaps.
                // Keep the next row still when new advice arrives or the grid is sorted.
                .child(marks.max_w_full().min_h(px(49.)))
                // One line of figures: price, ducats when the item has any, and the count when it
                // cannot be set by hand; the steppers take their own line only when they are shown.
                .child(register(
                    [
                        Some(format!(
                            "{} pl",
                            part.price.map_or("—".into(), |v| v.to_string())
                        )),
                        part.ducats.map(|v| format!("{v} duc.")),
                        (!editable).then(|| format!("×{}", part.quantity)),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("  ·  "),
                    11.,
                    if selected { ink } else { secondary },
                ))
                .when(editable, |tile| tile.child(stepper));
        }
        if narrow {
            // A window docked beside the game: two lines, the piece above and its figures with
            // the steppers below, so nothing is squeezed out of the row.
            return item
                .flex_col()
                .items_start()
                .w_full()
                .gap(px(4.))
                .py(px(6.))
                .px(px(8.))
                .when(selected, |x| x.bg(rgb(palette().gold)))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_none()
                                .size(px(40.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(well),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    mark(
                                        subject,
                                        14.,
                                        if selected || held { ink } else { secondary },
                                    )
                                    .truncate(),
                                )
                                .child(marks),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .pl(px(48.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(price_view)
                                .child(ducat_view),
                        )
                        .child(stepper),
                );
        }
        item.gap(px(14.))
            .h(px(58.))
            .px(px(10.))
            .when(selected, |x| x.bg(rgb(palette().gold)))
            .child(
                div()
                    .flex_none()
                    .size(px(50.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(well),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        mark(subject, 15., if selected || held { ink } else { secondary })
                            .truncate(),
                    )
                    .child(marks),
            )
            .child(price_view)
            .child(ducat_view)
            .child(stepper)
    }
}

impl Render for Collection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit_page(window.viewport_size());
        let narrow = compact(self.viewport_width);
        let visible = self.visible();
        let count = visible.len();
        let pages = count.div_ceil(self.page_size).max(1);
        if self.page >= pages {
            self.page = pages - 1;
        }
        let page_start = self.page * self.page_size;
        let page_end = (page_start + self.page_size).min(count);
        if count == 0 {
            self.selected = 0;
        } else if !(page_start..page_end).contains(&self.selected) {
            self.selected = page_start.min(count - 1);
        }
        let shown = visible
            .iter()
            .copied()
            .skip(page_start)
            .take(self.page_size)
            .collect::<Vec<_>>();
        self.request_thumbs(&shown);

        let has_query = !self.query.is_empty();
        let search = div()
            .id("filter")
            .flex_1()
            .min_w_0()
            .max_w(px(420.))
            .when(narrow, |search| search.max_w_full().w_full())
            .h(px(40.))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .border_b_1()
            .border_color(rgb(palette().rule_control))
            .hover(|x| x.border_color(rgb(palette().gold)))
            .cursor_pointer()
            .child(magnifier())
            .child(div().flex_1().min_w_0().child(if has_query {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(rgb(palette().platinum))
                    .child(self.query.clone())
            } else {
                register(
                    tr!("Buscar pieza o conjunto", "Search item or set"),
                    14.,
                    palette().platinum_dim,
                )
            }))
            .when(has_query, |row| {
                row.child(
                    div()
                        .id("clear-query")
                        .flex_none()
                        .cursor_pointer()
                        .px(px(7.))
                        .py(px(3.))
                        .border_1()
                        .border_color(rgb(palette().rule_control))
                        .hover(|x| {
                            x.bg(rgb(palette().raised))
                                .border_color(rgb(palette().gold))
                        })
                        .child(register(
                            tr!("LIMPIAR ×", "CLEAR ×"),
                            8.,
                            palette().platinum_deep,
                        ))
                        .on_click(cx.listener(|v, _, _, cx| {
                            cx.stop_propagation();
                            v.query.clear();
                            v.selected = 0;
                            v.page = 0;
                            v.inspect(cx)
                        })),
                )
            })
            .when(!has_query, |row| {
                row.child(register("ESC", 8., palette().platinum_deep))
            })
            .on_click(cx.listener(|v, _, w, cx| {
                w.focus(&v.focus);
                cx.notify()
            }));

        let first = if count == 0 { 0 } else { page_start + 1 };
        let last = page_end;
        let register_line = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .pb(px(12.))
            .border_b_1()
            .border_color(rgb(palette().rule))
            .child(register(self.prices.text(), 9., palette().platinum_deep))
            .child(div().w(px(1.)).h(px(12.)).bg(rgb(palette().rule)))
            .child(register(
                trf!("{first}–{last} DE {count}", "{first}–{last} OF {count}"),
                9.,
                palette().platinum_deep,
            ));

        let can_prev = self.page > 0;
        let can_next = self.page + 1 < pages;
        let range_line = if count == 0 {
            tr!("0 DE 0", "0 OF 0").to_owned()
        } else if narrow {
            trf!("{first}–{last} DE {count}", "{first}–{last} OF {count}")
        } else {
            trf!(
                "{first}–{last} DE {count} · PÁGINA {} / {pages}",
                "{first}–{last} OF {count} · PAGE {} / {pages}",
                self.page + 1
            )
        };
        let pager = div()
            .flex()
            .justify_between()
            .items_center()
            .gap(px(12.))
            .when(narrow, |pager| pager.flex_wrap().justify_center())
            .py(px(4.))
            .child(
                action_stamp("prev", tr!("‹ Anterior", "‹ Previous"), can_prev).when(
                    can_prev,
                    |button| {
                        button.on_click(cx.listener(|v, _, _, cx| {
                            v.page = v.page.saturating_sub(1);
                            v.selected = v.page * v.page_size;
                            v.inspect(cx)
                        }))
                    },
                ),
            )
            .child(register(range_line, 9., palette().platinum_deep))
            .child(
                action_stamp("next", tr!("Siguiente ›", "Next ›"), can_next).when(
                    can_next,
                    |button| {
                        button.on_click(cx.listener(move |v, _, _, cx| {
                            v.page = (v.page + 1).min(pages - 1);
                            v.selected = v.page * v.page_size;
                            v.inspect(cx)
                        }))
                    },
                ),
            );

        let mut list = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(search)
            .when(pages > 1, |list| list.child(pager))
            .child(self.columns(cx));
        if count == 0 {
            list = list.child(div().py(px(28.)).px(px(4.)).child(prose(
                if !self.query.is_empty() {
                    tr!(
                        "Sin coincidencias. Pulsa Esc para limpiar el filtro.",
                        "No matches. Press Esc to clear the filter."
                    )
                } else if self.parts.is_empty() {
                    tr!(
                        "Importa una colección o añade piezas con voidlens --set.",
                        "Import a collection or add pieces with voidlens --set."
                    )
                } else {
                    tr!(
                        "Nada en esta vista. Prueba otro filtro o la vista Todo.",
                        "Nothing in this view. Try another filter or the All view."
                    )
                },
            )));
        } else {
            let mut rows = div().flex().flex_col();
            let columns = match current() {
                Theme::Orbiter => 1,
                Theme::Orokin => self.page_size,
                Theme::Tenno => self.grid_columns,
            };
            for (row, chunk) in shown.chunks(columns).enumerate() {
                let mut strip = div().flex().w_full();
                for (col, &index) in chunk.iter().enumerate() {
                    let pos = page_start + row * columns + col;
                    strip = strip.child(
                        div()
                            .w(relative(1. / columns as f32))
                            .min_w_0()
                            .when(columns == 1, |x| {
                                x.border_b_1().border_color(rgb(palette().rule))
                            })
                            .child(self.entry(index, pos, cx)),
                    );
                }
                rows = rows.child(strip);
            }
            list = list.child(rows);
        }
        let (detail, analysis) = if let Some(&i) = visible.get(self.selected) {
            let p = &self.parts[i];
            chart::detail(
                chart::Portrait {
                    name: &p.name,
                    image: self.thumbs.get(&p.name).cloned(),
                    ducats: p.ducats,
                    quantity: p.quantity,
                    narrow,
                },
                p.price,
                p.advice.as_ref(),
                p.loading,
                p.failed,
                p.vaulted,
                p.lowest,
            )
        } else {
            (
                div().child(prose(tr!(
                    "Selecciona una pieza para ver su historial.",
                    "Select a piece to see its history."
                ))),
                div(),
            )
        };
        // Selling straight from the piece: the market's own form, opened on its tab.
        let sell = visible
            .get(self.selected)
            .map(|&i| self.parts[i].name.clone())
            .and_then(|name| {
                let listed = self.market.read(cx).listing(&name)?;
                Some((name, listed))
            });
        let detail = match sell {
            Some((name, listed)) => detail.child(
                div().mt(px(12.)).flex().justify_center().child(
                    stamp(
                        "sell-piece",
                        if listed {
                            tr!("EDITAR PUBLICACIÓN", "EDIT LISTING")
                        } else {
                            tr!("PUBLICAR EN WARFRAME.MARKET", "LIST ON WARFRAME.MARKET")
                        },
                    )
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.screen = None;
                        v.tab = Tab::Market;
                        v.market.update(cx, |market, cx| {
                            market.shown(cx);
                            market.sell(&name, window, cx)
                        });
                        cx.notify()
                    })),
                ),
            ),
            None => detail,
        };
        let body = if narrow {
            // A docked window stacks the list above the detail, both at full width.
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(14.))
                .child(list.flex_none().w_full())
                .child(detail.w_full())
                .child(analysis.w_full())
        } else {
            let body = div().flex().gap(px(18.)).items_start();
            match current() {
                Theme::Orbiter => body.child(list).child(detail),
                Theme::Tenno => body.child(detail).child(list),
                Theme::Orokin => body
                    .flex_col()
                    .child(detail.w_full())
                    .child(list.flex_none().w_full())
                    .child(analysis.w_full()),
            }
        };

        let support: Option<AnyView> = self.screen.map(|screen| match screen {
            Screen::Diagnostics => {
                let signals = self.signals();
                self.diagnostics
                    .update(cx, |page, _| page.set_signals(signals));
                self.diagnostics.clone().into()
            }
            Screen::Settings => self.preferences.clone().into(),
            Screen::About => self.about.clone().into(),
        });

        let navigation = NavigationLayout::for_width(f32::from(window.viewport_size().width));
        let own_panes = self.own_panes();
        let pad = page_padding(f32::from(window.viewport_size().width));
        let rail = navigation.rail_width().map(|width| self.rail(width, cx));

        div()
            .id("main")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::section_shortcut))
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .relative()
            .bg(rgb(palette().touchstone))
            .text_color(rgb(palette().platinum))
            .font_family(MARK)
            .when(
                self.screen.is_none() && self.tab == Tab::Inventory,
                |root| root.child(backdrop()),
            )
            .child(
                div()
                    .id("sheet")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(self.office(navigation, cx))
                    .child(
                        div()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .when_some(rail, |row, rail| row.child(rail))
                            .child(
                                div()
                                    .id("sheet-body")
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .when(!own_panes, |body| {
                                        body.overflow_y_scroll().track_scroll(&self.body_scroll)
                                    })
                                    .when(own_panes, |body| body.overflow_hidden())
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .when(
                                        self.screen.is_none() && self.tab == Tab::Arsenal,
                                        |sheet| {
                                            sheet.child(
                                                div()
                                                    .w_full()
                                                    .px(px(pad))
                                                    .pt(px(22.))
                                                    .pb(px(32.))
                                                    .child(self.arsenal.clone()),
                                            )
                                        },
                                    )
                                    .when(
                                        self.screen.is_none() && self.tab == Tab::Builds,
                                        |sheet| {
                                            sheet.child(
                                                div()
                                                    .w_full()
                                                    .flex_1()
                                                    .min_h_0()
                                                    .flex()
                                                    .flex_col()
                                                    .px(px(pad))
                                                    .pt(px(if pad < 32. { 10. } else { 22. }))
                                                    .pb(px(if pad < 32. { 10. } else { 16. }))
                                                    .child(self.builds.clone()),
                                            )
                                        },
                                    )
                                    .when(
                                        self.screen.is_none() && self.tab == Tab::Codex,
                                        |sheet| {
                                            sheet.child(
                                                div()
                                                    .w_full()
                                                    .px(px(pad))
                                                    .pt(px(if pad < 32. { 10. } else { 22. }))
                                                    .pb(px(32.))
                                                    .child(self.codex.clone()),
                                            )
                                        },
                                    )
                                    .when(
                                        self.screen.is_none() && self.tab == Tab::Relics,
                                        |sheet| {
                                            sheet.child(
                                                div()
                                                    .w_full()
                                                    .px(px(pad))
                                                    .pt(px(22.))
                                                    .pb(px(32.))
                                                    .child(self.relics.clone()),
                                            )
                                        },
                                    )
                                    .when(
                                        self.screen.is_none() && self.tab == Tab::Rivens,
                                        |sheet| {
                                            sheet.child(
                                                div()
                                                    .w_full()
                                                    .flex_1()
                                                    .min_h_0()
                                                    .flex()
                                                    .flex_col()
                                                    .px(px(pad))
                                                    .pt(px(if pad < 32. { 10. } else { 22. }))
                                                    .pb(px(if pad < 32. { 10. } else { 16. }))
                                                    .child(self.rivens.clone()),
                                            )
                                        },
                                    )
                                    .when(
                                        self.screen.is_none() && self.tab == Tab::Market,
                                        |sheet| {
                                            sheet.child(
                                                div()
                                                    .w_full()
                                                    .px(px(pad))
                                                    .pt(px(22.))
                                                    .pb(px(32.))
                                                    .child(self.market.clone()),
                                            )
                                        },
                                    )
                                    .when(self.screen.is_none(), |sheet| {
                                        sheet.child(
                                            div()
                                                .w_full()
                                                .flex()
                                                .flex_col()
                                                .gap(px(14.))
                                                .px(px(pad))
                                                .pt(px(14.))
                                                .pb(px(32.))
                                                // After `flex`, which would otherwise show it again.
                                                .when(self.tab != Tab::Inventory, |body| {
                                                    body.hidden()
                                                })
                                                .child(self.band())
                                                .child(self.filters(cx))
                                                .child(body)
                                                .child(register_line),
                                        )
                                    })
                                    .when_some(support, |sheet, page| {
                                        sheet.child(
                                            div()
                                                .w_full()
                                                .px(px(pad))
                                                .pt(px(22.))
                                                .pb(px(32.))
                                                .child(page),
                                        )
                                    }),
                            ),
                    ),
            )
            .when_some(self.proposed, |root, proposed| {
                root.child(self.access_panel(proposed, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn missing_prices_stay_last_in_both_directions() {
        let mut values = [None, Some(12), Some(0), Some(u32::MAX)];
        values.sort_by_key(|&v| sort_key(v, true));
        assert_eq!(values, [Some(u32::MAX), Some(12), Some(0), None]);
        values.sort_by_key(|&v| sort_key(v, false));
        assert_eq!(values, [Some(0), Some(12), Some(u32::MAX), None]);
    }

    #[::core::prelude::v1::test]
    fn band_figures_read_in_spanish() {
        assert_eq!(thousands(32421), "32.421");
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1_000_000), "1.000.000");
        assert_eq!(dump_date("2026-12-11"), "11 DIC");
        assert_eq!(dump_date("—"), "—");
    }
}
