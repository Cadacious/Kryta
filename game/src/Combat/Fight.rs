//! Attacking, damage and healing, for every body of a running copy: AzerothCore's `Unit::Attack`,
//! `Unit::AttackStop`, `Unit::AttackerStateUpdate`, `Unit::DealDamage` and `Unit::HealBySpell`
//! (`Entities/Unit/Unit.cpp`), with this game's swing in place of its attack timer.
//!
//! The messages and their order are retail's (`docs/port/09-parity-audit.md`, "A fight"):
//!
//! ```text
//! a swing begins   0x0035 (when the speed is not the one last told), 0x00A0 [4], the first time [8, me, 1]
//! a swing lands    [1, me, 0], 0x00CF [me, 25], [42, target, max] once per client, 0x00A3 [16 | 17]
//! a shot           0x00A0 [4], at the same moment 0x00A4, and where it arrives 0x00A7 and the damage
//! the attack ends  [8, me, 0], and [3, me, 0] when a swing had begun
//! out of reach     0x002A to the target, 0x0028 in reach of it
//! ```
//!
//! Notice 8 and adrenaline are the attacker's own; everything else everyone in the copy is told.
//!
//! **Not here yet:** blocking, dodging a projectile by moving, missing, a wall between two bodies,
//! double strikes, scythes hitting several, and attack speed changes.

use super::damage::{draw, weapon_hit};
use super::fighter::{Attack, AttackSkill, Swing};
use super::Laws;
use crate::agents::{LIVE_CADENCE_STEP, densify};
use crate::behaviour::Happening;
use crate::districts::RunningCopy;
use crate::server::packets::{agent_packets, combat_packets};
use crate::terrain::{Pos, Walk};

/// Why a body does not do what it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// It is dead, or not here.
    Dead,
    /// The target is dead, or not here.
    NoTarget,
    /// The target is not one this can be used on.
    WrongTarget,
    /// It holds no weapon.
    NoWeapon,
    /// The skill is not one this server knows.
    NoSkill,
    /// It is using a skill.
    Busy,
    /// The skill is recharging.
    Recharging,
    /// It has too little energy.
    Energy,
    /// It has too little adrenaline.
    Adrenaline,
    /// No way leads there.
    NoWay,
}

impl Refusal {
    /// The sentence a log or a command says.
    pub fn says(self) -> &'static str {
        match self {
            Refusal::Dead => "the body is dead",
            Refusal::NoTarget => "there is no living target",
            Refusal::WrongTarget => "the target is not one it can be used on",
            Refusal::NoWeapon => "it holds no weapon",
            Refusal::NoSkill => "no skill has this number",
            Refusal::Busy => "it is using a skill",
            Refusal::Recharging => "the skill is recharging",
            Refusal::Energy => "it has too little energy",
            Refusal::Adrenaline => "it has too little adrenaline",
            Refusal::NoWay => "no way leads to the target",
        }
    }
}

/// A projectile in the air.
#[derive(Debug, Clone, PartialEq)]
pub struct FlyingShot {
    /// Who shot it.
    pub shooter: u32,
    /// The shooter's number for it.
    pub handle: u32,
    /// Who it flies to.
    pub target: u32,
    /// When it arrives.
    pub arrives: u64,
    /// What it carries.
    pub carries: Carried,
}

/// What a projectile does where it arrives.
#[derive(Debug, Clone, PartialEq)]
pub enum Carried {
    /// A weapon's hit, and the attack skill in it.
    Hit(Option<AttackSkill>),
    /// A skill at a rank.
    Skill(u32, u32),
}

/// What a projectile looks like and how fast it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flight {
    /// The projectile the client draws.
    pub projectile: u32,
    /// Units per second.
    pub speed: f32,
    /// 1 for an arrow or a spear.
    pub arrow: u8,
}

/// How far a target may move from the point a body was ordered to before it is ordered again.
const TARGET_MOVED: f32 = 100.0;

impl RunningCopy {
    /// Whether two bodies fight each other.
    pub fn are_foes(&self, one: u32, other: u32, laws: &Laws<'_>) -> bool {
        match (self.bodies.get(&one), self.bodies.get(&other)) {
            (Some(one), Some(other)) => laws.rules.combat.are_foes(one.combat.team, other.combat.team),
            _ => false,
        }
    }

    /// Whether a body is here and alive.
    pub fn is_alive(&self, agent_id: u32) -> bool {
        self.bodies.get(&agent_id).is_some_and(|body| !body.combat.is_dead())
    }

    /// How far apart two bodies are.
    pub fn distance(&self, one: u32, other: u32) -> Option<f32> {
        Some(self.bodies.get(&one)?.distance_to(self.bodies.get(&other)?.position))
    }

    /// Attack a foe until it is dead, the attack is stopped, or the body dies (`Unit::Attack`). Out of
    /// reach, the body walks there first. Asked again for the same foe, the attack goes on.
    pub fn attack(&mut self, me: u32, target: u32, laws: &Laws<'_>) -> Result<(), Refusal> {
        self.attack_with(me, target, None, laws)
    }

    /// [`RunningCopy::attack`], with an attack skill in the next swing.
    pub(crate) fn attack_with(
        &mut self,
        me: u32,
        target: u32,
        skill: Option<AttackSkill>,
        laws: &Laws<'_>,
    ) -> Result<(), Refusal> {
        if !self.is_alive(me) {
            return Err(Refusal::Dead);
        }
        if me == target || !self.is_alive(target) {
            return Err(Refusal::NoTarget);
        }
        if !self.are_foes(me, target, laws) {
            return Err(Refusal::WrongTarget);
        }
        let Some(body) = self.bodies.get_mut(&me) else {
            return Err(Refusal::Dead);
        };
        if body.combat.weapon.is_none() {
            return Err(Refusal::NoWeapon);
        }
        if let Some(attack) = body.combat.attack.as_mut().filter(|attack| attack.target == target) {
            if skill.is_some() && !matches!(attack.swing, Swing::Begun { .. }) {
                attack.skill = skill;
            }
            return Ok(());
        }
        let acting = body.combat.attack.as_ref().is_some_and(|attack| attack.acting);
        let cut = body.combat.attack.as_ref().is_some_and(|attack| matches!(attack.swing, Swing::Begun { .. }));
        body.combat.attack = Some(Attack { target, swing: Swing::Waiting, acting, skill });
        if cut {
            self.tell_all(&[notice(combat_packets::PROPERTY_SWING_CUT, me, 0)]);
        }
        self.happenings.push((target, Happening::Attacked { by: me }));
        Ok(())
    }

    /// Stop attacking (`Unit::AttackStop`): `[8, me, 0]`, and `[3, me, 0]` when a swing had begun
    /// (`armour-suits.jsonl` seq 256-257). Answers whether there was an attack.
    pub fn stop_attack(&mut self, me: u32) -> bool {
        let Some(attack) = self.bodies.get_mut(&me).and_then(|body| body.combat.attack.take()) else {
            return false;
        };
        if attack.acting {
            self.tell_owner(me, &[notice(combat_packets::PROPERTY_ACTING, me, 0)]);
        }
        match attack.swing {
            Swing::Begun { .. } => self.tell_all(&[notice(combat_packets::PROPERTY_SWING_CUT, me, 0)]),
            Swing::Approaching(_) => self.stop_walking(me),
            Swing::Waiting => {}
        }
        true
    }

    /// One body's attack, now.
    pub(crate) fn step_attack(&mut self, me: u32, laws: &Laws<'_>) {
        let now = self.now();
        let Some(body) = self.bodies.get(&me).filter(|body| !body.combat.is_dead()) else {
            return;
        };
        let (Some(attack), Some(weapon)) = (body.combat.attack.as_ref(), body.combat.weapon.as_ref()) else {
            return;
        };
        let (target, swing, skill) = (attack.target, attack.swing, attack.skill);
        let (next_swing, busy) = (body.combat.next_swing, body.combat.using.is_some());
        let (reach, shot) = (weapon.kind.range, weapon.kind.shot);
        if let Swing::Begun { lands } = swing {
            if now < lands {
                return;
            }
            if let Some(attack) = self.bodies.get_mut(&me).and_then(|body| body.combat.attack.as_mut()) {
                (attack.swing, attack.skill) = (Swing::Waiting, None);
            }
            match shot {
                Some(shot) => {
                    let flight = Flight { projectile: shot.projectile, speed: shot.speed, arrow: shot.arrow };
                    self.shoot(me, target, flight, Carried::Hit(skill));
                }
                None => self.land(me, target, skill, laws),
            }
            return;
        }
        if busy {
            return;
        }
        // A target that is dead or gone ends the attack at the time of the next swing
        // (`practice-target.jsonl` seq 315).
        if !self.is_alive(target) {
            if now >= next_swing {
                self.stop_attack(me);
            }
            return;
        }
        let Some(distance) = self.distance(me, target) else {
            return;
        };
        if distance > reach {
            self.approach(me, target, swing_order(swing), laws);
            return;
        }
        if matches!(swing, Swing::Approaching(_)) {
            self.stop_walking(me);
            if let Some(attack) = self.bodies.get_mut(&me).and_then(|body| body.combat.attack.as_mut()) {
                attack.swing = Swing::Waiting;
            }
        }
        if now >= next_swing {
            self.begin_swing(me, laws);
        }
    }

    /// Walk to a target out of reach. A way that does not exist ends the attack.
    fn approach(&mut self, me: u32, target: u32, ordered: Option<(f32, f32)>, laws: &Laws<'_>) {
        match self.walk_toward(me, target, ordered, laws) {
            Ok(to) => {
                if let Some(attack) = self.bodies.get_mut(&me).and_then(|body| body.combat.attack.as_mut()) {
                    attack.swing = Swing::Approaching(to);
                }
            }
            Err(_) => {
                self.stop_attack(me);
                self.happenings.push((me, Happening::NoWay { to: target }));
            }
        }
    }

    /// Keep a body walking to another one: order it when it was not, when it stands, or when the target
    /// moved from the point it was ordered to. Answers that point.
    pub(crate) fn walk_toward(
        &mut self,
        me: u32,
        target: u32,
        ordered: Option<(f32, f32)>,
        laws: &Laws<'_>,
    ) -> Result<(f32, f32), Refusal> {
        let to = self.bodies.get(&target).map(|body| body.here()).ok_or(Refusal::NoTarget)?;
        let point = (to.x, to.y);
        let walking = self.bodies.get(&me).is_some_and(|body| body.motion.speed > 0.0);
        if let Some(ordered) = ordered
            && walking
            && crate::agents::distance_between(ordered, point) <= TARGET_MOVED
        {
            return Ok(ordered);
        }
        self.walk_to(me, to, Some(target), laws)?;
        Ok(point)
    }

    /// Walk a body to a point, by the map's ground: `0x002A` when it walks to another body, `0x0029` to
    /// a point (`MotionMaster::MoveChase`, `MovePoint`).
    pub fn walk_to(&mut self, me: u32, to: Pos, target: Option<u32>, laws: &Laws<'_>) -> Result<(), Refusal> {
        let map_id = self.map_id() as i32;
        let body = self.bodies.get_mut(&me).filter(|body| !body.combat.is_dead()).ok_or(Refusal::Dead)?;
        let from = body.here();
        let Walk::Found(points) = laws.graphs.walk(map_id, from, to) else {
            return Err(Refusal::NoWay);
        };
        let points = densify(points, from, LIVE_CADENCE_STEP);
        let mut frames = Vec::new();
        if body.move_type != 1 || body.move_speed != 1.0 {
            frames.push(agent_packets::agent_update_speed(me, 1.0, 1).1);
        }
        (body.move_type, body.move_speed) = (1, 1.0);
        let first = body.begin_walk(points).ok_or(Refusal::NoWay)?;
        let point = (first.pos.x, first.pos.y);
        frames.push(match target {
            Some(target) => combat_packets::walk_to_agent(me, point, first.pos.plane, from.plane, target),
            None => agent_packets::agent_move_to_point(me, point, first.pos.plane, from.plane).1,
        });
        self.tell_all(&frames);
        Ok(())
    }

    /// Stand where it is, when it walks: `0x0028`.
    pub fn stop_walking(&mut self, me: u32) {
        let Some(body) = self.bodies.get_mut(&me).filter(|body| body.motion.speed > 0.0) else {
            return;
        };
        body.cancel_movement();
        self.tell_all(&[agent_packets::agent_stop_moving(me).1]);
    }

    /// A swing begins: the attack's speed when the clients were not told it, `0x00A0 [4]` - or `[50]` for
    /// an attack skill - and the first time, that the body acts.
    fn begin_swing(&mut self, me: u32, laws: &Laws<'_>) {
        let now = self.now();
        let Some(body) = self.bodies.get(&me) else {
            return;
        };
        let (Some(attack), Some(weapon)) = (body.combat.attack.as_ref(), body.combat.weapon.as_ref()) else {
            return;
        };
        let (target, skill) = (attack.target, attack.skill);
        let interval = weapon.kind.attack_seconds;
        // The cost of an attack skill is paid as its swing begins; without it the swing is a plain one.
        let skill = skill.filter(|skill| self.pay_for_attack_skill(me, skill, laws));
        self.stop_walking(me);
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        let mut frames = Vec::new();
        if body.combat.told_attack_seconds != Some(interval) {
            body.combat.told_attack_seconds = Some(interval);
            frames.push(combat_packets::agent_update_attack_speed(me, interval, 1.0));
        }
        body.combat.next_swing = now + milliseconds(interval);
        let lands = now + milliseconds(laws.rules.combat.swing_lands_after(interval));
        let mut told = true;
        if let Some(attack) = body.combat.attack.as_mut() {
            attack.swing = Swing::Begun { lands };
            attack.skill = skill;
            told = std::mem::replace(&mut attack.acting, true);
        }
        frames.push(match skill {
            Some(skill) => crate::skills::using::attack_skill_begins(me, target, skill.skill_id),
            None => combat_packets::swing_begins(me, target),
        });
        self.tell_all(&frames);
        if !told || skill.is_some() {
            self.tell_owner(me, &[notice(combat_packets::PROPERTY_ACTING, me, 1)]);
        }
    }

    /// A melee swing lands.
    fn land(&mut self, me: u32, target: u32, skill: Option<AttackSkill>, laws: &Laws<'_>) {
        match skill {
            Some(skill) => self.attack_skill_lands(me, skill, laws),
            None => self.tell_all(&[notice(combat_packets::PROPERTY_SWING_LANDED, me, 0)]),
        }
        self.hit(me, target, skill, laws);
        if let Some(skill) = skill {
            self.attack_skill_done(me, skill);
        }
    }

    /// A weapon's hit on a body: the attacker's adrenaline, then the damage, then what the attack skill
    /// in it does.
    fn hit(&mut self, me: u32, target: u32, skill: Option<AttackSkill>, laws: &Laws<'_>) {
        if !self.is_alive(target) {
            return;
        }
        self.gain_adrenaline(me, laws.rules.combat.adrenaline_strike);
        let hit = match (self.bodies.get(&me), self.bodies.get(&target)) {
            (Some(body), Some(taker)) => body.combat.weapon.as_ref().and_then(|weapon| {
                let striker = body.combat.striker(weapon);
                weapon_hit(weapon, striker, &taker.combat.armor, &laws.rules.combat.damage, &mut draw)
            }),
            _ => None,
        };
        // An attack skill's extra damage ignores armor and is one number with the swing's.
        let more = skill.map_or(0, |skill| self.attack_skill_damage(skill, laws));
        if hit.is_some() || more > 0 {
            let (points, critical) = hit.map_or((0, false), |hit| (hit.points, hit.critical));
            self.deal_damage(target, Some(me), points + more, critical, laws);
        }
        if let Some(skill) = skill {
            self.attack_skill_hits(me, target, skill, laws);
        }
    }

    /// A projectile leaves for a body: `0x00A4`. It arrives after the time the distance takes, whatever
    /// the body does until then.
    pub(crate) fn shoot(&mut self, me: u32, target: u32, flight: Flight, carries: Carried) {
        let Some(at) = self.bodies.get(&target).map(|body| body.here()) else {
            return;
        };
        let now = self.now();
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        let seconds = body.distance_to((at.x, at.y)) / flight.speed.max(1.0);
        // The shooter counts its projectiles in the air from 1 and uses a number again once it is free.
        let handle = (1..).find(|handle| !body.combat.shots.contains(handle)).unwrap_or(1);
        body.combat.shots.insert(handle);
        let arrives = now + milliseconds(seconds);
        self.shots.push(FlyingShot { shooter: me, handle, target, arrives, carries });
        let drawn = (flight.projectile, flight.arrow);
        self.tell_all(&[combat_packets::projectile_launched(me, (at.x, at.y), at.plane, seconds, drawn, handle)]);
    }

    /// The projectiles that arrive now: `0x00A7`, then what each does.
    pub(crate) fn step_shots(&mut self, laws: &Laws<'_>) {
        let now = self.now();
        let (arrived, flying) = std::mem::take(&mut self.shots).into_iter().partition(|shot| shot.arrives <= now);
        self.shots = flying;
        for shot in arrived {
            let FlyingShot { shooter, handle, target, carries, .. } = shot;
            // A shooter that left takes its projectiles with it.
            let Some(body) = self.bodies.get_mut(&shooter) else {
                continue;
            };
            body.combat.shots.remove(&handle);
            let kind = match &carries {
                Carried::Hit(_) => body.combat.weapon.as_ref().map_or(0, |weapon| weapon.damage_type),
                Carried::Skill(skill, _) => crate::skills::using::damage_type_of(laws.skills.get(*skill)),
            };
            self.tell_all(&[combat_packets::projectile_arrived(shooter, handle, kind)]);
            match carries {
                Carried::Hit(skill) => {
                    if let Some(skill) = skill {
                        self.attack_skill_lands(shooter, skill, laws);
                    }
                    self.hit(shooter, target, skill, laws);
                    if let Some(skill) = skill {
                        self.attack_skill_done(shooter, skill);
                    }
                }
                Carried::Skill(skill, rank) => self.skill_arrives(shooter, target, skill, rank, laws),
            }
        }
    }

    /// Take health from a body (`Unit::DealDamage`): its own adrenaline for the loss, its maximum to the
    /// clients that do not know it, `0x00A3` with the loss as a part of that maximum, and its death when
    /// nothing is left. Without a dealer the body does it to itself.
    pub fn deal_damage(
        &mut self,
        target: u32,
        dealer: Option<u32>,
        points: u32,
        critical: bool,
        laws: &Laws<'_>,
    ) -> bool {
        let Some(body) = self.bodies.get(&target).filter(|body| !body.combat.is_dead()) else {
            return false;
        };
        let max = body.unit.max_health();
        let now = self.now();
        let percent = points as f32 * 100.0 / max as f32;
        self.gain_adrenaline(target, (percent * laws.rules.combat.adrenaline_per_percent).round() as u32);
        self.tell_max_health(target);
        let by = dealer.unwrap_or(target);
        self.tell_all(&[combat_packets::damage(target, by, points, max, critical)]);
        for one in [target, by] {
            if let Some(body) = self.bodies.get_mut(&one) {
                body.combat.last_hit = Some(now);
            }
        }
        let Some(body) = self.bodies.get_mut(&target) else {
            return false;
        };
        body.unit.lose_health(points);
        let dead = body.unit.health() == 0;
        self.happenings.push((target, Happening::Hurt { by: dealer, points }));
        if dead {
            self.kill(target, dealer, laws);
        }
        true
    }

    /// Give health to a body (`Unit::HealBySpell`): `0x00A3 [55, body, healer, part of its maximum]`
    /// (`master-of-hexes-death.jsonl`). Answers how much it gained.
    pub fn heal(&mut self, target: u32, healer: u32, points: u32) -> u32 {
        let Some(body) = self.bodies.get_mut(&target).filter(|body| !body.combat.is_dead()) else {
            return 0;
        };
        let gained = body.unit.gain_health(points);
        let part = points as f32 / body.unit.max_health() as f32;
        self.tell_max_health(target);
        self.tell_all(&[combat_packets::property_update_float_target(
            combat_packets::PROPERTY_HEALTH_GIVEN,
            target,
            healer,
            part,
        )]);
        gained
    }

    /// Give a body adrenaline, on every adrenal skill of its bar: `0x00CF`, to its own player.
    fn gain_adrenaline(&mut self, me: u32, amount: u32) {
        let Some(body) = self.bodies.get_mut(&me).filter(|_| amount > 0) else {
            return;
        };
        for skill in body.combat.bar.clone() {
            *body.combat.adrenaline.entry(skill).or_default() += amount;
        }
        if body.combat.is_player {
            self.tell_owner(me, &[combat_packets::adrenaline_gained(me, amount)]);
        }
    }

    /// Adrenaline is lost a while after the last hit given or taken: `0x00D0`, 25.000 s after it.
    pub(crate) fn step_adrenaline(&mut self, me: u32, laws: &Laws<'_>) {
        let now = self.now();
        let after = milliseconds(laws.rules.combat.adrenaline_lost_after);
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        if body.combat.last_hit.is_some_and(|last| now >= last + after) {
            body.combat.last_hit = None;
            body.combat.adrenaline.clear();
            self.tell_owner(me, &[crate::server::packets::death_packets::agent_death_0x00d0(me)]);
        }
    }
}

/// The point a walk to a target was last ordered to.
fn swing_order(swing: Swing) -> Option<(f32, f32)> {
    match swing {
        Swing::Approaching(to) => Some(to),
        _ => None,
    }
}

/// Seconds as the copy's clock counts them.
pub(crate) fn milliseconds(seconds: f32) -> u64 {
    (seconds.max(0.0) * 1000.0).round() as u64
}

/// The general notice about one body, `0x009F [kind, agent, value]`.
pub(crate) fn notice(kind: u32, agent: u32, value: u32) -> Vec<u8> {
    agent_packets::agent_property_update_int(kind, agent, value)
}
