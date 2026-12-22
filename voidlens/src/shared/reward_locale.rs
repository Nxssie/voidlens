//! Reading reward cards from a client that is not set to English.
//!
//! The game writes its UI language near the top of EE.log (`Using language: _es`). When that is a
//! language warframe.market translates, the reader learns the client's spelling of every tradable
//! item, offers it to the matcher beside the English one, and reports a match under the English
//! name, so everything downstream (prices, ducats, the log's reward) keeps working unchanged.
//! Tesseract is pointed at the language's model too, when one is installed, so accented letters
//! are read rather than guessed.
//!
//! Only Latin-script languages are supported: the matcher compares ASCII letters and digits, and a
//! Cyrillic or CJK title would normalise to nothing.

use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    sync::{Arc, Mutex, RwLock},
};

use warframe_acquisition::{LocalizedNames, RewardCatalogEntry, fetch_localized_names};

use crate::reward_source::CardCandidates;

const LANGUAGE_MARKER: &str = "Using language: _";
/// The marker is written within the first few hundred lines of a session.
const HEAD_BYTES: u64 = 512 * 1024;

/// Warframe language code, which is also warframe.market's, and the tesseract model that reads it.
const SUPPORTED: &[(&str, &str)] = &[
    ("es", "spa"),
    ("fr", "fra"),
    ("de", "deu"),
    ("it", "ita"),
    ("pt", "por"),
    ("pl", "pol"),
];

struct ActiveLocale {
    names: Arc<LocalizedNames>,
    tesseract: Option<String>,
}

static ACTIVE: RwLock<Option<Arc<ActiveLocale>>> = RwLock::new(None);
/// The language the last `prepare` acted on, so an unchanged log does not refetch.
static PREPARED: Mutex<Option<String>> = Mutex::new(None);

/// The client language EE.log announces, lowercased (`es`), if the text holds the marker.
pub fn game_language(log_head: &str) -> Option<String> {
    let start = log_head.find(LANGUAGE_MARKER)? + LANGUAGE_MARKER.len();
    let code = log_head[start..]
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_ascii_lowercase();
    (!code.is_empty()).then_some(code)
}

pub(crate) fn read_game_language(ee_log: &Path) -> Option<String> {
    let mut head = Vec::new();
    std::fs::File::open(ee_log)
        .ok()?
        .take(HEAD_BYTES)
        .read_to_end(&mut head)
        .ok()?;
    game_language(&String::from_utf8_lossy(&head))
}

/// Look at the client's language and, for a supported non-English one, load its item names in the
/// background. Cheap to call on every EE.log attach: an unchanged language does nothing.
pub fn prepare(ee_log: &Path) {
    let language = read_game_language(ee_log).unwrap_or_else(|| "en".to_owned());
    {
        let Ok(mut prepared) = PREPARED.lock() else {
            return;
        };
        if prepared.as_deref() == Some(language.as_str()) {
            return;
        }
        *prepared = Some(language.clone());
    }
    let Some(&(_, model)) = SUPPORTED.iter().find(|(code, _)| *code == language) else {
        set_active(None);
        if language != "en" {
            log::warn!(
                "reward locale: client language `{language}` is not supported, reading English"
            );
        }
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("reward-locale".into())
        .spawn(move || load(&language, model));
    if spawned.is_err() {
        forget_prepared();
    }
}

fn load(language: &str, model: &str) {
    let installed = crate::reward_ocr::installed_tesseract_languages();
    let tesseract = tesseract_languages_for(model, &installed);
    if tesseract.is_none() {
        log::warn!(
            "reward locale: tesseract has no `{model}` model; install it for accurate `{language}` reads"
        );
    }
    match fetch_localized_names(language) {
        Ok(names) => {
            log::info!(
                "reward locale: reading `{language}` cards ({} names, ocr {})",
                names.len(),
                tesseract.as_deref().unwrap_or("default")
            );
            set_active(Some(ActiveLocale {
                names: Arc::new(names),
                tesseract,
            }));
        }
        Err(error) => {
            log::warn!("reward locale: could not load `{language}` item names: {error:?}");
            set_active(None);
            // Let the next attach try again.
            forget_prepared();
        }
    }
}

/// `spa+eng` when both models are installed: English stays readable for the names the client
/// leaves untranslated. `None` leaves tesseract on its default, which is English.
fn tesseract_languages_for(model: &str, installed: &[String]) -> Option<String> {
    let has = |code: &str| installed.iter().any(|installed| installed == code);
    if !has(model) {
        return None;
    }
    Some(if has("eng") {
        format!("{model}+eng")
    } else {
        model.to_owned()
    })
}

fn set_active(locale: Option<ActiveLocale>) {
    if let Ok(mut active) = ACTIVE.write() {
        *active = locale.map(Arc::new);
    }
}

fn forget_prepared() {
    if let Ok(mut prepared) = PREPARED.lock() {
        *prepared = None;
    }
}

fn active() -> Option<Arc<ActiveLocale>> {
    ACTIVE.read().ok()?.clone()
}

/// The `-l` value for reading card titles, when a non-English client is being read.
pub fn tesseract_languages() -> Option<String> {
    active()?.tesseract.clone()
}

/// The active client's item names, when it is not English.
pub fn active_names() -> Option<Arc<LocalizedNames>> {
    Some(Arc::clone(&active()?.names))
}

/// A candidate set widened with each name's local spelling, and the way back to the original.
pub struct LocalizedCandidates {
    pool: Vec<RewardCatalogEntry>,
    catalog: Vec<RewardCatalogEntry>,
    to_original: HashMap<String, String>,
}

impl LocalizedCandidates {
    pub fn new(names: &LocalizedNames, candidates: CardCandidates<'_>) -> Self {
        let mut to_original = HashMap::new();
        let pool = widen(names, candidates.pool, &mut to_original);
        let catalog = widen(names, candidates.catalog, &mut to_original);
        Self {
            pool,
            catalog,
            to_original,
        }
    }

    pub fn candidates(&self) -> CardCandidates<'_> {
        CardCandidates {
            pool: &self.pool,
            catalog: &self.catalog,
        }
    }

    /// The candidate's original name for a matched one: a local spelling becomes the name it
    /// stood in for, an original name is returned as it is.
    pub fn original(&self, matched: String) -> String {
        self.to_original.get(&matched).cloned().unwrap_or(matched)
    }
}

fn widen(
    names: &LocalizedNames,
    entries: &[RewardCatalogEntry],
    to_original: &mut HashMap<String, String>,
) -> Vec<RewardCatalogEntry> {
    let mut widened = entries.to_vec();
    for entry in entries {
        let Some(local) = names.local(&entry.name) else {
            continue;
        };
        // Two originals sharing one local spelling cannot be told apart; the first keeps it.
        if to_original.contains_key(local) {
            continue;
        }
        to_original.insert(local.to_owned(), entry.name.clone());
        widened.push(RewardCatalogEntry {
            name: local.to_owned(),
            ducats: entry.ducats,
        });
    }
    widened
}

#[cfg(test)]
mod tests {
    use warframe_acquisition::{LocalizedNames, RewardCatalogEntry};

    use super::{LocalizedCandidates, game_language, tesseract_languages_for};
    use crate::reward_source::CardCandidates;

    #[test]
    fn the_client_language_is_read_from_the_log_head() {
        let head = "3.242 Sys [Info]: Cache languages enabled: _es\n\
                    3.243 Sys [Info]: Using language: _es\n\
                    3.244 Sys [Info]: Loaded TOC for Windows/H.Misc_es\n";
        assert_eq!(game_language(head).as_deref(), Some("es"));
        assert_eq!(game_language("no marker here"), None);
    }

    #[test]
    fn the_local_model_is_paired_with_english_when_both_are_installed() {
        let both = ["eng".to_owned(), "spa".to_owned(), "osd".to_owned()];
        assert_eq!(
            tesseract_languages_for("spa", &both).as_deref(),
            Some("spa+eng")
        );
        assert_eq!(
            tesseract_languages_for("spa", &["spa".to_owned()]).as_deref(),
            Some("spa")
        );
        assert_eq!(tesseract_languages_for("spa", &["eng".to_owned()]), None);
    }

    #[test]
    fn local_spellings_join_the_candidates_and_map_back() {
        let body = r#"{"data":[
            {"i18n":{"en":{"name":"Quassus Prime Handle"},"es":{"name":"Empuñadura De Quassus Prime"}}}
        ]}"#;
        let names = LocalizedNames::from_market_items("es", body.as_bytes()).unwrap();
        let pool = [
            RewardCatalogEntry {
                name: "Quassus Prime Handle".to_owned(),
                ducats: 45,
            },
            RewardCatalogEntry {
                name: "Forma Blueprint".to_owned(),
                ducats: 0,
            },
        ];
        let localized = LocalizedCandidates::new(
            &names,
            CardCandidates {
                pool: &pool,
                catalog: &[],
            },
        );
        let widened = localized.candidates().pool;
        assert_eq!(widened.len(), 3);
        assert!(
            widened
                .iter()
                .any(|entry| entry.name == "Empuñadura De Quassus Prime" && entry.ducats == 45)
        );
        assert_eq!(
            localized.original("Empuñadura De Quassus Prime".to_owned()),
            "Quassus Prime Handle"
        );
        assert_eq!(
            localized.original("Forma Blueprint".to_owned()),
            "Forma Blueprint"
        );
    }

    /// A real Spanish four-card screen (a partial capture rescaled by 0.88 onto a 1920x1080 canvas at
    /// the 1080p card geometry), read end to end with the Spanish model. Needs tesseract's
    /// `spa` and `eng` models (`TESSDATA_PREFIX` may point at them), so it is opt-in.
    #[test]
    #[ignore = "needs tesseract spa+eng models"]
    fn a_spanish_screen_reads_under_the_english_names() {
        let body = std::fs::read(std::env::var("VOIDLENS_MARKET_ITEMS_ES").expect(
            "VOIDLENS_MARKET_ITEMS_ES: a GET /v2/items body fetched with `Language: es`",
        ))
        .unwrap();
        let names = LocalizedNames::from_market_items("es", &body).unwrap();
        super::set_active(Some(super::ActiveLocale {
            names: std::sync::Arc::new(names.clone()),
            tesseract: Some("spa+eng".to_owned()),
        }));
        let pool = [
            "Quassus Prime Handle",
            "Quassus Prime Blade",
            "Sarofang Prime Handle",
            "Sarofang Prime Blade",
            "Nagantaka Prime Barrel",
            "Nagantaka Prime Receiver",
            "Alternox Prime Receiver",
            "Alternox Prime Barrel",
        ]
        .map(|name| RewardCatalogEntry {
            name: name.to_owned(),
            ducats: 0,
        });
        let localized = LocalizedCandidates::new(
            &names,
            CardCandidates {
                pool: &pool,
                catalog: &[],
            },
        );
        let screen = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/reward-screen-es-4p-rescaled.png");
        let read = crate::reward_ocr::read_cards(&screen, localized.candidates()).unwrap();
        let read = read
            .into_iter()
            .map(|(name, score)| (localized.original(name), score))
            .collect::<Vec<_>>();
        eprintln!("{read:?}");
        super::set_active(None);
        assert_eq!(
            read.into_iter().map(|(name, _)| name).collect::<Vec<_>>(),
            [
                "Quassus Prime Handle",
                "Sarofang Prime Handle",
                "Nagantaka Prime Barrel",
                "Alternox Prime Receiver",
            ]
        );
    }
}
