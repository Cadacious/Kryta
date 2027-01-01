//! What a body holds of a fight: AzerothCore's `Unit` members `m_attacking`, `m_currentSpells`,
//! `m_deathState` and `m_attackTimer` (`Entities/Unit/Unit.h`), and the values its swings are worked out
//! from. The running copy changes them (`Combat/Fight.rs`, `Combat/Death.rs`, `Skills/Using.rs`); times
//! are the copy's own clock, in milliseconds.

use std::collections::{BTreeMap, BTreeSet};

use super::damage::{Armor, Striker, Weapon};
use crate::terrain::Pos;

/// A body's attack on another.
#[derive(Debug, Clone, PartialEq)]
pub struct Attack {
    /// Who is attacked.
    pub target: u32,
    /// Where the attack is in its swing.
    pub swing: Swing,
    /// Whether the client of this body was told it acts (notice 8).
    pub acting: bool,
    /// An attack skill the next swing carries.
    pub skill: Option<AttackSkill>,
}

/// An attack skill waiting for its swing, or in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackSkill {
    /// The skill.
    pub skill_id: u32,
    /// Which copy of it on the bar.
    pub copy: u32,
    /// The rank it is used at.
    pub rank: u32,
}

/// Where an attack is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Swing {
    /// Waiting for the next swing's time.
    Waiting,
    /// Walking to the target, last ordered to this point.
    Approaching((f32, f32)),
    /// A swing has begun and lands then.
    Begun {
        /// When it lands.
        lands: u64,
    },
}

/// A skill in use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Using {
    /// The skill.
    pub skill_id: u32,
    /// Which copy of it on the bar.
    pub copy: u32,
    /// Who it is used on.
    pub target: Option<u32>,
    /// The rank it is used at.
    pub rank: u32,
    /// Where it is.
    pub phase: UsePhase,
}

/// Where a skill in use is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UsePhase {
    /// Walking into range, last ordered to this point.
    Approaching((f32, f32)),
    /// Activating until then.
    Activating(u64),
    /// Done; the body is held until then.
    Aftercast(u64),
}

/// A death.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Death {
    /// When the body died.
    pub at: u64,
    /// Whether what follows the death was told: an NPC's death itself, a player's countdown.
    pub told: bool,
    /// When it comes back by itself.
    pub returns_at: Option<u64>,
}

/// Where a body comes back.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Home {
    /// The point.
    pub at: Pos,
    /// Which way it faces there.
    pub facing: (f32, f32),
}

/// What a body holds of a fight.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fighter {
    /// Whether the body is a player's.
    pub is_player: bool,
    /// The team the clients are told it is of.
    pub team: u32,
    /// Its level.
    pub level: u32,
    /// Its profession.
    pub profession: u8,
    /// The weapon in its hand.
    pub weapon: Option<Weapon>,
    /// Its armor.
    pub armor: Armor,
    /// Its attribute ranks. A player's that is not here is 0; another body's is not stated.
    pub ranks: BTreeMap<u32, u32>,
    /// The skills on its bar.
    pub bar: Vec<u32>,
    /// Who it attacks.
    pub attack: Option<Attack>,
    /// When its next swing may begin.
    pub next_swing: u64,
    /// The attack speed the clients were last told.
    pub told_attack_seconds: Option<f32>,
    /// The skill it is using.
    pub using: Option<Using>,
    /// The skills that are recharging, and until when.
    pub recharging: BTreeMap<u32, u64>,
    /// The adrenaline each adrenal skill of its bar has.
    pub adrenaline: BTreeMap<u32, u32>,
    /// The last hit it gave or took.
    pub last_hit: Option<u64>,
    /// The numbers of its projectiles in the air.
    pub shots: BTreeSet<u32>,
    /// Its death, while it is dead.
    pub death: Option<Death>,
    /// Where it comes back.
    pub home: Home,
    /// How long after its death a body that is not a player's comes back, in milliseconds. `None` stays
    /// dead.
    pub respawn_after: Option<u64>,
}

impl Fighter {
    /// Its rank in an attribute, or `None` when nothing states it.
    pub fn rank(&self, attribute: u32) -> Option<u32> {
        self.ranks.get(&attribute).copied().or(self.is_player.then_some(0))
    }

    /// It as the one who strikes with a weapon.
    pub fn striker(&self, weapon: &Weapon) -> Striker {
        Striker {
            level: self.level,
            rank: weapon.kind.attribute.and_then(|attribute| self.rank(attribute)),
            // A body that states no rank is not held to the requirement of the weapon it was given.
            requirement_met: weapon
                .requirement
                .is_none_or(|(attribute, needed)| self.rank(attribute).is_none_or(|rank| rank >= needed)),
        }
    }

    /// Whether it is dead.
    pub fn is_dead(&self) -> bool {
        self.death.is_some()
    }
}
