//! What a fight runs by: `combat-rules.json`, `death-rules.json` and `movement-rules.json` of the
//! flavor's world pack, read once at start-up with the other body rules (`Globals/ObjectMgr.rs`).
//!
//! AzerothCore keeps these in code and in `worldserver.conf` rates (`Unit::CalculateMeleeDamage`,
//! `Unit::MeleeDamageBonusDone`); here they are the flavor's, one ruleset for every body
//! (`docs/decisions/0020-mechanic-rules-are-the-flavors.md`). Where each number comes from is in the
//! files themselves.

use std::path::Path;

use common::configuration::json::Record;

use crate::globals::object_mgr::{not_negative, number, positive, read, refusal};

/// The file names inside the flavor's world pack.
pub const COMBAT_RULES_FILE: &str = "combat-rules.json";
/// See [`COMBAT_RULES_FILE`].
pub const DEATH_RULES_FILE: &str = "death-rules.json";
/// See [`COMBAT_RULES_FILE`].
pub const MOVEMENT_RULES_FILE: &str = "movement-rules.json";

/// What a ranged weapon shoots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    /// The projectile the client draws, unless the item states its own.
    pub projectile: u32,
    /// How fast it flies, in units per second.
    pub speed: f32,
    /// `0x00A4`'s last byte: 1 for an arrow or a spear.
    pub arrow: u8,
}

/// One kind of weapon.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponKind {
    /// Its name in the file.
    pub name: String,
    /// The item kind code.
    pub item_type: u8,
    /// Seconds from one swing to the next.
    pub attack_seconds: f32,
    /// How far it reaches.
    pub range: f32,
    /// The attribute its damage is read from; without one it strikes by its holder's level.
    pub attribute: Option<u32>,
    /// The armor a critical hit ignores.
    pub critical_armor_reduction: f64,
    /// What it shoots, when it is not a melee weapon.
    pub shot: Option<Shot>,
}

/// A bow's own class where it changes its range and its arrow's speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BowClass {
    /// The argument of the item's word 609.
    pub class: u32,
    /// How far it reaches.
    pub range: f32,
    /// How fast its arrow flies.
    pub speed: f32,
}

/// The damage arithmetic's numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DamageRules {
    /// Every this much armor halves damage.
    pub armor_divisor: f64,
    /// Strike level per attribute rank, up to the threshold.
    pub per_rank: f64,
    /// Strike level per rank above it.
    pub per_rank_above_threshold: f64,
    /// The threshold is `(level + offset) / divisor`.
    pub threshold_level_offset: f64,
    /// See `threshold_level_offset`.
    pub threshold_level_divisor: f64,
    /// Strike level per level, for skills, wands and staves.
    pub per_level: f64,
    /// Whether a body that is not a player and states no rank strikes by its level.
    pub unstated_rank_uses_level: bool,
    /// What a weapon whose requirement is not met divides its damage by.
    pub unmet_requirement_divisor: f64,
    /// The chance of a critical hit at each measured rank, lowest rank first.
    pub critical_chance_by_rank: Vec<(u32, f64)>,
}

/// Which damage a bonus to armor counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Against {
    /// Every kind.
    Any,
    /// Blunt, piercing and slashing.
    Physical,
    /// Cold, lightning, fire and earth.
    Elemental,
    /// One kind, by its number (`Combat/Damage.rs`, `DAMAGE_TYPES`).
    Type(u32),
}

/// One piece of a player's armor.
#[derive(Debug, Clone, PartialEq)]
pub struct PieceRule {
    /// Its name in the file.
    pub name: String,
    /// The item kind worn there.
    pub item_type: u8,
    /// How many of 8 hits land on it.
    pub chance_in_8: u32,
}

/// What a body's armor is when nothing states it, and where hits land.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArmorRules {
    /// Armor per level of a body that states none.
    pub foe_per_level: u32,
    /// What its profession adds: profession, against what, how much.
    pub foe_bonuses: Vec<(u8, Against, u32)>,
    /// The pieces of a player's armor.
    pub pieces: Vec<PieceRule>,
    /// The item kind of a shield.
    pub shield_item_type: u8,
}

/// `combat-rules.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CombatRules {
    /// The teams whose bodies are foes of everyone else, as the client is told them.
    pub foe_teams: Vec<u32>,
    /// How far a skill reaches.
    pub casting_range: f32,
    /// How far a touch skill reaches.
    pub touch_range: f32,
    /// How far a half-range skill reaches.
    pub half_range: f32,
    /// A swing lands after this part of the attack interval ...
    pub swing_part: f32,
    /// ... less these seconds ...
    pub swing_less: f32,
    /// ... and never sooner than these.
    pub swing_least: f32,
    /// The weapons.
    pub weapons: Vec<WeaponKind>,
    /// The bows that differ.
    pub bow_classes: Vec<BowClass>,
    /// How fast a skill's projectile flies when nobody measured it.
    pub skill_projectile_speed: f32,
    /// The measured ones: projectile, speed.
    pub skill_projectile_speeds: Vec<(u32, f32)>,
    /// The damage arithmetic.
    pub damage: DamageRules,
    /// Armor.
    pub armor: ArmorRules,
    /// Adrenaline one landed hit gives.
    pub adrenaline_strike: u32,
    /// Adrenaline per 1% of maximum health lost.
    pub adrenaline_per_percent: f32,
    /// Adrenaline is lost this long after the last hit given or taken.
    pub adrenaline_lost_after: f32,
}

impl CombatRules {
    /// Read and check `combat-rules.json`.
    pub fn load(world_pack: &Path) -> Result<Self, String> {
        let path = &world_pack.join(COMBAT_RULES_FILE);
        let document = read(path)?;
        let root = document.record("")?;
        let mut foe_teams = Vec::new();
        for team in root.strings("foe_teams")?.unwrap_or_default() {
            let code: [u8; 4] = team
                .as_bytes()
                .try_into()
                .map_err(|_| refusal(path, "foe_teams", &format!("names '{team}', not four characters")))?;
            foe_teams.push(u32::from_be_bytes(code));
        }
        let ranges = document.record("ranges")?;
        let swing = document.record("swing")?;
        let mut weapons: Vec<WeaponKind> = Vec::new();
        for row in &root.rows("weapons")? {
            let item_type = number(row, "item_type")?;
            if weapons.iter().any(|weapon| weapon.item_type == item_type) {
                return Err(refusal(path, row.at(), &format!("states item type {item_type} twice")));
            }
            weapons.push(WeaponKind {
                name: row.required("name")?,
                item_type,
                attack_seconds: positive(row, "attack_seconds")?,
                range: positive(row, "range")?,
                attribute: optional(row, "attribute")?,
                critical_armor_reduction: f64::from(not_negative(row, "critical_armor_reduction")?),
                shot: match row.text("projectile")? {
                    Some(_) => Some(Shot {
                        projectile: number(row, "projectile")?,
                        speed: positive(row, "projectile_speed")?,
                        arrow: number(row, "arrow")?,
                    }),
                    None => None,
                },
            });
        }
        let mut bow_classes = Vec::new();
        for row in &root.rows("bow_classes")? {
            bow_classes.push(BowClass {
                class: number(row, "class")?,
                range: positive(row, "range")?,
                speed: positive(row, "projectile_speed")?,
            });
        }
        let flying = document.record("skill_projectiles")?;
        let mut skill_projectile_speeds = Vec::new();
        for row in &flying.rows("measured")? {
            skill_projectile_speeds.push((number(row, "projectile")?, positive(row, "speed")?));
        }
        let damage = document.record("damage")?;
        let mut chances: Vec<(u32, f64)> = Vec::new();
        for row in &damage.rows("critical_chance_by_rank")? {
            let rank = number(row, "rank")?;
            if chances.last().is_some_and(|(last, _)| *last >= rank) {
                return Err(refusal(path, row.at(), "is not in rising order of rank"));
            }
            chances.push((rank, number(row, "chance")?));
        }
        if chances.is_empty() {
            return Err(refusal(path, "damage.critical_chance_by_rank", "states no rank"));
        }
        let armor = document.record("armor")?;
        let mut foe_bonuses = Vec::new();
        for row in &armor.rows("foe_bonuses")? {
            let against = match row.required("against")?.as_str() {
                "any" => Against::Any,
                "physical" => Against::Physical,
                "elemental" => Against::Elemental,
                other => return Err(refusal(path, row.at(), &format!("is against '{other}'"))),
            };
            foe_bonuses.push((number(row, "profession")?, against, number(row, "bonus")?));
        }
        let mut pieces = Vec::new();
        for row in &armor.rows("pieces")? {
            pieces.push(PieceRule {
                name: row.required("piece")?,
                item_type: number(row, "item_type")?,
                chance_in_8: number(row, "chance_in_8")?,
            });
        }
        if pieces.iter().map(|piece| piece.chance_in_8).sum::<u32>() != 8 {
            return Err(refusal(path, "armor.pieces", "do not add up to 8 chances"));
        }
        let adrenaline = document.record("adrenaline")?;
        Ok(Self {
            foe_teams,
            casting_range: positive(&ranges, "casting")?,
            touch_range: positive(&ranges, "touch")?,
            half_range: positive(&ranges, "half")?,
            swing_part: positive(&swing, "part_of_interval")?,
            swing_less: not_negative(&swing, "less_seconds")?,
            swing_least: not_negative(&swing, "least_seconds")?,
            weapons,
            bow_classes,
            skill_projectile_speed: positive(&flying, "default_speed")?,
            skill_projectile_speeds,
            damage: DamageRules {
                armor_divisor: f64::from(positive(&damage, "armor_divisor")?),
                per_rank: number(&damage, "per_rank")?,
                per_rank_above_threshold: number(&damage, "per_rank_above_threshold")?,
                threshold_level_offset: number(&damage, "threshold_level_offset")?,
                threshold_level_divisor: f64::from(positive(&damage, "threshold_level_divisor")?),
                per_level: number(&damage, "per_level")?,
                unstated_rank_uses_level: number::<u32>(&damage, "unstated_rank_uses_level")? != 0,
                unmet_requirement_divisor: f64::from(positive(&damage, "unmet_requirement_divisor")?),
                critical_chance_by_rank: chances,
            },
            armor: ArmorRules {
                foe_per_level: number(&armor, "foe_per_level")?,
                foe_bonuses,
                pieces,
                shield_item_type: number(&armor, "shield_item_type")?,
            },
            adrenaline_strike: number(&adrenaline, "strike")?,
            adrenaline_per_percent: not_negative(&adrenaline, "per_percent_of_health_lost")?,
            adrenaline_lost_after: positive(&adrenaline, "lost_after_seconds")?,
        })
    }

    /// Whether two teams fight each other: exactly one of them is a foe's.
    pub fn are_foes(&self, one: u32, other: u32) -> bool {
        self.foe_teams.contains(&one) != self.foe_teams.contains(&other)
    }

    /// The weapon an item kind is, when it is one.
    pub fn weapon(&self, item_type: u8) -> Option<&WeaponKind> {
        self.weapons.iter().find(|weapon| weapon.item_type == item_type)
    }

    /// When a swing lands, in seconds after it begins.
    pub fn swing_lands_after(&self, interval: f32) -> f32 {
        (self.swing_part * interval - self.swing_less).max(self.swing_least)
    }

    /// How fast a skill's projectile flies.
    pub fn skill_projectile_speed(&self, projectile: u32) -> f32 {
        self.skill_projectile_speeds
            .iter()
            .find(|(id, _)| *id == projectile)
            .map_or(self.skill_projectile_speed, |(_, speed)| *speed)
    }
}

/// `death-rules.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeathRules {
    /// What a player's death takes from its maximum health and energy, in percent.
    pub penalty_percent: u32,
    /// The most deaths take.
    pub most_penalty_percent: u32,
    /// The maps where a death takes nothing.
    pub no_penalty_maps: Vec<u32>,
    /// Seconds until a dead player comes back.
    pub return_after: f32,
    /// The health it comes back with, in percent of its maximum.
    pub return_health_percent: u32,
    /// The energy it comes back with, in percent.
    pub return_energy_percent: u32,
    /// How long after the lethal hit an NPC is told dead, in milliseconds.
    pub told_dead_after_ms: u64,
}

impl DeathRules {
    /// Read and check `death-rules.json`.
    pub fn load(world_pack: &Path) -> Result<Self, String> {
        let document = read(&world_pack.join(DEATH_RULES_FILE))?;
        let root = document.record("")?;
        let penalty = document.record("penalty")?;
        let back = document.record("return")?;
        Ok(Self {
            penalty_percent: number(&penalty, "percent_per_death")?,
            most_penalty_percent: number::<u32>(&penalty, "most_percent")?.min(99),
            no_penalty_maps: root.numbers("no_penalty_maps")?.unwrap_or_default(),
            return_after: positive(&back, "after_seconds")?,
            return_health_percent: number::<u32>(&back, "health_percent")?.clamp(1, 100),
            return_energy_percent: number::<u32>(&back, "energy_percent")?.min(100),
            told_dead_after_ms: number(&root, "body_told_dead_after_ms")?,
        })
    }
}

/// `movement-rules.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct MovementRules {
    /// The fastest the effects on a body make it, in percent of its own speed.
    pub fastest_percent: f32,
    /// The slowest, unless one effect alone slows it more.
    pub slowest_percent: f32,
}

impl Default for MovementRules {
    /// No limit: a world that read no rules.
    fn default() -> Self {
        Self { fastest_percent: f32::MAX, slowest_percent: 0.0 }
    }
}

impl MovementRules {
    /// Read and check `movement-rules.json`.
    pub fn load(world_pack: &Path) -> Result<Self, String> {
        let document = read(&world_pack.join(MOVEMENT_RULES_FILE))?;
        let speed = document.record("speed")?;
        Ok(Self {
            fastest_percent: positive(&speed, "fastest_percent")?,
            slowest_percent: not_negative(&speed, "slowest_percent")?,
        })
    }
}

/// A number the row may leave out.
fn optional(row: &Record<'_>, field: &str) -> Result<Option<u32>, String> {
    match row.text(field)? {
        Some(_) => number(row, field).map(Some),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use crate::globals::object_mgr::BodyRules;

    /// The Vanilla files read, with the recorded swing times out of the rule.
    #[test]
    fn the_vanilla_rules_read() {
        let rules = BodyRules::load("../config/flavors/Vanilla/World").expect("the rules read");
        let combat = &rules.combat;
        assert_eq!(combat.weapons.len(), 10);
        assert!((combat.swing_lands_after(1.33) - 0.565).abs() < 1e-4);
        assert!((combat.swing_lands_after(0.891) - 0.3455).abs() < 1e-4);
        let (mon1, nonc) = (u32::from_be_bytes(*b"mon1"), u32::from_be_bytes(*b"nonc"));
        assert!(combat.are_foes(mon1, nonc) && !combat.are_foes(mon1, mon1) && !combat.are_foes(nonc, nonc));
        assert!(rules.death.no_penalty_maps.contains(&146) && !rules.death.no_penalty_maps.contains(&280));
        assert_eq!(rules.movement.fastest_percent, 134.0);
    }
}
