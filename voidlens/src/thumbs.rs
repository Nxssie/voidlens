//! Item thumbnails for the register, as the Tauri collection showed them.
//!
//! The cached warframe.market item list (`catalog/market.json`) already names every item's
//! 128 px thumbnail. Each one is fetched once from warframe.market's static assets, kept under
//! `thumbs/`, and read from disk afterwards. A missing thumbnail costs a silhouette, never a stall.
//!
//! A request may also be an item's own image URL, as the synced inventory names it: the WFCD
//! item images on GitHub, kept under `thumbs/wfcd/`. No other host is fetched from.

use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};

const ASSETS: &str = "https://warframe.market/static/assets/";
const MAX_BYTES: u64 = 512 * 1024;
/// The WFCD item images: the only URLs the loader follows.
const WFCD_IMAGES: &str = "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/img/";
/// The wiki's white and black polarity icons, the only wiki files the loader follows.
const WIKI_IMAGES: &str = "https://wiki.warframe.com/images/";
/// WFCD's art is full-size, not a 128 px thumbnail.
const MAX_URL_BYTES: u64 = 2 * 1024 * 1024;
const USER_AGENT: &str = concat!("voidlens/", env!("CARGO_PKG_VERSION"));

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
            safe.then_some((en.name, (item.slug, en.thumb?)))
        })
        .collect::<HashMap<_, _>>();
    (!map.is_empty()).then_some(map)
}

fn fetch(client: &reqwest::blocking::Client, url: &str, max: u64) -> Option<Vec<u8>> {
    let response = client.get(url).send().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    response.take(max + 1).read_to_end(&mut body).ok()?;
    (body.len() as u64 <= max && format(&body).is_some()).then_some(body)
}

/// The image format of fetched bytes, from their magic number.
pub fn format(bytes: &[u8]) -> Option<gpui::ImageFormat> {
    if bytes.starts_with(b"\x89PNG") {
        Some(gpui::ImageFormat::Png)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(gpui::ImageFormat::Jpeg)
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(gpui::ImageFormat::Webp)
    } else {
        None
    }
}

/// An answer's bytes as an image the window can draw.
pub fn image(bytes: Vec<u8>) -> Option<std::sync::Arc<gpui::Image>> {
    let format = format(&bytes)?;
    Some(std::sync::Arc::new(gpui::Image::from_bytes(format, bytes)))
}

/// The cache file name for a WFCD image URL, or `None` for any other URL. The name lands in a
/// path, so it may only hold what a file name safely holds.
fn wfcd_file(url: &str) -> Option<&str> {
    let file = url.strip_prefix(WFCD_IMAGES)?;
    let safe = !file.is_empty()
        && !file.starts_with('.')
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    safe.then_some(file)
}

/// The polarity a wiki icon URL names (`Madurai` from `Madurai_Pol%28xWhite%29.png`) and whether
/// it asks for the dark (`xBlack`) icon, when the URL is exactly one of those icons and nothing
/// else.
fn polarity_icon(url: &str) -> Option<(&str, bool)> {
    let file = url.strip_prefix(WIKI_IMAGES)?;
    let (name, dark) = match file.strip_suffix("_Pol%28xWhite%29.png") {
        Some(name) => (name, false),
        None => (file.strip_suffix("_Pol%28xBlack%29.png")?, true),
    };
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic())).then_some((name, dark))
}

/// The white icon redrawn in near-black, alpha untouched. The wiki has black twins of only a few
/// polarities, at other sizes, so the dark set is made from the white one: same glyphs, all eight.
fn darkened(white: &[u8]) -> Option<Vec<u8>> {
    let mut icon = image::load_from_memory_with_format(white, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    for pixel in icon.pixels_mut() {
        pixel.0[..3].copy_from_slice(&[0x16, 0x20, 0x22]);
    }
    let mut png = Vec::new();
    icon.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

/// Read a cached file, or fetch it once and keep it.
fn cached(
    client: Option<&reqwest::blocking::Client>,
    path: PathBuf,
    url: &str,
    max: u64,
) -> Option<Vec<u8>> {
    if let Ok(bytes) = fs::read(&path) {
        return Some(bytes);
    }
    let bytes = fetch(client?, url, max)?;
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, &bytes).is_ok() {
        let _ = fs::rename(tmp, path);
    }
    // A static asset host, but still someone else's server.
    thread::sleep(Duration::from_millis(120));
    Some(bytes)
}

/// The image for a request: a wiki polarity icon, a WFCD image URL or an item name. Without a
/// client only what is already on disk is answered.
fn resolve(
    dir: &Path,
    client: Option<&reqwest::blocking::Client>,
    items: &mut Option<HashMap<String, (String, String)>>,
    name: &str,
) -> Option<Vec<u8>> {
    let cache = dir.join("thumbs");
    if let Some((polarity, dark)) = polarity_icon(name) {
        let folder = cache.join("polarity");
        let _ = fs::create_dir_all(&folder);
        let path = folder.join(format!("{polarity}-dark.png"));
        if dark && let Ok(bytes) = fs::read(&path) {
            return Some(bytes);
        }
        let white = cached(
            client,
            folder.join(format!("{polarity}.png")),
            &format!("{WIKI_IMAGES}{polarity}_Pol%28xWhite%29.png"),
            MAX_BYTES,
        );
        if !dark {
            return white;
        }
        let png = darkened(&white?)?;
        let _ = fs::write(&path, &png);
        Some(png)
    } else if name.starts_with("https://") {
        let file = wfcd_file(name)?;
        let _ = fs::create_dir_all(cache.join("wfcd"));
        cached(client, cache.join("wfcd").join(file), name, MAX_URL_BYTES)
    } else {
        if items.is_none() {
            *items = index(dir);
        }
        let (slug, thumb) = items.as_ref()?.get(name)?;
        cached(
            client,
            cache.join(format!("{slug}.png")),
            &format!("{ASSETS}{thumb}"),
            MAX_BYTES,
        )
    }
}

/// A thumbnail answer: the item name with its PNG bytes, if it has one.
pub type Answers = async_channel::Receiver<(String, Option<Vec<u8>>)>;

/// Start the loader. Send item names or WFCD image URLs to the returned sender; each answer is
/// the request with its image bytes, or `None` when there is no image.
///
/// What is already on disk is answered first, before any download, so a page of cached art
/// never waits behind one that still has to be fetched.
pub fn start(dir: PathBuf) -> (mpsc::Sender<String>, Answers) {
    let (requests, rx) = mpsc::channel::<String>();
    let (tx, answers) = async_channel::unbounded();
    thread::Builder::new()
        .name("thumbs".into())
        .spawn(move || {
            let _ = fs::create_dir_all(dir.join("thumbs"));
            let client = reqwest::blocking::Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .build()
                .ok();
            let mut items = None;
            let mut downloads = VecDeque::new();
            loop {
                if downloads.is_empty() {
                    match rx.recv() {
                        Ok(name) => downloads.push_back(name),
                        Err(_) => break,
                    }
                }
                downloads.extend(rx.try_iter());
                let mut left = VecDeque::with_capacity(downloads.len());
                for name in downloads.drain(..) {
                    match resolve(&dir, None, &mut items, &name) {
                        Some(bytes) => {
                            if tx.send_blocking((name, Some(bytes))).is_err() {
                                return;
                            }
                        }
                        None => left.push_back(name),
                    }
                }
                downloads = left;
                if let Some(name) = downloads.pop_front() {
                    let bytes = resolve(&dir, client.as_ref(), &mut items, &name);
                    if tx.send_blocking((name, bytes)).is_err() {
                        return;
                    }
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
    fn only_the_wiki_polarity_icons_are_followed() {
        assert_eq!(
            polarity_icon("https://wiki.warframe.com/images/Madurai_Pol%28xWhite%29.png"),
            Some(("Madurai", false))
        );
        assert_eq!(
            polarity_icon("https://wiki.warframe.com/images/Vazarin_Pol%28xBlack%29.png"),
            Some(("Vazarin", true))
        );
        assert_eq!(
            polarity_icon("https://wiki.warframe.com/images/../x_Pol%28xWhite%29.png"),
            None
        );
        assert_eq!(
            polarity_icon("https://wiki.warframe.com/images/Other.png"),
            None
        );
        assert_eq!(
            polarity_icon("https://example.com/Madurai_Pol%28xWhite%29.png"),
            None
        );
    }

    #[test]
    fn a_dark_icon_keeps_the_white_one_s_shape() {
        let mut white = image::RgbaImage::new(2, 1);
        white.put_pixel(0, 0, image::Rgba([255, 255, 255, 200]));
        let mut png = Vec::new();
        white
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let dark = image::load_from_memory(&darkened(&png).unwrap())
            .unwrap()
            .into_rgba8();
        assert_eq!(dark.get_pixel(0, 0).0, [0x16, 0x20, 0x22, 200]);
        assert_eq!(dark.get_pixel(1, 0).0[3], 0);
    }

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

    #[test]
    fn without_a_client_only_the_disk_answers() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("thumbs/wfcd")).unwrap();
        fs::write(dir.path().join("thumbs/wfcd/nova.png"), b"\x89PNG\r\n").unwrap();
        let mut items = None;
        let cached = format!("{WFCD_IMAGES}nova.png");
        let missing = format!("{WFCD_IMAGES}mag.png");
        assert_eq!(
            resolve(dir.path(), None, &mut items, &cached).as_deref(),
            Some(&b"\x89PNG\r\n"[..])
        );
        assert_eq!(resolve(dir.path(), None, &mut items, &missing), None);
    }

    #[test]
    fn only_safe_wfcd_image_urls_are_followed() {
        assert_eq!(
            wfcd_file(&format!("{WFCD_IMAGES}excalibur-prime.png")),
            Some("excalibur-prime.png")
        );
        assert_eq!(wfcd_file(&format!("{WFCD_IMAGES}../secret")), None);
        assert_eq!(wfcd_file(&format!("{WFCD_IMAGES}a/b.png")), None);
        assert_eq!(wfcd_file("https://example.com/excalibur.png"), None);
        assert_eq!(format(b"\x89PNG\r\n"), Some(gpui::ImageFormat::Png));
        assert_eq!(
            format(&[0xff, 0xd8, 0xff, 0xe0]),
            Some(gpui::ImageFormat::Jpeg)
        );
        assert_eq!(format(b"<html>"), None);
    }
}
