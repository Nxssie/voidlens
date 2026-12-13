//! The set behind a reward card: every part the relic tables drop for the same Prime item, with how
//! many copies the local collection holds and the game's own part art where it is bundled.
//!
//! The compact catalogue has no component list, so the set is read off the reward names: every
//! drop that shares the item's "<Name> Prime" stem belongs to it. That is exact for Prime parts,
//! which only come from relics, and it needs no second catalogue.

use std::collections::{BTreeMap, BTreeSet};

/// How a set slot is drawn. `Art` names a bundled silhouette in `app/src/assets/parts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Art(&'static str),
    Blueprint,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetSlot {
    pub part: String,
    pub glyph: Glyph,
    pub held: u32,
    /// Copies one build uses; a pair is drawn twice, more say ×n.
    pub uses: u32,
    /// The slot this reward card is.
    pub this: bool,
}

/// "Quassus Prime Handle" -> "Quassus Prime". Names without a Prime stem (Forma) have no set.
pub fn stem(name: &str) -> Option<&str> {
    let end = name.find(" Prime ")? + " Prime".len();
    Some(&name[..end])
}

/// The set `name` belongs to, Blueprint first and then the parts in name order. `names` is every
/// reward the catalogue knows; `held` is the collection, by the same spelling.
pub fn slots<'a>(
    name: &str,
    names: impl IntoIterator<Item = &'a str>,
    held: &BTreeMap<String, u32>,
) -> Vec<SetSlot> {
    let Some(stem) = stem(name) else {
        return Vec::new();
    };
    let prefix = format!("{stem} ");
    let mut parts = names
        .into_iter()
        .filter_map(|other| other.strip_prefix(prefix.as_str()))
        .filter(|part| !part.is_empty() && *part != "Set")
        .collect::<BTreeSet<_>>();
    // A cold or partial catalogue still shows the card's own slot.
    if let Some(own) = name.strip_prefix(prefix.as_str()) {
        parts.insert(own);
    }
    let archwing = parts.iter().any(|part| {
        let base = part.strip_suffix(" Blueprint").unwrap_or(part);
        base == "Harness" || base == "Wings"
    });
    let mut ordered = parts.into_iter().collect::<Vec<_>>();
    ordered.sort_by_key(|part| (*part != "Blueprint", *part));
    ordered
        .into_iter()
        .map(|part| {
            let full = format!("{prefix}{part}");
            SetSlot {
                glyph: glyph(part, archwing),
                held: held.get(&full).copied().unwrap_or(0),
                uses: 1,
                this: full == name,
                part: part.to_owned(),
            }
        })
        .collect()
}

/// The set a mastery mark names, with the uses and holdings the synced collection knows. The
/// mark's image is WFCD's `imageName`, which is how the bundled art is filed.
pub fn from_mark(parts: &[warframe_domain::SetPart]) -> Vec<SetSlot> {
    parts
        .iter()
        .map(|part| SetSlot {
            part: part.name.clone(),
            glyph: match part.image.as_deref() {
                Some("blueprint.png") => Glyph::Blueprint,
                Some(image) => ART
                    .iter()
                    .find(|file| **file == image)
                    .map_or(Glyph::Unknown, |file| Glyph::Art(file)),
                None => Glyph::Unknown,
            },
            held: part.held,
            uses: part.uses,
            this: part.this,
        })
        .collect()
}

/// Every silhouette bundled under `app/src/assets/parts`.
const ART: [&str; 12] = [
    "GenericArchwingHarnessPrime.png",
    "GenericArchwingSystemsPrime.png",
    "GenericArchwingWingsPrime.png",
    "GenericGunPrimeBarrel.png",
    "GenericGunPrimeReceiver.png",
    "GenericGunPrimeStock.png",
    "GenericWarframePrimeChassis.png",
    "GenericWarframePrimeHelmet.png",
    "GenericWarframePrimeSystem.png",
    "GenericWeaponPrimeBlade.png",
    "GenericWeaponPrimeGuard.png",
    "GenericWeaponPrimeHilt.png",
];

/// The art for a single part name, outside any set.
pub fn glyph_for(name: &str) -> Glyph {
    stem(name)
        .and_then(|stem| name.get(stem.len() + 1..))
        .map_or(Glyph::Unknown, |part| glyph(part, false))
}

fn glyph(part: &str, archwing: bool) -> Glyph {
    let base = part.strip_suffix(" Blueprint").unwrap_or(part);
    Glyph::Art(match base {
        "Blueprint" => return Glyph::Blueprint,
        "Chassis" => "GenericWarframePrimeChassis.png",
        "Neuroptics" => "GenericWarframePrimeHelmet.png",
        "Systems" if archwing => "GenericArchwingSystemsPrime.png",
        "Systems" => "GenericWarframePrimeSystem.png",
        "Harness" => "GenericArchwingHarnessPrime.png",
        "Wings" => "GenericArchwingWingsPrime.png",
        "Barrel" => "GenericGunPrimeBarrel.png",
        "Receiver" => "GenericGunPrimeReceiver.png",
        "Stock" => "GenericGunPrimeStock.png",
        "Blade" => "GenericWeaponPrimeBlade.png",
        "Guard" => "GenericWeaponPrimeGuard.png",
        "Hilt" => "GenericWeaponPrimeHilt.png",
        _ => return Glyph::Unknown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weapon_set_comes_from_its_shared_stem() {
        let names = [
            "Quassus Prime Blueprint",
            "Quassus Prime Blade",
            "Quassus Prime Handle",
            "Quassus Prime Set",
            "Quassus Primed Thing",
            "Sarofang Prime Handle",
        ];
        let held = BTreeMap::from([("Quassus Prime Blade".to_owned(), 2)]);
        let set = slots("Quassus Prime Handle", names, &held);
        assert_eq!(
            set.iter().map(|s| s.part.as_str()).collect::<Vec<_>>(),
            ["Blueprint", "Blade", "Handle"]
        );
        assert_eq!(set[0].glyph, Glyph::Blueprint);
        assert_eq!(set[1].glyph, Glyph::Art("GenericWeaponPrimeBlade.png"));
        assert_eq!(set[2].glyph, Glyph::Unknown);
        assert_eq!(set[1].held, 2);
        assert!(set[2].this && !set[1].this);
    }

    #[test]
    fn a_mark_set_keeps_its_uses_and_bundled_art() {
        let parts = [
            warframe_domain::SetPart {
                name: "Blueprint".into(),
                image: Some("blueprint.png".into()),
                uses: 1,
                held: 1,
                this: false,
            },
            warframe_domain::SetPart {
                name: "Blade".into(),
                image: Some("GenericWeaponPrimeBlade.png".into()),
                uses: 2,
                held: 1,
                this: true,
            },
            warframe_domain::SetPart {
                name: "Handle".into(),
                image: Some("GenericWeaponPrimeHandle.png".into()),
                uses: 1,
                held: 0,
                this: false,
            },
        ];
        let set = from_mark(&parts);
        assert_eq!(set[0].glyph, Glyph::Blueprint);
        assert_eq!(set[1].glyph, Glyph::Art("GenericWeaponPrimeBlade.png"));
        assert_eq!((set[1].uses, set[1].held, set[1].this), (2, 1, true));
        assert_eq!(set[2].glyph, Glyph::Unknown);
    }

    #[test]
    fn archwing_systems_and_cold_catalogues() {
        let names = ["Odonata Prime Harness Blueprint", "Odonata Prime Systems"];
        let set = slots("Odonata Prime Systems", names, &BTreeMap::new());
        assert_eq!(set[1].glyph, Glyph::Art("GenericArchwingSystemsPrime.png"));

        let alone = slots("Ash Prime Systems", [], &BTreeMap::new());
        assert_eq!(alone.len(), 1);
        assert_eq!(alone[0].glyph, Glyph::Art("GenericWarframePrimeSystem.png"));
        assert!(alone[0].this);

        assert!(slots("Forma Blueprint", names, &BTreeMap::new()).is_empty());
    }
}
