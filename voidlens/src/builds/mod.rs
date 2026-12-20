//! The build editor: a warframe or a weapon, its mods and forma, and what they add up to. Offline:
//! the data is WFCD's public `warframe-items` export and the arithmetic is local, so nothing here
//! touches the game. Warframes and primary, secondary and melee weapons share one [`Build`]; each
//! [`Category`] says which special slots it has. Companions, archwing and necramech come later on
//! the same types.
//!
//! Split by owner: `data` downloads and reads the export into the types below, `calc` is the pure
//! arithmetic over them, and `view` draws the editor.

pub mod calc;
pub mod compat;
pub mod data;
pub mod import;
pub mod recommend;
pub mod shards;
pub mod view;

use serde::{Deserialize, Serialize};

/// What a build is for. Saved builds from before weapons read as [`Category::Warframe`].
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    #[default]
    Warframe,
    Primary,
    Secondary,
    Melee,
}

impl Category {
    pub const ALL: [Self; 4] = [Self::Warframe, Self::Primary, Self::Secondary, Self::Melee];

    pub fn label(self) -> &'static str {
        match self {
            Self::Warframe => tr!("Warframe", "Warframe"),
            Self::Primary => tr!("Primaria", "Primary"),
            Self::Secondary => tr!("Secundaria", "Secondary"),
            Self::Melee => tr!("Cuerpo a cuerpo", "Melee"),
        }
    }

    pub fn is_weapon(self) -> bool {
        !matches!(self, Self::Warframe)
    }

    /// What doubles the capacity: an Orokin Reactor on a warframe, a Catalyst on a weapon.
    pub fn doubler(self) -> &'static str {
        if self.is_weapon() {
            tr!("Catalizador Orokin", "Orokin Catalyst")
        } else {
            tr!("Reactor Orokin", "Orokin Reactor")
        }
    }

    /// The aura slot, which adds capacity: warframes only.
    pub fn has_aura(self) -> bool {
        self == Self::Warframe
    }

    /// The stance slot, which adds capacity like an aura: melee only.
    pub fn has_stance(self) -> bool {
        self == Self::Melee
    }

    /// Arcane slots: two on a warframe, one on a primary, secondary or melee weapon.
    pub fn arcane_slots(self) -> usize {
        if self.is_weapon() { 1 } else { 2 }
    }

    /// Archon shard sockets: warframes only.
    pub fn shard_sockets(self) -> usize {
        if self.is_weapon() { 0 } else { 5 }
    }

    /// The special slots before the eight general ones, in display order.
    pub fn special_slots(self) -> &'static [SlotId] {
        match self {
            Self::Warframe => &[SlotId::Aura, SlotId::Exilus],
            Self::Melee => &[SlotId::Stance, SlotId::Exilus],
            Self::Primary | Self::Secondary => &[SlotId::Exilus],
        }
    }
}

/// A damage type, in the order WFCD's `damage` object lists them.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DamageType {
    Impact,
    Puncture,
    Slash,
    Heat,
    Cold,
    Electricity,
    Toxin,
    Blast,
    Radiation,
    Gas,
    Magnetic,
    Viral,
    Corrosive,
    Void,
    Tau,
    True,
}

impl DamageType {
    pub const ALL: [Self; 16] = [
        Self::Impact,
        Self::Puncture,
        Self::Slash,
        Self::Heat,
        Self::Cold,
        Self::Electricity,
        Self::Toxin,
        Self::Blast,
        Self::Radiation,
        Self::Gas,
        Self::Magnetic,
        Self::Viral,
        Self::Corrosive,
        Self::Void,
        Self::Tau,
        Self::True,
    ];

    /// The physical three, which mods such as Rupture scale on their own.
    pub fn is_physical(self) -> bool {
        matches!(self, Self::Impact | Self::Puncture | Self::Slash)
    }

    /// Heat, Cold, Electricity and Toxin: the elements that combine in pairs.
    pub fn is_primary_element(self) -> bool {
        matches!(self, Self::Heat | Self::Cold | Self::Electricity | Self::Toxin)
    }

    /// The combined element two primary elements make, in either order.
    pub fn combine(a: Self, b: Self) -> Option<Self> {
        use DamageType::*;
        Some(match (a.min(b), a.max(b)) {
            (Heat, Cold) => Blast,
            (Heat, Electricity) => Radiation,
            (Heat, Toxin) => Gas,
            (Cold, Electricity) => Magnetic,
            (Cold, Toxin) => Viral,
            (Electricity, Toxin) => Corrosive,
            _ => return None,
        })
    }

    /// The name as mods write it (`+90% Toxin`), for parsing English stat lines.
    pub fn english(self) -> &'static str {
        match self {
            Self::Impact => "Impact",
            Self::Puncture => "Puncture",
            Self::Slash => "Slash",
            Self::Heat => "Heat",
            Self::Cold => "Cold",
            Self::Electricity => "Electricity",
            Self::Toxin => "Toxin",
            Self::Blast => "Blast",
            Self::Radiation => "Radiation",
            Self::Gas => "Gas",
            Self::Magnetic => "Magnetic",
            Self::Viral => "Viral",
            Self::Corrosive => "Corrosive",
            Self::Void => "Void",
            Self::Tau => "Tau",
            Self::True => "True",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Impact => tr!("Impacto", "Impact"),
            Self::Puncture => tr!("Perforación", "Puncture"),
            Self::Slash => tr!("Corte", "Slash"),
            Self::Heat => tr!("Calor", "Heat"),
            Self::Cold => tr!("Frío", "Cold"),
            Self::Electricity => tr!("Electricidad", "Electricity"),
            Self::Toxin => tr!("Toxina", "Toxin"),
            Self::Blast => tr!("Explosión", "Blast"),
            Self::Radiation => tr!("Radiación", "Radiation"),
            Self::Gas => tr!("Gas", "Gas"),
            Self::Magnetic => tr!("Magnético", "Magnetic"),
            Self::Viral => tr!("Viral", "Viral"),
            Self::Corrosive => tr!("Corrosivo", "Corrosive"),
            Self::Void => tr!("Vacío", "Void"),
            Self::Tau => tr!("Tau", "Tau"),
            Self::True => tr!("Verdadero", "True"),
        }
    }
}

/// A weapon's numbers for one attack, as WFCD gives them: damage per type per projectile (before
/// multishot), chances as fractions (`0.25` = 25%).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Attack {
    /// `Normal Attack`, `Incarnon Form`, `Charged Shot`...; empty for the weapon's main numbers.
    #[serde(default)]
    pub name: String,
    pub damage: Vec<(DamageType, f32)>,
    pub crit_chance: f32,
    pub crit_mult: f32,
    pub status_chance: f32,
    /// Shots (or swings) per second.
    pub fire_rate: f32,
    pub multishot: f32,
    /// Seconds to charge a shot, for charged triggers.
    #[serde(default)]
    pub charge_time: Option<f32>,
}

impl Attack {
    /// Damage per projectile, all types together.
    pub fn total_damage(&self) -> f32 {
        self.damage.iter().map(|(_, value)| value).sum()
    }
}

/// A primary, secondary or melee weapon from WFCD's `Primary.json`, `Secondary.json` or
/// `Melee.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeaponDef {
    pub unique: String,
    pub name: String,
    pub category: Category,
    /// WFCD's `type`: `Rifle`, `Shotgun`, `Bow`, `Sniper`, `Launcher`, `Pistol`, `Dual Pistols`,
    /// `Throwing`, `Melee`... It decides which mods fit (see [`compat`]).
    pub class: String,
    /// The stance families for a melee weapon (`Nikanas`, `Swords`), matching stance mods'
    /// `compatName`. Empty when unknown (any stance then fits). Most weapons have one family;
    /// the Dark Split-Sword has two modes (`Heavy Blade`, `Dual Swords`).
    #[serde(default)]
    pub stance_classes: Vec<String>,
    /// The innate polarities of the eight general slots, in order; fewer than eight is normal.
    pub polarities: Vec<Polarity>,
    pub exilus: Option<Polarity>,
    #[serde(default)]
    pub stance: Option<Polarity>,
    pub mastery: u8,
    /// The main numbers, as the arsenal shows them.
    pub base: Attack,
    /// Other attacks (alt fire, Incarnon form, charged shot), shown, not used for the totals.
    #[serde(default)]
    pub attacks: Vec<Attack>,
    /// Rounds per magazine; `None` for melee.
    #[serde(default)]
    pub magazine: Option<u32>,
    /// Seconds to reload; `None` for melee.
    #[serde(default)]
    pub reload: Option<f32>,
    /// `Auto`, `Semi`, `Charge`, `Burst`, `Held`...
    #[serde(default)]
    pub trigger: String,
    /// Melee reach in metres.
    #[serde(default)]
    pub range: Option<f32>,
    #[serde(default)]
    pub image: Option<String>,
}

/// A mod slot's or a mod's polarity. `Universal` is the aura/exilus "any" polarity some frames
/// carry; `Umbra` matches only Umbra mods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Polarity {
    Madurai,
    Vazarin,
    Naramon,
    Zenurik,
    Unairu,
    Penjaga,
    Umbra,
    Universal,
}

/// What a mod changes, as far as the editor computes it. Everything else a mod says is kept as
/// text in [`Rank::text`] and shown, not computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stat {
    AbilityStrength,
    AbilityDuration,
    AbilityRange,
    AbilityEfficiency,
    Health,
    Shield,
    Armor,
    Energy,
    SprintSpeed,
    CastingSpeed,
}

/// One computed effect: `value` is a fraction, so `+30% Ability Strength` is `0.30`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub stat: Stat,
    pub value: f32,
}

/// A mod at one rank: the effects the editor computes and the export's own lines, verbatim.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rank {
    pub effects: Vec<Effect>,
    pub text: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModDef {
    /// `/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod`: the key builds store.
    pub unique: String,
    pub name: String,
    pub polarity: Option<Polarity>,
    /// Drain at rank 0; each rank adds one. Negative for auras, which add capacity instead.
    pub base_drain: i32,
    pub max_rank: u8,
    /// `Common`, `Uncommon`, `Rare`, `Legendary`, as the export spells it.
    pub rarity: String,
    /// Goes only in the aura slot.
    pub aura: bool,
    /// May go in the exilus slot (the export's `isUtility`).
    pub exilus: bool,
    /// The one warframe it is for, by name (`Excalibur`), when it is an augment or frame-specific.
    pub only_for: Option<String>,
    /// The set it belongs to (`/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod`), if any.
    pub set: Option<String>,
    /// WFCD's `type`: `Warframe Mod`, `Primary Mod`, `Shotgun Mod`, `Secondary Mod`,
    /// `Melee Mod`, `Stance Mod`... Builds cached before weapons read it as empty.
    #[serde(default)]
    pub kind: String,
    /// WFCD's `compatName`: `WARFRAME`, `AURA`, `Rifle`, `Shotgun`, `PRIMARY`, `Pistol`, `Melee`,
    /// a stance family (`Nikanas`), or one item's name for an augment.
    #[serde(default)]
    pub compat: String,
    /// Index = rank, `0..=max_rank`.
    pub ranks: Vec<Rank>,
    /// The card art's file name in WFCD's image folder (`AbilityStrengthMod.jpg`).
    #[serde(default)]
    pub image: Option<String>,
}

/// What a warframe arcane adds at one rank, as the editor computes it: with its condition met and
/// its stacks full, which is how the game's arsenal shows it. Its words stay in [`ArcaneRank::text`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ArcaneBonus {
    /// Ability stats as fractions, as mods give them (`0.30` = +30% Ability Strength). Health,
    /// Shield, Armor and Energy are flat amounts added after the mods (`600.0` = +600 Armor).
    pub effects: Vec<Effect>,
    /// Ability Strength per step of max health, up to a cap: Arcane Bellicose's
    /// `(250.0, 0.06, 0.72)` is +6% per 250 max health, at most +72%.
    #[serde(default)]
    pub strength_per_health: Option<(f32, f32, f32)>,
    /// The condition, as the export words it (`While invisible`), when the bonus needs one.
    #[serde(default)]
    pub condition: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ArcaneRank {
    pub bonus: ArcaneBonus,
    pub text: Vec<String>,
}

/// A warframe arcane from WFCD's `Arcanes.json` (`type` `Warframe Arcane`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArcaneDef {
    /// `/Lotus/Upgrades/CosmeticEnhancers/Utility/AbilityStrengthAndCritDamageWhenInvisible`.
    pub unique: String,
    pub name: String,
    /// WFCD's `type`: `Warframe Arcane`, `Primary Arcane`, `Secondary Arcane`, `Melee Arcane`,
    /// `Shotgun Arcane`, `Bow Arcane`... Empty in caches from before weapons (all warframe).
    #[serde(default)]
    pub kind: String,
    pub rarity: String,
    pub max_rank: u8,
    /// Index = rank, `0..=max_rank`.
    pub ranks: Vec<ArcaneRank>,
    #[serde(default)]
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameDef {
    pub unique: String,
    pub name: String,
    /// As the export gives them, which is the rank-0 base; `calc` scales to rank 30.
    pub health: f32,
    pub shield: f32,
    pub armor: f32,
    pub energy: f32,
    pub sprint: f32,
    /// The innate polarities of the eight general slots, in order; fewer than eight is normal.
    pub polarities: Vec<Polarity>,
    pub aura: Option<Polarity>,
    pub exilus: Option<Polarity>,
    pub abilities: Vec<String>,
    /// The portrait's file name in WFCD's image folder (`WispPrime.png`).
    #[serde(default)]
    pub image: Option<String>,
}

/// Everything the editor needs, as `data` reads it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BuildData {
    pub frames: Vec<FrameDef>,
    /// Warframe mods, auras and augments only: what can go on a warframe.
    pub mods: Vec<ModDef>,
    /// Warframe and weapon arcanes.
    #[serde(default)]
    pub arcanes: Vec<ArcaneDef>,
    /// Primary, secondary and melee weapons.
    #[serde(default)]
    pub weapons: Vec<WeaponDef>,
}

impl BuildData {
    pub fn frame(&self, unique: &str) -> Option<&FrameDef> {
        self.frames.iter().find(|frame| frame.unique == unique)
    }

    pub fn module(&self, unique: &str) -> Option<&ModDef> {
        self.mods.iter().find(|module| module.unique == unique)
    }

    pub fn arcane(&self, unique: &str) -> Option<&ArcaneDef> {
        self.arcanes.iter().find(|arcane| arcane.unique == unique)
    }

    pub fn weapon(&self, unique: &str) -> Option<&WeaponDef> {
        self.weapons.iter().find(|weapon| weapon.unique == unique)
    }

    /// The English name of the warframe or weapon a build is for.
    pub fn item_name(&self, unique: &str) -> Option<&str> {
        self.frame(unique)
            .map(|frame| frame.name.as_str())
            .or_else(|| self.weapon(unique).map(|weapon| weapon.name.as_str()))
    }

    /// The items of one category, by English name.
    pub fn items(&self, category: Category) -> Vec<(&str, &str)> {
        let mut items: Vec<(&str, &str)> = match category {
            Category::Warframe => self
                .frames
                .iter()
                .map(|frame| (frame.unique.as_str(), frame.name.as_str()))
                .collect(),
            weapons => self
                .weapons
                .iter()
                .filter(|weapon| weapon.category == weapons)
                .map(|weapon| (weapon.unique.as_str(), weapon.name.as_str()))
                .collect(),
        };
        items.sort_by(|a, b| a.1.cmp(b.1));
        items
    }
}

/// A mod in a slot, at the rank it is fused to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slotted {
    pub unique: String,
    pub rank: u8,
}

/// Where a mod sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotId {
    Aura,
    Exilus,
    /// A melee weapon's stance: adds capacity like an aura.
    Stance,
    /// `0..8`.
    General(u8),
}

/// One build as the editor holds and saves it: a warframe's or a weapon's. Fields a category does
/// not have stay empty (a weapon's aura, a warframe's stance).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Build {
    pub name: String,
    /// Builds saved before weapons have none, and are warframe builds.
    #[serde(default)]
    pub category: Category,
    /// The warframe's or weapon's `unique`. Saved as `frame`, as builds always were.
    #[serde(rename = "frame")]
    pub item: String,
    /// Orokin Reactor on a warframe, Orokin Catalyst on a weapon: doubles the capacity.
    pub reactor: bool,
    pub aura: Option<Slotted>,
    pub exilus: Option<Slotted>,
    pub general: [Option<Slotted>; 8],
    /// Forma: a polarity set on a slot replaces the frame's innate one. `None` keeps the innate.
    pub forma_aura: Option<Polarity>,
    pub forma_exilus: Option<Polarity>,
    pub forma_general: [Option<Polarity>; 8],
    /// A melee weapon's stance and the forma on its slot.
    #[serde(default)]
    pub stance: Option<Slotted>,
    #[serde(default)]
    pub forma_stance: Option<Polarity>,
    /// The two arcane slots. Builds saved before arcanes read as none.
    #[serde(default)]
    pub arcanes: [Option<Slotted>; 2],
    /// The five Archon shard sockets, each an upgrade path (see [`shards`]).
    #[serde(default)]
    pub shards: [Option<String>; 5],
}

impl Build {
    /// A new, empty build for an item.
    pub fn new(category: Category, item: impl Into<String>) -> Self {
        Self {
            category,
            item: item.into(),
            ..Self::default()
        }
    }

    /// What sits in a slot.
    pub fn slot(&self, slot: SlotId) -> Option<&Slotted> {
        match slot {
            SlotId::Aura => self.aura.as_ref(),
            SlotId::Exilus => self.exilus.as_ref(),
            SlotId::Stance => self.stance.as_ref(),
            SlotId::General(index) => self.general.get(index as usize)?.as_ref(),
        }
    }

    pub fn slot_mut(&mut self, slot: SlotId) -> Option<&mut Option<Slotted>> {
        match slot {
            SlotId::Aura => Some(&mut self.aura),
            SlotId::Exilus => Some(&mut self.exilus),
            SlotId::Stance => Some(&mut self.stance),
            SlotId::General(index) => self.general.get_mut(index as usize),
        }
    }

    /// The forma set on a slot, if any.
    pub fn forma_mut(&mut self, slot: SlotId) -> Option<&mut Option<Polarity>> {
        match slot {
            SlotId::Aura => Some(&mut self.forma_aura),
            SlotId::Exilus => Some(&mut self.forma_exilus),
            SlotId::Stance => Some(&mut self.forma_stance),
            SlotId::General(index) => self.forma_general.get_mut(index as usize),
        }
    }

    /// Every slot this build's category has, special ones first.
    pub fn slots(&self) -> impl Iterator<Item = SlotId> {
        self.category
            .special_slots()
            .iter()
            .copied()
            .chain((0..8).map(SlotId::General))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_saved_before_weapons_reads_as_a_warframe_build() {
        let saved = r#"{"name":"","frame":"/Lotus/Powersuits/Wisp/WispPrime","reactor":true,
            "aura":null,"exilus":null,"general":[null,null,null,null,null,null,null,null],
            "forma_aura":null,"forma_exilus":null,
            "forma_general":[null,null,null,null,null,null,null,null]}"#;
        let build: Build = serde_json::from_str(saved).unwrap();
        assert_eq!(build.category, Category::Warframe);
        assert_eq!(build.item, "/Lotus/Powersuits/Wisp/WispPrime");
        assert!(build.stance.is_none() && build.arcanes.iter().all(Option::is_none));
        let again = serde_json::to_string(&build).unwrap();
        assert!(again.contains(r#""frame":"/Lotus/Powersuits/Wisp/WispPrime""#));
        assert_eq!(serde_json::from_str::<Build>(&again).unwrap(), build);
    }

    #[test]
    fn elements_combine_in_either_order() {
        use DamageType::*;
        assert_eq!(DamageType::combine(Toxin, Heat), Some(Gas));
        assert_eq!(DamageType::combine(Cold, Toxin), Some(Viral));
        assert_eq!(DamageType::combine(Electricity, Toxin), Some(Corrosive));
        assert_eq!(DamageType::combine(Heat, Heat), None);
        assert_eq!(DamageType::combine(Slash, Heat), None);
    }
}
