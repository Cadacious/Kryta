//! The combat messages: a client attacks, uses a skill, or selects an agent; and what a character holds
//! and wears, which its fights are worked out from.
//!
//! AzerothCore: `src/server/game/Handlers/CombatHandler.cpp` (`HandleAttackSwingOpcode`,
//! `HandleAttackStopOpcode`), `SpellHandler.cpp` (`HandleCastSpellOpcode`) and `MiscHandler.cpp`
//! (`HandleSetSelectionOpcode`). Each reads the message and asks the running copy, which decides
//! (`Combat/Fight.rs`, `Skills/Using.rs`).

use crate::agents::Agent;
use crate::combat::damage::{Armor, Weapon};
use crate::combat::fighter::Home;
use crate::combat::{Laws, Refusal};
use crate::districts::RunningCopy;
use crate::server::packets::skill_packets;
use crate::server::world_session::{Connection, MapLoad, WorldSession};
use crate::terrain::Pos;
use common::logging::LogLevel;

/// A dword of a message's body.
fn dword(message: &[u8], at: usize) -> Option<u32> {
    let bytes = message.get(2 + at * 4..6 + at * 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

impl WorldSession {
    /// Run `work` on the copy this connection's body is in, with the body's agent id and the world's
    /// rules. `None` before the map is loaded.
    pub(crate) fn in_copy<T>(
        &self,
        state: &Connection,
        work: impl FnOnce(&mut RunningCopy, u32, &Laws<'_>) -> T,
    ) -> Option<T> {
        if !state.in_world {
            return None;
        }
        let copy = self.my_copy(state)?;
        let mut copy = copy.lock().ok()?;
        Some(work(&mut copy, state.agent_id(), &self.world.laws()))
    }

    /// Whether this connection's body is dead: what it asks for is then not answered.
    pub(crate) fn is_dead(&self, state: &Connection) -> bool {
        self.in_copy(state, |copy, me, _| copy.body(me).is_some_and(|body| body.combat.is_dead()))
            .unwrap_or(false)
    }

    /// `GAME_CMSG_ATTACK_AGENT` (`0x8026`): the target and the call byte
    /// (`practice-target.jsonl` seq 125: `[29, 0]`).
    pub(crate) fn answer_attack(&self, state: &mut Connection, peer: &str, message: &[u8]) {
        let Some(target) = dword(message, 0) else {
            self.say(LogLevel::Warn, format!("Gameplay connection from {peer}: an attack of {} bytes cannot be read.", message.len()));
            return;
        };
        let answer = self.in_copy(state, |copy, me, laws| copy.attack(me, target, laws));
        self.say_refusal(peer, &format!("an attack on agent {target}"), answer);
    }

    /// `GAME_CMSG_USE_SKILL` (`0x8046`) and `0x8027`, the same for an attack skill: the skill, which copy
    /// of it, the target and the call byte (`practice-target.jsonl` seq 98; `docs/port/28-skill-system.md`,
    /// the client's messages). A skill that is not on the character's bar, or that cannot be used now, is
    /// released with `0x00E2`.
    pub(crate) fn answer_use_skill(&self, state: &mut Connection, peer: &str, message: &[u8]) {
        let (Some(skill), Some(copy), Some(target)) = (dword(message, 0), dword(message, 1), dword(message, 2))
        else {
            self.say(LogLevel::Warn, format!("Gameplay connection from {peer}: a skill use of {} bytes cannot be read.", message.len()));
            return;
        };
        let target = Some(target).filter(|target| *target != 0);
        let answer = self.in_copy(state, |running, me, laws| {
            if !running.body(me).is_some_and(|body| body.combat.bar.contains(&skill)) {
                return Err(Refusal::NoSkill);
            }
            running.use_skill(me, skill, copy, target, None, laws)
        });
        if matches!(answer, Some(Err(_)))
            && let Ok(word) = u16::try_from(skill)
        {
            self.send(peer, &[skill_packets::skill_released(state.agent_id(), word, copy)], "a skill refused");
        }
        self.say_refusal(peer, &format!("skill {skill}"), answer);
    }

    fn say_refusal(&self, peer: &str, what: &str, answer: Option<Result<(), Refusal>>) {
        if let Some(Err(refusal)) = answer {
            self.say(LogLevel::Debug, format!("Gameplay connection from {peer}: {what} is refused: {}.", refusal.says()));
        }
    }

    /// `0x80C1`: the agent the client selects, 0 for none (`HandleSetSelectionOpcode`;
    /// `docs/evidence/recordings-2026-12-02/isle-arrival-dialogue-gadgets.md` A.7).
    pub(crate) fn answer_selection(&self, state: &mut Connection, message: &[u8]) {
        state.selected = dword(message, 0).filter(|agent| *agent != 0);
    }

    /// The character walks by its own order: what it was doing stops. Dead, it does not walk: answers
    /// whether it may.
    pub(crate) fn may_walk(&self, state: &Connection) -> bool {
        self.in_copy(state, |copy, me, _| {
            if !copy.is_alive(me) {
                return false;
            }
            copy.stop_using(me);
            copy.stop_attack(me);
            true
        })
        .unwrap_or(true)
    }

    /// Give a character's body what its fights need: what it holds and wears, and where it comes back -
    /// the map's own first point, or where it enters when the map has none. Where a map's shrines are is
    /// not in this server yet.
    pub(crate) fn arm(&self, body: &mut Agent, player: &crate::agents::Player, load: &MapLoad) {
        body.combat.is_player = true;
        body.combat.team = crate::agents::player::PLAYER_TEAM_TOKEN;
        body.combat.profession = player.profession;
        let point = self.world.spawns_of(load.map.id).into_iter().min_by_key(|point| point.index);
        body.combat.home = match point {
            Some(point) => Home {
                at: Pos { x: point.x, y: point.y, plane: point.plane.max(0) as u16 },
                facing: point.direction(),
            },
            None => Home { at: body.here(), facing: body.facing },
        };
        let worn = self.equipped_bag().map(|bag| bag.id);
        let items = load.inventory.items.iter().filter(|item| worn.is_some() && item.bag_id == worn);
        self.wear(body, items.map(|item| (item.item_type, item.modifiers.as_slice())));
    }

    /// What a body holds and wears, from its items' kinds and modifier words.
    fn wear<'a>(&self, body: &mut Agent, items: impl Iterator<Item = (u8, &'a [u32])> + Clone) {
        let rules = &self.world.body_rules().combat;
        body.combat.weapon =
            items.clone().find_map(|(item_type, modifiers)| Weapon::of(item_type, modifiers, rules));
        body.combat.armor = Armor::worn(items, body.combat.level, rules);
    }

    /// The character's worn items changed: its body holds and wears the new ones. A swing that had begun
    /// with the old weapon is cut.
    pub(crate) fn wear_again(&self, state: &mut Connection, uuid: &str) {
        let (Some(characters), Some(bag)) = (self.characters(), self.equipped_bag()) else {
            return;
        };
        let held = match characters.items_of(uuid) {
            Ok(held) => held,
            Err(error) => {
                self.say(LogLevel::Warn, format!("The character's items cannot be read: {error}"));
                return;
            }
        };
        let worn = held.iter().filter(|item| item.bag_id == bag.id);
        self.in_copy(state, |copy, me, _| copy.stop_attack(me));
        self.with_agent(state, |body| {
            self.wear(body, worn.map(|item| (item.item_type, item.modifiers.as_slice())));
        });
    }
}
