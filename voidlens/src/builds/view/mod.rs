//! The BUILDS tab: pick a warframe, slot its aura, exilus and eight mods, set forma and the
//! reactor, and read the capacity and the stats they add up to. Offline: the mod data is WFCD's
//! export and the arithmetic is `calc`, so the tab never touches the game. Which mods are owned
//! comes from the last inventory sync, when there is one, only to filter the list.

use super::{
    ArcaneDef, Build, BuildData, Category, FrameDef, ModDef, Polarity, SlotId, Slotted, calc, data,
    import::{self, GameBuilds, GameConfig},
    recommend::{AuraWhy, Community, CommunityError, Proposal, WeaponKind},
    shards::{self as shard_table, Color as ShardColor},
};
use crate::{
    backend::Shared,
    desktop::*,
    pages::prose,
    text_field::{FieldEvent, TextField},
};
use gpui::{prelude::*, *};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use warframe_domain::Category as InventoryCategory;

mod builds_list;
mod card;
mod picker;
mod recommend;
mod slots;
mod stats;

use card::{Dragged, arcane_face, face};
use stats::issue_text;
const FILE: &str = "builds.json";
/// Where the old single-build file is copied once, before the first new-format save.
const V1_FILE: &str = "builds.v1.json";
/// WFCD's image folder, the one host `thumbs` fetches item art from.
const ART: &str = "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/img/";
/// The wiki's polarity icons, the one other host `thumbs` fetches from.
const WIKI_ICONS: &str = "https://wiki.warframe.com/images/";
/// Mod cards shown at once in the library; the search narrows the rest.
const LIST: usize = 90;
/// How long the subtle "Saved" mark stays after a write.
const SAVE_MARK: Duration = Duration::from_millis(1600);
const POLARITIES: [Polarity; 8] = [
    Polarity::Madurai,
    Polarity::Vazarin,
    Polarity::Naramon,
    Polarity::Zenurik,
    Polarity::Unairu,
    Polarity::Penjaga,
    Polarity::Umbra,
    Polarity::Universal,
];

/// Why the saved builds file cannot be trusted or could not be written. Kept typed and worded at
/// render in the app's language.
#[derive(Clone, Debug, PartialEq, Eq)]
enum StoreError {
    /// The file could not be read or parsed; it is kept untouched and copied aside at `backup`
    /// when a copy could be made. `unreadable` means the read itself failed, so the copy cannot
    /// be read back either; starting fresh then moves the file aside without reading it.
    Broken {
        backup: Option<String>,
        detail: String,
        unreadable: bool,
    },
    /// Copying the old file aside to `builds.v1.json` failed before the first new-format save.
    Backup(String),
    /// Writing the temporary file failed; the previous file is kept.
    Write(String),
    /// Replacing the old file with the new one failed; the previous file is kept.
    Rename(String),
}

impl StoreError {
    /// A broken file must never be overwritten, so writes stay off.
    fn blocks_writes(&self) -> bool {
        matches!(self, Self::Broken { .. })
    }
}

/// Why starting fresh over a broken file failed. Kept typed and worded at render.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FreshError {
    /// The broken file could not be copied or moved aside.
    Backup(String),
    /// The broken file was copied aside but could not be removed from the way.
    Remove(String),
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One past `id`, without wrapping; ids are never reused, so overflow parks at `u64::MAX`.
#[allow(clippy::manual_saturating_arithmetic)]
fn next_id_after(id: u64) -> u64 {
    id.checked_add(1).unwrap_or(u64::MAX)
}

/// One saved build with a stable id that survives deletes, undos and duplicates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SavedEntry {
    /// Stable within the file; old files without one get a fresh id on load.
    #[serde(default)]
    id: u64,
    /// Whether this build was already checked against the game configs after arcanes and shards
    /// were added to the import; legacy builds are filled once, then remembered.
    #[serde(default, skip_serializing_if = "is_false")]
    filled_from_game: bool,
    #[serde(flatten)]
    build: Build,
}

/// Every item's saved builds (several per item), which build is open for each, and the category
/// and item open last. Reads the older file where each item held a single build.
#[derive(Default, Serialize)]
struct Saved {
    /// The category the item picker was on last.
    category: Category,
    /// The item open last, by `unique`.
    #[serde(skip_serializing_if = "Option::is_none")]
    open: Option<String>,
    /// The open build's stable id for each item, by `unique`.
    #[serde(
        default,
        rename = "active_ids",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    active: BTreeMap<String, u64>,
    /// The open build's stable id per category, so switching back reopens it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    remembered: BTreeMap<Category, u64>,
    /// Next id to hand out; persisted as one past the highest id in the file.
    #[serde(default)]
    next_id: u64,
    /// Each item's builds, in id order.
    builds: BTreeMap<String, Vec<SavedEntry>>,
    /// The old single-build format is detected once per session; later saves skip the read and
    /// parse of the file under the new one.
    #[serde(skip)]
    v1_checked: bool,
}

/// A remembered entry in older files stored the item's `unique`; new ones store the build id.
#[derive(Deserialize)]
#[serde(untagged)]
enum RememberedValue {
    Id(u64),
    Item(String),
}

/// The file's shape as read: old files kept one build per item under `builds` and the open item
/// under `current`; older multi-build files kept `active` as an index and no ids.
#[derive(Deserialize)]
struct SavedFile {
    #[serde(default)]
    category: Category,
    #[serde(default)]
    open: Option<String>,
    #[serde(default)]
    current: Option<String>,
    /// Legacy index into an item's builds, from before builds had stable ids.
    #[serde(default)]
    active: BTreeMap<String, usize>,
    #[serde(default)]
    active_ids: BTreeMap<String, u64>,
    #[serde(default)]
    remembered: BTreeMap<Category, RememberedValue>,
    #[serde(default)]
    builds: BTreeMap<String, SavedBuilds>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SavedBuilds {
    One(Box<SavedEntry>),
    Many(Vec<SavedEntry>),
}

impl<'de> Deserialize<'de> for Saved {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let file = SavedFile::deserialize(deserializer)?;
        let mut builds: BTreeMap<String, Vec<SavedEntry>> = BTreeMap::new();
        for (item, entry) in file.builds {
            let list = match entry {
                SavedBuilds::One(entry) => vec![*entry],
                SavedBuilds::Many(list) => list,
            };
            if !list.is_empty() {
                builds.insert(item, list);
            }
        }
        // Give every build a stable id, unique in the file; keep ids already present.
        let max_existing = builds
            .values()
            .flatten()
            .map(|entry| entry.id)
            .max()
            .unwrap_or(0);
        let mut next_free = if max_existing == 0 {
            Some(1)
        } else {
            max_existing.checked_add(1)
        };
        let mut used = HashSet::new();
        for entry in builds.values_mut().flatten() {
            if entry.id != 0 && used.insert(entry.id) {
                continue;
            }
            let Some(id) = next_free else {
                continue;
            };
            entry.id = id;
            used.insert(id);
            next_free = id.checked_add(1);
        }
        let mut active = BTreeMap::new();
        for (item, entries) in &builds {
            let chosen = file
                .active_ids
                .get(item)
                .copied()
                .filter(|id| entries.iter().any(|entry| entry.id == *id))
                .or_else(|| {
                    file.active
                        .get(item)
                        .and_then(|index| entries.get(*index).map(|entry| entry.id))
                })
                .or_else(|| entries.first().map(|entry| entry.id));
            if let Some(id) = chosen {
                active.insert(item.clone(), id);
            }
        }
        let mut open = file.open.or(file.current);
        if open.as_ref().is_some_and(|item| !builds.contains_key(item)) {
            open = None;
        }
        let mut remembered: BTreeMap<Category, u64> = BTreeMap::new();
        for (category, value) in file.remembered {
            let chosen = match value {
                RememberedValue::Id(id) => builds
                    .values()
                    .flatten()
                    .any(|entry| entry.id == id && entry.build.category == category)
                    .then_some(id),
                RememberedValue::Item(item) => active
                    .get(&item)
                    .copied()
                    .filter(|id| {
                        builds.get(&item).is_some_and(|entries| {
                            entries
                                .iter()
                                .any(|entry| entry.id == *id && entry.build.category == category)
                        })
                    })
                    .or_else(|| {
                        builds.get(&item).and_then(|entries| {
                            entries
                                .iter()
                                .find(|entry| entry.build.category == category)
                                .map(|entry| entry.id)
                        })
                    }),
            };
            if let Some(id) = chosen {
                remembered.insert(category, id);
            }
        }
        // Migrate: the old current/open build is remembered for its category, so switching
        // category and back keeps it.
        if let Some(item) = &open
            && let Some(id) = active.get(item).copied()
            && let Some(entry) = builds
                .get(item)
                .and_then(|entries| entries.iter().find(|entry| entry.id == id))
        {
            remembered.entry(entry.build.category).or_insert(id);
        }
        // The next id is always one past the highest id on disk, so reloading never grows it.
        let highest = builds
            .values()
            .flatten()
            .map(|entry| entry.id)
            .max()
            .unwrap_or(0);
        let next_id = if highest == 0 {
            1
        } else {
            next_id_after(highest)
        };
        Ok(Self {
            category: file.category,
            open,
            active,
            remembered,
            next_id,
            builds,
            v1_checked: false,
        })
    }
}

/// A free name for a copy of a broken file, next to it.
fn broken_backup_path(dir: &Path) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let mut backup = dir.join(format!("{FILE}.broken-{stamp}"));
    let mut suffix = 1u32;
    while backup.exists() {
        backup = dir.join(format!("{FILE}.broken-{stamp}-{suffix}"));
        suffix += 1;
    }
    backup
}

/// Copy a broken file aside, reusing an identical copy when one is already there.
fn backup_broken(dir: &Path, path: &Path) -> Result<PathBuf, FreshError> {
    let bytes = fs::read(path).map_err(|error| FreshError::Backup(error.to_string()))?;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(&format!("{FILE}.broken-"))
                && !name.ends_with(".tmp")
                && fs::read(entry.path()).ok().as_deref() == Some(bytes.as_slice())
            {
                return Ok(entry.path());
            }
        }
    }
    let backup = broken_backup_path(dir);
    let name = backup.file_name().map_or_else(
        || format!("{FILE}.broken.tmp"),
        |name| format!("{}.tmp", name.to_string_lossy()),
    );
    let temp = dir.join(name);
    fs::write(&temp, &bytes).map_err(|error| FreshError::Backup(error.to_string()))?;
    fs::rename(&temp, &backup).map_err(|error| {
        let _ = fs::remove_file(&temp);
        FreshError::Backup(error.to_string())
    })?;
    Ok(backup)
}

/// Move an unreadable file aside without reading it, keeping its contents untouched so a fresh
/// `builds.json` can be written.
fn move_broken_aside(dir: &Path, path: &Path) -> Result<Option<PathBuf>, FreshError> {
    let backup = broken_backup_path(dir);
    match fs::rename(path, &backup) {
        Ok(()) => Ok(Some(backup)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(FreshError::Backup(error.to_string())),
    }
}

/// Keep the broken file aside and clear the way for a fresh one. An unreadable file is moved
/// without reading it; a readable one is copied and then removed.
fn fresh_start(dir: &Path, path: &Path, unreadable: bool) -> Result<Option<PathBuf>, FreshError> {
    if unreadable {
        return move_broken_aside(dir, path);
    }
    let backup = backup_broken(dir, path)?;
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(FreshError::Remove(error.to_string())),
    }
    Ok(Some(backup))
}

/// Whether `bytes` is a file in the old single-build shape: `current` at the top, or `builds`
/// holding one build object per item.
fn is_v1_format(bytes: &[u8]) -> bool {
    let Ok(serde_json::Value::Object(root)) = serde_json::from_slice::<serde_json::Value>(bytes)
    else {
        return false;
    };
    if root.contains_key("current") {
        return true;
    }
    matches!(
        root.get("builds"),
        Some(serde_json::Value::Object(builds))
            if builds.values().any(|value| value.is_object())
    )
}

/// Keep the old single-build file once as `builds.v1.json`; new-format files are left alone.
/// Written to a temporary file and renamed, so a failed copy never blocks a retry.
fn backup_old_format(dir: &Path, path: &Path) -> Result<(), StoreError> {
    let backup = dir.join(V1_FILE);
    if backup.exists()
        && let Ok(bytes) = fs::read(&backup)
        && is_v1_format(&bytes)
    {
        return Ok(());
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(StoreError::Backup(error.to_string())),
    };
    if !is_v1_format(&bytes) {
        return Ok(());
    }
    let temp = dir.join(format!("{V1_FILE}.tmp"));
    fs::write(&temp, bytes).map_err(|error| StoreError::Backup(error.to_string()))?;
    fs::rename(&temp, &backup).map_err(|error| StoreError::Backup(error.to_string()))?;
    Ok(())
}

/// Write `saved` unless the loaded file was broken, which must stay untouched. `Ok(false)` means
/// the write was skipped on purpose.
fn persist(dir: &Path, saved: &mut Saved, blocked: bool) -> Result<bool, StoreError> {
    if blocked {
        return Ok(false);
    }
    saved.save(dir)?;
    Ok(true)
}

impl Saved {
    fn load(dir: &Path) -> (Self, Option<StoreError>) {
        let path = dir.join(FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Err(error) => {
                let backup = backup_broken(dir, &path).ok();
                return (
                    Self::default(),
                    Some(StoreError::Broken {
                        backup: backup.map(|path| path.display().to_string()),
                        detail: error.to_string(),
                        unreadable: true,
                    }),
                );
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(saved) => (saved, None),
            Err(error) => {
                let backup = backup_broken(dir, &path).ok();
                (
                    Self::default(),
                    Some(StoreError::Broken {
                        backup: backup.map(|path| path.display().to_string()),
                        detail: error.to_string(),
                        unreadable: false,
                    }),
                )
            }
        }
    }

    /// Write atomically, keeping the old single-build file once as `builds.v1.json`. Blank builds
    /// stay in memory and are left out of the file until they gain content or a name.
    fn save(&mut self, dir: &Path) -> Result<(), StoreError> {
        let path = dir.join(FILE);
        if !self.v1_checked {
            backup_old_format(dir, &path)?;
            self.v1_checked = true;
        }
        let bytes = serde_json::to_vec_pretty(&self.persisted())
            .map_err(|error| StoreError::Write(error.to_string()))?;
        let temp = dir.join(format!("{FILE}.tmp"));
        fs::write(&temp, bytes).map_err(|error| StoreError::Write(error.to_string()))?;
        fs::rename(&temp, &path).map_err(|error| StoreError::Rename(error.to_string()))?;
        Ok(())
    }

    /// A copy for disk without blank builds (opening an item to look at it must not save one),
    /// with the open, active and remembered references kept only where a build remains.
    fn persisted(&self) -> Self {
        let builds: BTreeMap<String, Vec<SavedEntry>> = self
            .builds
            .iter()
            .filter_map(|(item, entries)| {
                let kept: Vec<SavedEntry> = entries
                    .iter()
                    .filter(|entry| !builds_list::is_blank(&entry.build))
                    .cloned()
                    .collect();
                (!kept.is_empty()).then(|| (item.clone(), kept))
            })
            .collect();
        let active = self
            .active
            .iter()
            .filter(|(item, id)| {
                builds
                    .get(*item)
                    .is_some_and(|entries| entries.iter().any(|entry| entry.id == **id))
            })
            .map(|(item, id)| (item.clone(), *id))
            .collect();
        let ids: HashSet<u64> = builds.values().flatten().map(|entry| entry.id).collect();
        let remembered = self
            .remembered
            .iter()
            .filter(|(_, id)| ids.contains(id))
            .map(|(category, id)| (*category, *id))
            .collect();
        let open = self
            .open
            .as_ref()
            .filter(|item| builds.contains_key(*item))
            .cloned();
        Self {
            category: self.category,
            open,
            active,
            remembered,
            next_id: self.next_id,
            builds,
            v1_checked: false,
        }
    }

    fn entries_of(&self, item: &str) -> &[SavedEntry] {
        self.builds.get(item).map_or(&[], Vec::as_slice)
    }

    fn entry(&self, item: &str, id: u64) -> Option<&SavedEntry> {
        self.builds.get(item)?.iter().find(|entry| entry.id == id)
    }

    fn entry_mut(&mut self, item: &str, id: u64) -> Option<&mut SavedEntry> {
        self.builds
            .get_mut(item)?
            .iter_mut()
            .find(|entry| entry.id == id)
    }

    fn entry_by_id(&self, id: u64) -> Option<(&str, &SavedEntry)> {
        self.builds.iter().find_map(|(item, entries)| {
            entries
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| (item.as_str(), entry))
        })
    }

    fn active_id(&self, item: &str) -> Option<u64> {
        let entries = self.builds.get(item)?;
        if entries.is_empty() {
            return None;
        }
        self.active
            .get(item)
            .copied()
            .filter(|id| entries.iter().any(|entry| entry.id == *id))
            .or_else(|| entries.first().map(|entry| entry.id))
    }

    /// Next stable id, never reusing one already in the file.
    fn fresh_id(&mut self) -> u64 {
        let max = self
            .builds
            .values()
            .flatten()
            .map(|entry| entry.id)
            .max()
            .unwrap_or(0);
        let floor = if max == 0 { 1 } else { next_id_after(max) };
        let mut id = self.next_id.max(floor).max(1);
        while self.builds.values().flatten().any(|entry| entry.id == id) {
            match id.checked_add(1) {
                Some(next) => id = next,
                None => break,
            }
        }
        self.next_id = next_id_after(id);
        id
    }
}

/// Merge builds edited in memory while the saved file was blocked into a freshly loaded file.
/// Clashing ids get fresh ones; the session's open, active and remembered ids follow the merge.
fn merge_pending(reloaded: &mut Saved, memory: &Saved) {
    let mut mapped: BTreeMap<(String, u64), u64> = BTreeMap::new();
    let mut brought = false;
    for (item, entries) in &memory.builds {
        for entry in entries {
            brought = true;
            let same_id = match reloaded.entry_mut(item, entry.id) {
                Some(existing) if existing.build == entry.build => {
                    existing.filled_from_game |= entry.filled_from_game;
                    true
                }
                _ => false,
            };
            if same_id {
                mapped.insert((item.clone(), entry.id), entry.id);
                continue;
            }
            if reloaded.entry(item, entry.id).is_none()
                && let Some(existing) = reloaded.builds.get(item).and_then(|entries| {
                    entries.iter().find(|existing| {
                        builds_list::same_build_contents(&existing.build, &entry.build)
                    })
                })
            {
                // The same build was already saved while the file was blocked: keep the saved id
                // instead of adding a duplicate.
                mapped.insert((item.clone(), entry.id), existing.id);
                continue;
            }
            let clash = reloaded
                .builds
                .values()
                .flatten()
                .any(|existing| existing.id == entry.id);
            let id = if clash {
                reloaded.fresh_id()
            } else {
                reloaded.next_id = reloaded.next_id.max(next_id_after(entry.id));
                entry.id
            };
            let entries = reloaded.builds.entry(item.clone()).or_default();
            entries.push(SavedEntry {
                id,
                build: entry.build.clone(),
                filled_from_game: entry.filled_from_game,
            });
            entries.sort_by_key(|entry| entry.id);
            mapped.insert((item.clone(), entry.id), id);
        }
    }
    if !brought {
        return;
    }
    for (item, old_id) in &memory.active {
        if let Some(new_id) = mapped.get(&(item.clone(), *old_id)) {
            reloaded.active.insert(item.clone(), *new_id);
        }
    }
    for (category, old_id) in &memory.remembered {
        if let Some((item, _)) = memory.entry_by_id(*old_id)
            && let Some(new_id) = mapped.get(&(item.to_owned(), *old_id))
        {
            reloaded.remembered.insert(*category, *new_id);
        }
    }
    if let Some(item) = &memory.open
        && let Some(old_id) = memory.active.get(item)
        && let Some(new_id) = mapped.get(&(item.clone(), *old_id))
    {
        reloaded.active.insert(item.clone(), *new_id);
        reloaded.open = Some(item.clone());
        reloaded.category = memory.category;
    }
    let highest = reloaded
        .builds
        .values()
        .flatten()
        .map(|entry| entry.id)
        .max()
        .unwrap_or(0);
    let floor = if highest == 0 {
        1
    } else {
        next_id_after(highest)
    };
    reloaded.next_id = reloaded.next_id.max(floor).max(1);
}

pub struct BuildsView {
    dir: PathBuf,
    backend: Shared,
    data: Option<Arc<BuildData>>,
    loading: bool,
    failed: Option<String>,
    saved: Saved,
    /// The category whose items the picker lists.
    category: Category,
    /// The open build's stable id in its item's saved builds.
    build_id: Option<u64>,
    /// The open warframe's or weapon's build, also kept in `saved`.
    build: Option<Build>,
    /// The open build's inline rename field, while renaming.
    rename: Option<Entity<TextField>>,
    /// The last deleted builds (up to five), newest last, for undo during the session.
    undo: builds_list::UndoStack,
    /// Why the saved file is unusable or the last write failed; cleared on a good write.
    store_error: Option<StoreError>,
    /// Why starting fresh over a broken file failed, kept alongside the broken state.
    fresh_error: Option<FreshError>,
    /// When the file was last written, for the subtle saved mark.
    saved_at: Option<Instant>,
    /// Counts successful writes so an old timer cannot clear a newer save's mark.
    saved_writes: u64,
    selected: SlotId,
    /// The arcane slot being edited, when one is: the library then offers arcanes.
    arcane_slot: Option<u8>,
    /// The Archon shard socket being edited, when one is.
    shard_slot: Option<u8>,
    /// Whether shards picked now are tauforged.
    tauforged: bool,
    /// Whether the stats count conditional arcanes as met; the Arsenal does not.
    conditional: bool,
    /// The narrow window's one visible section; wide windows show them all.
    pane: Pane,
    /// Whether the window is narrow enough for one section at a time, as the last render found.
    narrow: bool,
    /// The board column's scroller, so Page Up/Down can move it.
    board_scroll: ScrollHandle,
    item_search: Entity<TextField>,
    mod_search: Entity<TextField>,
    owned_only: bool,
    /// Mod names held in the synced inventory.
    owned: HashSet<String>,
    /// The frames' configs as the game holds them, from the last Full sync.
    game: GameBuilds,
    /// The equipped frame's `unique` and the config its loadout uses, from the same sync.
    equipped: Option<(String, usize)>,
    /// The weapons each frame is carried with in the saved loadouts, primary first, the
    /// equipped loadout's before the rest.
    arsenal: HashMap<String, Vec<String>>,
    /// Each frame's community builds as read, or why they could not be.
    community: HashMap<String, Result<Community, CommunityError>>,
    /// The frame whose community builds are being read now.
    asking: Option<String>,
    /// Which community build the recommendation aims at; `None` is their consensus.
    aim: Option<usize>,
    /// Whether the recommendation may suggest mods the synced inventory does not hold.
    aim_any: bool,
    proposal: Option<Proposal>,
    /// The stable id of the build the proposal was computed for.
    proposal_id: Option<u64>,
    /// Classes of the arsenal's weapons, read from the catalogue once.
    kinds: HashMap<String, WeaponKind>,
    /// Card art and portraits by URL, fetched once through `thumbs` and cached on disk.
    art: HashMap<String, Arc<Image>>,
    asked: RefCell<HashSet<String>>,
    thumbs: std::sync::mpsc::Sender<String>,
    /// A narrow window: cards drop the art strip and keep only a slim top bar.
    pub compact: bool,
    /// The board's and library's own UI state (filters, sorting, feedback); owned by
    /// `slots.rs`/`picker.rs`.
    picker: picker::PickerState,
    /// The stats panel's own UI state (expanded sections, attack shown); owned by `stats.rs`.
    stats_ui: stats::StatsState,
}

/// The sections a narrow window shows one at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Board,
    Library,
    Stats,
}

fn polarity_name(polarity: Polarity) -> &'static str {
    match polarity {
        Polarity::Madurai => "MADURAI",
        Polarity::Vazarin => "VAZARIN",
        Polarity::Naramon => "NARAMON",
        Polarity::Zenurik => "ZENURIK",
        Polarity::Unairu => "UNAIRU",
        Polarity::Penjaga => "PENJAGA",
        Polarity::Umbra => "UMBRA",
        Polarity::Universal => "UNIVERSAL",
    }
}

fn polarity_short(polarity: Option<Polarity>) -> &'static str {
    match polarity {
        Some(Polarity::Madurai) => "V",
        Some(Polarity::Vazarin) => "D",
        Some(Polarity::Naramon) => "—",
        Some(Polarity::Zenurik) => "=",
        Some(Polarity::Unairu) => "Y",
        Some(Polarity::Penjaga) => "P",
        Some(Polarity::Umbra) => "U",
        Some(Polarity::Universal) => "*",
        None => "·",
    }
}

/// A mod's or arcane's name in the app's language, else the English one.
fn shown_name(unique: &str, english: &str) -> String {
    crate::names::with_text(unique, |text| text.name.clone()).unwrap_or_else(|| english.to_owned())
}

/// A warframe's name in the app's language, else the English one.
fn shown_frame_name(frame: &FrameDef) -> String {
    shown_item_name(&frame.unique, &frame.name)
}

/// A warframe's or weapon's name in the app's language, else the English one.
fn shown_item_name(unique: &str, english: &str) -> String {
    crate::names::with_text(unique, |text| text.name.clone())
        .unwrap_or_else(|| crate::names::item(english))
}

/// The WFCD image file of a warframe or weapon, when it has one.
fn item_image<'a>(data: &'a BuildData, unique: &str) -> Option<&'a str> {
    data.frame(unique)
        .and_then(|frame| frame.image.as_deref())
        .or_else(|| {
            data.weapon(unique)
                .and_then(|weapon| weapon.image.as_deref())
        })
}

/// A mod's stat lines at `rank` in the app's language, else the English ones.
fn mod_lines(module: &ModDef, rank: u8) -> Vec<String> {
    let english = module
        .ranks
        .get(usize::from(rank))
        .map(|rank| rank.text.clone())
        .unwrap_or_default();
    crate::names::with_text(&module.unique, |text| {
        text.ranks
            .get(usize::from(rank))
            .filter(|lines| !lines.is_empty())
            .cloned()
    })
    .flatten()
    .unwrap_or(english)
}

/// An arcane's stat lines at `rank` in the app's language, else the English ones.
fn arcane_lines(arcane: &ArcaneDef, rank: u8) -> Vec<String> {
    let rank = rank.min(arcane.max_rank);
    let english = arcane
        .ranks
        .get(usize::from(rank))
        .map(|rank| rank.text.clone())
        .unwrap_or_default();
    crate::names::with_text(&arcane.unique, |text| {
        text.ranks
            .get(usize::from(rank))
            .filter(|lines| !lines.is_empty())
            .cloned()
    })
    .flatten()
    .unwrap_or(english)
}

/// Whether every word of `query` is in the normalized `haystack`.
fn words_match(haystack: &str, query: &str) -> bool {
    let query = crate::names::normalize(query);
    query.split_whitespace().all(|word| haystack.contains(word))
}

/// The English name, the item name and the uniqueName's own text, normalized.
fn search_haystack(english: &str, unique: &str) -> String {
    let mut hay = crate::names::searchable(english);
    crate::names::with_text(unique, |text| {
        hay.push(' ');
        hay.push_str(&crate::names::normalize(&text.name));
    });
    hay
}

fn slot_id(slot: SlotId) -> String {
    match slot {
        SlotId::Aura => "AURA".into(),
        SlotId::Exilus => "EXILUS".into(),
        SlotId::Stance => "STANCE".into(),
        SlotId::General(index) => format!("RANURA {}", index + 1),
    }
}

fn slot_label(slot: SlotId) -> String {
    match slot {
        SlotId::Aura => tr!("AURA", "AURA").into(),
        SlotId::Exilus => tr!("EXILUS", "EXILUS").into(),
        SlotId::Stance => tr!("POSTURA", "STANCE").into(),
        SlotId::General(index) => trf!("RANURA {}", "SLOT {}", index + 1),
    }
}

fn chip_base(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(10.))
        .py(px(6.))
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
}

fn chip_color(on: bool) -> u32 {
    if on {
        palette().touchstone
    } else {
        palette().platinum_dim
    }
}

fn store_error_text(error: &StoreError) -> String {
    match error {
        StoreError::Broken {
            backup: Some(backup),
            detail,
            ..
        } => trf!(
            "No se pudo leer builds.json y no se guardará encima; copia apartada en {backup}. ({detail})",
            "Could not read builds.json and it will not be overwritten; copy kept at {backup}. ({detail})"
        ),
        StoreError::Broken {
            backup: None,
            detail,
            ..
        } => trf!(
            "No se pudo leer builds.json y no se guardará encima. ({detail})",
            "Could not read builds.json and it will not be overwritten. ({detail})"
        ),
        StoreError::Backup(error) => trf!(
            "No se pudo copiar builds.json a builds.v1.json; no se guardó: {error}",
            "Could not copy builds.json to builds.v1.json; nothing was saved: {error}"
        ),
        StoreError::Write(error) => trf!(
            "No se pudo guardar la build: {error}",
            "Could not save the build: {error}"
        ),
        StoreError::Rename(error) => trf!(
            "No se pudo reemplazar builds.json: {error}",
            "Could not replace builds.json: {error}"
        ),
    }
}

fn fresh_error_text(error: &FreshError) -> String {
    match error {
        FreshError::Backup(error) => trf!(
            "No se pudo apartar builds.json para empezar de cero: {error}. Revisa los permisos de la carpeta de datos o mueve el archivo a mano.",
            "Could not move builds.json aside to start fresh: {error}. Check the data folder permissions or move the file by hand."
        ),
        FreshError::Remove(error) => trf!(
            "No se pudo quitar builds.json tras copiarlo: {error}. Muévelo a mano y pulsa EMPEZAR DE CERO.",
            "Could not remove builds.json after copying it: {error}. Move it by hand and press START FRESH."
        ),
    }
}

/// A chip label with a maximum width, ellipsized when it does not fit.
fn capped_label(label: impl Into<SharedString>, color: u32, max_width: f32) -> Div {
    div()
        .max_w(px(max_width))
        .truncate()
        .child(register(label, 9., color))
}

fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    chip_base(id, on).child(capped_label(label, chip_color(on), 260.))
}

/// A chip with the item's thumbnail before its label, when the image is ready.
fn item_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<Arc<Image>>,
    on: bool,
) -> Stateful<Div> {
    chip_base(id, on)
        .flex()
        .items_center()
        .gap(px(5.))
        .when_some(icon, |chip, icon| {
            chip.child(
                img(icon)
                    .size(px(16.))
                    .flex_none()
                    .object_fit(ObjectFit::Contain),
            )
        })
        .child(capped_label(label, chip_color(on), 220.))
}

/// Whether the theme draws on a light ground, where the black polarity icons read.
fn light_ground() -> bool {
    let well = palette().well;
    let (r, g, b) = ((well >> 16) & 0xff, (well >> 8) & 0xff, well & 0xff);
    r * 299 + g * 587 + b * 114 > 128 * 1000
}

fn percent(value: f32) -> String {
    format!("{:.0}%", value * 100.)
}
impl BuildsView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let item_search = cx.new(|cx| {
            TextField::translated("Buscar warframe o arma", "Search warframe or weapon", cx)
        });
        let mod_search =
            cx.new(|cx| TextField::translated("Buscar mod o atributo", "Search mod or stat", cx));
        cx.subscribe(&item_search, |_, _, _: &FieldEvent, cx| cx.notify())
            .detach();
        cx.subscribe(&mod_search, |_, _, _: &FieldEvent, cx| cx.notify())
            .detach();
        let (thumbs, answers) = crate::thumbs::start(dir.clone());
        cx.spawn(async move |this, cx| {
            while let Ok((url, bytes)) = answers.recv().await {
                let image = bytes.and_then(crate::thumbs::image);
                if this
                    .update(cx, |v, cx| {
                        if let Some(image) = image {
                            v.art.insert(url, image);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (saved, store_error) = Saved::load(&dir);
        let (build, build_id) = saved
            .open
            .as_deref()
            .and_then(|item| {
                let id = saved.active_id(item)?;
                let entry = saved.entry(item, id)?;
                Some((Some(entry.build.clone()), Some(id)))
            })
            .unwrap_or((None, None));
        // The restored category is the open build's; with no build, the last category picked.
        let category = build
            .as_ref()
            .map_or(saved.category, |build| build.category);
        let mut view = Self {
            dir,
            backend,
            data: None,
            loading: false,
            failed: None,
            saved,
            category,
            build_id,
            build,
            rename: None,
            undo: Default::default(),
            store_error,
            fresh_error: None,
            saved_at: None,
            saved_writes: 0,
            selected: SlotId::General(0),
            arcane_slot: None,
            shard_slot: None,
            tauforged: false,
            conditional: false,
            pane: Pane::Board,
            narrow: false,
            board_scroll: ScrollHandle::new(),
            item_search,
            mod_search,
            owned_only: false,
            owned: HashSet::new(),
            game: GameBuilds::default(),
            equipped: None,
            arsenal: HashMap::new(),
            community: HashMap::new(),
            asking: None,
            aim: None,
            aim_any: false,
            proposal: None,
            proposal_id: None,
            kinds: HashMap::new(),
            art: HashMap::new(),
            asked: RefCell::new(HashSet::new()),
            thumbs,
            compact: false,
            picker: Default::default(),
            stats_ui: Default::default(),
        };
        view.refresh(cx);
        view
    }

    /// Page Up/Down, Home and End on the board column. False for any other key.
    pub fn key_scroll(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let scrolled = key_scroll(&self.board_scroll, key);
        if scrolled {
            cx.notify();
        }
        scrolled
    }

    /// Load the mod data (from cache, downloading when stale) and the owned mods.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // Opening the tab again retries a broken saved file.
        if self
            .store_error
            .as_ref()
            .is_some_and(StoreError::blocks_writes)
        {
            self.retry_load(cx);
        }
        if self.loading {
            return;
        }
        self.loading = true;
        let (dir, backend) = (self.dir.clone(), self.backend.clone());
        let read = cx.background_spawn(async move {
            let data = data::refresh(&dir).map_err(|error| error.to_string());
            let owned = backend
                .view()
                .map(|view| {
                    view.collection()
                        .items()
                        .iter()
                        .filter(|item| {
                            matches!(
                                item.category(),
                                InventoryCategory::Mod | InventoryCategory::Arcane
                            ) && item.quantity() > 0
                        })
                        .map(|item| item.name().to_owned())
                        .collect::<HashSet<_>>()
                })
                .unwrap_or_default();
            let game = import::load(&dir);
            let equipped = {
                let backend = backend.lock();
                let loadouts = &backend.loadouts;
                loadouts
                    .current
                    .and_then(|slot| loadouts.get(slot))
                    .and_then(|preset| {
                        preset
                            .gear
                            .iter()
                            .find(|gear| gear.slot == crate::loadouts::Slot::Warframe)
                    })
                    .map(|gear| (gear.path.clone(), gear.config as usize))
            };
            let arsenal = {
                let backend = backend.lock();
                let loadouts = &backend.loadouts;
                let mut presets: Vec<&crate::loadouts::Preset> = loadouts.presets.iter().collect();
                // The equipped loadout first: what the frame is carried with now.
                presets.sort_by_key(|preset| Some(preset.slot) != loadouts.current);
                let mut arsenal: HashMap<String, Vec<String>> = HashMap::new();
                for preset in presets {
                    use crate::loadouts::Slot;
                    let Some(frame) = preset.gear.iter().find(|gear| gear.slot == Slot::Warframe)
                    else {
                        continue;
                    };
                    let weapons = arsenal.entry(frame.path.clone()).or_default();
                    for slot in [Slot::Primary, Slot::Secondary, Slot::Melee] {
                        if let Some(gear) = preset.gear.iter().find(|gear| gear.slot == slot)
                            && !weapons.contains(&gear.path)
                        {
                            weapons.push(gear.path.clone());
                        }
                    }
                }
                arsenal
            };
            (data, owned, game, equipped, arsenal)
        });
        cx.spawn(async move |this, cx| {
            let (data, owned, game, equipped, arsenal) = read.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match data {
                    Ok(data) => {
                        v.data = Some(Arc::new(data));
                        v.failed = None;
                    }
                    Err(error) => {
                        log::warn!("builds: no se pudieron cargar los datos de mods: {error}");
                        v.failed = Some(error);
                    }
                }
                v.owned = owned;
                v.game = game;
                v.equipped = equipped;
                v.arsenal = arsenal;
                // Legacy builds imported before arcanes and shards were read get them once from
                // the game config; the per-entry flag keeps a later removal from coming back.
                let (checked, filled) = fill_saved_once(&mut v.saved, &v.game);
                if checked {
                    if let (Some(build), Some(id)) = (v.build.as_ref(), v.build_id)
                        && let Some(entry) = v.saved.entry(&build.item, id)
                    {
                        v.build = Some(entry.build.clone());
                    }
                    if filled {
                        v.proposal = None;
                        v.proposal_id = None;
                    }
                    v.store();
                    v.saved_at = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Load the open item's active build from `saved` into the view.
    fn restore_open(&mut self) {
        let (build, build_id) = self
            .saved
            .open
            .as_deref()
            .and_then(|item| {
                let id = self.saved.active_id(item)?;
                let entry = self.saved.entry(item, id)?;
                Some((Some(entry.build.clone()), Some(id)))
            })
            .unwrap_or((None, None));
        self.category = build
            .as_ref()
            .map_or(self.saved.category, |build| build.category);
        self.build = build;
        self.build_id = build_id;
        self.selected = SlotId::General(0);
        self.arcane_slot = None;
        self.shard_slot = None;
        self.tauforged = false;
        self.proposal = None;
        self.proposal_id = None;
        self.aim = None;
        self.rename = None;
    }

    /// Try the saved file again after a broken read or parse.
    fn retry_load(&mut self, cx: &mut Context<Self>) {
        if !self
            .store_error
            .as_ref()
            .is_some_and(StoreError::blocks_writes)
        {
            return;
        }
        let (mut saved, error) = Saved::load(&self.dir);
        match error {
            Some(error) => {
                self.store_error = Some(error);
                self.fresh_error = None;
            }
            None => {
                merge_pending(&mut saved, &self.saved);
                self.saved = saved;
                self.store_error = None;
                self.fresh_error = None;
                self.restore_open();
                // Write the merged session edits; a failed write leaves its error visible.
                self.store();
            }
        }
        cx.notify();
    }

    /// Keep the broken copy and start a fresh `builds.json` from the session's in-memory state.
    fn start_fresh(&mut self, cx: &mut Context<Self>) {
        let unreadable = match self.store_error.as_ref() {
            Some(StoreError::Broken { unreadable, .. }) => *unreadable,
            _ => return,
        };
        let path = self.dir.join(FILE);
        let backup = match fresh_start(&self.dir, &path, unreadable) {
            Ok(backup) => backup,
            Err(error) => {
                self.fresh_error = Some(error);
                cx.notify();
                return;
            }
        };
        if let Some(backup) = backup
            && let Some(StoreError::Broken { backup: slot, .. }) = self.store_error.as_mut()
        {
            *slot = Some(backup.display().to_string());
        }
        self.fresh_error = None;
        self.store_error = None;
        self.store();
        cx.notify();
    }

    /// Save the open build and state, and say whether the file was actually written. A file that
    /// loaded broken is never written over; a write or rename error keeps the old file and is
    /// kept in `store_error` for the view to word.
    fn store(&mut self) -> bool {
        self.saved.category = self.category;
        if let Some(build) = &self.build {
            let id = self.build_id.unwrap_or_default();
            let item = build.item.clone();
            let category = build.category;
            if let Some(entry) = self.saved.entry_mut(&item, id) {
                entry.build = build.clone();
            } else {
                let entries = self.saved.builds.entry(item.clone()).or_default();
                entries.push(SavedEntry {
                    id,
                    build: build.clone(),
                    filled_from_game: true,
                });
                entries.sort_by_key(|entry| entry.id);
            }
            self.saved.active.insert(item.clone(), id);
            self.saved.remembered.insert(category, id);
            self.saved.open = Some(item);
        } else {
            self.saved.open = None;
        }
        let blocked = self
            .store_error
            .as_ref()
            .is_some_and(StoreError::blocks_writes);
        match persist(&self.dir, &mut self.saved, blocked) {
            Ok(true) => {
                self.store_error = None;
                self.saved_at = Some(Instant::now());
                self.saved_writes = self.saved_writes.wrapping_add(1);
                true
            }
            Ok(false) => {
                self.saved_at = None;
                false
            }
            Err(error) => {
                self.store_error = Some(error);
                self.saved_at = None;
                false
            }
        }
    }

    /// Save and show the subtle saved mark, clearing it a moment later; a failure shows the
    /// stored error instead.
    fn commit(&mut self, cx: &mut Context<Self>) {
        if !self.store() {
            cx.notify();
            return;
        }
        let writes = self.saved_writes;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_MARK).await;
            let _ = this.update(cx, |view, cx| {
                if view.saved_writes == writes {
                    view.saved_at = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn slot(&self, slot: SlotId) -> Option<&Slotted> {
        self.build.as_ref()?.slot(slot)
    }

    fn slot_mut(build: &mut Build, slot: SlotId) -> Option<&mut Option<Slotted>> {
        build.slot_mut(slot)
    }

    fn forma_mut(build: &mut Build, slot: SlotId) -> Option<&mut Option<Polarity>> {
        build.forma_mut(slot)
    }

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Build)) {
        // A proposal is made against the build as it was.
        self.proposal = None;
        self.proposal_id = None;
        if let Some(build) = self.build.as_mut() {
            change(build);
            self.commit(cx);
            cx.notify();
        }
    }

    fn put(&mut self, unique: String, max_rank: u8, cx: &mut Context<Self>) {
        let slot = self.selected;
        self.edit(cx, |build| {
            if let Some(place) = Self::slot_mut(build, slot) {
                *place = Some(Slotted {
                    unique,
                    rank: max_rank,
                });
            }
        });
        // The next empty general slot is the likely next target.
        if let (SlotId::General(_), Some(build)) = (slot, self.build.as_ref())
            && let Some(free) = build.general.iter().position(Option::is_none)
        {
            self.selected = SlotId::General(free as u8);
        }
    }
}

impl Render for BuildsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.saved_at.is_some_and(|at| at.elapsed() >= SAVE_MARK) {
            self.saved_at = None;
        }
        let viewport = f32::from(window.viewport_size().width);
        let content = content_width(viewport);
        // Wide enough, the library sits beside the board, each in its own column with its own
        // scroll. Narrower, one section shows at a time under a switch, in one scroll. Either
        // way no scroller sits inside another: GPUI moves every scroller under the pointer.
        let side = content >= 900.;
        let narrow_page = compact(viewport);
        self.narrow = !side;
        self.compact = content < 640.;
        let library_width = if side {
            (content * 0.4).clamp(340., 700.)
        } else {
            content
        };
        let board = if side {
            content - library_width - 24.
        } else {
            content
        }
        .min(900.);
        let min_card = if self.compact { 92. } else { 128. };
        let columns = if board >= 4. * min_card + 3. * 10. + 4. * 6. {
            4
        } else {
            2
        };
        let card = ((board - 10. * (columns as f32 - 1.) - 6. * columns as f32) / columns as f32)
            .clamp(min_card, 200.);

        let board_scroll = self.board_scroll.clone();
        let column = move |inner: Div| {
            div()
                .id("build-board")
                .track_scroll(&board_scroll)
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scroll()
                .child(inner)
        };
        let mut sheet = div()
            .flex()
            .flex_col()
            .gap(px(if narrow_page { 10. } else { 14. }))
            .pb(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .justify_between()
                    .gap(px(18.))
                    .child(title("Builds", if narrow_page { 22. } else { 30. }))
                    .when(!narrow_page, |row| {
                        row.child(div().max_w(px(460.)).child(prose(tr!(
                            "Arrastra los mods de la biblioteca a las ranuras, o entre ranuras para cambiarlos de sitio; suelta uno en la biblioteca para quitarlo. Todo se calcula aquí, sin tocar el juego.",
                            "Drag mods from the library to the slots, or between slots to move them; drop one on the library to remove it. Everything is computed here, without touching the game."
                        ))))
                    }),
            );
        if let Some(error) = &self.store_error {
            let mut banner = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .p(px(8.))
                .bg(rgb(palette().well))
                .border_1()
                .border_color(rgb(palette().oxblood))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.))
                        .child(prose(store_error_text(error))),
                );
            if let Some(fresh) = &self.fresh_error {
                banner = banner.child(div().w_full().child(prose(fresh_error_text(fresh))));
            }
            if error.blocks_writes() {
                banner = banner
                    .child(
                        stamp("store-retry", tr!("REINTENTAR", "RETRY"))
                            .on_click(cx.listener(|v, _, _, cx| v.retry_load(cx))),
                    )
                    .child(
                        stamp("store-fresh", tr!("EMPEZAR DE CERO", "START FRESH"))
                            .on_click(cx.listener(|v, _, _, cx| v.start_fresh(cx))),
                    );
            }
            sheet = sheet.child(banner);
        }
        let Some(data) = self.data.clone() else {
            let note = match &self.failed {
                Some(error) => trf!(
                    "No se pudieron descargar los datos de warframes, armas y mods: {error}",
                    "Could not download warframe, weapon and mod data: {error}"
                ),
                None => tr!(
                    "Cargando los datos de warframes, armas y mods…",
                    "Loading warframe, weapon and mod data…"
                )
                .into(),
            };
            return column(sheet.child(prose(note))).into_any_element();
        };
        sheet = sheet.child(self.categories(cx));
        sheet = sheet.child(self.item_picker(&data, content, cx));
        if let Some(undo) = self.undo_row(&data, cx) {
            sheet = sheet.child(undo);
        }
        let Some(build) = self.build.clone() else {
            return column(sheet.child(prose(tr!(
                "Busca un warframe o un arma para empezar su build.",
                "Search for a warframe or weapon to start its build."
            ))))
            .into_any_element();
        };
        let frame = data.frame(&build.item).cloned();
        let weapon = data.weapon(&build.item).cloned();
        if frame.is_none() && weapon.is_none() {
            return column(sheet.child(prose(tr!(
                "El objeto de esta build ya no está en los datos. Elige otro.",
                "The item of this build is no longer in the data. Choose another."
            ))))
            .into_any_element();
        }
        let reactor = build.reactor;
        let picture = item_image(&data, &build.item).map(str::to_owned);
        let item_name = frame
            .as_ref()
            .map(shown_frame_name)
            .or_else(|| {
                weapon
                    .as_ref()
                    .map(|weapon| shown_item_name(&weapon.unique, &weapon.name))
            })
            .unwrap_or_else(|| shown_item_name(&build.item, ""));
        let mut head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(if narrow_page { 10. } else { 18. }))
            .when_some(self.art(picture.as_deref()), |head, portrait| {
                head.child(
                    img(portrait)
                        .size(px(if narrow_page { 40. } else { 64. }))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(mark(
                item_name,
                if narrow_page { 18. } else { 26. },
                palette().platinum,
            ))
            .child(
                chip("reactor", build.category.doubler().to_uppercase(), reactor).on_click(
                    cx.listener(move |v, _, _, cx| v.edit(cx, |build| build.reactor = !reactor)),
                ),
            )
            .child(
                stamp("clear-build", tr!("Vaciar build", "Clear build")).on_click(cx.listener(
                    |v, _, _, cx| {
                        v.edit(cx, |build| {
                            let mut fresh = Build::new(build.category, build.item.clone());
                            fresh.name = build.name.clone();
                            fresh.reactor = build.reactor;
                            *build = fresh;
                        })
                    },
                )),
            );
        if let Some(frame) = &frame
            && !frame.abilities.is_empty()
            && !narrow_page
        {
            head = head.child(register(
                frame.abilities.join(" · ").to_uppercase(),
                9.,
                palette().platinum_deep,
            ));
        }
        if let Some(weapon) = &weapon
            && !narrow_page
        {
            head = head.child(register(
                format!(
                    "{} · {}",
                    weapon.class.to_uppercase(),
                    trf!("MAESTRÍA {}", "MASTERY {}", weapon.mastery)
                ),
                9.,
                palette().platinum_deep,
            ));
        }
        sheet = sheet.child(head);
        sheet = sheet.child(self.build_bar(&build, cx));
        if let Some(configs) = self.game_configs(&build.item, cx) {
            sheet = sheet.child(configs);
        }
        if !build.category.is_weapon() {
            sheet = sheet.child(self.recommend_panel(&data, &build, cx));
        }
        let board_width = grid_width_for(card, columns).max(board.min(content));
        let stats_width = board_width.min(content);
        if side {
            let (board_column, _) =
                self.board_column(&data, &build, card, columns, board.min(content), cx);
            let stats = self.stats_panel(&data, &build, stats_width, cx);
            let (library, cards) = self.library_panel(&data, &build, library_width, cx);
            // The library's cards scroll on their own, beside the board's column: siblings, not
            // nested, and both as tall as the pane.
            let library = library.child(
                div()
                    .id("build-library-cards")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(cards),
            );
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .gap(px(24.))
                .child(column(sheet.child(board_column).child(stats)))
                .child(library)
                .into_any_element();
        }
        // One section at a time, under a switch; only the visible pane is built.
        let pane = self.pane;
        let switch = div().flex().flex_wrap().gap(px(6.)).children(
            [
                (
                    Pane::Board,
                    "TABLERO".to_string(),
                    tr!("TABLERO", "BOARD").to_string(),
                ),
                (
                    Pane::Library,
                    format!("BIBLIOTECA · {}", self.target_id()),
                    trf!("BIBLIOTECA · {}", "LIBRARY · {}", self.target_label()),
                ),
                (
                    Pane::Stats,
                    "ESTADÍSTICAS".to_string(),
                    tr!("ESTADÍSTICAS", "STATS").to_string(),
                ),
            ]
            .into_iter()
            .map(|(target, id, label)| {
                chip(
                    SharedString::from(format!("build-pane-{id}")),
                    label,
                    pane == target,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.pane = target;
                    cx.notify()
                }))
            }),
        );
        sheet = sheet.child(switch);
        sheet = match pane {
            Pane::Board => {
                let (board_column, _) =
                    self.board_column(&data, &build, card, columns, board.min(content), cx);
                sheet.child(board_column)
            }
            Pane::Library => {
                let (library, cards) = self.library_panel(&data, &build, library_width, cx);
                sheet.child(library.child(cards))
            }
            Pane::Stats => {
                let stats = self.stats_panel(&data, &build, stats_width, cx);
                sheet.child(stats)
            }
        };
        column(sheet).into_any_element()
    }
}

/// The width of a board's mod grid at `columns` columns of cards `card` wide.
fn grid_width_for(card: f32, columns: usize) -> f32 {
    card * columns as f32 + 6. * columns as f32 + 10. * (columns as f32 - 1.)
}

impl BuildsView {
    /// The board column: the slot grid, its controls and any capacity or slot issues.
    #[allow(clippy::too_many_arguments)]
    fn board_column(
        &self,
        data: &BuildData,
        build: &Build,
        card: f32,
        columns: usize,
        max_width: f32,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let capacity = calc::capacity(build, data);
        let issues = calc::issues(build, data);
        let (grid, grid_width) = self.board_grid(data, build, capacity.as_ref(), card, columns, cx);
        let board_width = grid_width.max(max_width);
        let arcane_slot = self
            .arcane_slot
            .filter(|index| usize::from(*index) < build.category.arcane_slots());
        let shard_slot = self
            .shard_slot
            .filter(|_| build.category.shard_sockets() > 0);
        let mut board_column = div()
            .w(px(board_width))
            .max_w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(grid)
            .child(match (arcane_slot, shard_slot) {
                (Some(index), _) => self.arcane_controls(data, index, cx),
                (None, Some(index)) => self.shard_controls(index, cx),
                (None, None) => self.slot_controls(data, cx),
            });
        if !issues.is_empty() {
            let mut list = div().flex().flex_col().gap(px(4.));
            for issue in &issues {
                list = list.child(register(issue_text(issue), 9., palette().oxblood));
            }
            board_column = board_column.child(list);
        }
        (board_column, board_width)
    }
}

/// Check every legacy saved entry once against the game configs: fill arcanes and shards the
/// first time and mark the entry so a later removal sticks. Entries whose item has no game configs
/// are left unchecked until a sync provides them. Returns `(any entry was checked, any build was
/// filled)`.
fn fill_saved_once(saved: &mut Saved, game: &GameBuilds) -> (bool, bool) {
    let mut checked = false;
    let mut filled = false;
    for entry in saved.builds.values_mut().flatten() {
        if entry.filled_from_game || game.configs(&entry.build.item).is_empty() {
            continue;
        }
        if fill_from_game(&mut entry.build, game) {
            filled = true;
        }
        entry.filled_from_game = true;
        checked = true;
    }
    (checked, filled)
}

/// Give a build with no arcanes and no shards those of the game config it was imported from: the
/// one with exactly its mods. Fills only what is empty, so nothing the player set is overwritten.
fn fill_from_game(build: &mut Build, game: &GameBuilds) -> bool {
    if build.arcanes.iter().any(Option::is_some) || build.shards.iter().any(Option::is_some) {
        return false;
    }
    let Some(config) = game.configs(&build.item).iter().find(|config| {
        let theirs = &config.build;
        theirs.general == build.general
            && theirs.aura == build.aura
            && theirs.exilus == build.exilus
            && theirs.stance == build.stance
    }) else {
        return false;
    };
    let (arcanes, shards) = (config.build.arcanes.clone(), config.build.shards.clone());
    if arcanes.iter().all(Option::is_none) && shards.iter().all(Option::is_none) {
        return false;
    }
    build.arcanes = arcanes;
    build.shards = shards;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: &str = "/Lotus/Powersuits/Wisp/WispPrime";

    #[::core::prelude::v1::test]
    fn old_saved_builds_load_as_warframe_builds() {
        let saved = r#"{
            "current": "/Lotus/Powersuits/Wisp/WispPrime",
            "builds": {
                "/Lotus/Powersuits/Wisp/WispPrime": {
                    "name": "",
                    "frame": "/Lotus/Powersuits/Wisp/WispPrime",
                    "reactor": true,
                    "aura": null,
                    "exilus": null,
                    "general": [null,null,null,null,null,null,null,null],
                    "forma_aura": null,
                    "forma_exilus": null,
                    "forma_general": [null,null,null,null,null,null,null,null]
                }
            }
        }"#;
        let loaded: Saved = serde_json::from_str(saved).unwrap();
        assert_eq!(loaded.category, Category::Warframe);
        assert_eq!(loaded.open.as_deref(), Some(FRAME));
        let entries = loaded.entries_of(FRAME);
        assert_eq!(entries.len(), 1);
        assert_ne!(entries[0].id, 0);
        assert_eq!(entries[0].build.category, Category::Warframe);
        assert_eq!(entries[0].build.item, FRAME);
        assert!(entries[0].build.reactor);
        assert_eq!(loaded.active_id(FRAME), Some(entries[0].id));
        // The old current build is remembered for its category by id.
        assert_eq!(
            loaded.remembered.get(&Category::Warframe),
            Some(&entries[0].id)
        );
        let again = serde_json::to_string(&loaded).unwrap();
        let back: Saved = serde_json::from_str(&again).unwrap();
        assert_eq!(back.open.as_deref(), Some(FRAME));
        assert_eq!(back.entries_of(FRAME), entries);
        assert_eq!(back.active_id(FRAME), Some(entries[0].id));
        assert_eq!(back.category, Category::Warframe);
    }

    #[::core::prelude::v1::test]
    fn a_broken_file_is_kept_aside_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let broken = b"{ not valid json";
        fs::write(&path, broken).unwrap();
        let (mut saved, error) = Saved::load(dir.path());
        let error = error.expect("the parse error is reported");
        assert!(error.blocks_writes());
        let first_backup = error_backup(&error);
        let backup = first_backup.as_ref().expect("a broken copy is kept");
        assert!(backup.contains("builds.json.broken-"));
        assert_eq!(fs::read(backup).unwrap(), broken);
        // Reading again finds the same broken copy instead of making another one.
        let (_, second) = Saved::load(dir.path());
        match second.expect("still broken") {
            StoreError::Broken { backup, .. } => assert_eq!(&backup, &first_backup),
            other => panic!("unexpected error: {other:?}"),
        }
        let copies = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("builds.json.broken-")
            })
            .count();
        assert_eq!(copies, 1);
        assert!(saved.builds.is_empty());
        assert!(matches!(
            persist(dir.path(), &mut saved, error.blocks_writes()),
            Ok(false)
        ));
        assert_eq!(fs::read(&path).unwrap(), broken);
        assert!(!dir.path().join(V1_FILE).exists());
    }

    fn error_backup(error: &StoreError) -> Option<String> {
        match error {
            StoreError::Broken { backup, .. } => backup.clone(),
            _ => None,
        }
    }

    #[::core::prelude::v1::test]
    fn first_new_format_save_backs_up_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let old = r#"{"current":null,"builds":{}}"#;
        fs::write(&path, old).unwrap();
        let (mut saved, error) = Saved::load(dir.path());
        assert!(error.is_none());
        saved.save(dir.path()).unwrap();
        let backup = dir.path().join(V1_FILE);
        assert_eq!(fs::read_to_string(&backup).unwrap(), old);
        let written = fs::read_to_string(&path).unwrap();
        assert_ne!(written, old);
        assert!(serde_json::from_str::<Saved>(&written).is_ok());
        saved.save(dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            old,
            "the v1 backup is written once"
        );
    }

    #[::core::prelude::v1::test]
    fn v1_backup_only_copies_old_format_and_retries_a_partial_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let previous = r#"{"category":"warframe","active":{},"builds":{}}"#;
        fs::write(&path, previous).unwrap();
        let (mut saved, error) = Saved::load(dir.path());
        assert!(error.is_none());
        saved.save(dir.path()).unwrap();
        assert!(
            !dir.path().join(V1_FILE).exists(),
            "a new-format file is not copied to v1"
        );

        let old = r#"{"current":null,"builds":{}}"#;
        fs::write(&path, old).unwrap();
        fs::write(dir.path().join(V1_FILE), "{partial").unwrap();
        let (mut saved, error) = Saved::load(dir.path());
        assert!(error.is_none());
        saved.save(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join(V1_FILE)).unwrap(), old);
        assert!(!dir.path().join(format!("{V1_FILE}.tmp")).exists());
    }

    #[::core::prelude::v1::test]
    fn several_named_builds_per_item_round_trip() {
        let mut saved = Saved::default();
        let item = "/Lotus/Weapons/Tenno/Melee/PrimeNikana".to_string();
        let first = Build::new(Category::Melee, item.clone());
        let mut second = first.clone();
        second.name = "Crítico".to_string();
        second.reactor = true;
        let first_id = saved.fresh_id();
        let second_id = saved.fresh_id();
        let entries = vec![
            SavedEntry {
                id: first_id,
                build: first.clone(),
                filled_from_game: false,
            },
            SavedEntry {
                id: second_id,
                build: second.clone(),
                filled_from_game: false,
            },
        ];
        saved.builds.insert(item.clone(), entries.clone());
        saved.active.insert(item.clone(), second_id);
        saved.open = Some(item.clone());
        saved.category = Category::Melee;
        saved.remembered.insert(Category::Melee, second_id);
        let json = serde_json::to_string(&saved).unwrap();
        let mut back: Saved = serde_json::from_str(&json).unwrap();
        assert_eq!(back.category, Category::Melee);
        assert_eq!(back.open.as_deref(), Some(item.as_str()));
        assert_eq!(back.active_id(&item), Some(second_id));
        assert_eq!(back.entries_of(&item), entries.as_slice());
        assert_eq!(back.remembered.get(&Category::Melee), Some(&second_id));
        assert_eq!(back.next_id, second_id + 1);
        // Reloading again does not grow next_id.
        let again: Saved = serde_json::from_str(&serde_json::to_string(&back).unwrap()).unwrap();
        assert_eq!(again.next_id, second_id + 1);
        assert_ne!(back.fresh_id(), second_id);
    }

    #[::core::prelude::v1::test]
    fn retry_merge_keeps_in_memory_edits_with_fresh_ids_on_clash() {
        let item = "/Lotus/Powersuits/Wisp/WispPrime".to_string();
        let mut reloaded = Saved::default();
        let mut disk = Build::new(Category::Warframe, item.clone());
        disk.name = "Disco".to_string();
        let disk_id = reloaded.fresh_id();
        reloaded.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id: disk_id,
                build: disk,
                filled_from_game: true,
            }],
        );
        reloaded.active.insert(item.clone(), disk_id);
        reloaded.open = Some(item.clone());
        reloaded.category = Category::Warframe;
        reloaded.remembered.insert(Category::Warframe, disk_id);

        let mut memory = Saved::default();
        let mut edited = Build::new(Category::Warframe, item.clone());
        edited.name = "Sesión".to_string();
        let old_id = memory.fresh_id();
        assert_eq!(
            old_id, disk_id,
            "the session id clashes with the reloaded file"
        );
        memory.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id: old_id,
                build: edited,
                filled_from_game: true,
            }],
        );
        memory.active.insert(item.clone(), old_id);
        memory.open = Some(item.clone());
        memory.category = Category::Warframe;
        memory.remembered.insert(Category::Warframe, old_id);

        merge_pending(&mut reloaded, &memory);
        let entries = reloaded.entries_of(&item);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, disk_id);
        assert_eq!(entries[0].build.name, "Disco");
        let session = entries
            .iter()
            .find(|entry| entry.build.name == "Sesión")
            .unwrap();
        assert_ne!(session.id, disk_id);
        assert_eq!(reloaded.active_id(&item), Some(session.id));
        assert_eq!(reloaded.open.as_deref(), Some(item.as_str()));
        assert_eq!(
            reloaded.remembered.get(&Category::Warframe),
            Some(&session.id)
        );
        assert_eq!(reloaded.next_id, session.id + 1);
    }

    #[::core::prelude::v1::test]
    fn unreadable_original_blocks_the_v1_migration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        fs::create_dir(&path).unwrap();
        let error = backup_old_format(dir.path(), &path).expect_err("read failure blocks save");
        assert!(matches!(error, StoreError::Backup(_)));
        assert!(!dir.path().join(V1_FILE).exists());
        let mut fresh = Saved::default();
        assert!(matches!(fresh.save(dir.path()), Err(StoreError::Backup(_))));
        assert!(path.is_dir());
        assert!(!dir.path().join(format!("{FILE}.tmp")).exists());
    }

    #[::core::prelude::v1::test]
    fn legacy_active_index_migrates_to_the_build_id() {
        let saved = r#"{
            "category": "melee",
            "open": "/Lotus/Weapons/Tenno/Melee/PrimeNikana",
            "active": {"/Lotus/Weapons/Tenno/Melee/PrimeNikana": 1},
            "remembered": {"melee": "/Lotus/Weapons/Tenno/Melee/PrimeNikana"},
            "builds": {"/Lotus/Weapons/Tenno/Melee/PrimeNikana": [
                {"name": "A", "frame": "/Lotus/Weapons/Tenno/Melee/PrimeNikana", "reactor": false,
                 "aura": null, "exilus": null,
                 "general": [null,null,null,null,null,null,null,null],
                 "forma_aura": null, "forma_exilus": null,
                 "forma_general": [null,null,null,null,null,null,null,null],
                 "category": "melee"},
                {"name": "B", "frame": "/Lotus/Weapons/Tenno/Melee/PrimeNikana", "reactor": false,
                 "aura": null, "exilus": null,
                 "general": [null,null,null,null,null,null,null,null],
                 "forma_aura": null, "forma_exilus": null,
                 "forma_general": [null,null,null,null,null,null,null,null],
                 "category": "melee"}
            ]}
        }"#;
        let loaded: Saved = serde_json::from_str(saved).unwrap();
        let item = "/Lotus/Weapons/Tenno/Melee/PrimeNikana";
        let entries = loaded.entries_of(item);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].build.name, "A");
        assert_eq!(entries[1].build.name, "B");
        assert_eq!(loaded.active_id(item), Some(entries[1].id));
        assert_eq!(
            loaded.remembered.get(&Category::Melee),
            Some(&entries[1].id),
            "an old remembered item becomes its active build id"
        );
        assert_eq!(loaded.next_id, entries[1].id + 1);
    }

    #[::core::prelude::v1::test]
    fn retry_merges_and_persists_the_pending_edits() {
        let dir = tempfile::tempdir().unwrap();
        let item = FRAME.to_string();
        let mut disk = Saved::default();
        let mut saved_elsewhere = Build::new(Category::Warframe, item.clone());
        saved_elsewhere.name = "Disco".to_string();
        let disk_id = disk.fresh_id();
        disk.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id: disk_id,
                build: saved_elsewhere,
                filled_from_game: true,
            }],
        );
        disk.active.insert(item.clone(), disk_id);
        disk.open = Some(item.clone());
        disk.save(dir.path()).unwrap();

        let mut memory = Saved::default();
        let mut edited = Build::new(Category::Warframe, item.clone());
        edited.name = "Sesión".to_string();
        let old_id = memory.fresh_id();
        memory.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id: old_id,
                build: edited,
                filled_from_game: true,
            }],
        );
        memory.active.insert(item.clone(), old_id);
        memory.open = Some(item.clone());

        // What retry_load does: reload, merge, then write through store()/persist().
        let (mut reloaded, error) = Saved::load(dir.path());
        assert!(error.is_none());
        merge_pending(&mut reloaded, &memory);
        persist(dir.path(), &mut reloaded, false).unwrap();

        let (written, error) = Saved::load(dir.path());
        assert!(error.is_none());
        let entries = written.entries_of(&item);
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|entry| entry.build.name == "Disco"));
        let session = entries
            .iter()
            .find(|entry| entry.build.name == "Sesión")
            .expect("the edited build was written");
        assert_eq!(written.open.as_deref(), Some(item.as_str()));
        assert_eq!(written.active_id(&item), Some(session.id));
    }

    #[::core::prelude::v1::test]
    fn legacy_builds_are_filled_from_the_game_only_once() {
        let item = FRAME.to_string();
        let mut build = Build::new(Category::Warframe, item.clone());
        build.general[0] = Some(Slotted {
            unique: "/Lotus/Upgrades/Mods/Warframe/AvatarStrengthMod".into(),
            rank: 5,
        });
        let mut config = build.clone();
        config.arcanes[0] = Some(Slotted {
            unique: "/Lotus/Upgrades/CosmeticEnhancers/Utility/ArcaneEnergize".into(),
            rank: 5,
        });
        config.shards[0] =
            Some("/Lotus/Upgrades/Invigorations/ArchonCrystalUpgrades/ArchonCrystalUpgradeWarframeAbilityStrength".into());
        let mut game = GameBuilds::default();
        game.frames.insert(
            item.clone(),
            vec![GameConfig {
                index: 0,
                build: config,
            }],
        );

        let mut saved = Saved::default();
        let id = saved.fresh_id();
        saved.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id,
                build,
                filled_from_game: false,
            }],
        );
        let (checked, filled) = fill_saved_once(&mut saved, &game);
        assert!(checked && filled);
        let entry = &mut saved.builds.get_mut(&item).unwrap()[0];
        assert!(entry.filled_from_game);
        assert!(entry.build.arcanes[0].is_some());
        assert!(entry.build.shards[0].is_some());

        // The player removes them: a later refresh must not bring them back.
        entry.build.arcanes = Default::default();
        entry.build.shards = Default::default();
        let (checked, filled) = fill_saved_once(&mut saved, &game);
        assert!(!checked && !filled);
        let entry = &saved.entries_of(&item)[0];
        assert!(entry.build.arcanes[0].is_none());
        assert!(entry.build.shards[0].is_none());
    }

    #[::core::prelude::v1::test]
    fn fresh_start_moves_an_unreadable_file_aside_without_reading_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("inside"), b"kept").unwrap();
        let (_, error) = Saved::load(dir.path());
        let error = error.expect("read failure is reported");
        assert!(matches!(
            error,
            StoreError::Broken {
                unreadable: true,
                ..
            }
        ));
        let backup = fresh_start(dir.path(), &path, true)
            .expect("an unreadable file can be moved aside")
            .expect("a backup path");
        assert!(!path.exists());
        assert!(backup.is_dir());
        assert_eq!(fs::read(backup.join("inside")).unwrap(), b"kept");
        let mut saved = Saved::default();
        saved.save(dir.path()).unwrap();
        assert!(path.is_file());
    }

    #[::core::prelude::v1::test]
    fn fresh_start_copies_a_broken_file_and_clears_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let broken = b"{ not valid json";
        fs::write(&path, broken).unwrap();
        let (_, error) = Saved::load(dir.path());
        assert!(matches!(
            error,
            Some(StoreError::Broken {
                unreadable: false,
                ..
            })
        ));
        let backup = fresh_start(dir.path(), &path, false)
            .unwrap()
            .expect("a backup path");
        assert!(!path.exists());
        assert_eq!(fs::read(&backup).unwrap(), broken);
    }

    #[::core::prelude::v1::test]
    fn retry_merge_skips_identical_contents_already_saved() {
        let item = FRAME.to_string();
        let mut reloaded = Saved::default();
        let mut disk_build = Build::new(Category::Warframe, item.clone());
        disk_build.name = "Config A".to_string();
        let disk_id = reloaded.fresh_id();
        reloaded.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id: disk_id,
                build: disk_build.clone(),
                filled_from_game: true,
            }],
        );
        reloaded.active.insert(item.clone(), disk_id);

        let mut memory = Saved::default();
        let mut same = disk_build;
        same.name = "Config A 2".to_string();
        // A fresh session allocated other ids before importing the same config.
        let _first = memory.fresh_id();
        let memory_id = memory.fresh_id();
        memory.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id: memory_id,
                build: same,
                filled_from_game: true,
            }],
        );
        memory.active.insert(item.clone(), memory_id);

        merge_pending(&mut reloaded, &memory);
        let entries = reloaded.entries_of(&item);
        assert_eq!(entries.len(), 1, "the same contents are not duplicated");
        assert_eq!(entries[0].id, disk_id);
        assert_eq!(reloaded.active_id(&item), Some(disk_id));
    }

    #[::core::prelude::v1::test]
    fn blank_builds_stay_in_memory_and_are_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let item = FRAME.to_string();
        let other = "/Lotus/Powersuits/Nova/Nova".to_string();
        let mut saved = Saved::default();
        let blank_id = saved.fresh_id();
        let named_id = saved.fresh_id();
        let mut named = Build::new(Category::Warframe, other.clone());
        named.name = "Con nombre".to_string();
        saved.builds.insert(
            item.clone(),
            vec![SavedEntry {
                id: blank_id,
                build: Build::new(Category::Warframe, item.clone()),
                filled_from_game: true,
            }],
        );
        saved.builds.insert(
            other.clone(),
            vec![SavedEntry {
                id: named_id,
                build: named,
                filled_from_game: true,
            }],
        );
        saved.active.insert(item.clone(), blank_id);
        saved.open = Some(item.clone());
        saved.save(dir.path()).unwrap();

        let (loaded, error) = Saved::load(dir.path());
        assert!(error.is_none());
        assert_eq!(loaded.entries_of(&item).len(), 0);
        assert_eq!(loaded.entries_of(&other).len(), 1);
        assert_eq!(loaded.open, None);
        assert_eq!(loaded.active_id(&other), Some(named_id));
        assert_eq!(saved.entries_of(&item).len(), 1, "still held in memory");
    }
}
