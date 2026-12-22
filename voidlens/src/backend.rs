//! TennoScope's own backend, `app-core`, under Void Lens's window: the synced inventory, mastery,
//! the item catalogue and the access level that decides what may touch the game.
//!
//! The Tauri app wired the same crates through its commands; here one `Backend` sits behind a
//! mutex shared by the window, the reward watcher and the sync worker.

use crate::settings::{Access, Settings};
use anyhow::{Context, Result};
use app_core::{AppCore, AppView, PricingProgress};
use local_store::{SnapshotInstant, SnapshotMeta};
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use warframe_acquisition::{
    CatalogIndex, CatalogLoadSource, CatalogSource, CollectionPriceCache, InventoryAcquirer,
    InventoryHttpTransport, LinuxProc, MARKET_MIN_GAP, MarketPriceCache, MarketPriceSource,
    PriceTable, ProcessDiscovery, RequestPacer, WarframeMarketHttp, WarmOutcome, WfcdCatalogHttp,
    dump_is_current,
};
use warframe_domain::Category;

/// The item catalogue is refreshed once a day, like the relic table.
const ITEMS_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Backend {
    pub core: AppCore,
    pub items: Option<(Arc<CatalogIndex>, CatalogLoadSource, u64)>,
    pub settings: Settings,
    /// The game process the last successful sync read, so one session syncs once by itself.
    pub synced_pid: Option<u32>,
    /// Prices the player asked warframe.market about, shared with the collection view. Its pacer
    /// is the process's one clock for warframe.market requests.
    pub live: MarketPriceCache,
    /// The arsenal's saved loadouts, from the last sync that carried them.
    pub loadouts: crate::loadouts::Loadouts,
    /// When `loadouts` was last read from the game, this session.
    pub loadouts_at: Option<std::time::Instant>,
    /// Which loadout each mission type is played with, learned and pinned.
    pub rules: crate::mission::Rules,
    /// The star chart's node names and factions, once loaded.
    pub nodes: Option<Arc<crate::nodes::Nodes>>,
}

#[derive(Clone)]
pub struct Shared(Arc<Mutex<Backend>>);

impl Shared {
    pub fn open(dir: &Path) -> Result<Self> {
        let mut core = AppCore::open(&dir.join(crate::store::DATABASE))
            .context("No se pudo abrir la base de datos de la colección")?;
        let settings = Settings::load(dir);
        crate::ee_log::configure(settings.ee_log.as_deref());
        core.set_reads_inventory(settings.access == Some(Access::Full));
        let live = MarketPriceCache::new();
        core.set_live_prices(live.clone());
        Ok(Self(Arc::new(Mutex::new(Backend {
            core,
            items: None,
            settings,
            synced_pid: None,
            live,
            loadouts: crate::loadouts::load(dir),
            loadouts_at: None,
            rules: crate::mission::Rules::load(dir),
            nodes: None,
        }))))
    }

    /// The clock every warframe.market request in this process paces against.
    pub fn pacer(&self) -> RequestPacer {
        self.lock().live.pacer()
    }

    pub fn lock(&self) -> MutexGuard<'_, Backend> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn view(&self) -> Option<AppView> {
        self.lock().core.current_view().ok()
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// The full WFCD item catalogue, from a day-old copy on disk or from the network. The raw bytes
/// are kept as they came and parsed into typed records only: the generic JSON tree the Tauri cache
/// built beside them is what made this catalogue too heavy for some machines.
pub fn load_items(dir: &Path) -> Result<(CatalogIndex, CatalogLoadSource, u64)> {
    let root = dir.join("catalog");
    let path = root.join("items.json");
    let age = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok());
    let fetched = |age: Duration| now_unix().saturating_sub(age.as_secs());
    if let Some(age) = age.filter(|age| *age < ITEMS_MAX_AGE)
        && let Ok(index) = fs::read(&path).map(|b| CatalogIndex::from_wfcd_json(&b))
        && let Ok(index) = index
    {
        return Ok((index, CatalogLoadSource::FreshCache, fetched(age)));
    }
    let network = WfcdCatalogHttp::new()
        .ok()
        .and_then(|client| client.fetch().ok())
        .and_then(|bytes| {
            let index = CatalogIndex::from_wfcd_json(&bytes).ok()?;
            fs::create_dir_all(&root).ok()?;
            let tmp = root.join(format!(".items-{}.tmp", std::process::id()));
            if fs::write(&tmp, &bytes).is_ok() {
                let _ = fs::rename(tmp, &path);
            }
            Some(index)
        });
    if let Some(index) = network {
        return Ok((index, CatalogLoadSource::Network, now_unix()));
    }
    let bytes = fs::read(&path).context("Catálogo de objetos no disponible")?;
    let index = CatalogIndex::from_wfcd_json(&bytes)
        .ok()
        .context("Catálogo de objetos dañado")?;
    Ok((index, CatalogLoadSource::StaleCache, age.map_or(0, fetched)))
}

/// Hand a loaded catalogue to the core: ducat values, mastery recipes and the names and
/// categories of rows a snapshot stored without them.
pub fn install_items(shared: &Shared, items: (CatalogIndex, CatalogLoadSource, u64)) {
    let (index, source, fetched) = items;
    let index = Arc::new(index);
    let mut backend = shared.lock();
    backend
        .core
        .set_collection_ducats(Arc::new(index.ducat_table()));
    backend.core.set_mastery_catalog(index.clone());
    let _ = backend.core.enrich_collection_from_catalog(&index);
    backend.items = Some((index, source, fetched));
}

/// Hand the daily price table on disk to the core, so the synced inventory is valued before any
/// request is made. True when that table is as new as anything published.
pub fn install_cached_prices(dir: &Path, shared: &Shared) -> bool {
    let Some(table) = CollectionPriceCache::new(dir).load_cached() else {
        return false;
    };
    let current = dump_is_current(table.dump_date(), now_unix());
    shared.lock().core.set_collection_prices(Arc::new(table));
    current
}

/// Refresh a stale table through `store::prices`, carrying over whatever the player checked live
/// while the download ran. Returns the dump date the core now prices from.
pub fn refresh_prices(dir: &Path, shared: &Shared) -> Option<String> {
    if let Ok(mut table) = crate::store::prices(dir) {
        let mut backend = shared.lock();
        if let Some(held) = backend.core.collection_prices() {
            table.adopt(&held);
        }
        backend.core.set_collection_prices(Arc::new(table));
    }
    price_date(shared)
}

/// The dump date of the table the core prices from, if one has loaded.
pub fn price_date(shared: &Shared) -> Option<String> {
    shared
        .lock()
        .core
        .collection_prices()
        .map(|table: Arc<PriceTable>| table.dump_date().to_owned())
}

/// How a live pricing pass went, for the inventory's status line.
#[derive(Debug)]
pub struct PricingOutcome {
    pub asked: usize,
    pub warm: WarmOutcome,
    pub saved: bool,
}

/// Price the given inventory rows against warframe.market, as TennoScope's "Price these N" did.
///
/// One name at a time through `MarketPriceCache::warm`, so every request takes a slot from the
/// shared clock and progress is published between them. The answers are folded into the price
/// table on disk, so a price the player spent a request on outlives the live cache's minutes.
/// `progress` is called after each name with how far the pass has got.
/// Why a live pricing pass could not start, drawn in the app's language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PricingError {
    UnresolvedItems,
    NoMarketClient,
}

impl PricingError {
    pub fn text(self) -> &'static str {
        match self {
            Self::UnresolvedItems => tr!(
                "No se pudieron resolver los objetos",
                "Could not resolve the items"
            ),
            Self::NoMarketClient => tr!(
                "No se pudo preparar el cliente del mercado",
                "Could not set up the market client"
            ),
        }
    }
}

pub fn price_live(
    dir: &Path,
    shared: &Shared,
    item_ids: &[String],
    mut progress: impl FnMut(PricingProgress),
) -> Result<PricingOutcome, PricingError> {
    let (names, live) = {
        let backend = shared.lock();
        let names = backend
            .core
            .market_names_for(item_ids)
            .map_err(|_| PricingError::UnresolvedItems)?;
        (names, backend.live.clone())
    };
    let market = WarframeMarketHttp::new().ok_or(PricingError::NoMarketClient)?;
    let outcome = warm_each(shared, &market, &names, &live, &mut progress);
    let mut backend = shared.lock();
    backend.core.set_pricing_progress(None);
    let saved = match backend.core.collection_prices() {
        Some(table) => {
            let mut updated = (*table).clone();
            for name in &names {
                if let Some(price) = live.get(name) {
                    updated.insert_checked(name, price);
                }
            }
            for name in &outcome.1 {
                updated.mark_checked_unpriced(name);
            }
            let saved = CollectionPriceCache::new(dir).store_table(&updated).is_ok();
            backend.core.set_collection_prices(Arc::new(updated));
            saved
        }
        None => false,
    };
    Ok(PricingOutcome {
        asked: names.len(),
        warm: outcome.0,
        saved,
    })
}

/// Warm each name on its own, publishing progress and collecting the names nobody sells.
/// An unreachable market is not collected: it is a reason to ask again, not an answer.
fn warm_each(
    shared: &Shared,
    market: &dyn MarketPriceSource,
    names: &[String],
    live: &MarketPriceCache,
    progress: &mut impl FnMut(PricingProgress),
) -> (WarmOutcome, Vec<String>) {
    let mut total = WarmOutcome::default();
    let mut unpriced = Vec::new();
    for (done, name) in names.iter().enumerate() {
        let at = PricingProgress {
            done,
            total: names.len(),
        };
        shared.lock().core.set_pricing_progress(Some(at));
        progress(at);
        let one = live.warm(market, std::slice::from_ref(name), MARKET_MIN_GAP);
        if one.no_sellers > 0 {
            unpriced.push(name.clone());
        }
        total.stored += one.stored;
        total.no_sellers += one.no_sellers;
        total.unavailable += one.unavailable;
        total.oversize += one.oversize;
    }
    progress(PricingProgress {
        done: names.len(),
        total: names.len(),
    });
    (total, unpriced)
}

/// The running Warframe process, if any, without touching its memory.
pub fn game_pid() -> Option<u32> {
    LinuxProc::new()
        .discover()
        .ok()
        .flatten()
        .map(|process| process.pid())
}

#[derive(Debug)]
pub enum SyncOutcome {
    Synced { entries: usize, parts: usize },
    Refused(&'static str),
    Failed(String),
}

/// Read the inventory of the running game, as TennoScope's Full mode did: the account ID and
/// nonce from the game's own memory, sent to `mobile.warframe.com`'s inventory endpoint and
/// nowhere else. Only ever runs at Full access.
pub fn sync(dir: &Path, shared: &Shared) -> SyncOutcome {
    let (catalog, source, fetched) = {
        let backend = shared.lock();
        if backend.settings.access != Some(Access::Full) {
            return SyncOutcome::Refused(tr!(
                "La sincronización necesita el acceso Completo",
                "Sync needs Full access"
            ));
        }
        match &backend.items {
            Some((catalog, source, fetched)) => (catalog.clone(), *source, *fetched),
            None => {
                return SyncOutcome::Refused(tr!(
                    "El catálogo de objetos aún se está cargando",
                    "The item catalog is still loading"
                ));
            }
        }
    };
    let pid = game_pid();
    let procfs = LinuxProc::new();
    let transport = match InventoryHttpTransport::new() {
        Ok(transport) => transport,
        Err(error) => return SyncOutcome::Failed(error.to_string()),
    };
    let (transport, body) = crate::loadouts::Keeping::new(transport);
    let attempt = InventoryAcquirer::new(&procfs, &procfs, transport).acquire(&catalog);
    let body = body.lock().ok().and_then(|mut body| body.take());
    let loadouts = body.as_deref().and_then(|body| {
        crate::loadouts::parse(body, |path| {
            catalog.resolve(path).map(|item| item.name().to_owned())
        })
    });
    if let Some(loadouts) = &loadouts {
        if let Err(error) = crate::loadouts::save(dir, loadouts) {
            log::warn!("No se pudieron guardar las configuraciones: {error}");
        }
        log::info!(
            "loadouts: {} configuraciones, equipada {:?}",
            loadouts.presets.len(),
            loadouts.current
        );
    }
    // The builds in each frame's configs, for the build editor's import. Same body, no new request.
    if let Some(builds) = body.as_deref().and_then(crate::builds::import::parse) {
        if let Err(error) = crate::builds::import::save(dir, &builds) {
            log::warn!("No se pudieron guardar las builds del juego: {error}");
        }
        log::info!(
            "game builds: {} warframes con configuraciones",
            builds.frames.len()
        );
    }
    let observed = SystemTime::now();
    let meta = SnapshotInstant::from_system_time(observed)
        .ok()
        .and_then(|at| SnapshotMeta::new(at, "unknown".into(), "warframe-memory".into()).ok());
    let (Some(meta), attempt) = (meta, attempt) else {
        return SyncOutcome::Failed(
            tr!("Reloj del sistema no válido", "Invalid system clock").into(),
        );
    };
    let synced = attempt.as_ref().ok().map(|result| {
        let entries = result.snapshot().entries();
        let parts = entries
            .iter()
            .filter(|entry| is_prime_part(entry.item.category, &entry.item.name))
            .map(|entry| (entry.item.name.clone(), entry.quantity))
            .collect::<Vec<_>>();
        (entries.len(), parts)
    });
    let failure = attempt
        .as_ref()
        .err()
        .map(|failure| explain(failure.to_string()));
    let mut backend = shared.lock();
    if let Some(loadouts) = loadouts {
        backend.loadouts = loadouts;
        backend.loadouts_at = Some(std::time::Instant::now());
    }
    let at = meta.observed_at().unix_seconds();
    let committed = backend
        .core
        .finish_inventory_refresh(attempt.map(|r| (r, meta)), Some((source, fetched)));
    match (synced, failure) {
        (Some((entries, parts)), _) => {
            if let Err(e) = committed {
                return SyncOutcome::Failed(e.to_string());
            }
            backend.synced_pid = pid;
            drop(backend);
            if let Some(body) = body
                && let Err(e) = crate::rivens::save(dir, at, &body, |path| {
                    catalog.resolve(path).map(|item| crate::rivens::Weapon {
                        name: item.name().to_owned(),
                        image: item.image_name().map(str::to_owned),
                        disposition: catalog.riven_disposition(path),
                    })
                })
            {
                log::warn!("Error al guardar Rivens: {e}");
            }
            match crate::store::replace_synced(dir, &parts) {
                Ok(()) => SyncOutcome::Synced {
                    entries,
                    parts: parts.len(),
                },
                Err(error) => SyncOutcome::Failed(error.to_string()),
            }
        }
        (None, Some(failure)) => SyncOutcome::Failed(failure),
        (None, None) => SyncOutcome::Failed(tr!("Sincronización fallida", "Sync failed").into()),
    }
}

/// The parts Void Lens's register counts: Prime parts and Prime blueprints.
fn is_prime_part(category: Category, name: &str) -> bool {
    category == Category::PrimePart || (category == Category::Blueprint && name.contains(" Prime "))
}

/// The one failure a player can fix by hand gets its fix spelled out.
fn explain(message: String) -> String {
    let restricted = fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
        .map(|scope| scope.trim() != "0")
        .unwrap_or(false);
    if restricted && message.to_lowercase().contains("permission") {
        format!(
            "{message}. Yama restringe la lectura (ptrace_scope ≠ 0): sudo sysctl kernel.yama.ptrace_scope=0"
        )
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prime_parts_and_prime_blueprints_are_the_register() {
        assert!(is_prime_part(Category::PrimePart, "Kronen Prime Handle"));
        assert!(is_prime_part(Category::Blueprint, "Ash Prime Blueprint"));
        assert!(!is_prime_part(Category::Blueprint, "Forma Blueprint"));
        assert!(!is_prime_part(Category::Weapon, "Kronen Prime"));
    }

    #[test]
    fn sync_is_refused_below_full_access() {
        let dir = tempfile::tempdir().unwrap();
        let shared = Shared::open(dir.path()).unwrap();
        assert!(matches!(sync(dir.path(), &shared), SyncOutcome::Refused(_)));
    }
}
