use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, io::Read, path::Path, time::Duration};

pub fn is_riven(id: &str) -> bool {
    id.starts_with("/Lotus/Upgrades/Mods/Randomized/") && id.contains("RandomMod")
}

#[derive(Default, Serialize, Deserialize)]
pub struct Detail {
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

fn parse(body: &[u8], name: impl Fn(&str) -> Option<String>) -> Option<Vec<Detail>> {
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
                let mut traits = Vec::new();
                for (key, sign) in [("buffs", "+"), ("curses", "−")] {
                    for entry in f[key].as_array().into_iter().flatten() {
                        if let Some(tag) = entry["Tag"].as_str() {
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
                    weapon: f["compat"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .and_then(&name),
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
pub fn save(dir: &Path, at: i64, body: &[u8], name: impl Fn(&str) -> Option<String>) -> Result<()> {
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
        let rows=parse(br#"{"Upgrades":[{"ItemType":"/Lotus/Upgrades/Mods/Randomized/AverageRandomMod","UpgradeFingerprint":"{\"lvl\":8,\"compat\":\"A\",\"rerolls\":2,\"curses\":[{\"Tag\":\"WeaponZoomMod\"}]}"},{"ItemType":"/Lotus/Upgrades/Mods/Randomized/AverageRandomMod","UpgradeFingerprint":{"lvl":8,"compat":"B"}},{"ItemType":"regular"}]}"#,|s|Some(s.into())).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].traits, ["−Zoom"]);
        assert!(rows[0].group.ends_with("#8"));
        assert_eq!(rows[1].weapon.as_deref(), Some("B"));
        assert_eq!(rows[1].rolls, None);
    }
    #[test]
    fn weekly() {
        let m=decode("[{\n itemType: 'Rifle Riven Mod',\n compatibility: 'Paris',\n rerolled: true,\n pop: 7,\n median: 15.5\n}]").unwrap();
        assert_eq!(m[0].median, 15.5);
        assert!(decode("[]").is_err());
    }
}
