//! The party family: the party window's requests, the leader's countdown, `/resign`, and a party that
//! goes to another map.
//!
//! AzerothCore: `src/server/game/Handlers/GroupHandler.cpp` - the handler reads the message and the group
//! decides. The decisions and the frames are `Parties/mod.rs`'s, ported from
//! `ASURA/crates/asura-world/src/party.rs`; the requests' dispatch is `ASURA/crates/asura-world/src/
//! dispatch.rs:102-114`. The table is the running copy's, so every answer is given with the copy locked.
//!
//! A travel needs two copies, the one the party leaves and the one it goes to, and never holds both: the
//! party is read from its copy, then the destination expects it, then its members are sent.

use common::logging::LogLevel;

use crate::districts::{Order, RunningCopy};
use crate::parties::{self, rules, Here, Plan};
use crate::server::packets::party_packets;
use crate::server::world_session::{CharacterSheet, Connection, WorldSession};
use crate::world::{map_kind, MapEntry};

impl WorldSession {
    /// Where a party request is asked from, as the copy stands.
    pub(crate) fn party_here(&self, state: &Connection, copy: &RunningCopy) -> Here {
        let map_id = state.map_id();
        Here {
            me: state.player_id(),
            in_outpost: self.is_outpost(map_id),
            max_size: Some(self.world.max_party_size(map_id)),
            everyone: copy.player_ids(),
        }
    }

    /// Whether a map is an outpost, where parties change.
    pub(crate) fn is_outpost(&self, map_id: u32) -> bool {
        self.world.maps().iter().any(|map| map.id == map_id && map.kind == Some(map_kind::OUTPOST))
    }

    /// One request of the party window. A refused request is answered with nothing on the wire, which is
    /// ASURA's answer (what a live server does then is **not captured**), and the refusal is the log line.
    pub(crate) fn answer_party_request(&self, state: &Connection, peer: &str, header: u16, message: &[u8]) {
        let word = party_packets::read_party_word(message.get(2..).unwrap_or_default());
        let answer = self.in_copy(state, |copy, _, _| {
            let here = self.party_here(state, copy);
            let table = &mut copy.parties;
            let (what, answer) = match (header, word) {
                (party_packets::CLIENT_PARTY_INVITE_PLAYER, Some(target)) => (
                    format!("invites player {target}"),
                    parties::handle_invite(table, &here, u32::from(target)),
                ),
                (party_packets::CLIENT_PARTY_ACCEPT_INVITE, Some(party)) => (
                    format!("accepts the invitation of party {party}"),
                    parties::handle_accept(table, &here, party),
                ),
                (party_packets::CLIENT_PARTY_ACCEPT_CANCEL, Some(party)) => (
                    format!("withdraws the invitation of party {party}"),
                    parties::handle_cancel(table, &here, party),
                ),
                (party_packets::CLIENT_PARTY_ACCEPT_REFUSE, Some(party)) => (
                    format!("declines the invitation of party {party}"),
                    parties::handle_refuse(table, &here, party),
                ),
                (party_packets::CLIENT_PARTY_KICK_PLAYER, Some(target)) => (
                    format!("kicks player {target}"),
                    parties::handle_kick(table, &here, u32::from(target)),
                ),
                (party_packets::CLIENT_PARTY_LEAVE_GROUP, _) => {
                    ("leaves its party".to_string(), parties::handle_leave(table, &here))
                }
                _ => (
                    format!("sends party message 0x{header:04X}"),
                    Err(format!("its {} byte(s) name no one", message.len())),
                ),
            };
            if let Ok(plan) = &answer {
                copy.deliver(plan);
            }
            (what, answer.map(|plan| plan.len()))
        });
        let me = state.player_id();
        match answer {
            Some((what, Ok(batches))) => self.say(
                LogLevel::Debug,
                format!("Gameplay connection from {peer}: party: player {me} {what}; {batches} batch(es) sent."),
            ),
            Some((what, Err(why))) => self.say(
                LogLevel::Debug,
                format!("Gameplay connection from {peer}: party: player {me} {what}: refused ({why}); nothing sent."),
            ),
            None => {}
        }
    }

    /// `GAME_CMSG_PARTY_CANCEL_ENTER_CHALLENGE` (`0x80A3`): the leader stops its party's countdown.
    pub(crate) fn answer_cancel_countdown(&self, state: &Connection) {
        self.in_copy(state, |copy, _, _| {
            let plan = copy.parties.cancel_countdown(state.player_id());
            copy.deliver(&plan);
        });
    }

    /// `GAME_CMSG_PARTY_RETURN_TO_OUTPOST` (`0x80A7`): a defeated party's leader sends everyone back to
    /// the leader's last outpost (`ASURA/crates/asura-world/src/party.rs:1001-1035`).
    pub(crate) fn answer_return_to_outpost(&self, state: &mut Connection, peer: &str, sheet: &CharacterSheet) {
        let me = state.player_id();
        let may = self.in_copy(state, |copy, _, _| {
            copy.parties.party_of(me).is_some_and(|party| party.leader == me && party.defeated)
        });
        if may != Some(true) {
            return;
        }
        let outpost = u32::from(sheet.last_outpost);
        let Some(destination) = self.world.maps().iter().find(|map| map.id == outpost && map.is_hostable()).cloned()
        else {
            self.say(
                LogLevel::Warn,
                format!("Gameplay connection from {peer}: this world does not host the last outpost, map {outpost}; the return is refused."),
            );
            return;
        };
        self.move_party(state, peer, sheet, &destination, None, &[]);
    }

    /// `/resign`: the player dies after `World.ResignSecs`, and its party is defeated once every member in
    /// the map has resigned. Only in an explorable: a town has nothing to resign from. The line is the one
    /// the client is told after the request (`multiplay-live-20261106-200638.jsonl` seq 16-17).
    pub(crate) fn resign(&self, state: &mut Connection, peer: &str) {
        if self.is_outpost(state.map_id()) {
            self.answer_error(state, peer, "You can resign only in an explorable area.");
            return;
        }
        let delay = std::time::Duration::from_secs(u64::from(self.world.settings().resign_secs));
        match self.in_copy(state, |copy, me, _| copy.resign(me, delay)) {
            Some(true) => self.answer_line(state, peer, "You have resigned."),
            _ => self.answer_error(state, peer, "You have resigned already."),
        }
    }

    /// The travel this player's party is on, or that the end of its countdown asks it to lead.
    pub(crate) fn follow_order(&self, state: &mut Connection, peer: &str, sheet: &CharacterSheet) {
        let player_id = state.player_id();
        let Some(Some(order)) = self.in_copy(state, |copy, _, _| copy.take_order(player_id)) else {
            return;
        };
        match order {
            Order::Lead(destination) => {
                self.move_party(state, peer, sheet, &destination, None, &[]);
            }
            Order::Follow { destination, landing, district } => {
                self.begin_transfer(state, peer, sheet, &destination, landing, district);
            }
        }
    }

    /// Send this player and the members of its party who are in the map to another map, into one copy of it,
    /// where they are one party again. Any member brings the party through a doorway
    /// (`ASURA/crates/asura-world/src/travel.rs:795-802`).
    ///
    /// The leader counts first, then the others in the order they joined, as many as the destination allows
    /// (R26, `rules::travelling_count`); the one who starts the travel always goes. Whoever is in
    /// `left_out` stays, and so does everyone the destination has no room for: their party goes on without
    /// the ones who left, as after any departure.
    pub(crate) fn move_party(
        &self,
        state: &mut Connection,
        peer: &str,
        sheet: &CharacterSheet,
        destination: &MapEntry,
        landing: Option<(f32, f32)>,
        left_out: &[u32],
    ) -> bool {
        if state.moved {
            return false;
        }
        let me = state.player_id();
        let most = Some(self.world.max_party_size(destination.id));
        let going = self.in_copy(state, |copy, _, _| {
            let party = copy.parties.party_of(me)?;
            if party.moving {
                return None;
            }
            let present = party.present();
            let mut going: Vec<u32> = present.iter().copied().filter(|member| !left_out.contains(member)).collect();
            going.truncate(rules::travelling_count(going.len(), most).unwrap_or(1).max(1));
            if !going.contains(&me) {
                going.pop();
                going.push(me);
            }
            let characters: Vec<[u8; 16]> =
                going.iter().filter_map(|member| copy.view(*member)).map(|view| view.character).collect();
            (characters.len() == going.len()).then_some((going.len() == present.len(), going, characters))
        });
        // The party is already on its way, and this player's own order is waiting for it.
        let Some(Some((everyone, going, characters))) = going else {
            return false;
        };
        if going.len() == 1 {
            return self.begin_transfer(state, peer, sheet, destination, landing, 0);
        }
        let settings = self.world.settings();
        let hold = std::time::Duration::from_secs(u64::from(settings.explorable_disconnect_hold));
        let now = crate::server::world_session::unix_now();
        let district = match self.world.districts().lock() {
            Ok(mut districts) => {
                districts.expect(destination, &characters, settings.district_allotment, now, hold)
            }
            Err(_) => return false,
        };
        if !self.begin_transfer(state, peer, sheet, destination, landing, district) {
            return false;
        }
        self.say(
            LogLevel::Debug,
            format!(
                "Gameplay connection from {peer}: party: {} player(s) go to map {} district {district}.",
                going.len(),
                destination.id
            ),
        );
        self.in_copy(state, |copy, _, _| {
            if everyone {
                copy.parties.set_moving(me);
            }
            for member in going.into_iter().filter(|member| *member != me) {
                copy.order(member, Order::Follow { destination: destination.clone(), landing, district });
            }
        });
        true
    }

    /// A player leaves the map: what its party is told, before the copy forgets it. `dropped` is a
    /// connection that was lost, whose place an explorable keeps (R11).
    pub(crate) fn party_farewell(&self, here: &Here, copy: &mut RunningCopy, dropped: bool) {
        let hold = std::time::Duration::from_secs(u64::from(self.world.settings().explorable_disconnect_hold));
        let until = copy.due_in(hold);
        let plan: Plan = parties::left_instance(&mut copy.parties, here, dropped, until);
        copy.deliver(&plan);
    }
}
