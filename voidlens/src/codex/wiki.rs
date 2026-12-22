//! The wiki's "Acquisition" section for an item, as plain lines: the ways to get it that DE's
//! drop tables leave out (fixed bounty rewards, vendors, consoles, crafting). Read-only, one page
//! per item opened, kept in memory for the session.

use anyhow::{Context as _, Result, bail};
use regex::Regex;
use std::{sync::LazyLock, time::Duration};

const PAGE: &str = "https://wiki.warframe.com/w/";
/// Lines kept from the section.
const LINES: usize = 14;

/// The page's Acquisition section as plain lines, following one redirect. Empty when the page
/// has no such section.
pub fn acquisition(name: &str) -> Result<Vec<String>> {
    Ok(page(name)?.map_or_else(Vec::new, |text| section(&text)))
}

/// Where an enemy is met, from its page: the infobox's planet, missions and level, and the nodes
/// its "Farming Locations" table lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Whereabouts {
    /// `("planet", "Void")`, `("mission", "Level ≥40 Orokin Void missions")`, `("level", "40-50")`:
    /// the key is drawn translated, the value as the wiki writes it (English).
    pub facts: Vec<(&'static str, String)>,
    /// Node names (`Mot`), or open worlds (`Orb Vallis`), in the page's order.
    pub nodes: Vec<String>,
    /// The page's Locations section, when it has no infobox facts nor nodes.
    pub notes: Vec<String>,
}

/// See [`Whereabouts`]. Empty when there is no page.
pub fn enemy(name: &str) -> Result<Whereabouts> {
    Ok(page(name)?.map_or_else(Whereabouts::default, |text| whereabouts(&text)))
}

pub fn whereabouts(text: &str) -> Whereabouts {
    const FACTS: &[(&str, &str)] = &[
        ("planet", "planet"),
        ("mission", "mission"),
        ("spawnlevel", "level"),
    ];
    let mut found = Whereabouts::default();
    for (field, label) in FACTS {
        let value = text.lines().find_map(|line| {
            let (key, value) = line.trim().strip_prefix('|')?.split_once('=')?;
            (key.trim() == *field).then(|| plain(value))
        });
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            found.facts.push((label, value));
        }
    }
    static TABLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{\{\s*MissionTable\s*\|([^{}]*)\}\}").unwrap());
    for caps in TABLE.captures_iter(text) {
        for node in caps[1].split('|').filter(|arg| !arg.contains('=')) {
            let node = plain(node);
            if !node.is_empty() && !found.nodes.contains(&node) {
                found.nodes.push(node);
            }
        }
    }
    if found.facts.is_empty() && found.nodes.is_empty() {
        found.notes = section_named(text, &["Locations", "Location", "Farming Locations"]);
    }
    found
}

/// The page's raw text, following one redirect; `None` when there is no page.
fn page(name: &str) -> Result<Option<String>> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()?;
    let mut title = name.to_string();
    for _ in 0..2 {
        let url = format!("{PAGE}{}?action=raw", title.replace(' ', "_"));
        let response = client.get(&url).send()?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let text = response
            .error_for_status()?
            .text()
            .context("reading the wiki page")?;
        if let Some(target) = redirect(&text) {
            title = target;
            continue;
        }
        return Ok(Some(text));
    }
    bail!("too many redirects for {name}")
}

fn redirect(text: &str) -> Option<String> {
    let rest = text.trim_start().strip_prefix("#REDIRECT")?;
    let start = rest.find("[[")? + 2;
    let end = rest[start..].find("]]")? + start;
    let target = rest[start..end].split('#').next()?.trim();
    (!target.is_empty()).then(|| target.to_string())
}

/// A level-2 heading's text, when the line is one.
fn heading(line: &str) -> Option<&str> {
    let line = line.trim();
    let inner = line.strip_prefix("==")?.strip_suffix("==")?;
    (!inner.starts_with('=') && !inner.ends_with('=')).then(|| inner.trim())
}

/// The Acquisition section's lines without the markup; tables and empty lines dropped.
pub fn section(text: &str) -> Vec<String> {
    section_named(text, &["Acquisition"])
}

/// The first level-2 section with one of these names, as [`section`] reads it.
fn section_named(text: &str, names: &[&str]) -> Vec<String> {
    let mut lines = text.lines();
    if !lines.any(|line| {
        heading(line).is_some_and(|h| names.iter().any(|name| h.eq_ignore_ascii_case(name)))
    }) {
        return Vec::new();
    }
    let mut kept = Vec::new();
    let mut in_table = 0usize;
    for line in lines {
        if heading(line).is_some() {
            break;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("{|") {
            in_table += 1;
            continue;
        }
        if trimmed.starts_with("|}") {
            in_table = in_table.saturating_sub(1);
            continue;
        }
        if in_table > 0 || trimmed.starts_with("===") {
            continue;
        }
        let bullet = trimmed.starts_with(['*', '#']);
        let body = plain(trimmed.trim_start_matches(['*', '#', ':', ' ']));
        if body.is_empty() {
            continue;
        }
        kept.push(if bullet { format!("• {body}") } else { body });
        if kept.len() == LINES {
            break;
        }
    }
    kept
}

/// Wiki markup to plain text: templates to their first argument, links to their label.
pub fn plain(text: &str) -> String {
    static REF: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<ref[^>]*/>|<ref[^>]*>.*?</ref>|<!--.*?-->").unwrap());
    static TEMPLATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{([^{}]*)\}\}").unwrap());
    static FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[\[(?:File|Image):[^\]]*\]\]").unwrap());
    static LABELLED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[\[[^\]|]*\|([^\]]*)\]\]").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]]*)\]\]").unwrap());
    static EXTERNAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[https?://\S+\s+([^\]]*)\]").unwrap());
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

    let mut text = REF.replace_all(text, "").into_owned();
    text = FILE.replace_all(&text, "").into_owned();
    // Innermost templates first, until none is left.
    while TEMPLATE.is_match(&text) {
        text = TEMPLATE
            .replace_all(&text, |caps: &regex::Captures| {
                caps[1]
                    .split('|')
                    .skip(1)
                    .find(|arg| !arg.contains('='))
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .into_owned();
    }
    text = LABELLED.replace_all(&text, "$1").into_owned();
    text = LINK.replace_all(&text, "$1").into_owned();
    text = EXTERNAL.replace_all(&text, "$1").into_owned();
    text = text
        .replace("<br>", " ")
        .replace("<br/>", " ")
        .replace("<br />", " ");
    text = TAG.replace_all(&text, "").into_owned();
    text = text.replace("'''", "").replace("''", "");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUILL: &str = r#"{{ResourceInfobox}}
The {{Resource|Voidplume Quill}} is an uncommon resource.

==Acquisition==
*[[Bounty|Bounties]] from [[Quinn]] award 1-5 Voidplume Quills depending on tier (2-8 in steel path).<ref>Patch</ref>
*Every 8 hours, one can be purchased from [[Archimedean Yonta]] for {{sc|2,500}} standing.
{{DropLocations}}
{| class="listtable"
| row || cell
|}
===Notes===
*[[File:Icon.png|x20px]] '''Ravenous''' [[Void Angel]]s drop one.

==Item Checklist==
* not this
"#;

    #[test]
    fn acquisition_reads_as_plain_lines() {
        assert_eq!(
            section(QUILL),
            [
                "• Bounties from Quinn award 1-5 Voidplume Quills depending on tier (2-8 in steel path).",
                "• Every 8 hours, one can be purchased from Archimedean Yonta for 2,500 standing.",
                "• Ravenous Void Angels drop one.",
            ]
        );
        assert!(section("no sections here").is_empty());
        assert_eq!(plain("{{WF|{{M|Gyre}}}} x"), "Gyre x");
        assert_eq!(
            redirect("#REDIRECT [[Voidplume#Quill]]"),
            Some("Voidplume".into())
        );
    }

    const VOR: &str = r#"{{Enemy
|spawnlevel = 40-50
|name = Corrupted Vor
|planet = [[Void]]
|mission = Level ≥40 [[Orokin Void]] missions
|other_drops = <!-- [[Argon Crystal]] 50% -->
}}
==Farming Locations==
{{MissionTable|Mithra|Mot|Aten}}
==Notes==
{{MissionTable|Mot|Ukko}}
"#;

    #[test]
    fn an_enemy_page_says_where_it_is() {
        let found = whereabouts(VOR);
        assert_eq!(
            found.facts,
            [
                ("planet", "Void".to_string()),
                ("mission", "Level ≥40 Orokin Void missions".to_string()),
                ("level", "40-50".to_string()),
            ]
        );
        assert_eq!(found.nodes, ["Mithra", "Mot", "Aten", "Ukko"]);
        assert!(found.notes.is_empty());

        let bare = whereabouts("{{Enemy}}\n==Locations==\n*[[Deimos]] tunnels\n");
        assert_eq!(bare.notes, ["• Deimos tunnels"]);
        assert_eq!(whereabouts("{{Enemy}}"), Whereabouts::default());
    }

    #[test]
    #[ignore = "reads the live wiki"]
    fn live_vor() {
        let found = enemy("Corrupted Vor").unwrap();
        println!("{found:#?}");
        assert!(found.nodes.contains(&"Mot".to_string()));
    }

    #[test]
    #[ignore = "reads the live wiki"]
    fn live_quill() {
        let lines = acquisition("Voidplume Quill").unwrap();
        println!("{lines:#?}");
        assert!(!lines.is_empty());
    }
}
