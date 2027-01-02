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
//! **What is carried today.** Every skill that leaves something in force for a time the record states:
//! conditions, hexes, enchantments, stances, shouts and the other kinds. Of what they change, health
//! regeneration and degeneration, maximum health and movement speed act. The rest is on the body, timed and
//! shown, and does nothing yet: the misses of Blind, the casting of Dazed, the damage and attributes of
//! Weakness, the armor of Cracked Armor, the healing of Deep Wound, the spreading of Disease, and every
//! change that depends on a condition or on a count (`docs/port/34-world-simulation.md`).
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
use crate::combat::rules::MovementRules;
use crate::data_stores::skill_table::SkillRecord;

/// The record's type column for a condition (Bleeding, 478, and the nine others).
pub const CONDITION_TYPE: u32 = 8;
/// The same for a hex.
pub const HEX_TYPE: u32 = 4;
/// The same for an enchantment.
pub const ENCHANTMENT_TYPE: u32 = 6;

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
    /// The body is dead.
    pub const DEAD: u32 = 0x0010;
    /// Any enchantment.
    pub const ENCHANTED: u32 = 0x0080;
    /// A hex that degenerates health.
    pub const DEGENERATING_HEX: u32 = 0x0400;
    /// Any hex.
    pub const HEXED: u32 = 0x0800;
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

/// The mark every hex shows, and the one the hexes of a profession add: Necromancer, Mesmer. Read over
/// every live recording that shows one (`docs/port/09-parity-audit.md`, "Effects other than conditions").
const HEX_MARK: u32 = 1;
const HEX_MARKS_OF_PROFESSION: [(u8, u32); 2] = [(4, 9), (5, 4)];
/// The mark every enchantment shows, and the only two skills seen to add their own.
const ENCHANTMENT_MARK: u32 = 13;
const ENCHANTMENT_MARKS: [(u32, u32); 2] = [(160, 11), (984, 18)];

/// What a skill in force shows: its bits of the status word, and its marks.
fn shown(skill: &Skill, degenerates: bool) -> (u32, Vec<u32>) {
    match skill.client.skill_type {
        CONDITION_TYPE => match CONDITIONS.iter().find(|(id, _, _)| *id == skill.id) {
            Some((_, bit, mark)) => (status::CONDITION | bit, mark.iter().copied().collect()),
            None => (status::CONDITION, Vec::new()),
        },
        HEX_TYPE => {
            let of = HEX_MARKS_OF_PROFESSION.iter().find(|(of, _)| *of == skill.client.profession);
            let bits = status::HEXED | if degenerates { status::DEGENERATING_HEX } else { 0 };
            (bits, std::iter::once(HEX_MARK).chain(of.map(|(_, mark)| *mark)).collect())
        }
        ENCHANTMENT_TYPE => {
            let own = ENCHANTMENT_MARKS.iter().find(|(id, _)| *id == skill.id);
            (status::ENCHANTED, std::iter::once(ENCHANTMENT_MARK).chain(own.map(|(_, mark)| *mark)).collect())
        }
        // A stance, a shout, a preparation: retail shows nothing on the body.
        _ => (0, Vec::new()),
    }
}

/// One change an effect makes to its body: AzerothCore's `AuraEffect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectChange {
    /// Health gained or lost, in pips.
    HealthPips(i32),
    /// Maximum health lowered by a part of itself.
    MaximumHealthLost {
        /// How much of it, in percent.
        percent: u32,
        /// The most health it takes.
        cap: Option<u32>,
    },
    /// Maximum health raised by a number of points.
    MaximumHealthGained(u32),
    /// Movement speed, in percent of the body's own.
    MovementSpeed(u32),
}

impl EffectChange {
    /// The change a skill's file states, at a rank. `None` is a change this server does not act on yet:
    /// another subject, one that depends on a condition, a count or other bodies, or one the caster gets.
    /// An error is one it acts on whose amount does not read.
    fn read(change: &Change, record: &SkillRecord, rank: u32) -> Result<Option<Self>, String> {
        // Bleeding, Poison and Disease name the fleshy bodies they act on. No body states yet that it is
        // not one, so they act on every body.
        if change.conditions.iter().any(|condition| condition.is != "creature_type" || !condition.says.contains("fleshy"))
            || change.applies_to.is_some()
            || change.change.says.contains("caster")
            || change.by.iter().any(|part| !matches!(part.part, PartKind::Base | PartKind::Percent | PartKind::Cap))
        {
            return Ok(None);
        }
        let of = |kind: PartKind| change.by.iter().find(|part| part.part == kind);
        let (base, percent) = (of(PartKind::Base), of(PartKind::Percent));
        let pips = |part: &Part| -> Result<i32, String> {
            i32::try_from(part_amount(part, record, rank)?).map_err(|error| error.to_string())
        };
        Ok(match (change.change.is.as_str(), base, percent) {
            // Always a loss, whether the file writes it "-3" or "1...3".
            ("health_degeneration", Some(base), None) => Some(Self::HealthPips(-pips(base)?)),
            ("health_regeneration", Some(base), None) if !is_loss(base) => Some(Self::HealthPips(pips(base)?)),
            ("maximum_health", None, Some(percent)) if is_loss(percent) => Some(Self::MaximumHealthLost {
                percent: part_amount(percent, record, rank)?.min(100),
                cap: of(PartKind::Cap).map(|cap| part_amount(cap, record, rank)).transpose()?,
            }),
            ("maximum_health", Some(base), None) if !is_loss(base) => {
                Some(Self::MaximumHealthGained(part_amount(base, record, rank)?))
            }
            ("movement_speed", None, Some(percent)) => {
                let by = part_amount(percent, record, rank)?;
                Some(Self::MovementSpeed(if is_loss(percent) { 100 - by.min(100) } else { 100 + by }))
            }
            _ => None,
        })
    }
}

/// Whether a file writes an amount as a loss: "-66%", "50% slower".
fn is_loss(part: &Part) -> bool {
    part.value.starts_with('-') || part.value.contains("slower")
}

/// A part's number without its sign and its words: the record's amount at the rank, or the fixed number
/// the file writes ("-50%", "25% faster", "+10").
pub(super) fn part_amount(part: &Part, record: &SkillRecord, rank: u32) -> Result<u32, String> {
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
            .split(|letter: char| !letter.is_ascii_digit())
            .next()
            .unwrap_or_default()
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
    unread: Vec<String>,
    status: u32,
    marks: Vec<u32>,
}

impl ActiveEffect {
    /// A skill as an effect at a rank, for its own duration; or why it cannot be one.
    pub fn new(skill: &Skill, caster: u32, rank: u32) -> Result<Self, String> {
        Self::named(skill, None, caster, rank, None)
    }

    /// One of the things a skill leaves in force, by the name its file gives it - a skill may leave two,
    /// on two bodies - for `seconds`, or for the skill's own duration.
    pub fn named(
        skill: &Skill,
        name: Option<&str>,
        caster: u32,
        rank: u32,
        seconds: Option<u32>,
    ) -> Result<Self, String> {
        let left: Vec<_> = skill
            .does
            .iter()
            .flat_map(|does| does.lasting.iter())
            .filter(|lasting| name.is_none_or(|name| lasting.name == name))
            .collect();
        if left.is_empty() && skill.client.skill_type != CONDITION_TYPE {
            return Err(format!("{} ({}) leaves nothing in force", skill.name, skill.id));
        }
        let seconds = seconds
            .or_else(|| amount(&skill.client, Amount::Duration, rank))
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| format!("{} ({}) states no duration", skill.name, skill.id))?;
        let (mut changes, mut unread) = (Vec::new(), Vec::new());
        for change in left.iter().flat_map(|lasting| lasting.changes.iter()) {
            match EffectChange::read(change, &skill.client, rank) {
                Ok(read) => changes.extend(read),
                Err(why) => unread.push(why),
            }
        }
        let degenerates = changes.iter().any(|change| matches!(change, EffectChange::HealthPips(pips) if *pips < 0));
        let (status, marks) = shown(skill, degenerates);
        let duration = Duration::from_secs(u64::from(seconds));
        Ok(Self {
            skill_id: skill.id,
            caster,
            rank,
            effect_id: 0,
            duration,
            remaining: duration,
            changes,
            unread,
            status,
            marks,
        })
    }

    /// The changes it does not make because their amount does not read, and why.
    pub fn unread(&self) -> &[String] {
        &self.unread
    }

    /// The marks properties 6 and 7 show for it.
    pub fn marks(&self) -> &[u32] {
        &self.marks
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
        self.owned.iter().any(|own| own.marks.contains(&mark))
    }

    /// The pips of health every effect gives and takes together, each skill counted once in each
    /// direction at its strongest.
    pub fn health_pips(&self) -> i32 {
        let mut by_skill: std::collections::BTreeMap<u32, (i32, i32)> = std::collections::BTreeMap::new();
        for own in &self.owned {
            for change in &own.changes {
                if let EffectChange::HealthPips(pips) = change {
                    let (taken, given) = by_skill.entry(own.skill_id).or_default();
                    *taken = (*taken).min(*pips);
                    *given = (*given).max(*pips);
                }
            }
        }
        by_skill.values().map(|(taken, given)| taken + given).sum()
    }

    /// Maximum health with the effects, of a body whose maximum is `max_health` without them: the largest
    /// part lost (Deep Wound), and every skill's points gained once.
    pub fn maximum_health(&self, max_health: u32) -> u32 {
        let lost = self.changes().filter_map(|(_, change)| match change {
            EffectChange::MaximumHealthLost { percent, cap } => {
                let part = u64::from(max_health) * u64::from(*percent) / 100;
                let part = u32::try_from(part).unwrap_or(u32::MAX);
                Some(cap.map_or(part, |cap| part.min(cap)))
            }
            _ => None,
        });
        let mut gained = std::collections::BTreeMap::new();
        for (skill, change) in self.changes() {
            if let EffectChange::MaximumHealthGained(points) = change {
                let most: &mut u32 = gained.entry(skill).or_default();
                *most = (*most).max(*points);
            }
        }
        max_health
            .saturating_sub(lost.max().unwrap_or(0))
            .saturating_add(gained.values().fold(0, |sum: u32, points| sum.saturating_add(*points)))
    }

    /// The body's speed with the effects, in percent of its own: every skill's multiplied together, held
    /// between the flavor's limits. One effect that alone slows more than the limit keeps its own amount
    /// (`movement-rules.json`).
    pub fn speed_percent(&self, limits: &MovementRules) -> f32 {
        let mut by_skill: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
        for (skill, change) in self.changes() {
            if let EffectChange::MovementSpeed(percent) = change {
                let furthest = by_skill.entry(skill).or_insert(*percent);
                if percent.abs_diff(100) > furthest.abs_diff(100) {
                    *furthest = *percent;
                }
            }
        }
        if by_skill.is_empty() {
            return 100.0;
        }
        let together = by_skill.values().fold(100.0, |speed, percent| speed * *percent as f32 / 100.0);
        let slowest_alone = by_skill.values().copied().min().unwrap_or(100) as f32;
        together.min(limits.fastest_percent).max(limits.slowest_percent.min(slowest_alone))
    }

    fn changes(&self) -> impl Iterator<Item = (u32, &EffectChange)> {
        self.owned.iter().flat_map(|own| own.changes.iter().map(|change| (own.skill_id, change)))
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
        assert_eq!(changes(478), [EffectChange::HealthPips(-3)]);
        assert_eq!(changes(480), [EffectChange::HealthPips(-7)]);
        assert_eq!(changes(483), [EffectChange::HealthPips(-4)]);
        assert_eq!(changes(484), [EffectChange::HealthPips(-4)]);
        assert_eq!(changes(481), [EffectChange::MovementSpeed(50)]);
        assert_eq!(changes(482), [EffectChange::MaximumHealthLost { percent: 20, cap: Some(100) }]);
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
        assert_eq!(effects.health_pips(), -7, "two Burnings are one");
        effects.insert(effect(478, 1));
        assert_eq!(effects.health_pips(), -10);
    }

    #[test]
    fn a_deep_wound_takes_a_fifth_and_never_more_than_its_cap() {
        let mut effects = ActiveEffects::default();
        assert_eq!(effects.maximum_health(460), 460);
        effects.insert(effect(482, 1));
        assert_eq!(effects.maximum_health(460), 368);
        assert_eq!(effects.maximum_health(900), 800);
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

    /// A skill of the flavor, by its folder.
    pub(crate) fn skill(id: u32) -> Skill {
        fn find(folder: &std::path::Path, id: u32) -> Option<std::path::PathBuf> {
            for entry in std::fs::read_dir(folder).ok()?.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if crate::skills::catalog::folder_id(&path) == Some(id) {
                        return Some(path);
                    }
                    if let Some(found) = find(&path, id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../config/flavors/Vanilla/World/skills");
        let home = find(&root, id).expect("the skill has a folder");
        let text = std::fs::read_to_string(home.join("skill.json")).expect("its file reads");
        Skill::from_json(&text).expect("its file is a skill")
    }

    /// Putrid Bile, as `own-skill.jsonl` seq 67-71 shows it: marks 1 and 9, 0xC00, and its pips.
    #[test]
    fn a_hex_shows_and_degenerates() {
        let hex = ActiveEffect::new(&skill(2058), 1, 15).expect("an effect");
        assert_eq!((hex.status, hex.marks()), (0xC00, &[1, 9][..]));
        assert_eq!(hex.changes, [EffectChange::HealthPips(-3)]);
        assert_eq!(hex.duration, Duration::from_secs(25));
    }

    #[test]
    fn a_speed_is_multiplied_and_held_to_its_limits() {
        let limits = MovementRules { fastest_percent: 134.0, slowest_percent: 50.0 };
        let with = |speeds: &[u32]| {
            let mut effects = ActiveEffects::default();
            for (at, percent) in speeds.iter().enumerate() {
                let mut one = effect(481, 1);
                one.skill_id = at as u32;
                one.changes = vec![EffectChange::MovementSpeed(*percent)];
                effects.insert(one);
            }
            effects.speed_percent(&limits)
        };
        assert_eq!(with(&[]), 100.0);
        assert!((with(&[133, 67]) - 89.11).abs() < 0.01, "the wiki's Flail and \"Fall Back!\"");
        assert_eq!(with(&[133, 125]), 134.0);
        assert_eq!(with(&[50, 50]), 50.0);
        assert_eq!(with(&[34]), 34.0, "one effect alone may slow more than the limit");
    }

    /// Every skill of the flavor that leaves something in force can be put on a body, but for those that
    /// state no duration; and of the changes they make, the amounts of these twelve skills do not read.
    #[test]
    fn every_lasting_skill_of_the_flavor_reads() {
        let catalog = Catalog::load(std::path::Path::new("../config/flavors/Vanilla/World/skills")).expect("the skills read");
        let (mut read, mut unread) = (0, Vec::new());
        for skill in catalog.iter().filter(|skill| skill.does.as_ref().is_some_and(|does| !does.lasting.is_empty())) {
            match ActiveEffect::new(skill, 1, 12) {
                Ok(effect) => {
                    read += 1;
                    if !effect.unread().is_empty() {
                        unread.push(skill.id);
                    }
                }
                Err(why) => assert!(why.contains("no duration"), "{why}"),
            }
        }
        unread.sort_unstable();
        assert!(read > 400, "{read} read");
        assert_eq!(unread, [108, 125, 214, 233, 1039, 1315, 1433, 1598, 1682, 2102, 2771, 2880]);
    }
}
