//! How much a hit takes: the one place the number comes from.
//!
//! AzerothCore: `Unit::CalculateMeleeDamage` and `Unit::CalcArmorReducedDamage`
//! (`Entities/Unit/Unit.cpp`). The arithmetic is Guild Wars's, ported from Rurik
//! (`research/Rurik/toolkit/authsrv/combatmath.py`: `attack_strength` `:628`, `critical_rate` `:636`,
//! `swing_damage` `:651`, `weapon_damage_range` `:584`, `armour_of_piece` `:248`,
//! `creature_armor_rating` `:87`), which measured it on retail's isle (`docs/game-rules.md` E180-E189):
//!
//! ```text
//! points = round(roll x 2^((strike level - armor) / 40))
//! ```
//!
//! Every number is the flavor's `combat-rules.json` (`Combat/Rules.rs`).

use super::rules::{Against, CombatRules, DamageRules, WeaponKind};

/// The client's names for a damage type, by number (its own table, extracted by Rurik,
/// `content/world.toml` `[damage_type.table]`).
pub const DAMAGE_TYPES: [&str; 13] = [
    "blunt", "piercing", "slashing", "cold", "lightning", "fire", "chaos", "dark", "holy", "nature",
    "sacrifice", "earth", "generic",
];
/// What a weapon that names no damage type is told as.
const GENERIC: u32 = 12;

/// The number of a damage type's name.
pub fn damage_type(name: &str) -> Option<u32> {
    DAMAGE_TYPES.iter().position(|known| *known == name).map(|at| at as u32)
}

impl Against {
    /// Whether this kind of damage is the kind the bonus counts against (Rurik `condition_applies`,
    /// `[damage_type.classes]`).
    fn counts(self, kind: u32) -> bool {
        match self {
            Against::Any => true,
            Against::Physical => kind <= 2,
            Against::Elemental => matches!(kind, 3 | 4 | 5 | 11),
            Against::Type(only) => only == kind,
        }
    }
}

/// The identifiers of an item's modifier words (Rurik `itemmods.py`, `combatmath.py`).
mod word {
    pub const VS_ELEMENTAL: u32 = 3;
    pub const VS_PHYSICAL: u32 = 4;
    pub const VS_TYPE: u32 = 5;
    /// Identifiers up to this one are conditions on the word after them.
    pub const LAST_CONDITION: u32 = 20;
    pub const ARMOR_VS: u32 = 527;
    pub const ARMOR: u32 = 572;
    pub const ARMOR_BY_LEVEL: u32 = 573;
    pub const DAMAGE: u32 = 584;
    pub const CUSTOMISED: u32 = 585;
    pub const DAMAGE_TYPE: u32 = 587;
    pub const BOW_CLASS: u32 = 609;
    pub const PROJECTILE: u32 = 617;
    pub const REQUIREMENT: u32 = 633;
    pub const DAMAGE_REQUIRED: u32 = 634;
    pub const SHIELD_REQUIRED: u32 = 635;
}

/// `(identifier, arg, arg2)` of every modifier word the client reads (`combatmath.py:726-733`).
fn words(modifiers: &[u32]) -> impl Iterator<Item = (u32, u32, u32)> + '_ {
    modifiers
        .iter()
        .filter(|word| (**word >> 30) & 3 != 3 && (**word >> 18) & 1 == 0)
        .map(|word| ((word >> 20) & 0x3FF, (word >> 8) & 0x3FF, word & 0xFF))
}

/// A weapon in a body's hand.
#[derive(Debug, Clone, PartialEq)]
pub struct Weapon {
    /// What kind it is, with its own projectile, range and speed where it states them.
    pub kind: WeaponKind,
    /// The least and the most it rolls, when it states them.
    pub damage: Option<(u32, u32)>,
    /// What kind of damage it does.
    pub damage_type: u32,
    /// The attribute and rank it asks for.
    pub requirement: Option<(u32, u32)>,
}

impl Weapon {
    /// An item as a weapon, or `None` when its kind is not one.
    pub fn of(item_type: u8, modifiers: &[u32], rules: &CombatRules) -> Option<Self> {
        let mut kind = rules.weapon(item_type)?.clone();
        let (mut damage, mut customised, mut damage_type, mut requirement) = (None, 0, GENERIC, None);
        for (identifier, arg, arg2) in words(modifiers) {
            match identifier {
                word::DAMAGE | word::DAMAGE_REQUIRED if damage.is_none() => {
                    damage = Some((arg.min(arg2), arg.max(arg2)));
                }
                word::CUSTOMISED => customised = arg,
                word::DAMAGE_TYPE => damage_type = arg,
                word::REQUIREMENT => requirement = Some((arg, arg2)),
                word::PROJECTILE => {
                    if let Some(shot) = kind.shot.as_mut() {
                        shot.projectile = arg2.max(arg);
                    }
                }
                word::BOW_CLASS => {
                    if let (Some(shot), Some(class)) = (
                        kind.shot.as_mut(),
                        rules.bow_classes.iter().find(|class| class.class == arg),
                    ) {
                        shot.speed = class.speed;
                        kind.range = class.range;
                    }
                }
                _ => {}
            }
        }
        if customised != 0 {
            damage = damage.map(|(low, high)| (low * customised / 100, high * customised / 100));
        }
        Some(Self { kind, damage, damage_type, requirement })
    }
}

/// One piece of armor: how often a hit lands on it, and what it is worth.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Piece {
    /// How many of 8 hits.
    pub chance_in_8: u32,
    /// Its rating.
    pub rating: f64,
    /// What it adds, and against what.
    pub bonuses: Vec<(Against, f64)>,
}

/// A body's armor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Armor {
    /// Its pieces; a foe has one. The first is the one a skill meets.
    pub pieces: Vec<Piece>,
    /// What a shield adds to every piece.
    pub shield: f64,
}

impl Armor {
    /// A body whose armor is stated as one number.
    pub fn stated(rating: u32) -> Self {
        let piece = Piece { chance_in_8: 8, rating: f64::from(rating), bonuses: Vec::new() };
        Self { pieces: vec![piece], shield: 0.0 }
    }

    /// The armor of a foe that states none: its level's, and what its profession adds.
    pub fn of_level(level: u32, profession: u8, rules: &CombatRules) -> Self {
        let mut armor = Self::stated(rules.armor.foe_per_level * level);
        armor.pieces[0].bonuses = rules
            .armor
            .foe_bonuses
            .iter()
            .filter(|(of, _, _)| *of == profession)
            .map(|(_, against, bonus)| (*against, f64::from(*bonus)))
            .collect();
        armor
    }

    /// The armor of what a player wears: each item's kind and modifier words. A piece that is not worn
    /// is worth nothing.
    pub fn worn<'a>(items: impl Iterator<Item = (u8, &'a [u32])>, level: u32, rules: &CombatRules) -> Self {
        let mut pieces: Vec<Piece> = rules
            .armor
            .pieces
            .iter()
            .map(|piece| Piece { chance_in_8: piece.chance_in_8, ..Piece::default() })
            .collect();
        let mut shield = 0.0;
        for (item_type, modifiers) in items {
            if item_type == rules.armor.shield_item_type {
                shield = armor_words(modifiers, level).0;
            } else if let Some(at) = rules.armor.pieces.iter().position(|piece| piece.item_type == item_type) {
                (pieces[at].rating, pieces[at].bonuses) = armor_words(modifiers, level);
            }
        }
        Self { pieces, shield }
    }

    /// What one hit of this kind meets: on a piece by its chances, or on the first for a skill.
    pub fn against(&self, kind: u32, skill: bool, draw: &mut dyn FnMut() -> f64) -> f64 {
        let mut at = if skill { 0 } else { (draw() * 8.0) as u32 };
        let piece = self.pieces.iter().find(|piece| {
            let here = at < piece.chance_in_8;
            at = at.saturating_sub(piece.chance_in_8);
            here
        });
        let Some(piece) = piece.or(self.pieces.first()) else {
            return 0.0;
        };
        let bonus: f64 =
            piece.bonuses.iter().filter(|(against, _)| against.counts(kind)).map(|(_, bonus)| bonus).sum();
        piece.rating + bonus + self.shield
    }
}

/// A piece's rating and bonuses from its words (`combatmath.py:248-326`, `armour_of_piece`;
/// `level_scaled_rating` `:906`). A condition word is about the word right after it.
fn armor_words(modifiers: &[u32], level: u32) -> (f64, Vec<(Against, f64)>) {
    let mut rating = 0.0;
    let mut bonuses = Vec::new();
    let mut condition = Some(Against::Any);
    for (identifier, arg, arg2) in words(modifiers) {
        if identifier <= word::LAST_CONDITION {
            condition = match identifier {
                word::VS_ELEMENTAL => Some(Against::Elemental),
                word::VS_PHYSICAL => Some(Against::Physical),
                word::VS_TYPE => Some(Against::Type(arg)),
                // A condition on the situation, which is not judged yet: the bonus does not count.
                _ => None,
            };
            continue;
        }
        match identifier {
            word::ARMOR | word::SHIELD_REQUIRED => rating = f64::from(arg),
            word::ARMOR_BY_LEVEL => {
                let (low, high) = (f64::from(arg2), f64::from(arg));
                rating = low + (high - low) * f64::from(level.clamp(1, 20) - 1) / 19.0;
            }
            word::ARMOR_VS => bonuses.extend(condition.map(|against| (against, f64::from(arg)))),
            _ => {}
        }
        condition = Some(Against::Any);
    }
    (rating, bonuses)
}

/// The strike level of a rank at a level (`combatmath.py:628-633`).
pub fn strike_level(rank: u32, level: u32, rules: &DamageRules) -> f64 {
    let threshold = (f64::from(level) + rules.threshold_level_offset) / rules.threshold_level_divisor;
    let rank = f64::from(rank);
    if rank <= threshold {
        rules.per_rank * rank
    } else {
        rules.per_rank * threshold + rules.per_rank_above_threshold * (rank - threshold)
    }
}

/// The chance of a critical hit at a rank: the measured ranks, a straight line between two of them, and
/// the nearest end outside them (`combatmath.py:636-648`).
pub fn critical_chance(rank: u32, rules: &DamageRules) -> f64 {
    let table = &rules.critical_chance_by_rank;
    let above = table.iter().position(|(at, _)| *at >= rank);
    match above {
        Some(0) => table[0].1,
        Some(at) => {
            let ((low, from), (high, to)) = (table[at - 1], table[at]);
            from + (to - from) * f64::from(rank - low) / f64::from(high - low)
        }
        None => table.last().map_or(0.0, |(_, chance)| *chance),
    }
}

/// Damage met by armor: `base x 2^((strike level - armor) / 40)`, in whole points.
pub fn through_armor(base: f64, strike_level: f64, armor: f64, rules: &DamageRules) -> u32 {
    if rules.armor_divisor <= 0.0 {
        return 0;
    }
    (base * 2f64.powf((strike_level - armor) / rules.armor_divisor)).round().max(0.0) as u32
}

/// One hit's damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    /// Whole points of health.
    pub points: u32,
    /// Whether it is a critical hit.
    pub critical: bool,
}

/// Who strikes: what the arithmetic needs of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Striker {
    /// Its level.
    pub level: u32,
    /// Its rank in the weapon's attribute, when it has one or is a player.
    pub rank: Option<u32>,
    /// Whether the weapon's requirement is met.
    pub requirement_met: bool,
}

/// One weapon hit (`combatmath.py:651-670`), or `None` when the weapon states no damage. `draw` gives
/// numbers in `[0, 1)`. A critical takes the most the weapon rolls against less armor.
pub fn weapon_hit(
    weapon: &Weapon,
    striker: Striker,
    armor: &Armor,
    rules: &DamageRules,
    draw: &mut dyn FnMut() -> f64,
) -> Option<Hit> {
    let (low, high) = weapon.damage?;
    let strike = match (weapon.kind.attribute, striker.rank) {
        (Some(_), Some(rank)) => strike_level(rank, striker.level, rules),
        (Some(_), None) if !rules.unstated_rank_uses_level => 0.0,
        _ => rules.per_level * f64::from(striker.level),
    };
    let critical = draw() < critical_chance(striker.rank.unwrap_or(0), rules);
    let span = f64::from(high - low + 1);
    let roll = f64::from(low) + (draw() * span).floor().min(span - 1.0);
    let met = armor.against(weapon.damage_type, false, draw);
    let (roll, met) =
        if critical { (f64::from(high), met - weapon.kind.critical_armor_reduction) } else { (roll, met) };
    let roll = if striker.requirement_met { roll } else { roll / rules.unmet_requirement_divisor };
    Some(Hit { points: through_armor(roll, strike, met, rules), critical })
}

/// A number in `[0, 1)` from the operating system.
pub fn draw() -> f64 {
    let mut bytes = [0u8; 8];
    if getrandom::getrandom(&mut bytes).is_err() {
        return 0.5;
    }
    (u64::from_le_bytes(bytes) >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> CombatRules {
        CombatRules::load(std::path::Path::new("../config/flavors/Vanilla/World")).expect("the rules read")
    }

    /// Rurik's check against retail's isle (`test_agentlife.py:405-427`): a 15-22 sword with its 20%
    /// customisation at rank 13 lands 19 to 27 on 60 armor, 13 to 19 on 80, 9 to 14 on 100, and a
    /// critical on 60 is 39.
    #[test]
    fn the_formula_lands_on_the_measured_bands() {
        let rules = rules().damage;
        let strike = strike_level(13, 20, &rules);
        assert_eq!(strike, 62.0);
        for (armor, band) in [(60.0, (19, 27)), (80.0, (13, 19)), (100.0, (9, 14))] {
            let at = |roll: f64| through_armor(roll * 1.2, strike, armor, &rules);
            assert_eq!((at(15.0), at(22.0)), band, "armor {armor}");
        }
        assert_eq!(through_armor(22.0 * 1.2, strike, 40.0, &rules), 39);
    }

    #[test]
    fn the_critical_chance_is_the_measured_table() {
        let rules = rules().damage;
        assert_eq!(critical_chance(0, &rules), 0.0625);
        assert_eq!(critical_chance(12, &rules), 0.2368);
        assert!((critical_chance(10, &rules) - (0.1569 + 0.1860) / 2.0).abs() < 1e-12);
        assert_eq!(critical_chance(16, &rules), 0.3429);
    }

    /// The isle's own items: a sword stated as doing nothing, a shield, a bow of its second class.
    #[test]
    fn a_weapon_is_read_from_its_item() {
        let rules = rules();
        let sword = Weapon::of(27, &[0x24B8_0200, 0xA488_0000], &rules).expect("a sword");
        assert_eq!((sword.damage, sword.damage_type), (Some((0, 0)), 2));
        let staff = Weapon::of(26, &[0x24B8_0B00, 0x2698_0003, 0xA488_160B], &rules).expect("a staff");
        assert_eq!((staff.damage, staff.damage_type), (Some((11, 22)), 11));
        assert_eq!(staff.kind.shot.map(|shot| shot.projectile), Some(3));
        let axe = Weapon::of(2, &[0x2798_1207, 0x24B8_0200], &rules).expect("an axe");
        assert_eq!((axe.requirement, axe.damage), (Some((18, 7)), None));
        assert!(Weapon::of(24, &[], &rules).is_none(), "a shield is not a weapon");
    }

    /// Rurik's witness: a level 3 Warrior meets physical damage with 29 and any other with 9.
    #[test]
    fn a_foe_s_armor_is_its_level_s_and_its_profession_s() {
        let rules = rules();
        let warrior = Armor::of_level(3, 1, &rules);
        assert_eq!(warrior.against(2, false, &mut || 0.5), 29.0);
        assert_eq!(warrior.against(11, true, &mut || 0.5), 9.0);
    }

    /// `Armor: 25` and `Armor +20 (vs. physical damage)` on the chest, and nothing on the head.
    #[test]
    fn a_hit_lands_on_one_piece() {
        let rules = rules();
        let chest = [(572 << 20) | (25 << 8), 4 << 20, (527 << 20) | (20 << 8)];
        let armor = Armor::worn([(7u8, &chest[..])].into_iter(), 1, &rules);
        assert_eq!(armor.against(2, false, &mut || 0.0), 45.0);
        assert_eq!(armor.against(5, true, &mut || 0.99), 25.0, "a skill meets the chest");
        assert_eq!(armor.against(2, false, &mut || 0.99), 0.0, "the head is bare");
    }
}
