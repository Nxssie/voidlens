use crate::backend::Shared;
use crate::{
    catalog::{self, Catalog},
    kiosk,
    overlay_window::WindowRect,
    reward_capture, reward_locale,
    reward_log::{RewardLogEvent as Event, RewardLogMachine},
    reward_ocr,
    reward_set::{self, SetSlot},
    reward_source::{CardCandidates, VisualRewardSource},
    store,
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};
use warframe_acquisition::{
    CollectionPriceCache, LocalizedNames, MARKET_MIN_GAP, MarketPriceSource, PriceLookup,
    RequestPacer, RewardCatalogEntry, WarframeMarketHttp,
};
use warframe_domain::MasteryMark;

#[derive(Clone, Debug)]
pub struct Card {
    pub name: String,
    pub ducats: u32,
    pub price: Option<u32>,
    pub live: bool,
    /// The OCR match score, 0 to 1. Below `UNCERTAIN` the overlay crowns nothing on this card.
    pub confidence: f32,
    /// Copies in the local collection, or `None` when the collection could not be read.
    pub owned: Option<u32>,
    pub set: Vec<SetSlot>,
    /// What the synced collection says about the item this reward builds.
    pub mastery: Option<MasteryMark>,
}
/// What the log follower is doing while it has nothing to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idle {
    /// The collection starts here before the follower reports.
    Standby,
    ReaderOff,
    WaitingLog,
    ListeningLog,
}

impl Idle {
    pub fn text(self) -> &'static str {
        match self {
            Self::Standby => tr!("Lector en espera", "Reader on standby"),
            Self::ReaderOff => tr!(
                "Lector apagado · acceso Companion",
                "Reader off · Companion access"
            ),
            Self::WaitingLog => tr!("Esperando EE.log", "Waiting for EE.log"),
            Self::ListeningLog => tr!("Escuchando EE.log", "Listening to EE.log"),
        }
    }
}

/// What the reward reader is doing, structured so the window draws it in the active language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusKind {
    CatalogOffline,
    PreparingDemo,
    ReadingRewards,
    UnreliableRead,
    CardsNotAllRead,
    GameWindowNotFound,
    RealSelectionInProgress,
    LoadingCatalog,
    MissingTestNames,
    InvalidTestCapture,
    /// A reason written by the OCR layer, drawn as it comes.
    External(String),
}

impl StatusKind {
    pub fn text(&self) -> String {
        match self {
            Self::CatalogOffline => tr!(
                "Catálogo sin conexión · reintentando",
                "Catalog offline · retrying"
            )
            .to_owned(),
            Self::PreparingDemo => tr!("Preparando demo…", "Preparing demo…").to_owned(),
            Self::ReadingRewards => tr!("Leyendo recompensas…", "Reading rewards…").to_owned(),
            Self::UnreliableRead => tr!("Sin lectura fiable", "No reliable read").to_owned(),
            Self::CardsNotAllRead => tr!(
                "No se pudieron leer todas las tarjetas",
                "Could not read every card"
            )
            .to_owned(),
            Self::GameWindowNotFound => tr!(
                "No se localizó la ventana del juego",
                "Game window not found"
            )
            .to_owned(),
            Self::RealSelectionInProgress => tr!(
                "Selección real en curso · prueba omitida",
                "Live selection in progress · demo skipped"
            )
            .to_owned(),
            Self::LoadingCatalog => tr!("Cargando catálogo…", "Loading catalog…").to_owned(),
            Self::MissingTestNames => {
                tr!("Faltan nombres de prueba", "Missing test names").to_owned()
            }
            Self::InvalidTestCapture => {
                tr!("Captura de prueba inválida", "Invalid test capture").to_owned()
            }
            Self::External(reason) => reason.clone(),
        }
    }
}

pub enum Message {
    Idle(Idle),
    /// Text for a plain-status consumer (the CLI replay check); the window uses `Activity`.
    Status(String),
    /// The same status as `Status`, structured so the window redraws it on a language change.
    Activity(StatusKind),
    Show(u64, WindowRect, Vec<Card>, bool),
    Hide(u64),
    /// The Ducat Kiosk overlay, driven by the same log follower.
    Kiosk(kiosk::Event),
    /// A mission started loading.
    Mission(crate::mission::Mission),
    /// A node was picked on the star chart, or the pick was cancelled.
    Selection(crate::mission::Selection),
    /// The relics loaded into the mission so far, one per squad member who brought one.
    SquadRelics(Vec<String>),
    /// The server has booked a finished mission's rewards: the inventory is worth reading again.
    MissionBooked,
}
pub type Sender = async_channel::Sender<Message>;

/// The overlay sits below the card row, and the UI retires a demo by itself after this long. The
/// watcher uses the same deadline so a demo read cannot publish after the UI has hidden it, and it
/// schedules a generation-scoped `Hide` for the same instant.
const DEMO_TTL: Duration = Duration::from_secs(9);
/// Stop accepting results before the UI timeout, even if the close line never arrives.
const REWARD_TTL: Duration = Duration::from_secs(9);
const CATALOG_RETRY: Duration = Duration::from_secs(30);
const JOB_POLL: Duration = Duration::from_millis(150);
const READ_RETRY: Duration = Duration::from_millis(220);
/// OCR attempts per screen. The screen's deadline is the real bound; this only caps a runaway.
const MAX_READS: usize = 20;
/// The most relics a fissure squad can bring.
const SQUAD: usize = 4;
const LOG_POLL: Duration = Duration::from_millis(100);
const MAX_CARRY: usize = 64 * 1024;
const TIMER_MARKER: &str = "ProjectionsCountdown.lua: Initialize timer";
const BOOKED_MARKER: &str = "EndOfMatch.lua: DbUpdateComplete";

/// The four genuine cards from the Spanish capture in `app/src-tauri/tests/fixtures`, under the
/// warframe.market names the catalogue and the overlay use. The demo reads that screen with these
/// as its pool, so the demo exercises the same matcher a real Spanish client goes through.
const DEMO_PIECES: [&str; 4] = [
    "Quassus Prime Handle",
    "Sarofang Prime Handle",
    "Nagantaka Prime Barrel",
    "Alternox Prime Receiver",
];

fn status(tx: &Sender, kind: StatusKind) {
    let text = kind.text();
    let _ = tx.send_blocking(Message::Status(text));
    let _ = tx.send_blocking(Message::Activity(kind));
}

fn log_path() -> PathBuf {
    crate::ee_log::resolved().0
}

struct Job {
    id: u64,
    paths: Vec<String>,
    /// Cards on screen, 0 while unknown. A read starts as the screen opens, before the lines that
    /// count the cards, so the follower fills this in for the read already under way.
    expected: Arc<AtomicUsize>,
    started: Instant,
}

impl Job {
    fn expected(&self) -> usize {
        self.expected.load(Ordering::SeqCst)
    }
}

fn current(job: &Job, generation: &AtomicU64, ttl: Duration) -> bool {
    generation.load(Ordering::SeqCst) == job.id && job.started.elapsed() < ttl
}

/// Publish a frame only while its job still owns the generation. The second check closes the
/// window between the first check and the channel send: a `Closed` that lands while the send is
/// blocked turns the just-sent frame into a `Hide` for the same generation. `Hide` is scoped to
/// the generation it names, so this can never retract a newer overlay.
fn publish(
    tx: &Sender,
    generation: &AtomicU64,
    job: &Job,
    ttl: Duration,
    rect: WindowRect,
    cards: &[Card],
    demo: bool,
) -> bool {
    if !current(job, generation, ttl) {
        return false;
    }
    if tx
        .send_blocking(Message::Show(job.id, rect, cards.to_vec(), demo))
        .is_err()
    {
        return false;
    }
    if !current(job, generation, ttl) {
        let _ = tx.send_blocking(Message::Hide(job.id));
        return false;
    }
    true
}

// Odd generations are reserved from RewardWindowOpened through Closed.
// Claim an even generation atomically so a demo cannot invalidate a live selection.
fn demo_job(generation: &AtomicU64) -> Option<Job> {
    let previous = generation
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |id| {
            (id % 2 == 0).then_some(id.wrapping_add(2))
        })
        .ok()?;
    Some(Job {
        id: previous.wrapping_add(2),
        paths: vec![],
        expected: Arc::new(AtomicUsize::new(DEMO_PIECES.len())),
        started: Instant::now(),
    })
}

fn demo_hide(generation: &AtomicU64, id: u64) -> Option<Message> {
    (generation.load(Ordering::SeqCst) == id).then_some(Message::Hide(id))
}

fn schedule_demo_hide(tx: Sender, generation: Arc<AtomicU64>, id: u64) {
    let _ = thread::Builder::new()
        .name("demo-hide".into())
        .spawn(move || {
            thread::sleep(DEMO_TTL);
            if let Some(message) = demo_hide(&generation, id) {
                let _ = tx.send_blocking(message);
            }
        });
}

#[derive(Default)]
struct Tail {
    machine: RewardLogMachine,
    paths: Vec<String>,
    issued: bool,
    /// Bytes after the last newline. The timer fallback needs whole lines even when a read ends
    /// in the middle of one, which is what the per-chunk byte search used to miss.
    carry: Vec<u8>,
    /// Relics loaded since the last mission load.
    squad: Vec<String>,
    /// The card count of the read in flight, shared with its job.
    expected: Arc<AtomicUsize>,
}

impl Tail {
    fn feed(
        &mut self,
        bytes: &[u8],
        generation: &AtomicU64,
        tx: &Sender,
        jobs: &mpsc::Sender<Job>,
    ) {
        self.carry.extend_from_slice(bytes);
        let complete = self
            .carry
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        if complete == 0 {
            if self.carry.len() > MAX_CARRY {
                self.carry.clear();
            }
            return;
        }
        let lines = self.carry.drain(..complete).collect::<Vec<_>>();
        for line in String::from_utf8_lossy(&lines).lines() {
            if let Some(mission) = crate::mission::parse_load(line) {
                self.squad.clear();
                let _ = tx.send_blocking(Message::Mission(mission));
            }
            // Every squad member's relic loads once, so two players with the same relic load it
            // twice: each line is a draw. A squad has four at most.
            if let Some(path) = crate::relic_plan::loaded_projection(line)
                && self.squad.len() < SQUAD
            {
                self.squad.push(path.to_owned());
                let _ = tx.send_blocking(Message::SquadRelics(self.squad.clone()));
            }
            if line.contains(BOOKED_MARKER) {
                let _ = tx.send_blocking(Message::MissionBooked);
            }
            if let Some(selection) = crate::mission::parse_selection(line) {
                let _ = tx.send_blocking(Message::Selection(selection));
            }
            let mut opened = false;
            for event in self.machine.observe_line(line) {
                opened |= matches!(event, Event::RewardWindowOpened);
                self.observe(event, generation, tx, jobs);
            }
            // The game writes EE.log in 4 KiB blocks, and the few lines after the timer can sit in
            // its buffer until the screen closes. The open line is followed by a burst of loading
            // chatter, so it arrives at once: read from there, after its relic baseline.
            if opened {
                self.submit(0, generation, jobs);
            }
            // Some clients omit the per-card log lines. The OCR matcher checks the layout itself,
            // so the timer line alone is enough to start a read.
            if line.contains(TIMER_MARKER) && self.machine.reward_window_open() {
                self.submit(0, generation, jobs);
            }
        }
    }

    fn observe(
        &mut self,
        event: Event,
        generation: &AtomicU64,
        tx: &Sender,
        jobs: &mpsc::Sender<Job>,
    ) {
        match event {
            Event::BaselineRequested { relic_paths } => self.paths = relic_paths,
            Event::RewardWindowOpened => {
                // A new screen retires whatever the previous one left on display, including a
                // demo, without letting its pending read publish again.
                self.issued = false;
                let old = generation.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send_blocking(Message::Hide(old));
            }
            Event::ResponsesComplete { responders, .. } if responders.len() > 1 => {
                let _ = self.expected.compare_exchange(
                    0,
                    responders.len(),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
            }
            Event::ChoicesReady {
                expected_choices, ..
            } => {
                if self.issued {
                    self.expected.store(expected_choices, Ordering::SeqCst);
                } else {
                    self.submit(expected_choices, generation, jobs);
                }
            }
            Event::Closed => {
                // The close is authoritative even when no timer line ever arrived: cancel the
                // pending read and hide what this generation was showing.
                let old = generation.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send_blocking(Message::Hide(old));
                self.paths.clear();
                self.issued = false;
            }
            _ => {}
        }
    }

    fn submit(&mut self, expected: usize, generation: &AtomicU64, jobs: &mpsc::Sender<Job>) {
        if self.issued {
            return;
        }
        self.issued = true;
        log::info!("recompensas: pantalla detectada en el log ({expected} tarjetas esperadas)");
        self.expected = Arc::new(AtomicUsize::new(expected));
        let _ = jobs.send(Job {
            id: generation.load(Ordering::SeqCst),
            paths: self.paths.clone(),
            expected: self.expected.clone(),
            started: Instant::now(),
        });
    }
}

#[derive(Clone, Copy)]
struct LogIdentity {
    dev: u64,
    ino: u64,
    created: Option<u64>,
}

impl LogIdentity {
    fn of(metadata: &fs::Metadata) -> Self {
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            created: metadata
                .created()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|since| since.as_secs()),
        }
    }
}

/// Whether the followed path is no longer the file this reader opened, or has been truncated.
/// Both mean the old byte offset has no meaning: reopen at the end instead of replaying from zero,
/// which is what would repeat an old mission's rewards.
fn log_changed(identity: LogIdentity, current: &fs::Metadata, offset: u64) -> bool {
    let now = LogIdentity::of(current);
    now.dev != identity.dev
        || now.ino != identity.ino
        || now.created != identity.created
        || current.len() < offset
}

struct LogFile {
    file: File,
    identity: LogIdentity,
    offset: u64,
}

impl LogFile {
    /// Attach at the end: the log may hold hours of earlier missions and none of it is this
    /// session's. A missing path is the caller's wait state, not an error to report here.
    fn open(path: &Path) -> std::io::Result<Self> {
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        let offset = file.seek(SeekFrom::End(0))?;
        Ok(Self {
            file,
            identity: LogIdentity::of(&metadata),
            offset,
        })
    }

    fn changed(&self, path: &Path) -> bool {
        fs::metadata(path).map_or(true, |metadata| {
            log_changed(self.identity, &metadata, self.offset)
        })
    }

    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.file.read(buffer)?;
        self.offset += read as u64;
        Ok(read)
    }
}

fn follow(
    tx: Sender,
    generation: Arc<AtomicU64>,
    jobs: mpsc::Sender<Job>,
    watching: Arc<AtomicBool>,
    kiosk: kiosk::Sources,
) {
    let path = log_path();
    let mut kiosk = kiosk::Feed::new(tx.clone(), kiosk);
    let mut waiting = false;
    let mut off = false;
    while !tx.is_closed() {
        // Below Overlay access nothing reads the game's log, not even to wait for it.
        if !watching.load(Ordering::SeqCst) {
            if !off {
                let _ = tx.send_blocking(Message::Idle(Idle::ReaderOff));
                off = true;
                waiting = false;
            }
            thread::sleep(Duration::from_secs(1));
            continue;
        }
        off = false;
        let mut log = match LogFile::open(&path) {
            Ok(log) => log,
            Err(_) => {
                if !waiting {
                    let _ = tx.send_blocking(Message::Idle(Idle::WaitingLog));
                    waiting = true;
                }
                thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        waiting = false;
        reward_locale::prepare(&path);
        kiosk.attach(&path);
        let mut tail = Tail::default();
        let mut buffer = [0; 65536];
        let _ = tx.send_blocking(Message::Idle(Idle::ListeningLog));
        while !tx.is_closed() {
            if log.changed(&path) || !watching.load(Ordering::SeqCst) {
                break;
            }
            match log.read(&mut buffer) {
                Ok(0) => {
                    kiosk.tick();
                    thread::sleep(LOG_POLL);
                }
                Ok(read) => {
                    tail.feed(&buffer[..read], &generation, &tx, &jobs);
                    kiosk.feed(&buffer[..read]);
                    kiosk.tick();
                }
                Err(_) => break,
            }
        }
        // A kiosk visit read from this log ends with it, as does one the access level let go.
        kiosk.close();
        // The file's identity or length moved under us. Everything read from it is over; cancel
        // pending work with the generation the UI last saw so a newer overlay is never hidden.
        let old = generation
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |id| {
                Some((id | 1).wrapping_add(1))
            })
            .unwrap();
        let _ = tx.send_blocking(Message::Hide(old));
        thread::sleep(Duration::from_millis(250));
    }
}

// Keep the spellings observed in the anonymized fixture independent of log language and network.
const ES_NAMES: &str = r#"{"data":[
        {"i18n":{"en":{"name":"Quassus Prime Handle"},"es":{"name":"Empuñadura De Quassus Prime"}}},
        {"i18n":{"en":{"name":"Sarofang Prime Handle"},"es":{"name":"Empuñadura De Sarofang Prime"}}},
        {"i18n":{"en":{"name":"Nagantaka Prime Barrel"},"es":{"name":"Cañón De Nagantaka Prime"}}},
        {"i18n":{"en":{"name":"Alternox Prime Receiver"},"es":{"name":"Receptor De Alternox Prime"}}}
    ]}"#;

/// The demo pool in warframe.market's spelling, with ducats from the catalogue when it is loaded.
/// Missing entries stay at zero rather than borrowing another item's value.
fn demo_catalog(entries: &[RewardCatalogEntry]) -> Vec<RewardCatalogEntry> {
    DEMO_PIECES
        .iter()
        .map(|name| RewardCatalogEntry {
            name: (*name).to_owned(),
            ducats: entries
                .iter()
                .find(|entry| entry.name == *name)
                .map_or(0, |entry| entry.ducats),
        })
        .collect()
}

fn replay_image(
    image: &image::DynamicImage,
    pool: &[RewardCatalogEntry],
    catalog: &[RewardCatalogEntry],
    names: &LocalizedNames,
) -> Result<Vec<(String, f32)>, &'static str> {
    let localized =
        reward_locale::LocalizedCandidates::new(names, CardCandidates { pool, catalog });
    let read = reward_ocr::read_cards_in(image, localized.candidates())?;
    Ok(read
        .into_iter()
        .map(|(name, score)| (localized.original(name), score))
        .collect())
}

fn demo_read(
    pool: &[RewardCatalogEntry],
    catalog: &[RewardCatalogEntry],
) -> Result<Vec<(String, f32)>, StatusKind> {
    let names = LocalizedNames::from_market_items("es", ES_NAMES.as_bytes())
        .ok_or(StatusKind::MissingTestNames)?;
    let image = image::load_from_memory(include_bytes!(
        "../tests/fixtures/reward-screen-es-4p-rescaled.png"
    ))
    .map_err(|_| StatusKind::InvalidTestCapture)?;
    replay_image(&image, pool, catalog, &names)
        .map_err(|reason| StatusKind::External(reason.to_owned()))
}

/// Without a game there is no window to anchor to. The demo still has to appear, so it uses the
/// capture's own 720p geometry until a real game rectangle is available.
fn demo_rect_from(game: Option<WindowRect>) -> WindowRect {
    game.unwrap_or(WindowRect {
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
    })
}

fn demo_rect() -> WindowRect {
    demo_rect_from(reward_capture::game_rect())
}

struct CatalogKeeper {
    catalog: Option<Catalog>,
    loader: Option<thread::JoinHandle<anyhow::Result<Catalog>>>,
    retry_at: Instant,
}

impl CatalogKeeper {
    fn new() -> Self {
        Self {
            catalog: None,
            loader: None,
            retry_at: Instant::now(),
        }
    }

    fn get(&self) -> Option<&Catalog> {
        self.catalog.as_ref()
    }

    /// Load off the worker thread: the first demo is useful before the catalogue finishes, and a
    /// slow or offline catalogue must not hold the window at startup.
    fn poll(&mut self, dir: &Path, pacer: &RequestPacer, tx: &Sender) {
        if self.catalog.is_some() {
            return;
        }
        if self
            .loader
            .as_ref()
            .is_some_and(|handle| handle.is_finished())
        {
            let handle = self.loader.take().expect("checked above");
            match handle.join() {
                Ok(Ok(catalog)) => {
                    self.catalog = Some(catalog);
                    return;
                }
                _ => {
                    status(tx, StatusKind::CatalogOffline);
                    self.retry_at = Instant::now() + CATALOG_RETRY;
                }
            }
        }
        if self.loader.is_none() && Instant::now() >= self.retry_at {
            let dir = dir.to_path_buf();
            let pacer = pacer.clone();
            match thread::Builder::new()
                .name("catalog".into())
                .spawn(move || catalog::load(&dir, &pacer))
            {
                Ok(handle) => self.loader = Some(handle),
                Err(_) => self.retry_at = Instant::now() + CATALOG_RETRY,
            }
        }
    }
}

struct Worker<'a> {
    screen: reward_ocr::ScreenRewardSource,
    market: Option<WarframeMarketHttp>,
    pacer: &'a RequestPacer,
    dir: &'a Path,
    tx: &'a Sender,
    generation: &'a Arc<AtomicU64>,
    backend: Option<&'a Shared>,
}
impl Worker<'_> {
    fn run_job(&mut self, job: &Job, demo: bool, catalog: Option<&Catalog>) {
        let (screen, market, pacer, dir, tx, generation) = (
            &mut self.screen,
            self.market.as_ref(),
            self.pacer,
            self.dir,
            self.tx,
            self.generation,
        );
        let ttl = if demo { DEMO_TTL } else { REWARD_TTL };
        // A demo is allowed to wait for its first Spanish names: its nine seconds start when it is
        // shown, not when the button was pressed. A real screen is bounded from the log trigger.
        let alive = |job: &Job| {
            if demo {
                generation.load(Ordering::SeqCst) == job.id
            } else {
                current(job, generation, ttl)
            }
        };
        if !alive(job) {
            return;
        }
        let read = if demo {
            let pool = demo_catalog(catalog.map_or(&[], |catalog| catalog.entries.as_slice()));
            let entries = catalog.map_or(pool.as_slice(), |catalog| catalog.entries.as_slice());
            status(tx, StatusKind::PreparingDemo);
            demo_read(&pool, entries)
        } else {
            let Some(catalog) = catalog else {
                status(tx, StatusKind::CatalogOffline);
                return;
            };
            let pool = catalog.pool(&job.paths);
            log::info!(
                "recompensas: pool de {} objetos de {} reliquias",
                pool.len(),
                job.paths.len()
            );
            let candidates = CardCandidates {
                pool: &pool,
                catalog: &catalog.entries,
            };
            status(tx, StatusKind::ReadingRewards);
            let mut result: Result<Vec<(String, f32)>, StatusKind> =
                Err(StatusKind::UnreliableRead);
            let mut previous = None;
            for attempt in 1..=MAX_READS {
                if !alive(job) {
                    log::info!("recompensas: lectura abandonada, la pantalla caducó");
                    return;
                }
                let started = Instant::now();
                result = screen
                    .choices(candidates)
                    .map_err(|reason| StatusKind::External(reason.to_owned()));
                log::info!(
                    "recompensas: intento {attempt} de OCR en {} ms · {}",
                    started.elapsed().as_millis(),
                    match &result {
                        Ok(read) => format!("{} tarjetas", read.len()),
                        Err(reason) => reason.text(),
                    }
                );
                // The read can start while the cards are still fading in. With no count from the
                // log yet, a full squad or the same count twice in a row is the settled screen.
                let count = result.as_ref().ok().map(Vec::len);
                let settled = match (count, job.expected()) {
                    (Some(count), 0) => count >= 4 || previous == Some(count),
                    (Some(count), expected) => count == expected,
                    (None, _) => false,
                };
                if settled {
                    break;
                }
                previous = count;
                result = Err(StatusKind::CardsNotAllRead);
                thread::sleep(READ_RETRY);
            }
            result
        };
        let read = match read {
            Ok(read) => read,
            Err(reason) => {
                status(tx, reason);
                return;
            }
        };
        if !alive(job) {
            return;
        }
        let rect = if demo {
            demo_rect()
        } else {
            match reward_ocr::latest_matched_rect() {
                Some(rect) => rect,
                None => {
                    status(tx, StatusKind::GameWindowNotFound);
                    return;
                }
            }
        };
        // The demo's nine seconds start at its first frame, which is also when the UI starts its own
        // retirement timer. A real job keeps the screen's own deadline.
        let shown_job;
        let job = if demo {
            shown_job = Job {
                id: job.id,
                paths: Vec::new(),
                expected: job.expected.clone(),
                started: Instant::now(),
            };
            &shown_job
        } else {
            job
        };
        let prices = CollectionPriceCache::new(dir).load_cached();
        let collection = store::parts(dir)
            .ok()
            .map(|parts| parts.into_iter().collect::<BTreeMap<_, _>>());
        let empty = BTreeMap::new();
        let held = collection.as_ref().unwrap_or(&empty);
        // One mastery snapshot per screen, so the four cards never disagree mid-read.
        let mastery = self
            .backend
            .and_then(|backend| backend.lock().core.mastery_view().ok());
        let mut cards = read
            .into_iter()
            .map(|(name, confidence)| Card {
                mastery: mastery.as_ref().and_then(|view| view.reward_mark(&name)),
                confidence,
                owned: collection
                    .as_ref()
                    .map(|parts| parts.get(&name).copied().unwrap_or(0)),
                set: reward_set::slots(
                    &name,
                    catalog
                        .map(|catalog| catalog.entries.as_slice())
                        .unwrap_or_default()
                        .iter()
                        .map(|entry| entry.name.as_str()),
                    held,
                ),
                // All four items in the Spanish replay are 15-ducat drops. Only use
                // this fixture value for the demo while its catalogue is cold.
                ducats: catalog
                    .and_then(|catalog| catalog.entries.iter().find(|entry| entry.name == name))
                    .map_or(if demo { 15 } else { 0 }, |entry| entry.ducats),
                price: prices.as_ref().and_then(|prices| prices.price_for(&name)),
                name,
                live: false,
            })
            .collect::<Vec<_>>();
        eprintln!("OCR · {} tarjetas · prueba={demo}", cards.len());
        log::info!(
            "recompensas: {} tarjetas listas a los {} ms de la línea del log",
            cards.len(),
            job.started.elapsed().as_millis()
        );
        if !publish(tx, generation, job, ttl, rect, &cards, demo) {
            return;
        }
        if demo {
            schedule_demo_hide(tx.clone(), generation.clone(), job.id);
        }
        let Some(market) = market else {
            return;
        };
        for index in 0..cards.len() {
            if !current(job, generation, ttl) {
                break;
            }
            pacer.take_slot(MARKET_MIN_GAP);
            if let PriceLookup::Priced(price) = market.lowest_sell(&cards[index].name)
                && current(job, generation, ttl)
            {
                cards[index].price = Some(price);
                cards[index].live = true;
                if !publish(tx, generation, job, ttl, rect, &cards, demo) {
                    break;
                }
            }
        }
    }
}
// One dependency set per worker: the log's jobs, the demo requests, the kiosk and the core.
#[allow(clippy::too_many_arguments)]
fn run(
    dir: PathBuf,
    pacer: RequestPacer,
    tx: Sender,
    generation: Arc<AtomicU64>,
    jobs: mpsc::Receiver<Job>,
    requests: mpsc::Receiver<()>,
    backend: Option<Shared>,
    kiosk: kiosk::Sources,
) {
    let mut worker = Worker {
        screen: reward_ocr::ScreenRewardSource::new(),
        market: WarframeMarketHttp::new(),
        pacer: &pacer,
        dir: &dir,
        tx: &tx,
        generation: &generation,
        backend: backend.as_ref(),
    };
    let mut catalog = CatalogKeeper::new();
    let mut pending = None;
    let mut waiting_catalog = false;
    while !tx.is_closed() {
        catalog.poll(&dir, &pacer, &tx);
        if let Some(catalog) = catalog.get() {
            kiosk.offer_relic_entries(&catalog.entries);
        }

        if requests.try_recv().is_ok() {
            if let Some(job) = demo_job(&generation) {
                worker.run_job(&job, true, catalog.get());
            } else {
                status(&tx, StatusKind::RealSelectionInProgress);
            }
            continue;
        }

        let job = match pending.take() {
            Some(job) => job,
            None => match jobs.recv_timeout(JOB_POLL) {
                Ok(job) => job,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            },
        };
        if !current(&job, &generation, REWARD_TTL) {
            continue;
        }
        if catalog.get().is_none() {
            // A real screen outlives the catalogue retry only if the load was already running.
            // Keep the job until its screen expires instead of starting a read with no names.
            if !waiting_catalog {
                status(&tx, StatusKind::LoadingCatalog);
                waiting_catalog = true;
            }
            pending = Some(job);
            thread::sleep(Duration::from_millis(120));
            continue;
        }
        waiting_catalog = false;
        worker.run_job(&job, false, catalog.get());
    }
}

/// Start the log follower and the read worker. `watching` is the access level's say: while it is
/// false the follower lets go of the log. `backend` supplies mastery marks when there is one.
pub fn start(
    dir: PathBuf,
    pacer: RequestPacer,
    tx: Sender,
    watching: Arc<AtomicBool>,
    backend: Option<Shared>,
) -> mpsc::Sender<()> {
    let generation = Arc::new(AtomicU64::new(0));
    let (jobs, rx) = mpsc::channel();
    let (demo, requests) = mpsc::channel();
    let kiosk = kiosk::Sources::new(dir.clone(), pacer.clone(), backend.clone());
    {
        let tx = tx.clone();
        let generation = generation.clone();
        let kiosk = kiosk.clone();
        thread::spawn(move || follow(tx, generation, jobs, watching, kiosk));
    }
    thread::spawn(move || run(dir, pacer, tx, generation, rx, requests, backend, kiosk));
    demo
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use warframe_acquisition::LocalizedNames;

    fn rect() -> WindowRect {
        WindowRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        }
    }

    fn harness() -> (
        Sender,
        async_channel::Receiver<Message>,
        mpsc::Sender<Job>,
        mpsc::Receiver<Job>,
        AtomicU64,
    ) {
        let (tx, rx) = async_channel::unbounded();
        let (jobs, queue) = mpsc::channel();
        (tx, rx, jobs, queue, AtomicU64::new(0))
    }

    #[test]
    fn split_log_emits_once_and_close_invalidates_read() {
        let (tx, rx, jobs, queue, generation) = harness();
        let mut tail = Tail::default();
        let fixture = include_bytes!("../tests/fixtures/relic-run-ee.log");
        for chunk in fixture.chunks(31) {
            tail.feed(chunk, &generation, &tx, &jobs);
        }
        let job = queue.try_recv().unwrap();
        assert!(!job.paths.is_empty());
        assert!(queue.try_recv().is_err());
        assert_ne!(generation.load(Ordering::SeqCst), job.id);
        let mut hide = None;
        while let Ok(message) = rx.try_recv() {
            if let Message::Hide(id) = message {
                hide = Some(id);
            }
        }
        assert_eq!(hide, Some(job.id));
        assert!(!publish(
            &tx,
            &generation,
            &job,
            REWARD_TTL,
            rect(),
            &[],
            false
        ));
    }

    #[test]
    fn a_booked_mission_asks_for_a_fresh_inventory() {
        let (tx, rx, jobs, _, generation) = harness();
        let mut tail = Tail::default();
        tail.feed(
            b"18080.703 Script [Info]: EndOfMatch.lua: DbUpdateComplete\n",
            &generation,
            &tx,
            &jobs,
        );
        assert!(matches!(rx.try_recv(), Ok(Message::MissionBooked)));
    }

    #[test]
    fn the_open_line_starts_the_read_and_later_lines_count_its_cards() {
        let (tx, _, jobs, queue, generation) = harness();
        let mut tail = Tail::default();
        tail.feed(
            b"1.000 Sys [Info]: VoidProjections: OpenVoidProjectionRewardScreenRMI\n",
            &generation,
            &tx,
            &jobs,
        );
        let job = queue.try_recv().expect("the open line alone starts a read");
        assert_eq!(job.expected(), 0);
        assert_eq!(job.id, generation.load(Ordering::SeqCst));

        let rest = concat!(
            "1.100 Sys [Info]: VoidProjections: Client got reward info from aaaaaaaaaaaaaaaaaaaaaaaa\n",
            "1.100 Sys [Info]: VoidProjections: Client got reward info from bbbbbbbbbbbbbbbbbbbbbbbb\n",
            "1.100 Sys [Info]: VoidProjections: Client got reward info from cccccccccccccccccccccccc\n",
            "1.200 Script [Info]: ProjectionRewardChoice.lua: Got rewards\n",
            "1.201 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15\n",
        );
        tail.feed(rest.as_bytes(), &generation, &tx, &jobs);
        assert_eq!(job.expected(), 3, "the running read learns the card count");
        assert!(queue.try_recv().is_err(), "the screen is read once");
    }

    #[test]
    fn a_timer_split_across_reads_starts_exactly_one_read() {
        let (tx, _, jobs, queue, generation) = harness();
        let mut tail = Tail::default();
        let log = concat!(
            "1.000 Sys [Info]: VoidProjections: OpenVoidProjectionRewardScreenRMI\n",
            "1.001 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15\n",
        );
        for chunk in log.as_bytes().chunks(9) {
            tail.feed(chunk, &generation, &tx, &jobs);
        }
        let job = queue.try_recv().unwrap();
        assert_eq!(
            job.expected(),
            0,
            "a read issued at the open line cannot know the card count yet"
        );
        assert_eq!(job.id, generation.load(Ordering::SeqCst));
        assert!(queue.try_recv().is_err());

        // The same lines again, this time in one read: the screen is already issued.
        tail.feed(log.as_bytes(), &generation, &tx, &jobs);
        assert!(queue.try_recv().is_err());
    }

    #[test]
    fn a_close_without_a_timer_hides_and_allows_the_next_screen() {
        let (tx, rx, jobs, queue, generation) = harness();
        let mut tail = Tail::default();
        tail.feed(
            b"1.000 Sys [Info]: VoidProjections: OpenVoidProjectionRewardScreenRMI\n",
            &generation,
            &tx,
            &jobs,
        );
        let first = queue.try_recv().expect("the open line starts a read");

        tail.feed(
            b"2.000 Script [Info]: ProjectionRewardChoice.lua: Relic reward screen shut down\n",
            &generation,
            &tx,
            &jobs,
        );
        assert!(queue.try_recv().is_err());
        assert!(matches!(rx.try_recv(), Ok(Message::Hide(0))));
        assert!(matches!(rx.try_recv(), Ok(Message::Hide(1))));
        assert!(
            !current(&first, &generation, REWARD_TTL),
            "the close retires the read it started"
        );

        tail.feed(
            concat!(
                "3.000 Sys [Info]: VoidProjections: OpenVoidProjectionRewardScreenRMI\n",
                "3.001 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15\n",
            )
            .as_bytes(),
            &generation,
            &tx,
            &jobs,
        );
        let job = queue.try_recv().unwrap();
        assert_eq!(job.id, generation.load(Ordering::SeqCst));
    }

    #[test]
    fn a_read_from_a_closed_screen_is_never_shown() {
        let (tx, rx, jobs, queue, generation) = harness();
        let mut tail = Tail::default();
        tail.feed(
            concat!(
                "1.000 Sys [Info]: VoidProjections: OpenVoidProjectionRewardScreenRMI\n",
                "1.001 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15\n",
            )
            .as_bytes(),
            &generation,
            &tx,
            &jobs,
        );
        let job = queue.try_recv().unwrap();
        while rx.try_recv().is_ok() {}
        assert!(publish(
            &tx,
            &generation,
            &job,
            REWARD_TTL,
            rect(),
            &[],
            false
        ));
        assert!(matches!(rx.try_recv(), Ok(Message::Show(id, ..)) if id == job.id));

        tail.feed(
            b"2.000 Script [Info]: ProjectionRewardChoice.lua: Relic reward screen shut down\n",
            &generation,
            &tx,
            &jobs,
        );
        while rx.try_recv().is_ok() {}
        assert!(!current(&job, &generation, REWARD_TTL));
        assert!(!publish(
            &tx,
            &generation,
            &job,
            REWARD_TTL,
            rect(),
            &[],
            false
        ));
        assert!(rx.try_recv().is_err(), "a cancelled read must not publish");
    }

    #[test]
    fn attaching_and_rotating_never_replay_old_missions() {
        let fixture = include_bytes!("../tests/fixtures/relic-run-ee.log");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("EE.log");
        fs::write(&path, fixture).unwrap();

        let mut log = LogFile::open(&path).unwrap();
        assert_eq!(log.offset, fixture.len() as u64, "attach at the end");
        let mut buffer = [0; 4096];
        assert_eq!(
            log.read(&mut buffer).unwrap(),
            0,
            "old missions are not read"
        );

        let mut append = fs::OpenOptions::new().append(true).open(&path).unwrap();
        append.write_all(fixture).unwrap();
        append.flush().unwrap();
        assert!(!log.changed(&path), "an in-place append is the same log");
        assert!(log.read(&mut buffer).unwrap() > 0);

        // Rotation creates a new inode; the reader reopens at that file's end and skips the
        // fixture it starts with instead of replaying its mission.
        fs::rename(&path, dir.path().join("EE.log.1")).unwrap();
        fs::write(&path, fixture).unwrap();
        assert!(log.changed(&path));
        let mut fresh = LogFile::open(&path).unwrap();
        assert_eq!(fresh.offset, fixture.len() as u64);
        assert_eq!(fresh.read(&mut buffer).unwrap(), 0);

        // Truncation in place keeps the inode but moves the length behind the offset.
        let truncate = LogFile::open(&path).unwrap();
        fs::write(&path, b"short").unwrap();
        assert!(truncate.changed(&path));
    }

    #[test]
    fn demo_cannot_take_over_live_screen_before_or_after_timer() {
        let (tx, _rx, jobs, queue, generation) = harness();
        let mut tail = Tail::default();
        let demo = demo_job(&generation).unwrap();
        tail.feed(b"OpenVoidProjectionRewardScreen\n", &generation, &tx, &jobs);
        assert!(demo_job(&generation).is_none());
        tail.feed(
            b"ProjectionsCountdown.lua: Initialize timer\n",
            &generation,
            &tx,
            &jobs,
        );
        let real = queue.try_recv().unwrap();
        assert_ne!(demo.id, real.id);
        assert!(demo_hide(&generation, demo.id).is_none());
        assert!(demo_job(&generation).is_none());
        assert!(current(&real, &generation, REWARD_TTL));
        tail.feed(
            b"ProjectionRewardChoice.lua: Relic reward screen shut down\n",
            &generation,
            &tx,
            &jobs,
        );
        assert!(demo_job(&generation).is_some());
    }

    #[test]
    fn demo_hide_only_retires_its_own_generation() {
        let generation = AtomicU64::new(7);
        assert!(matches!(demo_hide(&generation, 7), Some(Message::Hide(7))));
        generation.store(8, Ordering::SeqCst);
        assert!(demo_hide(&generation, 7).is_none());
    }

    #[test]
    fn the_demo_runs_without_a_game_or_a_log() {
        let generation = AtomicU64::new(0);
        let job = demo_job(&generation).unwrap();
        assert_eq!(job.id, 2);
        assert!(job.paths.is_empty());
        assert_eq!(job.expected(), DEMO_PIECES.len());
        assert_eq!(demo_rect_from(None).width, 1280);
        assert_eq!(demo_rect_from(None).height, 720);
        let game = WindowRect {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        };
        assert_eq!(demo_rect_from(Some(game)).x, 1920);
    }

    #[test]
    fn the_demo_pool_is_the_four_spanish_capture_pieces() {
        let entries = DEMO_PIECES
            .iter()
            .map(|name| RewardCatalogEntry {
                name: (*name).to_owned(),
                ducats: 45,
            })
            .collect::<Vec<_>>();
        let pool = demo_catalog(&entries);
        assert_eq!(
            pool.iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            DEMO_PIECES
        );
        assert!(pool.iter().all(|entry| entry.ducats == 45));

        let names = LocalizedNames::from_market_items("es", ES_NAMES.as_bytes()).unwrap();
        let localized = reward_locale::LocalizedCandidates::new(
            &names,
            CardCandidates {
                pool: &pool,
                catalog: &entries,
            },
        );
        for (english, spanish) in [
            ("Quassus Prime Handle", "Empuñadura De Quassus Prime"),
            ("Sarofang Prime Handle", "Empuñadura De Sarofang Prime"),
            ("Nagantaka Prime Barrel", "Cañón De Nagantaka Prime"),
            ("Alternox Prime Receiver", "Receptor De Alternox Prime"),
        ] {
            assert!(
                localized
                    .candidates()
                    .pool
                    .iter()
                    .any(|entry| entry.name == spanish),
                "the Spanish spelling of {english} joins the pool"
            );
            assert_eq!(localized.original(spanish.to_owned()), english);
        }
    }

    /// End-to-end against the real Spanish four-card capture. Opt-in because it needs tesseract's
    /// `spa` and `eng` models; the same read the demo performs.
    #[test]
    #[ignore = "needs tesseract spa+eng models"]
    fn the_demo_reads_the_four_pieces_from_the_spanish_capture() {
        let names = LocalizedNames::from_market_items("es", ES_NAMES.as_bytes()).unwrap();
        let entries = DEMO_PIECES
            .iter()
            .map(|name| RewardCatalogEntry {
                name: (*name).to_owned(),
                ducats: 0,
            })
            .collect::<Vec<_>>();
        let pool = demo_catalog(&entries);
        let image = image::load_from_memory(include_bytes!(
            "../tests/fixtures/reward-screen-es-4p-rescaled.png"
        ))
        .unwrap();
        let read = replay_image(&image, &pool, &entries, &names).unwrap();
        assert_eq!(
            read.into_iter().map(|(name, _)| name).collect::<Vec<_>>(),
            DEMO_PIECES
        );
    }

    #[test]
    #[ignore = "needs the Void Lens catalogue, Tesseract and the Spanish model"]
    fn four_relics_select_the_right_cards_from_the_full_catalogue() {
        let dir = crate::store::data_dir().unwrap();
        let data = catalog::load(&dir, &RequestPacer::new()).unwrap();
        let (tx, _rx, jobs, queue, generation) = harness();
        let mut tail = Tail::default();
        let mut log = String::new();
        for relic in [
            "XakuPrimeC",
            "CitrinePrimeC",
            "KhoraPrimeB",
            "CitrinePrimeB",
        ] {
            log.push_str(&format!(
                "ResourceLoader (/Lotus/Types/Game/Projections/T4VoidProjection{relic}Silver)\n"
            ));
        }
        log.push_str("OpenVoidProjectionRewardScreen\nProjectionRewardChoice.lua: Got rewards\n");
        log.push_str(&"ProjectionRewardChoice.lua: Missing icon data!\n".repeat(4));
        log.push_str("ProjectionsCountdown.lua: Initialize timer\n");
        for chunk in log.as_bytes().chunks(17) {
            tail.feed(chunk, &generation, &tx, &jobs);
        }
        let job = queue.try_recv().unwrap();
        assert_eq!(job.expected(), 4);
        assert_eq!(job.paths.len(), 4);
        let pool = data.pool(&job.paths);
        assert!(pool.len() >= 20, "only {} candidate rewards", pool.len());
        let names = LocalizedNames::from_market_items(
            "es",
            &fs::read(dir.join("catalog/market.json")).unwrap(),
        )
        .unwrap();
        let image = image::load_from_memory(include_bytes!(
            "../tests/fixtures/reward-screen-es-4p-rescaled.png"
        ))
        .unwrap();
        let result = replay_image(&image, &pool, &data.entries, &names).unwrap();
        eprintln!(
            "{} candidates, {} total. OCR: {result:?}",
            pool.len(),
            data.entries.len()
        );
        assert_eq!(
            result
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            DEMO_PIECES
        );
        for (name, _) in &result {
            assert_eq!(pool.iter().find(|p| &p.name == name).unwrap().ducats, 15);
        }
        tail.feed(
            b"ProjectionRewardChoice.lua: Relic reward screen shut down\n",
            &generation,
            &tx,
            &jobs,
        );
        assert!(!current(&job, &generation, REWARD_TTL));
    }
}
