//! TennoScope's own backend, `app-core`, under Vigía's window: the synced inventory, mastery,
//! the item catalogue and the access level that decides what may touch the game.
//!
//! The Tauri app wired the same crates through its commands; here one `Backend` sits behind a
//! mutex shared by the window, the reward watcher and the sync worker.

use crate::settings::{Access, Settings};
use anyhow::{Context, Result};
use app_core::{AppCore, AppView};
use local_store::{SnapshotInstant, SnapshotMeta};
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use warframe_acquisition::{
    CatalogIndex, CatalogLoadSource, CatalogSource, InventoryAcquirer, InventoryHttpTransport,
    LinuxProc, ProcessDiscovery, WfcdCatalogHttp,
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
}

#[derive(Clone)]
pub struct Shared(Arc<Mutex<Backend>>);

impl Shared {
    pub fn open(dir: &Path) -> Result<Self> {
        let mut core = AppCore::open(&dir.join("tennoscope.sqlite3"))
            .context("No se pudo abrir la base de datos de la colección")?;
        let settings = Settings::load(dir);
        core.set_reads_inventory(settings.access == Some(Access::Full));
        Ok(Self(Arc::new(Mutex::new(Backend {
            core,
            items: None,
            settings,
            synced_pid: None,
        }))))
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
            return SyncOutcome::Refused("La sincronización necesita el acceso Completo");
        }
        match &backend.items {
            Some((catalog, source, fetched)) => (catalog.clone(), *source, *fetched),
            None => return SyncOutcome::Refused("El catálogo de objetos aún se está cargando"),
        }
    };
    let pid = game_pid();
    let procfs = LinuxProc::new();
    let transport = match InventoryHttpTransport::new() {
        Ok(transport) => transport,
        Err(error) => return SyncOutcome::Failed(error.to_string()),
    };
    let attempt = InventoryAcquirer::new(&procfs, &procfs, transport).acquire(&catalog);
    let observed = SystemTime::now();
    let meta = SnapshotInstant::from_system_time(observed)
        .ok()
        .and_then(|at| SnapshotMeta::new(at, "unknown".into(), "warframe-memory".into()).ok());
    let (Some(meta), attempt) = (meta, attempt) else {
        return SyncOutcome::Failed("Reloj del sistema no válido".into());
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
    let _ = backend
        .core
        .finish_inventory_refresh(attempt.map(|r| (r, meta)), Some((source, fetched)));
    match (synced, failure) {
        (Some((entries, parts)), _) => {
            backend.synced_pid = pid;
            drop(backend);
            match crate::store::replace_synced(dir, &parts) {
                Ok(()) => SyncOutcome::Synced {
                    entries,
                    parts: parts.len(),
                },
                Err(error) => SyncOutcome::Failed(error.to_string()),
            }
        }
        (None, Some(failure)) => SyncOutcome::Failed(failure),
        (None, None) => SyncOutcome::Failed("Sincronización fallida".into()),
    }
}

/// The parts Vigía's register counts: Prime parts and Prime blueprints.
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
