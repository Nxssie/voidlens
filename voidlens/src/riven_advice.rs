//! Rolls & Resources (Megrim, Valkyrial and Lia): read straight from the community sheet, with
//! Tome Wyrm's generated copy as the fallback and the source of the weapon table.
//! Tier labels are local heuristics for ordinary cycles, not market grades.
use super::{Detail, kuva_cost};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::Path,
    time::Duration,
};

#[derive(Serialize, Deserialize)]
pub struct Guide {
    picks: HashMap<String, Vec<[String; 5]>>,
    families: HashMap<String, String>,
    weapons: Vec<(String, String, u8, String)>,
    /// Where the picks came from and how fresh they are, as the panel says it.
    #[serde(default)]
    pub source: String,
}

/// The community sheet, exported as CSV. Its first tab is the recommended rolls.
const SHEET: &str = "https://docs.google.com/spreadsheets/d/1OQGKpWXeoPaN0Cy7mTvVZMRcwvZXgIC3EO1AIRAkwDg/export?format=csv";

/// RFC 4180 rows: quoted fields may hold commas, quotes ("") and line breaks.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let mut row = vec![];
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// The sheet's rows in the shape Tome Wyrm generates: per riven family, best first,
/// `[positive 1, positive 2, positive 3, negatives, notes]`. A family starts at a `[Name]` cell;
/// rows below it with an empty name are its alternatives. `[Vinquibus] (Melee)` is its own family.
fn sheet_picks(text: &str) -> HashMap<String, Vec<[String; 5]>> {
    let mut picks: HashMap<String, Vec<[String; 5]>> = HashMap::new();
    let mut family: Option<String> = None;
    for mut row in csv_rows(text) {
        row.resize(9, String::new());
        let name = row[0].trim();
        if let Some(rest) = name.strip_prefix('[') {
            let Some((base, tail)) = rest.split_once(']') else {
                family = None;
                continue;
            };
            family = Some(if tail.to_lowercase().contains("melee") {
                format!("{} (melee)", base.trim())
            } else {
                base.trim().to_owned()
            });
        } else if !name.is_empty() {
            family = None;
            continue;
        }
        let Some(family) = &family else { continue };
        if row[1].trim().is_empty() {
            continue;
        }
        picks.entry(family.clone()).or_default().push([
            row[1].clone(),
            row[2].clone(),
            row[3].clone(),
            row[6].clone(),
            row[8].clone(),
        ]);
    }
    picks
}

// Only decode the generated JSON literals. Never execute downloaded JavaScript.
fn literal<T: serde::de::DeserializeOwned>(source: &str, key: &str) -> Result<T> {
    let (_, body) = source
        .split_once(&format!("export const {key} = "))
        .context("missing table")?;

    let mut json = String::new();
    for line in body.lines() {
        let line = line.trim();
        if (line.starts_with(']') || line.starts_with('}')) && json.ends_with(',') {
            json.pop();
        }
        json.push_str(line.trim_end_matches(';'));
        if line.ends_with(';') {
            break;
        }
    }
    Ok(serde_json::from_str(&json)?)
}
/// Where a guide came from, as stored (in Spanish), drawn in the app's language.
pub fn source_label(source: &str) -> String {
    if !crate::i18n::is_en() {
        return source.to_owned();
    }
    if let Some(date) = source.strip_prefix("Copia de Tome Wyrm del ") {
        format!("Tome Wyrm copy from {date}")
    } else if let Some(date) = source.strip_prefix("Hoja comunitaria leída el ") {
        format!("Community sheet read on {date}")
    } else {
        source.to_owned()
    }
}

fn fetch() -> Result<Guide> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let read = |name: &str| -> Result<String> {
        let mut s = String::new();
        client
            .get(format!(
                "https://tome-wyrm.github.io/riven-calculator-site/src/data/{name}.js"
            ))
            .send()?
            .error_for_status()?
            .take(600_001)
            .read_to_string(&mut s)?;
        ensure!(s.len() < 600_001);
        Ok(s)
    };
    let p = read("picks")?;
    let updated: String = literal(&p, "PICKS_UPDATED").unwrap_or_default();
    let mut guide = Guide {
        picks: literal(&p, "PICKS")?,
        families: literal(&p, "PICK_FAMILY")?,
        weapons: literal(&read("weapons")?, "WEAPONS")?,
        // Kept in Spanish, as cached on disk; `source_label` draws it in the app's language.
        source: format!("Copia de Tome Wyrm del {updated}"),
    };
    ensure!(guide.picks.len() > 200 && guide.weapons.len() > 400);
    // The sheet itself is ahead of the copy whenever its editors change it; the copy only moves
    // when Tome Wyrm regenerates it.
    let mut sheet = String::new();
    let live = client
        .get(SHEET)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .ok()
        .and_then(|r| r.take(3_000_001).read_to_string(&mut sheet).ok())
        .filter(|n| *n <= 3_000_000)
        .map(|_| sheet_picks(&sheet))
        .filter(|picks| picks.len() > 200);
    if let Some(mut picks) = live {
        // A family the sheet lost keeps the copy's rows rather than going unrated.
        for (family, rows) in std::mem::take(&mut guide.picks) {
            picks.entry(family).or_insert(rows);
        }
        guide.picks = picks;
        guide.source = format!("Hoja comunitaria leída el {}", today());
    }
    Ok(guide)
}
fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}")
}

pub fn load(dir: &Path) -> Option<Guide> {
    const FILE: &str = "riven-guide.json";
    let path = dir.join(FILE);
    let cached = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if cached.is_some()
        && path
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d.as_secs() < 86400)
    {
        return cached;
    }
    if let Ok(g) = fetch() {
        let _ = super::write(dir, FILE, &g);
        Some(g)
    } else {
        cached
    }
}

type Stat = &'static str;
const STATS: &[(&str, Stat)] = &[
    ("MS", "Multidisparo"),
    ("DMG", "Daño"),
    ("CC", "Prob. crítica"),
    ("CD", "Daño crítico"),
    ("SC", "Prob. de estado"),
    ("SD", "Duración de estado"),
    ("FR", "Cadencia"),
    ("AS", "Velocidad de ataque"),
    ("RNG", "Alcance"),
    ("PT", "Atravesar"),
    ("RLS", "Recarga"),
    ("IC", "Combo inicial"),
    ("CCC", "Prob. de combo adicional"),
    ("FIN", "Daño de remate"),
    ("SLIDE", "Prob. crítica al deslizar"),
    ("TOX", "Toxina"),
    ("ELEC", "Electricidad"),
    ("HEAT", "Calor"),
    ("COLD", "Frío"),
    ("IMP", "Impacto"),
    ("PUNC", "Perforación"),
    ("SL", "Cortante"),
    ("MC", "Cargador"),
    ("PFS", "Velocidad de proyectil"),
    ("REC", "Retroceso"),
    ("Z", "Zoom"),
    ("AMMO", "Munición"),
    ("DTG", "Grineer"),
    ("DTC", "Corpus"),
    ("DTI", "Infestados"),
    ("EFF", "Eficiencia de ataque pesado"),
    ("COMBO", "Duración de combo"),
    ("GAIN", "Obtención de combo"),
];
struct Pool {
    pos: Vec<Stat>,
    neg: Vec<Stat>,
}
fn pool(class: &str, ips: &str) -> Pool {
    let mut p = Pool {
        pos: vec![],
        neg: vec![],
    };
    for &(k, name) in STATS {
        let melee = class == "melee";
        if matches!(
            k,
            "AS" | "RNG" | "IC" | "CCC" | "FIN" | "SLIDE" | "EFF" | "COMBO" | "GAIN"
        ) && !melee
        {
            continue;
        }
        if melee
            && matches!(
                k,
                "MS" | "FR" | "PT" | "RLS" | "MC" | "PFS" | "REC" | "Z" | "AMMO"
            )
        {
            continue;
        }
        if class == "archgun" && matches!(k, "REC" | "Z" | "PFS") {
            continue;
        }
        if let Some(i) = ["IMP", "PUNC", "SL", "Z", "REC", "AMMO", "MC", "PFS"]
            .iter()
            .position(|&x| x == k)
            && matches!(ips.as_bytes().get(i), Some(b'n' | b'v'))
        {
            continue;
        }
        if k != "GAIN" {
            p.pos.push(name)
        }
        if !(matches!(k, "TOX" | "HEAT" | "COLD" | "ELEC" | "PT" | "IC" | "CCC")
            || melee && k == "DMG")
        {
            p.neg.push(name)
        }
    }
    p
}
// A slash separates equivalent choices. ">" starts a lower priority group.
// Ignore qualified picks (variant/build dependent), never split inside their notes.
fn choices(cell: &str, pool: &[Stat]) -> Vec<(Stat, bool)> {
    let mut out = vec![];
    let mut depth = 0usize;
    let mut priority = 0;
    let mut top = None;
    let mut token = String::new();
    for ch in cell.chars().chain(std::iter::once(',')) {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && matches!(ch, '>' | '/' | ',') {
            let code = token.trim().trim_end_matches('*');
            if let Some(&(_, name)) = STATS.iter().find(|(k, _)| *k == code)
                && pool.contains(&name)
                && !out.iter().any(|&(n, _)| n == name)
            {
                out.push((name, *top.get_or_insert(priority) == priority));
            }
            token.clear();
            if ch == '>' {
                priority += 1
            }
        } else {
            token.push(ch)
        }
    }
    out
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Roll {
    pos: Vec<Stat>,
    neg: Option<Stat>,
}
impl Roll {
    fn text(&self) -> String {
        let mut s = self
            .pos
            .iter()
            .map(|stat| super::stat_label(stat))
            .collect::<Vec<_>>()
            .join(" + ");
        if let Some(n) = self.neg {
            s.push_str(&format!(" · −{}", super::stat_label(n)))
        }
        s
    }
}
type Goals = BTreeMap<Roll, u8>;
fn targets(rows: &[[String; 5]], p: &Pool) -> Goals {
    let mut goals = Goals::new();
    for row in rows.iter().take(8) {
        let slots: Vec<_> = row[..3]
            .iter()
            .map(|s| choices(s, &p.pos))
            .filter(|s| !s.is_empty())
            .collect();
        if slots.len() < 2 {
            continue;
        }
        let curses = choices(&row[3], &p.neg);
        for &(a, top_a) in &slots[0] {
            for &(b, top_b) in &slots[1] {
                if a == b {
                    continue;
                }
                for c in std::iter::once(None)
                    .chain(slots.get(2).into_iter().flatten().copied().map(Some))
                {
                    let (c, top_c) = c.map_or((None, false), |(s, t)| (Some(s), t));
                    if c == Some(a) || c == Some(b) {
                        continue;
                    }
                    let mut pos = vec![a, b];
                    pos.extend(c);
                    pos.sort();
                    for neg in std::iter::once(None).chain(curses.iter().copied().map(Some)) {
                        let (neg, top_neg) = neg.map_or((None, false), |(s, t)| (Some(s), t));
                        if neg.is_some_and(|n| pos.contains(&n)) {
                            continue;
                        }
                        if c.is_none() && neg.is_none() && slots.len() == 3 {
                            continue;
                        }
                        let best = top_a && top_b && top_c && top_neg;
                        let tier = if best { 5 } else { 4 };
                        let entry = goals
                            .entry(Roll {
                                pos: pos.clone(),
                                neg,
                            })
                            .or_default();
                        *entry = (*entry).max(tier);
                    }
                }
            }
        }
    }
    goals
}

fn current(d: &Detail) -> Option<Roll> {
    let mut roll = Roll {
        pos: vec![],
        neg: None,
    };
    for tag in &d.traits {
        let label = tag.trim_start_matches(['+', '−', '-']).trim();
        let name = STATS.iter().find(|(_, s)| *s == label)?.1;
        if tag.starts_with(['−', '-']) {
            if roll.neg.replace(name).is_some() {
                return None;
            }
        } else if tag.starts_with('+') {
            roll.pos.push(name)
        } else {
            return None;
        }
    }
    roll.pos.sort();
    (matches!(roll.pos.len(), 2 | 3)).then_some(roll)
}
fn tier(r: &Roll, goals: &Goals) -> u8 {
    if let Some(&t) = goals.get(r) {
        return t;
    }
    goals
        .keys()
        .map(|g| {
            let hits = r.pos.iter().filter(|x| g.pos.contains(x)).count();
            let harmful = r.neg.is_some_and(|n| g.pos.contains(&n));
            match (hits, harmful) {
                (0, true) => 0,
                (0, false) => 1,
                (1, true) => 1,
                (1, false) => 2,
                (_, true) => 2,
                _ => 3,
            }
        })
        .max()
        .unwrap_or(0)
}

// Community model: four equally likely shapes, uniform draws without replacement.
// Locking one stat fixes the current shape. Distinct unordered targets are disjoint.
fn odds(goals: &Goals, p: &Pool, r: &Roll, lock: Option<(Stat, bool)>) -> f64 {
    goals
        .keys()
        .map(|g| {
            let mut n = p.pos.len();
            let mut k = g.pos.len();
            let mut prob = 0.25;
            if let Some((name, curse)) = lock {
                if r.pos.len() != k
                    || r.neg.is_some() != g.neg.is_some()
                    || (if curse {
                        g.neg != Some(name)
                    } else {
                        !g.pos.contains(&name)
                    })
                {
                    return 0.;
                }
                prob = 1.;
                n -= usize::from(p.pos.contains(&name));
                k -= usize::from(!curse);
            }
            for i in 0..k {
                prob *= (k - i) as f64 / (n - i) as f64;
            }
            if g.neg.is_some() && !lock.is_some_and(|(_, curse)| curse) {
                prob /= p.neg.iter().filter(|x| !g.pos.contains(x)).count() as f64;
            }
            prob
        })
        .sum()
}
fn expected(done: u64, prob: f64) -> f64 {
    let mut survival = 1.;
    let mut sum = 0.;
    for i in done..9 {
        sum += survival * kuva_cost(i, 1) as f64;
        survival *= 1. - prob;
    }
    sum + survival * 3500. / prob
}
pub const TIERS: [&str; 6] = ["F", "D", "C", "B", "A", "S"];
pub struct Advice {
    pub tier: u8,
    pub goals: Vec<String>,
    pub reason: String,
    pub odds: String,
    pub lock: String,
    pub special: bool,
}
impl Guide {
    pub fn analyze(&self, d: &Detail) -> Option<Advice> {
        let weapon = d.weapon.as_deref()?.trim();
        let (name, class, _, ips) = self
            .weapons
            .iter()
            .find(|w| w.0.eq_ignore_ascii_case(weapon))?;
        let family = self.families.get(name).unwrap_or(name);
        let p = pool(class, ips);
        let goals = targets(self.picks.get(family)?, &p);
        if goals.is_empty() {
            return None;
        }
        let r = current(d)?;
        let t = tier(&r, &goals);
        let overlap = |g: &Roll| {
            g.pos.iter().filter(|stat| r.pos.contains(stat)).count()
                + usize::from(g.neg.is_some() && g.neg == r.neg)
        };
        let nearest = goals.keys().max_by_key(|g| (overlap(g), goals[*g]))?;
        let matched: Vec<_> = r
            .pos
            .iter()
            .filter(|s| nearest.pos.contains(s))
            .copied()
            .collect();
        let mut reason = if matched.is_empty() {
            tr!(
                "Ningún atributo positivo coincide con el objetivo más cercano.",
                "No positive attribute matches the nearest target."
            )
            .to_string()
        } else {
            let names = matched
                .iter()
                .map(|s| super::stat_label(s))
                .collect::<Vec<_>>()
                .join(" + ");
            trf!(
                "Coinciden con el objetivo más cercano · {}",
                "Matches the nearest target · {}",
                names
            )
        };
        if let Some(n) = r.neg {
            if nearest.neg == Some(n) {
                reason.push_str(&trf!(
                    " · −{} favorable",
                    " · −{} favourable",
                    super::stat_label(n)
                ));
            } else if nearest.pos.contains(&n) {
                reason.push_str(&trf!(
                    " · −{} penaliza un atributo buscado",
                    " · −{} penalises a sought attribute",
                    super::stat_label(n)
                ));
            }
        }
        let prob = odds(&goals, &p, &r, None);
        let mut best = None;
        let mut cost = expected(d.rolls.unwrap_or(9), prob);
        for lock in r
            .pos
            .iter()
            .map(|&s| (s, false))
            .chain(r.neg.map(|s| (s, true)))
        {
            let chance = odds(&goals, &p, &r, Some(lock));
            if chance <= 0. {
                continue;
            }
            let price = 2. * expected(d.rolls.unwrap_or(9), chance);
            if price < cost {
                cost = price;
                best = Some((lock, chance));
            }
        }
        let cost_text = |amount: f64| {
            if d.rolls.is_some() {
                let mut digits = format!("{amount:.0}");
                for i in (1..digits.len()).rev().skip(2).step_by(3) {
                    digits.insert(i, ' ');
                }
                trf!(
                    " · ≈ {digits} Kuva de media",
                    " · ≈ {digits} Kuva on average"
                )
            } else {
                String::new()
            }
        };
        let lock = match best {
            Some(((stat, curse), chance)) if d.rolls.is_some() => {
                let stat_text = format!(
                    "{}{}",
                    if curse { "−" } else { "+" },
                    super::stat_label(stat)
                );
                let percent = chance * 100.;
                let cost = cost_text(cost);
                trf!(
                    "Bloquear {stat_text} · {percent:.3} % por ciclo{cost}",
                    "Lock {stat_text} · {percent:.3} % per cycle{cost}"
                )
            }
            _ if d.rolls.is_none() => tr!(
                "Faltan los ciclos para comparar costes.",
                "Missing the cycle count to compare costs."
            )
            .into(),
            _ => tr!(
                "Sin bloqueo: menor coste medio estimado.",
                "No lock: lower average cost estimated."
            )
            .into(),
        };
        let mut examples: Vec<_> = goals.iter().collect();
        examples.sort_by_key(|(g, t)| std::cmp::Reverse((**t, overlap(g))));
        let special = matches!(family.as_str(), "Phenmor" | "Felarx" | "Laetum")
            && goals.keys().any(|g| g.neg == Some("Prob. crítica"));
        let mut shown = vec![];
        for grade in [5, 4] {
            for (g, _) in examples
                .iter()
                .filter(|(_, t)| **t == grade)
                .take(if grade == 5 { 1 } else { 2 })
            {
                shown.push(format!("{} · {}", TIERS[grade as usize], g.text()));
            }
        }
        Some(Advice {
            tier: t,
            reason,
            goals: shown,
            special,
            lock,
            odds: {
                let percent = prob * 100.;
                let cost = cost_text(expected(d.rolls.unwrap_or(9), prob));
                trf!(
                    "A o S sin bloqueo · {percent:.3} % por ciclo{cost}",
                    "A or S without lock · {percent:.3} % per cycle{cost}"
                )
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rifle() -> Guide {
        Guide {
            picks: HashMap::from([(
                "Phenmor".into(),
                vec![[
                    "MS".into(),
                    "TOX / FR".into(),
                    "COR > DMG / FR".into(),
                    "CC*".into(),
                    "".into(),
                ]],
            )]),
            families: HashMap::new(),
            weapons: vec![("Phenmor".into(), "rifle".into(), 0, "nnn".into())],
            source: String::new(),
        }
    }
    fn sample(tags: &[&str]) -> Detail {
        Detail {
            weapon: Some("Phenmor".into()),
            rolls: Some(12),
            traits: tags.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }
    #[test]
    fn distinguishes_combinations_and_skips_spliced() {
        let g = rifle();
        let s = g
            .analyze(&sample(&[
                "+Toxina",
                "+Multidisparo",
                "+Daño",
                "−Prob. crítica",
            ]))
            .unwrap();
        assert_eq!(s.tier, 5);
        assert!(s.special);
        let equally_good = g
            .analyze(&sample(&[
                "+Cadencia",
                "+Multidisparo",
                "+Daño",
                "−Prob. crítica",
            ]))
            .unwrap();
        assert_eq!(equally_good.tier, 5);
        assert!(equally_good.reason.contains("favorable"));
        assert_eq!(
            choices("VIR > DMG / FR > CC", &pool("rifle", "yyy").pos),
            vec![("Daño", true), ("Cadencia", true), ("Prob. crítica", false)]
        );
        assert!(choices("IMP(only/CC)", &pool("rifle", "yyy").pos).is_empty());
        assert!(!s.goals.join(" ").contains("Corrosivo"));
        assert_eq!(
            g.analyze(&sample(&["+Cadencia", "+Multidisparo", "−Prob. crítica"]))
                .unwrap()
                .tier,
            4
        );
        assert!(
            g.analyze(&sample(&["+Corrosivo", "+Multidisparo"]))
                .is_none()
        );
        assert_eq!(
            g.analyze(&sample(&["+Zoom", "+Cargador", "−Multidisparo"]))
                .unwrap()
                .tier,
            0
        );
    }
    #[test]
    fn shape_lock_and_missing_data() {
        let g = rifle();
        let plain = g.analyze(&sample(&["+Toxina", "+Multidisparo"])).unwrap();
        assert_eq!(plain.tier, 3);
        assert!(plain.lock.starts_with("Sin bloqueo"));
        let lock = g
            .analyze(&sample(&["+Multidisparo", "+Zoom", "−Prob. crítica"]))
            .unwrap();
        assert!(lock.lock.starts_with("Bloquear"));
        assert!(g.analyze(&Detail::default()).is_none());
        let mut d = sample(&["+Daño", "+Toxina"]);
        d.rolls = None;
        assert!(!g.analyze(&d).unwrap().odds.contains("Kuva"));
    }
    #[test]
    fn reads_the_sheet_like_the_generated_copy() {
        let csv = "ABBREVIATIONS,,,,,,,,\n\
Name,Positives (P),,,,,Negatives,,\n\
,,,,,,,,\n\
[Aegrit],CD,CC,VIR > DMG / TOX / FR,,,IMP > Z > REC,,\"* 4 grenades, so excess MS\"\n\
,,,,,,,,\n\
,MS*,CD,VIR > FR,,,,,\n\
[Vinquibus] (Rifle),MS,CD,CC,,,Z,,\n\
[Vinquibus] (Melee),AS,RNG,CD,,,FIN,,\n";
        let picks = sheet_picks(csv);
        assert_eq!(picks["Aegrit"].len(), 2);
        assert_eq!(picks["Aegrit"][0][2], "VIR > DMG / TOX / FR");
        assert_eq!(picks["Aegrit"][0][3], "IMP > Z > REC");
        assert_eq!(picks["Aegrit"][0][4], "* 4 grenades, so excess MS");
        assert_eq!(picks["Aegrit"][1][0], "MS*");
        assert_eq!(picks["Vinquibus"][0][0], "MS");
        assert_eq!(picks["Vinquibus (melee)"][0][0], "AS");
        assert!(!picks.contains_key("Name"));
        assert_eq!(today().len(), 10);
    }
    #[test]
    fn conditional_odds_and_kuva() {
        let pool = Pool {
            pos: vec!["a", "b", "c", "d"],
            neg: vec!["a", "b", "c", "d"],
        };
        let r = Roll {
            pos: vec!["a", "b"],
            neg: Some("c"),
        };
        let goals = Goals::from([(r.clone(), 4)]);
        assert!((odds(&goals, &pool, &r, None) - 1. / 48.).abs() < 1e-10);
        assert!((odds(&goals, &pool, &r, Some(("a", false))) - 1. / 6.).abs() < 1e-10);
        assert!((odds(&goals, &pool, &r, Some(("c", true))) - 1. / 3.).abs() < 1e-10);
        assert_eq!(expected(0, 1.), 900.);
        assert_eq!(expected(12, 0.5), 7000.);
    }
    #[test]
    #[ignore = "public data integration"]
    fn public_recommendations() {
        let g = fetch().unwrap();
        let count = g
            .weapons
            .iter()
            .filter(|w| {
                g.analyze(&Detail {
                    weapon: Some(w.0.clone()),
                    ..sample(&["+Daño", "+Toxina"])
                })
                .is_some()
            })
            .count();
        println!("{} of {} weapons · {}", count, g.weapons.len(), g.source);
        assert!(count > 300);
        for w in ["Phenmor", "Harmony", "Pandero", "Vulkar", "Cycron"] {
            let a = g
                .analyze(&Detail {
                    weapon: Some(w.into()),
                    ..sample(&["+Daño", "+Toxina"])
                })
                .unwrap();
            println!("{w} {:?} {}", a.goals, a.odds);
        }
    }
}
