//! Public signature associations, ordered by base frame release date. No predictions of dates.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::Path,
    time::Duration,
};

type List = Vec<(String, Vec<String>)>;
const CACHE: &str = "prime-watch.json";
pub struct Watch {
    fresh: bool,
    pub list: List,
    pub status: &'static str,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            fresh: false,
            list: vec![
                ("Dagath".into(), vec!["Dorrclave".into()]),
                ("Qorvex".into(), vec!["Mandonel".into()]),
                ("Dante".into(), vec!["Ruvox".into()]),
                (
                    "Jade".into(),
                    vec!["Harmony".into(), "Cantare".into(), "Evensong".into()],
                ),
            ],
            status: "lista incluida · dic 2026",
        }
    }
}

#[derive(Deserialize)]
struct Item {
    name: String,
    category: String,
    #[serde(rename = "releaseDate")]
    date: Option<String>,
}

fn signatures(raw: &str) -> BTreeMap<&str, Vec<&str>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    let mut owner = None;
    // The first table uses rowspans for frames with several weapons.
    for line in raw
        .lines()
        .map(str::trim)
        .take_while(|l| !l.starts_with("|}"))
    {
        if !line.starts_with('|') {
            continue;
        }
        if line.contains("{{Companion|") {
            owner = None;
        }
        if let Some((_, rest)) = line.split_once("{{WF|") {
            owner = rest.split_once("}}").map(|(f, _)| f.trim());
        }
        if let Some(frame) = owner {
            for rest in line.split("{{Weapon|").skip(1) {
                if let Some((w, _)) = rest.split_once("}}") {
                    groups
                        .entry(frame)
                        .or_default()
                        .push(w.split('|').next().unwrap().trim());
                }
            }
        }
    }
    groups
}

fn candidates(items: &[Item], raw: &str, frames: &str) -> List {
    let groups = signatures(raw);
    let mut names: HashSet<_> = items.iter().map(|i| i.name.as_str()).collect();
    names.extend(frames.lines().filter_map(|line| {
        line.trim()
            .strip_prefix("Name = \"")?
            .split_once('"')
            .map(|(name, _)| name)
    }));
    let mut queue = Vec::new();
    for item in items {
        let f = item.name.as_str();
        let Some(date) = item.date.as_deref() else {
            continue;
        };
        if item.category != "Warframes"
            || date.len() != 10
            || f.ends_with(" Prime")
            || f.ends_with(" Umbra")
            || names.contains(format!("{f} Prime").as_str())
        {
            continue;
        }
        let Some(weapons) = groups.get(f) else {
            continue;
        };
        let mut available = Vec::new();
        for &w in weapons {
            if names.contains(w)
                && !w.ends_with(" Prime")
                && !names.contains(format!("{w} Prime").as_str())
                && !weapons.contains(&format!("{w} Prime").as_str())
                && !available.iter().any(|name| name == w)
            {
                available.push(w.to_owned());
            }
        }
        if !available.is_empty() {
            queue.push((date, f.to_owned(), available));
        }
    }
    queue.sort();
    queue.into_iter().take(4).map(|(_, f, w)| (f, w)).collect()
}

fn fetch() -> Result<List> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("VoidLens/0.1 (+https://github.com/Nxssie/voidlens)")
        .build()?;
    let read = |url: &str| -> Result<String> {
        let mut body = String::new();
        client
            .get(url)
            .send()?
            .error_for_status()?
            .take(3_000_001)
            .read_to_string(&mut body)?;
        ensure!(body.len() <= 3_000_000);
        Ok(body)
    };
    let items: Vec<Item> = serde_json::from_str(&read(
        "https://api.warframestat.us/items?only=name,category,releaseDate",
    )?)?;
    let raw = read("https://wiki.warframe.com/w/Signature_Weapon?action=raw")?;
    let frames = read("https://wiki.warframe.com/w/Module:Warframes/data?action=raw")?;
    ensure!(
        items.len() > 1000
            && signatures(&raw).len() > 20
            && raw.contains("|}")
            && frames.matches(" Prime\",").count() > 20
    );
    let list = candidates(&items, &raw, &frames);
    ensure!(!list.is_empty());
    Ok(list)
}

const FRESH: &str = "revisada en las últimas 24 h";

impl Watch {
    /// The status in the app's language; `status` keeps the Spanish key.
    pub fn status_label(&self) -> &'static str {
        match self.status {
            FRESH => tr!(FRESH, "checked in the last 24 h"),
            "sin actualizar · copia local" => {
                tr!("sin actualizar · copia local", "not updated · local copy")
            }
            "actualizada · sin guardar" => tr!("actualizada · sin guardar", "updated · not saved"),
            "lista incluida · dic 2026" => {
                tr!("lista incluida · dic 2026", "bundled list · Dec 2026")
            }
            other => other,
        }
    }
}

pub fn cached(dir: &Path) -> Watch {
    let file = dir.join(CACHE);
    let Some(list) = fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice::<List>(&b).ok())
        .filter(|v| !v.is_empty())
    else {
        return Watch::default();
    };
    let fresh = file
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() < 86400);
    Watch {
        fresh,
        list,
        status: if fresh {
            FRESH
        } else {
            "sin actualizar · copia local"
        },
    }
}

pub fn refresh(dir: &Path) -> Watch {
    update(dir, fetch)
}

fn update(dir: &Path, download: impl FnOnce() -> Result<List>) -> Watch {
    let cache = cached(dir);
    if cache.fresh {
        return cache;
    }
    let Ok(list) = download() else {
        return cache;
    };
    let status = if super::write(dir, CACHE, &list).is_ok() {
        FRESH
    } else {
        "actualizada · sin guardar"
    };
    Watch {
        fresh: true,
        list,
        status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_survives_offline_and_skips_fresh_downloads() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let list = vec![("Test".to_owned(), vec!["Weapon".to_owned()])];
        update(dir, || Ok(list.clone()));
        assert_eq!(update(dir, || panic!("unexpected download")).list, list);
        fs::File::options()
            .write(true)
            .open(dir.join(CACHE))
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let offline = update(dir, || anyhow::bail!("offline"));
        assert_eq!(offline.list, list);
        assert_ne!(offline.status, FRESH);
        assert_eq!(cached(dir).list, list);
    }
    #[test]
    fn excludes_released_frames_and_weapons() {
        let raw = "| {{WF|A}}\n| {{Weapon|X}}\n| {{Weapon|Y}}\n| {{WF|B}}\n| {{Weapon|Z}}\n| {{Companion|C}}\n| {{Weapon|W}}\n|}";
        let items = ["A", "B", "X", "Y", "Y Prime", "Z", "W"].map(|name| Item {
            name: name.into(),
            category: "Warframes".into(),
            date: Some("2024-01-01".into()),
        });
        assert_eq!(
            candidates(&items, raw, "Name = \"B Prime\","),
            vec![("A".to_string(), vec!["X".to_string()])]
        );
    }
    #[test]
    #[ignore = "requires public services"]
    fn public_sources() {
        let list = fetch().unwrap();
        println!("{list:?}");
        assert_eq!(list.len(), 4);
    }
}
