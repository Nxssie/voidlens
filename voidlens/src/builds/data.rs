#![allow(dead_code)]

//! Downloads, caches and parses WFCD's `warframe-items` export into the build editor's types.
//!
//! The export is six large JSON files (`Warframes.json`, `Mods.json`, `Arcanes.json`,
//! `Primary.json`, `Secondary.json` and `Melee.json`); parsing them on every start would delay
//! the editor, so the extracted [`BuildData`] is cached as one file under
//! `catalog/build-data-5.json` and refreshed weekly. When the network is unavailable the stale
//! cache is still better than an empty editor, so it wins over the download error.

use std::{collections::HashSet, fs, path::Path, time::Duration};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{
    ArcaneBonus, ArcaneDef, ArcaneRank, Attack, BuildData, Category, DamageType, Effect, FrameDef,
    ModDef, Polarity, Rank, Stat, WeaponDef,
};

const FRAMES_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Warframes.json";
const MODS_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Mods.json";
const ARCANES_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Arcanes.json";
const PRIMARY_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Primary.json";
const SECONDARY_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Secondary.json";
const MELEE_URL: &str =
    "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json/Melee.json";
const FILE: &str = "build-data-5.json";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Stance family (`compatName` of stance mods) for each melee weapon, keyed by WFCD `uniqueName`.
///
/// WFCD's `Melee.json` has no stance family field (its `type` is just `Melee`, and the
/// `uniqueName` folder is often wrong: Nikana Prime lives under `Swords`). This table was
/// generated from the WARFRAME Wiki's `Module:Weapons/data/melee` `Class` field, mapped to the
/// plural `compatName` spellings used by stance mods. Weapons added to the export later are absent
/// and fall back to an empty `stance_classes` (any stance fits until the table is refreshed).
const STANCE_CLASSES: &[(&str, &[&str])] = &[
    (
        "/Lotus/Types/Friendly/PlayerControllable/Weapons/DuviriDualSwordsWeapon",
        &["Dual Nikanas"],
    ),
    (
        "/Lotus/Weapons/Archon/Melee/DualDaggers/ArchonDualDaggersPlayerWep",
        &["Dual Daggers"],
    ),
    (
        "/Lotus/Weapons/Archon/Melee/Trident/ArchonTridentPlayerWep",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Archon/Melee/Whip/ArchonWhipPlayerWep",
        &["Whips"],
    ),
    (
        "/Lotus/Weapons/Cephalon/Melee/Hammer/CephHammerWeapon",
        &["Hammers"],
    ),
    ("/Lotus/Weapons/ClanTech/Energy/ElectroProd", &["Machetes"]),
    (
        "/Lotus/Weapons/ClanTech/Energy/VandalElectroProd",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/CrpBriefcase2HKatana/CrpBriefcase2HKatana",
        &["Two-Handed Nikana"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/CrpBriefcaseScythe/CrpBriefcaseScythe",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/CrpTonfa/CrpPrismaTonfa",
        &["Tonfas"],
    ),
    ("/Lotus/Weapons/Corpus/Melee/CrpTonfa/CrpTonfa", &["Tonfas"]),
    (
        "/Lotus/Weapons/Corpus/Melee/CrpVenusHatchet/CrpVenusHatchet",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/Glaive/CrpGhostCatcherGlaive/CrpGhostCatcherGlaive",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/Glaive/CrpGlaive/CrpGlaive",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/Gunblade/CrpGunBlade/CrpGunbladeWeapon",
        &["Gunblade"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/Hammer/CorpusHammerWeapon",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/KickAndPunch/KickPunchWeapon",
        &["Sparring"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/KickAndPunch/PrismaObex",
        &["Sparring"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/Polearm/CorpusPolearm01/CorpusPolearmWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/ShieldAndSword/CrpHammerShield/CrpHammerShield",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/Whip/CorpusWhipWeapon",
        &["Whips"],
    ),
    (
        "/Lotus/Weapons/Corpus/Melee/Whips/CrpShockGrip/CrpShockGripWhipWeapon",
        &["Whips"],
    ),
    (
        "/Lotus/Weapons/Grineer/KuvaLich/Melee/Ghoulsaw/KuvaGhoulSaw",
        &["Assault Saw"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerClaws/GrnClaws",
        &["Claws"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerCombatKnife/GrineerCombatKnife",
        &["Daggers"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerHalberd/GrnHalberd",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerJetPoweredPolearm/GrineerJetPolearm",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerMachetteAndCleaver/DualCleaverWeapon",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerMachetteAndCleaver/Machete",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerMachetteAndCleaver/PrismaDualCleavers",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerMachetteAndCleaver/PrismaMachete",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerMachetteAndCleaver/WraithMacheteWeapon",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerTylAxeAndBoar/RegorAxeShield",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrineerWhip/GrineerWhip",
        &["Whips"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnBoomerang/GrnBoomerang",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnBoomerang/HalikarWraithWeapon",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnDualFireAxe/GrnDualFireAxe",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnEgyptSwd/DualGrnEgyptSwdWeapon",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnEgyptSwd/GrnEgyptSwdWeapon",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnGhoulSaw/GrnGhoulSawPlayer",
        &["Assault Saw"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnKusarigama/GrnKusarigamaWeapon",
        &["Blade And Whip"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnKuvaLichScythe/GrnKuvaLichScytheWeapon",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnQueenSceptre/GrnQueenSceptreWeapon",
        &["Staves"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnSharbola/GrnSharbolaWeapon",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnSparring/GrnSpiderSparring/GrnSpiderSparring",
        &["Sparring"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GrnTrident/GrnTridentWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/GunBlade/GrnGunBlade/GrnGunblade",
        &["Gunblade"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/Scythe/GrnDrillScythe/GrnDrillScythe",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Grineer/Melee/Tonfa/GrnChainSawTonfa/GrnChainSawTonfaWeapon",
        &["Tonfas"],
    ),
    (
        "/Lotus/Weapons/Infested/InfestedLich/Melee/CodaCaustacyst/CodaCaustacyst",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Infested/InfestedLich/Melee/CodaHirudo",
        &["Sparring"],
    ),
    (
        "/Lotus/Weapons/Infested/InfestedLich/Melee/CodaMire",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Infested/InfestedLich/Melee/CodaPathocyst/CodaPathocyst",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Infested/InfestedLich/Melee/InfestedHammer/InfLichHammerWeapon",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/Glaives/PunctureGlaive/PunctureGlaiveWeapon",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/InfBoomerang/InfBoomerangWeapon",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/InfEmbolistScythe/InfestedScythe",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/InfTransformClaw/InfTransformClawsWeapon",
        &["Claws"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/InfWFAccompanyingSparring/InfestedKogake",
        &["Sparring"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/InfWarfan/InfWarfanWeapon",
        &["Warfans"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/Nunchaku/InfNunchuck/InfNunchuck",
        &["Nunchaku"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/Staff/InfStaff/InfStaff",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/Swords/Mios/Mios",
        &["Blade And Whip"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/Swords/Mire/MireSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/TipedoStaff/InfTipedoStaff",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Infested/Melee/Whip/InfestedWhip/InfestedWhipWeapon",
        &["Whips"],
    ),
    (
        "/Lotus/Weapons/Lasria/LasGooSickle/LasGooSicklePlayerWeapon",
        &["Dual Swords"],
    ),
    ("/Lotus/Weapons/MK1Series/MK1Bo", &["Staves"]),
    ("/Lotus/Weapons/MK1Series/MK1Furax", &["Fists"]),
    (
        "/Lotus/Weapons/Operator/Melee/DrifterTazer/DrifterTazerPlayerWep",
        &["Daggers"],
    ),
    (
        "/Lotus/Weapons/Orokin/BallasSword/BallasSwordWeapon",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Sentients/SentEntBryskoFists/SentEntBryskoFistWeaponPlayer",
        &["Fists"],
    ),
    (
        "/Lotus/Weapons/Sentients/SentEntTonfa/SentEntTonfaWeapon",
        &["Tonfas"],
    ),
    (
        "/Lotus/Weapons/Sentients/SentJointedScythe/SentJointedScytheWeapon",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Syndicates/ArbitersOfHexis/Melee/AHBoltace",
        &["Tonfas"],
    ),
    (
        "/Lotus/Weapons/Syndicates/CephalonSuda/Melee/CSHeliocor",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Syndicates/NewLoka/Melee/NLMagistar",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Syndicates/PerrinSequence/Melee/PSLecta",
        &["Whips"],
    ),
    (
        "/Lotus/Weapons/Syndicates/RedVeil/Melee/RVDarkDagger",
        &["Daggers"],
    ),
    (
        "/Lotus/Weapons/Syndicates/SteelMeridian/Melee/SMSydon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Archwing/Melee/ExaltedArchScythe/ExaltedAWScytheWeapon",
        &["Heavy Scythe"],
    ),
    (
        "/Lotus/Weapons/Tenno/Archwing/Melee/PrimeCorufell/PrimeCorufellScytheWeapon",
        &["Heavy Scythe"],
    ),
    ("/Lotus/Weapons/Tenno/Melee/Axe/AxeWeapon", &["Heavy Blade"]),
    (
        "/Lotus/Weapons/Tenno/Melee/Axe/DualAxeWeapon",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Axe/DualInfestedAxesWeapon",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Axe/PrimeScindo/PrimeScindoWeapon",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Axe/PrimeVorunaAxeWeapon",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Axe/PrimeZoren/PrimeZorenAxeWeapon",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Axe/WolfFrameAxeWeapon",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/BrassKnuckles/BrassKnuckles",
        &["Sparring"],
    ),
    ("/Lotus/Weapons/Tenno/Melee/Claws/TennoClaws", &["Claws"]),
    (
        "/Lotus/Weapons/Tenno/Melee/CronusSword/CronusLongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/CronusSword/PrimeCronusLongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Dagger/CeramicDagger",
        &["Daggers"],
    ),
    ("/Lotus/Weapons/Tenno/Melee/Dagger/Dagger", &["Daggers"]),
    ("/Lotus/Weapons/Tenno/Melee/Dagger/DarkDagger", &["Daggers"]),
    (
        "/Lotus/Weapons/Tenno/Melee/DualDagger/DualDagger",
        &["Dual Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/DualDagger/DualEtherDagger",
        &["Dual Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/DualDagger/FangPrimeDagger",
        &["Dual Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/DualKamas/DualKamas",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/DualKamas/SingleKama",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/DualShortSword/DualEtherSword",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/DualShortSword/DualHeatSwords",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/DualShortSword/DualShortSword",
        &["Dual Swords"],
    ),
    ("/Lotus/Weapons/Tenno/Melee/Fist/Fist", &["Fists"]),
    ("/Lotus/Weapons/Tenno/Melee/Fist/FuraxWraith", &["Fists"]),
    (
        "/Lotus/Weapons/Tenno/Melee/Gauntlet/BrawlerKnuckles/BrawlerKnuckles",
        &["Fists"],
    ),
    ("/Lotus/Weapons/Tenno/Melee/Gauntlet/Gauntlet", &["Fists"]),
    (
        "/Lotus/Weapons/Tenno/Melee/Gauntlet/PrimeAnkyros/PrimeAnkyros",
        &["Fists"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Glaives/Boomerang/BoomerangWeapon",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Glaives/LightGlaive/LightGlaiveWeapon",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Glaives/PrimeGlaive/PrimeGlaiveWeapon",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Glaives/PrimeKestrel/PrimeKestrel",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Glaives/TeshinGlaive/TnTeshinGlaiveWep",
        &["Glaives"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/GreatSword/GreatSword",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Gunblade/GunbladeAutomatic/TnoGunbladeAutomatic",
        &["Gunblade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Gunblade/RedeemerPrime/RedeemerPrimeWep",
        &["Gunblade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Gunblade/TnoGunblade",
        &["Gunblade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Hammer/DaxDuviriHammer/DaxDuviriHammerWeapon",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Hammer/GlassHammer/GlassHammer",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Hammer/HammerWeapon",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Hammer/IceHammer/IceHammer",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Hammer/ThrowingHammer",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/HeavyScythe/DuviriScythe/DuviriHeavyScytheWeapon",
        &["Heavy Scythe"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/HeavyScythe/TnOrionSiriusScythe/TnOrionScytheWeapon",
        &["Heavy Scythe"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/HeavyScythe/TnOrionSiriusScythe/TnSiriusScytheWeapon",
        &["Heavy Scythe"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/LongSword/EtherSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/LongSword/LongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/LongSword/SkanaPrime",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Maces/PaladinMace/PaladinMaceWeapon",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Nunchaku/Nunchaku/Nunchaku",
        &["Nunchaku"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Nunchaku/TnoNunchaku/TnoNunchaku",
        &["Nunchaku"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PersianMachete/DjinnMachete",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/DaxDuviriPolearm/DaxDuviriPolearmWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/FlowerPowerPolearm/FlowerPowerPolearmWep",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/Naginata/ShrineMaidenNaginataWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/PolearmWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/PrimeGuandao/PrimeGuandaoWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/PrimePolearmWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/TnGuandaoPolearm/TnGuandaoPolearmWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Polearms/TnHalberdPolearm/TnHalberdPolearmWeapon",
        &["Polearms"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeDualKamas/PrimeDualKamas",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeFragor/PrimeFragor",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeKogake/KogakePrimeKnuckles",
        &["Sparring"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeNinkondi/PrimeNikondi",
        &["Nunchaku"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeSilvaAegis/PrimeSilvaAegis",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeTekko/PrimeTekko",
        &["Fists"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeVenKa/PrimeVenkaClaws",
        &["Claws"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/PrimeVolnus/VolnusPrimeWeapon",
        &["Hammers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Scythe/EtherScytheWeapon",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Scythe/ParisScythe/ParisScythe",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Scythe/PrimeVento/PrimeVentoScythe",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Scythe/ReaperWeapon",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Scythe/StalkerScytheWeapon",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Scythe/TnChoirScythe/TnChoirScythe",
        &["Scythes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Soma/SomaDualKamas",
        &["Dual Swords"],
    ),
    ("/Lotus/Weapons/Tenno/Melee/Staff/GrnStaff", &["Staves"]),
    (
        "/Lotus/Weapons/Tenno/Melee/Staff/MonkSpade/TnoMonkStaff",
        &["Staves"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Staff/PrimeBo/PrimeBoWeapon",
        &["Staves"],
    ),
    ("/Lotus/Weapons/Tenno/Melee/Staff/SingleStaff", &["Staves"]),
    ("/Lotus/Weapons/Tenno/Melee/Staff/Staff", &["Staves"]),
    (
        "/Lotus/Weapons/Tenno/Melee/Staff/TipedoPrime/TipedoPrimeWeapon",
        &["Staves"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/SunDialAxe/SundialAxeWeapon",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/CrpBigSlash/CrpBigSlash",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/CutlassAndPoignard/CutlassPoignardSwords",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/CutlassAndPoignard/TennoCutlass",
        &["Machetes"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/DarkSword/DarkLongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/DarkSword/DarkSwordDaggerHybridWeapon",
        &["Heavy Blade", "Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/DaxDuviriKatana/DaxDuviriKatanaWeapon",
        &["Nikanas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/DaxDuviriTwoHandedKatana/DaxDuviriTwoHandedKatanaWeapon",
        &["Two-Handed Nikana"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/DexTheSecond/DexTheSecond",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/GreatSword/TennoGreatSword",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/HeatSword/HeatLongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/JawSword/JawLongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/KatanaAndWakizashi/Dex2023Nikana/Dex2023Nikana",
        &["Nikanas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/KatanaAndWakizashi/Katana",
        &["Nikanas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/KatanaAndWakizashi/LowKatana",
        &["Nikanas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/KrisDagger/KrisDagger",
        &["Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/NWIIIOrokinSword/NWOrokinSword",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PRapier/DestrezaPrime",
        &["Rapiers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PangolinSword/PangolinLongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PlasmaSword/PlasmaLongSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeDualKeres/PrimeDualKeresWeapon",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeGalatine/PrimeGalatine",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeGram/PrimeGram",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeKaryst/PrimeKrisDagger",
        &["Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeKatana/PrimeNikana",
        &["Nikanas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeMasseter/PrimeMasseter",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeNamiSkyla/PrimeNamiSkyla",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeOkina/PrimeOkina",
        &["Dual Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimePangolinSword/PrimePangolinSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeTatsu/PrimeTatsuWeapon",
        &["Two-Handed Nikana"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeVitrica/PrimeVitrica",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/PrimeWar/PrimeWarWeapon",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/QuillSword/QuillDualSwords",
        &["Dual Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/StalkerMios/OperationsLacera",
        &["Blade And Whip"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/StalkerMios/StalkerMios",
        &["Blade And Whip"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/StalkerTwo/StalkerTwoGreatSword",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/StalkerTwo/StalkerTwoSmallSword",
        &["Swords"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/TennoSai/TennoSais",
        &["Dual Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/ThreeLeaf/ThreeLeaf",
        &["Rapiers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/TnChiselKanabo/TnChiselKanabo",
        &["Heavy Blade"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/TnDagathBladeWhip/TnDagathBladeWhip",
        &["Blade And Whip"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/TnRailjackGreatKatana/TnRailJackGreatKatanaWeapon",
        &["Two-Handed Nikana"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/TnTwoHandedKatana/TnTwoHandedKatana",
        &["Two-Handed Nikana"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/TnoRapier/TnoRapier",
        &["Rapiers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Swords/UmbraKatana/UmbraKatana",
        &["Nikanas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/SwordsAndBoards/DaxDuviriMaceShieldWeapon",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/SwordsAndBoards/MeleeContestWinnerOne/TennoSwordShield",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/SwordsAndBoards/MortiforShieldAndSword/MortiforShieldAndSword",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/SwordsAndBoards/PacifistShieldAndSword/PacifistShieldSword",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/SwordsAndBoards/PrimeCobraAndCrane/PrimeCobraAndCraneWeapon",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/SwordsAndBoards/SundialSwordBoard/SundialBoardSword",
        &["Sword And Shield"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Tonfa/Boltonfa/Boltonfa",
        &["Tonfas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Tonfa/TonfaContestWinner/TennoTonfa",
        &["Tonfas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Tonfa/TonfaContestWinnerPrime/TonfaContestWinnerPrimeWeapon",
        &["Tonfas"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Warfan/PrimeGunsen/PrimeGunsenWeapon",
        &["Warfans"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Warfan/PrimeQuassus/PrimeQuassusWeapon",
        &["Warfans"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Warfan/TnBrokenFrameWarfan/TnBrokenFrameWarfanWeapon",
        &["Warfans"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Warfan/TnMoonWarfan/MoonWarfanWeapon",
        &["Warfans"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Warfan/WarfanWeapon",
        &["Warfans"],
    ),
    (
        "/Lotus/Weapons/Tenno/Melee/Whips/SpiderWhip/SpiderWhipWeapon",
        &["Whips"],
    ),
    (
        "/Lotus/Weapons/Tenno/Zariman/Melee/Dagger/ZarimanDaggerWeapon",
        &["Daggers"],
    ),
    (
        "/Lotus/Weapons/Tenno/Zariman/Melee/HeavyScythe/ZarimanHeavyScythe/ZarimanHeavyScytheWeapon",
        &["Heavy Scythe"],
    ),
    (
        "/Lotus/Weapons/Tenno/Zariman/Melee/Tonfas/ZarimanTonfaWeapon",
        &["Tonfas"],
    ),
    (
        "/Lotus/Weapons/Thanotech/EntFistIncarnon/EntFistIncarnon",
        &["Fists"],
    ),
    (
        "/Lotus/Weapons/Thanotech/EntSphereHammer/EntSphereHammer",
        &["Hammers"],
    ),
    ("/Lotus/Weapons/VoidTrader/PrismaSkana", &["Swords"]),
];

#[derive(Deserialize)]
#[serde(untagged)]
enum AuraField {
    One(String),
    Many(Vec<String>),
}

impl AuraField {
    fn polarity(&self) -> Option<Polarity> {
        match self {
            Self::One(name) => polarity(name),
            // Jade ships `["aura", "vazarin"]`: prefer the non-universal entry.
            Self::Many(names) => {
                let mapped: Vec<Polarity> = names.iter().filter_map(|n| polarity(n)).collect();
                mapped
                    .iter()
                    .copied()
                    .find(|p| *p != Polarity::Universal)
                    .or_else(|| mapped.first().copied())
            }
        }
    }
}

#[derive(Deserialize)]
struct AbilityJson {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct FrameJson {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(rename = "productCategory", default)]
    product_category: Option<String>,
    #[serde(default)]
    health: f32,
    #[serde(default)]
    shield: f32,
    #[serde(default)]
    armor: f32,
    #[serde(default)]
    power: f32,
    #[serde(rename = "sprintSpeed", default)]
    sprint_speed: f32,
    #[serde(default)]
    polarities: Vec<String>,
    #[serde(default)]
    aura: Option<AuraField>,
    #[serde(rename = "exilusPolarity", default)]
    exilus_polarity: Option<String>,
    #[serde(default)]
    abilities: Vec<AbilityJson>,
    #[serde(rename = "imageName", default)]
    image_name: Option<String>,
}

#[derive(Deserialize)]
struct LevelStatJson {
    #[serde(default)]
    stats: Vec<String>,
}

#[derive(Deserialize)]
struct ModJson {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(rename = "compatName", default)]
    compat_name: Option<String>,
    #[serde(default)]
    polarity: Option<String>,
    #[serde(rename = "baseDrain", default)]
    base_drain: i32,
    #[serde(rename = "fusionLimit", default)]
    fusion_limit: u8,
    #[serde(default)]
    rarity: Option<String>,
    #[serde(rename = "isUtility", default)]
    is_utility: Option<bool>,
    #[serde(rename = "modSet", default)]
    mod_set: Option<String>,
    #[serde(rename = "levelStats", default)]
    level_stats: Option<Vec<LevelStatJson>>,
    #[serde(rename = "imageName", default)]
    image_name: Option<String>,
}

#[derive(Deserialize)]
struct ArcaneJson {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    rarity: Option<String>,
    #[serde(rename = "levelStats", default)]
    level_stats: Vec<LevelStatJson>,
    #[serde(rename = "imageName", default)]
    image_name: Option<String>,
}

/// WFCD's damage object: all sixteen types are listed (most zero), plus extra keys such as
/// `total`, `cinematic` and `energyDrain` that are ignored.
#[derive(Deserialize, Default)]
#[serde(default)]
struct DamageJson {
    impact: f32,
    puncture: f32,
    slash: f32,
    heat: f32,
    cold: f32,
    electricity: f32,
    toxin: f32,
    blast: f32,
    radiation: f32,
    gas: f32,
    magnetic: f32,
    viral: f32,
    corrosive: f32,
    void: f32,
    tau: f32,
    #[serde(rename = "true")]
    true_damage: f32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AttackJson {
    name: String,
    damage: DamageJson,
    speed: f32,
    /// Percent (0-100) in the export.
    crit_chance: f32,
    crit_mult: f32,
    /// Percent (0-100) in the export.
    status_chance: f32,
    charge_time: Option<f32>,
}

#[derive(Deserialize)]
struct WeaponJson {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(rename = "productCategory", default)]
    product_category: Option<String>,
    #[serde(default)]
    polarities: Vec<String>,
    #[serde(rename = "exilusPolarity", default)]
    exilus_polarity: Option<String>,
    #[serde(rename = "stancePolarity", default)]
    stance_polarity: Option<String>,
    #[serde(rename = "masteryReq", default)]
    mastery_req: u8,
    #[serde(default)]
    damage: DamageJson,
    #[serde(rename = "criticalChance", default)]
    critical_chance: f32,
    #[serde(rename = "criticalMultiplier", default)]
    critical_multiplier: f32,
    #[serde(rename = "procChance", default)]
    proc_chance: f32,
    #[serde(rename = "fireRate", default)]
    fire_rate: f32,
    #[serde(default)]
    multishot: Option<f32>,
    #[serde(rename = "magazineSize", default)]
    magazine_size: Option<u32>,
    #[serde(rename = "reloadTime", default)]
    reload_time: Option<f32>,
    #[serde(default)]
    trigger: Option<String>,
    #[serde(default)]
    range: Option<f32>,
    #[serde(rename = "imageName", default)]
    image_name: Option<String>,
    #[serde(default)]
    attacks: Vec<AttackJson>,
}

fn polarity(name: &str) -> Option<Polarity> {
    Some(match name.to_ascii_lowercase().as_str() {
        "madurai" => Polarity::Madurai,
        "vazarin" => Polarity::Vazarin,
        "naramon" => Polarity::Naramon,
        "zenurik" => Polarity::Zenurik,
        "unairu" => Polarity::Unairu,
        "penjaga" => Polarity::Penjaga,
        "umbra" => Polarity::Umbra,
        "universal" | "aura" => Polarity::Universal,
        _ => return None,
    })
}

/// Strips the export's markup tags (such as `<DT_SENTIENT_COLOR>`) from a stat line.
fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Parses a plain `+30% Ability Strength` line; conditional or flat lines stay text only.
fn parse_effect(line: &str) -> Option<Effect> {
    let (number, rest) = line.split_once('%')?;
    if !number.starts_with(['+', '-']) || number.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    let value: f32 = number.parse().ok()?;
    let stat = match rest.strip_prefix(' ')? {
        "Ability Strength" => Stat::AbilityStrength,
        "Ability Duration" => Stat::AbilityDuration,
        "Ability Range" => Stat::AbilityRange,
        "Ability Efficiency" => Stat::AbilityEfficiency,
        "Health" => Stat::Health,
        "Shield Capacity" => Stat::Shield,
        "Armor" => Stat::Armor,
        "Energy Max" => Stat::Energy,
        "Sprint Speed" => Stat::SprintSpeed,
        "Casting Speed" => Stat::CastingSpeed,
        _ => return None,
    };
    Some(Effect {
        stat,
        value: value / 100.0,
    })
}

/// Splits one arcane stat string on the export's literal `\n`, strips markup and drops the
/// revive line repeated on max-rank cards.
fn arcane_lines(raw: &str) -> Vec<String> {
    raw.split("\\n")
        .map(strip_markup)
        .filter(|line| !line.is_empty() && line != "+1 Arcane Revive")
        .collect()
}

/// Reads a leading (possibly decimal or comma-grouped) number and returns it with the rest.
fn take_number(text: &str) -> Option<(f32, &str)> {
    let text = text.trim_start();
    let end = text
        .bytes()
        .position(|b| !(b.is_ascii_digit() || b == b'.' || b == b','))
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    let value: f32 = text[..end].replace(',', "").parse().ok()?;
    Some((value, &text[end..]))
}

/// Reads the signed number directly before a `%` sign.
fn number_before_percent(line: &str, percent: usize) -> Option<f32> {
    let bytes = line.as_bytes();
    let mut start = percent;
    while start > 0
        && (bytes[start - 1].is_ascii_digit()
            || bytes[start - 1] == b'.'
            || bytes[start - 1] == b',')
    {
        start -= 1;
    }
    if start == percent {
        return None;
    }
    if start > 0 && (bytes[start - 1] == b'+' || bytes[start - 1] == b'-') {
        start -= 1;
    }
    line[start..percent].replace(',', "").parse().ok()
}

/// The leading clause of an arcane whose text starts with a conditional word.
///
/// `While invisible, gain ...` -> `While invisible`; `On Kill:\n...` -> `On Kill`.
fn arcane_condition(lines: &[String]) -> Option<String> {
    const PREFIXES: [&str; 5] = ["While", "On", "When", "After", "Upon"];
    let first = lines.first()?.as_str();
    let conditional = PREFIXES.iter().any(|prefix| {
        first.strip_prefix(prefix).is_some_and(|rest| {
            rest.is_empty() || !rest.chars().next().is_some_and(char::is_alphanumeric)
        })
    });
    if !conditional {
        return None;
    }
    let mut end = first.len();
    for (index, ch) in first.char_indices() {
        if ch == ':' {
            end = index;
            break;
        }
        if ch == ','
            && !(index > 0
                && first.as_bytes()[index - 1].is_ascii_digit()
                && first
                    .as_bytes()
                    .get(index + 1)
                    .is_some_and(u8::is_ascii_digit))
        {
            end = index;
            break;
        }
    }
    let clause = first[..end].trim();
    (!clause.is_empty()).then(|| clause.to_string())
}

/// Stack count in `Stacks up to 250x`, `stacking up to 4x`, etc.; defaults to one stack.
fn stack_factor(line: &str) -> f32 {
    const PATTERNS: [&str; 3] = ["stacks up to ", "stacking up to ", "stack up to "];
    let lower = line.to_ascii_lowercase();
    for pattern in PATTERNS {
        let Some(position) = lower.find(pattern) else {
            continue;
        };
        let rest = lower[position + pattern.len()..].trim_start();
        let end = rest
            .bytes()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(rest.len());
        if end > 0
            && let Ok(value) = rest[..end].parse::<f32>()
            && value >= 1.0
        {
            return value;
        }
    }
    1.0
}

/// An ability stat named right after a percentage, e.g. `Ability Strength`.
fn ability_stat(text: &str) -> Option<(Stat, &str)> {
    const NAMES: [(&str, Stat); 6] = [
        ("Ability Strength", Stat::AbilityStrength),
        ("Ability Duration", Stat::AbilityDuration),
        ("Ability Range", Stat::AbilityRange),
        ("Ability Efficiency", Stat::AbilityEfficiency),
        ("Ability Casting Speed", Stat::CastingSpeed),
        ("Casting Speed", Stat::CastingSpeed),
    ];
    for (name, stat) in NAMES {
        if let Some(after) = text.strip_prefix(name)
            && !after
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            return Some((stat, after));
        }
    }
    None
}

/// A flat survivability stat named right after a `+N`, e.g. `Armor` in `+900 Armor`.
fn flat_stat(text: &str) -> Option<Stat> {
    let text = text.trim_start();
    let text = text
        .strip_prefix("Max ")
        .or_else(|| text.strip_prefix("Maximum "))
        .unwrap_or(text);
    const NAMES: [(&str, Stat); 5] = [
        ("Armor", Stat::Armor),
        ("Shield", Stat::Shield),
        ("Shields", Stat::Shield),
        ("Health", Stat::Health),
        ("Energy", Stat::Energy),
    ];
    for (name, stat) in NAMES {
        let Some(after) = text.strip_prefix(name) else {
            continue;
        };
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            continue;
        }
        if stat == Stat::Health && after.trim_start().to_ascii_lowercase().starts_with("regen") {
            continue;
        }
        return Some(stat);
    }
    None
}

/// Parses `Gain 6% Ability Strength for every 250 Max Health up to 72%` into
/// `(250, 0.06, 0.72)`.
fn parse_strength_per_health(line: &str) -> Option<(f32, f32, f32)> {
    let lower = line.to_ascii_lowercase();
    let (before, after) = lower.split_once("ability strength")?;
    let gain = before.rfind("gain ")?;
    let (step, rest) = take_number(&before[gain + 5..])?;
    if !rest.trim_start().starts_with('%') {
        return None;
    }
    let (_, rest) = after.split_once("for every ")?;
    let (per, rest) = take_number(rest)?;
    let (_, rest) = rest.split_once("max health up to ")?;
    let (cap, rest) = take_number(rest)?;
    if !rest.trim_start().starts_with('%') {
        return None;
    }
    Some((per, step / 100.0, cap / 100.0))
}

/// Percentage ability-stat effects on one line, already multiplied by its stack count.
fn percentage_effects(line: &str, multiplier: f32) -> Vec<Effect> {
    let mut out = Vec::new();
    for (percent, _) in line.match_indices('%') {
        let Some(value) = number_before_percent(line, percent) else {
            continue;
        };
        let rest = line[percent + 1..].trim_start();
        let Some((stat, after)) = ability_stat(rest) else {
            continue;
        };
        // Molt Efficiency ramps per second instead of stacking a stated count.
        if after.trim_start().to_ascii_lowercase().starts_with("per ") {
            continue;
        }
        out.push(Effect {
            stat,
            value: value / 100.0 * multiplier,
        });
    }
    out
}

/// Flat `+N Armor/Shield/Health/Energy` effects on one line, multiplied by its stack count.
///
/// Lines whose amount is per-something (`per active channeled ability`, `per Armor point`) are
/// skipped as not being a fixed flat amount.
fn flat_effects(line: &str, multiplier: f32) -> Vec<Effect> {
    let mut out = Vec::new();
    if line.to_ascii_lowercase().contains(" per ") {
        return out;
    }
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'+' {
            index += 1;
            continue;
        }
        let start = index + 1;
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_digit() || bytes[end] == b',' || bytes[end] == b'.')
        {
            end += 1;
        }
        let after = &line[end..];
        if end > start
            && !after.starts_with('%')
            && after.chars().next().is_some_and(char::is_whitespace)
            && let Ok(value) = line[start..end].replace(',', "").parse::<f32>()
            && let Some(stat) = flat_stat(after)
        {
            out.push(Effect {
                stat,
                value: value * multiplier,
            });
        }
        index = end.max(index + 1);
    }
    out
}

/// Parses one arcane rank's lines into its computed bonus, keeping only clearly stated values.
fn parse_arcane_bonus(lines: &[String]) -> ArcaneBonus {
    let condition = arcane_condition(lines);
    for line in lines {
        if let Some((per, step, cap)) = parse_strength_per_health(line) {
            return ArcaneBonus {
                effects: Vec::new(),
                strength_per_health: Some((per, step, cap)),
                condition,
            };
        }
    }
    let mut effects = Vec::new();
    for line in lines {
        let multiplier = stack_factor(line);
        effects.extend(percentage_effects(line, multiplier));
        effects.extend(flat_effects(line, multiplier));
    }
    ArcaneBonus {
        effects,
        strength_per_health: None,
        condition,
    }
}

/// WFCD mod `type`s that may go on a warframe or on a primary, secondary or melee weapon.
const WARFRAME_MOD_KINDS: [&str; 2] = ["Warframe Mod", "Peculiar Mod"];
const WEAPON_MOD_KINDS: [&str; 5] = [
    "Primary Mod",
    "Shotgun Mod",
    "Secondary Mod",
    "Melee Mod",
    "Stance Mod",
];

/// WFCD arcane `type`s kept: warframe arcanes and the ones for guns, melee, shotguns and bows.
const ARCANE_KINDS: [&str; 6] = [
    "Warframe Arcane",
    "Primary Arcane",
    "Secondary Arcane",
    "Melee Arcane",
    "Shotgun Arcane",
    "Bow Arcane",
];

/// Conclave-marked mods (`PvPMods` / `PvPAugmentCard`) that are also usable in PvE; every other
/// Conclave-marked card is Conclave-only and excluded. Exact `uniqueName`s from WFCD's Mods.json.
const PVE_PVP_MODS: [&str; 32] = [
    // Weapon mods dropped by Sentients / Lua in PvE (16).
    "/Lotus/Upgrades/Mods/PvPMods/Pistol/FasterMovementWhileAimingPistolMod",
    "/Lotus/Upgrades/Mods/PvPMods/Pistol/HigherAirAimFoVPistolMod",
    "/Lotus/Upgrades/Mods/PvPMods/Pistol/HolsterSpeedBonusMod",
    "/Lotus/Upgrades/Mods/PvPMods/Pistol/MoreAccuracyLessRecoilSlidingPistolMod",
    "/Lotus/Upgrades/Mods/PvPMods/Pistol/PassiveReloadMod",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/DaikyuMoreDamageOverDistanceMod",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/FasterMovementWhileAimingRifleMod",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/HigherAirAimFoVRifleMod",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/HolsterSpeedBonusMod",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/MoreAccuracyLessRecoilSlidingMod",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/PassiveReloadMod",
    "/Lotus/Upgrades/Mods/PvPMods/Shotgun/FasterMovementWhileAimingShotgunlMod",
    "/Lotus/Upgrades/Mods/PvPMods/Shotgun/HigherAirAimFoVShotgunMod",
    "/Lotus/Upgrades/Mods/PvPMods/Shotgun/HolsterSpeedBonusMod",
    "/Lotus/Upgrades/Mods/PvPMods/Shotgun/MoreAccuracyLessRecoilSlidingShotgunMod",
    "/Lotus/Upgrades/Mods/PvPMods/Shotgun/PassiveReloadMod",
    // Mesa's Waltz: Conclave augment also sold by Steel Meridian / Red Veil (1).
    "/Lotus/Powersuits/Cowgirl/GunFuPvPAugmentCard",
    // Warframe augments converted to PvE in Update 27.4 (Nightwave Cred Offerings) (8).
    "/Lotus/Powersuits/Brawler/BrawlerSummonPvPAugmentCard",
    "/Lotus/Powersuits/Ember/FireBlastPvPAugmentCard",
    "/Lotus/Powersuits/Excalibur/SlashDashPvPAugmentCard",
    "/Lotus/Powersuits/Harlequin/PrismPvPAugmentCard",
    "/Lotus/Powersuits/Jade/SelfBulletAttractorPvPAugmentCard",
    "/Lotus/Powersuits/Loki/DecoyPvPAugmentCard",
    "/Lotus/Powersuits/Ranger/RangerQuiverPvPAugmentCard",
    "/Lotus/Powersuits/Volt/ShieldPvPAugmentCard",
    // Weapon mods converted to PvE in Update 27.4 (Nightwave Cred Offerings) (7).
    "/Lotus/Upgrades/Mods/PvPMods/Pistol/MarelokMultishot",
    "/Lotus/Upgrades/Mods/PvPMods/Pistol/ViperUnlimitedAmmo",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/GrakataUnlimitedAmmo",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/MoreDamageonTripleTapRifleMod",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/RubicoLowZoom",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/SupraHigherAccuracyAiming",
    "/Lotus/Upgrades/Mods/PvPMods/Rifle/TetraFasterProjAiming",
];

/// Converts a WFCD damage object into the non-zero [`DamageType`] entries, in the order
/// [`DamageType::ALL`] lists them.
fn weapon_damage(damage: &DamageJson) -> Vec<(DamageType, f32)> {
    use DamageType::*;
    [
        (Impact, damage.impact),
        (Puncture, damage.puncture),
        (Slash, damage.slash),
        (Heat, damage.heat),
        (Cold, damage.cold),
        (Electricity, damage.electricity),
        (Toxin, damage.toxin),
        (Blast, damage.blast),
        (Radiation, damage.radiation),
        (Gas, damage.gas),
        (Magnetic, damage.magnetic),
        (Viral, damage.viral),
        (Corrosive, damage.corrosive),
        (Void, damage.void),
        (Tau, damage.tau),
        (True, damage.true_damage),
    ]
    .into_iter()
    .filter(|&(_, value)| value != 0.0)
    .collect()
}

fn parse_weapons(bytes: &[u8], category: Category, file: &str) -> Result<Vec<WeaponDef>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let weapon_json: Vec<WeaponJson> =
        serde_json::from_slice(bytes).with_context(|| format!("parsing {file}"))?;
    Ok(weapon_json
        .into_iter()
        .filter_map(|weapon| {
            let class = weapon.kind.as_deref().unwrap_or_default().to_string();
            // Zaw components are parts, not weapons; Operator amps (Sirocco) sit in Primary.json
            // but belong to the Operator.
            if class == "Zaw Component"
                || weapon.product_category.as_deref() == Some("OperatorAmps")
            {
                return None;
            }
            let multishot = weapon.multishot.unwrap_or(1.0);
            let attacks: Vec<Attack> = weapon
                .attacks
                .into_iter()
                .map(|attack| Attack {
                    name: attack.name,
                    damage: weapon_damage(&attack.damage),
                    crit_chance: attack.crit_chance / 100.0,
                    crit_mult: attack.crit_mult,
                    status_chance: attack.status_chance / 100.0,
                    fire_rate: attack.speed,
                    // WFCD's attacks carry no projectile/multishot field; only the weapon does.
                    multishot: 1.0,
                    charge_time: attack.charge_time,
                })
                .collect();
            let top_damage = weapon_damage(&weapon.damage);
            let base = if top_damage.is_empty() {
                // Some exports leave top-level damage empty but describe it in attacks[]; use the
                // first attack that has damage as the base. Drop only when neither has damage.
                let attack = attacks.iter().find(|attack| !attack.damage.is_empty())?;
                Attack {
                    name: String::new(),
                    damage: attack.damage.clone(),
                    crit_chance: attack.crit_chance,
                    crit_mult: attack.crit_mult,
                    status_chance: attack.status_chance,
                    fire_rate: attack.fire_rate,
                    multishot,
                    charge_time: attack.charge_time,
                }
            } else {
                Attack {
                    name: String::new(),
                    damage: top_damage,
                    crit_chance: weapon.critical_chance,
                    crit_mult: weapon.critical_multiplier,
                    status_chance: weapon.proc_chance,
                    fire_rate: weapon.fire_rate,
                    multishot,
                    charge_time: None,
                }
            };
            let stance_classes = if category == Category::Melee {
                STANCE_CLASSES
                    .iter()
                    .find(|(unique, _)| *unique == weapon.unique_name)
                    .map(|(_, families)| families.iter().map(|f| (*f).to_string()).collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Some(WeaponDef {
                unique: weapon.unique_name,
                name: weapon.name,
                category,
                class,
                stance_classes,
                polarities: weapon
                    .polarities
                    .iter()
                    .filter_map(|p| polarity(p))
                    .collect(),
                exilus: weapon.exilus_polarity.as_deref().and_then(polarity),
                stance: weapon.stance_polarity.as_deref().and_then(polarity),
                mastery: weapon.mastery_req,
                base,
                attacks,
                magazine: weapon.magazine_size,
                reload: weapon.reload_time,
                trigger: weapon.trigger.unwrap_or_default(),
                range: weapon.range,
                image: weapon.image_name,
            })
        })
        .collect())
}

pub fn parse(
    warframes: &[u8],
    mods: &[u8],
    arcanes: &[u8],
    primary: &[u8],
    secondary: &[u8],
    melee: &[u8],
) -> Result<BuildData> {
    Ok(parse_inner(warframes, mods, arcanes, primary, secondary, melee)?.0)
}

/// Parses every export file. The returned flag is `false` when an optional section (arcanes or a
/// weapon file) was missing or invalid, so the result is partial and must not be cached as
/// complete. Warframes and mods are required and still fail the whole parse.
fn parse_inner(
    warframes: &[u8],
    mods: &[u8],
    arcanes: &[u8],
    primary: &[u8],
    secondary: &[u8],
    melee: &[u8],
) -> Result<(BuildData, bool)> {
    let frame_json: Vec<FrameJson> =
        serde_json::from_slice(warframes).context("parsing Warframes.json")?;
    let mod_json: Vec<ModJson> = serde_json::from_slice(mods).context("parsing Mods.json")?;
    let mut complete = !arcanes.is_empty();
    let arcane_json: Vec<ArcaneJson> = if arcanes.is_empty() {
        Vec::new()
    } else {
        match serde_json::from_slice(arcanes) {
            Ok(parsed) => parsed,
            Err(error) => {
                // Arcanes are an optional download: a bad body leaves them empty instead of
                // failing the whole refresh.
                log::warn!("could not parse Arcanes.json: {error}");
                complete = false;
                Vec::new()
            }
        }
    };

    let frames: Vec<FrameDef> = frame_json
        .into_iter()
        .filter(|frame| {
            frame.kind.as_deref() == Some("Warframe")
                && frame.category.as_deref() == Some("Warframes")
                && frame.product_category.as_deref() == Some("Suits")
        })
        .map(|frame| FrameDef {
            unique: frame.unique_name,
            name: frame.name,
            health: frame.health,
            shield: frame.shield,
            armor: frame.armor,
            energy: frame.power,
            sprint: frame.sprint_speed,
            polarities: frame
                .polarities
                .iter()
                .filter_map(|p| polarity(p))
                .collect(),
            aura: frame.aura.as_ref().and_then(AuraField::polarity),
            exilus: frame.exilus_polarity.as_deref().and_then(polarity),
            abilities: frame
                .abilities
                .into_iter()
                .filter(|ability| !ability.name.is_empty())
                .map(|ability| ability.name)
                .collect(),
            image: frame.image_name,
        })
        .collect();

    let frame_names: HashSet<&str> = frames.iter().map(|frame| frame.name.as_str()).collect();

    let mods: Vec<ModDef> = mod_json
        .into_iter()
        .filter_map(|module| {
            let kind = module.kind.clone().unwrap_or_default();
            let warframe_family = WARFRAME_MOD_KINDS.contains(&kind.as_str());
            if !warframe_family && !WEAPON_MOD_KINDS.contains(&kind.as_str()) {
                // Companion, archwing, necramech, Parazon, Riven, Mod Set and other types.
                return None;
            }
            // Conclave-only cards (their uniqueName marks them) cannot go in a normal build; the
            // explicit list of Conclave-marked cards that also work in PvE stays.
            let pvp_marked = module.unique_name.contains("PvPMods")
                || module.unique_name.contains("PvPAugmentCard");
            if pvp_marked && !PVE_PVP_MODS.contains(&module.unique_name.as_str()) {
                return None;
            }
            let compat_name = module.compat_name.clone().unwrap_or_default();
            let compat = compat_name.as_str();
            let aura = compat == "AURA";
            let only_for = if warframe_family {
                match compat {
                    "WARFRAME" | "AURA" => None,
                    name if frame_names.contains(name) => Some(name.to_string()),
                    // The odd mis-typed companion precept/Parazon card sharing the Warframe
                    // Mod type is not for any warframe.
                    _ => return None,
                }
            } else {
                None
            };
            let max_rank = module.fusion_limit;
            let ranks = match module.level_stats {
                Some(levels) if !levels.is_empty() => levels
                    .into_iter()
                    .map(|level| {
                        let mut rank = Rank::default();
                        for raw in level.stats {
                            let text = strip_markup(&raw);
                            if let Some(effect) = parse_effect(&text) {
                                rank.effects.push(effect);
                            }
                            rank.text.push(text);
                        }
                        rank
                    })
                    .collect(),
                _ => vec![Rank::default(); max_rank as usize + 1],
            };
            Some(ModDef {
                unique: module.unique_name,
                name: module.name,
                polarity: module.polarity.as_deref().and_then(polarity),
                base_drain: module.base_drain,
                max_rank,
                rarity: module.rarity.unwrap_or_default(),
                aura,
                exilus: module.is_utility.unwrap_or(false),
                only_for,
                set: module.mod_set,
                kind,
                compat: compat_name.clone(),
                ranks,
                image: module.image_name,
            })
        })
        .collect();

    let arcanes: Vec<ArcaneDef> = arcane_json
        .into_iter()
        .filter_map(|arcane| {
            let kind = arcane.kind.clone().unwrap_or_default();
            if !ARCANE_KINDS.contains(&kind.as_str()) {
                return None;
            }
            // Only warframe arcanes have computed bonuses; weapon arcanes keep their text.
            let warframe = kind == "Warframe Arcane";
            let max_rank = arcane.level_stats.len().saturating_sub(1) as u8;
            let ranks = if arcane.level_stats.is_empty() {
                vec![ArcaneRank::default()]
            } else {
                arcane
                    .level_stats
                    .into_iter()
                    .map(|level| {
                        let mut text = Vec::new();
                        for raw in &level.stats {
                            text.extend(arcane_lines(raw));
                        }
                        let bonus = if warframe {
                            parse_arcane_bonus(&text)
                        } else {
                            ArcaneBonus::default()
                        };
                        ArcaneRank { bonus, text }
                    })
                    .collect()
            };
            Some(ArcaneDef {
                unique: arcane.unique_name,
                name: arcane.name,
                rarity: arcane.rarity.unwrap_or_default(),
                kind,
                max_rank,
                ranks,
                image: arcane.image_name,
            })
        })
        .collect();
    if arcanes.is_empty() {
        log::warn!("Arcanes.json yielded no arcanes; refresh is partial");
        complete = false;
    }

    let mut weapons = Vec::new();
    extend_weapon_file(
        &mut weapons,
        primary,
        Category::Primary,
        "Primary.json",
        &mut complete,
    );
    extend_weapon_file(
        &mut weapons,
        secondary,
        Category::Secondary,
        "Secondary.json",
        &mut complete,
    );
    extend_weapon_file(
        &mut weapons,
        melee,
        Category::Melee,
        "Melee.json",
        &mut complete,
    );

    Ok((
        BuildData {
            frames,
            mods,
            arcanes,
            weapons,
        },
        complete,
    ))
}

/// Adds one weapon file's weapons; a missing or invalid file leaves its category empty and marks
/// the result partial instead of failing the whole parse.
fn extend_weapon_file(
    weapons: &mut Vec<WeaponDef>,
    bytes: &[u8],
    category: Category,
    file: &str,
    complete: &mut bool,
) {
    if bytes.is_empty() {
        *complete = false;
        return;
    }
    match parse_weapons(bytes, category, file) {
        Ok(parsed) => {
            if parsed.is_empty() {
                log::warn!("{file} yielded no weapons; refresh is partial");
                *complete = false;
            }
            weapons.extend(parsed);
        }
        Err(error) => {
            log::warn!("could not parse {file}: {error}");
            *complete = false;
        }
    }
}

/// Reads only the cached [`BuildData`]; no network.
pub fn load(dir: &Path) -> Option<BuildData> {
    let path = dir.join("catalog").join(FILE);
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// Returns the cached data when younger than a week, else downloads all exports and rewrites the
/// cache atomically. A failed download falls back to the stale cache when there is one. A partial
/// download (a missing or invalid optional file) is served for this session but not written to
/// the cache, so the stale or absent cache keeps the next open retrying the refresh.
pub fn refresh(dir: &Path) -> Result<BuildData> {
    let path = dir.join("catalog").join(FILE);
    let fresh = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && let Some(data) = load(dir) {
        return Ok(data);
    }
    match download() {
        Ok((data, true)) => {
            if let Err(error) = write_cache(&path, &data) {
                log::warn!("could not write build data cache: {error}");
            }
            Ok(data)
        }
        Ok((mut data, false)) => {
            // Keep the sections that failed from the previous cache on disk (current format) for
            // this session; the cache is not rewritten, so the next open retries the refresh.
            if let Some(previous) = load(dir) {
                fill_partial_sections(&mut data, &previous);
            }
            log::warn!(
                "build data download was incomplete; not updating the cache and keeping previous \
                 sections when available"
            );
            Ok(data)
        }
        Err(error) => load(dir).ok_or(error),
    }
}

/// Replaces empty sections of a partial refresh with the previous cache's copy, preserving the
/// primary/secondary/melee order in `weapons`.
fn fill_partial_sections(data: &mut BuildData, previous: &BuildData) {
    if data.arcanes.is_empty() {
        data.arcanes = previous.arcanes.clone();
    }
    let mut weapons = Vec::new();
    for category in [Category::Primary, Category::Secondary, Category::Melee] {
        let mut section: Vec<WeaponDef> = data
            .weapons
            .iter()
            .filter(|weapon| weapon.category == category)
            .cloned()
            .collect();
        if section.is_empty() {
            section = previous
                .weapons
                .iter()
                .filter(|weapon| weapon.category == category)
                .cloned()
                .collect();
        }
        weapons.extend(section);
    }
    data.weapons = weapons;
}

/// Downloads all six export files concurrently so the whole refresh is bounded by one 60 s
/// timeout instead of six in sequence. Required files are joined first: if one fails we return
/// without joining the optional threads (their handles are detached and still bounded by their own
/// request timeout).
fn download() -> Result<(BuildData, bool)> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("voidlens/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?;
    const FILES: [(&str, &str); 6] = [
        ("Warframes.json", FRAMES_URL),
        ("Mods.json", MODS_URL),
        ("Arcanes.json", ARCANES_URL),
        ("Primary.json", PRIMARY_URL),
        ("Secondary.json", SECONDARY_URL),
        ("Melee.json", MELEE_URL),
    ];
    let handles: Vec<_> = FILES
        .iter()
        .map(|(_, url)| {
            let client = client.clone();
            let url = *url;
            std::thread::spawn(move || -> Result<Vec<u8>> {
                let response = client.get(url).send()?.error_for_status()?;
                Ok(response.bytes()?.to_vec())
            })
        })
        .collect();
    let mut handles = handles.into_iter();
    let join = |handle: std::thread::JoinHandle<Result<Vec<u8>>>| -> Result<Vec<u8>> {
        handle
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("download thread panicked")))
    };
    let warframes = join(handles.next().unwrap()).context("downloading Warframes.json")?;
    let mods = join(handles.next().unwrap()).context("downloading Mods.json")?;
    let mut complete = true;
    let arcanes = optional_download("Arcanes.json", join(handles.next().unwrap()), &mut complete);
    let primary = optional_download("Primary.json", join(handles.next().unwrap()), &mut complete);
    let secondary = optional_download(
        "Secondary.json",
        join(handles.next().unwrap()),
        &mut complete,
    );
    let melee = optional_download("Melee.json", join(handles.next().unwrap()), &mut complete);
    let (data, parsed_complete) =
        parse_inner(&warframes, &mods, &arcanes, &primary, &secondary, &melee)?;
    // Warframes and mods are required: an empty answer (`[]`) must not replace a good cache, so
    // it fails like a failed download and `refresh` falls back to the cache on disk.
    if data.frames.is_empty() || data.mods.is_empty() {
        anyhow::bail!("Warframes.json or Mods.json yielded nothing");
    }
    Ok((data, complete && parsed_complete))
}

/// A failed optional download leaves its section empty and marks the refresh partial.
fn optional_download(file: &str, result: Result<Vec<u8>>, complete: &mut bool) -> Vec<u8> {
    match result {
        Ok(bytes) => bytes,
        Err(error) => {
            log::warn!("could not download {file}: {error}");
            *complete = false;
            Vec::new()
        }
    }
}

fn write_cache(path: &Path, data: &BuildData) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(data)?)?;
    fs::rename(temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAMES: &str = r#"[
        {
            "uniqueName": "/Lotus/Powersuits/Volt/VoltPrime",
            "name": "Fixtur Prime",
            "type": "Warframe",
            "category": "Warframes",
            "productCategory": "Suits",
            "health": 300, "shield": 500, "armor": 100, "power": 200, "sprintSpeed": 1.0,
            "polarities": ["madurai", "vazarin", "aura"],
            "aura": "naramon",
            "exilusPolarity": "zenurik",
            "abilities": [{"name": "Shock"}, {"name": "Speed"}]
        },
        {
            "uniqueName": "/Lotus/Powersuits/Necra/Mech",
            "name": "Not A Frame",
            "type": "Necramech",
            "category": "Warframes",
            "productCategory": "MechSuits",
            "health": 100, "shield": 0, "armor": 0, "power": 0, "sprintSpeed": 1.0,
            "polarities": ["madurai"], "aura": null, "abilities": []
        }
    ]"#;

    const MODS: &str = r#"[
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod",
            "name": "Streamline",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "naramon",
            "baseDrain": 4, "fusionLimit": 5, "rarity": "Rare",
            "levelStats": [
                {"stats": ["+5% Ability Efficiency"]},
                {"stats": ["+10% Ability Efficiency"]},
                {"stats": ["+15% Ability Efficiency"]},
                {"stats": ["+20% Ability Efficiency"]},
                {"stats": ["+25% Ability Efficiency"]},
                {"stats": ["+30% Ability Efficiency"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/AvatarAbilityDurationAndRangeMod",
            "name": "Narrow Minded",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "vazarin",
            "baseDrain": 6, "fusionLimit": 10, "rarity": "Rare",
            "levelStats": [
                {"stats": ["+9% Ability Duration", "-6% Ability Range"]},
                {"stats": ["+18% Ability Duration", "-12% Ability Range"]},
                {"stats": ["+27% Ability Duration", "-18% Ability Range"]},
                {"stats": ["+36% Ability Duration", "-24% Ability Range"]},
                {"stats": ["+45% Ability Duration", "-30% Ability Range"]},
                {"stats": ["+54% Ability Duration", "-36% Ability Range"]},
                {"stats": ["+63% Ability Duration", "-42% Ability Range"]},
                {"stats": ["+72% Ability Duration", "-48% Ability Range"]},
                {"stats": ["+81% Ability Duration", "-54% Ability Range"]},
                {"stats": ["+90% Ability Duration", "-60% Ability Range"]},
                {"stats": ["+99% Ability Duration", "-66% Ability Range"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Aura/AntiInfestedAura",
            "name": "Fixture Aura",
            "type": "Warframe Mod",
            "compatName": "AURA",
            "polarity": "naramon",
            "baseDrain": -4, "fusionLimit": 0, "rarity": "Uncommon",
            "levelStats": [{"stats": ["+15% Toxin Resistance"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/AvatarKnockdownRecoveryMod",
            "name": "Handspring",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "naramon",
            "baseDrain": 6, "fusionLimit": 0, "isUtility": true, "rarity": "Rare",
            "levelStats": [{"stats": ["+160% Faster Knockdown Recovery"]}]
        },
        {
            "uniqueName": "/Lotus/Powersuits/Volt/SpeedAugmentCard",
            "name": "Fixture Augment",
            "type": "Warframe Mod",
            "compatName": "Fixtur Prime",
            "polarity": "vazarin",
            "baseDrain": 6, "fusionLimit": 0, "rarity": "Rare",
            "levelStats": [{"stats": ["Hold to cast: grants 20% Ability Strength"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Sets/Umbra/UmbraVitalityMod",
            "name": "Fixture Vitality",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "umbra",
            "baseDrain": 6, "fusionLimit": 1, "rarity": "Legendary",
            "modSet": "/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod",
            "levelStats": [
                {"stats": ["+9% Health", "+1% <DT_SENTIENT_COLOR>Tau Resistance"]},
                {"stats": ["+100% Health", "+11% <DT_SENTIENT_COLOR>Tau Resistance", "On Low Health:\\n+30% Ability Strength"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/PvPMods/Warframe/MoreBulletJumpLessHealthMod",
            "name": "PvP Fixture",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "naramon",
            "baseDrain": 0, "fusionLimit": 0, "rarity": "Rare",
            "levelStats": [{"stats": ["+10% Sprint Speed"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod",
            "name": "Umbrasetmod",
            "type": "Mod Set Mod",
            "compatName": null,
            "levelStats": []
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod",
            "name": "Serration",
            "type": "Primary Mod",
            "compatName": "Rifle",
            "polarity": "madurai",
            "baseDrain": 4, "fusionLimit": 10, "rarity": "Uncommon",
            "levelStats": [{"stats": ["+165% Damage"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Shotgun/WeaponDamageAmountMod",
            "name": "Point Blank",
            "type": "Shotgun Mod",
            "compatName": "Shotgun",
            "polarity": "madurai",
            "baseDrain": 4, "fusionLimit": 5, "rarity": "Uncommon",
            "levelStats": [{"stats": ["+90% Damage"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Pistol/WeaponDamageAmountMod",
            "name": "Hornet Strike",
            "type": "Secondary Mod",
            "compatName": "Pistol",
            "polarity": "madurai",
            "baseDrain": 4, "fusionLimit": 10, "rarity": "Uncommon",
            "levelStats": [{"stats": ["+220% Damage"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Melee/WeaponMeleeDamageMod",
            "name": "Pressure Point",
            "type": "Melee Mod",
            "compatName": "Melee",
            "polarity": "madurai",
            "baseDrain": 4, "fusionLimit": 5, "rarity": "Common",
            "levelStats": [{"stats": ["+120% Melee Damage"]}]
        },
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Melee/MeleeTrees/KatanaCmbThreeMeleeTree",
            "name": "Blind Justice",
            "type": "Stance Mod",
            "compatName": "Nikanas",
            "polarity": "madurai",
            "baseDrain": -2, "fusionLimit": 3, "rarity": "Uncommon",
            "levelStats": [{"stats": ["+10% Combo Efficiency"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Peculiars/FlowerPowerMod",
            "name": "Peculiar Bloom",
            "type": "Peculiar Mod",
            "compatName": "WARFRAME",
            "polarity": "naramon",
            "baseDrain": 2, "fusionLimit": 4, "rarity": "Rare",
            "levelStats": [{"stats": ["Enemies grow flowers when hit"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/PvPMods/Melee/DaggerMeleeAutoTargetBonus",
            "name": "PvP Weapon Fixture",
            "type": "Melee Mod",
            "compatName": "Daggers",
            "polarity": "madurai",
            "baseDrain": 4, "fusionLimit": 3, "rarity": "Rare",
            "levelStats": [{"stats": ["Lock onto targets"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Randomized/LotusModularPistolRandomModRare",
            "name": "Riven Fixture",
            "type": "Pistol Riven Mod",
            "compatName": "Pistol",
            "polarity": "madurai",
            "baseDrain": 4, "fusionLimit": 8, "rarity": "Rare",
            "levelStats": [{"stats": ["+100% Damage"]}]
        },
        {
            "uniqueName": "/Lotus/Types/Sentinels/SentinelPrecepts/GhostAugmentCard",
            "name": "Companion Fixture",
            "type": "Companion Mod",
            "compatName": "Shade",
            "polarity": "naramon",
            "baseDrain": 2, "fusionLimit": 3, "rarity": "Rare",
            "levelStats": [{"stats": ["Go invisible"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/MisTypedCompanionMod",
            "name": "Mis-typed Companion Fixture",
            "type": "Warframe Mod",
            "compatName": "Shade",
            "polarity": "naramon",
            "baseDrain": 2, "fusionLimit": 3, "rarity": "Rare",
            "levelStats": [{"stats": ["Not for a warframe"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/PvPMods/Rifle/PassiveReloadMod",
            "name": "Tactical Reload",
            "type": "Primary Mod",
            "compatName": "Assault Rifle",
            "polarity": "naramon",
            "baseDrain": 2, "fusionLimit": 3, "rarity": "Rare",
            "levelStats": [{"stats": ["+20% Magazine Reloaded/s when Holstered"]}],
            "drops": [
                {"location": "Battalyst", "type": "Tactical Reload"},
                {"location": "Conclave, Whirlwind", "type": "Tactical Reload"}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/PvPMods/Rifle/MoreDamageonTripleTapRifleMod",
            "name": "Double Tap",
            "type": "Primary Mod",
            "compatName": "Latron",
            "polarity": "madurai",
            "baseDrain": 2, "fusionLimit": 5, "rarity": "Rare",
            "levelStats": [{"stats": ["On Hit: +20% Bonus Damage on next Hit for 2s"]}],
            "drops": [{"location": "Conclave, Tempest", "type": "Double Tap"}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Melee/WeaponHeavyBladeStanceMod",
            "name": "Cleaving Whirlwind",
            "type": "Stance Mod",
            "compatName": "Heavy Blade",
            "polarity": "vazarin",
            "baseDrain": -2, "fusionLimit": 3, "rarity": "Rare",
            "levelStats": [{"stats": ["+10% Combo Efficiency"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Melee/WeaponDualSwordStanceMod",
            "name": "Swirling Tiger",
            "type": "Stance Mod",
            "compatName": "Dual Swords",
            "polarity": "naramon",
            "baseDrain": -2, "fusionLimit": 3, "rarity": "Uncommon",
            "levelStats": [{"stats": ["+10% Combo Efficiency"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/Mods/Melee/WeaponMeleeStealthLethalMod",
            "name": "Covert Lethality",
            "type": "Melee Mod",
            "compatName": "Daggers",
            "polarity": "vazarin",
            "baseDrain": 4, "fusionLimit": 3, "rarity": "Rare",
            "levelStats": [{"stats": ["+16 Initial Combo"]}]
        }
    ]"#;

    const ARCANES: &str = r#"[
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Utility/AbilityStrengthAndCritDamageWhenInvisible",
            "name": "Arcane Crepuscular",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionDQ.png",
            "levelStats": [
                {"stats": ["While invisible, gain +5% Ability Strength and +1x Final Critical Damage."]},
                {"stats": ["While invisible, gain +10% Ability Strength and +1x Final Critical Damage."]},
                {"stats": ["While invisible, gain +15% Ability Strength and +2x Final Critical Damage."]},
                {"stats": ["While invisible, gain +20% Ability Strength and +2x Final Critical Damage."]},
                {"stats": ["While invisible, gain +25% Ability Strength and +2x Final Critical Damage."]},
                {"stats": ["While invisible, gain +30% Ability Strength and +3x Final Critical Damage.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthForMaxHealth",
            "name": "Arcane Bellicose",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionDI.png",
            "levelStats": [
                {"stats": ["Gain 1% Ability Strength for every 250 Max Health up to 12%."]},
                {"stats": ["Gain 2% Ability Strength for every 250 Max Health up to 24%."]},
                {"stats": ["Gain 3% Ability Strength for every 250 Max Health up to 36%."]},
                {"stats": ["Gain 4% Ability Strength for every 250 Max Health up to 48%."]},
                {"stats": ["Gain 5% Ability Strength for every 250 Max Health up to 60%."]},
                {"stats": ["Gain 6% Ability Strength for every 250 Max Health up to 72%.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/PowerStrengthOnKill",
            "name": "Molt Augmented",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionBX.png",
            "levelStats": [
                {"stats": ["On Kill:\\n+0.04% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.08% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.12% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.16% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.20% Ability Strength. Stacks up to 250x."]},
                {"stats": ["On Kill:\\n+0.24% Ability Strength. Stacks up to 250x.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthOnCast",
            "name": "Arcane Power Ramp",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "imageName": "ArcaneProjectionCR.png",
            "levelStats": [
                {"stats": ["On Ability Cast: Next Ability cast gains +2% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +3% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +4% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +5% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +7% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively."]},
                {"stats": ["On Ability Cast: Next Ability cast gains +9% Ability Strength, stacking up to 4x. Resets when the same ability is recast consecutively.", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Defensive/ArmourOnDamage",
            "name": "Arcane Guardian",
            "type": "Warframe Arcane",
            "rarity": "Uncommon",
            "levelStats": [
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +150 Armor for 20s"]},
                {"stats": ["On Damaged:\\n15% chance for +900 Armor for 20s\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/GolemArcaneArmorOnFinisher",
            "name": "Arcane Ultimatum",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+200 Armor for 45s"]},
                {"stats": ["On Finisher Kill:\\n+1,200 Armor for 45s\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnShieldUptimePowerDuration",
            "name": "Molt Efficiency",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 1% Ability Duration per second, up to a maximum of 6%   "]},
                {"stats": ["While Shields are Active: Gain 6% Ability Duration per second, up to a maximum of 36%   ", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnOperatorAbilityPowerStrength",
            "name": "Molt Vigor",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n15% Ability Strength on next Warframe Ability Cast"]},
                {"stats": ["On Operator Ability:\\n45% Ability Strength on next Warframe Ability Cast\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxEnergyForArmor",
            "name": "Arcane Battery",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.05 maximum Energy per Armor point, up to 1000 Energy."]},
                {"stats": ["Gain 0.30 maximum Energy per Armor point, up to 1000 Energy.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxHealthOnPickup",
            "name": "Arcane Blessing",
            "type": "Warframe Arcane",
            "rarity": "Rare",
            "levelStats": [
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x."]},
                {"stats": ["On Health Pickup:\\n+24 Max Health. Stacks up to 50x.\\n+1 Arcane Revive", "+1 Arcane Revive"]}
            ]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/OperatorAmpStrength",
            "name": "Operator Fixture",
            "type": "Operator Arcane",
            "rarity": "Rare",
            "levelStats": [{"stats": ["+30% Ability Strength"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Zariman/PrimaryOnAbilityReloadSpeed",
            "name": "Fractalized Reset",
            "type": "Primary Arcane",
            "rarity": "Rare",
            "levelStats": [{"stats": ["On Ability Cast:\\n+40% Reload Speed for 5s"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/SecondaryHeatStatusDamage",
            "name": "Cascadia Flare",
            "type": "Secondary Arcane",
            "rarity": "Rare",
            "levelStats": [{"stats": ["On Heat Status Effect: +60% Damage for 6s"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/MeleePressurePointOnKil",
            "name": "Melee Influence",
            "type": "Melee Arcane",
            "rarity": "Rare",
            "levelStats": [{"stats": ["On Melee Hit: spread Elemental Damage"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/ShotgunDamageOnClose",
            "name": "Shotgun Vendetta",
            "type": "Shotgun Arcane",
            "rarity": "Rare",
            "levelStats": [{"stats": ["On Close Kill: +30% Damage for 10s"]}]
        },
        {
            "uniqueName": "/Lotus/Upgrades/CosmeticEnhancers/Offensive/BowDamageOnHeadshot",
            "name": "Longbow Sharpshot",
            "type": "Bow Arcane",
            "rarity": "Rare",
            "levelStats": [{"stats": ["On Headshot: +300% Damage for 3s"]}]
        }
    ]"#;

    const PRIMARY: &str = r#"[
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Rifle/BratonPrime",
            "name": "Braton Prime",
            "type": "Rifle",
            "category": "Primary",
            "productCategory": "LongGuns",
            "polarities": ["madurai", "naramon"],
            "exilusPolarity": "naramon",
            "masteryReq": 8,
            "criticalChance": 0.12,
            "criticalMultiplier": 2,
            "procChance": 0.26,
            "fireRate": 9.583334,
            "multishot": 1,
            "magazineSize": 75,
            "reloadTime": 2.15,
            "trigger": "Auto",
            "imageName": "BratonPrime.png",
            "damage": {
                "total": 35, "impact": 1.75, "puncture": 12.25, "slash": 21,
                "heat": 0, "cold": 0, "electricity": 0, "toxin": 0,
                "blast": 0, "radiation": 0, "gas": 0, "magnetic": 0,
                "viral": 0, "corrosive": 0, "void": 0, "tau": 0,
                "cinematic": 0, "true": 0
            },
            "attacks": [
                {
                    "name": "Normal Attack", "speed": 9.58,
                    "crit_chance": 12, "crit_mult": 2, "status_chance": 26,
                    "damage": {"impact": 1.75, "puncture": 12.25, "slash": 21}
                },
                {
                    "name": "Incarnon Form", "speed": 5.67,
                    "crit_chance": 30, "crit_mult": 3, "status_chance": 30,
                    "damage": {"impact": 28, "slash": 39.2, "puncture": 2.8}
                }
            ]
        },
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Shotgun/QuadShotgun",
            "name": "Hek",
            "type": "Shotgun",
            "category": "Primary",
            "productCategory": "LongGuns",
            "exilusPolarity": "naramon",
            "masteryReq": 4,
            "criticalChance": 0.1,
            "criticalMultiplier": 2,
            "procChance": 0.10714287,
            "fireRate": 2.1666667,
            "multishot": 7,
            "magazineSize": 4,
            "reloadTime": 2,
            "trigger": "Semi",
            "imageName": "Hek.png",
            "damage": {
                "total": 75, "impact": 11.25, "puncture": 48.75, "slash": 15,
                "heat": 0, "cold": 0, "electricity": 0, "toxin": 0,
                "blast": 0, "radiation": 0, "gas": 0, "magnetic": 0,
                "viral": 0, "corrosive": 0, "void": 0, "tau": 0,
                "true": 0
            },
            "attacks": [
                {
                    "name": "Normal Attack", "speed": 2.17,
                    "crit_chance": 10, "crit_mult": 2, "status_chance": 10.7,
                    "damage": {"impact": 11.25, "slash": 15, "puncture": 48.75}
                }
            ]
        },
        {
            "uniqueName": "/Lotus/Weapons/Operator/Pistols/DrifterPistol/DrifterPistolPlayerWeapon",
            "name": "Sirocco",
            "type": "Pistol",
            "category": "Primary",
            "productCategory": "OperatorAmps",
            "masteryReq": 0,
            "damage": {"total": 2000, "void": 2000},
            "attacks": []
        },
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Bow/AttacksOnlyFixture",
            "name": "Attacks Only Fixture",
            "type": "Bow",
            "category": "Primary",
            "productCategory": "LongGuns",
            "masteryReq": 0,
            "damage": {"total": 0, "impact": 0},
            "attacks": [
                {
                    "name": "Charged Shot", "speed": 1.0,
                    "crit_chance": 20, "crit_mult": 2.5, "status_chance": 30,
                    "charge_time": 0.5,
                    "damage": {"heat": 100}
                }
            ]
        },
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Bow/NoDamageFixture",
            "name": "No Damage Fixture",
            "type": "Bow",
            "category": "Primary",
            "productCategory": "LongGuns",
            "masteryReq": 0,
            "damage": {"total": 0},
            "attacks": [{"name": "Empty", "damage": {}}]
        }
    ]"#;

    const SECONDARY: &str = r#"[
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Pistols/PrimeLex/PrimeLex",
            "name": "Lex Prime",
            "type": "Pistol",
            "category": "Secondary",
            "productCategory": "Pistols",
            "polarities": ["madurai"],
            "exilusPolarity": "naramon",
            "masteryReq": 8,
            "criticalChance": 0.25,
            "criticalMultiplier": 2,
            "procChance": 0.25,
            "fireRate": 2.0833335,
            "multishot": 1,
            "magazineSize": 8,
            "reloadTime": 2.3499999,
            "trigger": "Semi",
            "imageName": "LexPrime.png",
            "damage": {
                "total": 180, "impact": 18, "puncture": 144, "slash": 18,
                "heat": 0, "cold": 0, "electricity": 0, "toxin": 0,
                "blast": 0, "radiation": 0, "gas": 0, "magnetic": 0,
                "viral": 0, "corrosive": 0, "void": 0, "tau": 0,
                "true": 0
            },
            "attacks": [
                {
                    "name": "Normal Attack", "speed": 2.08,
                    "crit_chance": 25, "crit_mult": 2, "status_chance": 25,
                    "damage": {"impact": 18, "slash": 18, "puncture": 144}
                },
                {
                    "name": "Incarnon Form", "speed": 0.67,
                    "crit_chance": 35, "crit_mult": 3, "status_chance": 44,
                    "damage": {"impact": 400, "radiation": 800}
                }
            ]
        }
    ]"#;

    const MELEE: &str = r#"[
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Melee/Swords/PrimeKatana/PrimeNikana",
            "name": "Nikana Prime",
            "type": "Melee",
            "category": "Melee",
            "productCategory": "Melee",
            "polarities": ["madurai", "vazarin"],
            "stancePolarity": "madurai",
            "masteryReq": 12,
            "criticalChance": 0.28,
            "criticalMultiplier": 2.4,
            "procChance": 0.28,
            "fireRate": 1.0833334,
            "range": 2.5,
            "imageName": "NikanaPrime.png",
            "damage": {
                "total": 198, "impact": 9.9, "puncture": 9.9, "slash": 178.2,
                "heat": 0, "cold": 0, "electricity": 0, "toxin": 0,
                "blast": 0, "radiation": 0, "gas": 0, "magnetic": 0,
                "viral": 0, "corrosive": 0, "void": 0, "tau": 0,
                "true": 0
            },
            "attacks": [
                {
                    "name": "Normal Attack", "speed": 1.08,
                    "crit_chance": 28, "crit_mult": 2.4, "status_chance": 28,
                    "damage": {"impact": 9.9, "slash": 178.2, "puncture": 9.9}
                },
                {
                    "name": "Slam Attack", "speed": 1.08,
                    "crit_chance": 28, "crit_mult": 2.4, "status_chance": 10,
                    "damage": {"impact": 396}
                }
            ]
        },
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Melee/Glaives/PrimeGlaive/PrimeGlaiveWeapon",
            "name": "Glaive Prime",
            "type": "Melee",
            "category": "Melee",
            "productCategory": "Melee",
            "polarities": ["madurai", "naramon"],
            "stancePolarity": "naramon",
            "masteryReq": 10,
            "criticalChance": 0.22,
            "criticalMultiplier": 2,
            "procChance": 0.3,
            "fireRate": 1.25,
            "range": 1.25,
            "imageName": "GlaivePrime.png",
            "damage": {
                "total": 164, "impact": 24.6, "puncture": 24.6, "slash": 114.8,
                "true": 0, "heat": 0
            },
            "attacks": [
                {
                    "name": "Charged Throw", "speed": 0.833,
                    "crit_chance": 26, "crit_mult": 2.4, "status_chance": 34,
                    "charge_time": 1.2,
                    "damage": {"impact": 54, "slash": 252, "puncture": 54}
                }
            ]
        },
        {
            "uniqueName": "/Lotus/Weapons/Ostron/Melee/ModularMelee01/Tip/TipOne",
            "name": "Balla Zaw Component",
            "type": "Zaw Component",
            "category": "Melee",
            "productCategory": "Pistols",
            "masteryReq": 0,
            "damage": {"total": 0, "impact": 0},
            "attacks": []
        },
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Melee/Swords/DarkSword/DarkSwordDaggerHybridWeapon",
            "name": "Dark Split-Sword",
            "type": "Melee",
            "category": "Melee",
            "productCategory": "Melee",
            "stancePolarity": "madurai",
            "masteryReq": 10,
            "criticalChance": 0.1,
            "criticalMultiplier": 2,
            "procChance": 0.1,
            "fireRate": 0.916,
            "range": 2.2,
            "damage": {"total": 210, "impact": 42, "puncture": 42, "slash": 126},
            "attacks": []
        },
        {
            "uniqueName": "/Lotus/Weapons/Tenno/Melee/UnknownBladeFixture",
            "name": "Unknown Blade Fixture",
            "type": "Melee",
            "category": "Melee",
            "productCategory": "Melee",
            "masteryReq": 0,
            "criticalChance": 0.1,
            "criticalMultiplier": 2,
            "procChance": 0.1,
            "fireRate": 1.0,
            "damage": {"total": 100, "slash": 100},
            "attacks": []
        }
    ]"#;

    #[::core::prelude::v1::test]
    fn fixture_parses_frames_and_mods() {
        let data = parse(FRAMES.as_bytes(), MODS.as_bytes(), b"", b"", b"", b"").unwrap();

        assert_eq!(data.frames.len(), 1);
        let frame = data.frame("/Lotus/Powersuits/Volt/VoltPrime").unwrap();
        assert_eq!(frame.name, "Fixtur Prime");
        assert_eq!(frame.health, 300.0);
        assert_eq!(frame.shield, 500.0);
        assert_eq!(frame.armor, 100.0);
        assert_eq!(frame.energy, 200.0);
        assert_eq!(frame.sprint, 1.0);
        assert_eq!(
            frame.polarities,
            vec![Polarity::Madurai, Polarity::Vazarin, Polarity::Universal]
        );
        assert_eq!(frame.aura, Some(Polarity::Naramon));
        assert_eq!(frame.exilus, Some(Polarity::Zenurik));
        assert_eq!(frame.abilities, vec!["Shock", "Speed"]);
        assert!(data.frame("/Lotus/Powersuits/Necra/Mech").is_none());

        assert_eq!(data.mods.len(), 17);
        assert!(
            data.module("/Lotus/Upgrades/Mods/PvPMods/Warframe/MoreBulletJumpLessHealthMod")
                .is_none()
        );
        assert!(
            data.module("/Lotus/Upgrades/Mods/PvPMods/Melee/DaggerMeleeAutoTargetBonus")
                .is_none()
        );
        // Conclave-marked mods with a PvE source or converted in Update 27.4 stay.
        let tactical_reload = data
            .module("/Lotus/Upgrades/Mods/PvPMods/Rifle/PassiveReloadMod")
            .unwrap();
        assert_eq!(tactical_reload.kind, "Primary Mod");
        assert_eq!(tactical_reload.compat, "Assault Rifle");
        let double_tap = data
            .module("/Lotus/Upgrades/Mods/PvPMods/Rifle/MoreDamageonTripleTapRifleMod")
            .unwrap();
        assert_eq!(double_tap.kind, "Primary Mod");
        assert_eq!(double_tap.compat, "Latron");
        assert!(
            data.module("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod")
                .is_none()
        );
        assert!(
            data.module("/Lotus/Upgrades/Mods/Randomized/LotusModularPistolRandomModRare")
                .is_none()
        );
        assert!(
            data.module("/Lotus/Types/Sentinels/SentinelPrecepts/GhostAugmentCard")
                .is_none()
        );
        assert!(
            data.module("/Lotus/Upgrades/Mods/Warframe/MisTypedCompanionMod")
                .is_none()
        );

        let streamline = data
            .module("/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod")
            .unwrap();
        assert_eq!(streamline.polarity, Some(Polarity::Naramon));
        assert_eq!(streamline.base_drain, 4);
        assert_eq!(streamline.max_rank, 5);
        assert_eq!(streamline.ranks.len(), 6);
        assert_eq!(
            streamline.ranks[5].effects,
            vec![Effect {
                stat: Stat::AbilityEfficiency,
                value: 0.30
            }]
        );

        let narrow = data
            .module("/Lotus/Upgrades/Mods/Warframe/AvatarAbilityDurationAndRangeMod")
            .unwrap();
        assert_eq!(narrow.max_rank, 10);
        assert_eq!(
            narrow.ranks[10].effects,
            vec![
                Effect {
                    stat: Stat::AbilityDuration,
                    value: 0.99
                },
                Effect {
                    stat: Stat::AbilityRange,
                    value: -0.66
                },
            ]
        );

        let aura = data
            .module("/Lotus/Upgrades/Mods/Aura/AntiInfestedAura")
            .unwrap();
        assert!(aura.aura);
        assert_eq!(aura.base_drain, -4);
        assert_eq!(aura.ranks[0].effects, vec![]);

        let exilus = data
            .module("/Lotus/Upgrades/Mods/Warframe/AvatarKnockdownRecoveryMod")
            .unwrap();
        assert!(exilus.exilus);
        assert!(!exilus.aura);
        assert_eq!(exilus.only_for, None);

        let augment = data
            .module("/Lotus/Powersuits/Volt/SpeedAugmentCard")
            .unwrap();
        assert_eq!(augment.only_for.as_deref(), Some("Fixtur Prime"));
        assert_eq!(augment.ranks[0].effects, vec![]);

        let vitality = data
            .module("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraVitalityMod")
            .unwrap();
        assert_eq!(
            vitality.set.as_deref(),
            Some("/Lotus/Upgrades/Mods/Sets/Umbra/UmbraSetMod")
        );
        assert_eq!(vitality.ranks[0].text[1], "+1% Tau Resistance");
        assert_eq!(
            vitality.ranks[0].effects,
            vec![Effect {
                stat: Stat::Health,
                value: 0.09
            }]
        );
        assert_eq!(
            vitality.ranks[1].effects,
            vec![Effect {
                stat: Stat::Health,
                value: 1.0
            }]
        );
        assert_eq!(
            vitality.ranks[1].text[2],
            "On Low Health:\\n+30% Ability Strength"
        );
        // The conditional line stays text: only the unconditional Health line becomes an effect.
        assert_eq!(vitality.ranks[1].effects.len(), 1);

        // Warframe mods keep WFCD's real type and compatName.
        assert_eq!(streamline.kind, "Warframe Mod");
        assert_eq!(streamline.compat, "WARFRAME");
        assert_eq!(aura.kind, "Warframe Mod");
        assert_eq!(aura.compat, "AURA");
        assert_eq!(augment.kind, "Warframe Mod");
        assert_eq!(augment.compat, "Fixtur Prime");

        let serration = data
            .module("/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod")
            .unwrap();
        assert_eq!(serration.kind, "Primary Mod");
        assert_eq!(serration.compat, "Rifle");
        assert_eq!(serration.only_for, None);
        assert!(!serration.aura);
        assert!(!serration.exilus);

        let point_blank = data
            .module("/Lotus/Upgrades/Mods/Shotgun/WeaponDamageAmountMod")
            .unwrap();
        assert_eq!(point_blank.kind, "Shotgun Mod");
        assert_eq!(point_blank.compat, "Shotgun");

        let hornet_strike = data
            .module("/Lotus/Upgrades/Mods/Pistol/WeaponDamageAmountMod")
            .unwrap();
        assert_eq!(hornet_strike.kind, "Secondary Mod");
        assert_eq!(hornet_strike.compat, "Pistol");
        assert_eq!(hornet_strike.only_for, None);

        let pressure_point = data
            .module("/Lotus/Upgrades/Mods/Melee/WeaponMeleeDamageMod")
            .unwrap();
        assert_eq!(pressure_point.kind, "Melee Mod");
        assert_eq!(pressure_point.compat, "Melee");

        let blind_justice = data
            .module("/Lotus/Weapons/Tenno/Melee/MeleeTrees/KatanaCmbThreeMeleeTree")
            .unwrap();
        assert_eq!(blind_justice.kind, "Stance Mod");
        assert_eq!(blind_justice.compat, "Nikanas");
        assert!(!blind_justice.aura);
        assert_eq!(blind_justice.base_drain, -2);

        let peculiar = data
            .module("/Lotus/Upgrades/CosmeticEnhancers/Peculiars/FlowerPowerMod")
            .unwrap();
        assert_eq!(peculiar.kind, "Peculiar Mod");
        assert_eq!(peculiar.compat, "WARFRAME");
        assert_eq!(peculiar.only_for, None);
    }

    #[::core::prelude::v1::test]
    fn missing_level_stats_gives_one_empty_rank_per_rank() {
        let mods = r#"[{
            "uniqueName": "/Lotus/Upgrades/Mods/Warframe/Fixture",
            "name": "Fixture",
            "type": "Warframe Mod",
            "compatName": "WARFRAME",
            "polarity": "aura",
            "baseDrain": 0, "fusionLimit": 2, "rarity": "Common"
        }]"#;
        let data = parse(FRAMES.as_bytes(), mods.as_bytes(), b"", b"", b"", b"").unwrap();
        let module = data
            .module("/Lotus/Upgrades/Mods/Warframe/Fixture")
            .unwrap();
        assert_eq!(module.polarity, Some(Polarity::Universal));
        assert_eq!(module.ranks.len(), 3);
        assert!(
            module
                .ranks
                .iter()
                .all(|rank| rank.text.is_empty() && rank.effects.is_empty())
        );
    }

    fn approx_effect(effects: &[Effect], stat: Stat, value: f32) {
        assert_eq!(effects.len(), 1, "expected one effect, got {effects:?}");
        assert_eq!(effects[0].stat, stat);
        assert!(
            (effects[0].value - value).abs() < 1e-4,
            "expected {value}, got {}",
            effects[0].value
        );
    }

    #[::core::prelude::v1::test]
    fn parses_real_arcane_formats() {
        let data = parse(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            ARCANES.as_bytes(),
            b"",
            b"",
            b"",
        )
        .unwrap();
        assert_eq!(data.arcanes.len(), 15);
        assert!(
            data.arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/OperatorAmpStrength")
                .is_none()
        );

        for (unique, kind, lines) in [
            (
                "/Lotus/Upgrades/CosmeticEnhancers/Zariman/PrimaryOnAbilityReloadSpeed",
                "Primary Arcane",
                &["On Ability Cast:", "+40% Reload Speed for 5s"][..],
            ),
            (
                "/Lotus/Upgrades/CosmeticEnhancers/Offensive/SecondaryHeatStatusDamage",
                "Secondary Arcane",
                &["On Heat Status Effect: +60% Damage for 6s"][..],
            ),
            (
                "/Lotus/Upgrades/CosmeticEnhancers/Offensive/MeleePressurePointOnKil",
                "Melee Arcane",
                &["On Melee Hit: spread Elemental Damage"][..],
            ),
            (
                "/Lotus/Upgrades/CosmeticEnhancers/Offensive/ShotgunDamageOnClose",
                "Shotgun Arcane",
                &["On Close Kill: +30% Damage for 10s"][..],
            ),
            (
                "/Lotus/Upgrades/CosmeticEnhancers/Offensive/BowDamageOnHeadshot",
                "Bow Arcane",
                &["On Headshot: +300% Damage for 3s"][..],
            ),
        ] {
            let arcane = data.arcane(unique).unwrap();
            assert_eq!(arcane.kind, kind);
            // Weapon arcanes keep their text but have no computed bonus.
            let expected: Vec<String> = lines.iter().map(|line| (*line).to_string()).collect();
            assert_eq!(arcane.ranks[0].text, expected);
            assert_eq!(arcane.ranks[0].bonus, ArcaneBonus::default());
        }

        let crepuscular = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Utility/AbilityStrengthAndCritDamageWhenInvisible")
            .unwrap();
        assert_eq!(crepuscular.max_rank, 5);
        assert_eq!(crepuscular.ranks.len(), 6);
        assert_eq!(crepuscular.rarity, "Rare");
        assert_eq!(crepuscular.image.as_deref(), Some("ArcaneProjectionDQ.png"));
        let max = &crepuscular.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.30);
        assert_eq!(max.bonus.condition.as_deref(), Some("While invisible"));
        assert_eq!(max.bonus.strength_per_health, None);
        assert_eq!(
            max.text,
            vec!["While invisible, gain +30% Ability Strength and +3x Final Critical Damage."]
        );
        // Rank 0 is linear too.
        approx_effect(
            &crepuscular.ranks[0].bonus.effects,
            Stat::AbilityStrength,
            0.05,
        );

        // Bellicose: +6% strength per 250 max health, capped at +72%, not a plain strength effect.
        let bellicose = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthForMaxHealth")
            .unwrap();
        let max = &bellicose.ranks[5];
        assert!(max.bonus.effects.is_empty());
        let (per, step, cap) = max.bonus.strength_per_health.unwrap();
        assert!((per - 250.0).abs() < 1e-4);
        assert!((step - 0.06).abs() < 1e-4);
        assert!((cap - 0.72).abs() < 1e-4);
        assert_eq!(max.bonus.condition, None);
        assert_eq!(
            bellicose.ranks[0].bonus.strength_per_health,
            Some((250.0, 0.01, 0.12))
        );

        // Molt Augmented: +0.24% x250 stacks = +60% strength, condition On Kill.
        let augmented = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/PowerStrengthOnKill")
            .unwrap();
        let max = &augmented.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.60);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Kill"));
        assert_eq!(max.text.len(), 2);
        assert_eq!(max.text[0], "On Kill:");
        assert_eq!(max.text[1], "+0.24% Ability Strength. Stacks up to 250x.");

        // Power Ramp: +9% x4 stacks = +36%.
        let power_ramp = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/AbilityStrengthOnCast")
            .unwrap();
        let max = &power_ramp.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.36);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Ability Cast"));
        assert_eq!(max.text.len(), 1);

        // Flat survivability arcanes keep flat amounts, including comma-grouped numbers.
        let guardian = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Defensive/ArmourOnDamage")
            .unwrap();
        let max = &guardian.ranks[5];
        approx_effect(&max.bonus.effects, Stat::Armor, 900.0);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Damaged"));

        let ultimatum = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/GolemArcaneArmorOnFinisher")
            .unwrap();
        let max = &ultimatum.ranks[5];
        approx_effect(&max.bonus.effects, Stat::Armor, 1200.0);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Finisher Kill"));

        let blessing = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxHealthOnPickup")
            .unwrap();
        let max = &blessing.ranks[5];
        approx_effect(&max.bonus.effects, Stat::Health, 1200.0);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Health Pickup"));

        // Molt Vigor's value has no '+' or 'Gain', but is clearly a percentage strength bonus.
        let vigor = data
            .arcane(
                "/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnOperatorAbilityPowerStrength",
            )
            .unwrap();
        let max = &vigor.ranks[5];
        approx_effect(&max.bonus.effects, Stat::AbilityStrength, 0.45);
        assert_eq!(max.bonus.condition.as_deref(), Some("On Operator Ability"));

        // Conservative cases stay text only.
        let efficiency = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Zariman/WarframeOnShieldUptimePowerDuration")
            .unwrap();
        assert!(efficiency.ranks[5].bonus.effects.is_empty());
        assert_eq!(
            efficiency.ranks[5].bonus.condition.as_deref(),
            Some("While Shields are Active")
        );
        assert_eq!(
            efficiency.ranks[5].text[0],
            "While Shields are Active: Gain 6% Ability Duration per second, up to a maximum of 36%"
        );

        let battery = data
            .arcane("/Lotus/Upgrades/CosmeticEnhancers/Offensive/MaxEnergyForArmor")
            .unwrap();
        assert!(battery.ranks[5].bonus.effects.is_empty());
        assert_eq!(battery.ranks[5].bonus.condition, None);

        // A missing or malformed arcanes download does not fail the parse.
        let empty = parse(FRAMES.as_bytes(), MODS.as_bytes(), b"", b"", b"", b"").unwrap();
        assert!(empty.arcanes.is_empty());
        let malformed = parse(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            b"not json",
            b"",
            b"",
            b"",
        )
        .unwrap();
        assert!(malformed.arcanes.is_empty());
    }

    #[::core::prelude::v1::test]
    fn fixture_parses_weapons_and_compat() {
        use crate::builds::compat::{self, fits, fits_weapon};
        use crate::builds::{Build, SlotId};

        let data = parse(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            ARCANES.as_bytes(),
            PRIMARY.as_bytes(),
            SECONDARY.as_bytes(),
            MELEE.as_bytes(),
        )
        .unwrap();

        // Sirocco (Operator amp), the Zaw component and the damage-less weapon are skipped.
        assert_eq!(data.weapons.len(), 8);
        assert!(data.weapons.iter().all(|w| w.name != "Sirocco"
            && w.name != "Balla Zaw Component"
            && w.name != "No Damage Fixture"));

        let braton = data
            .weapon("/Lotus/Weapons/Tenno/Rifle/BratonPrime")
            .unwrap();
        assert_eq!(braton.category, Category::Primary);
        assert_eq!(braton.class, "Rifle");
        assert_eq!(braton.stance_classes, Vec::<String>::new());
        assert_eq!(
            braton.polarities,
            vec![Polarity::Madurai, Polarity::Naramon]
        );
        assert_eq!(braton.exilus, Some(Polarity::Naramon));
        assert_eq!(braton.stance, None);
        assert_eq!(braton.mastery, 8);
        assert_eq!(
            braton.base.damage,
            vec![
                (DamageType::Impact, 1.75),
                (DamageType::Puncture, 12.25),
                (DamageType::Slash, 21.0),
            ]
        );
        assert_eq!(braton.base.crit_chance, 0.12);
        assert_eq!(braton.base.crit_mult, 2.0);
        assert_eq!(braton.base.status_chance, 0.26);
        assert!((braton.base.fire_rate - 9.583334).abs() < 1e-3);
        assert_eq!(braton.base.multishot, 1.0);
        assert_eq!(braton.magazine, Some(75));
        assert!((braton.reload.unwrap() - 2.15).abs() < 1e-4);
        assert_eq!(braton.trigger, "Auto");
        assert_eq!(braton.range, None);
        assert_eq!(braton.image.as_deref(), Some("BratonPrime.png"));
        assert_eq!(braton.attacks.len(), 2);
        let incarnon = &braton.attacks[1];
        assert_eq!(incarnon.name, "Incarnon Form");
        assert_eq!(incarnon.crit_chance, 0.30);
        assert_eq!(incarnon.status_chance, 0.30);
        assert_eq!(incarnon.crit_mult, 3.0);
        assert_eq!(incarnon.fire_rate, 5.67);
        assert_eq!(incarnon.charge_time, None);
        assert_eq!(incarnon.multishot, 1.0);

        let hek = data
            .weapon("/Lotus/Weapons/Tenno/Shotgun/QuadShotgun")
            .unwrap();
        assert_eq!(hek.class, "Shotgun");
        assert_eq!(hek.base.multishot, 7.0);
        assert_eq!(hek.polarities, Vec::<Polarity>::new());
        assert!((hek.base.total_damage() - 75.0).abs() < 1e-4);
        assert_eq!(hek.attacks.len(), 1);
        assert!((hek.attacks[0].crit_chance - 0.10).abs() < 1e-5);
        // Attacks do not inherit the weapon's multishot; WFCD gives them no multishot field.
        assert_eq!(hek.attacks[0].multishot, 1.0);

        let lex = data
            .weapon("/Lotus/Weapons/Tenno/Pistols/PrimeLex/PrimeLex")
            .unwrap();
        assert_eq!(lex.category, Category::Secondary);
        assert_eq!(lex.class, "Pistol");
        assert_eq!(lex.polarities, vec![Polarity::Madurai]);
        assert_eq!(
            lex.base.damage,
            vec![
                (DamageType::Impact, 18.0),
                (DamageType::Puncture, 144.0),
                (DamageType::Slash, 18.0),
            ]
        );

        // A weapon with no top-level damage uses its first damaging attack as the base.
        let attacks_only = data
            .weapon("/Lotus/Weapons/Tenno/Bow/AttacksOnlyFixture")
            .unwrap();
        assert_eq!(attacks_only.base.damage, vec![(DamageType::Heat, 100.0)]);
        assert_eq!(attacks_only.base.crit_chance, 0.20);
        assert_eq!(attacks_only.base.crit_mult, 2.5);
        assert_eq!(attacks_only.base.status_chance, 0.30);
        assert_eq!(attacks_only.base.fire_rate, 1.0);
        assert_eq!(attacks_only.base.multishot, 1.0);
        assert_eq!(attacks_only.base.charge_time, Some(0.5));
        assert_eq!(attacks_only.attacks.len(), 1);
        assert_eq!(attacks_only.attacks[0].multishot, 1.0);

        let nikana = data
            .weapon("/Lotus/Weapons/Tenno/Melee/Swords/PrimeKatana/PrimeNikana")
            .unwrap();
        assert_eq!(nikana.category, Category::Melee);
        assert_eq!(nikana.class, "Melee");
        assert_eq!(nikana.stance_classes, vec!["Nikanas"]);
        assert_eq!(
            nikana.polarities,
            vec![Polarity::Madurai, Polarity::Vazarin]
        );
        assert_eq!(nikana.stance, Some(Polarity::Madurai));
        assert_eq!(nikana.exilus, None);
        assert_eq!(nikana.mastery, 12);
        assert_eq!(nikana.magazine, None);
        assert_eq!(nikana.reload, None);
        assert_eq!(nikana.range, Some(2.5));
        assert_eq!(nikana.base.multishot, 1.0);
        assert!((nikana.base.total_damage() - 198.0).abs() < 1e-4);
        assert!((nikana.base.crit_mult - 2.4).abs() < 1e-5);
        assert_eq!(nikana.attacks.len(), 2);
        assert_eq!(nikana.attacks[1].name, "Slam Attack");
        assert_eq!(nikana.attacks[1].damage, vec![(DamageType::Impact, 396.0)]);

        let glaive = data
            .weapon("/Lotus/Weapons/Tenno/Melee/Glaives/PrimeGlaive/PrimeGlaiveWeapon")
            .unwrap();
        assert_eq!(glaive.stance_classes, vec!["Glaives"]);
        assert_eq!(glaive.attacks[0].name, "Charged Throw");
        assert_eq!(glaive.attacks[0].charge_time, Some(1.2));

        let dark_split = data
            .weapon("/Lotus/Weapons/Tenno/Melee/Swords/DarkSword/DarkSwordDaggerHybridWeapon")
            .unwrap();
        assert_eq!(
            dark_split.stance_classes,
            vec!["Heavy Blade", "Dual Swords"]
        );
        let unknown = data
            .weapon("/Lotus/Weapons/Tenno/Melee/UnknownBladeFixture")
            .unwrap();
        assert_eq!(unknown.stance_classes, Vec::<String>::new());

        // Weapon mods fit the right weapon category and class.
        let module = |unique: &str| data.module(unique).unwrap();
        let serration = module("/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod");
        let point_blank = module("/Lotus/Upgrades/Mods/Shotgun/WeaponDamageAmountMod");
        let hornet_strike = module("/Lotus/Upgrades/Mods/Pistol/WeaponDamageAmountMod");
        let pressure_point = module("/Lotus/Upgrades/Mods/Melee/WeaponMeleeDamageMod");
        let blind_justice = module("/Lotus/Weapons/Tenno/Melee/MeleeTrees/KatanaCmbThreeMeleeTree");

        assert!(fits_weapon(serration, braton));
        assert!(!fits_weapon(serration, hek));
        assert!(!fits_weapon(serration, nikana));
        assert!(fits_weapon(point_blank, hek));
        assert!(!fits_weapon(point_blank, braton));
        assert!(fits_weapon(hornet_strike, lex));
        assert!(!fits_weapon(hornet_strike, braton));
        assert!(fits_weapon(pressure_point, nikana));
        assert!(!fits_weapon(pressure_point, braton));
        assert!(!fits_weapon(blind_justice, nikana));

        let braton_build = Build::new(Category::Primary, braton.unique.clone());
        assert!(fits(serration, SlotId::General(0), &braton_build, &data));
        assert!(!fits(point_blank, SlotId::General(0), &braton_build, &data));
        assert!(!fits(serration, SlotId::Stance, &braton_build, &data));

        let hek_build = Build::new(Category::Primary, hek.unique.clone());
        assert!(fits(point_blank, SlotId::General(0), &hek_build, &data));
        assert!(!fits(serration, SlotId::General(0), &hek_build, &data));

        let lex_build = Build::new(Category::Secondary, lex.unique.clone());
        assert!(fits(hornet_strike, SlotId::General(0), &lex_build, &data));
        assert!(!fits(serration, SlotId::General(0), &lex_build, &data));

        let nikana_build = Build::new(Category::Melee, nikana.unique.clone());
        assert!(fits(
            pressure_point,
            SlotId::General(0),
            &nikana_build,
            &data
        ));
        assert!(fits(blind_justice, SlotId::Stance, &nikana_build, &data));
        assert!(!fits(
            blind_justice,
            SlotId::General(0),
            &nikana_build,
            &data
        ));
        assert!(!fits(serration, SlotId::General(0), &nikana_build, &data));

        // Multi-family weapon accepts stances of either family, not other families.
        let heavy_blade = module("/Lotus/Upgrades/Mods/Melee/WeaponHeavyBladeStanceMod");
        let dual_swords = module("/Lotus/Upgrades/Mods/Melee/WeaponDualSwordStanceMod");
        let daggers = module("/Lotus/Upgrades/Mods/Melee/WeaponMeleeStealthLethalMod");
        let dark_split_build = Build::new(Category::Melee, dark_split.unique.clone());
        assert!(fits(heavy_blade, SlotId::Stance, &dark_split_build, &data));
        assert!(fits(dual_swords, SlotId::Stance, &dark_split_build, &data));
        assert!(!fits(
            blind_justice,
            SlotId::Stance,
            &dark_split_build,
            &data
        ));
        assert!(!fits(heavy_blade, SlotId::Stance, &nikana_build, &data));

        // Unknown family accepts any stance, so missing data does not block the user.
        let unknown_build = Build::new(Category::Melee, unknown.unique.clone());
        assert!(fits(blind_justice, SlotId::Stance, &unknown_build, &data));
        assert!(fits(heavy_blade, SlotId::Stance, &unknown_build, &data));
        assert!(!fits_weapon(daggers, unknown));
        assert!(!fits_weapon(daggers, nikana));

        // Warframe mods still fit warframes and still stay off weapons.
        let streamline = module("/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod");
        let frame = data.frame("/Lotus/Powersuits/Volt/VoltPrime").unwrap();
        assert!(compat::fits_frame(streamline, frame));
        assert!(!fits_weapon(streamline, braton));
        assert!(!fits_weapon(streamline, nikana));
    }

    #[::core::prelude::v1::test]
    fn invalid_weapon_file_leaves_only_that_category_empty() {
        let (data, complete) = parse_inner(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            ARCANES.as_bytes(),
            PRIMARY.as_bytes(),
            b"not json",
            MELEE.as_bytes(),
        )
        .unwrap();
        assert!(!complete);
        assert!(
            data.weapons
                .iter()
                .all(|w| w.category != Category::Secondary)
        );
        assert!(
            data.weapons
                .iter()
                .any(|w| w.unique == "/Lotus/Weapons/Tenno/Rifle/BratonPrime")
        );
        assert!(
            data.weapons
                .iter()
                .any(|w| w.unique == "/Lotus/Weapons/Tenno/Melee/Swords/PrimeKatana/PrimeNikana")
        );
        // The public parse also succeeds, exposing the same degraded data.
        let parsed = parse(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            ARCANES.as_bytes(),
            PRIMARY.as_bytes(),
            b"not json",
            MELEE.as_bytes(),
        )
        .unwrap();
        assert_eq!(parsed.weapons.len(), data.weapons.len());

        // A missing (empty) weapon file degrades the same way and is not complete either.
        let (data, complete) = parse_inner(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            ARCANES.as_bytes(),
            PRIMARY.as_bytes(),
            SECONDARY.as_bytes(),
            b"",
        )
        .unwrap();
        assert!(!complete);
        assert!(data.weapons.iter().all(|w| w.category != Category::Melee));
        assert!(data.weapons.iter().any(|w| w.category == Category::Primary));

        // A bad arcanes body also degrades to empty and marks the result partial (no caching).
        let (data, complete) = parse_inner(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            b"not json",
            PRIMARY.as_bytes(),
            SECONDARY.as_bytes(),
            MELEE.as_bytes(),
        )
        .unwrap();
        assert!(!complete);
        assert!(data.arcanes.is_empty());
        assert!(data.weapons.iter().any(|w| w.category == Category::Melee));

        // A valid but empty section (`[]`) also counts as partial, never as complete.
        let (data, complete) = parse_inner(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            ARCANES.as_bytes(),
            b"[]",
            b"[]",
            b"[]",
        )
        .unwrap();
        assert!(!complete);
        assert!(data.weapons.is_empty());
        let (data, complete) = parse_inner(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            b"[]",
            PRIMARY.as_bytes(),
            SECONDARY.as_bytes(),
            MELEE.as_bytes(),
        )
        .unwrap();
        assert!(!complete);
        assert!(data.arcanes.is_empty());
    }

    #[::core::prelude::v1::test]
    fn partial_refresh_fills_failed_sections_from_previous_cache() {
        let full = parse(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            ARCANES.as_bytes(),
            PRIMARY.as_bytes(),
            SECONDARY.as_bytes(),
            MELEE.as_bytes(),
        )
        .unwrap();
        let (mut partial, complete) = parse_inner(
            FRAMES.as_bytes(),
            MODS.as_bytes(),
            b"[]",
            PRIMARY.as_bytes(),
            b"[]",
            MELEE.as_bytes(),
        )
        .unwrap();
        assert!(!complete);
        assert!(partial.arcanes.is_empty());
        assert!(
            partial
                .weapons
                .iter()
                .all(|w| w.category != Category::Secondary)
        );
        fill_partial_sections(&mut partial, &full);
        assert_eq!(partial.arcanes, full.arcanes);
        assert_eq!(partial.weapons, full.weapons);
    }

    /// Small fixture that always runs: a normal warframe mod, an aura, an augment, a Peculiar mod
    /// and an exilus mod must all parse and fit their warframe.
    #[::core::prelude::v1::test]
    fn versioned_warframe_mod_fixture_always_runs() {
        use crate::builds::compat;

        let data = parse(FRAMES.as_bytes(), MODS.as_bytes(), b"", b"", b"", b"").unwrap();
        let frame = data.frame("/Lotus/Powersuits/Volt/VoltPrime").unwrap();
        let cases = [
            (
                "/Lotus/Upgrades/Mods/Warframe/AvatarAbilityEfficiencyMod",
                "Warframe Mod",
            ),
            ("/Lotus/Upgrades/Mods/Aura/AntiInfestedAura", "Warframe Mod"),
            (
                "/Lotus/Upgrades/Mods/Warframe/AvatarKnockdownRecoveryMod",
                "Warframe Mod",
            ),
            ("/Lotus/Powersuits/Volt/SpeedAugmentCard", "Warframe Mod"),
            (
                "/Lotus/Upgrades/CosmeticEnhancers/Peculiars/FlowerPowerMod",
                "Peculiar Mod",
            ),
        ];
        for (unique, kind) in cases {
            let module = data
                .module(unique)
                .unwrap_or_else(|| panic!("{unique} missing"));
            assert_eq!(module.kind, kind);
            assert!(
                compat::fits_frame(module, frame),
                "{} should fit a warframe",
                module.name
            );
        }
        assert!(
            data.module("/Lotus/Upgrades/Mods/Aura/AntiInfestedAura")
                .unwrap()
                .aura
        );
        assert!(
            data.module("/Lotus/Upgrades/Mods/Warframe/AvatarKnockdownRecoveryMod")
                .unwrap()
                .exilus
        );
        assert_eq!(
            data.module("/Lotus/Powersuits/Volt/SpeedAugmentCard")
                .unwrap()
                .only_for
                .as_deref(),
            Some("Fixtur Prime")
        );
    }

    fn wfcd_dir() -> Option<&'static Path> {
        const DIRS: [&str; 2] = [
            "/tmp/opencode/wfcd",
            "/tmp/claude-1000/-home-nxssie-Projects-oss-voidlens/8094e821-ff7d-46fb-8b81-7dd6071ef9b8/scratchpad/wfcd",
        ];
        DIRS.iter().map(Path::new).find(|dir| dir.exists())
    }

    /// Live regression against the cached warframe-only data and real export: every warframe mod
    /// that fitted a warframe before the weapon changes (auras, augments and Peculiar included) is
    /// still present and accepted. Fails when the local export or v3 cache is absent/unreadable.
    #[::core::prelude::v1::test]
    #[ignore]
    fn real_cached_warframe_mods_stay_accepted() {
        use crate::builds::compat;

        let dir = wfcd_dir().expect("local WFCD export directory is required");
        let warframes = fs::read(dir.join("Warframes.json")).expect("reading Warframes.json");
        let mods = fs::read(dir.join("Mods.json")).expect("reading Mods.json");
        let data = parse(&warframes, &mods, b"", b"", b"", b"").unwrap();

        for module in data
            .mods
            .iter()
            .filter(|module| WARFRAME_MOD_KINDS.contains(&module.kind.as_str()))
        {
            let frame = match module.only_for.as_deref() {
                None => data.frames.first().unwrap(),
                Some(name) => data
                    .frames
                    .iter()
                    .find(|frame| frame.name == name)
                    .unwrap_or_else(|| panic!("augment {} names no frame", module.name)),
            };
            assert!(
                compat::fits_frame(module, frame),
                "{} no longer fits {}",
                module.name,
                frame.name
            );
        }
        assert!(data.mods.iter().all(|module| {
            WARFRAME_MOD_KINDS.contains(&module.kind.as_str())
                || WEAPON_MOD_KINDS.contains(&module.kind.as_str())
        }));

        // Every listed PvE-usable Conclave-marked unique exists in the real catalog and is kept.
        let raw_mods: Vec<ModJson> = serde_json::from_slice(&mods).unwrap();
        let raw_uniques: HashSet<&str> = raw_mods
            .iter()
            .map(|module| module.unique_name.as_str())
            .collect();
        for unique in PVE_PVP_MODS {
            assert!(
                raw_uniques.contains(unique),
                "{unique} is not in real Mods.json"
            );
            assert!(
                data.module(unique).is_some(),
                "{unique} is not kept by the parse"
            );
        }

        // Against the cached warframe-only data, every mod it accepted (auras, augments and
        // Peculiar mods included) is still present in the new parse.
        let home = std::env::var_os("HOME").expect("HOME is required for the v3 cache");
        let cache =
            std::path::PathBuf::from(home).join(".local/share/voidlens/catalog/build-data-3.json");
        let bytes = fs::read(&cache).expect("v3 build-data-3.json cache is required");
        let old: BuildData = serde_json::from_slice(&bytes).expect("v3 cache must be readable");
        assert!(old.mods.len() > 300);
        let missing: Vec<&str> = old
            .mods
            .iter()
            .filter(|module| data.module(&module.unique).is_none())
            .map(|module| module.unique.as_str())
            .collect();
        assert!(
            missing.is_empty(),
            "cached mods missing from the new parse: {missing:?}"
        );
    }

    #[::core::prelude::v1::test]
    #[ignore]
    fn parses_real_wfcd_export() {
        use std::collections::BTreeMap;

        use crate::builds::compat::{self, fits, fits_weapon};
        use crate::builds::{Build, SlotId};

        let Some(dir) = wfcd_dir() else {
            return;
        };
        let warframes = fs::read(dir.join("Warframes.json")).unwrap();
        let mods = fs::read(dir.join("Mods.json")).unwrap();
        let arcanes = fs::read(dir.join("Arcanes.json")).unwrap_or_default();
        let primary = fs::read(dir.join("Primary.json")).unwrap();
        let secondary = fs::read(dir.join("Secondary.json")).unwrap();
        let melee = fs::read(dir.join("Melee.json")).unwrap();
        let data = parse(&warframes, &mods, &arcanes, &primary, &secondary, &melee).unwrap();

        let count = |category: Category| {
            data.weapons
                .iter()
                .filter(|weapon| weapon.category == category)
                .count()
        };
        let primary_count = count(Category::Primary);
        let secondary_count = count(Category::Secondary);
        let melee_count = count(Category::Melee);
        let mut mod_kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for module in &data.mods {
            *mod_kinds.entry(module.kind.as_str()).or_default() += 1;
        }
        let mut arcane_kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for arcane in &data.arcanes {
            *arcane_kinds.entry(arcane.kind.as_str()).or_default() += 1;
        }
        println!(
            "frames: {} mods: {} arcanes: {} weapons: {} (primary {primary_count}, secondary \
             {secondary_count}, melee {melee_count})",
            data.frames.len(),
            data.mods.len(),
            data.arcanes.len(),
            data.weapons.len(),
        );
        println!("mods per kind: {mod_kinds:?}");
        println!("arcanes per kind: {arcane_kinds:?}");

        assert!(data.frames.len() > 50);
        assert!(data.mods.len() > 300);
        assert!(primary_count > 150 && secondary_count > 100 && melee_count > 150);
        assert!(data.arcanes.iter().any(|a| a.kind == "Primary Arcane"));
        assert!(data.arcanes.iter().any(|a| a.kind == "Melee Arcane"));
        assert!(
            data.weapons
                .iter()
                .all(|w| w.name != "Sirocco" && !w.name.contains("Zaw Component"))
        );

        let wisp = data.frames.iter().find(|f| f.name == "Wisp Prime").unwrap();
        assert_eq!(wisp.polarities.len(), 3);
        assert_eq!(wisp.aura, Some(Polarity::Naramon));

        let intensify = data.mods.iter().find(|m| m.name == "Intensify").unwrap();
        let max = &intensify.ranks[intensify.max_rank as usize];
        assert!(
            max.effects
                .iter()
                .any(|e| e.stat == Stat::AbilityStrength && (e.value - 0.30).abs() < 1e-4)
        );

        let continuity = data
            .mods
            .iter()
            .find(|m| m.name == "Primed Continuity")
            .unwrap();
        let max = &continuity.ranks[continuity.max_rank as usize];
        assert!(
            max.effects
                .iter()
                .any(|e| e.stat == Stat::AbilityDuration && (e.value - 0.55).abs() < 1e-4)
        );

        let umbral = data
            .mods
            .iter()
            .find(|m| m.name == "Umbral Vitality")
            .unwrap();
        let max = &umbral.ranks[umbral.max_rank as usize];
        assert!(max.effects.iter().any(|e| e.stat == Stat::Health));

        // Conclave-marked mods usable in PvE stay; Conclave-only ones are excluded.
        assert!(
            data.module("/Lotus/Upgrades/Mods/PvPMods/Rifle/PassiveReloadMod")
                .is_some()
        );
        assert!(
            data.module("/Lotus/Powersuits/Cowgirl/GunFuPvPAugmentCard")
                .is_some()
        );
        assert!(
            data.module("/Lotus/Upgrades/Mods/PvPMods/Rifle/MoreDamageonTripleTapRifleMod")
                .is_some()
        );
        assert!(
            data.module("/Lotus/Upgrades/Mods/PvPMods/Stances/PvPKatanaStanceOne")
                .is_none()
        );

        // Every real Warframe Mod (and Peculiar Mod) still fits a warframe (augments on their own
        // frame).
        for module in data
            .mods
            .iter()
            .filter(|m| WARFRAME_MOD_KINDS.contains(&m.kind.as_str()))
        {
            let frame = match module.only_for.as_deref() {
                None => wisp,
                Some(name) => data.frames.iter().find(|frame| frame.name == name).unwrap(),
            };
            assert!(
                compat::fits_frame(module, frame),
                "{} does not fit {}",
                module.name,
                frame.name
            );
        }

        let braton = data
            .weapon("/Lotus/Weapons/Tenno/Rifle/BratonPrime")
            .unwrap();
        assert_eq!(braton.class, "Rifle");
        assert_eq!(braton.category, Category::Primary);
        assert!((braton.base.total_damage() - 35.0).abs() < 1e-3);
        assert_eq!(
            braton
                .base
                .damage
                .iter()
                .map(|(t, _)| *t)
                .collect::<Vec<_>>(),
            vec![DamageType::Impact, DamageType::Puncture, DamageType::Slash]
        );
        assert_eq!(braton.attacks.len(), 3);
        assert_eq!(braton.attacks[0].name, "Normal Attack");
        assert!((braton.attacks[0].crit_chance - 0.12).abs() < 1e-4);

        let hek = data
            .weapon("/Lotus/Weapons/Tenno/Shotgun/QuadShotgun")
            .unwrap();
        assert_eq!(hek.class, "Shotgun");
        assert_eq!(hek.base.multishot, 7.0);

        let lex = data
            .weapon("/Lotus/Weapons/Tenno/Pistols/PrimeLex/PrimeLex")
            .unwrap();
        assert_eq!(lex.class, "Pistol");
        assert_eq!(lex.category, Category::Secondary);
        assert!((lex.base.total_damage() - 180.0).abs() < 1e-3);

        let nikana = data
            .weapon("/Lotus/Weapons/Tenno/Melee/Swords/PrimeKatana/PrimeNikana")
            .unwrap();
        assert_eq!(nikana.class, "Melee");
        assert_eq!(nikana.category, Category::Melee);
        assert_eq!(nikana.stance_classes, vec!["Nikanas"]);
        assert_eq!(nikana.stance, Some(Polarity::Madurai));
        let dark_split = data
            .weapon("/Lotus/Weapons/Tenno/Melee/Swords/DarkSword/DarkSwordDaggerHybridWeapon")
            .unwrap();
        assert_eq!(
            dark_split.stance_classes,
            vec!["Heavy Blade", "Dual Swords"]
        );
        assert!((nikana.base.total_damage() - 198.0).abs() < 1e-2);

        let module = |unique: &str| data.module(unique).unwrap();
        let serration = module("/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod");
        assert_eq!(serration.kind, "Primary Mod");
        assert_eq!(serration.compat, "Rifle");
        assert!(fits_weapon(serration, braton));
        assert!(!fits_weapon(serration, hek));

        let point_blank = module("/Lotus/Upgrades/Mods/Shotgun/WeaponDamageAmountMod");
        assert_eq!(point_blank.kind, "Shotgun Mod");
        assert!(fits_weapon(point_blank, hek));
        assert!(!fits_weapon(point_blank, braton));

        let hornet_strike = module("/Lotus/Upgrades/Mods/Pistol/WeaponDamageAmountMod");
        assert_eq!(hornet_strike.kind, "Secondary Mod");
        assert!(fits_weapon(hornet_strike, lex));

        let pressure_point = module("/Lotus/Upgrades/Mods/Melee/WeaponMeleeDamageMod");
        assert_eq!(pressure_point.kind, "Melee Mod");
        assert!(fits_weapon(pressure_point, nikana));

        let blind_justice = module("/Lotus/Weapons/Tenno/Melee/MeleeTrees/KatanaCmbThreeMeleeTree");
        assert_eq!(blind_justice.kind, "Stance Mod");
        assert_eq!(blind_justice.compat, "Nikanas");

        let braton_build = Build::new(Category::Primary, braton.unique.clone());
        assert!(fits(serration, SlotId::General(0), &braton_build, &data));
        let nikana_build = Build::new(Category::Melee, nikana.unique.clone());
        assert!(fits(blind_justice, SlotId::Stance, &nikana_build, &data));
        let melee_arcane = data
            .arcanes
            .iter()
            .find(|a| a.kind == "Melee Arcane")
            .unwrap();
        assert!(compat::arcane_fits(melee_arcane, &nikana_build, &data));
        assert!(melee_arcane.ranks[0].bonus.effects.is_empty());
    }
}
