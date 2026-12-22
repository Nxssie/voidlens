//! Overframe's community signal for a weapon: where its tier list votes put it, and what the most
//! voted builds ask of a riven. Overframe publishes no documented API; this reads the JSON its own
//! site uses, so the panel marks it as unofficial and every read is cached and kept small: the tier
//! lists once a day, one weapon's builds when its advice is opened.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, fs, io::Read, path::Path, time::Duration};

const USER_AGENT: &str = concat!(
    "VoidLens/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/Nxssie/voidlens)"
);
pub(crate) const API: &str = "https://overframe.gg/api/v1";
/// The tier lists riven weapons sit in: Primaries, Secondaries, Melee, Archwing (archguns).
const LISTS: [(u32, &str); 4] = [
    (1, "Primarias"),
    (2, "Secundarias"),
    (3, "Cuerpo a cuerpo"),
    (4, "Archwing"),
];
/// Fewer votes than this and the share says more about chance than about the weapon.
const MIN_VOTES: u64 = 30;
const FILE: &str = "overframe-tiers.json";

/// A tier list's name as drawn, keeping English for a list this build does not know.
pub fn list_label(list: &str) -> String {
    match list {
        "Primarias" => tr!("Primarias", "Primaries").to_owned(),
        "Secundarias" => tr!("Secundarias", "Secondaries").to_owned(),
        "Cuerpo a cuerpo" => tr!("Cuerpo a cuerpo", "Melee").to_owned(),
        other => other.to_owned(),
    }
}

/// Overframe's weapon slug: `Ack & Brunt` is `ack-brunt`, `Kuva Bramma` is `kuva-bramma`.
pub fn slug(name: &str) -> String {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    pub list: String,
    /// 1-based place among the list's weapons with enough votes, by average score.
    pub place: usize,
    pub of: usize,
    pub votes: u64,
    /// Share of votes per tier, S first, in percent.
    pub shares: [u8; 5],
}

/// Every voted weapon's standing, by Overframe item id.
#[derive(Default, Serialize, Deserialize)]
pub struct Tiers {
    pub standings: HashMap<u64, Standing>,
}

pub(crate) fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(USER_AGENT)
        .build()?)
}

pub(crate) fn get(client: &reqwest::blocking::Client, url: &str) -> Result<Value> {
    let mut body = Vec::new();
    client
        .get(url)
        .send()?
        .error_for_status()?
        .take(3_000_001)
        .read_to_end(&mut body)?;
    ensure!(body.len() <= 3_000_000, "response too large");
    Ok(serde_json::from_slice(&body)?)
}

/// One tier list's votes as standings.
pub fn standings(list: &str, votes: &Value) -> Vec<(u64, Standing)> {
    let mut rows: Vec<(u64, f64, u64, [u64; 5])> = votes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let total = v["total"].as_u64()?;
            let tiers = [1, 2, 3, 4, 5].map(|t| v[format!("tier{t}")].as_u64().unwrap_or(0));
            Some((
                v["item_id"].as_u64()?,
                v["average_score"].as_f64()?,
                total,
                tiers,
            ))
        })
        .filter(|r| r.2 >= MIN_VOTES)
        .collect();
    rows.sort_by(|a, b| a.1.total_cmp(&b.1));
    let of = rows.len();
    rows.into_iter()
        .enumerate()
        .map(|(i, (id, _, total, tiers))| {
            (
                id,
                Standing {
                    list: list.to_owned(),
                    place: i + 1,
                    of,
                    votes: total,
                    shares: tiers.map(|n| (n * 100 / total.max(1)) as u8),
                },
            )
        })
        .collect()
}

fn fetch_tiers() -> Result<Tiers> {
    let client = client()?;
    let mut tiers = Tiers::default();
    for (id, list) in LISTS {
        let page = get(&client, &format!("{API}/tierlists/{id}/"))?;
        tiers.standings.extend(standings(list, &page["votes"]));
    }
    ensure!(tiers.standings.len() > 100, "too few voted weapons");
    Ok(tiers)
}

/// The tier lists, from disk when read within a day, else from Overframe; a failed read keeps
/// whatever was on disk.
pub fn tiers(dir: &Path) -> Option<Tiers> {
    let path = dir.join(FILE);
    let cached: Option<Tiers> = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let fresh = path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|d| d.as_secs() < 86_400);
    if cached.is_some() && fresh {
        return cached;
    }
    match fetch_tiers() {
        Ok(t) => {
            if let Ok(bytes) = serde_json::to_vec(&t) {
                let _ = fs::write(&path, bytes);
            }
            Some(t)
        }
        Err(_) => cached,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    pub title: String,
    pub score: u64,
    /// `YYYY-MM-DD` of the last edit.
    pub updated: String,
    pub url: String,
    /// What the author writes about the riven, trimmed, when the description says anything.
    pub riven: Option<String>,
    /// The attributes that note asks for, in the panel's words (Spanish), read by the glossary
    /// from the whole riven section rather than the trimmed quote.
    pub reading: Option<super::glossary::Reading>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    pub item_id: u64,
    /// The weapon's page on Overframe.
    pub page: String,
    pub builds: Vec<Build>,
}

/// The author's words on the riven: the section under a heading that names it, else the first
/// paragraph that mentions it. Markdown marks are dropped and the text is cut near `limit`.
pub fn riven_note(description: &str, limit: usize) -> Option<String> {
    let lines: Vec<&str> = description.lines().collect();
    let heading = |l: &str| {
        let t = l.trim();
        t.starts_with('#') || (t.starts_with("**") && t.ends_with("**")) || t.ends_with(':')
    };
    let mut picked = vec![];
    if let Some(start) = lines
        .iter()
        .position(|l| heading(l) && l.to_lowercase().contains("riven"))
    {
        for line in &lines[start + 1..] {
            if heading(line) && !line.trim().is_empty() && !picked.is_empty() {
                break;
            }
            if !line.trim().is_empty() {
                picked.push(line.trim());
            }
        }
    }
    if picked.is_empty() {
        let para = description
            .split("\n\n")
            .find(|p| p.to_lowercase().contains("riven"))?;
        picked.push(para.trim());
    }
    let text = picked
        .join(" ")
        .replace(['#', '*', '_', '`'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.len() < 12 {
        return None;
    }
    Some(if text.chars().count() > limit {
        let cut: String = text.chars().take(limit).collect();
        format!("{}…", cut.trim_end())
    } else {
        text
    })
}

/// The weapon's most voted builds: one list request, then up to `details` build pages for their
/// descriptions. Only builds whose URL names exactly this weapon count, so `Harmony` never picks
/// up `Harmony Prime`.
pub fn meta(weapon: &str, details: usize) -> Result<Meta> {
    let client = client()?;
    let want = slug(weapon);
    let list = get(
        &client,
        &format!(
            "{API}/builds/?item_name={}&ordering=-score&limit=10",
            weapon.replace('&', "%26").replace(' ', "%20")
        ),
    )?;
    let rows: Vec<&Value> = list["results"]
        .as_array()
        .context("no builds")?
        .iter()
        .filter(|b| b["url"].as_str().and_then(|u| u.split('/').nth(3)) == Some(want.as_str()))
        .take(3)
        .collect();
    let item_id = rows
        .first()
        .and_then(|b| b["item_data"]["id"].as_u64())
        .context("weapon not found on Overframe")?;
    let mut builds = vec![];
    for (i, row) in rows.iter().enumerate() {
        let id = row["id"].as_u64().unwrap_or(0);
        let description = if i < details {
            get(&client, &format!("{API}/builds/{id}/"))
                .ok()
                .and_then(|d| d["description"].as_str().map(str::to_owned))
        } else {
            None
        };
        let riven = description.as_deref().and_then(|s| riven_note(s, 320));
        let reading = description
            .as_deref()
            .and_then(|s| riven_note(s, 4000))
            .map(|full| super::glossary::read(&full))
            .filter(|r| !r.is_empty());
        builds.push(Build {
            title: row["title"].as_str().unwrap_or_default().trim().to_owned(),
            score: row["score"].as_u64().unwrap_or(0),
            updated: row["updated"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(10)
                .collect(),
            url: format!(
                "https://overframe.gg{}",
                row["url"].as_str().unwrap_or_default()
            ),
            riven,
            reading,
        });
    }
    Ok(Meta {
        item_id,
        page: format!("https://overframe.gg/items/arsenal/{item_id}/{want}/"),
        builds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_overframe_urls() {
        assert_eq!(slug("Ack & Brunt"), "ack-brunt");
        assert_eq!(slug("Kuva Bramma"), "kuva-bramma");
        assert_eq!(slug("Phenmor"), "phenmor");
    }

    #[test]
    fn standings_rank_by_average_and_skip_thin_votes() {
        let votes = serde_json::json!([
            {"item_id": 2, "tier1": 50, "tier2": 50, "tier3": 0, "tier4": 0, "tier5": 0, "total": 100, "average_score": 1.5},
            {"item_id": 1, "tier1": 90, "tier2": 10, "tier3": 0, "tier4": 0, "tier5": 0, "total": 100, "average_score": 1.1},
            {"item_id": 3, "tier1": 5, "tier2": 0, "tier3": 0, "tier4": 0, "tier5": 0, "total": 5, "average_score": 1.0}
        ]);
        let rows: HashMap<u64, Standing> = standings("Primarias", &votes).into_iter().collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[&1].place, 1);
        assert_eq!(rows[&1].of, 2);
        assert_eq!(rows[&1].shares[0], 90);
        assert_eq!(rows[&2].place, 2);
    }

    #[test]
    fn finds_the_riven_section() {
        let d = "# Mods\nSerration\n\n# RIVEN\nIdeally splice **Viral**.\nNegative you want negative critical chance.\n\n# Arcanes\nPrimary Merciless";
        assert_eq!(
            riven_note(d, 200).as_deref(),
            Some("Ideally splice Viral. Negative you want negative critical chance.")
        );
        let loose = "Great weapon.\n\nA riven with multishot and damage helps a lot.";
        assert!(riven_note(loose, 200).unwrap().starts_with("A riven"));
        assert!(riven_note("No mention here.", 200).is_none());
        assert!(
            riven_note(&format!("# Riven\n{}", "x ".repeat(400)), 50)
                .unwrap()
                .ends_with('…')
        );
    }

    #[test]
    #[ignore = "public data integration"]
    fn live_riven_notes() {
        for w in [
            "Phenmor",
            "Kuva Bramma",
            "Torid",
            "Laetum",
            "Rubico Prime",
            "Nikana Prime",
        ] {
            if let Ok(m) = meta(w, 3) {
                for b in &m.builds {
                    if let Some(r) = &b.riven {
                        println!("{w}: {:?} <- {r}", b.reading);
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
    }

    #[test]
    #[ignore = "public data integration"]
    fn live_overframe() {
        let t = fetch_tiers().unwrap();
        let m = meta("Phenmor", 2).unwrap();
        println!("{:?}", t.standings.get(&m.item_id));
        for b in &m.builds {
            println!("{} · {} · {} · {:?}", b.score, b.updated, b.title, b.riven);
        }
        assert_eq!(m.item_id, 5837);
    }
}
