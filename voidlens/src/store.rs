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
    Ok(base.join("vigia"))
}
fn db(dir: &Path) -> Result<Connection> {
    Ok(Connection::open(dir.join("collection.sqlite3"))?)
}
pub fn init(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    db(dir)?.execute_batch("CREATE TABLE IF NOT EXISTS parts(name TEXT PRIMARY KEY, quantity INTEGER NOT NULL CHECK(quantity BETWEEN 0 AND 4294967295));")?;
    Ok(())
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
            "vigia [--import RUTA_SQLITE | --set NOMBRE CANTIDAD | --catalog | --prices | --capture-check | --replay-check | --loadouts]"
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

#[cfg(test)]
mod tests {
    use super::*;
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
