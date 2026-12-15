//! What warframe.market riven auctions ask for a weapon right now: the attributes the pricier
//! listings carry, and what rolls like the player's are listed at. A live signal beside the
//! community sheet, which only changes when its editors update it.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{io::Read, time::Duration};

const USER_AGENT: &str = concat!(
    "VoidLens/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/Nxssie/voidlens)"
);
/// Listings at or above this are placeholders ("88888"), not asking prices.
const ABSURD: u32 = 50_000;

/// The weapon's riven slug on warframe.market: `Ack & Brunt` is `ack_and_brunt`.
pub fn slug(weapon: &str) -> String {
    weapon
        .trim()
        .to_lowercase()
        .replace('&', "and")
        .replace(['\'', '-'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
}

/// The market's attribute slug in the names the riven panel uses.
pub fn attribute(slug: &str) -> String {
    let known = match slug {
        "multishot" => "Multidisparo",
        "base_damage_/_melee_damage" => "Daño",
        "critical_chance" => "Prob. crítica",
        "critical_damage" => "Daño crítico",
        "status_chance" => "Prob. de estado",
        "status_duration" => "Duración de estado",
        "status_damage" => "Daño de estado",
        "fire_rate_/_attack_speed" => "Cadencia",
        "range" => "Alcance",
        "punch_through" => "Atravesar",
        "reload_speed" => "Recarga",
        "channeling_damage" => "Combo inicial",
        "channeling_efficiency" => "Eficiencia de ataque pesado",
        "chance_to_gain_extra_combo_count" => "Prob. de combo adicional",
        "chance_to_gain_combo_count" => "Obtención de combo",
        "combo_duration" => "Duración de combo",
        "finisher_damage" => "Daño de remate",
        "critical_chance_on_slide_attack" => "Prob. crítica al deslizar",
        "toxin_damage" => "Toxina",
        "electric_damage" => "Electricidad",
        "heat_damage" => "Calor",
        "cold_damage" => "Frío",
        "impact_damage" => "Impacto",
        "puncture_damage" => "Perforación",
        "slash_damage" => "Cortante",
        "magazine_capacity" => "Cargador",
        "projectile_speed" => "Velocidad de proyectil",
        "recoil" => "Retroceso",
        "zoom" => "Zoom",
        "ammo_maximum" => "Munición",
        "ammo_efficiency" => "Eficiencia de munición",
        "damage_vs_grineer" => "Grineer",
        "damage_vs_corpus" => "Corpus",
        "damage_vs_infested" => "Infestados",
        "damage_to_orokin" => "Orokin",
        "damage_to_scaldra" => "Scaldra",
        "damage_to_techrot" => "Techrot",
        "corrosive" => "Corrosivo",
        "viral" => "Viral",
        "blast" => "Explosión",
        "gas" => "Gas",
        "magnetic" => "Magnético",
        "radiation" => "Radiación",
        "weak_point_critical_chance" => "Prob. crítica en punto débil",
        "weak_point_damage" => "Daño en punto débil",
        "heavy_attack_wind_up_speed" => "Carga de ataque pesado",
        "melee_damage_on_heavy_attack" => "Daño de ataque pesado",
        "slam_attack_damage" => "Daño de golpe en el suelo",
        "parry_angle" => "Ángulo de parada",
        "magazine_reloaded_s_when_holstered" => "Recarga enfundada",
        _ => "",
    };
    if known.is_empty() {
        slug.replace('_', " ")
    } else {
        known.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub price: u32,
    pub positives: Vec<String>,
    pub negative: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Demand {
    pub listings: usize,
    pub median: Option<u32>,
    /// Positive attributes among the dearest quarter of listings, most frequent first, with the
    /// share of those listings that carry each, in percent.
    pub wanted: Vec<(String, u8)>,
    /// The negative the dearest quarter carries most.
    pub curse: Option<String>,
    /// Listings sharing two or more positives with the player's roll, and their median price.
    pub similar: Option<(usize, u32)>,
}

pub fn listings(body: &[u8]) -> Result<Vec<Listing>> {
    let json: Value = serde_json::from_slice(body)?;
    let auctions = json["payload"]["auctions"]
        .as_array()
        .context("no auctions")?;
    Ok(auctions
        .iter()
        .filter(|a| a["visible"].as_bool() == Some(true) && a["closed"].as_bool() != Some(true))
        .filter_map(|a| {
            let price = a["buyout_price"]
                .as_u64()
                .or_else(|| a["starting_price"].as_u64())?;
            let price = u32::try_from(price)
                .ok()
                .filter(|p| *p > 0 && *p < ABSURD)?;
            let attrs = a["item"]["attributes"].as_array()?;
            let mut positives = vec![];
            let mut negative = None;
            for attr in attrs {
                let name = attribute(attr["url_name"].as_str()?);
                if attr["positive"].as_bool() == Some(true) {
                    positives.push(name);
                } else {
                    negative = Some(name);
                }
            }
            Some(Listing {
                price,
                positives,
                negative,
            })
        })
        .collect())
}

fn median(mut prices: Vec<u32>) -> Option<u32> {
    if prices.is_empty() {
        return None;
    }
    prices.sort_unstable();
    Some(prices[prices.len() / 2])
}

/// Read the listings against the player's positives (`mine`, panel names).
pub fn demand(listings: &[Listing], mine: &[String]) -> Demand {
    let mut prices: Vec<u32> = listings.iter().map(|l| l.price).collect();
    prices.sort_unstable();
    let dear = prices
        .get(prices.len().saturating_sub(1) * 3 / 4)
        .copied()
        .unwrap_or(0);
    let top: Vec<&Listing> = listings.iter().filter(|l| l.price >= dear).collect();
    let mut counts: Vec<(String, usize)> = vec![];
    let mut curses: Vec<(String, usize)> = vec![];
    let bump = |tally: &mut Vec<(String, usize)>, name: &str| match tally
        .iter_mut()
        .find(|(n, _)| n == name)
    {
        Some(entry) => entry.1 += 1,
        None => tally.push((name.to_owned(), 1)),
    };
    for l in &top {
        for p in &l.positives {
            bump(&mut counts, p);
        }
        if let Some(n) = &l.negative {
            bump(&mut curses, n);
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    curses.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let share = |n: usize| (n * 100 / top.len().max(1)).min(100) as u8;
    let alike: Vec<u32> = listings
        .iter()
        .filter(|l| l.positives.iter().filter(|p| mine.contains(p)).count() >= 2)
        .map(|l| l.price)
        .collect();
    Demand {
        listings: listings.len(),
        median: median(prices),
        wanted: counts
            .into_iter()
            .take(4)
            .map(|(n, c)| (n, share(c)))
            .collect(),
        curse: curses
            .into_iter()
            .next()
            .filter(|(_, c)| *c * 3 >= top.len())
            .map(|(n, _)| n),
        similar: median(alike.clone()).map(|m| (alike.len(), m)),
    }
}

/// Ask warframe.market for the weapon's riven auctions, dearest first. One request.
pub fn fetch(weapon: &str, mine: &[String]) -> Result<Demand> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(USER_AGENT)
        .build()?;
    let mut body = Vec::new();
    client
        .get("https://api.warframe.market/v1/auctions/search")
        .query(&[
            ("type", "riven"),
            ("weapon_url_name", slug(weapon).as_str()),
            ("sort_by", "price_desc"),
        ])
        .send()?
        .error_for_status()?
        .take(2_000_001)
        .read_to_end(&mut body)?;
    anyhow::ensure!(body.len() <= 2_000_000, "response too large");
    Ok(demand(&listings(&body)?, mine))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_follow_the_market() {
        assert_eq!(slug("Ack & Brunt"), "ack_and_brunt");
        assert_eq!(slug("Dual Kamas"), "dual_kamas");
        assert_eq!(slug("Phenmor"), "phenmor");
    }

    #[test]
    fn reads_the_dearest_quarter_and_similar_rolls() {
        let body = br#"{"payload":{"auctions":[
          {"visible":true,"closed":false,"buyout_price":400,"starting_price":300,"item":{"attributes":[
            {"url_name":"multishot","positive":true},{"url_name":"toxin_damage","positive":true},
            {"url_name":"critical_chance","positive":false}]}},
          {"visible":true,"closed":false,"buyout_price":null,"starting_price":350,"item":{"attributes":[
            {"url_name":"multishot","positive":true},{"url_name":"base_damage_/_melee_damage","positive":true},
            {"url_name":"critical_chance","positive":false}]}},
          {"visible":true,"closed":false,"buyout_price":40,"starting_price":40,"item":{"attributes":[
            {"url_name":"zoom","positive":true},{"url_name":"recoil","positive":true}]}},
          {"visible":true,"closed":false,"buyout_price":null,"starting_price":88888,"item":{"attributes":[
            {"url_name":"zoom","positive":true}]}},
          {"visible":false,"closed":false,"buyout_price":900,"starting_price":900,"item":{"attributes":[]}}
        ]}}"#;
        let rows = listings(body).unwrap();
        assert_eq!(
            rows.len(),
            3,
            "placeholders and hidden listings are dropped"
        );
        let d = demand(&rows, &["Multidisparo".into(), "Toxina".into()]);
        assert_eq!(d.listings, 3);
        assert_eq!(d.median, Some(350));
        assert_eq!(d.wanted[0], ("Multidisparo".into(), 100));
        assert_eq!(d.curse.as_deref(), Some("Prob. crítica"));
        assert_eq!(d.similar, Some((1, 400)));
    }

    #[test]
    #[ignore = "public data integration"]
    fn live_auctions() {
        let d = fetch("Phenmor", &["Multidisparo".into(), "Daño".into()]).unwrap();
        println!("{d:?}");
        assert!(d.listings > 10);
    }
}
