//! The Ducat Kiosk overlay's visit lifecycle and screen poller.
//!
//! Extracted from the Tauri monitor (`app/src-tauri/src/monitor.rs`) without its Tauri types:
//! EE.log decides when a kiosk visit begins and ends (`kiosk_log`), a [`KioskSession`] fed by the
//! watcher's log follower owns the visit, one poller thread per visit reads the screen and
//! publishes [`KioskView`]s, and [`kiosk_join`] prices every label. Every output crosses to the
//! UI as a [`watcher::Message::Kiosk`], gated by the visit's session in [`KioskState`], so nothing
//! a retired visit's worker produces can reach the window of the next one.

use crate::{
    backend::Shared,
    kiosk_geometry, kiosk_log,
    kiosk_ocr::{self, BasketRow, GridCell},
    kiosk_scroll,
    kiosk_view::{self, KioskState, KioskView, MasteryStatus},
    overlay_window::WindowRect,
    reward_capture, reward_ocr,
    settings::Access,
    watcher::{self, Message},
};
use app_core::MasteryView;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use warframe_acquisition::{
    CatalogIndex, CollectionPriceCache, MARKET_MIN_GAP, MarketPriceCache, MarketPriceSource,
    MasteryEvidence, PriceLookup, PriceTable, RequestPacer, RewardCatalogEntry, WarframeMarketHttp,
};

/// The full item catalogue and its reward entries, once the background load has them.
type SharedCatalogue = Arc<Mutex<Option<(Arc<CatalogIndex>, Arc<Vec<RewardCatalogEntry>>)>>>;

#[cfg(test)]
mod poller_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wiring_tests;

/// Upper bound on how long one kiosk visit is worth watching for.
const POLLER_LIFETIME: Duration = Duration::from_secs(45 * 60);
/// The kiosk poller's steady cadence: the kiosk stays up while the player browses, so there is
/// no "found it, watch faster" split like the reward screen's. One rate fast enough to feel
/// live against basket edits and slow enough to keep OCR off the CPU.
const KIOSK_POLL_INTERVAL: Duration = Duration::from_millis(400);
/// The kiosk poller's cadence while the grid is drifting: a capture costs ~25ms, so a 60ms
/// tick streams scroll offsets in near real time and still leaves the CPU alone.
const KIOSK_MOTION_INTERVAL: Duration = Duration::from_millis(60);
/// How long a kiosk close stays a maybe: a sale confirm rebuilds the kiosk screen mid-visit
/// (EE.log `Saving profile`, then `HudVis 0` plus a foreign subscription, then the full open
/// markers one to two seconds later (measured 1.67s on a 2026-09-20 live session), so the
/// follower only tears down once the close markers stay silent past this window. A reopen
/// inside the window cancels the pending teardown.
pub const KIOSK_CLOSE_GRACE: Duration = Duration::from_millis(3000);
/// How much of EE.log to fold when recovering a kiosk that was already on screen at attach.
/// Enough to carry a visit's open marker through the game's ordinary chatter (the kiosk logs
/// little while it is up), small enough to read in one go.
const KIOSK_TAIL_SCAN: u64 = 1024 * 1024;
/// How often a live visit checks that the game is still running. The log says nothing when the
/// game dies, and a visit outliving its game would leave the chips drawn over the desktop.
const PRESENCE_CHECK: Duration = Duration::from_secs(2);

/// What the kiosk tells the UI thread.
#[derive(Clone, Debug)]
pub enum Event {
    /// EE.log opened a visit. The window waits for the first view, which knows where the game is.
    Opened,
    /// A settled read for the visit stamped in `view.session`, over the game window at `rect`.
    View(WindowRect, KioskView),
    /// The grid moved this many design pixels since the previous look (`Some`), or the look
    /// could not be measured (`None`), for the given visit.
    Scroll(u64, Option<i32>),
    /// The visit ended: the overlay comes down.
    Closed,
}

/// The kiosk half of the log follower.
///
/// EE.log opens a kiosk session and its `PopulateGrid()` lines ask for re-anchors, and the
/// same log closes it: `HudVis 0` (or input moving to another screen) sets the session's
/// `gone` flag, which both stops the poller thread at its next tick and is consumed by the
/// monitor as the close verdict. Both flags are shared with the poller thread; this struct
/// owns the lifecycle around them so the wiring can be tested with stub hooks instead of a
/// game, a window and a thread.
///
type SpawnKioskPoller<'a> = dyn Fn(
        u64,
        &Arc<std::sync::atomic::AtomicBool>,
        &Arc<std::sync::atomic::AtomicBool>,
    ) -> std::thread::JoinHandle<()>
    + 'a;

/// The log machine is a member and not a `monitor_game` local because closing must reset it: the
/// machine never un-opens, so without a reset the *next* kiosk visit's markers would be swallowed
/// by the previous session's `open` state.
#[derive(Default)]
pub struct KioskSession {
    machine: kiosk_log::KioskLogMachine,
    poller_active: bool,
    /// A close the monitor has not torn down yet. Deliberately not the poller's stop flag: see
    /// `KioskLogEvent::KioskClosed` below for what sharing one cost.
    close_pending: bool,
    /// A close observed but not yet believed: the teardown verdict waits until this deadline so
    /// a sale-confirm rebuild (close markers, then the open markers again one to two seconds
    /// later) rides out as the same visit. `None` while the kiosk is confidently open.
    close_deadline: Option<Instant>,
    /// The overlay is on screen, so a teardown has something to take down. Separate from
    /// `poller_active` because a close retires the poller at once while the window waits for
    /// the monitor's next tick, and a reopen in between cancels the teardown entirely.
    overlay_up: bool,
    reanchor: Arc<std::sync::atomic::AtomicBool>,
    active_session: Option<u64>,
    gone: Arc<std::sync::atomic::AtomicBool>,
    poller: Option<std::thread::JoinHandle<()>>,
    retired_pollers: Vec<std::thread::JoinHandle<()>>,
}

impl KioskSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// A visit is armed: its poller runs and its overlay may be up.
    pub fn active(&self) -> bool {
        self.active_session.is_some()
    }

    /// Feed incremental EE.log bytes into the kiosk lifecycle, stamped with the monitor tick
    /// that delivered them. `spawn_poller` receives the session identity and shared flags:
    /// `reanchor` requests a read and `gone` permanently stops the worker. A close only arms
    /// a teardown deadline. A later open inside the window cancels it before anything retires,
    /// so a sale-confirm rebuild rides out as the same visit.
    pub fn observe(
        &mut self,
        bytes: &[u8],
        kiosk_view: &KioskState,
        show: &dyn Fn(),
        spawn_poller: &SpawnKioskPoller<'_>,
        now: Instant,
    ) {
        for event in self.machine.observe_bytes(bytes) {
            log::debug!("[DEBUG-kiosk] ee event {event:?}");
            match event {
                kiosk_log::KioskLogEvent::KioskOpened => {
                    if self.poller_active {
                        // The machine already de-duplicates, but both open markers can land in
                        // one batch and a second poller would race the first for the same flags.
                        // A teardown pending here means the open markers are the sale-confirm
                        // rebuild arriving inside the window: cancel it and carry on as the
                        // same visit instead of churning the session.
                        self.close_pending = false;
                        self.close_deadline = None;
                        continue;
                    }
                    self.arm(kiosk_view, show, spawn_poller);
                }
                kiosk_log::KioskLogEvent::GridPopulated => {
                    if self.poller_active {
                        self.reanchor.store(true, Ordering::Release);
                    }
                }
                kiosk_log::KioskLogEvent::KioskClosed => {
                    // A close is a maybe, not a verdict. The sale-confirm popup rebuilds the
                    // kiosk screen mid-visit (EE.log shows `Saving profile`, then `HudVis 0`
                    // plus a foreign subscription, then the full open markers one to two seconds
                    // later), and retiring here took the overlay down on every sale. So this
                    // only arms a deadline: the poller keeps reading, the session and the
                    // published view stay put, and the monitor's next ticks call `take_close`,
                    // which tears down only once the markers stay silent past the window.
                    // (One event, two readers still holds: the poller's stop comes from
                    // `close_overlay` at teardown, never from a flag shared with the monitor,
                    // so the 45-minute-leak lesson stands.)
                    self.close_pending = true;
                    self.close_deadline = Some(now + KIOSK_CLOSE_GRACE);
                }
            }
        }
    }

    /// Adopt whatever state a stretch of log *ends* in, called once when the monitor attaches
    /// to a game process. Presence is edge-triggered and the live tail starts at EOF (replaying
    /// history is what produced the 2026-08-22 ghost report), so a kiosk already on screen when
    /// the app started had no open marker left to see and the overlay stayed dark until the
    /// player closed and reopened it by hand. A tail that ends closed arms nothing.
    pub fn adopt_log_tail(
        &mut self,
        bytes: &[u8],
        kiosk_view: &KioskState,
        show: &dyn Fn(),
        spawn_poller: &SpawnKioskPoller<'_>,
    ) {
        if self.poller_active || !kiosk_log::KioskLogMachine::state_after(bytes) {
            return;
        }
        // The machine has to know it is open, or the exit line for a session joined late
        // would be read as chatter and the overlay would never come down.
        self.machine.adopt_open();
        self.arm(kiosk_view, show, spawn_poller);
    }

    /// Join only pollers that have already exited. A poller can spend seconds in OCR, and the
    /// monitor must never wait for it before hiding a closed kiosk.
    fn reap_finished_pollers(&mut self) {
        let mut pending = Vec::with_capacity(self.retired_pollers.len());
        for poller in self.retired_pollers.drain(..) {
            if !poller.is_finished() {
                pending.push(poller);
            } else if poller.join().is_err() {
                log::warn!("[DEBUG-kiosk] poller panicked during shutdown");
            }
        }
        self.retired_pollers = pending;
    }

    /// Start a session: fresh identity and flags, a poller on them, and the overlay up.
    fn arm(
        &mut self,
        kiosk_view: &KioskState,
        show: &dyn Fn(),
        spawn_poller: &SpawnKioskPoller<'_>,
    ) {
        // Pending is already false here (a close no longer retires, so an open while one is
        // pending cancels it in `observe` and never reaches this), but a reopen must never
        // inherit a stale deadline, so both are cleared unconditionally.
        self.close_pending = false;
        self.close_deadline = None;
        self.poller_active = true;
        self.overlay_up = true;
        // Flags are per poller, never recycled. The previous visit's thread may still be
        // winding down (it reads its stop every 60-400ms), and clearing a shared flag for
        // this poller would un-stop that one as well, which a player who reopens quickly can
        // trigger by hand.
        self.reanchor = Arc::new(std::sync::atomic::AtomicBool::new(true));
        self.gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let session = kiosk_view.begin_session();
        self.active_session = Some(session);
        self.poller = Some(spawn_poller(session, &self.reanchor, &self.gone));
        show();
    }
    /// Did the session end? True only once a close has stayed silent past the grace window, at
    /// which point the teardown is `close_overlay`'s. Inside the window this is false: the visit
    /// is still alive and a later open cancels the pending teardown outright. The verdict comes
    /// from sustained log silence, not a single line: the poller only ever stops looking, it
    /// does not judge.
    pub fn take_close(&mut self, kiosk_view: &KioskState, hide: &dyn Fn(), now: Instant) -> bool {
        if !self.close_pending {
            return false;
        }
        if self.close_deadline.is_some_and(|deadline| now < deadline) {
            return false;
        }
        self.close_overlay(kiosk_view, hide);
        true
    }

    /// Tear the session down because the game process died. Unlike a normal kiosk close, process
    /// teardown must wait for every capture worker before the shared portal session is destroyed.
    /// A retained webview also needs the null lifecycle edge before another process can show it.
    pub fn close(&mut self, kiosk_view: &KioskState, hide: &dyn Fn(), retire_frontend: &dyn Fn()) {
        let had_session = self.active_session.is_some();
        self.close_overlay(kiosk_view, hide);
        if had_session {
            retire_frontend();
        }
        for poller in self.retired_pollers.drain(..) {
            if poller.join().is_err() {
                log::warn!("[DEBUG-kiosk] poller panicked during shutdown");
            }
        }
    }

    /// Clear and hide synchronously, then reap only workers that have already exited. OCR may still
    /// be blocked in Tesseract during an ordinary kiosk close, and stale UI must not remain visible
    /// while the monitor waits for it. A later open gets fresh flags, so a retired worker cannot
    /// publish into that session after it observes its permanent stop flag.
    fn close_overlay(&mut self, kiosk_view: &KioskState, hide: &dyn Fn()) {
        self.close_pending = false;
        self.close_deadline = None;
        self.poller_active = false;
        self.gone.store(true, Ordering::Release);
        if let Some(poller) = self.poller.take() {
            self.retired_pollers.push(poller);
        }
        self.machine = kiosk_log::KioskLogMachine::default();
        self.active_session = None;
        kiosk_view.clear();
        if std::mem::take(&mut self.overlay_up) {
            hide();
        }
        self.reap_finished_pollers();
    }
}

/// Price one kiosk label against the dump-then-live join both publishes share, so a grid tile
/// and a basket row carrying the same name can never disagree.
///
/// A label that matched a built component (`Khora Prime Neuroptics`) falls back to its
/// blueprint twin. The ducat kiosk only ever shows tradeable prime parts, so a built name on
/// screen is a dropped-` Blueprint` misread, never an item the player could actually sell.
/// This stays kiosk-scoped on purpose: `PriceTable::market_name` deliberately has no
/// append-` Blueprint` rule, where a built frame is a real owned item rather than a misread.
fn kiosk_unit_price(
    table: Option<&Arc<PriceTable>>,
    cache: &MarketPriceCache,
    name: &str,
) -> Option<u32> {
    join_price(table, cache, name).or_else(|| {
        if name.ends_with(" Blueprint") {
            return None;
        }
        join_price(table, cache, &format!("{name} Blueprint"))
    })
}

/// The dump's median of completed trades is the honest number for a sell-advice overlay: what
/// copies actually went for. The live cache holds the lowest current ask, which a single joke
/// listing can set arbitrarily high, so it only stands in where the dump has no price.
fn join_price(
    table: Option<&Arc<PriceTable>>,
    cache: &MarketPriceCache,
    name: &str,
) -> Option<u32> {
    table
        .as_ref()
        .and_then(|table| table.price_for(name))
        .or_else(|| cache.get(name))
}

/// Whether strips may be drawn, and from which snapshot. Only live facts back a strip: a saved
/// collection proves mastery, never a missing part. Below Full access Void Lens never reads the
/// inventory, which is the player's choice and not missing data, so the overlay stays silent
/// about mastery instead of noting an absence the player asked for (the Tauri app's equivalent
/// was its mastery-marks preference being off).
fn kiosk_mastery_source(backend: Option<&Shared>) -> (Option<MasteryView>, MasteryStatus) {
    let Some(backend) = backend else {
        return (None, MasteryStatus::Off);
    };
    let backend = backend.lock();
    if backend.settings.access != Some(Access::Full) {
        return (None, MasteryStatus::Off);
    }
    let Ok(view) = backend.core.mastery_view() else {
        return (None, MasteryStatus::Unavailable);
    };
    match view.evidence() {
        MasteryEvidence::Live => (Some(view), MasteryStatus::Live),
        MasteryEvidence::Saved | MasteryEvidence::None => (None, MasteryStatus::Unavailable),
    }
}

/// The prices one visit joins against: the daily table as it stood when the visit began, and the
/// live cache every visit shares. Names neither can price go to `missing`, which looks them up
/// on warframe.market in the background, so a later epoch of the same visit can show them.
struct KioskPrices {
    table: Option<Arc<PriceTable>>,
    live: MarketPriceCache,
    missing: Option<mpsc::Sender<String>>,
}

impl KioskPrices {
    fn price(&self, name: &str) -> Option<u32> {
        let price = kiosk_unit_price(self.table.as_ref(), &self.live, name);
        if price.is_none()
            && let Some(missing) = &self.missing
        {
            let _ = missing.send(name.to_owned());
        }
        price
    }
}

/// The mastery snapshot is taken once per join, so every strip of an epoch answers from the same
/// facts; the per-tile view is built after the backend lock is released.
fn kiosk_join(
    prices: &KioskPrices,
    backend: Option<&Shared>,
    epoch: u64,
    frame: &KioskRead,
) -> KioskView {
    let (mastery, status) = kiosk_mastery_source(backend);
    kiosk_view::build_view(
        epoch,
        &frame.cells,
        &frame.basket,
        |name| prices.price(name),
        |name| {
            mastery
                .as_ref()
                .and_then(|mastery| mastery.kiosk_mastery(name))
        },
        status,
    )
}

/// Look up, one paced request at a time, the names a visit could not price from the daily table.
///
/// Only successful lookups are kept (`MarketPriceCache`'s own rule), and each name is asked once
/// per visit: a miss is an untradeable item or an unreachable API, and asking again every epoch
/// would spend the shared request budget the reward reader also draws on.
fn spawn_live_fill(live: MarketPriceCache, gone: Arc<AtomicBool>) -> Option<mpsc::Sender<String>> {
    let market = WarframeMarketHttp::new()?;
    let (tx, rx) = mpsc::channel::<String>();
    thread::Builder::new()
        .name("kiosk-prices".into())
        .spawn(move || {
            let mut asked = HashSet::new();
            while !gone.load(Ordering::Acquire) {
                let name = match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(name) => name,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if !asked.insert(name.clone()) || live.get(&name).is_some() {
                    continue;
                }
                live.pacer().take_slot(MARKET_MIN_GAP);
                if gone.load(Ordering::Acquire) {
                    break;
                }
                if let PriceLookup::Priced(price) = market.lowest_sell(&name) {
                    live.insert(&name, price);
                }
            }
        })
        .ok()?;
    Some(tx)
}

/// Everything a visit's poller is built from, shared between the log follower that arms visits
/// and the reward worker that loads the relic catalogue.
#[derive(Clone)]
pub struct Sources {
    dir: PathBuf,
    backend: Option<Shared>,
    /// Lowest live asks, kept across visits and paced on the reward reader's clock.
    live: MarketPriceCache,
    /// The relic catalogue's entries, once the reward worker has loaded them: the stand-in
    /// candidate set while the full item catalogue is still loading.
    relic_entries: Arc<Mutex<Option<Arc<Vec<RewardCatalogEntry>>>>>,
    /// The full catalogue's prime parts, computed once per loaded catalogue.
    catalogue: SharedCatalogue,
}

impl Sources {
    pub fn new(dir: PathBuf, pacer: RequestPacer, backend: Option<Shared>) -> Self {
        Self {
            dir,
            backend,
            live: MarketPriceCache::with_pacer(pacer),
            relic_entries: Arc::default(),
            catalogue: Arc::default(),
        }
    }

    /// Hand over the relic catalogue's entries once, as soon as the reward worker has them.
    pub fn offer_relic_entries(&self, entries: &[RewardCatalogEntry]) {
        if let Ok(mut slot) = self.relic_entries.lock()
            && slot.is_none()
        {
            *slot = Some(Arc::new(entries.to_vec()));
        }
    }

    /// The closed set kiosk labels resolve against. The kiosk sells every prime part the
    /// player holds, not only the ones relics still drop, so the full WFCD catalogue is the
    /// right set (`CatalogIndex::reward_entries`, as the Tauri kiosk used); the relic
    /// catalogue's entries stand in while it loads. Empty when neither has arrived, which
    /// reads nothing and publishes nothing rather than guessing.
    fn candidates(&self) -> Arc<Vec<RewardCatalogEntry>> {
        let index = self.backend.as_ref().and_then(|backend| {
            backend
                .lock()
                .items
                .as_ref()
                .map(|(index, ..)| index.clone())
        });
        if let Some(index) = index {
            if let Ok(mut cached) = self.catalogue.lock() {
                if let Some((held, entries)) = cached.as_ref()
                    && Arc::ptr_eq(held, &index)
                {
                    return entries.clone();
                }
                let entries = Arc::new(index.reward_entries());
                *cached = Some((index, entries.clone()));
                return entries;
            }
            return Arc::new(index.reward_entries());
        }
        self.relic_entries
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .unwrap_or_default()
    }
}

/// The last `max` bytes of the log, for recovering a visit that began before the follower
/// attached.
fn log_tail(path: &Path, max: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Ok(mut file) = File::open(path) {
        let len = file.metadata().map_or(0, |metadata| metadata.len());
        if file.seek(SeekFrom::Start(len.saturating_sub(max))).is_ok() {
            let _ = file.read_to_end(&mut bytes);
        }
    }
    bytes
}

/// The kiosk half of the log follower: the visit machine, the state its workers publish
/// through, and the hooks that turn a session's side effects into UI messages.
pub struct Feed {
    session: KioskSession,
    state: Arc<KioskState>,
    tx: watcher::Sender,
    sources: Sources,
    presence_checked: Instant,
}

impl Feed {
    pub fn new(tx: watcher::Sender, sources: Sources) -> Self {
        Self {
            session: KioskSession::new(),
            state: Arc::new(KioskState::new()),
            tx,
            sources,
            presence_checked: Instant::now(),
        }
    }

    fn show(&self) {
        let _ = self.tx.send_blocking(Message::Kiosk(Event::Opened));
    }

    fn hide(&self) {
        let _ = self.tx.send_blocking(Message::Kiosk(Event::Closed));
    }

    /// The follower attached to a log at its end: a kiosk already on screen left its open
    /// marker in the history the follower skipped, so fold the tail to find it.
    pub fn attach(&mut self, path: &Path) {
        let tail = log_tail(path, KIOSK_TAIL_SCAN);
        let mut session = std::mem::take(&mut self.session);
        session.adopt_log_tail(&tail, &self.state, &|| self.show(), &|s: u64,
                                                                      r: &Arc<
            AtomicBool,
        >,
                                                                      g: &Arc<
            AtomicBool,
        >| {
            self.spawn_poller(s, r, g)
        });
        self.session = session;
    }

    /// The same bytes the reward machine reads: the kiosk's lifecycle is independent of the
    /// reward screen's, so it gets its own machine over the same stream.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut session = std::mem::take(&mut self.session);
        session.observe(
            bytes,
            &self.state,
            &|| self.show(),
            &|s: u64, r: &Arc<AtomicBool>, g: &Arc<AtomicBool>| self.spawn_poller(s, r, g),
            Instant::now(),
        );
        self.session = session;
    }

    /// Called on every follower tick: believe a close once its grace window has passed, and end
    /// a visit whose game has gone away without a word in the log.
    pub fn tick(&mut self) {
        let mut session = std::mem::take(&mut self.session);
        session.take_close(&self.state, &|| self.hide(), Instant::now());
        if session.active() && self.presence_checked.elapsed() >= PRESENCE_CHECK {
            self.presence_checked = Instant::now();
            if crate::backend::game_pid().is_none() {
                session.close(&self.state, &|| self.hide(), &|| ());
            }
        }
        self.session = session;
    }

    /// The log the visit was read from is gone (rotated, truncated, or the access level let go
    /// of it): retire the visit and wait for its poller.
    pub fn close(&mut self) {
        let mut session = std::mem::take(&mut self.session);
        session.close(&self.state, &|| self.hide(), &|| ());
        self.session = session;
    }

    /// One visit's poller: the join, the publish and scroll arms, and the live screen.
    fn spawn_poller(
        &self,
        session: u64,
        reanchor: &Arc<AtomicBool>,
        gone: &Arc<AtomicBool>,
    ) -> thread::JoinHandle<()> {
        let chips: ChipsState = Arc::new(Mutex::new(None));
        let candidates = self.sources.candidates();
        let prices = KioskPrices {
            table: CollectionPriceCache::new(&self.sources.dir)
                .load_cached()
                .map(Arc::new),
            live: self.sources.live.clone(),
            missing: spawn_live_fill(self.sources.live.clone(), Arc::clone(gone)),
        };
        let joiner = {
            let backend = self.sources.backend.clone();
            move |epoch: u64, frame: &KioskRead| kiosk_join(&prices, backend.as_ref(), epoch, frame)
        };
        let publish = {
            let state = Arc::clone(&self.state);
            let tx = self.tx.clone();
            let chips = Arc::clone(&chips);
            move |mut view: KioskView| {
                // The capture just matched the game window, so this is where it is now.
                let Some(rect) =
                    reward_ocr::latest_matched_rect().or_else(reward_capture::game_rect)
                else {
                    return;
                };
                view.session = session;
                // The next capture must not see what this view paints: hand the source the
                // published view so it masks the chips (only on the session that owns them).
                // The send happens under the session lock, so a close cannot slip in between
                // the state write and the message that draws it.
                if state.set_if_current(session, view.clone(), || {
                    let _ = tx.send_blocking(Message::Kiosk(Event::View(rect, view.clone())));
                }) {
                    stash_publish(&chips, view);
                }
            }
        };
        let emit_scroll = {
            let state = Arc::clone(&self.state);
            let tx = self.tx.clone();
            let chips = Arc::clone(&chips);
            move |verdict: Option<i32>| {
                track_scroll_delta(&chips, verdict);
                // Gate every side effect at the same session mutex as publication, and carry
                // the identity in the message so the window drops one meant for another visit.
                let _ = state.run_if_current(session, || {
                    let _ = tx.send_blocking(Message::Kiosk(Event::Scroll(session, verdict)));
                });
            }
        };
        log::debug!(
            "[DEBUG-kiosk] poller spawned with {} candidates",
            candidates.len()
        );
        spawn_kiosk_poller_with(
            reanchor,
            gone,
            KioskPollerTiming::live(),
            candidates,
            joiner,
            publish,
            emit_scroll,
            move || ScreenKioskSource::new().with_chips(chips),
        )
    }
}

/// How often the kiosk poller looks, and how long it may run.
///
/// Two rates: 400ms in the steady state (the kiosk stays up while the player browses, and that
/// is fast enough to feel live against basket edits while keeping full OCR passes off the CPU),
/// 60ms while the grid is moving (a capture costs ~25ms through grim, so following a scroll in
/// real time is just polling faster).
#[derive(Clone, Copy, Debug)]
pub struct KioskPollerTiming {
    pub interval: Duration,
    /// The tick while the grid is drifting: cheap strip looks only, streamed to the frontend
    /// as offsets, until a two-look pause says the grid has settled.
    pub motion_interval: Duration,
    pub lifetime: Duration,
}

impl KioskPollerTiming {
    pub const fn live() -> Self {
        Self {
            interval: KIOSK_POLL_INTERVAL,
            motion_interval: KIOSK_MOTION_INTERVAL,
            lifetime: POLLER_LIFETIME,
        }
    }
}

/// One whole poller attempt: what the screen said, per slot.
#[derive(Clone, Default)]
pub struct KioskRead {
    pub cells: Vec<GridCell>,
    pub basket: Vec<BasketRow>,
}

/// The screen behind the kiosk poller, as one method so a test can script it. The same shape
/// made the reward poller testable without playing a fissure.
pub trait KioskFrameSource {
    /// `dy` is the grid's tracked scroll offset in pixels: the label bands are calibrated for
    /// the unscrolled grid, so a read at any other scroll position must look there instead.
    fn read_kiosk(
        &mut self,
        candidates: &[RewardCatalogEntry],
        dy: i32,
    ) -> Result<KioskRead, &'static str>;

    /// Mean luma per row across the grid pane, for the scroll tracker's cheap ticks. Sources
    /// that cannot look cheaply leave this as `Err`, and the poller simply falls back to full
    /// reads at the steady cadence.
    fn strip_profile(&mut self) -> Result<Vec<f32>, &'static str> {
        Err("this source has no strip")
    }
}

/// The live kiosk screen. It owns the same long-lived capture backend as the reward reader, so
/// native Wayland sessions reuse their direct/KWin/portal session instead of renegotiating it on
/// every poll. A settle tick would otherwise pay for two captures back to back (the strip look
/// and the full read), so the last frame is kept briefly and reused when it is younger than one
/// poll interval; anything staler than that is simply captured again.
pub struct ScreenKioskSource {
    capture: reward_capture::GameCapture,
    recent: Option<(Instant, image::DynamicImage)>,
    /// The last view the overlay is drawing right now, shared with the publish arm: its
    /// chips are painted out of every new capture, because monitor-scoped capture rungs
    /// (portal, KWin) frame our own window along with the game.
    chips: ChipsState,
}

/// The chips the overlay currently shows, as the poller published them.
///
/// Source and publish arm share it: publish stores the view it pushed, the source masks
/// its chips out of the next capture. Stale by at most one epoch, which the steering
/// ladder absorbs: a chip that moved mid-scroll is re-masked at the next settle.
/// The overlay's drawn chips as the capture sees them: the last published view, plus where
/// its grid chips sit *right now* in design pixels. Scroll deltas land between publishes, so
/// the drawn position drifts off `view.scroll_dy` until the next settle re-anchors it; the
/// mask must ride the same accumulation or the chips surface in the capture unmasked (this
/// is the self-readback failure class arriving one scroll late).
#[derive(Clone)]
pub struct ChipMask {
    pub view: KioskView,
    /// Live grid-chip offset in design pixels: `view.scroll_dy` at publish, plus every
    /// design-pixel delta emitted since, so the accumulation tracks what the frames
    /// actually contain.
    pub mask_dy: i32,
}

/// Publish arm: a fresh view re-anchors the frontend outright, so the drawn offset restarts
/// at the new epoch's own phase. The mask restarts there too: the frontend draws the chips
/// at anchor plus scroll_dy, so masking at anchor plus zero would miss every chip on a
/// scrolled grid and paint over innocent labels instead.
fn stash_publish(chips: &ChipsState, view: KioskView) {
    if let Ok(mut stash) = chips.lock() {
        let mask_dy = view.scroll_dy;
        *stash = Some(ChipMask { view, mask_dy });
    }
}

/// Scroll arm: streamed deltas ride the chips between publishes, so the mask rides with
/// them. A null verdict fades the chips visually but the pixels were already captured, so
/// the mask stays put either way.
fn track_scroll_delta(chips: &ChipsState, verdict: Option<i32>) {
    if let Some(delta) = verdict
        && let Ok(Some(mask)) = chips.lock().as_deref_mut()
    {
        mask.mask_dy = mask.mask_dy.saturating_add(delta);
    }
}

pub type ChipsState = Arc<std::sync::Mutex<Option<ChipMask>>>;

impl Default for ScreenKioskSource {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenKioskSource {
    pub fn new() -> Self {
        Self {
            capture: reward_capture::GameCapture::new(),
            recent: None,
            chips: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Share the poller's chip state with this source.
    pub fn with_chips(mut self, chips: ChipsState) -> Self {
        self.chips = chips;
        self
    }

    fn mask_chips(&self, frame: &mut image::DynamicImage) {
        if let Ok(Some(mask)) = self.chips.lock().as_deref() {
            kiosk_view::mask_published_chips(frame, &mask.view, mask.mask_dy);
        }
    }

    fn capture_frame(&mut self) -> Result<(image::DynamicImage, Vec<f32>), &'static str> {
        let mut candidates = self.capture.capture_candidates()?;
        for candidate in &mut candidates {
            self.mask_chips(&mut candidate.image);
        }
        let (selected, profile) = select_kiosk_strip(candidates)?;
        let frame = selected.image;
        self.recent = Some((Instant::now(), frame.clone()));
        Ok((frame, profile))
    }
}

fn kiosk_strip(frame: &image::DynamicImage) -> (Vec<f32>, u32) {
    let (x, y, w, h) = kiosk_geometry::grid_strip(frame.width(), frame.height());
    (kiosk_scroll::row_profiles(frame, x, y, w, h), y)
}

fn select_kiosk_strip(
    candidates: Vec<reward_capture::CapturedFrame>,
) -> Result<(reward_capture::CapturedFrame, Vec<f32>), &'static str> {
    candidates
        .into_iter()
        .find_map(|candidate| {
            let (profile, strip_top) = kiosk_strip(&candidate.image);
            let at = kiosk_geometry::label_anchors(profile.len());
            kiosk_scroll::label_offset(&profile, strip_top as i32, at.first_top, at.pitch, at.band)
                .map(|_| {
                    reward_ocr::publish_latest_matched_rect(candidate.rect);
                    (candidate, profile)
                })
        })
        .ok_or("the kiosk is not visible on any captured monitor")
}

impl KioskFrameSource for ScreenKioskSource {
    fn read_kiosk(
        &mut self,
        candidates: &[RewardCatalogEntry],
        dy: i32,
    ) -> Result<KioskRead, &'static str> {
        let frame = match &self.recent {
            Some((at, frame)) if at.elapsed() < KIOSK_POLL_INTERVAL => frame.clone(),
            _ => self.capture_frame()?.0,
        };
        self.recent = None;
        Ok(KioskRead {
            cells: kiosk_ocr::read_grid(&frame, candidates, dy),
            basket: kiosk_ocr::read_basket(&frame, candidates),
        })
    }

    fn strip_profile(&mut self) -> Result<Vec<f32>, &'static str> {
        let (_, profile) = self.capture_frame()?;
        Ok(profile)
    }
}

/// The match score that separates a true read from a lookalike. Clean reads score well
/// clear of lookalikes, and the floor sits in that gap at 0.85.
const KIOSK_CONFIDENT_SCORE: f32 = 0.85;
///
/// How far the fine ladder walks: two eighth-pitch rungs to either side of the coarse
/// winner. One rung covers the polluted pane's tie-run drag, and two keeps a margin
/// for a drag ~2x that strong.
const KIOSK_FINE_LADDER_RUNGS: i32 = 2;

/// Confident cells a read holds: matches at or above [`KIOSK_CONFIDENT_SCORE`]. A failed
/// read has none. This is the recovery referee: sparse-but-true panes read weak in
/// count yet high in score, misphased panes the reverse.
fn confident_cells(read: &Result<KioskRead, &'static str>) -> usize {
    match read {
        Ok(frame) => confident_frame_cells(frame),
        Err(_) => 0,
    }
}

/// Confident cells in one frame. Split out so probes can be judged without wrapping
/// the frame in a `Result` first.
fn confident_frame_cells(frame: &KioskRead) -> usize {
    frame
        .cells
        .iter()
        .filter(|cell| cell.score >= KIOSK_CONFIDENT_SCORE)
        .count()
}

/// How many consecutive still looks before the screen counts as settled and the read runs. One
/// still look can be a flick's mid-detent hitch; two is a scroll that has actually stopped.
const KIOSK_SETTLE_LOOKS: u32 = 2;
/// How many consecutive unmeasurable-but-present looks the poller waits before reading anyway.
/// In-place animation (hover-card renders, dialog pulses) defeats frame-to-frame correlation
/// without moving the grid a pixel; the locator still names the bands, so a read after this
/// many looks publishes anchored on the locator alone instead of never publishing at all.
const KIOSK_UNMEASURED_READ_LOOKS: u32 = 3;

/// The kiosk poller's body, with the screen and the join as parameters.
///
/// This loop does not decide whether the kiosk is open. EE.log does, on both edges, and it
/// says so ~50ms after the fact (see `kiosk_log`). That separation is the whole design: for a
/// while presence was inferred from the reader's own failures, and every hiccup that made a
/// frame unreadable (a scroll the tracker could not measure, a locator that found no label
/// band, a capture that came back torn) read as "the player left" and tore the overlay down
/// mid-session. Here an unreadable look costs nothing but that look: the last good view stays
/// up, and the next tick tries again.
///
/// So the loop only ever answers "is the grid moving, and if it has stopped, what does it
/// say". `emit_scroll` streams the tracker's frame-to-frame verdicts to the frontend:
/// `Some(delta)` is how far the grid moved since the previous look (the chips accumulate it),
/// `None` fades them until the next settled read re-anchors absolutely.
// The parameters are one dependency set (flags, timing, candidates) plus one hook each for the
// three things the loop does (join, publish, scroll); bundling them would hide that shape.
#[allow(clippy::too_many_arguments)]
pub fn spawn_kiosk_poller_with<S, J, P, E>(
    reanchor: &Arc<std::sync::atomic::AtomicBool>,
    gone: &Arc<std::sync::atomic::AtomicBool>,
    timing: KioskPollerTiming,
    candidates: Arc<Vec<RewardCatalogEntry>>,
    joiner: J,
    publish: P,
    emit_scroll: E,
    make_source: impl FnOnce() -> S + Send + 'static,
) -> std::thread::JoinHandle<()>
where
    S: KioskFrameSource + Send + 'static,
    J: Fn(u64, &KioskRead) -> KioskView + Send + 'static,
    P: Fn(KioskView) + Send + 'static,
    E: Fn(Option<i32>) + Send + 'static,
{
    let reanchor = Arc::clone(reanchor);
    let gone = Arc::clone(gone);
    std::thread::spawn(move || {
        let mut source = make_source();
        let mut epoch = 0_u64;
        let mut last_strip: Option<Vec<f32>> = None;
        let mut static_looks = 0_u32;
        let mut unmeasured_looks: u32 = 0;
        // Basket quantities flicker frame to frame on static content: a quantity above 1
        // is only adopted after two consecutive identical reads of the same basket slot
        // and name, otherwise the row publishes as 1. Keyed, so a reshuffled basket
        // restarts its own streaks without clearing anyone else's.
        let mut quantity_streaks: BTreeMap<(usize, String), (u32, u8)> = BTreeMap::new();
        // Per-look verdict counters: the branches below are otherwise silent, so the
        // counters flush on publish. The heartbeat logs one bounded debug line per 15 s
        // so a visit that never settles still leaves motion-vs-blindness visible.
        let mut looks_motion = 0u64;
        let mut looks_blind = 0u64;
        let mut looks_unmeasured = 0u64;
        let mut looks_still = 0u64;
        let mut looks_reads = 0u64;
        let mut last_heartbeat = Instant::now();
        let mut last_blind_reason: Option<&'static str> = None;
        let mut last_located_dy: Option<i32> = None;
        let mut last_publish: Option<Instant> = None;
        // The last settle's proven correction to the located phase: content-proven, so it
        // rides the next settle directly instead of paying the ladder again. Retired the
        // moment it stops reading text.
        let mut phase_correction: i32 = 0;
        // Set when an unmeasured run falls through to a locator-anchored read, cleared at the
        // read so the normal two-look settle gate resumes afterwards.
        let mut unmeasured_fell_through = false;

        let deadline = Instant::now() + timing.lifetime;
        // The top anchor is the LOCATOR's on purpose: deriving it from the OCR crop's rect
        // coupled the two, and growing the crop to catch three-line labels dragged the locator's
        // keying 22 rows down the screen with it.
        while Instant::now() < deadline {
            // The log said the screen went away (or the game did): stop looking at it.
            if gone.load(Ordering::Acquire) {
                break;
            }
            if last_heartbeat.elapsed() >= Duration::from_secs(15) {
                last_heartbeat = Instant::now();
                let since_publish = last_publish.map_or(-1, |at| at.elapsed().as_secs() as i64);
                log::debug!(
                    "[DEBUG-kiosk] heartbeat epoch={epoch} looks=still:{looks_still}/motion:{looks_motion}/blind:{looks_blind}/unmeasured:{looks_unmeasured}/reads:{looks_reads} located={} last_publish={}s ago",
                    last_located_dy.map_or("none".to_owned(), |dy| dy.to_string()),
                    since_publish
                );
            }
            // A re-anchor request (open, filter change, basket edit) advances the epoch so the
            // frontend drops whatever it is showing.
            if reanchor.swap(false, Ordering::AcqRel) {
                epoch += 1;
            }
            // The cheap look first. Motion is frame to frame: only pixels that actually moved
            // between two looks count, so a still screen is still at ANY offset from anything.
            // (An anchor-relative "moved" verdict on a still screen once blocked every read
            // for a minute, the undead session of 2026-08-23.)
            let current_strip = source.strip_profile();
            let reading = current_strip.as_ref().ok();
            let strip_error = current_strip.as_ref().err().copied();
            let frame_delta = match (&last_strip, reading) {
                (Some(prev), Some(current)) => kiosk_scroll::estimate_dy(
                    prev,
                    current,
                    kiosk_scroll::FRAME_DELTA_MAX,
                    kiosk_scroll::MIN_PEAK_RATIO,
                ),
                // The first readable look establishes the baseline and counts as still. No
                // previous frame exists yet, so there is no failed measurement to fade over.
                (None, Some(_)) => Some(0),
                (_, None) => None,
            };
            last_strip = reading.cloned();
            let frame_delta = match frame_delta {
                Some(delta) => delta,
                // Unmeasurable but the strip itself read: the pane is there and the
                // locator below can still name its bands. What failed is only the
                // frame-to-frame correlation, which in-place animation (a hover
                // card's render, a dialog's pulse) breaks without moving the grid.
                // Treating that as blindness faded the chips through any animated
                // but still pane, so the overlay only ever appeared in rare truly
                // static moments. Count these looks separately instead: a short run
                // still reads, because the read re-anchors through the locator, so
                // in-place animation cannot misalign its crops. A strip that did not
                // even read is real blindness (a cinematic over the pane, the kiosk
                // gone) and keeps the fade verdict.
                None if reading.is_some() => {
                    unmeasured_looks = unmeasured_looks.saturating_add(1);
                    looks_unmeasured += 1;
                    if unmeasured_looks < KIOSK_UNMEASURED_READ_LOOKS {
                        emit_scroll(None);
                        std::thread::sleep(timing.motion_interval);
                        continue;
                    }
                    // Fall through to the locator read with no measured delta: the crop
                    // placement comes from the locator alone, and the emitted null keeps
                    // the frontend from treating this publish as a measured stillness.
                    // The look was already counted on entry above.
                    emit_scroll(None);
                    unmeasured_fell_through = true;
                    0
                }
                None => {
                    unmeasured_looks = 0;
                    looks_blind += 1;
                    static_looks = 0;
                    // The blinding reason is otherwise silent, and a stuck capture path
                    // looks identical to an empty room from the outside. Log the reason
                    // when it changes (plus the first of a streak); the heartbeat below
                    // carries the volume.
                    if strip_error != last_blind_reason {
                        last_blind_reason = strip_error;
                        log::debug!(
                            "[DEBUG-kiosk] strip blind: {}",
                            strip_error.unwrap_or("unknown capture failure")
                        );
                    }
                    emit_scroll(None);
                    std::thread::sleep(timing.motion_interval);
                    continue;
                }
            };
            unmeasured_looks = 0;
            if frame_delta.abs() > 1 {
                // Stream the frame's movement; the frontend accumulates the deltas. Deltas
                // need no anchor and no range, so the chips follow a scroll of any length.
                // The value arrives in strip pixels and crosses IPC as design pixels: the
                // overlay multiplies it by 100vh/1080 (see kiosk_scroll::to_design_px).
                looks_motion += 1;
                emit_scroll(Some(kiosk_scroll::to_design_px(
                    frame_delta,
                    reading.map_or(0, |strip| strip.len()),
                )));
                static_looks = 0;
                std::thread::sleep(timing.motion_interval);
                continue;
            }
            // Two readable, agreeing looks mean settled. The settled read locates itself: the
            // grid's own label rows name the offset at any scroll position, so the crops land on
            // the text instead of the gaps. An unmeasured run that fell through above bypasses
            // the two-look gate for this one read; the locator gates it on its own.
            let read_now = unmeasured_fell_through;
            unmeasured_fell_through = false;
            if !read_now {
                static_looks = static_looks.saturating_add(1);
                if static_looks < KIOSK_SETTLE_LOOKS {
                    looks_still += 1;
                    std::thread::sleep(timing.motion_interval);
                    continue;
                }
            }
            looks_still += 1;
            looks_reads += 1;
            static_looks = 0;
            let strip_rows = reading.map_or(0, |strip| strip.len());
            let located = reading.and_then(|strip| {
                let at = kiosk_geometry::label_anchors(strip.len());
                kiosk_scroll::label_offset(strip, at.strip_top, at.first_top, at.pitch, at.band)
                    .map(|located| (located.dy, at.pitch, located.bands))
            });
            last_located_dy = located.as_ref().map(|located| located.0);
            let Some((dy, pitch, bands_present)) = located else {
                // No label band anywhere in the pane: an animation frame, a capture that came
                // back torn, or a grid the player has filtered down to nothing. None of those
                // is a closed kiosk, and none of them is worth publishing over a good view.
                log::debug!("[DEBUG-kiosk] no labels located: skipping this look");
                std::thread::sleep(timing.interval);
                continue;
            };
            // The fold answers a phase, and a live pane can make that answer wrong in two
            // different ways. A sparse pane (few populated rows after sales, a hover card
            // swallowing bands) can resolve the fold's tied run a whole pitch off: every
            // crop then lands between label bands. A polluted pane skews the tie-run
            // midpoint by a fraction of a pitch: the open hover card's bright title votes
            // in the fold. Both end with the published page reading the gaps: nothing at
            // all, or lookalikes whose chips then sit half a band off their cards.
            //
            // Content is the referee the fold cannot be, but the referee needs to know
            // how much text to expect, since the fold already counted it. So recovery fires
            // while confident cells lag rendered bands (capped at two, so a nearly-right
            // page with one occluded row does not churn): conviction, not cell count,
            // tells a sparse-but-true page from a misphased one.
            //
            // Recovery then asks in two tiers: whole pitches for the which-band error,
            // then an eighth-pitch ladder around the tier-one winner for the midpoint
            // drag. Every tier adopts by (confidence, cells): a confident read always
            // beats lookalikes, and among lookalikes the widest read stands, as before.
            // The ladder stops at the first rung that reads every rendered band: that
            // rung is on the text, further rungs only re-read it shifted. A correction
            // that proved itself rides the next settle directly, and one that stopped
            // reading is retired in place.
            let fullness = bands_present.min(2);
            let mut read_dy = dy + phase_correction;
            let mut read = source.read_kiosk(&candidates, read_dy);
            let mut read_confidence = confident_cells(&read);
            if phase_correction != 0 && read_confidence < fullness {
                phase_correction = 0;
                read = source.read_kiosk(&candidates, dy);
                read_dy = dy;
                read_confidence = confident_cells(&read);
            }
            // Best read so far, ordered by conviction first: (confident cells, all cells).
            let mut best = (
                read_confidence,
                read.as_ref().map_or(0, |frame| frame.cells.len()),
            );
            if read.is_ok() && read_confidence < fullness {
                for shifted in [read_dy - pitch, read_dy + pitch] {
                    match source.read_kiosk(&candidates, shifted) {
                        Ok(frame) => {
                            let probe = (confident_frame_cells(&frame), frame.cells.len());
                            if probe > best {
                                best = probe;
                                read = Ok(frame);
                                read_dy = shifted;
                            }
                        }
                        Err(_) => break,
                    }
                }
                read_confidence = confident_cells(&read);
                if read_confidence < fullness {
                    // Half-pitch probes: on a dim frame the fold can key the card-art
                    // comb as loudly as the label comb, because text and art sit half a pitch
                    // apart, and no other tier can reach that.
                    for shifted in [read_dy - pitch / 2, read_dy + pitch / 2] {
                        match source.read_kiosk(&candidates, shifted) {
                            Ok(frame) => {
                                let probe = (confident_frame_cells(&frame), frame.cells.len());
                                if probe > best {
                                    best = probe;
                                    read = Ok(frame);
                                    read_dy = shifted;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
                read_confidence = confident_cells(&read);
                if read_confidence < fullness {
                    // The winner still sits on the fold's midpoint; the text is within a
                    // couple of eighth-pitch rungs of it. The ladder's centre is fixed so
                    // a weak-but-wider probe cannot drag the probes off the pitch family.
                    let anchor = read_dy;
                    let step = (pitch / 8).max(1);
                    'fine: for rung in 1..=KIOSK_FINE_LADDER_RUNGS {
                        for side in [-1_i32, 1] {
                            let shifted = anchor + side * rung * step;
                            match source.read_kiosk(&candidates, shifted) {
                                Ok(frame) => {
                                    let probe_confidence = confident_frame_cells(&frame);
                                    if probe_confidence >= fullness {
                                        read = Ok(frame);
                                        read_dy = shifted;
                                        read_confidence = probe_confidence;
                                        break 'fine;
                                    }
                                    if (probe_confidence, frame.cells.len()) > best {
                                        best = (probe_confidence, frame.cells.len());
                                        read = Ok(frame);
                                        read_dy = shifted;
                                    }
                                }
                                Err(_) => break 'fine,
                            }
                        }
                    }
                }
                if read_confidence > 0 {
                    phase_correction = read_dy - dy;
                }
            }
            let dy = read_dy;
            let final_confidence = confident_cells(&read);
            match read {
                Ok(mut frame) => {
                    // A read costs the better part of a second of OCR. A close that landed
                    // while it ran means this frame describes a screen that is already gone,
                    // and publishing it would refill the state the teardown just cleared.
                    if gone.load(Ordering::Acquire) {
                        break;
                    }
                    // Basket quantities flicker frame to frame on static content: tesseract
                    // alternates phantom digit strings ("720", "8040") that parse cleanly
                    // and multiply straight into the total. A quantity above 1 is only
                    // trusted after two consecutive identical reads of the same slot and
                    // name; anything else publishes as 1. Rows showing x1 adopt immediately,
                    // so the common case never lags a settle.
                    for row in &mut frame.basket {
                        let key = (row.index, row.name.clone());
                        let seen = quantity_streaks.get(&key).copied().unwrap_or((1, 0));
                        if seen.0 == row.quantity {
                            let streak = seen.1.saturating_add(1);
                            quantity_streaks.insert(key, (row.quantity, streak));
                            if row.quantity != 1 && streak < 2 {
                                row.quantity = 1;
                            }
                        } else {
                            quantity_streaks.insert(key, (row.quantity, 1));
                            if row.quantity != 1 {
                                row.quantity = 1;
                            }
                        }
                    }
                    // Without conviction the grid stays empty, which is the truthful state.
                    if final_confidence == 0 && !frame.cells.is_empty() {
                        log::debug!(
                            "[DEBUG-kiosk] grid page suppressed on {} weak cells dy={dy} (basket kept)",
                            frame.cells.len()
                        );
                        frame.cells.clear();
                    } else if final_confidence < fullness {
                        // A mixed page reads true cells among lookalikes. Publishing the
                        // lookalikes prices the wrong items, worse than no chips, so only
                        // conviction rides a suspect page.
                        let before = frame.cells.len();
                        frame
                            .cells
                            .retain(|cell| cell.score >= KIOSK_CONFIDENT_SCORE);
                        if frame.cells.len() != before {
                            log::debug!(
                                "[DEBUG-kiosk] grid page stripped to {} confident cells dy={dy} (basket kept)",
                                frame.cells.len()
                            );
                        }
                    }
                    let mut view = joiner(epoch, &frame);
                    // The frontend styles this offset against 100vh/1080, so it must cross
                    // IPC in design pixels via `to_design_px`; `dy` was measured in strip
                    // (capture) pixels, and the raw value overshoots on taller captures.
                    view.scroll_dy = kiosk_scroll::to_design_px(dy, strip_rows);
                    let cell_detail: Vec<String> = frame
                        .cells
                        .iter()
                        .map(|cell| format!("{}:{:.2}", cell.name, cell.score))
                        .collect();
                    let basket_detail: Vec<String> = frame
                        .basket
                        .iter()
                        .map(|row| format!("{} x{}", row.name, row.quantity))
                        .collect();
                    log::debug!(
                        "[DEBUG-kiosk] publish epoch={epoch} cells={} confident={final_confidence} basket={} total={} dy={dy} correction={phase_correction} looks=still:{looks_still}/motion:{looks_motion}/blind:{looks_blind}/unmeasured:{looks_unmeasured}/reads:{looks_reads}",
                        view.cells.len(),
                        view.basket.len(),
                        view.total_plat
                    );
                    log::debug!(
                        "[DEBUG-kiosk] publish detail cells=[{}] basket=[{}]",
                        cell_detail.join(", "),
                        basket_detail.join(", ")
                    );
                    looks_motion = 0;
                    looks_blind = 0;
                    looks_unmeasured = 0;
                    looks_still = 0;
                    looks_reads = 0;
                    last_publish = Some(Instant::now());
                    publish(view);
                }
                Err(reason) => log::warn!("[DEBUG-kiosk] read failed: {reason}"),
            }
            std::thread::sleep(timing.interval);
        }
        log::debug!(
            "[DEBUG-kiosk] poller exit epoch={epoch} looks=still:{looks_still}/motion:{looks_motion}/blind:{looks_blind}/unmeasured:{looks_unmeasured}/reads:{looks_reads}",
        );
    })
}
