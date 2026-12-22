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
    let body: Vec<&str> = lines.take_while(|line| heading(line).is_none()).collect();
    let body = blocks(&body.join("\n"));
    let mut kept = Vec::new();
    let mut in_table = 0usize;
    for line in body.lines() {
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

/// Templates written over several lines (`{{BuildRequire\n|build1= ...}}`, infoboxes, drop
/// tables) are data, not prose: read line by line they would show as raw `|key=value` lines. The
/// crafting cost becomes one readable line; any other block template is dropped.
fn blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = template_len(&rest[start..]) else {
            break;
        };
        let template = &rest[start..start + len];
        out.push_str(&rest[..start]);
        if template.contains('\n') {
            if let Some(line) = crafting(template) {
                out.push('\n');
                out.push_str(&line);
                out.push('\n');
            }
        } else {
            out.push_str(template);
        }
        rest = &rest[start + len..];
    }
    out.push_str(rest);
    out
}

/// The length of the balanced `{{...}}` at the start of `text`, nested templates included.
fn template_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut at = 0;
    while at + 1 < bytes.len() {
        match &bytes[at..at + 2] {
            b"{{" => {
                depth += 1;
                at += 2;
            }
            b"}}" => {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => at += 1,
        }
    }
    None
}

/// A `{{BuildRequire}}` block as one line: `Crafting: 15,000 Credits, 50,000 Alloy Plate, ...`.
/// Kept in English, as the rest of the wiki text.
fn crafting(template: &str) -> Option<String> {
    let inner = template.strip_prefix("{{")?.strip_suffix("}}")?;
    let mut parts = inner.split('|');
    if !parts.next()?.trim().eq_ignore_ascii_case("BuildRequire") {
        return None;
    }
    let fields: Vec<(String, String)> = parts
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            Some((key.trim().to_ascii_lowercase(), plain(value)))
        })
        .collect();
    let field = |key: &str| {
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    };
    let mut costs = Vec::new();
    if let Some(credits) = field("buildcredits") {
        costs.push(format!("{credits} Credits"));
    }
    for index in 1..=6 {
        if let Some(item) = field(&format!("build{index}")) {
            match field(&format!("build{index}amount")) {
                Some(amount) => costs.push(format!("{amount} {item}")),
                None => costs.push(item.to_string()),
            }
        }
    }
    if costs.is_empty() {
        return None;
    }
    let mut line = format!("Crafting: {}", costs.join(", "));
    if let Some(hours) = field("buildtime") {
        line.push_str(&format!(" · {hours} h"));
    }
    Some(line)
}

/// Wiki markup to plain text: templates to their first argument, links to their label. Cost
/// templates keep their unit: `{{pc|10}}` reads `10 Platinum`.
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
                let mut args = caps[1].split('|');
                let name = args.next().unwrap_or("").trim().to_ascii_lowercase();
                let value = args
                    .find(|arg| !arg.contains('='))
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let unit = match name.as_str() {
                    "pc" => "Platinum",
                    "cc" => "Credits",
                    "dc" => "Ducats",
                    "ec" => "Endo",
                    "sc" => "Standing",
                    _ => return value,
                };
                if value.is_empty() {
                    unit.to_string()
                } else {
                    format!("{value} {unit}")
                }
            })
            .into_owned();
    }
    // `for {{sc|2,500}} standing` would read `2,500 Standing standing`.
    static DOUBLED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(Platinum|Credits|Ducats|Endo|Standing) (platinum|credits|ducats|endo|standing)\b")
            .unwrap()
    });
    text = DOUBLED
        .replace_all(&text, |caps: &regex::Captures| {
            if caps[1].eq_ignore_ascii_case(&caps[2]) {
                // Keep the page's own word.
                caps[2].to_string()
            } else {
                caps[0].to_string()
            }
        })
        .into_owned();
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

    const CELL: &str = r#"==Acquisition==
===Market===
{{Quote|By purchasing this item you can directly exchange {{pc|10}} for 1 Orokin Cell.|In-Game Description}}
Orokin Cells can be purchased directly from the market for {{pc|10}}, or as a reusable blueprint for {{pc|100}}.
{{BuildRequire
|buildcredits= 15,000
|build1= Alloy Plate
|build1amount=50,000
|build2= Nano Spores
|build2amount=50,000
|build3= Salvage
|build3amount=25,000
|build4= 
|build4amount=
|buildtime=1
|buildrush=2
|blueprint=100
|blueprintunit=Platinum
|market=10
}}
{{DropLocations
|Orokin Cell
}}
==Notes==
"#;

    #[test]
    fn block_templates_do_not_leak_as_raw_lines() {
        assert_eq!(
            section(CELL),
            [
                "By purchasing this item you can directly exchange 10 Platinum for 1 Orokin Cell.",
                "Orokin Cells can be purchased directly from the market for 10 Platinum, or as a reusable blueprint for 100 Platinum.",
                "Crafting: 15,000 Credits, 50,000 Alloy Plate, 50,000 Nano Spores, 25,000 Salvage · 1 h",
            ]
        );
    }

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
