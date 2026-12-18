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
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()?;
    let mut title = name.to_string();
    for _ in 0..2 {
        let url = format!("{PAGE}{}?action=raw", title.replace(' ', "_"));
        let response = client.get(&url).send()?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        let text = response
            .error_for_status()?
            .text()
            .context("reading the wiki page")?;
        if let Some(target) = redirect(&text) {
            title = target;
            continue;
        }
        return Ok(section(&text));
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
    let mut lines = text.lines();
    if !lines.any(|line| heading(line).is_some_and(|h| h.eq_ignore_ascii_case("Acquisition"))) {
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
    text = text.replace("<br>", " ").replace("<br/>", " ").replace("<br />", " ");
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
        assert_eq!(redirect("#REDIRECT [[Voidplume#Quill]]"), Some("Voidplume".into()));
    }

    #[test]
    #[ignore = "reads the live wiki"]
    fn live_quill() {
        let lines = acquisition("Voidplume Quill").unwrap();
        println!("{lines:#?}");
        assert!(!lines.is_empty());
    }
}
