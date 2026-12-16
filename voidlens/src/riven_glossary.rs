//! Reads an author's free-text riven note (English) for the attributes it asks for, and names
//! them as the riven panel does. Deterministic: a term is reported only when the note names it in
//! a riven context, so nothing is invented; anything the glossary does not know is left out and
//! the original text stays beside the result.

/// English terms and abbreviations, longest first within each entry's family, with the panel's
/// name. Matching is case-insensitive and on word boundaries.
const TERMS: &[(&str, &str)] = &[
    (
        "critical chance for slide attack",
        "Prob. crítica al deslizar",
    ),
    ("slide crit chance", "Prob. crítica al deslizar"),
    ("critical chance", "Prob. crítica"),
    ("crit chance", "Prob. crítica"),
    ("critical damage", "Daño crítico"),
    ("crit damage", "Daño crítico"),
    ("crit dmg", "Daño crítico"),
    ("cc", "Prob. crítica"),
    ("cd", "Daño crítico"),
    ("status chance", "Prob. de estado"),
    ("status duration", "Duración de estado"),
    ("status damage", "Daño de estado"),
    ("sc", "Prob. de estado"),
    ("multishot", "Multidisparo"),
    ("multi-shot", "Multidisparo"),
    ("ms", "Multidisparo"),
    ("fire rate", "Cadencia"),
    ("firing rate", "Cadencia"),
    ("attack speed", "Velocidad de ataque"),
    ("as", "Velocidad de ataque"),
    ("fr", "Cadencia"),
    ("base damage", "Daño"),
    ("melee damage", "Daño"),
    ("damage", "Daño"),
    ("dmg", "Daño"),
    ("toxin", "Toxina"),
    ("tox", "Toxina"),
    ("electricity", "Electricidad"),
    ("electric", "Electricidad"),
    ("elec", "Electricidad"),
    ("heat", "Calor"),
    ("cold", "Frío"),
    ("viral", "Viral"),
    ("corrosive", "Corrosivo"),
    ("blast", "Explosión"),
    ("radiation", "Radiación"),
    ("gas", "Gas"),
    ("magnetic", "Magnético"),
    ("impact", "Impacto"),
    ("puncture", "Perforación"),
    ("slash", "Cortante"),
    ("reload speed", "Recarga"),
    ("reload", "Recarga"),
    ("magazine capacity", "Cargador"),
    ("magazine", "Cargador"),
    ("ammo maximum", "Munición"),
    ("max ammo", "Munición"),
    ("ammo efficiency", "Eficiencia de munición"),
    ("punch through", "Atravesar"),
    ("projectile speed", "Velocidad de proyectil"),
    ("projectile flight speed", "Velocidad de proyectil"),
    ("recoil", "Retroceso"),
    ("zoom", "Zoom"),
    ("range", "Alcance"),
    ("initial combo", "Combo inicial"),
    ("combo duration", "Duración de combo"),
    ("heavy attack efficiency", "Eficiencia de ataque pesado"),
    ("finisher damage", "Daño de remate"),
    ("weak point damage", "Daño en punto débil"),
    ("damage to corpus", "Corpus"),
    ("damage to grineer", "Grineer"),
    ("damage to infested", "Infestados"),
    ("corpus bane", "Corpus"),
    ("corpus", "Corpus"),
    // Mod names that contain a term but ask for nothing.
    ("grineer slayer", ""),
    ("grineer", "Grineer"),
    ("infested", "Infestados"),
];

/// Abbreviations that are also common words: they count only inside a list ("CD, DMG, AS").
const LIST_ONLY: &[&str] = &["as"];

/// Every element, so "cold dmg" reads as Cold rather than Cold and Damage.
const ELEMENTS: &[&str] = &[
    "Toxina",
    "Electricidad",
    "Calor",
    "Frío",
    "Viral",
    "Corrosivo",
    "Explosión",
    "Radiación",
    "Gas",
    "Magnético",
    "Impacto",
    "Perforación",
    "Cortante",
];

/// Elements that only enter a riven by splicing, not by rolling.
const SPLICE_ONLY: &[&str] = &[
    "Viral",
    "Corrosivo",
    "Explosión",
    "Radiación",
    "Gas",
    "Magnético",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub positives: Vec<&'static str>,
    pub negatives: Vec<&'static str>,
    pub splice: Vec<&'static str>,
}

impl Reading {
    pub fn is_empty(&self) -> bool {
        self.positives.is_empty() && self.negatives.is_empty() && self.splice.is_empty()
    }

    /// One line in the panel's words, or `None` when the note names nothing concrete.
    #[cfg(test)]
    pub fn line(&self) -> Option<String> {
        let mut parts = vec![];
        if !self.positives.is_empty() {
            parts.push(format!("Positivos: {}", self.positives.join(", ")));
        }
        if !self.negatives.is_empty() {
            let neg: Vec<String> = self.negatives.iter().map(|n| format!("−{n}")).collect();
            parts.push(format!("Negativos: {}", neg.join(", ")));
        }
        if !self.splice.is_empty() {
            parts.push(format!("Fusionar: {}", self.splice.join(", ")));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

fn push(list: &mut Vec<&'static str>, name: &'static str) {
    if !list.contains(&name) {
        list.push(name);
    }
}

/// A clause asks for riven stats when it says so: positives, negatives, rolls, stats wanted.
fn wants(clause: &str) -> bool {
    // "you want to sit around 137% crit chance" is advice, not a list of stats.
    let clause = clause.replace("want to", "");
    [
        "positive",
        "negative",
        "want",
        "roll",
        "ideal",
        "desired",
        "look for",
        "looking for",
        "aim for",
        "try for",
        "prefer",
        "good stat",
        "good positive",
        "all good",
        "okay",
        "average",
        "should have",
        "top priority",
        "most important",
    ]
    .iter()
    .any(|cue| clause.contains(cue))
}

/// Where a clause turns negative: what follows "not", "n't", "never" or "without" is what the
/// author advises against, so it is not read.
fn negation(clause: &str) -> usize {
    [" not ", "n't ", " never ", "without "]
        .iter()
        .filter_map(|w| clause.find(w))
        .min()
        .unwrap_or(clause.len())
}

/// A bare list of stats ("CD/MS/FR/CC", "Riven: CD, DMG"): inside a riven section it is the
/// list of stats wanted, even without a cue word.
fn bare_list(clause: &str, found: &[(usize, usize, char, &'static str)]) -> bool {
    let start = clause.rfind(':').map_or(0, |c| c + 1);
    let mut rest = String::new();
    let mut at = start;
    for &(s, e, _, _) in found.iter().filter(|f| f.0 >= start) {
        rest.push_str(&clause[at..s]);
        rest.push(' ');
        at = e;
    }
    if at == start {
        return false;
    }
    rest.push_str(&clause[at..]);
    rest.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .all(|w| matches!(w, "and" | "or"))
}

/// The note's clauses: sentences, list items and `Label : list` lines each stand alone.
fn clauses(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let lower = text.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied().unwrap_or(' ');
        let end = matches!(c, '\n' | ';' | '!' | '?')
            || (c == '.' && next.is_whitespace())
            || (c == '-' && next == ' ' && cur.trim().is_empty());
        if end {
            if !cur.trim().is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    // "Best Positives : a, b Okay positives : c Best Negatives : d" arrives on one line.
    let mut split = vec![];
    for clause in out {
        let mut rest = clause.as_str();
        while let Some(at) = rest[1.min(rest.len())..]
            .find(" best ")
            .or_else(|| rest[1.min(rest.len())..].find(" okay "))
            .map(|i| i + 1)
        {
            split.push(rest[..at].to_owned());
            rest = &rest[at..];
        }
        split.push(rest.to_owned());
    }
    split
}

fn boundary(c: Option<char>) -> bool {
    c.is_none_or(|c| !c.is_alphanumeric())
}

/// The nearest non-space characters on each side of a span.
fn neighbours(clause: &str, i: usize, end: usize) -> (Option<char>, Option<char>) {
    (
        clause[..i].chars().rev().find(|c| !c.is_whitespace()),
        clause[end..].chars().find(|c| !c.is_whitespace()),
    )
}

/// Every glossary term in the clause, in order: start, end, the character before it, its name.
/// Longer terms win, so "finisher damage" is never read as "damage".
fn terms(clause: &str) -> Vec<(usize, usize, char, &'static str)> {
    let mut found: Vec<(usize, usize, char, &'static str)> = vec![];
    let mut sorted: Vec<&(&str, &'static str)> = TERMS.iter().collect();
    sorted.sort_by_key(|t| std::cmp::Reverse(t.0.len()));
    for &&(term, name) in &sorted {
        let mut from = 0;
        while let Some(i) = clause[from..].find(term).map(|i| i + from) {
            let end = i + term.len();
            let before = clause[..i].chars().next_back();
            let listed = || {
                let (b, a) = neighbours(clause, i, end);
                [b, a].iter().any(|c| matches!(c, Some(',' | '/')))
            };
            if boundary(before)
                && boundary(clause[end..].chars().next())
                && !found.iter().any(|&(s, e, _, _)| i < e && end > s)
                && (!LIST_ONLY.contains(&term) || listed())
            {
                found.push((i, end, before.unwrap_or(' '), name));
            }
            from = end;
        }
    }
    found.sort_by_key(|f| f.0);
    found
}

pub fn read(note: &str) -> Reading {
    let mut r = Reading::default();
    for clause in clauses(note) {
        let found = terms(&clause);
        if found.is_empty() {
            continue;
        }
        let splice_at = clause.find("splic");
        // Terms after "negative" in a clause are the negatives it asks for; those before it are
        // positives ("CC, CD, Multishot, and Negative Zoom or Recoil").
        let negative_from = clause.find("negative");
        let cued = wants(&clause) || bare_list(&clause, &found);
        // The sign of the previous term and where it ended: "-impact/puncture/slash" signs all
        // three, and "cold dmg" is one element.
        let mut prev: Option<(usize, &'static str, Option<bool>)> = None;
        let stop = negation(&clause);
        for (at, end, before, name) in found {
            if at > stop {
                break;
            }
            let last = prev.replace((end, name, None));
            if name.is_empty() {
                continue;
            }
            if name == "Daño"
                && last.is_some_and(|(e, n, _)| {
                    ELEMENTS.contains(&n) && clause[e..at].trim().is_empty()
                })
            {
                continue;
            }
            let inherited = if before == '/' {
                last.and_then(|(_, _, sign)| sign)
            } else {
                None
            };
            // "Viral (for corrosive blast)" explains the build around a stat; it asks for nothing.
            if let Some(open) = clause[..at].rfind('(')
                && !clause[open..at].contains(')')
                && clause[open + 1..].trim_start().starts_with("for ")
            {
                continue;
            }
            // "+cd" and "-corpus" carry their own sign.
            if before == '+' || inherited == Some(true) {
                push(&mut r.positives, name);
                prev = Some((end, name, Some(true)));
            } else if matches!(before, '-' | '−') || inherited == Some(false) {
                push(&mut r.negatives, name);
                prev = Some((end, name, Some(false)));
            } else if let Some(s) = splice_at.filter(|_| SPLICE_ONLY.contains(&name)) {
                // A splicing clause names the element to splice; other splice-only elements in it
                // are the build around it ("so you can have Viral, Corrosive and Blast").
                if at.abs_diff(s) < 40 && r.splice.is_empty() {
                    push(&mut r.splice, name);
                }
            } else if cued {
                if negative_from.is_some_and(|n| at > n) {
                    push(&mut r.negatives, name);
                } else {
                    push(&mut r.positives, name);
                }
            }
        }
    }
    let negatives = r.negatives.clone();
    r.positives.retain(|p| !negatives.contains(p));
    let splice = r.splice.clone();
    r.positives.retain(|p| !splice.contains(p));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phenmor_note() {
        let r = read(
            "Ideally splice Viral on a riven so you can have Viral, Corrosive and Blast together. \
             Viral boosts all damage by 2x with a single viral status and up to 4.25x. Other \
             positives you want include fire rate, multishot, damage and a status such as electric, \
             heat, or tox allowing you to replace one of the elemental mods. Negative you want \
             negative critical chance.",
        );
        assert_eq!(r.splice, vec!["Viral"]);
        assert_eq!(
            r.positives,
            vec![
                "Cadencia",
                "Multidisparo",
                "Daño",
                "Electricidad",
                "Calor",
                "Toxina"
            ]
        );
        assert_eq!(r.negatives, vec!["Prob. crítica"]);
    }

    #[test]
    fn signed_and_ordered_notes() {
        let torid = read(
            "I have a +CD +Damage -Corpus damage riven, it's not peak. The stats you want are \
             CD > CC = Multishot = DMG > Fire Rate, basically.",
        );
        assert_eq!(torid.negatives, vec!["Corpus"]);
        let why = read("Desired positives: Viral (for corrosive blast), Corrosive, MS");
        assert_eq!(why.positives, vec!["Viral", "Corrosivo", "Multidisparo"]);
        assert_eq!(
            torid.positives,
            vec![
                "Daño crítico",
                "Daño",
                "Prob. crítica",
                "Multidisparo",
                "Cadencia"
            ]
        );
        let laetum = read(
            "Best Positives : viral, multishot, damage, fire rate Okay positives : status chance, \
             toxin, reload speed Best Negatives : crit chance",
        );
        assert_eq!(laetum.negatives, vec!["Prob. crítica"]);
        assert!(
            laetum
                .positives
                .starts_with(&["Viral", "Multidisparo", "Daño", "Cadencia"])
        );
        assert!(laetum.positives.contains(&"Recarga"));
    }

    #[test]
    fn negatives_follow_the_word_negative() {
        let r = read(
            "One will need to get lucky and get some nice stats to maximize Damage output. These \
             stats would be:\n\n- **Ideal Stats** - The Ideal Stats would be; Critical Chance, \
             Critical Damage, Multishot, and Negative Zoom or Weapon Recoil.",
        );
        assert_eq!(
            r.positives,
            vec!["Prob. crítica", "Daño crítico", "Multidisparo"]
        );
        assert_eq!(r.negatives, vec!["Zoom", "Retroceso"]);
    }

    #[test]
    fn prose_without_a_riven_cue_reports_nothing() {
        assert!(
            read("Rubico Prime is the best sniper, boasting incredible Critical stats and Damage")
                .negatives
                .is_empty()
        );
        let lore = read("Viral boosts all damage by 2x with a single viral status.");
        assert!(lore.is_empty());
        assert_eq!(lore.line(), None);
        let line = read("You will want status damage (Radiation), damage, or multishot.")
            .line()
            .unwrap();
        assert!(line.starts_with("Positivos: Daño de estado, Radiación, Daño, Multidisparo"));
    }

    #[test]
    fn overframe_sample_notes() {
        let pos = |n: &str| read(n).positives;
        assert_eq!(
            pos("CD, DMG, AS, Electric are all good"),
            vec![
                "Daño crítico",
                "Daño",
                "Velocidad de ataque",
                "Electricidad"
            ]
        );
        assert!(pos("Multishot is most important stat as multishot double dips").len() == 1);
        assert_eq!(
            pos("- CD, MS, DMG, FR, CC"),
            vec![
                "Daño crítico",
                "Multidisparo",
                "Daño",
                "Cadencia",
                "Prob. crítica"
            ]
        );
        let spore = read("Desired stats are CD/MS/FR/SC with -impact/puncture/slash.");
        assert_eq!(spore.negatives, vec!["Impacto", "Perforación", "Cortante"]);
        assert_eq!(spore.positives.len(), 4);
        let glaxion =
            read("Riven: Corrosive splice/MS/CD/FR/CC - can slot over Primed Shred if roll FR");
        assert_eq!(glaxion.splice, vec!["Corrosivo"]);
        assert_eq!(
            glaxion.positives,
            vec!["Multidisparo", "Daño crítico", "Cadencia", "Prob. crítica"]
        );
        assert_eq!(
            pos("You want +CD and CC as top priority, if you can roll a +cold dmg."),
            vec!["Daño crítico", "Prob. crítica", "Frío"]
        );
        assert_eq!(
            pos("Good stats for the riven are CC/CD/MS/Corpus Bane/Tox"),
            vec![
                "Prob. crítica",
                "Daño crítico",
                "Multidisparo",
                "Corpus",
                "Toxina"
            ]
        );
        let halikar = read(
            "- Ideal Stats - Damage, Critical Damage, Initial Combo, and negative Finisher Damage\n\
             - Corrupted & Grineer Slayer Stats - Damage, Slash, and negative Puncture",
        );
        assert_eq!(
            halikar.positives,
            vec!["Daño", "Daño crítico", "Combo inicial", "Cortante"]
        );
        assert_eq!(halikar.negatives, vec!["Daño de remate", "Perforación"]);
        assert_eq!(
            pos("Good positives:\n- Crit Damage\n- Attack Speed\n- Range"),
            vec!["Daño crítico", "Velocidad de ataque", "Alcance"]
        );
        assert!(read("Phenmor such as electric riven").positives.is_empty());
        let plasmor = read(
            "- Ideal Negative Stats - Weapon Recoil, Status Duration only for builds that don't \
             rely on tick damage.",
        );
        assert_eq!(plasmor.negatives, vec!["Retroceso", "Duración de estado"]);
        assert!(pos("This means you should NOT slot a riven with +cc").is_empty());
        assert!(pos("You want to sit around 137% critical chance to maximise damage").is_empty());
    }
}
