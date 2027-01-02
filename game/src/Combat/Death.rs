//! A body whose health reaches 0, and its return: AzerothCore's `Unit::Kill`, `Player::KillPlayer`,
//! `Player::ResurrectPlayer` and `Creature::setDeathState`, `Creature::Respawn`
//! (`Entities/Unit/Unit.cpp`, `Entities/Player/Player.cpp`, `Entities/Creature/Creature.cpp`).
//!
//! The messages are retail's of one death and return of a player
//! (`recordings/client/feature/isle/master-of-hexes-death.jsonl` seq 329-408) and of the practice
//! target's (`practice-target.jsonl` seq 307-313, 553-557). What the other players are told of a
//! player's death is not in any recording: they are told what its own client is told that is not about
//! its own numbers (`docs/port/09-parity-audit.md`, "Death and return").
//!
//! A player comes back by itself where its map puts it (`Fighter::home`); a body that is not a player's
//! comes back where it was put, when its declaration says after how long. A party that is defeated, a
//! shrine and a resurrection skill are not built. A player who resigned does not come back by itself.

use super::Laws;
use super::fight::{milliseconds, notice};
use super::fighter::Death;
use crate::behaviour::Happening;
use crate::districts::RunningCopy;
use crate::server::packets::{agent_packets, combat_packets, death_packets};

/// How long after a player's death its countdown is told (seq 346 to 348, by the client's ticks).
const COUNTDOWN_AFTER_MS: u64 = 100;
/// What morale is told as with no penalty.
const WHOLE_MORALE: u32 = 100;

impl RunningCopy {
    /// A body dies (`Unit::Kill`). Everything it did stops, its effects end, and a player's maximums go
    /// down by the death penalty where there is one.
    pub fn kill(&mut self, me: u32, killer: Option<u32>, laws: &Laws<'_>) -> bool {
        if !self.is_alive(me) {
            return false;
        }
        let now = self.now();
        let death = &laws.rules.death;
        let costs = !death.no_penalty_maps.contains(&self.map_id());
        // What changed on it before it died is told before it dies.
        self.tell_changes(me, laws.rules);
        let Some(body) = self.bodies.get_mut(&me) else {
            return false;
        };
        let is_player = body.combat.is_player;
        let returns_at = if is_player {
            Some(now + milliseconds(death.return_after))
        } else {
            body.combat.respawn_after.map(|after| now + after)
        };
        body.combat.death = Some(Death { at: now, told: false, returns_at });
        (body.combat.attack, body.combat.using, body.combat.last_hit) = (None, None, None);
        body.combat.adrenaline.clear();
        body.stand_still();
        if is_player {
            self.tell_player_death(me, costs, laws);
        } else {
            body.unit.empty();
        }
        self.happenings.push((me, Happening::Died { killer }));
        if let Some(killer) = killer.filter(|killer| *killer != me) {
            self.happenings.push((killer, Happening::Killed { victim: me }));
        }
        true
    }

    /// A player who resigned dies: it stands dead until its party returns. What is told is the pair of a
    /// resigned member's death, `0x002D` and `0x0026 {4}` (`docs/port/09-parity-audit.md`, "The party
    /// subject"); it costs no morale, which a resigned party has whole again at its outpost (E12).
    pub(crate) fn die_resigned(&mut self, me: u32) {
        let now = self.now();
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        let alive = !body.combat.is_dead();
        let at = body.combat.death.map_or(now, |death| death.at);
        body.combat.death = Some(Death { at, told: true, returns_at: None });
        if !alive {
            return;
        }
        (body.combat.attack, body.combat.using, body.combat.last_hit) = (None, None, None);
        body.stand_still();
        self.happenings.push((me, Happening::Died { killer: None }));
        self.tell_all(&[
            death_packets::agent_player_die(me),
            death_packets::agent_update_flags(me, death_packets::FLAGS_DEAD_PLAYER),
        ]);
    }

    /// The tick of a player's death, in retail's order (seq 329-346).
    fn tell_player_death(&mut self, me: u32, costs: bool, laws: &Laws<'_>) {
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        let mut own = vec![agent_packets::agent_update_effects(me, body.status_word()).1];
        if costs {
            let death = &laws.rules.death;
            let before = body.unit.penalty_percent();
            let after = (before + death.penalty_percent).min(death.most_penalty_percent);
            body.unit.set_penalty(after);
            own.push(agent_packets::agent_update_morale(me, WHOLE_MORALE - after));
            own.push(death_packets::character_attribute_delta(
                death_packets::ATTRIBUTE_MORALE,
                before as i32 - after as i32,
            ));
        }
        own.push(notice(death_packets::PROPERTY_DEATH_3, me, 0));
        own.push(death_packets::agent_death_0x00d0(me));
        // The effects end: each is told by its number first, and what they showed after the numbers.
        body.remove_all_effects();
        let ended = body.take_effect_update();
        let (numbers, _): (Vec<_>, Vec<_>) =
            ended.own.iter().cloned().partition(|frame| frame.starts_with(&agent_packets::EFFECT_REMOVED.to_le_bytes()));
        own.extend(numbers);
        body.unit.empty();
        own.push(notice(agent_packets::AGENT_PROPERTY_ENERGY, me, body.unit.max_energy() as u32));
        own.push(body.energy_rate_frame(laws.rules));
        own.push(notice(agent_packets::AGENT_PROPERTY_HEALTH, me, body.unit.max_health()));
        own.push(agent_packets::agent_property_update_float(agent_packets::AGENT_PROPERTY_HEALTH_REGEN, me, 0.0));
        let dead = [
            agent_packets::agent_update_effects(me, body.status_word()).1,
            death_packets::agent_player_die(me),
            death_packets::agent_update_flags(me, death_packets::FLAGS_DEAD_PLAYER),
        ];
        // The marks and the speed; the status word is the one below, once.
        let word = agent_packets::AGENT_UPDATE_EFFECTS.to_le_bytes();
        let shown: Vec<_> = ended.others.into_iter().filter(|frame| !frame.starts_with(&word)).collect();
        own.extend(shown.iter().cloned());
        own.extend(dead.iter().cloned());
        self.tell_owner(me, &own);
        self.tell_others(me, &shown);
        self.tell_others(me, &dead);
    }

    /// What is due after the deaths: a body at 0 health dies, an NPC's death is told, a player's
    /// countdown starts, and whoever's time has come returns.
    pub(crate) fn step_deaths(&mut self, laws: &Laws<'_>) {
        let now = self.now();
        for me in self.agent_ids() {
            let Some(body) = self.bodies.get(&me) else {
                continue;
            };
            let Some(death) = body.combat.death else {
                if body.unit.health() == 0 {
                    self.kill(me, None, laws);
                }
                continue;
            };
            let is_player = body.combat.is_player;
            let after = if is_player { COUNTDOWN_AFTER_MS } else { laws.rules.death.told_dead_after_ms };
            if !death.told && now >= death.at + after {
                self.tell_after_death(me, is_player, death, laws);
            }
            if death.returns_at.is_some_and(|at| now >= at) {
                self.revive(me, laws);
            }
        }
    }

    fn tell_after_death(&mut self, me: u32, is_player: bool, death: Death, laws: &Laws<'_>) {
        let Some(body) = self.bodies.get_mut(&me) else {
            return;
        };
        body.combat.death = Some(Death { told: true, ..death });
        if is_player {
            let whole = u32::try_from(milliseconds(laws.rules.death.return_after)).unwrap_or(u32::MAX);
            self.tell_owner(
                me,
                &[death_packets::instance_countdown(
                    death_packets::COUNTDOWN_TEXT,
                    death_packets::COUNTDOWN_KIND,
                    0,
                    whole,
                )],
            );
            return;
        }
        body.remove_all_effects();
        let word = agent_packets::AGENT_UPDATE_EFFECTS.to_le_bytes();
        let ended = body.take_effect_update().others;
        let mut frames: Vec<_> = ended.into_iter().filter(|frame| !frame.starts_with(&word)).collect();
        frames.push(agent_packets::agent_update_effects(me, body.status_word()).1);
        frames.push(death_packets::agent_update_flags(me, combat_packets::FLAGS_DEAD_NPC));
        self.tell_all(&frames);
    }

    /// A dead body comes back, where its map puts it (`Player::ResurrectPlayer`, `Creature::Respawn`).
    /// Answers whether it was dead.
    pub fn revive(&mut self, me: u32, laws: &Laws<'_>) -> bool {
        let death = &laws.rules.death;
        let Some(body) = self.bodies.get_mut(&me) else {
            return false;
        };
        let Some(died) = body.combat.death.take() else {
            return false;
        };
        let home = body.combat.home;
        let moved = body.here() != home.at;
        (body.position, body.plane, body.facing) = ((home.at.x, home.at.y), home.at.plane, home.facing);
        body.stand_still();
        let position = agent_packets::agent_update_position(me, body.position, body.plane).1;
        let word = agent_packets::agent_update_effects(me, body.status_word()).1;
        let whole = |percent: u32| percent as f32 / 100.0;
        if body.combat.is_player {
            body.unit.fill(death.return_health_percent, death.return_energy_percent);
            body.unit.regenerate_all(std::time::Duration::ZERO, laws.rules);
            body.unit.take_changes();
            let health = agent_packets::agent_property_update_float(
                death_packets::PROPERTY_HEALTH_GIVEN,
                me,
                whole(death.return_health_percent),
            );
            let alive = death_packets::agent_update_flags(me, death_packets::FLAGS_LIVING_PLAYER);
            let mut own = Vec::new();
            if died.told {
                own.push(death_packets::instance_countdown_stop());
            }
            own.extend([
                death_packets::mission_stream_start(),
                agent_packets::agent_update_direction(me, home.facing, 1).1,
                position.clone(),
                word.clone(),
                body.energy_rate_frame(laws.rules),
                notice(death_packets::PROPERTY_RETURN_8, me, 0),
                agent_packets::agent_property_update_float(
                    death_packets::PROPERTY_ENERGY_GIVEN,
                    me,
                    whole(death.return_energy_percent),
                ),
                notice(death_packets::PROPERTY_ENERGY_CALLOUT, me, body.unit.energy().max(0) as u32),
                health.clone(),
                alive.clone(),
            ]);
            self.tell_owner(me, &own);
            self.tell_others(me, &[position, word, health, alive]);
        } else {
            body.unit.fill(100, 100);
            body.unit.take_changes();
            let mut frames = Vec::new();
            if moved {
                frames.push(position);
            }
            if died.told {
                frames.push(word);
            }
            frames.push(agent_packets::agent_property_update_float(combat_packets::PROPERTY_HEALTH_GIVEN, me, 1.0));
            if died.told {
                frames.push(death_packets::agent_update_flags(me, combat_packets::FLAGS_LIVING_NPC));
            }
            self.tell_all(&frames);
        }
        // A body introduced somewhere else is introduced where it stands now.
        self.with_agent(me, |_| ());
        self.happenings.push((me, Happening::Returned));
        true
    }
}
