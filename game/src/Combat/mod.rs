//! `game/Combat/` - the reference's `src/server/game/Combat/` (4 files), and the part of its
//! `Entities/Unit/Unit.cpp` that fights: attacking, damage, healing and death.
//!
//! - `Rules.rs`: the flavor's numbers;
//! - `Damage.rs`: the arithmetic of a hit, a body's weapon and its armor;
//! - `Fighter.rs`: what a body holds of a fight;
//! - `Fight.rs`: attacking, as the running copy does it for every body - a player's or not;
//! - `Death.rs`: a body whose health reaches 0, and its return.
//!
//! Using a skill is `Skills/Using.rs`. What decides to attack or to use a skill is a player's client
//! (`Handlers/CombatHandler.rs`) or a behaviour (`Behaviour/UnitAI.rs`); both call the same functions.

#[path = "Damage.rs"]
pub mod damage;
#[path = "Death.rs"]
pub mod death;
#[path = "Fight.rs"]
pub mod fight;
#[path = "Fighter.rs"]
pub mod fighter;
#[path = "Rules.rs"]
pub mod rules;

pub use fight::Refusal;
pub use fighter::Fighter;

/// Everything a running copy reads while it advances its bodies: the flavor's rules, its skills, and the
/// ground. The world owns all three and hands them to each step.
#[derive(Clone, Copy)]
pub struct Laws<'a> {
    /// The flavor's rules.
    pub rules: &'a crate::globals::object_mgr::BodyRules,
    /// The flavor's skills.
    pub skills: &'a crate::skills::Catalog,
    /// Where a body can walk.
    pub graphs: &'a crate::terrain::pathfind::PathGraphs,
}

#[cfg(test)]
#[path = "Tests.rs"]
mod tests;
