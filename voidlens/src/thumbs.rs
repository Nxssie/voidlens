//! Item thumbnails for the register, as the Tauri collection showed them.
//!
//! The cached warframe.market item list (`catalog/market.json`) already names every item's
//! 128 px thumbnail. Each one is fetched once from warframe.market's static assets, kept under
//! `thumbs/`, and read from disk afterwards. A missing thumbnail costs a silhouette, never a stall.

use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};

const ASSETS: &str = "https://warframe.market/static/assets/";
const MAX_BYTES: u64 = 512 * 1024;
const USER_AGENT: &str = concat!("vigia/", env!("CARGO_PKG_VERSION"));

#[derive(Deserialize)]
struct Items {
    data: Vec<Item>,
}
#[derive(Deserialize)]
struct Item {
    slug: String,
    i18n: Names,
}
#[derive(Deserialize)]
struct Names {
    en: Option<English>,
}
#[derive(Deserialize)]
struct English {
    name: String,
    thumb: Option<String>,
}

/// Item name -> (slug, thumbnail path under the static assets).
fn index(dir: &Path) -> Option<HashMap<String, (String, String)>> {
    let bytes = fs::read(dir.join("catalog/market.json")).ok()?;
    let items: Items = serde_json::from_slice(&bytes).ok()?;
    let map = items
        .data
        .into_iter()
        .filter_map(|item| {
            let en = item.i18n.en?;
            // The slug names the cache file, so it may only hold what a slug holds.
            let safe = !item.slug.is_empty()
                && item
                    .slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            Some((en.name, (item.slug, en.thumb?))).filter(|_| safe)
        })
        .collect::<HashMap<_, _>>();
    (!map.is_empty()).then_some(map)
}

fn fetch(client: &reqwest::blocking::Client, thumb: &str) -> Option<Vec<u8>> {
    let response = client.get(format!("{ASSETS}{thumb}")).send().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    response.take(MAX_BYTES + 1).read_to_end(&mut body).ok()?;
    (body.len() as u64 <= MAX_BYTES && body.starts_with(b"\x89PNG")).then_some(body)
}

/// A thumbnail answer: the item name with its PNG bytes, if it has one.
pub type Answers = async_channel::Receiver<(String, Option<Vec<u8>>)>;

/// Start the loader. Send item names to the returned sender; each answer is the name with its
/// PNG bytes, or `None` when the item has no thumbnail.
pub fn start(dir: PathBuf) -> (mpsc::Sender<String>, Answers) {
    let (requests, rx) = mpsc::channel::<String>();
    let (tx, answers) = async_channel::unbounded();
    thread::Builder::new()
        .name("thumbs".into())
        .spawn(move || {
            let cache = dir.join("thumbs");
            let _ = fs::create_dir_all(&cache);
            let client = reqwest::blocking::Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .build()
                .ok();
            let mut items = None;
            while let Ok(name) = rx.recv() {
                if items.is_none() {
                    items = index(&dir);
                }
                let bytes =
                    items
                        .as_ref()
                        .and_then(|items| items.get(&name))
                        .and_then(|(slug, thumb)| {
                            let path = cache.join(format!("{slug}.png"));
                            if let Ok(bytes) = fs::read(&path) {
                                return Some(bytes);
                            }
                            let bytes = fetch(client.as_ref()?, thumb)?;
                            let tmp = cache.join(format!(".{slug}.tmp"));
                            if fs::write(&tmp, &bytes).is_ok() {
                                let _ = fs::rename(tmp, path);
                            }
                            // A static asset host, but still someone else's server.
                            thread::sleep(Duration::from_millis(120));
                            Some(bytes)
                        });
                if tx.send_blocking((name, bytes)).is_err() {
                    break;
                }
            }
        })
        .expect("No se pudo iniciar el lector de miniaturas");
    (requests, answers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_keeps_safe_slugs_with_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("catalog")).unwrap();
        fs::write(
            dir.path().join("catalog/market.json"),
            br#"{"data":[
              {"slug":"kronen_prime_handle","i18n":{"en":{"name":"Kronen Prime Handle","thumb":"items/images/en/thumbs/k.png"}}},
              {"slug":"../evil","i18n":{"en":{"name":"Evil","thumb":"x.png"}}},
              {"slug":"no_thumb","i18n":{"en":{"name":"No Thumb"}}}
            ]}"#,
        )
        .unwrap();
        let index = index(dir.path()).unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!(
            index["Kronen Prime Handle"],
            (
                "kronen_prime_handle".to_owned(),
                "items/images/en/thumbs/k.png".to_owned()
            )
        );
    }
}
