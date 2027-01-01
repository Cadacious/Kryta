//! A body uses a skill: AzerothCore's `Spell` (`src/server/game/Spells/Spell.{h,cpp}`: `prepare`,
//! `cast`, `finish`, `cancel`, `SendSpellStart`, `SendSpellGo`), for every body of a running copy.
//!
//! What a skill costs, how long it takes and who it may be used on is its record; what it does is its
//! file's clauses (`Does.rs`). The messages are retail's, in retail's order
//! (`recordings/client/feature/isle/own-skill.jsonl` seq 50-82 and 161, `practice-target.jsonl` seq
//! 100-113, `master-of-damage.jsonl`; `docs/port/09-parity-audit.md`, "A skill used"):
//!
//! ```text
//! it starts       0x00E4, [62, me, -cost], [60, me, target, skill], [8, me, 1]
//! it is done      0x00E5, [58, me, 0], [21], and on each body [20] and what it does there, [8, 0], [8, 1]
//! the body frees  0x00E3, [8, me, 0]
//! it is back      0x00E6
//! it is stopped   [59, me, 0], 0x00E2, [8, me, 0]
//! an instant one  0x00E4, [62], 0x00E5, [48, me, skill], [21], what it does, 0x00E3
//! an attack one   0x00E4 when asked; with its swing [62] or 0x00D2, and [50]; landed [46] and 0x00E3
//! ```
//!
//! `0x00E2` to `0x00E6` are about a skill of the bar, so a skill that is not on it is used without them.
//!
//! **What a skill does here today:** damage, healing, conditions, and effects that last, as the skill is
//! used or its projectile or attack lands, in amounts that are one number at the rank. A clause that
//! asks for a condition, counts something, answers a later event, or does anything else is skipped, and
//! [`not_done`] names it.

use std::collections::BTreeSet;

use super::does::{Clause, PartKind};
use super::effects::{ActiveEffect, CONDITION_TYPE, part_amount};
use super::factory::{CastKind, cast_kind};
use super::record::Skill;
use crate::behaviour::Happening;
use crate::combat::damage::{damage_type, through_armor};
use crate::combat::fight::{Carried, Flight, milliseconds, notice};
use crate::combat::fighter::{AttackSkill, UsePhase, Using};
use crate::combat::{Laws, Refusal};
use crate::data_stores::skill_table::{NO_VISUAL, flags};
use crate::districts::RunningCopy;
use crate::server::packets::{agent_packets, combat_packets, skill_packets};

/// Who a record's target code lets a skill be used on (`docs/port/28-skill-system.md`, the record's
/// `target`; Rurik's `target byte`: 5 a foe, 3 an ally or the user, 4 another ally, 6 a dead one).
mod target {
    pub const ALLY: u8 = 3;
    pub const OTHER_ALLY: u8 = 4;
    pub const FOE: u8 = 5;
    pub const DEAD: u8 = 6;
}

/// When a clause acts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// The skill is done.
    Used,
    /// Its projectile arrives.
    Arrived,
    /// The attack that carries it lands.
    Landed,
}

impl Moment {
    fn is(self, when: &str) -> bool {
        match self {
            Moment::Used => when == "on_use",
            Moment::Arrived => matches!(when, "on_use" | "projectile_hits"),
            Moment::Landed => matches!(when, "on_use" | "skill_attack_hits" | "projectile_hits"),
        }
    }
}

/// Whether a clause is one this server carries out: nothing it depends on, and an amount of one number.
fn plain(clause: &Clause) -> bool {
    clause.conditions.is_empty()
        && clause.modifies.is_none()
        && clause.inside.is_none()
        && clause.applies_to.is_none()
        && matches!(
            clause.does.is.as_str(),
            "deal_damage" | "heal" | "gain_health" | "apply_condition" | "put_lasting_effect" | "launch_projectile"
        )
        && matches!(clause.when.is.as_str(), "on_use" | "projectile_hits" | "skill_attack_hits")
        && clause.amount.iter().all(|part| part.part == PartKind::Base)
        && clause.amount.len() <= 1
        && clause.to.as_ref().is_none_or(|to| {
            matches!(
                to.is.as_str(),
                "you" | "target_foe" | "target_ally" | "target_other_ally" | "target_foe_and_area"
                    | "foes_around_you" | "foes_around_target" | "foes_hit" | "allies_around_you"
                    | "you_and_target_ally"
            )
        })
}

/// What a skill's file says it does and this server does not do yet, in the file's words.
pub fn not_done(skill: &Skill) -> Vec<&str> {
    let clauses = skill.does.iter().flat_map(|does| does.clauses.iter());
    clauses.filter(|clause| !plain(clause)).map(|clause| clause.does.says.as_str()).collect()
}

/// The damage type a skill's projectile is told to arrive with.
pub(crate) fn damage_type_of(skill: Option<&Skill>) -> u32 {
    skill
        .and_then(|skill| skill.does.as_ref())
        .and_then(|does| does.clauses.iter().find(|clause| clause.does.is == "deal_damage"))
        .and_then(|clause| damage_type(clause.does.with.as_deref()?))
        .unwrap_or(0)
}

/// `0x00A0 [50, me, target, skill]`: an attack skill's swing begins.
pub(crate) fn attack_skill_begins(me: u32, target: u32, skill_id: u32) -> Vec<u8> {
    combat_packets::property_update_int_target(skill_packets::PROPERTY_ATTACK_SKILL_BEGINS, me, target, skill_id)
}

/// A skill's number as the bar messages carry it.
fn word(skill_id: u32) -> u16 {
    u16::try_from(skill_id).unwrap_or(u16::MAX)
}

impl RunningCopy {
    /// Use a skill (`Unit::CastSpell`). `copy` is which one of the same on the bar, 0 everywhere else; a
    /// `rank` of `None` is the body's own in the skill's attribute. Out of range, the body walks there
    /// first. An attack skill goes with the next swing at the target.
    pub fn use_skill(
        &mut self,
        me: u32,
        skill_id: u32,
        copy: u32,
        aimed: Option<u32>,
        rank: Option<u32>,
        laws: &Laws<'_>,
    ) -> Result<(), Refusal> {
        let now = self.now();
        let skill = laws.skills.get(skill_id).ok_or(Refusal::NoSkill)?;
        let body = self.bodies.get(&me).filter(|body| !body.combat.is_dead()).ok_or(Refusal::Dead)?;
        let fighter = &body.combat;
        if fighter.using.is_some_and(|using| !matches!(using.phase, UsePhase::Approaching(_))) {
            return Err(Refusal::Busy);
        }
        if fighter.recharging.get(&skill_id).is_some_and(|until| *until > now) {
            return Err(Refusal::Recharging);
        }
        let rank = rank.or(fighter.rank(u32::from(skill.client.attribute))).unwrap_or(0);
        self.can_pay(me, skill)?;
        let aimed = self.aim(me, skill, aimed, laws)?;
        if cast_kind(&skill.client) == CastKind::Attack {
            let target = aimed.ok_or(Refusal::NoTarget)?;
            self.attack_with(me, target, Some(AttackSkill { skill_id, copy, rank }), laws)?;
            self.tell_bar(me, skill_id, &[skill_packets::skill_activate(me, word(skill_id), copy)]);
            return Ok(());
        }
        // Another skill takes the place of one the body was only walking to use.
        self.stop_using(me);
        let point = self.bodies.get(&me).map(|body| body.position).unwrap_or_default();
        let using = Using { skill_id, copy, target: aimed, rank, phase: UsePhase::Approaching(point) };
        if let Some(target) = aimed.filter(|target| *target != me)
            && self.distance(me, target).is_some_and(|distance| distance > reach(skill, laws))
        {
            let to = self.walk_toward(me, target, None, laws)?;
            self.set_using(me, Some(Using { phase: UsePhase::Approaching(to), ..using }));
            return Ok(());
        }
        self.start_using(me, using, skill, laws);
        Ok(())
    }

    /// Who the skill is used on, or why it cannot be.
    fn aim(&self, me: u32, skill: &Skill, aimed: Option<u32>, laws: &Laws<'_>) -> Result<Option<u32>, Refusal> {
        let living = aimed.filter(|target| self.is_alive(*target));
        match skill.client.target {
            target::FOE => {
                let target = living.ok_or(Refusal::NoTarget)?;
                if self.are_foes(me, target, laws) { Ok(Some(target)) } else { Err(Refusal::WrongTarget) }
            }
            // Without an ally to use it on, the user is the ally.
            target::ALLY => Ok(Some(living.filter(|target| !self.are_foes(me, *target, laws)).unwrap_or(me))),
            target::OTHER_ALLY => {
                let target = living.filter(|target| *target != me).ok_or(Refusal::NoTarget)?;
                if self.are_foes(me, target, laws) { Err(Refusal::WrongTarget) } else { Ok(Some(target)) }
            }
            target::DEAD => Err(Refusal::NoTarget),
            _ => Ok(living),
        }
    }

    /// Whether the body can pay for a skill now.
    fn can_pay(&self, me: u32, skill: &Skill) -> Result<(), Refusal> {
        let body = self.bodies.get(&me).ok_or(Refusal::Dead)?;
        let cost = skill.client.adrenaline;
        if cost > 0 && body.combat.adrenaline.get(&skill.id).copied().unwrap_or(0) < cost {
            return Err(Refusal::Adrenaline);
        }
        if i32::from(skill.client.energy()) > body.unit.energy().max(0) {
            return Err(Refusal::Energy);
        }
        Ok(())
    }

    fn set_using(&mut self, me: u32, using: Option<Using>) {
        if let Some(body) = self.bodies.get_mut(&me) {
            body.combat.using = using;
        }
    }

    /// Tell a body's own player about a skill of its bar. One that is not on it is not told: the client
    /// has no such skill to look for.
    fn tell_bar(&self, me: u32, skill_id: u32, frames: &[Vec<u8>]) {
        if self.bodies.get(&me).is_some_and(|body| body.combat.bar.contains(&skill_id)) {
            self.tell_owner(me, frames);
        }
    }

    /// Pay the energy and the health a skill costs: `[62, me, -cost / maximum]` to its own player.
    fn pay(&mut self, me: u32, skill: &Skill, laws: &Laws<'_>) {
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        let cost = u32::from(skill.client.energy());
        let max = body.unit.max_energy().max(1);
        let sacrificed = body.unit.max_health() * u32::from(skill.client.health_cost) / 100;
        if cost > 0 {
            body.unit.spend_energy(cost);
            self.tell_owner(
                me,
                &[agent_packets::agent_property_update_float(
                    skill_packets::PROPERTY_ENERGY_SPENT,
                    me,
                    -(cost as f32) / max as f32,
                )],
            );
        }
        if sacrificed > 0 {
            self.deal_damage(me, None, sacrificed, false, laws);
        }
    }

    /// The skill starts.
    fn start_using(&mut self, me: u32, using: Using, skill: &Skill, laws: &Laws<'_>) {
        let now = self.now();
        let Using { skill_id, copy, target, rank, .. } = using;
        self.tell_bar(me, skill_id, &[skill_packets::skill_activate(me, word(skill_id), copy)]);
        self.pay(me, skill, laws);
        if let Some(body) = self.bodies.get_mut(&me)
            && skill.client.adrenaline > 0
        {
            body.combat.adrenaline.remove(&skill_id);
        }
        // What it sacrificed may have been all it had.
        if !self.is_alive(me) {
            return;
        }
        if cast_kind(&skill.client) == CastKind::Instant {
            self.recharge(me, skill, copy);
            self.tell_all(&[notice(skill_packets::PROPERTY_INSTANT_SKILL, me, skill_id)]);
            self.visual_on_self(me, skill);
            self.carry_out(me, target, skill, rank, Moment::Used, laws);
            self.tell_bar(me, skill_id, &[skill_packets::skill_activated(me, word(skill_id), copy)]);
            return;
        }
        // A body that acts stands, and a swing that had begun is cut.
        self.stop_walking(me);
        self.cut_swing(me);
        self.tell_all(&[match target.filter(|target| *target != me) {
            Some(target) => combat_packets::property_update_int_target(
                skill_packets::PROPERTY_SKILL_BEGINS,
                me,
                target,
                skill_id,
            ),
            None => notice(skill_packets::PROPERTY_SKILL_BEGINS, me, skill_id),
        }]);
        self.tell_owner(me, &[notice(combat_packets::PROPERTY_ACTING, me, 1)]);
        let phase = UsePhase::Activating(now + milliseconds(skill.client.activation));
        self.set_using(me, Some(Using { phase, ..using }));
    }

    /// A swing under way is cut by what its body does instead; the attack itself goes on after it.
    fn cut_swing(&mut self, me: u32) {
        use crate::combat::fighter::Swing;
        let Some(attack) = self.bodies.get_mut(&me).and_then(|body| body.combat.attack.as_mut()) else {
            return;
        };
        if matches!(attack.swing, Swing::Begun { .. }) {
            attack.swing = Swing::Waiting;
            self.tell_all(&[notice(combat_packets::PROPERTY_SWING_CUT, me, 0)]);
        }
    }

    /// Stop the skill a body is using (`Spell::cancel`): `[59, me, 0]`, and `0x00E2` to its own player;
    /// nothing recharges, and what it cost is gone. A skill that is done holds its body to the end.
    /// Answers whether something stopped.
    pub fn stop_using(&mut self, me: u32) -> bool {
        let Some(using) = self.bodies.get(&me).and_then(|body| body.combat.using) else {
            return false;
        };
        match using.phase {
            UsePhase::Aftercast(_) => return false,
            UsePhase::Approaching(_) => {
                self.set_using(me, None);
                self.stop_walking(me);
            }
            UsePhase::Activating(_) => {
                self.set_using(me, None);
                self.tell_all(&[notice(skill_packets::PROPERTY_SKILL_STOPPED, me, 0)]);
                self.tell_bar(me, using.skill_id, &[skill_packets::skill_released(me, word(using.skill_id), using.copy)]);
                self.tell_owner(me, &[notice(combat_packets::PROPERTY_ACTING, me, 0)]);
            }
        }
        true
    }

    /// One body's skills, now: the one it uses, and those that are back.
    pub(crate) fn step_using(&mut self, me: u32, laws: &Laws<'_>) {
        let now = self.now();
        self.step_adrenaline(me, laws);
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        let back: Vec<u32> =
            body.combat.recharging.iter().filter(|(_, until)| **until <= now).map(|(skill, _)| *skill).collect();
        for skill_id in back {
            if let Some(body) = self.bodies.get_mut(&me) {
                body.combat.recharging.remove(&skill_id);
            }
            self.tell_bar(me, skill_id, &[skill_packets::skill_recharged(me, word(skill_id), 0)]);
        }
        let Some(using) = self.bodies.get(&me).and_then(|body| body.combat.using) else {
            return;
        };
        let Some(skill) = laws.skills.get(using.skill_id) else {
            self.set_using(me, None);
            return;
        };
        // The target died or left: a skill that is not done stops.
        let lost = using.target.is_some_and(|target| !self.is_alive(target));
        if lost && !matches!(using.phase, UsePhase::Aftercast(_)) {
            self.stop_using(me);
            return;
        }
        match using.phase {
            UsePhase::Approaching(ordered) => {
                let Some(target) = using.target else {
                    self.set_using(me, None);
                    return;
                };
                if self.distance(me, target).is_some_and(|distance| distance > reach(skill, laws)) {
                    match self.walk_toward(me, target, Some(ordered), laws) {
                        Ok(to) => self.set_using(me, Some(Using { phase: UsePhase::Approaching(to), ..using })),
                        Err(_) => {
                            self.set_using(me, None);
                            self.happenings.push((me, Happening::NoWay { to: target }));
                        }
                    }
                } else {
                    self.set_using(me, None);
                    self.stop_walking(me);
                    if self.can_pay(me, skill).is_ok() {
                        self.start_using(me, using, skill, laws);
                    }
                }
            }
            UsePhase::Activating(until) if now >= until => self.finish_using(me, using, skill, laws),
            UsePhase::Aftercast(until) if now >= until => {
                self.set_using(me, None);
                let done = skill_packets::skill_activated(me, word(using.skill_id), using.copy);
                self.tell_bar(me, using.skill_id, &[done]);
                self.tell_owner(me, &[notice(combat_packets::PROPERTY_ACTING, me, 0)]);
                // An attack that waited for the skill goes on, and says again that the body acts.
                if let Some(attack) = self.bodies.get_mut(&me).and_then(|body| body.combat.attack.as_mut()) {
                    attack.acting = false;
                }
            }
            _ => {}
        }
    }

    /// The activation is over: the skill does what it does, or its projectile leaves to do it.
    fn finish_using(&mut self, me: u32, using: Using, skill: &Skill, laws: &Laws<'_>) {
        let now = self.now();
        let held = UsePhase::Aftercast(now + milliseconds(skill.client.aftercast));
        self.set_using(me, Some(Using { phase: held, ..using }));
        self.recharge(me, skill, using.copy);
        self.tell_all(&[notice(skill_packets::PROPERTY_SKILL_FINISHED, me, 0)]);
        self.visual_on_self(me, skill);
        let projectile = skill.client.projectile_animation_2_id;
        match using.target.filter(|target| projectile != NO_VISUAL && *target != me) {
            Some(target) => {
                let speed = laws.rules.combat.skill_projectile_speed(projectile);
                let flight = Flight { projectile, speed, arrow: 0 };
                self.shoot(me, target, flight, Carried::Skill(skill.id, using.rank));
            }
            None => self.carry_out(me, using.target, skill, using.rank, Moment::Used, laws),
        }
        let acting = |value| notice(combat_packets::PROPERTY_ACTING, me, value);
        self.tell_owner(me, &[acting(0), acting(1)]);
    }

    /// The skill starts recharging, when it does: `0x00E5`.
    fn recharge(&mut self, me: u32, skill: &Skill, copy: u32) {
        let seconds = skill.client.recharge;
        let until = self.now() + u64::from(seconds) * 1000;
        if seconds == 0 {
            return;
        }
        if let Some(body) = self.bodies.get_mut(&me) {
            body.combat.recharging.insert(skill.id, until);
        }
        self.tell_bar(me, skill.id, &[skill_packets::skill_recharge(me, word(skill.id), copy, seconds)]);
    }

    fn visual_on_self(&self, me: u32, skill: &Skill) {
        let visual = skill.client.caster_body_animation_id;
        if visual != NO_VISUAL {
            self.tell_all(&[notice(skill_packets::PROPERTY_VISUAL_ON_SELF, me, visual)]);
        }
    }

    /// A skill's projectile arrives at a body.
    pub(crate) fn skill_arrives(&mut self, me: u32, target: u32, skill_id: u32, rank: u32, laws: &Laws<'_>) {
        let Some(skill) = laws.skills.get(skill_id).filter(|_| self.is_alive(target)) else {
            return;
        };
        let visual = skill.client.projectile_animation_1_id;
        if visual != NO_VISUAL {
            self.tell_all(&[visual_on(target, me, visual)]);
        }
        self.carry_out(me, Some(target), skill, rank, Moment::Arrived, laws);
    }

    /// Do what a skill's file says it does at this moment.
    fn carry_out(
        &mut self,
        me: u32,
        target: Option<u32>,
        skill: &Skill,
        rank: u32,
        moment: Moment,
        laws: &Laws<'_>,
    ) {
        if let Some(target) = target.filter(|target| *target != me) {
            self.happenings.push((target, Happening::SkillUsed { by: me, skill: skill.id }));
        }
        let mut shown = BTreeSet::new();
        let clauses = skill.does.iter().flat_map(|does| does.clauses.iter());
        for clause in clauses.filter(|clause| plain(clause) && moment.is(&clause.when.is)) {
            // An attack skill's damage is in the hit itself (`attack_skill_damage`).
            if clause.does.is == "launch_projectile" || (moment == Moment::Landed && clause.does.is == "deal_damage") {
                continue;
            }
            let to = clause.to.as_ref().map_or("you", |to| to.is.as_str());
            for one in self.reached(me, target, to, skill, laws) {
                let visual = skill.client.target_body_animation_id;
                if visual != NO_VISUAL && moment != Moment::Landed && shown.insert(one) {
                    self.tell_all(&[visual_on(one, me, visual)]);
                }
                self.do_clause(me, one, skill, clause, rank, laws);
            }
        }
    }

    /// The bodies a clause reaches: the target, the user, or those within the record's area around one
    /// of them.
    fn reached(&self, me: u32, target: Option<u32>, to: &str, skill: &Skill, laws: &Laws<'_>) -> Vec<u32> {
        let around = |center: Option<u32>, foes: bool| -> Vec<u32> {
            let Some(at) = center.and_then(|center| self.bodies.get(&center)).map(|body| body.position) else {
                return Vec::new();
            };
            self.living_near(at, skill.client.aoe_range)
                .map(|body| body.agent_id)
                .filter(|one| self.are_foes(me, *one, laws) == foes)
                .collect()
        };
        match to {
            "you" => vec![me],
            "target_foe" | "target_ally" | "target_other_ally" => target.into_iter().collect(),
            "you_and_target_ally" => {
                std::iter::once(me).chain(target.filter(|target| *target != me)).collect()
            }
            "target_foe_and_area" => {
                let mut reached: BTreeSet<u32> = around(target, true).into_iter().collect();
                reached.extend(target);
                reached.into_iter().collect()
            }
            "foes_around_target" => around(target, true).into_iter().filter(|one| Some(*one) != target).collect(),
            "foes_around_you" => around(Some(me), true),
            "allies_around_you" => around(Some(me), false),
            "foes_hit" => target.into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// One clause, on one body.
    fn do_clause(&mut self, me: u32, one: u32, skill: &Skill, clause: &Clause, rank: u32, laws: &Laws<'_>) {
        let amount = clause.amount.first().and_then(|part| part_amount(part, &skill.client, rank).ok());
        let lasts = clause
            .lasts
            .iter()
            .find(|part| part.part == PartKind::Base)
            .and_then(|part| part_amount(part, &skill.client, rank).ok());
        let with = clause.does.with.as_deref();
        match (clause.does.is.as_str(), amount) {
            ("deal_damage", Some(points)) => {
                let points = self.met_by_armor(me, one, clause, points, laws);
                self.deal_damage(one, Some(me), points, false, laws);
            }
            ("heal" | "gain_health", Some(points)) => {
                self.heal(one, me, points);
            }
            ("apply_condition", _) => {
                let condition = laws.skills.iter().find(|known| {
                    known.client.skill_type == CONDITION_TYPE
                        && with.is_some_and(|name| name.starts_with(known.name.as_str()))
                });
                if let Some(condition) = condition {
                    self.put_effect_on(one, ActiveEffect::named(condition, None, me, rank, lasts), laws);
                }
            }
            ("put_lasting_effect", _) => {
                self.put_effect_on(one, ActiveEffect::named(skill, with, me, rank, lasts), laws);
            }
            _ => {}
        }
    }

    /// A skill's damage on a body. Physical and elemental damage is met by armor at the user's level;
    /// damage of no type, holy and shadow damage is not (Rurik `content/world.toml`, the holy rows:
    /// "the skill's damage ignores armour"), nor what the skill's page lists as armor-ignoring.
    fn met_by_armor(&self, me: u32, one: u32, clause: &Clause, points: u32, laws: &Laws<'_>) -> u32 {
        let ignores = clause.note.as_deref().is_some_and(|note| note.contains("Armor-ignoring"));
        let kind = clause.does.with.as_deref().and_then(damage_type).filter(|kind| *kind != 8 && !ignores);
        let (Some(kind), Some(user), Some(taker)) = (kind, self.bodies.get(&me), self.bodies.get(&one)) else {
            return points;
        };
        let rules = &laws.rules.combat.damage;
        let armor = taker.combat.armor.against(kind, true, &mut || 0.0);
        through_armor(f64::from(points), rules.per_level * f64::from(user.combat.level), armor, rules)
    }

    /// Put an effect on a body and tell it at once, so that it follows what caused it. An effect that
    /// does not read is left out: the skill files are read whole by a test, so none is expected.
    fn put_effect_on(&mut self, one: u32, effect: Result<ActiveEffect, String>, laws: &Laws<'_>) {
        let Some(body) = self.bodies.get_mut(&one).filter(|body| !body.combat.is_dead()) else {
            return;
        };
        if effect.and_then(|effect| body.put_effect(effect)).is_ok() {
            // Its rate of health follows in the same message block.
            body.unit.regenerate_all(std::time::Duration::ZERO, laws.rules);
            self.tell_changes(one, laws.rules);
        }
    }

    /// Pay for an attack skill as its swing begins. Answers whether the body could.
    pub(crate) fn pay_for_attack_skill(&mut self, me: u32, used: &AttackSkill, laws: &Laws<'_>) -> bool {
        let Some(skill) = laws.skills.get(used.skill_id) else {
            return false;
        };
        if self.can_pay(me, skill).is_err() {
            self.tell_bar(me, skill.id, &[skill_packets::skill_released(me, word(skill.id), used.copy)]);
            return false;
        }
        if skill.client.adrenaline > 0 {
            if let Some(body) = self.bodies.get_mut(&me) {
                body.combat.adrenaline.remove(&skill.id);
            }
            self.tell_bar(me, skill.id, &[skill_packets::adrenal_skill_used(me, word(skill.id))]);
        }
        self.pay(me, skill, laws);
        true
    }

    /// What an attack skill adds to its hit: damage that ignores armor.
    pub(crate) fn attack_skill_damage(&self, used: AttackSkill, laws: &Laws<'_>) -> u32 {
        let Some(skill) = laws.skills.get(used.skill_id) else {
            return 0;
        };
        let clauses = skill.does.iter().flat_map(|does| does.clauses.iter());
        clauses
            .filter(|clause| plain(clause) && Moment::Landed.is(&clause.when.is) && clause.does.is == "deal_damage")
            .filter_map(|clause| part_amount(clause.amount.first()?, &skill.client, used.rank).ok())
            .sum()
    }

    /// An attack skill lands: it recharges, and `[46, me, 0]`.
    pub(crate) fn attack_skill_lands(&mut self, me: u32, used: AttackSkill, laws: &Laws<'_>) {
        if let Some(skill) = laws.skills.get(used.skill_id) {
            self.recharge(me, skill, used.copy);
        }
        self.tell_all(&[notice(skill_packets::PROPERTY_ATTACK_SKILL_LANDS, me, 0)]);
    }

    /// What an attack skill does to the body it hit, besides its damage.
    pub(crate) fn attack_skill_hits(&mut self, me: u32, target: u32, used: AttackSkill, laws: &Laws<'_>) {
        if let Some(skill) = laws.skills.get(used.skill_id) {
            self.carry_out(me, Some(target), skill, used.rank, Moment::Landed, laws);
        }
    }

    /// The attack skill is done: `0x00E3`.
    pub(crate) fn attack_skill_done(&mut self, me: u32, used: AttackSkill) {
        let done = skill_packets::skill_activated(me, word(used.skill_id), used.copy);
        self.tell_bar(me, used.skill_id, &[done]);
    }
}

/// `0x00A0 [20, body, user, visual]`.
fn visual_on(one: u32, me: u32, visual: u32) -> Vec<u8> {
    combat_packets::property_update_int_target(skill_packets::PROPERTY_VISUAL_ON_RECIPIENT, one, me, visual)
}

/// How far away the target of a skill may be (`docs/evidence/mechanics-inventory/events.md`, the
/// ranges): touch and half range are bits of the record, everything else has the casting range.
fn reach(skill: &Skill, laws: &Laws<'_>) -> f32 {
    let rules = &laws.rules.combat;
    if skill.client.special & flags::TOUCH_RANGE != 0 {
        rules.touch_range
    } else if skill.client.special & flags::HALF_RANGE != 0 {
        rules.half_range
    } else {
        rules.casting_range
    }
}
