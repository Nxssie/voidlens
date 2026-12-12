//! Item names in the game client's own language.
//!
//! A non-English client draws reward card titles in its language, and the reader matches names.
//! warframe.market publishes every tradable item's name per language, in the same casing the game
//! draws ("Empuñadura De Quassus Prime"), but only for the language the request asks for in its
//! `Language` header. Without the header the response carries English alone.

use std::{collections::HashMap, io::Read, time::Duration};

use reqwest::blocking::Client;
use serde::Deserialize;

use crate::CatalogFetch;

pub const MARKET_ITEMS_URL: &str = "https://api.warframe.market/v2/items";
/// The Spanish response is about 2.5 MiB. The cap leaves room to grow without accepting anything.
const MAX_ITEMS_BYTES: usize = 32 * 1024 * 1024;
/// warframe.market answers 403 to a request without one.
const USER_AGENT: &str = concat!(
    "TennoScope/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/Deftera186/tennoscope)"
);

/// English item name to its name in one other language, keyed case-insensitively on the English.
#[derive(Clone, Debug, Default)]
pub struct LocalizedNames {
    language: String,
    by_english: HashMap<String, String>,
}

#[derive(Deserialize)]
struct ItemsResponse {
    data: Vec<ItemRecord>,
}

#[derive(Deserialize)]
struct ItemRecord {
    #[serde(default)]
    i18n: HashMap<String, ItemName>,
}

#[derive(Deserialize)]
struct ItemName {
    #[serde(default)]
    name: String,
}

impl LocalizedNames {
    /// Read a `GET /v2/items` body fetched with `Language: <language>`. Items the market did not
    /// translate, or translated to the English spelling, are left out: the English entry already
    /// covers them.
    pub fn from_market_items(language: &str, body: &[u8]) -> Option<Self> {
        let response = serde_json::from_slice::<ItemsResponse>(body).ok()?;
        let by_english = response
            .data
            .into_iter()
            .filter_map(|record| {
                let english = record.i18n.get("en")?.name.trim();
                let local = record.i18n.get(language)?.name.trim();
                (!english.is_empty() && !local.is_empty() && english != local)
                    .then(|| (english.to_lowercase(), local.to_owned()))
            })
            .collect::<HashMap<_, _>>();
        (!by_english.is_empty()).then(|| Self {
            language: language.to_owned(),
            by_english,
        })
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn len(&self) -> usize {
        self.by_english.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_english.is_empty()
    }

    /// The local name for an English one, when the market translates it.
    pub fn local(&self, english: &str) -> Option<&str> {
        self.by_english
            .get(&english.trim().to_lowercase())
            .map(String::as_str)
    }
}

/// Fetch the market's item names in `language` (a warframe.market language code such as `es`).
pub fn fetch_localized_names(language: &str) -> Result<LocalizedNames, CatalogFetch> {
    let body = fetch_market_items(language)?;
    LocalizedNames::from_market_items(language, &body).ok_or(CatalogFetch::Unavailable)
}

/// The bounded, public market catalogue, including ducat values and translations.
pub fn fetch_market_items(language: &str) -> Result<Vec<u8>, CatalogFetch> {
    let client = Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| CatalogFetch::Unavailable)?;
    let response = client
        .get(MARKET_ITEMS_URL)
        .header("Language", language)
        .send()
        .map_err(|_| CatalogFetch::Unavailable)?;
    if !response.status().is_success() {
        return Err(CatalogFetch::Unavailable);
    }
    let mut body = Vec::new();
    response
        .take(MAX_ITEMS_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| CatalogFetch::Unavailable)?;
    if body.len() > MAX_ITEMS_BYTES {
        return Err(CatalogFetch::TooLarge);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::LocalizedNames;

    const BODY: &str = r#"{"data":[
        {"i18n":{"en":{"name":"Quassus Prime Handle"},"es":{"name":"Empuñadura De Quassus Prime"}}},
        {"i18n":{"en":{"name":"Nidus Prime Neuroptics Blueprint"},"es":{"name":"Plano de Neurópticas De Nidus Prime"}}},
        {"i18n":{"en":{"name":"Ash Prime Set"}}},
        {"i18n":{"en":{"name":"Kuva"},"es":{"name":"Kuva"}}}
    ]}"#;

    #[test]
    fn english_names_map_to_the_local_spelling_case_insensitively() {
        let names = LocalizedNames::from_market_items("es", BODY.as_bytes()).unwrap();
        assert_eq!(names.language(), "es");
        assert_eq!(
            names.local("quassus prime handle"),
            Some("Empuñadura De Quassus Prime")
        );
        assert_eq!(
            names.local("Nidus Prime Neuroptics Blueprint"),
            Some("Plano de Neurópticas De Nidus Prime")
        );
    }

    #[test]
    fn untranslated_and_identical_names_are_left_out() {
        let names = LocalizedNames::from_market_items("es", BODY.as_bytes()).unwrap();
        assert_eq!(names.len(), 2);
        assert_eq!(names.local("Ash Prime Set"), None);
        assert_eq!(names.local("Kuva"), None);
    }

    #[test]
    fn a_body_with_no_translations_is_none() {
        let body = r#"{"data":[{"i18n":{"en":{"name":"Ash Prime Set"}}}]}"#;
        assert!(LocalizedNames::from_market_items("es", body.as_bytes()).is_none());
    }
}
