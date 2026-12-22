#[path = "riven_advice.rs"]
pub mod advice;
#[path = "riven_market.rs"]
pub mod auctions;
#[path = "riven_glossary.rs"]
pub mod glossary;
#[path = "riven_overframe.rs"]
pub mod overframe;
#[path = "prime_watch.rs"]
pub mod prime_watch;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, io::Read, path::Path, time::Duration};

pub fn is_riven(id: &str) -> bool {
    id.starts_with("/Lotus/Upgrades/Mods/Randomized/") && id.contains("RandomMod")
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Detail {
    pub image: Option<String>,
    pub mastery: Option<u64>,
    pub analysis: Vec<Option<RollAnalysis>>,
    pub values: Vec<Option<String>>,
    pub polarity: Option<String>,
    pub group: String,
    pub weapon: Option<String>,
    pub rolls: Option<u64>,
    pub traits: Vec<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub at: i64,
    pub mods: Vec<Detail>,
}

pub struct Weapon {
    pub name: String,
    pub image: Option<String>,
    pub disposition: Option<f64>,
}

#[derive(Serialize, Deserialize)]
pub struct RollAnalysis {
    pub grade: String,
    pub range: String,
}

// Community scale from https://tome-wyrm.github.io/riven-calculator-site/src/engine.js
// Use the original roll, before display rounding. Smaller curses score higher.
fn grade(roll: u64, curse: bool) -> &'static str {
    let score = (roll as f64 / 0x3fff_ffff as f64 - 0.5) * if curse { -20. } else { 20. };
    [
        (9.5, "S"),
        (7.5, "A+"),
        (5.5, "A"),
        (3.5, "A-"),
        (1.5, "B+"),
        (-1.5, "B"),
        (-3.5, "B-"),
        (-5.5, "C+"),
        (-7.5, "C"),
        (-9.5, "C-"),
    ]
    .into_iter()
    .find(|(min, _)| score >= *min)
    .map_or("F", |(_, g)| g)
}

// https://tome-wyrm.github.io/riven-calculator-site/src/cycle.js
pub fn kuva_cost(completed: u64, cycles: u32) -> u64 {
    const COST: [u64; 10] = [900, 1000, 1200, 1400, 1700, 2000, 2350, 2750, 3150, 3500];
    let start = completed.min(9) as usize;
    let early = (9 - start).min(cycles as usize);
    COST[start..start + early].iter().sum::<u64>() + (u64::from(cycles) - early as u64) * COST[9]
}

// Base coefficients and roll scaling from the community RivenParser data:
// https://github.com/calamity-inc/warframe-riven-info/blob/senpai/RivenParser.js
fn estimate(
    id: &str,
    f: &Value,
    tag: &str,
    roll: u64,
    negative: bool,
    disposition: f64,
) -> Option<(String, RollAnalysis)> {
    static BASES: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../assets/riven-bases.json"))
            .expect("valid Riven coefficients")
    });
    let base = BASES[id.rsplit('/').next()?][tag].as_f64()?;
    let positives = f["buffs"].as_array()?.len();
    let negatives = f["curses"].as_array().map_or(0, Vec::len);
    if !disposition.is_finite() || disposition <= 0. || roll > 0x3fff_ffff || negatives > 1 {
        return None;
    }
    let scale = match (positives, negative) {
        (2, true) => -0.33,
        (3, true) => -0.5,
        (2, false) => 0.66,
        (3, false) => 0.5,
        _ => return None,
    };
    let boost = if !negative && negatives == 1 {
        1.25
    } else {
        1.0
    };
    let rank = f["lvl"].as_u64().unwrap_or_default();
    if rank > 8 {
        return None;
    }
    let mid = base * 15.0 * disposition * scale * boost * (rank + 1) as f64;
    let display = |value: f64| match tag {
        "ComboDurationMod" => format!("{value:+.1} s"),
        "WeaponMeleeRangeIncMod" => format!("{value:+.1} m"),
        "WeaponMeleeComboInitialBonusMod" => format!("{value:+.1}"),
        _ if tag.contains("FactionDamage") => format!("×{:.2}", 1.0 + value),
        _ => format!("{:+.1} %", 100.0 * value),
    };
    let span = mid.abs() * 0.1;
    let analysis = RollAnalysis {
        grade: grade(roll, negative).into(),
        range: format!("{} … {}", display(mid - span), display(mid + span)),
    };
    Some((
        display(mid * (0.9 + 0.2 * roll as f64 / 1073741823.0)),
        analysis,
    ))
}

fn parse(body: &[u8], name: impl Fn(&str) -> Option<Weapon>) -> Option<Vec<Detail>> {
    let data: Value = serde_json::from_slice(body).ok()?;
    Some(
        data["Upgrades"]
            .as_array()?
            .iter()
            .filter_map(|row| {
                let id = row["ItemType"].as_str()?;
                if !is_riven(id) {
                    return None;
                }
                let fp = &row["UpgradeFingerprint"];
                let decoded;
                let f = if let Some(s) = fp.as_str() {
                    decoded = serde_json::from_str::<Value>(s).ok()?;
                    &decoded
                } else {
                    fp
                };
                let rank = f["lvl"].as_u64().unwrap_or_default();
                let weapon = f["compat"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .and_then(&name);
                let mut values = Vec::new();
                let mut analysis = Vec::new();
                let mut traits = Vec::new();
                for (key, sign) in [("buffs", "+"), ("curses", "−")] {
                    for entry in f[key].as_array().into_iter().flatten() {
                        if let Some(tag) = entry["Tag"].as_str() {
                            let estimate = entry["Value"].as_u64().and_then(|roll| {
                                estimate(
                                    id,
                                    f,
                                    tag,
                                    roll,
                                    key == "curses",
                                    weapon.as_ref()?.disposition?,
                                )
                            });
                            let (value, stats) = estimate.unzip();
                            values.push(value);
                            analysis.push(stats);
                            traits.push(format!("{sign}{}", stat(tag, id.contains("Melee"))))
                        }
                    }
                }
                Some(Detail {
                    group: if rank == 0 {
                        id.into()
                    } else {
                        format!("{id}#{rank}")
                    },
                    image: weapon.as_ref().and_then(|w| w.image.clone()),
                    weapon: weapon.map(|w| w.name),
                    mastery: f["lvlReq"].as_u64().filter(|v| *v > 0),
                    polarity: f["pol"].as_str().map(str::to_owned),
                    analysis,
                    values,
                    rolls: f["rerolls"].as_u64(),
                    traits,
                })
            })
            .collect(),
    )
}
fn write(dir: &Path, file: &str, data: &impl Serialize) -> Result<()> {
    let tmp = dir.join(format!("{file}.tmp"));
    fs::write(&tmp, serde_json::to_vec(data)?)?;
    fs::rename(tmp, dir.join(file))?;
    Ok(())
}
pub fn save(dir: &Path, at: i64, body: &[u8], name: impl Fn(&str) -> Option<Weapon>) -> Result<()> {
    let mods = parse(body, name).unwrap_or_default();
    write(dir, "rivens.json", &Snapshot { at, mods })
}

#[derive(Serialize, Deserialize)]
pub struct Trade {
    #[serde(rename = "itemType")]
    pub class: String,
    pub compatibility: Option<String>,
    pub rerolled: bool,
    pub pop: f64,
    pub median: f64,
}
#[derive(Serialize, Deserialize)]
pub struct Market {
    pub date: String,
    pub trades: Vec<Trade>,
}
fn decode(s: &str) -> Result<Vec<Trade>> {
    // DE also serves JavaScript object literals with bare keys and single-quoted strings.
    let trades: Vec<Trade> = match serde_json::from_str(s) {
        Ok(rows) => rows,
        Err(_) => {
            let keys = regex::Regex::new(r"(?m)^(\s*)(\w+):")?;
            serde_json::from_str(&keys.replace_all(s, r#"$1"$2":"#).replace('\'', "\""))?
        }
    };
    ensure!(
        !trades.is_empty()
            && trades
                .iter()
                .all(|t| t.median >= 0. && (0.0..=100.).contains(&t.pop))
    );
    Ok(trades)
}
pub fn market(dir: &Path) -> Result<(Market, bool)> {
    let file = dir.join("weekly-rivens.json");
    let cache = fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice::<Market>(&b).ok());
    if let Ok(age) = file
        .metadata()
        .and_then(|m| m.modified())
        .map(|m| m.elapsed())
        && matches!(age,Ok(d) if d.as_secs()<86400)
        && let Some(m) = cache
    {
        return Ok((m, false));
    }
    let fetch = || -> Result<Market> {
        let response = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()?
            .get("https://www-static.warframe.com/repos/weeklyRivensPC.json")
            .send()?
            .error_for_status()?;
        let date = response
            .headers()
            .get("last-modified")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.get(5..16))
            .unwrap_or("sin fecha")
            .to_owned();
        let mut body = String::new();
        response.take(2_000_000).read_to_string(&mut body)?;
        Ok(Market {
            date,
            trades: decode(&body)?,
        })
    };
    match fetch() {
        Ok(m) => {
            let _ = write(dir, "weekly-rivens.json", &m);
            Ok((m, false))
        }
        Err(e) => cache.map(|m| (m, true)).ok_or(e),
    }
}
fn stat(tag: &str, melee: bool) -> &str {
    match tag.rsplit('/').next().unwrap_or(tag) {
        "WeaponFireDamageMod" => "Calor",
        "WeaponFreezeDamageMod" => "Frío",
        "WeaponElectricityDamageMod" => "Electricidad",
        "WeaponToxinDamageMod" => "Toxina",
        "WeaponCritChanceMod" => "Prob. crítica",
        "WeaponCritDamageMod" => "Daño crítico",
        "WeaponDamageAmountMod" | "WeaponMeleeDamageMod" => "Daño",
        "WeaponFireIterationsMod" => "Multidisparo",
        "WeaponZoomMod" | "WeaponZoomFovMod" => "Zoom",
        "WeaponProcChanceMod" | "WeaponStunChanceMod" => "Prob. de estado",
        "WeaponClipMaxMod" => "Cargador",
        "WeaponReloadSpeedMod" => "Recarga",
        "WeaponRecoilMod" | "WeaponRecoilReductionMod" => "Retroceso",
        "WeaponAmmoMaxMod" => "Munición",
        "WeaponMeleeRangeMod" | "WeaponMeleeRangeIncMod" => "Alcance",
        "WeaponFireRateMod" if melee => "Velocidad de ataque",
        "WeaponFireRateMod" => "Cadencia",
        "WeaponMeleeComboEfficiencyMod" => "Eficiencia de ataque pesado",
        "WeaponMeleeComboBonusOnHitMod" => "Prob. de combo adicional",
        "WeaponMeleeComboPointsOnHitMod" => "Obtención de combo",
        "WeaponMeleeComboInitialBonusMod" => "Combo inicial",
        "WeaponArmorPiercingDamageMod" => "Perforación",
        "WeaponSlashDamageMod" => "Cortante",
        "WeaponImpactDamageMod" => "Impacto",
        "WeaponProcTimeMod" => "Duración de estado",
        "WeaponMeleeFinisherDamageMod" => "Daño de remate",
        "SlideAttackCritChanceMod" => "Prob. crítica al deslizar",
        "WeaponProjectileSpeedMod" => "Velocidad de proyectil",
        "WeaponPunctureDepthMod" => "Atravesar",
        "WeaponMeleeComboDurationMod" | "ComboDurationMod" => "Duración de combo",
        "WeaponFactionDamageCorpus" | "WeaponMeleeFactionDamageCorpus" => "Corpus",
        "WeaponFactionDamageGrineer" | "WeaponMeleeFactionDamageGrineer" => "Grineer",
        "WeaponFactionDamageInfested" | "WeaponMeleeFactionDamageInfested" => "Infestados",
        other => other,
    }
}
/// Official English names for the stat labels the panel stores, matches and sends with Spanish
/// keys: the Spanish label stays the identity, and this is only what is drawn in English.
pub fn stat_en(name: &str) -> Option<&'static str> {
    Some(match name {
        "Calor" => "Heat",
        "Frío" => "Cold",
        "Electricidad" => "Electricity",
        "Toxina" => "Toxin",
        "Prob. crítica" => "Critical Chance",
        "Daño crítico" => "Critical Damage",
        "Daño" => "Damage",
        "Multidisparo" => "Multishot",
        "Zoom" => "Zoom",
        "Prob. de estado" => "Status Chance",
        "Cargador" => "Magazine Capacity",
        "Recarga" => "Reload Speed",
        "Retroceso" => "Recoil",
        "Munición" => "Ammo Maximum",
        "Alcance" => "Range",
        "Velocidad de ataque" => "Attack Speed",
        "Cadencia" => "Fire Rate",
        "Eficiencia de ataque pesado" => "Heavy Attack Efficiency",
        "Prob. de combo adicional" => "Additional Combo Count Chance",
        "Obtención de combo" => "Combo Count Chance",
        "Combo inicial" => "Initial Combo",
        "Perforación" => "Puncture",
        "Cortante" => "Slash",
        "Impacto" => "Impact",
        "Duración de estado" => "Status Duration",
        "Daño de remate" => "Finisher Damage",
        "Prob. crítica al deslizar" => "Critical Chance for Slide Attack",
        "Velocidad de proyectil" => "Projectile Speed",
        "Atravesar" => "Punch Through",
        "Duración de combo" => "Combo Duration",
        "Corpus" => "Corpus",
        "Grineer" => "Grineer",
        "Infestados" => "Infested",
        "Viral" => "Viral",
        "Corrosivo" => "Corrosive",
        "Explosión" => "Blast",
        "Radiación" => "Radiation",
        "Gas" => "Gas",
        "Magnético" => "Magnetic",
        "Orokin" => "Orokin",
        "Scaldra" => "Scaldra",
        "Techrot" => "Techrot",
        // Recipe, market and glossary labels that `stat` does not produce.
        "Daño a puntos débiles" | "Daño en punto débil" => "Weak Point Damage",
        "Prob. crítica en punto débil" | "Prob. crítica en puntos débiles" => {
            "Weak Point Critical Chance"
        }
        "Eficiencia de munición" => "Ammo Efficiency",
        "Recarga enfundada" => "Holstered Reload",
        "Daño de estado" => "Status Damage",
        "Daño de ataque pesado" => "Heavy Attack Damage",
        "Velocidad de preparación pesada" | "Carga de ataque pesado" => {
            "Heavy Attack Wind Up Speed"
        }
        "Ángulo de bloqueo" | "Ángulo de parada" => "Parry Angle",
        "Daño de golpe contra el suelo" | "Daño de golpe en el suelo" => "Slam Attack Damage",
        "Daño contra Orokin" => "Damage to Orokin",
        "Daño contra Techrot" => "Damage to Techrot",
        "Daño contra Scaldra" => "Damage to Scaldra",
        _ => return None,
    })
}

/// A stat label as drawn: the stored Spanish name, or its English name when English is chosen.
pub fn stat_label(name: &str) -> String {
    if crate::i18n::is_en()
        && let Some(en) = stat_en(name)
    {
        return en.to_owned();
    }
    name.to_owned()
}

/// A trait (`+Calor`, `−Zoom`) as drawn, sign kept.
pub fn trait_label(tag: &str) -> String {
    let rest = tag.trim_start_matches(['+', '−', '-']);
    let prefix = &tag[..tag.len() - rest.len()];
    match stat_en(rest.trim()) {
        Some(en) if crate::i18n::is_en() => format!("{prefix}{en}"),
        _ => tag.to_owned(),
    }
}

/// A stat label in both languages, for search.
pub fn stat_search(name: &str) -> String {
    match stat_en(name) {
        Some(en) if en != name => format!("{name} {en}"),
        _ => name.to_owned(),
    }
}

fn kind_in(class: &str, en: bool) -> &str {
    match class.trim_end_matches(" Riven Mod") {
        "Pistol" if en => "Pistol",
        "Pistol" => "Pistola",
        "Melee" if en => "Melee",
        "Melee" => "Cuerpo a cuerpo",
        "Shotgun" if en => "Shotgun",
        "Shotgun" => "Escopeta",
        "Archgun" if en => "Archgun",
        "Archgun" => "Archcañón",
        other => other,
    }
}

/// A riven class (`Pistol Riven Mod`) as drawn: `Pistola` in Spanish, `Pistol` in English.
pub fn kind_label(class: &str) -> &str {
    kind_in(class, crate::i18n::is_en())
}

/// A class's English label.
pub fn kind_label_en(class: &str) -> &str {
    kind_in(class, true)
}

/// A class's labels in both languages, for search (`Pistola Pistol`).
pub fn kind_search(class: &str) -> String {
    let (es, en) = (kind_in(class, false), kind_in(class, true));
    if es == en {
        es.to_owned()
    } else {
        format!("{es} {en}")
    }
}

/// A recipe kind (`Todos`, `A distancia`, `Cuerpo a cuerpo`) as drawn.
pub fn recipe_kind_label(kind: &str) -> &str {
    match kind {
        "Todos" => tr!("Todos", "All"),
        "A distancia" => tr!("A distancia", "Ranged"),
        "Cuerpo a cuerpo" => tr!("Cuerpo a cuerpo", "Melee"),
        other => other,
    }
}

/// A recipe kind in both languages, for search.
pub fn recipe_kind_search(kind: &str) -> String {
    match kind {
        "Todos" => "Todos All".to_owned(),
        "A distancia" => "A distancia Ranged".to_owned(),
        "Cuerpo a cuerpo" => "Cuerpo a cuerpo Melee".to_owned(),
        other => other.to_owned(),
    }
}

pub const RECIPES: &[(&str, &str, &str, &str)] = &[
    ("Todos", "Toxina", "Calor", "Gas"),
    ("Todos", "Toxina", "Electricidad", "Corrosivo"),
    ("Todos", "Toxina", "Frío", "Viral"),
    ("Todos", "Calor", "Electricidad", "Radiación"),
    ("Todos", "Calor", "Frío", "Explosión"),
    ("Todos", "Electricidad", "Frío", "Magnético"),
    ("Todos", "Corpus", "Grineer", "Daño contra Orokin"),
    ("Todos", "Corpus", "Infestados", "Daño contra Techrot"),
    ("Todos", "Infestados", "Grineer", "Daño contra Scaldra"),
    ("A distancia", "Daño", "Zoom", "Daño a puntos débiles"),
    (
        "A distancia",
        "Daño",
        "Multidisparo",
        "Daño a puntos débiles",
    ),
    (
        "A distancia",
        "Prob. crítica",
        "Zoom",
        "Prob. crítica en puntos débiles",
    ),
    (
        "A distancia",
        "Prob. crítica",
        "Multidisparo",
        "Prob. crítica en puntos débiles",
    ),
    (
        "A distancia",
        "Cargador",
        "Recarga",
        "Eficiencia de munición",
    ),
    (
        "A distancia",
        "Retroceso",
        "Munición",
        "Eficiencia de munición",
    ),
    ("A distancia", "Munición", "Recarga", "Recarga enfundada"),
    ("A distancia", "Munición", "Cargador", "Recarga enfundada"),
    ("A distancia", "Daño", "Prob. de estado", "Daño de estado"),
    (
        "Cuerpo a cuerpo",
        "Eficiencia de ataque pesado",
        "Prob. de combo adicional",
        "Daño de ataque pesado",
    ),
    (
        "Cuerpo a cuerpo",
        "Eficiencia de ataque pesado",
        "Duración de combo",
        "Velocidad de preparación pesada",
    ),
    (
        "Cuerpo a cuerpo",
        "Velocidad de ataque",
        "Alcance",
        "Ángulo de bloqueo",
    ),
    (
        "Cuerpo a cuerpo",
        "Daño",
        "Velocidad de ataque",
        "Daño de golpe contra el suelo",
    ),
    (
        "Cuerpo a cuerpo",
        "Daño",
        "Prob. de estado",
        "Daño de estado",
    ),
];
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn individual() {
        let rows=parse(br#"{"Upgrades":[{"ItemType":"/Lotus/Upgrades/Mods/Randomized/AverageRandomMod","UpgradeFingerprint":"{\"lvl\":8,\"compat\":\"A\",\"rerolls\":2,\"curses\":[{\"Tag\":\"WeaponZoomMod\"}]}"},{"ItemType":"/Lotus/Upgrades/Mods/Randomized/AverageRandomMod","UpgradeFingerprint":{"lvl":8,"compat":"B"}},{"ItemType":"regular"}]}"#,|s|Some(Weapon{name:s.into(),image:None,disposition:None})).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].traits, ["−Zoom"]);
        assert!(rows[0].group.ends_with("#8"));
        assert_eq!(rows[1].weapon.as_deref(), Some("B"));
        assert_eq!(rows[1].rolls, None);
    }
    #[test]
    fn individual_stats_use_weapon_disposition_and_mod_rank() {
        let body=br#"{"Upgrades":[{"ItemType":"/Lotus/Upgrades/Mods/Randomized/LotusRifleRandomModRare","UpgradeFingerprint":{"compat":"rifle","lvl":8,"lvlReq":12,"pol":"AP_ATTACK","buffs":[{"Tag":"WeaponCritChanceMod","Value":1073741823},{"Tag":"WeaponFireDamageMod","Value":0}]}}]}"#;
        let rows = parse(body, |_| {
            Some(Weapon {
                name: "Braton".into(),
                image: Some("Braton.png".into()),
                disposition: Some(1.2),
            })
        })
        .unwrap();
        let d = &rows[0];
        assert_eq!(d.weapon.as_deref(), Some("Braton"));
        assert_eq!(d.image.as_deref(), Some("Braton.png"));
        assert_eq!(d.mastery, Some(12));
        assert_eq!(d.values[0].as_deref(), Some("+196.0 %"));
        let a = d.analysis[0].as_ref().unwrap();
        assert_eq!(a.grade, "S");
        assert_eq!(a.range, "+160.4 % … +196.0 %");
        assert_eq!(d.analysis[1].as_ref().unwrap().grade, "F");
        assert_eq!(d.traits[1], "+Calor");
        let unknown = parse(body, |_| None).unwrap();
        assert_eq!(unknown[0].values, [None, None]);
        assert_eq!(unknown[0].traits, d.traits);
    }
    #[test]
    fn roll_analysis_and_legacy_data() {
        assert_eq!(grade(0, true), "S");
        assert_eq!(grade(0x3fff_ffff, true), "F");
        assert_eq!(grade(0x2000_0000, false), "B");
        let old: Detail = serde_json::from_str(r#"{"values":["+20 %"]}"#).unwrap();
        assert!(old.analysis.is_empty());
    }
    #[test]
    fn kuva_escalates_then_caps() {
        assert_eq!(kuva_cost(0, 0), 0);
        assert_eq!(kuva_cost(0, 3), 3100);
        assert_eq!(kuva_cost(8, 3), 10150);
        assert_eq!(kuva_cost(u64::MAX, 10), 35000);
    }
    #[test]
    fn weekly() {
        let m=decode("[{\n itemType: 'Rifle Riven Mod',\n compatibility: 'Paris',\n rerolled: true,\n pop: 7,\n median: 15.5\n}]").unwrap();
        assert_eq!(m[0].median, 15.5);
        assert!(decode("[]").is_err());
    }
}
