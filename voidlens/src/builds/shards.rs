//! Archon shards: five per warframe, each an upgrade type the inventory names by path
//! (`.../ArchonCrystalUpgrades/ArchonCrystalUpgradeWarframeAbilityStrength`, `...Mythic` when
//! tauforged). Values from the wiki's Archon Shard page; a tauforged shard gives one and a half
//! times as much. The editor computes the stat ones (strength, duration, casting speed, health,
//! shields, energy, armor) and shows the rest by name.

use super::Stat;

const PREFIX: &str = "/Lotus/Upgrades/Invigorations/ArchonCrystalUpgrades/ArchonCrystalUpgrade";
const TAUFORGED: &str = "Mythic";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Crimson,
    Amber,
    Azure,
    Emerald,
    Topaz,
    Violet,
}

impl Color {
    pub const ALL: [Color; 6] = [
        Self::Crimson,
        Self::Amber,
        Self::Azure,
        Self::Emerald,
        Self::Topaz,
        Self::Violet,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Crimson => "CARMESÍ",
            Self::Amber => "ÁMBAR",
            Self::Azure => "AZUR",
            Self::Emerald => "ESMERALDA",
            Self::Topaz => "TOPACIO",
            Self::Violet => "VIOLETA",
        }
    }

    pub fn rgb(self) -> u32 {
        match self {
            Self::Crimson => 0xc8323c,
            Self::Amber => 0xe0a030,
            Self::Azure => 0x3c8ce0,
            Self::Emerald => 0x32b46e,
            Self::Topaz => 0xe07828,
            Self::Violet => 0x9a5ad2,
        }
    }
}

/// One shard upgrade: its path stem, colour, what it says, and what the editor computes of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shard {
    pub stem: &'static str,
    pub color: Color,
    /// What it does, with `{}` where the value goes.
    pub text: &'static str,
    /// The untauforged value, as `text` shows it.
    pub value: f32,
    /// What it adds to the build's stats: ability stats as fractions, survivability flat.
    pub stat: Option<Stat>,
}

const fn shard(
    stem: &'static str,
    color: Color,
    text: &'static str,
    value: f32,
    stat: Option<Stat>,
) -> Shard {
    Shard {
        stem,
        color,
        text,
        value,
        stat,
    }
}

pub const SHARDS: &[Shard] = &[
    shard(
        "WarframeAbilityStrength",
        Color::Crimson,
        "+{}% Fuerza de habilidad",
        10.,
        Some(Stat::AbilityStrength),
    ),
    shard(
        "WarframeAbilityDuration",
        Color::Crimson,
        "+{}% Duración de habilidad",
        10.,
        Some(Stat::AbilityDuration),
    ),
    shard(
        "MeleeCritDamage",
        Color::Crimson,
        "+{}% Daño crítico cuerpo a cuerpo",
        25.,
        None,
    ),
    shard(
        "PrimaryStatusChance",
        Color::Crimson,
        "+{}% Probabilidad de estado primaria",
        25.,
        None,
    ),
    shard(
        "SecondaryCritChance",
        Color::Crimson,
        "+{}% Probabilidad crítica secundaria",
        25.,
        None,
    ),
    shard(
        "WarframeCastingSpeed",
        Color::Amber,
        "+{}% Velocidad de lanzamiento",
        25.,
        Some(Stat::CastingSpeed),
    ),
    shard(
        "WarframeStartingEnergy",
        Color::Amber,
        "+{}% de la energía máxima al aparecer",
        30.,
        None,
    ),
    shard(
        "WarframeGlobeEffectHealth",
        Color::Amber,
        "+{}% Efecto de los orbes de salud",
        100.,
        None,
    ),
    shard(
        "WarframeGlobeEffectEnergy",
        Color::Amber,
        "+{}% Efecto de los orbes de energía",
        50.,
        None,
    ),
    shard(
        "WarframeParkourVelocity",
        Color::Amber,
        "+{}% Velocidad de parkour",
        15.,
        None,
    ),
    shard(
        "WarframeHealthMax",
        Color::Azure,
        "+{} Salud máxima",
        150.,
        Some(Stat::Health),
    ),
    shard(
        "WarframeShieldMax",
        Color::Azure,
        "+{} Escudos",
        150.,
        Some(Stat::Shield),
    ),
    shard(
        "WarframeEnergyMax",
        Color::Azure,
        "+{} Energía máxima",
        50.,
        Some(Stat::Energy),
    ),
    shard(
        "WarframeArmourMax",
        Color::Azure,
        "+{} Armadura",
        150.,
        Some(Stat::Armor),
    ),
    shard(
        "WarframeRegen",
        Color::Azure,
        "+{} Salud regenerada por segundo",
        5.,
        None,
    ),
    shard(
        "WarframeToxinDamage",
        Color::Emerald,
        "+{}% Daño del estado tóxico",
        30.,
        None,
    ),
    shard(
        "WarframeToxinHeal",
        Color::Emerald,
        "+{} Salud por cada daño de estado tóxico",
        2.,
        None,
    ),
    shard(
        "WarframeCorrosiveDamageBoost",
        Color::Emerald,
        "+{}% Daño de habilidad contra enemigos con corrosión",
        10.,
        None,
    ),
    shard(
        "WarframeCorrosiveStack",
        Color::Emerald,
        "+{} Acumulaciones máximas de corrosión",
        2.,
        None,
    ),
    shard(
        "WarframeHPBoostFromImpact",
        Color::Topaz,
        "+{} Salud máxima por baja con explosión (hasta 300)",
        1.,
        None,
    ),
    shard(
        "WarframeBlastProc",
        Color::Topaz,
        "+{} Escudos por baja con explosión",
        5.,
        None,
    ),
    shard(
        "WeaponCritBoostFromHeat",
        Color::Topaz,
        "+{}% Probabilidad crítica secundaria por baja con calor",
        1.,
        None,
    ),
    shard(
        "WarframeRadiationDamageBoost",
        Color::Topaz,
        "+{}% Daño de habilidad contra enemigos con radiación",
        10.,
        None,
    ),
    shard(
        "WarframeElectricDamageBoost",
        Color::Violet,
        "+{}% Daño de habilidad contra enemigos con electricidad",
        10.,
        None,
    ),
    shard(
        "WarframeElectricDamage",
        Color::Violet,
        "+{}% Daño eléctrico primario",
        30.,
        None,
    ),
    shard(
        "WarframeCritDamageBoost",
        Color::Violet,
        "+{}% Daño crítico cuerpo a cuerpo, doble con más de 500 de energía",
        25.,
        None,
    ),
    shard(
        "Equilibrium",
        Color::Violet,
        "Los orbes de salud dan +{}% de energía y viceversa",
        20.,
        None,
    ),
];

/// The shard a path names and whether it is tauforged.
pub fn parse(path: &str) -> Option<(&'static Shard, bool)> {
    let rest = path.strip_prefix(PREFIX)?;
    let (stem, tauforged) = match rest.strip_suffix(TAUFORGED) {
        Some(stem) => (stem, true),
        None => (rest, false),
    };
    SHARDS
        .iter()
        .find(|shard| shard.stem == stem)
        .map(|shard| (shard, tauforged))
}

pub fn path(shard: &Shard, tauforged: bool) -> String {
    format!(
        "{PREFIX}{}{}",
        shard.stem,
        if tauforged { TAUFORGED } else { "" }
    )
}

impl Shard {
    pub fn amount(&self, tauforged: bool) -> f32 {
        if tauforged {
            self.value * 1.5
        } else {
            self.value
        }
    }

    /// Its line with the value in: `+15% Fuerza de habilidad` for a tauforged strength shard.
    pub fn describe(&self, tauforged: bool) -> String {
        let amount = self.amount(tauforged);
        let shown = if amount.fract() == 0. {
            format!("{amount:.0}")
        } else {
            format!("{amount}")
        };
        self.text.replace("{}", &shown)
    }

    /// What it adds to the stats: ability stats as fractions, survivability as flat amounts.
    pub fn bonus(&self, tauforged: bool) -> Option<(Stat, f32)> {
        let stat = self.stat?;
        let amount = self.amount(tauforged);
        Some(match stat {
            Stat::AbilityStrength
            | Stat::AbilityDuration
            | Stat::AbilityRange
            | Stat::AbilityEfficiency
            | Stat::CastingSpeed
            | Stat::SprintSpeed => (stat, amount / 100.),
            Stat::Health | Stat::Shield | Stat::Armor | Stat::Energy => (stat, amount),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_read_back_with_their_tauforging() {
        let (strength, tauforged) = parse(
            "/Lotus/Upgrades/Invigorations/ArchonCrystalUpgrades/ArchonCrystalUpgradeWarframeAbilityStrengthMythic",
        )
        .unwrap();
        assert!(tauforged);
        assert_eq!(strength.color, Color::Crimson);
        assert_eq!(strength.bonus(true), Some((Stat::AbilityStrength, 0.15)));
        assert_eq!(strength.describe(true), "+15% Fuerza de habilidad");
        let (health, tauforged) = parse(&path(&SHARDS[10], false)).unwrap();
        assert!(!tauforged);
        assert_eq!(health.bonus(false), Some((Stat::Health, 150.)));
        assert_eq!(health.bonus(true), Some((Stat::Health, 225.)));
        assert_eq!(parse("/Lotus/Upgrades/Other"), None);
    }
}
