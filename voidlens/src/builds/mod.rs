//! The build editor: a warframe, its mods and forma, and what they add up to. Offline: the data is
//! WFCD's public `warframe-items` export and the arithmetic is local, so nothing here touches the
//! game. Phase 1 covers warframes; weapons come later on the same types.
//!
//! Split by owner: `data` downloads and reads the export into the types below, `calc` is the pure
//! arithmetic over them, and `view` draws the editor.

pub mod calc;
pub mod data;
pub mod import;
pub mod recommend;
pub mod shards;
pub mod view;

use serde::{Deserialize, Serialize};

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
    /// Warframe arcanes only.
    #[serde(default)]
    pub arcanes: Vec<ArcaneDef>,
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
    /// `0..8`.
    General(u8),
}

/// One warframe build as the editor holds and saves it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Build {
    pub name: String,
    /// The frame's `unique`.
    pub frame: String,
    /// Orokin Reactor: doubles the capacity.
    pub reactor: bool,
    pub aura: Option<Slotted>,
    pub exilus: Option<Slotted>,
    pub general: [Option<Slotted>; 8],
    /// Forma: a polarity set on a slot replaces the frame's innate one. `None` keeps the innate.
    pub forma_aura: Option<Polarity>,
    pub forma_exilus: Option<Polarity>,
    pub forma_general: [Option<Polarity>; 8],
    /// The two arcane slots. Builds saved before arcanes read as none.
    #[serde(default)]
    pub arcanes: [Option<Slotted>; 2],
    /// The five Archon shard sockets, each an upgrade path (see [`shards`]).
    #[serde(default)]
    pub shards: [Option<String>; 5],
}
