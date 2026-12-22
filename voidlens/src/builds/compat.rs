//! Which mod or arcane may go where: the one place the editor, the calculator and the
//! recommendations ask. Rules follow WFCD's `type` and `compatName` fields and the WARFRAME Wiki
//! (<https://wiki.warframe.com/w/Mod>, <https://wiki.warframe.com/w/Arcane_Enhancement>).
//!
//! * Warframes: auras only in the aura slot, exilus-capable mods in the exilus slot, augments
//!   only on their warframe (and its Prime or Umbra).
//! * Primary weapons: `Primary Mod`s by `compatName` (`Rifle` fits rifles, bows, snipers and
//!   launchers; `Assault Rifle` rifles only; `Bow`, `Sniper` their class; `PRIMARY` every primary,
//!   shotguns too); shotguns take `Shotgun Mod`s instead. Secondary: `Pistol` fits pistols, dual
//!   pistols and throwing weapons. Melee: `Melee` fits all; a stance family (`Daggers`) fits that
//!   family. Augments (`compatName` = a weapon's name) fit that weapon and its variants.
//! * Stances only in a melee weapon's stance slot, and only of its family when known.
//! * Weapon exilus slots take the export's `isUtility` mods.

use super::{ArcaneDef, Build, BuildData, Category, FrameDef, ModDef, SlotId, WeaponDef};

/// A mod's family from its `type` (`Primary Mod` -> `primary`), lowercased.
fn family(module: &ModDef) -> String {
    let kind = module.kind.to_ascii_lowercase();
    kind.strip_suffix(" mod").unwrap_or(&kind).to_owned()
}

/// A weapon or warframe name without its variant (`Soma Prime` -> `Soma`, `Kuva Bramma` ->
/// `Bramma`), for augments written against the base item.
pub fn base_name(name: &str) -> &str {
    let mut base = name.trim();
    for prefix in [
        "Kuva ",
        "Tenet ",
        "Coda ",
        "Prisma ",
        "Dex ",
        "MK1-",
        "Mutalist ",
        "Rakta ",
        "Sancti ",
        "Secura ",
        "Synoid ",
        "Telos ",
        "Vaykor ",
        "Carmine ",
    ] {
        if let Some(rest) = base.strip_prefix(prefix) {
            base = rest;
        }
    }
    loop {
        let before = base;
        for suffix in [" Prime", " Umbra", " Vandal", " Wraith", " Incarnon"] {
            if let Some(rest) = base.strip_suffix(suffix) {
                base = rest;
            }
        }
        if before == base {
            return base;
        }
    }
}

/// Whether an item-specific `compatName` names this item.
fn names_item(compat: &str, item: &str) -> bool {
    compat.eq_ignore_ascii_case(item) || compat.eq_ignore_ascii_case(base_name(item))
}

/// Whether a warframe mod may go on this frame at all (an augment only on its own).
pub fn fits_frame(module: &ModDef, frame: &FrameDef) -> bool {
    let kind = family(module);
    // Peculiar mods (Fass, Jahu...) are warframe mods with their own `type`.
    if !(kind.is_empty()
        || kind == "warframe"
        || kind == "peculiar"
        || kind == "aura"
        || module.aura)
    {
        return false;
    }
    match module.only_for.as_deref() {
        None => true,
        Some(only) => names_item(only, &frame.name),
    }
}

/// Whether `family` is one of the weapon's explicit stance families.
fn known_stance_family(weapon: &WeaponDef, family: &str) -> bool {
    weapon
        .stance_classes
        .iter()
        .any(|class| class.eq_ignore_ascii_case(family))
}

/// Whether a stance mod fits this melee weapon's family. A weapon with no known family accepts
/// any stance: missing export data must not block the user from equipping a stance.
fn stance_fits(module: &ModDef, weapon: &WeaponDef) -> bool {
    family(module) == "stance"
        && (weapon.stance_classes.is_empty() || known_stance_family(weapon, &module.compat))
}

/// Whether a non-stance mod may go on this weapon, ignoring the slot.
pub fn fits_weapon(module: &ModDef, weapon: &WeaponDef) -> bool {
    let kind = family(module);
    let compat = module.compat.to_ascii_lowercase();
    let class = weapon.class.to_ascii_lowercase();
    let augment_for_it = || names_item(&module.compat, &weapon.name);
    match weapon.category {
        Category::Primary => {
            let shotgun = class == "shotgun";
            match kind.as_str() {
                "shotgun" => shotgun && (compat == "shotgun" || augment_for_it()),
                "primary" => match compat.as_str() {
                    "primary" => true,
                    "rifle" => matches!(class.as_str(), "rifle" | "bow" | "sniper" | "launcher"),
                    "rifle (no aoe)" => matches!(class.as_str(), "rifle" | "bow" | "sniper"),
                    "assault rifle" => class == "rifle",
                    "bow" => class == "bow",
                    "sniper" => class == "sniper",
                    _ => augment_for_it(),
                },
                _ => false,
            }
        }
        Category::Secondary => {
            kind == "secondary"
                && match compat.as_str() {
                    "pistol" | "secondary" => true,
                    "thrown" => class == "throwing",
                    "tome" => class == "tome",
                    _ => augment_for_it(),
                }
        }
        Category::Melee => {
            kind == "melee"
                && match compat.as_str() {
                    "melee" => true,
                    "thrown melee" => known_stance_family(weapon, "Glaives") || augment_for_it(),
                    _ => known_stance_family(weapon, &module.compat) || augment_for_it(),
                }
        }
        Category::Warframe => false,
    }
}

/// A build's item resolved in the data once, so a library of mods can be filtered without looking
/// the item up for every mod.
pub enum Target<'a> {
    Frame(&'a FrameDef),
    Weapon(&'a WeaponDef),
}

impl<'a> Target<'a> {
    /// Resolves the build's warframe or weapon in the data.
    pub fn of(build: &Build, data: &'a BuildData) -> Option<Self> {
        match build.category {
            Category::Warframe => data.frame(&build.item).map(Self::Frame),
            _ => data.weapon(&build.item).map(Self::Weapon),
        }
    }

    /// Whether `module` may go in `slot` on this item.
    pub fn fits(&self, module: &ModDef, slot: SlotId) -> bool {
        match self {
            Self::Frame(frame) => fits_frame_slot(module, slot, frame),
            Self::Weapon(weapon) => fits_weapon_slot(module, slot, weapon),
        }
    }
}

/// Whether a warframe mod may go in this slot on `frame`.
fn fits_frame_slot(module: &ModDef, slot: SlotId, frame: &FrameDef) -> bool {
    fits_frame(module, frame)
        && match slot {
            SlotId::Aura => module.aura,
            SlotId::Exilus => !module.aura && module.exilus,
            SlotId::General(_) => !module.aura,
            SlotId::Stance => false,
        }
}

/// Whether a weapon mod may go in this slot on `weapon`.
fn fits_weapon_slot(module: &ModDef, slot: SlotId, weapon: &WeaponDef) -> bool {
    match slot {
        SlotId::Stance => weapon.category == Category::Melee && stance_fits(module, weapon),
        SlotId::Aura => false,
        SlotId::Exilus => module.exilus && fits_weapon(module, weapon),
        SlotId::General(_) => fits_weapon(module, weapon),
    }
}

/// Whether a mod may go in this slot of this build.
pub fn fits(module: &ModDef, slot: SlotId, build: &Build, data: &BuildData) -> bool {
    Target::of(build, data).is_some_and(|target| target.fits(module, slot))
}

/// Whether an arcane may go on this build's item. Arcanes cached before weapons have no `kind`
/// and are all warframe arcanes.
pub fn arcane_fits(arcane: &ArcaneDef, build: &Build, data: &BuildData) -> bool {
    let kind = arcane.kind.to_ascii_lowercase();
    match build.category {
        Category::Warframe => kind.is_empty() || kind.starts_with("warframe"),
        Category::Primary => {
            let class = data
                .weapon(&build.item)
                .map(|weapon| weapon.class.to_ascii_lowercase())
                .unwrap_or_default();
            kind.starts_with("primary")
                || (kind.starts_with("shotgun") && class == "shotgun")
                || (kind.starts_with("bow") && class == "bow")
        }
        Category::Secondary => kind.starts_with("secondary"),
        Category::Melee => kind.starts_with("melee"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::Attack;

    fn module(kind: &str, compat: &str) -> ModDef {
        ModDef {
            unique: format!("/mods/{kind}/{compat}"),
            name: compat.into(),
            polarity: None,
            base_drain: 4,
            max_rank: 10,
            rarity: "Rare".into(),
            aura: false,
            exilus: false,
            only_for: None,
            set: None,
            kind: kind.into(),
            compat: compat.into(),
            ranks: Vec::new(),
            image: None,
        }
    }

    fn weapon(category: Category, name: &str, class: &str, stances: &[&str]) -> WeaponDef {
        WeaponDef {
            unique: format!("/weapons/{name}"),
            name: name.into(),
            category,
            class: class.into(),
            stance_classes: stances.iter().map(|stance| (*stance).into()).collect(),
            polarities: Vec::new(),
            exilus: None,
            stance: None,
            mastery: 0,
            base: Attack::default(),
            attacks: Vec::new(),
            magazine: None,
            reload: None,
            trigger: String::new(),
            range: None,
            image: None,
        }
    }

    #[test]
    fn primary_mods_follow_the_weapon_class() {
        let braton = weapon(Category::Primary, "Braton Prime", "Rifle", &[]);
        let hek = weapon(Category::Primary, "Hek", "Shotgun", &[]);
        let paris = weapon(Category::Primary, "Paris Prime", "Bow", &[]);
        let serration = module("Primary Mod", "Rifle");
        let point_blank = module("Shotgun Mod", "Shotgun");
        let primary_all = module("Primary Mod", "PRIMARY");
        let thunderbolt = module("Primary Mod", "Bow");
        assert!(fits_weapon(&serration, &braton) && fits_weapon(&serration, &paris));
        assert!(!fits_weapon(&serration, &hek));
        assert!(fits_weapon(&point_blank, &hek) && !fits_weapon(&point_blank, &braton));
        assert!(fits_weapon(&primary_all, &hek) && fits_weapon(&primary_all, &braton));
        assert!(fits_weapon(&thunderbolt, &paris) && !fits_weapon(&thunderbolt, &braton));
        let augment = module("Shotgun Mod", "Hek");
        assert!(fits_weapon(&augment, &hek));
        let soma_augment = module("Primary Mod", "Soma");
        let soma_prime = weapon(Category::Primary, "Soma Prime", "Rifle", &[]);
        assert!(fits_weapon(&soma_augment, &soma_prime) && !fits_weapon(&soma_augment, &braton));
    }

    #[test]
    fn melee_mods_and_stances_follow_the_family() {
        let nikana = weapon(Category::Melee, "Nikana Prime", "Melee", &["Nikanas"]);
        let glaive = weapon(Category::Melee, "Glaive Prime", "Melee", &["Glaives"]);
        let dark_split = weapon(
            Category::Melee,
            "Dark Split-Sword",
            "Melee",
            &["Heavy Blade", "Dual Swords"],
        );
        let unknown = weapon(Category::Melee, "Unknown Blade", "Melee", &[]);
        assert!(fits_weapon(&module("Melee Mod", "Melee"), &nikana));
        assert!(fits_weapon(&module("Melee Mod", "Thrown Melee"), &glaive));
        assert!(!fits_weapon(&module("Melee Mod", "Thrown Melee"), &nikana));
        assert!(stance_fits(&module("Stance Mod", "Nikanas"), &nikana));
        assert!(!stance_fits(&module("Stance Mod", "Glaives"), &nikana));

        // Multi-family weapons accept stances of either family, and not another one.
        assert!(stance_fits(
            &module("Stance Mod", "Heavy Blade"),
            &dark_split
        ));
        assert!(stance_fits(
            &module("Stance Mod", "Dual Swords"),
            &dark_split
        ));
        assert!(!stance_fits(&module("Stance Mod", "Nikanas"), &dark_split));
        assert!(!stance_fits(&module("Stance Mod", "Heavy Blade"), &nikana));

        // An unknown family accepts any stance in the stance slot, so missing data does not block
        // the stance slot; family/item-specific melee mods still need an explicit match.
        assert!(stance_fits(&module("Stance Mod", "Nikanas"), &unknown));
        assert!(stance_fits(&module("Stance Mod", "Glaives"), &unknown));
        assert!(!fits_weapon(&module("Melee Mod", "Daggers"), &unknown));
        assert!(!fits_weapon(&module("Melee Mod", "Thrown Melee"), &unknown));
        assert!(fits_weapon(&module("Melee Mod", "Melee"), &unknown));
        assert!(fits_weapon(&module("Melee Mod", "Unknown Blade"), &unknown));
        assert!(!fits_weapon(&module("Melee Mod", "Other Blade"), &unknown));
        assert!(!fits_weapon(&module("Melee Mod", "Daggers"), &nikana));

        assert!(!fits_weapon(&module("Primary Mod", "Rifle"), &nikana));
    }

    #[test]
    fn variants_share_their_base_name() {
        assert_eq!(base_name("Soma Prime"), "Soma");
        assert_eq!(base_name("Kuva Bramma"), "Bramma");
        assert_eq!(base_name("Braton Vandal"), "Braton");
        assert_eq!(base_name("Excalibur Umbra"), "Excalibur");
        assert_eq!(base_name("Lex"), "Lex");
    }
}
