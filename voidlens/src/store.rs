use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use warframe_acquisition::{
    CollectionPriceCache, PriceTable, RelicsRunHttp, dump_is_current, latest_dump,
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn data_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .context("Falta HOME")?;
    let dir = base.join("voidlens");
    adopt_legacy(&base.join("vigia"), &dir);
    adopt_legacy_database(&dir);
    Ok(dir)
}

/// The app's own database: the synced inventory, market state and, without a keyring, the token.
pub const DATABASE: &str = "voidlens.sqlite3";

/// The database kept TennoScope's file name until the rename. It moves over once, with its WAL
/// and shared-memory files, so the next open finds every committed row under the new name.
fn adopt_legacy_database(dir: &Path) {
    let new = dir.join(DATABASE);
    let old = dir.join("tennoscope.sqlite3");
    if new.exists() || !old.is_file() {
        return;
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let from = dir.join(format!("tennoscope.sqlite3{suffix}"));
        if from.exists() {
            let _ = fs::rename(from, dir.join(format!("{DATABASE}{suffix}")));
        }
    }
    let _ = fs::rename(old, new);
}

/// The app was called Vigía before. Its folder moves over whole on the first start under the new
/// name, so settings, the collection, caches and reports carry on; the old log keeps its history.
fn adopt_legacy(old: &Path, dir: &Path) {
    if dir.exists() || !old.is_dir() {
        return;
    }
    if fs::rename(old, dir).is_err() {
        return;
    }
    let logs = dir.join("logs");
    for (from, to) in [
        ("vigia.log", "voidlens.log"),
        ("vigia.log.1", "voidlens.log.1"),
    ] {
        let _ = fs::rename(logs.join(from), logs.join(to));
    }
}
fn db(dir: &Path) -> Result<Connection> {
    Ok(Connection::open(dir.join("collection.sqlite3"))?)
}
pub fn init(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    restrict(dir)?;
    db(dir)?.execute_batch("CREATE TABLE IF NOT EXISTS parts(name TEXT PRIMARY KEY, quantity INTEGER NOT NULL CHECK(quantity BETWEEN 0 AND 4294967295));")?;
    Ok(())
}
/// The folder holds the synced inventory, loadouts, the log and possibly the warframe.market token:
/// only the player's user may enter it. Applied on every start, so a folder an older build made
/// with the default mode is tightened too.
fn restrict(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).with_context(|| {
        format!(
            "No se pudieron restringir los permisos de {}",
            dir.display()
        )
    })
}
pub fn parts(dir: &Path) -> Result<Vec<(String, u32)>> {
    let db = db(dir)?;
    let mut statement = db.prepare("SELECT name, quantity FROM parts ORDER BY name")?;
    Ok(statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
pub fn set(dir: &Path, name: &str, count: u32) -> Result<()> {
    if name.trim().is_empty() || name.len() > 180 || name.contains(char::is_control) {
        bail!("Nombre de pieza inválido")
    }
    db(dir)?.execute("INSERT INTO parts VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET quantity=excluded.quantity",(name.trim(),count))?;
    Ok(())
}
/// Make the register match a synced inventory: every part it does not list goes to zero, and
/// every part it lists takes the synced count. Manual edits last until the next sync.
pub fn replace_synced(dir: &Path, parts: &[(String, u32)]) -> Result<()> {
    let mut db = db(dir)?;
    let tx = db.transaction()?;
    tx.execute("UPDATE parts SET quantity=0", [])?;
    for (name, quantity) in parts {
        tx.execute(
            "INSERT INTO parts VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET quantity=excluded.quantity",
            (name, quantity),
        )?;
    }
    tx.commit()?;
    Ok(())
}
fn import(dir: &Path, source: &Path) -> Result<usize> {
    let from = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut query = from.prepare(
        "SELECT name, SUM(quantity) FROM inventory
        WHERE category='prime_part' OR (category='blueprint' AND name LIKE '% Prime %')
        GROUP BY name HAVING SUM(quantity)>0",
    )?;
    let mut dest = db(dir)?;
    let tx = dest.transaction()?;
    let mut inserted = 0;
    for row in query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))? {
        inserted += tx.execute(
            "INSERT INTO parts VALUES(?1,?2) ON CONFLICT(name) DO NOTHING",
            row?,
        )?;
    }
    tx.commit()?;
    Ok(inserted)
}
pub fn prices(dir: &Path) -> Result<PriceTable> {
    let cache = CollectionPriceCache::new(dir);
    let cached = cache.load_cached();
    if let Some(table) = cached.as_ref()
        && dump_is_current(table.dump_date(), now())
    {
        return Ok(cached.unwrap());
    }
    if let Some(client) = RelicsRunHttp::new()
        && let Ok(table) = latest_dump(&client, now())
    {
        cache
            .store_table(&table)
            .map_err(|_| anyhow::anyhow!("No se pudieron guardar los precios"))?;
        return Ok(table);
    }
    cached.context("Sin precios · comprueba la red y actualiza")
}
pub fn command(dir: &Path) -> Result<bool> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => return Ok(false),
        ["--import", path] => println!("{} piezas importadas", import(dir, Path::new(path))?),
        ["--set", name, quantity] => set(dir, name, quantity.parse()?)?,
        ["--catalog"] => {
            let c = crate::catalog::load(dir, &warframe_acquisition::RequestPacer::new())?;
            println!(
                "{} recompensas · {} reliquias",
                c.entries.len(),
                c.relics.relic_count()
            )
        }
        ["--prices"] => {
            let p = prices(dir)?;
            println!("{} precios · {}", p.len(), p.dump_date())
        }
        ["--replay-check"] => crate::check_replay(dir)?,
        ["--relics"] => relics_check(dir)?,
        ["--varzia"] => varzia_check(dir)?,
        ["--loadouts"] => {
            let shared = crate::backend::Shared::open(dir)?;
            crate::backend::install_items(&shared, crate::backend::load_items(dir)?);
            match crate::backend::sync(dir, &shared) {
                crate::backend::SyncOutcome::Synced { .. } => {}
                crate::backend::SyncOutcome::Refused(why) => anyhow::bail!(why),
                crate::backend::SyncOutcome::Failed(why) => anyhow::bail!(why),
            }
            let loadouts = shared.lock().loadouts.clone();
            for preset in &loadouts.presets {
                let mark = if loadouts.current == Some(preset.slot) {
                    "*"
                } else {
                    " "
                };
                println!("{mark} {} | {}", preset.label(), preset.weapons());
            }
            println!("{} configuraciones", loadouts.presets.len());
        }
        ["--capture-check"] => {
            let mut reader = crate::reward_capture::GameCapture::new();
            let frames = reader.capture_candidates().map_err(anyhow::Error::msg)?;
            let f = &frames[0];
            anyhow::ensure!(
                f.image
                    .as_bytes()
                    .chunks_exact(4)
                    .any(|p| p[0] > 25 || p[1] > 25 || p[2] > 25),
                "Captura vacía"
            );
            println!(
                "Warframe · {} × {} · captura en memoria",
                f.rect.width, f.rect.height
            )
        }
        ["--help"] => println!(
            "voidlens [--import RUTA_SQLITE | --set NOMBRE CANTIDAD | --catalog | --prices | --capture-check | --replay-check | --loadouts | --relics | --varzia]"
        ),
        _ => bail!("Opción desconocida. Usa --help"),
    }
    Ok(true)
}
pub fn history(
    dir: &Path,
    http: &warframe_acquisition::PriceHistoryHttp,
    name: &str,
) -> Result<Option<warframe_acquisition::PriceHistory>> {
    let slug = warframe_acquisition::market_slug(name);
    let db = db(dir)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS histories(slug TEXT PRIMARY KEY, updated INTEGER, body TEXT)",
    )?;
    let cached = db.query_row(
        "SELECT body FROM histories WHERE slug=? AND updated>=?",
        (&slug, now().saturating_sub(21600)),
        |row| row.get::<_, String>(0),
    );
    if let Ok(raw) = cached
        && let Ok(history) = serde_json::from_str(&raw)
    {
        return Ok(history);
    }
    let result = http
        .fetch(&slug)
        .map_err(|_| anyhow::anyhow!("Mercado no disponible"))?;
    db.execute(
        "INSERT OR REPLACE INTO histories VALUES(?,?,?)",
        (&slug, now(), serde_json::to_string(&result)?),
    )?;
    Ok(result)
}

/// Varzia's rotation against the saved inventory, and the sets she sold before.
fn varzia_check(dir: &Path) -> Result<()> {
    use crate::{varzia, varzia_view};
    let schedule = varzia::load(dir).context("Sin rotación de Varzia")?;
    let shared = crate::backend::Shared::open(dir)?;
    if let Ok(items) = crate::backend::load_items(dir) {
        crate::backend::install_items(&shared, items);
    }
    let board = varzia_view::board(dir, &shared, &schedule)
        .context("Sin tabla de reliquias en catalog/relics.json")?;
    if let Some((rotation, cards)) = &board.current {
        println!(
            "{} · hasta {} · {} Aya",
            rotation.offer.label(),
            rotation.end,
            board.aya
        );
        for card in cards {
            println!("{} x{}", card.name, card.held);
            for line in card.lines.iter().filter(|line| line.lacking) {
                println!("    falta {} ({}%)", line.name, line.chance);
            }
        }
    }
    if let Some(next) = &board.next {
        println!("Después: {} desde {}", next.offer.label(), next.start);
    }
    for (past, cards) in &board.past {
        println!(
            "{:<20} {} · {} veces · {} reliquias · faltan {}",
            past.frames.join(" + "),
            past.runs[0].0,
            past.runs.len(),
            cards.len(),
            varzia_view::lacking(cards)
        );
    }
    Ok(())
}

/// The planner's top rows from the saved inventory, and the pool of the last fissure in EE.log.
fn relics_check(dir: &Path) -> Result<()> {
    use crate::relic_plan::{self, Market, PlanSort, Table};
    let table = Table::load(dir).context("Sin tabla de reliquias en catalog/relics.json")?;
    let shared = crate::backend::Shared::open(dir)?;
    crate::backend::install_cached_prices(dir, &shared);
    let market = Market {
        prices: shared.lock().core.collection_prices(),
        ducats: crate::catalog::cached_ducats(dir),
    };
    let holdings = shared
        .view()
        .map(|view| {
            view.collection()
                .items()
                .iter()
                .filter(|item| item.category() == warframe_domain::Category::Relic)
                .map(|item| (item.id().to_owned(), item.quantity()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut rows = relic_plan::plan(&table, &holdings, &market);
    relic_plan::sort(&mut rows, PlanSort::Platinum);
    for row in rows.iter().take(12) {
        let best = row.rewards.first();
        println!(
            "{:<14} {:<11} x{:<3} {:>6}p {:>4.0}d  mejor {} {:?}p  rad {:?}  venta {:?}{}",
            row.name,
            row.refinement.name(),
            row.count,
            relic_plan::plat(row.platinum),
            row.ducats,
            best.map_or("-", |b| b.reward.name.as_str()),
            best.and_then(|b| b.platinum),
            row.radiant.map(relic_plan::plat),
            row.price,
            if row.vaulted { " BOVEDA" } else { "" }
        );
    }
    println!(
        "{} pilas de reliquias valoradas de {}",
        rows.len(),
        holdings.len()
    );
    let log = std::fs::read(crate::ee_log::resolved().0).unwrap_or_default();
    // The last mission that loaded any relic.
    let (mut squad, mut current): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for line in String::from_utf8_lossy(&log).lines() {
        if crate::mission::parse_load(line).is_some() {
            current.clear();
        }
        if let Some(path) = relic_plan::loaded_projection(line)
            && current.len() < 4
        {
            current.push(path.to_owned());
            squad = current.clone();
        }
    }
    match relic_plan::squad_pool(&table, &squad, &market) {
        Some(pool) => {
            println!(
                "pool: {} · mejor carta ~{}p",
                pool.relics.join(", "),
                relic_plan::plat(pool.best_pick)
            );
            for line in pool.lines.iter().take(5) {
                println!(
                    "  {:<40} {:>5.1}% {:?}p {:?}d {:?}",
                    line.name, line.chance, line.platinum, line.ducats, line.rarity
                );
            }
        }
        None => println!("pool: ninguna reliquia en la última misión del log"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_old_vigia_folder_moves_over_once() {
        let base = std::env::temp_dir().join(format!("voidlens-adopt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (old, dir) = (base.join("vigia"), base.join("voidlens"));
        fs::create_dir_all(old.join("logs")).unwrap();
        fs::write(old.join("settings.json"), "{}").unwrap();
        fs::write(old.join("logs/vigia.log"), "x").unwrap();
        adopt_legacy(&old, &dir);
        assert!(!old.exists());
        assert!(dir.join("settings.json").exists());
        assert!(dir.join("logs/voidlens.log").exists());
        // A second start finds the new folder and leaves a reappeared old one alone.
        fs::create_dir_all(&old).unwrap();
        adopt_legacy(&old, &dir);
        assert!(old.exists());
        fs::remove_dir_all(&base).unwrap();
    }

    use super::*;
    #[test]
    fn init_closes_the_folder_to_other_users() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("voidlens");
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
        init(&dir)?;
        assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o777, 0o700);
        Ok(())
    }
    #[test]
    fn import_is_optional_idempotent_and_preserves_edits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        init(dir)?;
        let source = dir.join("old.db");
        Connection::open(&source)?.execute_batch("CREATE TABLE inventory(name TEXT,category TEXT,quantity INTEGER);
        INSERT INTO inventory VALUES('A','prime_part',1),('A','prime_part',2),('B Prime Blueprint','blueprint',2),('C','mod',7);")?;
        assert_eq!(import(dir, &source)?, 2);
        assert_eq!(parts(dir)?[0], ("A".into(), 3));
        set(dir, "A", 1)?;
        assert_eq!(import(dir, &source)?, 0);
        fs::remove_file(source)?;
        assert_eq!(parts(dir)?[0].1, 1);
        Ok(())
    }
}
