//! `game/Agents/` - the reference's `src/server/game/Entities/` (84 files).
//!
//! Renamed: the reference calls this directory `Entities/`.
//!
//! What is here: a player's own agent - where it stands, which way it faces, and the walk it is in -
//! and its health and energy (`Unit.rs`, AzerothCore's `Entities/Unit/Unit`).
//! It is the working implementation's `AgentState`, ported whole: `ASURA/crates/asura-world/src/agent.rs:89`
//! for the state, `:111` for the walk and `:293` for a tick.
//!
//! **A client's report never moves the body.** The client keeps a second copy of its own character that
//! moves only by this server's orders and ticks, and this body is that copy: retail's server keeps it so,
//! to 0.3 units at 39 of the 40 plane edges of `recordings/client/feature/isle/arrive-and-tour.jsonl`
//! (the other is the map load). ASURA takes the reported position as its own (`agent.rs:339`, `:390`);
//! the body then ran ahead of the client's copy and announced a bridge the copy had not reached.

#[path = "Entry.rs"]
pub mod entry;
pub use entry::{entry_point, Entering, Landing};

#[path = "Player.rs"]
pub mod player;
pub(crate) use player::Player;

#[path = "Unit.rs"]
pub mod unit;
pub use unit::{Unit, UnitChanges};

use std::time::Duration;

use crate::combat::rules::MovementRules;
use crate::combat::Fighter;
use crate::globals::object_mgr::BodyRules;
use crate::server::packets::agent_packets;
use crate::skills::effects::{ActiveEffect, Refresh, status};
use crate::skills::Skill;
use crate::terrain::pathfind::{Pos, Waypoint};

/// One agent's body: where it is, and the walk it is in.
///
/// `ASURA/crates/asura-world/src/agent.rs:89`.
#[derive(Debug, Clone)]
pub struct Agent {
    /// The id every message about this body names.
    pub agent_id: u32,
    /// Where it stands, in the game's own units.
    pub position: (f32, f32),
    /// Which plane it stands on.
    pub plane: u16,
    /// Which way it faces while it is not walking, as the unit vector the world announced when it
    /// created the agent. The spawn point's angle lands here.
    pub facing: (f32, f32),
    /// Its walking speed.
    pub speed_base: f32,
    /// Its walking speed with nothing slowing it.
    full_speed: f32,
    /// The walk in progress, if any.
    pub motion: Motion,
    /// Last announced movement type: 1 forward, 4 backward, 7/8 strafe, 9 stopped.
    pub move_type: u8,
    /// The movement speed factor sent with the type; separate from the base speed.
    pub move_speed: f32,
    /// Last announced manual direction, for suppressing unchanged direction replies.
    pub move_direction: (f32, f32),
    /// Its health and energy (`Agents/Unit.rs`, AzerothCore's `Unit`).
    pub unit: Unit,
    /// What it holds of a fight (`Combat/Fighter.rs`).
    pub combat: Fighter,
    /// How far its effects may move its speed.
    speed_limits: MovementRules,
    /// What its effects have to tell the clients, until the next update takes it.
    effect_update: EffectUpdate,
}

/// What a change of a body's effects tells: AzerothCore's `AuraApplication::ClientUpdate`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectUpdate {
    /// For the player whose body it is.
    pub own: Vec<Vec<u8>>,
    /// For everyone else in the copy: the marks, the status word and the speed, without the effect
    /// itself. Retail names an effect (`0x0042`) to the player it is on and to nobody else.
    pub others: Vec<Vec<u8>>,
}

impl EffectUpdate {
    fn push_both(&mut self, frame: Vec<u8>) {
        self.others.push(frame.clone());
        self.own.push(frame);
    }
}

/// What a change of a body's health and energy tells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VitalsUpdate {
    /// For the player whose body it is.
    pub own: Vec<Vec<u8>>,
    /// For everyone else in the copy.
    pub others: Vec<Vec<u8>>,
    /// Whether its maximum health changed: whoever was told it has to be told again before a hit.
    pub max_health: bool,
}

/// The walk an agent is in: one segment being walked, and the waypoints after it.
///
/// GWPS's `GmAgent` walking state (`ASURA/crates/asura-world/src/agent.rs:111`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Motion {
    /// The path the server chose. The segment being walked has already been taken off the front of it,
    /// exactly as `waypoint_idx` does in GWPS.
    pub waypoints: Vec<Waypoint>,
    /// The next waypoint to take when the current segment ends.
    pub waypoint_idx: usize,
    /// Where the current segment ends, plane included.
    pub destination: Pos,
    /// A unit vector from the agent toward `destination`.
    pub direction: (f32, f32),
    /// Zero when the agent is standing still.
    pub speed: f32,
    /// The heading a held key walks, as the client's offset. At the end of its points the walk goes on
    /// along it; a click has none.
    pub heading: Option<(f32, f32)>,
    /// The cell `destination` is in, as its waypoint names it.
    pub destination_cell: u32,
    /// The cell the body arrived in, while it stands on that point. A point on a plane's edge is in two.
    pub cell: Option<u32>,
}

/// One piece of a tick: the time up to a point the body reached, and the order that follows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leg {
    /// How much of the tick it took.
    pub ms: u32,
    /// Where the body was, and where it is after it.
    pub from: (f32, f32),
    /// See `from`.
    pub to: (f32, f32),
    /// The next point, and the plane the body starts to it from.
    pub order: Option<(Waypoint, u16)>,
    /// The speed factor of that order and its movement type, when it is not the one in force.
    pub speed: Option<(f32, u8)>,
}

/// The speed factor of a movement type: 4-6 walk at 0.66, 7-8 at 0.75, everything else at 1.0
/// (`ASURA/crates/asura-world/src/agent.rs:234`).
fn type_speed(move_type: u8) -> f32 {
    match move_type {
        4..=6 => 0.66,
        7..=8 => 0.75,
        _ => 1.0,
    }
}

/// The slowest a held heading walks along a wall: retail's factor there is never lower
/// (`arrive-and-tour.jsonl` seq 108, 1755, 4155, 5924; `students.jsonl` seq 105).
const SLOWEST_ALONG_A_WALL: f32 = 0.33;

/// How far retail's factor is above the part of the heading that is walked. Measured, not explained: at
/// the five orders where the body stood on a known point it is 0.0076-0.0087 (`ground-explorable.jsonl`
/// seq 580, `click-unwalkable.jsonl` seq 683 and 707, `northlands-live-20261106-014922.jsonl` seq 29 and 35).
const FACTOR_ABOVE_PROJECTION: f32 = 0.0085;

impl Agent {
    /// A body standing where the connection placed it, facing the spawn point's direction.
    ///
    /// `ASURA/crates/asura-world/src/agent.rs:129`.
    pub fn new(
        agent_id: u32,
        position: (f32, f32),
        plane: u16,
        facing: (f32, f32),
        speed_base: f32,
    ) -> Self {
        Self {
            agent_id,
            position,
            plane,
            facing,
            speed_base,
            full_speed: speed_base,
            motion: Motion::default(),
            move_type: 1,
            move_speed: 1.0,
            move_direction: (0.0, 0.0),
            unit: Unit::default(),
            combat: Fighter::default(),
            speed_limits: MovementRules::default(),
            effect_update: EffectUpdate::default(),
        }
    }

    /// Put a skill's effect on this body, or renew the one it has from the same caster:
    /// AzerothCore's `Aura::TryRefreshStackOrCreate` (`SpellAuras.cpp`). An error is a skill that cannot
    /// be an effect, and changes nothing.
    ///
    /// The messages are retail's, in retail's order: `0x0042`, the mark (property 6) unless another
    /// effect already shows it, the status word `0x00F1` if it changed, then the speed `0x0027`; a
    /// second of the same condition is `0x0042` alone, and a renewal `0x0043` alone. Maximum health (42)
    /// and the health rate (44) follow from [`Agent::take_vitals_update`]
    /// (`recordings/client/feature/isle/students.jsonl`, and 28 other live recordings:
    /// `docs/port/09-parity-audit.md`, "The effects on a body").
    pub fn add_effect(&mut self, skill: &Skill, caster: u32, rank: u32) -> Result<(), String> {
        self.put_effect(ActiveEffect::new(skill, caster, rank)?)
    }

    /// [`Agent::add_effect`] with the effect already worked out.
    pub fn put_effect(&mut self, effect: ActiveEffect) -> Result<(), String> {
        let rank = effect.rank;
        let wire_skill = u16::try_from(effect.skill_id)
            .map_err(|_| format!("skill {} does not fit the message", effect.skill_id))?;
        let seconds = effect.duration.as_secs_f32();
        match self.unit.refresh_effect(&effect) {
            Refresh::Kept => {}
            Refresh::Renewed { effect_id } => self.effect_update.own.push(agent_packets::effect_renewed(
                self.agent_id,
                rank,
                effect_id,
                seconds,
            )),
            Refresh::New => {
                let word = self.status_word();
                let marks: Vec<u32> =
                    effect.marks().iter().copied().filter(|mark| !self.unit.effects().shows(*mark)).collect();
                let effect_id = self.unit.insert_effect(effect);
                self.effect_update.own.push(agent_packets::effect_applied(
                    self.agent_id,
                    wire_skill,
                    rank,
                    effect_id,
                    seconds,
                ));
                for mark in marks {
                    self.effect_update.push_both(agent_packets::agent_property_update_int(
                        agent_packets::AGENT_PROPERTY_MARK_ON,
                        self.agent_id,
                        mark,
                    ));
                }
                self.tell_status_and_speed(word);
            }
        }
        Ok(())
    }

    /// Take every effect of one skill off this body, whoever put it there
    /// (`Unit::RemoveAurasDueToSpell`).
    pub fn remove_effects_of(&mut self, skill_id: u32) {
        self.remove_effects_where(|effect| effect.skill_id == skill_id);
    }

    /// Take every effect off this body (`Unit::RemoveAllAuras`).
    pub fn remove_all_effects(&mut self) {
        self.remove_effects_where(|_| true);
    }

    fn remove_effects_where(&mut self, which: impl Fn(&ActiveEffect) -> bool) {
        let gone: Vec<u32> =
            self.unit.effects().iter().filter(|effect| which(effect)).map(|effect| effect.effect_id).collect();
        for effect_id in gone {
            self.remove_effect(effect_id);
        }
    }

    /// Run the effects' time and take off those that are over (`Unit::_UpdateSpells`, `Unit.cpp`).
    pub fn update_effects(&mut self, diff: Duration) {
        for effect_id in self.unit.update_effects(diff) {
            self.remove_effect(effect_id);
        }
    }

    /// One effect off, in retail's order: `0x0044`, the mark off (property 7) unless another effect still
    /// shows it, the status word if it changed, then the speed.
    fn remove_effect(&mut self, effect_id: u32) {
        let word = self.status_word();
        let Some(effect) = self.unit.remove_effect(effect_id) else {
            return;
        };
        self.effect_update.own.push(agent_packets::effect_removed(self.agent_id, effect_id));
        for mark in effect.marks().iter().copied().filter(|mark| !self.unit.effects().shows(*mark)) {
            self.effect_update.push_both(agent_packets::agent_property_update_int(
                agent_packets::AGENT_PROPERTY_MARK_OFF,
                self.agent_id,
                mark,
            ));
        }
        self.tell_status_and_speed(word);
    }

    /// The status word when it is not `word` any more, and the speed when the effects changed it. A walk
    /// in progress goes on at the new speed.
    fn tell_status_and_speed(&mut self, word: u32) {
        let now = self.status_word();
        if now != word {
            self.effect_update.push_both(agent_packets::agent_update_effects(self.agent_id, now).1);
        }
        let speed = self.full_speed * self.unit.effects().speed_percent(&self.speed_limits) / 100.0;
        if speed != self.speed_base {
            self.speed_base = speed;
            if self.motion.speed > 0.0 {
                self.motion.speed = speed * self.move_speed;
            }
            self.effect_update.push_both(agent_packets::agent_update_speed_base(self.agent_id, speed));
        }
    }

    /// The status word of `0x00F1`: what its effects show, and whether it is dead.
    pub fn status_word(&self) -> u32 {
        let dead = if self.combat.is_dead() { status::DEAD } else { 0 };
        self.unit.effects().status_word() | dead
    }

    /// Its numbers for its level, full, and the limits its speed is held to
    /// (`Player::InitStatsForLevel`, `Creature::SelectLevel`). False when the rules state no health for
    /// the level.
    pub fn init_for_level(&mut self, level: u32, rules: &BodyRules) -> bool {
        self.combat.level = level;
        self.speed_limits = rules.movement.clone();
        self.unit.init_stats_for_level(level, rules)
    }

    /// Everything a client has to be told of this body to see it as it is, after it was created there:
    /// its marks, its health when it is not full, and its health rate. The status word and whether it is
    /// dead are the creation's own.
    pub fn present_state(&self, rules: &BodyRules) -> Vec<Vec<u8>> {
        let mut marks: Vec<u32> =
            self.unit.effects().iter().flat_map(|effect| effect.marks().iter().copied()).collect();
        marks.sort_unstable();
        marks.dedup();
        let mut frames: Vec<Vec<u8>> = marks
            .into_iter()
            .map(|mark| {
                agent_packets::agent_property_update_int(agent_packets::AGENT_PROPERTY_MARK_ON, self.agent_id, mark)
            })
            .collect();
        if !self.combat.is_dead() && self.unit.health() < self.unit.max_health() {
            frames.push(self.health_fraction());
        }
        if self.unit.health_regeneration_pips() != 0 {
            frames.push(self.health_rate_frame(rules));
        }
        frames
    }

    fn health_fraction(&self) -> Vec<u8> {
        agent_packets::agent_property_update_float(
            agent_packets::AGENT_PROPERTY_HEALTH_FRACTION,
            self.agent_id,
            self.unit.health() as f32 / self.unit.max_health() as f32,
        )
    }

    fn health_rate_frame(&self, rules: &BodyRules) -> Vec<u8> {
        agent_packets::agent_property_update_float(
            agent_packets::AGENT_PROPERTY_HEALTH_REGEN,
            self.agent_id,
            self.health_rate(rules),
        )
    }

    /// Its energy rate, as the client is told it.
    pub fn energy_rate_frame(&self, rules: &BodyRules) -> Vec<u8> {
        agent_packets::agent_property_update_float(
            agent_packets::AGENT_PROPERTY_ENERGY_REGEN,
            self.agent_id,
            self.energy_rate(rules),
        )
    }

    /// What the effects have to tell since the last call.
    pub fn take_effect_update(&mut self) -> EffectUpdate {
        std::mem::take(&mut self.effect_update)
    }

    /// What a load tells the client of this body's health and energy, in retail's order: maximum
    /// energy, energy regeneration, maximum health (`recordings/client/feature/isle/arrive-and-tour.jsonl`
    /// seq 1083-1085), then health regeneration when it is not zero (retail's load has none). The body is
    /// full at a load, so no current value is sent: the client takes a new body as full.
    pub fn vitals_load_frames(&self, rules: &BodyRules) -> Vec<Vec<u8>> {
        let mut frames = vec![
            agent_packets::agent_property_update_int(
                agent_packets::AGENT_PROPERTY_ENERGY,
                self.agent_id,
                self.unit.max_energy() as u32,
            ),
            agent_packets::agent_property_update_float(
                agent_packets::AGENT_PROPERTY_ENERGY_REGEN,
                self.agent_id,
                self.energy_rate(rules),
            ),
            agent_packets::agent_property_update_int(
                agent_packets::AGENT_PROPERTY_HEALTH,
                self.agent_id,
                self.unit.max_health(),
            ),
        ];
        if self.unit.health_regeneration_pips() != 0 {
            frames.push(agent_packets::agent_property_update_float(
                agent_packets::AGENT_PROPERTY_HEALTH_REGEN,
                self.agent_id,
                self.health_rate(rules),
            ));
        }
        frames
    }

    /// What changed on this body since it was last told, as messages: AzerothCore's values update,
    /// built from the update mask the map's update sends (`Object::BuildValuesUpdate`). The order is
    /// Preforged's `packets_2022` - maximum energy, maximum health, energy fraction, health fraction -
    /// with the energy rate after the capacity, as `energy_regeneration_2022` says ("Send after capacity
    /// updates"), and the health rate after it (`research/preforged-source/src/runtime/gw_vitals.h`). A
    /// rate depends on its maximum, so a new maximum sends its rate again.
    ///
    /// A new maximum health is told by itself, with its rate when there is one, and without the health
    /// fraction: the client moves current health by the difference, as this body does
    /// (`docs/evidence/isle-of-the-nameless/rurik.md`, property 42), and retail sent no 34 within 3 seconds
    /// of 312 Deep Wounds put on or taken off (`docs/port/09-parity-audit.md`, "The effects on a body").
    ///
    /// The second part is what everyone else is told: its health when it was set, and its health rate -
    /// what retail tells of another body (`practice-target.jsonl` seq 135, 138; notice 34 and 44 of the
    /// isle's own NPCs). Energy is only the player's own.
    pub fn take_vitals_update(&mut self, rules: &BodyRules) -> VitalsUpdate {
        let changes = self.unit.take_changes();
        let mut frames = Vec::new();
        let mut others = Vec::new();
        if changes.is_empty() {
            return VitalsUpdate::default();
        }
        let agent = self.agent_id;
        if changes.contains(UnitChanges::MAX_ENERGY) {
            frames.push(agent_packets::agent_property_update_int(
                agent_packets::AGENT_PROPERTY_ENERGY,
                agent,
                self.unit.max_energy() as u32,
            ));
        }
        if changes.contains(UnitChanges::MAX_HEALTH) {
            frames.push(agent_packets::agent_property_update_int(
                agent_packets::AGENT_PROPERTY_HEALTH,
                agent,
                self.unit.max_health(),
            ));
        }
        if changes.contains(UnitChanges::ENERGY) || changes.contains(UnitChanges::MAX_ENERGY) {
            let max = self.unit.max_energy();
            let fraction = if max > 0 { self.unit.energy() as f32 / max as f32 } else { 0.0 };
            frames.push(agent_packets::agent_property_update_float(
                agent_packets::AGENT_PROPERTY_ENERGY_FRACTION,
                agent,
                fraction,
            ));
        }
        if changes.contains(UnitChanges::HEALTH) {
            frames.push(self.health_fraction());
            others.push(self.health_fraction());
        }
        if changes.contains(UnitChanges::ENERGY_RATE) || changes.contains(UnitChanges::MAX_ENERGY) {
            frames.push(self.energy_rate_frame(rules));
        }
        if changes.contains(UnitChanges::HEALTH_RATE)
            || (changes.contains(UnitChanges::MAX_HEALTH) && self.unit.health_regeneration_pips() != 0)
        {
            frames.push(self.health_rate_frame(rules));
            others.push(self.health_rate_frame(rules));
        }
        VitalsUpdate { own: frames, others, max_health: changes.contains(UnitChanges::MAX_HEALTH) }
    }

    /// Energy regeneration as the client takes it: a fraction of maximum energy per second
    /// (`AGENT_PROPERTY_ENERGY_REGEN`).
    fn energy_rate(&self, rules: &BodyRules) -> f32 {
        let max = self.unit.max_energy();
        if max <= 0 {
            return 0.0;
        }
        self.unit.energy_regeneration_pips() as f32 * rules.energy.regeneration.per_pip_per_second
            / max as f32
    }

    /// Health regeneration as the client takes it: a fraction of maximum health per second
    /// (`AGENT_PROPERTY_HEALTH_REGEN`).
    fn health_rate(&self, rules: &BodyRules) -> f32 {
        self.unit.health_regeneration_pips() as f32 * rules.health.regeneration.per_pip_per_second
            / self.unit.max_health() as f32
    }

    /// The agent's position as a point on the map's graph (`agent.rs:151`).
    pub fn here(&self) -> Pos {
        Pos {
            x: self.position.0,
            y: self.position.1,
            plane: self.plane,
        }
    }

    /// Begin walking a path the finder produced (`agent.rs:164`).
    ///
    /// GWPS takes the first waypoint as the destination and leaves the rest in the list; this
    /// is that, and it returns the waypoint so the caller can broadcast it. `None` when the path is
    /// empty, which GWPS also ignores (`if (0 < agent->waypoints.len)`).
    pub fn begin_walk(&mut self, waypoints: Vec<Waypoint>) -> Option<Waypoint> {
        self.motion.waypoints = waypoints;
        self.motion.waypoint_idx = 0;
        self.motion.heading = None;
        self.next_point()
    }

    /// Start to the walk's next point, if it has one.
    fn next_point(&mut self) -> Option<Waypoint> {
        let next = *self.motion.waypoints.get(self.motion.waypoint_idx)?;
        self.motion.waypoint_idx += 1;
        if let Some(heading) = self.motion.heading {
            self.move_speed = type_speed(self.move_type) * self.along_heading(heading, next.pos);
        }
        self.set_destination(next.pos);
        self.motion.destination_cell = next.trap_id;
        Some(next)
    }

    /// How much of a held heading is walked on the way to `to`: 1 in the open, less along a wall.
    ///
    /// Retail tells it as the speed factor before the order (`0x002B`, then `0x0029`). Over the live
    /// recordings the factor is the cosine between the heading and the way from the body to the point, to
    /// within 0.01 (`docs/port/09-parity-audit.md`, 7d).
    fn along_heading(&self, heading: (f32, f32), to: Pos) -> f32 {
        let way = (to.x - self.position.0, to.y - self.position.1);
        let lengths = way.0.hypot(way.1) * heading.0.hypot(heading.1);
        if lengths == 0.0 {
            return 1.0;
        }
        let projection = (way.0 * heading.0 + way.1 * heading.1) / lengths;
        (projection + FACTOR_ABOVE_PROJECTION).clamp(SLOWEST_ALONG_A_WALL, 1.0)
    }

    /// Point at `destination` and start moving (`agent.rs:180`).
    ///
    /// GWPS divides by the distance without checking it, so a destination equal to the
    /// current position produces a NaN direction and then a NaN position - which would be saved and
    /// reloaded on the next visit. This keeps the direction it had instead, which makes such a walk a
    /// no-op that the arrival test clears on the next tick. That is the working implementation's own
    /// deliberate difference and it is kept.
    pub fn set_destination(&mut self, destination: Pos) {
        self.motion.speed = self.speed_base * self.move_speed;
        self.motion.destination = destination;
        let dx = destination.x - self.position.0;
        let dy = destination.y - self.position.1;
        let norm = ((dx * dx) + (dy * dy)).sqrt();
        if norm > 0.0 {
            self.motion.direction = (dx / norm, dy / norm);
        }
    }

    /// Stand where you are: the destination collapses to the position and the speed to zero
    /// (`agent.rs:193`).
    pub fn cancel_movement(&mut self) {
        self.motion.destination = self.here();
        self.motion.speed = 0.0;
        self.motion.heading = None;
    }

    /// Stand at a reported point. Only for a map with no path graph, where no order can be made and the
    /// report is all there is.
    pub fn place(&mut self, at: Pos) {
        self.stand_still();
        self.position = (at.x, at.y);
        self.plane = at.plane;
    }

    /// Start walking straight at `destination`, replacing any walk in progress (`agent.rs:214`).
    pub fn walk_to(&mut self, destination: Pos) {
        self.motion.waypoints.clear();
        self.motion.waypoint_idx = 0;
        self.set_destination(destination);
    }

    /// Replace the previous order and announce a manual walk (`agent.rs:222`).
    ///
    /// The reply order is the live capture's (direction, speed factor, destination); the factor is the
    /// type's own, less along a wall ([`Agent::along_heading`]). With no points nothing is sent and the walk in progress goes on, as the client's copy does.
    pub fn begin_manual_walk(
        &mut self,
        waypoints: Vec<Waypoint>,
        heading: (f32, f32),
        move_type: u8,
    ) -> Vec<(u16, Vec<u8>)> {
        if waypoints.is_empty() {
            return Vec::new();
        }
        let length = heading.0.hypot(heading.1);
        let direction = if length > 0.0 {
            (heading.0 / length, heading.1 / length)
        } else {
            (0.0, 0.0)
        };
        let mut reply = Vec::new();
        let dx = direction.0 - self.move_direction.0;
        let dy = direction.1 - self.move_direction.1;
        if dx * dx + dy * dy >= 0.0003 || self.move_type != move_type {
            reply.push(crate::server::packets::agent_packets::agent_update_direction(
                self.agent_id,
                direction,
                move_type,
            ));
        }
        let told = (self.move_type, self.move_speed);
        self.move_type = move_type;
        self.move_direction = direction;
        self.motion.waypoints = waypoints;
        self.motion.waypoint_idx = 0;
        self.motion.heading = Some(heading);
        let first = self.next_point();
        if told != (self.move_type, self.move_speed) {
            reply.push(crate::server::packets::agent_packets::agent_update_speed(
                self.agent_id,
                self.move_speed,
                move_type,
            ));
        }
        if let Some(first) = first {
            reply.push(crate::server::packets::agent_packets::agent_move_to_point(
                self.agent_id,
                (first.pos.x, first.pos.y),
                first.pos.plane,
                self.plane,
            ));
        }
        reply
    }

    /// The keyboard stop that carries its stopping point: type 9, then the way to the point
    /// (`agent.rs:267`). The body walks there: retail orders the point 0.05-0.15 s after every stop and
    /// goes on ticking (`recordings/client/feature/movement/walk-toggle.jsonl` seq 455-466).
    pub fn stop_manual_walk(&mut self, waypoints: Vec<Waypoint>) -> Vec<(u16, Vec<u8>)> {
        if waypoints.is_empty() {
            return Vec::new();
        }
        self.move_type = 9;
        self.move_speed = 1.0;
        let mut reply = vec![agent_packets::agent_update_speed(self.agent_id, 1.0, 9)];
        if let Some(first) = self.begin_walk(waypoints) {
            reply.push(agent_packets::agent_move_to_point(
                self.agent_id,
                (first.pos.x, first.pos.y),
                first.pos.plane,
                self.plane,
            ));
        }
        reply
    }

    /// The walk is over, at rest, with no waypoints left, and nothing goes on the wire
    /// (`agent.rs:280`).
    pub fn stand_still(&mut self) {
        self.cancel_movement();
        self.motion.waypoints.clear();
        self.motion.waypoint_idx = 0;
        self.move_type = 9;
        self.move_speed = 1.0;
    }

    /// Walk `ms` milliseconds (`agent.rs:293`), cut where the body reaches a point.
    ///
    /// Retail ends a tick at the moment its copy arrives, sends the next order, and tells the rest of the
    /// time after it (`recordings/client/feature/isle/arrive-and-tour.jsonl` seq 2059-2061). ASURA walks
    /// past the point before it says so, which put this body ahead of the client's copy at every point.
    ///
    /// `extend` answers the points of a heading from where the body stands: a held key's walk goes on
    /// from the point it reached by the whole heading again (same recording, seq 1445-1463 and
    /// 1653-1759).
    pub fn advance(
        &mut self,
        ms: u32,
        mut extend: impl FnMut(Pos, Option<u32>, (f32, f32)) -> Vec<Waypoint>,
    ) -> Vec<Leg> {
        let mut legs = Vec::new();
        let mut left = ms;
        loop {
            let from = self.position;
            let speed = self.motion.speed;
            if speed == 0.0 {
                legs.push(Leg { ms: left, from, to: from, order: None, speed: None });
                return legs;
            }
            let destination = self.motion.destination;
            let distance = self.distance_to((destination.x, destination.y));
            // Whole milliseconds, because that is what a tick tells.
            let needed = (distance / speed * 1000.0).ceil();
            if needed > left as f32 {
                let step = speed * left as f32 / 1000.0 / distance;
                self.position.0 += (destination.x - from.0) * step;
                self.position.1 += (destination.y - from.1) * step;
                self.motion.cell = None;
                legs.push(Leg { ms: left, from, to: self.position, order: None, speed: None });
                return legs;
            }
            let ms = needed as u32;
            self.position = (destination.x, destination.y);
            self.plane = destination.plane;
            self.motion.cell = Some(self.motion.destination_cell);
            let told = self.move_speed;
            let mut next = self.next_point();
            if next.is_none()
                && let Some(heading) = self.motion.heading
            {
                let points = extend(self.here(), self.motion.cell, heading);
                if points.iter().any(|point| (point.pos.x, point.pos.y) != self.position) {
                    self.motion.waypoints = points;
                    self.motion.waypoint_idx = 0;
                    next = self.next_point();
                }
            }
            if next.is_none() {
                let cell = self.motion.cell;
                self.motion = Motion { cell, ..Motion::default() };
            }
            legs.push(Leg {
                ms,
                from,
                to: self.position,
                order: next.map(|next| (next, self.plane)),
                speed: (self.move_speed != told).then_some((self.move_speed, self.move_type)),
            });
            left -= ms;
            if left == 0 {
                return legs;
            }
        }
    }

    /// The straight-line distance to a point (`agent.rs:404`).
    pub fn distance_to(&self, other: (f32, f32)) -> f32 {
        distance_between(self.position, other)
    }
}

/// The real square root, which is what GWPS's movement uses (`agent.rs:411`).
pub fn distance_between(left: (f32, f32), right: (f32, f32)) -> f32 {
    let dx = right.0 - left.0;
    let dy = right.1 - left.1;
    ((dx * dx) + (dy * dy)).sqrt()
}

/// How far apart two announced points of a walk are, in game units (`agent.rs:625`).
///
/// The live capture's points are 145-158 units apart - a copy walking at the character's own 288 u/s
/// and re-announcing the next point about every half second. That cadence, rather than the corner of a
/// trapezoid, is what keeps the client and the server's copy together.
pub const LIVE_CADENCE_STEP: f32 = 145.0;

/// Sample a walk so no two points are farther apart than `step`, keeping every point the finder
/// produced and adding the intermediate ones on the same straight segment (`agent.rs:646`).
///
/// The added points carry the plane the segment **starts** on, and only the finder's own point carries
/// its plane: that is GWPS's own stamping, so a plane change is announced once, at the corner.
pub fn densify(waypoints: Vec<Waypoint>, from: Pos, step: f32) -> Vec<Waypoint> {
    if waypoints.is_empty() || step <= 0.0 {
        return waypoints;
    }
    let mut dense = Vec::with_capacity(waypoints.len() * 4);
    let mut at = from;
    for waypoint in waypoints {
        let dx = waypoint.pos.x - at.x;
        let dy = waypoint.pos.y - at.y;
        let distance = ((dx * dx) + (dy * dy)).sqrt();
        let pieces = (distance / step).ceil();
        let pieces = if pieces.is_finite() && pieces > 1.0 {
            pieces as usize
        } else {
            1
        };
        for piece in 1..pieces {
            let fraction = piece as f32 / pieces as f32;
            dense.push(Waypoint {
                pos: Pos {
                    x: at.x + dx * fraction,
                    y: at.y + dy * fraction,
                    plane: at.plane,
                },
                trap_id: waypoint.trap_id,
            });
        }
        dense.push(waypoint);
        at = waypoint.pos;
    }
    dense
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walker() -> Agent {
        Agent::new(1, (0.0, 0.0), 0, (0.0, 1.0), 288.0)
    }

    /// No heading goes on: the walks of these tests end at their last point.
    fn ends(_: Pos, _: Option<u32>, _: (f32, f32)) -> Vec<Waypoint> {
        Vec::new()
    }

    fn point(x: f32, plane: u16, trap_id: u32) -> Waypoint {
        Waypoint { pos: Pos { x, y: 0.0, plane }, trap_id }
    }

    #[test]
    fn a_walk_advances_by_its_speed_and_stops_on_arrival() {
        let mut agent = walker();
        agent.set_destination(Pos {
            x: 100.0,
            y: 0.0,
            plane: 0,
        });
        assert!(agent.motion.speed > 0.0);
        // Half a second at 288 u/s is 144 units: past the destination.
        let legs = agent.advance(500, ends);
        assert_eq!(legs.iter().map(|leg| leg.ms).collect::<Vec<_>>(), [348, 152], "the tick is cut there");
        assert!(legs.iter().all(|leg| leg.order.is_none()));
        assert_eq!(agent.position, (100.0, 0.0));
        assert_eq!(agent.motion.speed, 0.0, "an arrival clears the walk");
    }

    /// Reaching a point is told in the middle of the tick, with the plane that starts there, and the body
    /// is never past a point the client has not been ordered beyond.
    #[test]
    fn a_walk_reaches_a_point_and_orders_the_next() {
        let mut agent = walker();
        let started = agent.begin_walk(vec![point(14.4, 17, 7), point(100.0, 17, 8)]).expect("a point");
        assert_eq!(started.trap_id, 7, "the walk starts at the first point");
        let legs = agent.advance(100, ends);
        assert_eq!(legs.len(), 2);
        assert_eq!((legs[0].ms, legs[0].to), (50, (14.4, 0.0)));
        assert_eq!(legs[0].order, Some((point(100.0, 17, 8), 17)));
        assert_eq!((legs[1].ms, legs[1].order), (50, None));
        assert!((agent.position.0 - 28.8).abs() < 0.001);
    }

    /// A held key: at the end of its points the walk goes on by the heading from there.
    #[test]
    fn a_held_heading_goes_on_from_the_point_it_reached() {
        let mut agent = walker();
        agent.begin_manual_walk(vec![point(28.8, 0, 7)], (768.0, 0.0), 1);
        let legs = agent.advance(200, |at, cell, heading| {
            assert_eq!((at.x, cell, heading), (28.8, Some(7), (768.0, 0.0)));
            vec![point(at.x + heading.0, 0, 9)]
        });
        assert_eq!(legs[0].order, Some((point(796.8, 0, 9), 0)));
        assert!((agent.position.0 - 57.6).abs() < 0.001);
        assert!(agent.motion.heading.is_some(), "and the key is still held");
    }

    /// Along a wall the body walks at the part of the heading it goes, told before the order, and at full
    /// speed again past it: retail's own numbers, `ground-explorable.jsonl` seq 565-592.
    #[test]
    fn a_wall_slows_a_held_heading() {
        let mut agent = walker();
        agent.position = (-441.378, -1113.378);
        let heading = (-0.9981 * 768.0, -0.0620 * 768.0);
        let along = Waypoint { pos: Pos { x: -480.0, y: -1152.0, plane: 0 }, trap_id: 7 };
        let reply = agent.begin_manual_walk(vec![along], heading, 1);
        assert_eq!(reply.len(), 3, "the direction, the factor, the order");
        assert!((agent.move_speed - 0.75817).abs() < 0.001, "{}", agent.move_speed);
        assert_eq!(reply[1], agent_packets::agent_update_speed(1, agent.move_speed, 1));
        assert_eq!(agent.motion.speed, 288.0 * agent.move_speed);
        let legs = agent.advance(1000, |at, _, heading| {
            vec![Waypoint { pos: Pos { x: at.x + heading.0, y: at.y + heading.1, plane: 0 }, trap_id: 8 }]
        });
        assert_eq!(legs[0].speed, Some((1.0, 1)), "past the wall");
        // A heading the wall stops all but a part of is never slower than a third.
        agent.position = (0.0, 0.0);
        agent.begin_manual_walk(vec![point(100.0, 0, 7)], (1.0, 768.0), 1);
        assert_eq!(agent.move_speed, 0.33);
    }

    /// A stop orders the body to the stopping point, and does not put it there.
    #[test]
    fn a_stop_walks_to_its_point() {
        let mut agent = walker();
        agent.begin_manual_walk(vec![point(768.0, 0, 7)], (768.0, 0.0), 1);
        agent.advance(1000, ends);
        let reply = agent.stop_manual_walk(vec![point(316.8, 0, 7)]);
        assert_eq!(
            reply,
            vec![
                agent_packets::agent_update_speed(1, 1.0, 9),
                agent_packets::agent_move_to_point(1, (316.8, 0.0), 0, 0),
            ]
        );
        assert!((agent.position.0 - 288.0).abs() < 0.001, "it is where it was");
        agent.advance(100, ends);
        assert!((agent.position.0 - 316.8).abs() < 0.001);
        assert_eq!(agent.motion.speed, 0.0);
    }

    fn rules() -> BodyRules {
        BodyRules::load("../config/flavors/Vanilla/World").expect("the Vanilla rules read")
    }

    /// Retail's load order: 41, 43, 42 (`arrive-and-tour.jsonl` seq 1083-1085). The energy rate is told on
    /// a full bar: pips x per-pip rate / maximum, 2 x (1/3) / 20.
    #[test]
    fn a_load_tells_maximum_energy_its_rate_and_maximum_health() {
        let rules = rules();
        let mut body = Agent::new(7, (0.0, 0.0), 0, (1.0, 0.0), 288.0);
        body.unit.init_stats_for_level(20, &rules);
        let frames = body.vitals_load_frames(&rules);
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0], agent_packets::agent_property_update_int(41, 7, 20));
        assert_eq!(frames[1], agent_packets::agent_property_update_float(43, 7, 2.0 / 3.0 / 20.0));
        assert_eq!(frames[2], agent_packets::agent_property_update_int(42, 7, 480));
    }

    #[test]
    fn a_change_is_told_once_in_preforged_s_order() {
        let rules = rules();
        let mut body = Agent::new(7, (0.0, 0.0), 0, (1.0, 0.0), 288.0);
        body.unit.init_stats_for_level(20, &rules);
        body.unit.take_changes();
        body.unit.set_health(240);
        assert_eq!(
            body.take_vitals_update(&rules).own,
            vec![agent_packets::agent_property_update_float(34, 7, 0.5)]
        );
        assert!(body.take_vitals_update(&rules).own.is_empty(), "told once");
        body.unit.set_max_health(500);
        assert_eq!(
            body.take_vitals_update(&rules).own,
            vec![
                agent_packets::agent_property_update_int(42, 7, 500),
            ]
        );
        assert_eq!(body.unit.health(), 260, "the client adds the difference itself");
    }

    /// A body as the students' recording has it: maximum 460 and full, and its rules.
    fn student() -> (Agent, BodyRules, crate::skills::Catalog) {
        let rules = rules();
        let mut body = Agent::new(7, (0.0, 0.0), 0, (1.0, 0.0), 288.0);
        body.unit.init_stats_for_level(20, &rules);
        body.unit.set_max_health(460);
        body.unit.take_changes();
        (body, rules, crate::skills::effects::tests::conditions())
    }

    /// One update as the tick makes it: the effects' own messages, then the body's.
    fn tick(body: &mut Agent, rules: &BodyRules, ms: u64) -> Vec<Vec<u8>> {
        let diff = Duration::from_millis(ms);
        body.update_effects(diff);
        body.unit.regenerate_all(diff, rules);
        let mut frames = body.take_effect_update().own;
        frames.extend(body.take_vitals_update(rules).own);
        frames
    }

    /// Retail's batches for Bleeding, on and off: `0x0042`, [6, agent, 23], `0x00F1` 3, [44]; then
    /// `0x0044`, [7, agent, 23], `0x00F1` 0, [44] = 0.
    #[test]
    fn a_bleeding_is_told_in_retail_s_order() {
        let (mut body, rules, skills) = student();
        body.add_effect(skills.get(478).unwrap(), 7, 0).unwrap();
        assert_eq!(
            tick(&mut body, &rules, 0),
            vec![
                agent_packets::effect_applied(7, 478, 0, 1, 25.0),
                agent_packets::agent_property_update_int(6, 7, 23),
                agent_packets::agent_update_effects(7, 0x3).1,
                agent_packets::agent_property_update_float(44, 7, -6.0 / 460.0),
            ]
        );
        let run = |body: &mut Agent, seconds: u64| -> Vec<Vec<u8>> {
            (0..seconds * 10).flat_map(|_| tick(body, &rules, 100)).collect()
        };
        assert!(run(&mut body, 10).is_empty());
        assert_eq!(body.unit.health(), 400, "3 pips are 6 health a second");
        assert_eq!(
            run(&mut body, 15),
            vec![
                agent_packets::effect_removed(7, 1),
                agent_packets::agent_property_update_int(7, 7, 23),
                agent_packets::agent_update_effects(7, 0).1,
                agent_packets::agent_property_update_float(44, 7, 0.0),
            ]
        );
    }

    /// Crippled: `0x0042`, `0x00F1` 0xA, `0x0027` 144, and no mark. The others are told the word and the
    /// speed, not the effect.
    #[test]
    fn a_crippled_body_walks_at_half_speed() {
        let (mut body, _, skills) = student();
        body.set_destination(Pos { x: 1000.0, y: 0.0, plane: 0 });
        body.add_effect(skills.get(481).unwrap(), 7, 0).unwrap();
        let shared = vec![
            agent_packets::agent_update_effects(7, 0xA).1,
            agent_packets::agent_update_speed_base(7, 144.0),
        ];
        let told = body.take_effect_update();
        assert_eq!(told.others, shared);
        assert_eq!(told.own[0], agent_packets::effect_applied(7, 481, 0, 1, 15.0));
        assert_eq!(told.own[1..], shared[..]);
        body.advance(1000, ends);
        assert_eq!(body.position, (144.0, 0.0), "the walk in progress is slowed");
        body.remove_all_effects();
        assert_eq!(body.speed_base, 288.0);
        body.advance(1000, ends);
        assert_eq!(body.position, (432.0, 0.0));
    }

    /// Deep Wound: `0x0042`, `0x00F1` 0x22, [42, agent, 368], and [42, agent, 460] when it ends.
    #[test]
    fn a_deep_wound_lowers_the_maximum_and_gives_it_back() {
        let (mut body, rules, skills) = student();
        body.add_effect(skills.get(482).unwrap(), 7, 0).unwrap();
        assert_eq!(
            tick(&mut body, &rules, 0),
            vec![
                agent_packets::effect_applied(7, 482, 0, 1, 20.0),
                agent_packets::agent_update_effects(7, 0x22).1,
                agent_packets::agent_property_update_int(42, 7, 368),
            ]
        );
        assert_eq!((body.unit.health(), body.unit.max_health()), (368, 368));
        body.unit.set_max_health(600);
        assert_eq!(body.unit.max_health(), 500, "at most 100 is taken");
        body.remove_effects_of(482);
        assert_eq!((body.unit.health(), body.unit.max_health()), (600, 600));
    }

    /// Another caster's Burning is `0x0042` alone and drains nothing more; the first one's end is
    /// `0x0044` alone while the second is on. The same caster's is `0x0043` alone.
    #[test]
    fn a_second_burning_is_told_alone() {
        let (mut body, rules, skills) = student();
        let burning = skills.get(480).unwrap();
        body.add_effect(burning, 7, 0).unwrap();
        tick(&mut body, &rules, 0);
        body.add_effect(burning, 9, 0).unwrap();
        assert_eq!(tick(&mut body, &rules, 1_000), vec![agent_packets::effect_applied(7, 480, 0, 2, 3.0)]);
        body.add_effect(burning, 9, 0).unwrap();
        assert_eq!(tick(&mut body, &rules, 0), vec![agent_packets::effect_renewed(7, 0, 2, 3.0)]);
        assert_eq!(tick(&mut body, &rules, 2_000), vec![agent_packets::effect_removed(7, 1)]);
    }

    /// Weakness and Cracked Armor share a mark: it goes on with the first and off with the last.
    #[test]
    fn a_shared_mark_waits_for_the_last_effect_that_shows_it() {
        let (mut body, _, skills) = student();
        body.add_effect(skills.get(486).unwrap(), 7, 0).unwrap();
        body.take_effect_update();
        body.add_effect(skills.get(2077).unwrap(), 7, 0).unwrap();
        assert!(body.take_effect_update().others.is_empty());
        body.remove_effects_of(486);
        assert!(body.take_effect_update().others.is_empty());
        body.remove_effects_of(2077);
        assert_eq!(
            body.take_effect_update().others,
            vec![
                agent_packets::agent_property_update_int(7, 7, 29),
                agent_packets::agent_update_effects(7, 0).1,
            ]
        );
    }
}
