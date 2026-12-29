//! The effects on a body that last: AzerothCore's `Aura`
//! (`src/server/game/Spells/Auras/SpellAuras.{h,cpp}`), and the list a unit holds of them
//! (`Unit::m_ownedAuras`, `Entities/Unit/Unit.h`).
//!
//! An [`ActiveEffect`] is one skill in force on one body: which skill, who put it there, at what rank, for how
//! long, and what it changes. What it changes is read from the skill's own file (`Does.rs`,
//! `lasting[].changes`), so the amounts are the flavor's. The body is never set by hand: its
//! degeneration, its maximum health, its speed and the status word its client is sent are all worked out
//! from the list ([`ActiveEffects`]), so taking an effect off undoes exactly what it did.
//!
//! **What is carried today: the ten conditions.** Of what they change, health degeneration, maximum
//! health and movement speed act. The rest is on the body, timed and shown, and does nothing yet: the
//! misses of Blind, the casting of Dazed, the damage and attributes of Weakness, the armor of Cracked
//! Armor, the healing of Deep Wound and the spreading of Disease wait for attacks, casting, attributes,
//! armor and healing (`docs/port/34-world-simulation.md`). Hexes, enchantments and the other kinds are not
//! carried yet and are refused.
//!
//! **The same skill twice** (28 live recordings, 1,611 conditions put on a body that had that condition):
//! AzerothCore's rule is the one they show. The same skill from the same caster renews the effect that is
//! there; from another caster it is a second effect with its own time
//! (`Unit::_TryStackingOrRefreshingExistingAura`, `Unit.cpp:4386-4443`). Its changes count once: two
//! Burnings were -7, never -14.

use std::time::Duration;

use super::does::{Change, Part, PartKind, Source};
use super::factory::{Amount, amount};
use super::record::Skill;
use crate::data_stores::skill_table::SkillRecord;

/// The record's type column for a condition (Bleeding, 478, and the nine others).
pub const CONDITION_TYPE: u32 = 8;

/// The bits of `0x00F1`, the status word (`docs/port/28-skill-system.md`, the effect messages;
/// `docs/evidence/recordings-2026-12-02/isle-conditions-torches-death.md`). The client colours the health
/// bar by them.
pub mod status {
    /// Bleeding.
    pub const BLEEDING: u32 = 0x0001;
    /// Any condition.
    pub const CONDITION: u32 = 0x0002;
    /// Crippled.
    pub const CRIPPLED: u32 = 0x0008;
    /// Deep Wound: the end of the bar is grey.
    pub const DEEP_WOUND: u32 = 0x0020;
    /// Poison or Disease: the bar is green.
    pub const POISON_OR_DISEASE: u32 = 0x0040;
}

/// What the client is shown for a condition: its bit beside [`status::CONDITION`], and the mark that
/// properties 6 and 7 put on the body and take off. Crippled and Deep Wound have no mark; Weakness and
/// Cracked Armor share one (`recordings/client/feature/isle/students.jsonl`, the ten students).
const CONDITIONS: [(u32, u32, Option<u32>); 10] = [
    (478, status::BLEEDING, Some(23)),          // Bleeding
    (479, 0, Some(24)),                         // Blind
    (480, 0, Some(25)),                         // Burning
    (481, status::CRIPPLED, None),              // Crippled
    (482, status::DEEP_WOUND, None),            // Deep Wound
    (483, status::POISON_OR_DISEASE, Some(26)), // Disease
    (484, status::POISON_OR_DISEASE, Some(27)), // Poison
    (485, 0, Some(28)),                         // Dazed
    (486, 0, Some(29)),                         // Weakness
    (2077, 0, Some(29)),                        // Cracked Armor
];

/// One change an effect makes to its body: AzerothCore's `AuraEffect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectChange {
    /// Health degeneration, in pips.
    HealthDegeneration {
        /// How many pips are lost.
        pips: u32,
    },
    /// Maximum health lowered by a part of itself.
    MaximumHealth {
        /// How much of it, in percent.
        percent: u32,
        /// The most health it takes.
        cap: Option<u32>,
    },
    /// Movement slowed.
    MovementSpeed {
        /// By how much, in percent.
        percent: u32,
    },
}

impl EffectChange {
    /// The change a skill's file states, at a rank. `None` is a change this server does not act on yet;
    /// an error is one it acts on whose amount does not read.
    fn read(change: &Change, record: &SkillRecord, rank: u32) -> Result<Option<Self>, String> {
        let lowered = |kind: PartKind| -> Result<Option<u32>, String> {
            match change.by.iter().find(|part| part.part == kind) {
                Some(part) => part_amount(part, record, rank).map(Some),
                None => Ok(None),
            }
        };
        let needed = |kind: PartKind| {
            lowered(kind)?.ok_or_else(|| format!("{} states no {}", change.change.is, kind.name()))
        };
        // Each is a loss, written with its sign: "-3", "-20%", "-50%". A gain is another subject.
        let is_loss = change
            .by
            .iter()
            .any(|part| matches!(part.part, PartKind::Base | PartKind::Percent) && part.value.starts_with('-'));
        if !is_loss {
            return Ok(None);
        }
        Ok(match change.change.is.as_str() {
            "health_degeneration" => Some(Self::HealthDegeneration { pips: needed(PartKind::Base)? }),
            "maximum_health" => Some(Self::MaximumHealth {
                percent: needed(PartKind::Percent)?.min(100),
                cap: lowered(PartKind::Cap)?,
            }),
            "movement_speed" => Some(Self::MovementSpeed {
                percent: needed(PartKind::Percent)?.min(100),
            }),
            _ => None,
        })
    }
}

/// A part's number without its sign: the record's amount at the rank, or the fixed number the file
/// writes.
fn part_amount(part: &Part, record: &SkillRecord, rank: u32) -> Result<u32, String> {
    let from_record = |which| {
        amount(record, which, rank)
            .ok_or_else(|| format!("the record holds no {} for {:?}", part.from.name(), part.value))
    };
    match part.from {
        Source::Scale => from_record(Amount::Scale),
        Source::BonusScale => from_record(Amount::BonusScale),
        Source::Duration => from_record(Amount::Duration),
        Source::Fixed => part
            .value
            .trim_start_matches(['-', '+'])
            .trim_end_matches('%')
            .parse()
            .map_err(|_| format!("{:?} is not a number", part.value)),
        Source::Code | Source::Other => Err(format!("{:?} comes from no amount", part.value)),
    }
}

/// One skill in force on a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveEffect {
    /// The skill.
    pub skill_id: u32,
    /// The agent that put it there (`Aura::GetCasterGUID`).
    pub caster: u32,
    /// The rank it was put there at.
    pub rank: u32,
    /// The number the client knows it by on this body. Given by [`ActiveEffects::insert`].
    pub effect_id: u32,
    /// How long it lasts (`Aura::GetMaxDuration`).
    pub duration: Duration,
    /// How long is left (`Aura::GetDuration`).
    pub remaining: Duration,
    changes: Vec<EffectChange>,
    status: u32,
    mark: Option<u32>,
}

impl ActiveEffect {
    /// A skill as an effect at a rank, for its own duration; or why it cannot be one.
    pub fn new(skill: &Skill, caster: u32, rank: u32) -> Result<Self, String> {
        let shown = CONDITIONS.iter().find(|(id, _, _)| *id == skill.id);
        let Some((_, bit, mark)) = shown.filter(|_| skill.client.skill_type == CONDITION_TYPE) else {
            return Err(format!("{} ({}) is not an effect this server puts on a body yet", skill.name, skill.id));
        };
        let seconds = amount(&skill.client, Amount::Duration, rank)
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| format!("{} ({}) states no duration", skill.name, skill.id))?;
        let mut changes = Vec::new();
        for lasting in skill.does.iter().flat_map(|does| does.lasting.iter()) {
            for change in &lasting.changes {
                let read = EffectChange::read(change, &skill.client, rank)
                    .map_err(|error| format!("{} ({}): {error}", skill.name, skill.id))?;
                changes.extend(read);
            }
        }
        let duration = Duration::from_secs(u64::from(seconds));
        Ok(Self {
            skill_id: skill.id,
            caster,
            rank,
            effect_id: 0,
            duration,
            remaining: duration,
            changes,
            status: status::CONDITION | bit,
            mark: *mark,
        })
    }

    /// The mark properties 6 and 7 show for it.
    pub fn mark(&self) -> Option<u32> {
        self.mark
    }
}

/// What came of putting an effect on a body that may already have it from the same caster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// It has none: this is a new effect.
    New,
    /// The one it has starts its time again.
    Renewed {
        /// The effect renewed.
        effect_id: u32,
    },
    /// The one it has lasts longer than the new one would, and stays as it is: a condition put on again
    /// keeps its time unless the new one is longer (`docs/evidence/mechanics-inventory/effects.md`).
    Kept,
}

/// Every effect on a body, and what they come to together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveEffects {
    owned: Vec<ActiveEffect>,
}

impl ActiveEffects {
    /// The effects, in the order they were put there.
    pub fn iter(&self) -> impl Iterator<Item = &ActiveEffect> {
        self.owned.iter()
    }

    /// Renew the effect of the same skill from the same caster, when there is one
    /// (`Unit::_TryStackingOrRefreshingExistingAura`).
    pub fn refresh(&mut self, effect: &ActiveEffect) -> Refresh {
        let same = |own: &&mut ActiveEffect| own.skill_id == effect.skill_id && own.caster == effect.caster;
        let Some(own) = self.owned.iter_mut().find(same) else {
            return Refresh::New;
        };
        if effect.duration < own.remaining {
            return Refresh::Kept;
        }
        own.rank = effect.rank;
        own.duration = effect.duration;
        own.remaining = effect.duration;
        own.changes.clone_from(&effect.changes);
        Refresh::Renewed { effect_id: own.effect_id }
    }

    /// Put an effect on the body, and answer the number it is given: the smallest one free, because the
    /// client keeps them in a small array and retail uses a number again once it is free.
    pub fn insert(&mut self, mut effect: ActiveEffect) -> u32 {
        let free = (1..).find(|id| self.owned.iter().all(|own| own.effect_id != *id)).unwrap_or(1);
        effect.effect_id = free;
        self.owned.push(effect);
        free
    }

    /// Take one effect off.
    pub fn remove(&mut self, effect_id: u32) -> Option<ActiveEffect> {
        let at = self.owned.iter().position(|own| own.effect_id == effect_id)?;
        Some(self.owned.remove(at))
    }

    /// Run every effect's time by `diff`, and answer the numbers of those that are over
    /// (`Unit::_UpdateSpells`, `Aura::UpdateOwner`).
    pub fn update(&mut self, diff: Duration) -> Vec<u32> {
        for own in &mut self.owned {
            own.remaining = own.remaining.saturating_sub(diff);
        }
        self.owned.iter().filter(|own| own.remaining.is_zero()).map(|own| own.effect_id).collect()
    }

    /// The status word of `0x00F1`.
    pub fn status_word(&self) -> u32 {
        self.owned.iter().fold(0, |word, own| word | own.status)
    }

    /// Whether an effect on the body shows this mark.
    pub fn shows(&self, mark: u32) -> bool {
        self.owned.iter().any(|own| own.mark == Some(mark))
    }

    /// The pips of health degeneration: every skill's, each counted once at its strongest.
    pub fn degeneration_pips(&self) -> u32 {
        let mut by_skill = std::collections::BTreeMap::new();
        for own in &self.owned {
            for change in &own.changes {
                if let EffectChange::HealthDegeneration { pips } = change {
                    let strongest: &mut u32 = by_skill.entry(own.skill_id).or_default();
                    *strongest = (*strongest).max(*pips);
                }
            }
        }
        by_skill.values().sum()
    }

    /// How much maximum health the effects take from a body whose maximum is `max_health` without them.
    /// Only Deep Wound does today.
    pub fn maximum_health_lost(&self, max_health: u32) -> u32 {
        self.changes()
            .filter_map(|change| match change {
                EffectChange::MaximumHealth { percent, cap } => {
                    let part = u64::from(max_health) * u64::from(*percent) / 100;
                    let part = u32::try_from(part).unwrap_or(u32::MAX);
                    Some(cap.map_or(part, |cap| part.min(cap)))
                }
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// How much slower the body moves, in percent. Only Crippled slows today.
    pub fn slowed_percent(&self) -> u32 {
        self.changes()
            .filter_map(|change| match change {
                EffectChange::MovementSpeed { percent } => Some(*percent),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    fn changes(&self) -> impl Iterator<Item = &EffectChange> {
        self.owned.iter().flat_map(|own| own.changes.iter())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::skills::Catalog;

    /// The flavor's ten conditions, from its own files.
    pub(crate) fn conditions() -> Catalog {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../config/flavors/Vanilla/World/skills/other/common");
        Catalog::of(CONDITIONS.iter().map(|(id, _, _)| {
            let home = std::fs::read_dir(&folder)
                .expect("the folder lists")
                .map(|entry| entry.expect("an entry").path())
                .find(|path| crate::skills::catalog::folder_id(path) == Some(*id))
                .expect("the condition has a folder");
            let text = std::fs::read_to_string(home.join("skill.json")).expect("its file reads");
            Skill::from_json(&text).expect("its file is a skill")
        }))
    }

    fn effect(id: u32, caster: u32) -> ActiveEffect {
        ActiveEffect::new(conditions().get(id).expect("a condition"), caster, 0).expect("an effect")
    }

    /// What each condition's file states, as the recordings show it: -3, -7, -4, -4, 460 to 368, half
    /// speed.
    #[test]
    fn the_ten_conditions_read_from_their_files() {
        let changes = |id| effect(id, 1).changes;
        assert_eq!(changes(478), [EffectChange::HealthDegeneration { pips: 3 }]);
        assert_eq!(changes(480), [EffectChange::HealthDegeneration { pips: 7 }]);
        assert_eq!(changes(483), [EffectChange::HealthDegeneration { pips: 4 }]);
        assert_eq!(changes(484), [EffectChange::HealthDegeneration { pips: 4 }]);
        assert_eq!(changes(481), [EffectChange::MovementSpeed { percent: 50 }]);
        assert_eq!(changes(482), [EffectChange::MaximumHealth { percent: 20, cap: Some(100) }]);
        for shown_only in [479, 485, 486, 2077] {
            assert_eq!(changes(shown_only), []);
        }
    }

    #[test]
    fn the_status_word_is_worked_out_from_the_list() {
        let mut effects = ActiveEffects::default();
        let bleeding = effects.insert(effect(478, 1));
        assert_eq!(effects.status_word(), 0x3);
        effects.insert(effect(481, 1));
        assert_eq!(effects.status_word(), 0xB);
        effects.insert(effect(484, 1));
        effects.insert(effect(482, 1));
        assert_eq!(effects.status_word(), 0x6B);
        effects.remove(bleeding);
        assert_eq!(effects.status_word(), 0x6A);
    }

    #[test]
    fn different_conditions_add_and_the_same_one_counts_once() {
        let mut effects = ActiveEffects::default();
        effects.insert(effect(480, 1));
        effects.insert(effect(480, 2));
        assert_eq!(effects.degeneration_pips(), 7, "two Burnings are one");
        effects.insert(effect(478, 1));
        assert_eq!(effects.degeneration_pips(), 10);
    }

    #[test]
    fn a_deep_wound_takes_a_fifth_and_never_more_than_its_cap() {
        let mut effects = ActiveEffects::default();
        assert_eq!(effects.maximum_health_lost(460), 0);
        effects.insert(effect(482, 1));
        assert_eq!(effects.maximum_health_lost(460), 92);
        assert_eq!(effects.maximum_health_lost(900), 100);
    }

    #[test]
    fn the_same_caster_renews_and_another_adds() {
        let mut effects = ActiveEffects::default();
        let first = effect(478, 1);
        assert_eq!(effects.refresh(&first), Refresh::New);
        let id = effects.insert(first.clone());
        effects.update(Duration::from_secs(5));
        assert_eq!(effects.refresh(&first), Refresh::Renewed { effect_id: id });
        assert_eq!(effects.iter().next().map(|own| own.remaining), Some(first.duration));
        let shorter = ActiveEffect { duration: Duration::from_secs(1), ..first };
        assert_eq!(effects.refresh(&shorter), Refresh::Kept);
        assert_eq!(effects.refresh(&effect(478, 2)), Refresh::New);
    }

    #[test]
    fn an_effect_ends_with_its_time_and_its_number_is_used_again() {
        let mut effects = ActiveEffects::default();
        let burning = effects.insert(effect(480, 1));
        let bleeding = effects.insert(effect(478, 1));
        assert_eq!((burning, bleeding), (1, 2));
        assert!(effects.update(Duration::from_millis(2_999)).is_empty());
        assert_eq!(effects.update(Duration::from_millis(1)), [burning]);
        effects.remove(burning);
        assert_eq!(effects.insert(effect(484, 1)), 1);
    }
}
