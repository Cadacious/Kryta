//! The travel family: a transfer from one map to another, and the three things that can start one.
//!
//! Reference: `src/server/game/Handlers/` has no travel file of its own - a transfer is a game object's
//! operation there (`Player::TeleportTo`, and the map-to-map hand-off) driven by the handler that saw
//! the request. The behaviours here are ASURA's, ported whole, and its own files say why they are one
//! cycle and not one per trigger: `ASURA/crates/asura-world/src/travel.rs` - `/tp`
//! (`answer_teleport_command`, `travel.rs:184-258`), the world map's request (`answer_party_travel`,
//! `:279-302`), the travel object's touch (`answer_travel_init`, `:132-169`), and the doorway a step
//! crossed (`cross_portal`, `:319-388`). Every one of them ends in `begin_transfer` (`:401-534`).
//!
//! A player's party goes with it through a doorway, and with its leader from the world map
//! (`PartyHandler.rs`, `move_party`, which ends in the same `begin_transfer` once for each member).
//!
//! Each trigger is an `impl WorldSession` method the session calls.

use common::logging::LogLevel;

use crate::server::world_session::CharacterSheet;
use crate::parties::rules;
use crate::server::packets::{
    agent_packets, character_packets, misc_packets, party_packets,
};
use crate::server::world_session::{parse_address, Connection, WorldSession, TRAVEL_EFFECT};

impl WorldSession {
    /// A crossing decided from the player's **own step**: where the character stood before this report
    /// and where it stands after it.
    ///
    /// `ASURA/crates/asura-world/src/travel.rs:319-388` (`portal_crossed`), ported whole: a crossing
    /// already in flight owns the connection, the map's own arches decide whether the step crosses a
    /// wall, an arch that names no destination does nothing and says so, and the receiving map's
    /// arrival decides where the traveller stands. It ends in the same `begin_transfer` every other
    /// trigger ends in, because GWPS has one cycle and not one per trigger.
    pub(crate) fn cross_portal(
        &self,
        state: &mut Connection,
        peer: &str,
        sheet: &CharacterSheet,
        from: (f32, f32),
        to: (f32, f32),
    ) {
        if state.moved {
            return;
        }
        let from_map = state.map_id();
        let Some(crossed) = self.world.portals().crossed(from_map, from, to) else {
            return;
        };
        let Some(to_map) = crossed.to_map else {
            self.say(
                LogLevel::Debug,
                format!(
                    "Gameplay connection from {peer}: the character crossed a doorway of map {from_map} from ({:.0}, {:.0}) to ({:.0}, {:.0}); no destination is recorded for that doorway.",
                    from.0, from.1, to.0, to.1
                ),
            );
            return;
        };
        // The receiving map decides where the traveller stands: an arrival it states for this map is a
        // position and a facing; without one the destination falls back to its own spawn point.
        let arrival = self
            .world
            .arrivals()
            .iter()
            .find(|arrival| arrival.map_id == to_map && arrival.from_map == from_map)
            .copied();
        let landing = arrival.map(|arrival| (arrival.x, arrival.y));
        self.say(
            LogLevel::Debug,
            format!(
                "Gameplay connection from {peer}: the character crossed the doorway of map {from_map} at ({:.0}, {:.0}) -> ({:.0}, {:.0}): crossing to {to_map}{}",
                from.0,
                from.1,
                to.0,
                to.1,
                match arrival {
                    Some(arrival) => format!(
                        " (arrival at ({:.1}, {:.1}) facing {:.2})",
                        arrival.x,
                        arrival.y,
                        arrival.angle.unwrap_or(0.0)
                    ),
                    None => " (no arrival stated; the destination's spawn point answers)".to_string(),
                }
            ),
        );
        let Some(destination) = self
            .world
            .maps()
            .iter()
            .find(|map| map.id == to_map && map.is_hostable())
            .cloned()
        else {
            self.say(
                LogLevel::Debug,
                format!(
                    "Gameplay connection from {peer}: instance {to_map} cannot be served by this world; the crossing is refused."
                ),
            );
            return;
        };
        self.move_party(state, peer, sheet, &destination, landing, &[]);
    }

    /// `GAME_CMSG_PARTY_TRAVEL` (`0x80B1`, nine bytes): the client asks for an instance from the
    /// world map.
    ///
    /// `ASURA/crates/asura-world/src/travel.rs`, `handle_party_travel`: the first two bytes are the
    /// instance it wants; a map this world does not host is refused by saying so, and a map it hosts goes
    /// to `begin_transfer`. The nine bytes are the client's own frame - `B1 80 | 94 00 | 02 | 00 00 | 0...`
    /// in the working implementation's log - of which the instance is read, and the last byte: 0 when the
    /// player has confirmed what it was asked with `0x01E7`.
    ///
    /// What it does to a party is `rules::travel_request`'s answer, and the questions are the client's own
    /// (`ASURA/crates/asura-world/src/travel.rs:447-518`): a member, or anyone in an explorable, leaves its
    /// party and travels alone, asked first with `0x01E7 {4}`; a leader in an outpost takes its party after
    /// the countdown, and when a member has not unlocked the destination it is asked with `0x01E7 {5}`,
    /// and the others then go at once.
    pub(crate) fn answer_party_travel(
        &self,
        state: &mut Connection,
        peer: &str,
        message: &[u8],
        sheet: &CharacterSheet,
    ) {
        let body = &message[2..];
        if body.len() < 2 {
            self.say(
                LogLevel::Warn,
                format!(
                    "Gameplay connection from {peer}: a travel request is {} bytes and names no instance; it cannot be read.",
                    message.len()
                ),
            );
            return;
        }
        let map_id = u32::from(u16::from_le_bytes([body[0], body[1]]));
        // A record the client can resolve and this world cannot load is not servable: ASURA's own
        // `catalogue::entry` answers `None` for a map with no archive file
        // (`ASURA/crates/asura-world/src/catalogue.rs:54-63`).
        let Some(destination) = self
            .world
            .maps()
            .iter()
            .find(|map| map.id == map_id && map.is_hostable())
            .cloned()
        else {
            self.say(
                LogLevel::Debug,
                format!(
                    "Gameplay connection from {peer}: instance {map_id} cannot be served by this world; the travel is refused."
                ),
            );
            return;
        };
        let me = state.player_id();
        let in_outpost = self.is_outpost(state.map_id());
        let confirmed = body.get(6) == Some(&0);
        let (leader, size) =
            self.in_copy(state, |copy, _, _| copy.parties.leader_and_size(me)).unwrap_or((me, 1));
        match rules::travel_request(in_outpost, leader == me, size as usize) {
            rules::TravelRequest::Alone => {
                self.begin_transfer(state, peer, sheet, &destination, None, 0);
            }
            rules::TravelRequest::LeavesParty if !confirmed => {
                let question = party_packets::party_travel_confirmation(party_packets::TRAVEL_LEAVES_PARTY);
                self.send(peer, &[question], "the question whether to leave the party");
            }
            rules::TravelRequest::LeavesParty => {
                self.in_copy(state, |copy, _, _| {
                    let here = self.party_here(state, copy);
                    if let Some(plan) = crate::parties::leave_to_travel_grey(&mut copy.parties, &here) {
                        copy.deliver(&plan);
                    }
                });
                self.begin_transfer(state, peer, sheet, &destination, None, 0);
            }
            rules::TravelRequest::PartyAfterCountdown => {
                let left_out = self.members_without(state, destination.id);
                if left_out.is_empty() {
                    self.start_countdown(state, peer, &destination);
                } else if confirmed {
                    self.move_party(state, peer, sheet, &destination, None, &left_out);
                } else {
                    let question =
                        party_packets::party_travel_confirmation(party_packets::TRAVEL_LEAVES_MEMBERS);
                    self.send(peer, &[question], "the question whether to leave members behind");
                }
            }
        }
    }

    /// The members of this player's party, in the map, who have not unlocked a map
    /// (`rules::follows_to_outpost`). One whose row cannot be read goes with its leader.
    fn members_without(&self, state: &Connection, map_id: u32) -> Vec<u32> {
        let me = state.player_id();
        let others: Vec<(u32, [u8; 16])> = self
            .in_copy(state, |copy, _, _| {
                let present = copy.parties.party_of(me).map(|party| party.present()).unwrap_or_default();
                present
                    .into_iter()
                    .filter(|member| *member != me)
                    .filter_map(|member| copy.view(member).map(|view| (member, view.character)))
                    .collect()
            })
            .unwrap_or_default();
        let Some(characters) = self.characters() else {
            return Vec::new();
        };
        others
            .into_iter()
            .filter(|(_, character)| {
                characters
                    .unlocked_maps(&crate::characters::uuid_text(character))
                    .is_ok_and(|unlocked| !rules::follows_to_outpost(unlocked.contains(&map_id)))
            })
            .map(|(member, _)| member)
            .collect()
    }

    /// The leader's party travels when the countdown ends: each member in the map is shown it, with the
    /// destination's name (`ASURA/crates/asura-world/src/party.rs:1696-1767`). A map whose name the
    /// pack does not give a number for is counted down without the window, because a window with no name
    /// ends the client.
    fn start_countdown(&self, state: &Connection, peer: &str, destination: &crate::world::MapEntry) {
        let me = state.player_id();
        let seconds = self.world.settings().countdown_secs;
        let started = self.in_copy(state, |copy, _, _| {
            let ends_at = copy.due_in(std::time::Duration::from_secs(u64::from(seconds)));
            let countdown = crate::parties::Countdown { ends_at, destination: destination.clone() };
            if !copy.parties.start_countdown(me, countdown) {
                return false;
            }
            let present = copy.parties.party_of(me).map(|party| party.present()).unwrap_or_default();
            if let Some(name_id) = destination.name_id {
                let name = party_packets::encoded_string_id(name_id);
                for member in present {
                    let initiator = u8::from(member == me);
                    copy.tell_player(
                        member,
                        &[
                            party_packets::party_lock(2, initiator),
                            party_packets::instance_travel_timer(
                                u16::try_from(seconds).unwrap_or(u16::MAX),
                                initiator,
                                &name,
                            ),
                        ],
                    );
                }
            }
            true
        });
        if started == Some(true) {
            self.say(
                LogLevel::Debug,
                format!(
                    "Gameplay connection from {peer}: party: player {me} leads its party to map {} in {seconds} s.",
                    destination.id
                ),
            );
        }
    }

    /// The frames a travel puts on the wire, in the working implementation's own order
    /// (`ASURA/crates/asura-world/src/travel.rs:480-518`): the player's agent takes the travel effect,
    /// its walk stops, the redirect names where to reconnect and with what token, the map update follows
    /// in its twelve-byte form, and the travelling body is withdrawn from the map it is leaving - the party
    /// size, the party, the player and the agent.
    ///
    /// `district` is the district of the destination that expects this player's party, or 0.
    pub(crate) fn begin_transfer(
        &self,
        state: &mut Connection,
        peer: &str,
        sheet: &CharacterSheet,
        destination: &crate::world::MapEntry,
        landing: Option<(f32, f32)>,
        district: u32,
    ) -> bool {
        // A travel already in flight owns this connection: the client is about to reconnect, and a
        // second redirect would send it two.
        if state.moved {
            return false;
        }

        // The address the client will dial. The working implementation publishes one
        // (`--public`, `ASURA/crates/asura-world/src/main.rs:73`); this world states it in its own file,
        // and this stack's client dials the address it was launched against (`docs/port/02-wire.md`).
        let Some((host, port)) = parse_address(&self.world.settings().public_address) else {
            self.say(
                LogLevel::Error,
                format!(
                    "Gameplay connection from {peer}: World.PublicAddress is '{}', which is not an IPv4 address and port; the travel is refused.",
                    self.world.settings().public_address
                ),
            );
            return false;
        };

        // A number drawn per travel, so the world can tell one client's connection from another's: the
        // arriving connection presents it, and the hand-off row is what names the map it is for.
        let mut token_bytes = [0u8; 4];
        if getrandom::getrandom(&mut token_bytes).is_err() {
            self.say(
                LogLevel::Warn,
                format!("Gameplay connection from {peer}: no entropy for the player token; using zero."),
            );
        }
        let player_token = u32::from_le_bytes(token_bytes);
        let account = state.account;
        let language = 0;

        // The hand-off, written before the redirect: the connection the client is about to open reads it
        // to learn the map and the district. It is the login database's row, because that is where this
        // stack's login writes the one a client asks for (`docs/port/06-world-plan.md`, "The three seams").
        let mut recorded = false;
        if let Some(login) = self.login.as_ref() {
            let travels = crate::maps::DatabaseTravels::new(
                std::sync::Arc::clone(login),
                self.log.clone(),
            );
            let travel = crate::maps::Travel {
                account,
                world: self.world.realm(),
                map_id: destination.id,
                district,
                language,
                player_token,
                // The landing a crossing hands over; every other trigger states none, which clears
                // the saved position rather than keeping it (travel.rs:396-400, 446-468).
                landing: landing.map(|(x, y)| crate::maps::travels::Landing {
                    x,
                    y,
                    plane: 0,
                    from_map: state.map_id(),
                }),
                // The same client, travelling on: the hand-off stays in the login it arrived on.
                login: state.login,
            };
            match travels.record(&travel) {
                Ok(()) => {
                    recorded = true;
                    self.say(
                        LogLevel::Debug,
                        format!(
                            "Gameplay connection from {peer}: the travel to map {} is recorded for world {}; the world claims it when the connection presents token 0x{player_token:08X}.",
                            destination.id, self.world.realm()
                        ),
                    );
                }
                Err(error) => self.say(
                    LogLevel::Error,
                    format!(
                        "Gameplay connection from {peer}: the travel to map {} was not recorded ({error}); the client would reconnect with no hand-off, so the redirect is not sent.",
                        destination.id
                    ),
                ),
            }
        }
        if !recorded {
            self.say(
                LogLevel::Warn,
                format!(
                    "Gameplay connection from {peer}: a travel to map {} cannot be handed off without the login database; the connection stays where it is.",
                    destination.id
                ),
            );
            return false;
        }
        // Only now: a refused travel leaves the character walking where it is
        // (`ASURA/crates/asura-world/src/travel.rs:404-433`, `:523`).
        state.moved = true;

        // The arriving position is the destination's to decide, and it is written before the redirect so
        // the connection the client is about to open reads it (`ASURA/crates/asura-world/src/travel.rs:446-468`).
        // A crossing hands over its landing; every other travel states none, which **clears** the saved
        // position - a travel does not preserve where a character was, only a disconnect does.
        self.place_for_travel(destination, landing, sheet);

        let agent = state.agent_id();
        let player = state.player_id();
        let is_explorable = self.world.settings().travel_explorable.flag(destination.kind.unwrap_or(0));
        let frames = vec![
            agent_packets::agent_update_effects(agent, TRAVEL_EFFECT).1,
            agent_packets::agent_stop_moving(agent).1,
            misc_packets::transfer_game_server_info(
                host,
                port,
                self.world.realm(),
                0, // region: the reference sends its district's region, and this world has no regions
                player_token,
                is_explorable as u8,
                destination.id as u16,
            )
            .1,
            misc_packets::map_update_current(destination.id as u16, 0),
            party_packets::player_update_party_size(player, 1),
            party_packets::player_update_party(player, 0),
            character_packets::player_destroy(player).1,
            agent_packets::world_remove_agent(agent).1,
        ];
        self.send(peer, &frames, "the redirect");
        self.say(
            LogLevel::Debug,
            format!(
                "Gameplay connection from {peer}: the character '{}' travels to map {} ('{}'); the client is told to dial {}.{}.{}.{}:{} with token 0x{player_token:08X}.",
                sheet.name,
                destination.id,
                destination.name,
                host[0],
                host[1],
                host[2],
                host[3],
                port
            ),
        );
        true
    }

    /// `GAME_CMSG_TRAVEL_INIT` (`0x80C1`, ten bytes): the client touched a travel object - a portal, a
    /// door, a signpost.
    ///
    /// `ASURA/crates/asura-world/src/travel.rs:132-169` (`handle_travel_init`), ported whole: the two
    /// agent ids are read - the object the player used, and a second one that has been zero in every
    /// measurement - and the touch is named in the log. **It names an agent, not a map**, so the
    /// destination is this server's knowledge and not the client's: the object it names leads somewhere
    /// only because a row says so. The doorway crossing itself is decided from the player's own step
    /// (`travel.rs:319-388`, `portal_crossed`), not from this message, so this arm starts no transfer -
    /// which is exactly what it does in the working implementation.
    pub(crate) fn answer_travel_init(
        &self,
        state: &mut Connection,
        peer: &str,
        message: &[u8],
        sheet: &CharacterSheet,
    ) {
        let body = &message[2..];
        if body.len() < 8 {
            self.say(
                LogLevel::Warn,
                format!(
                    "Gameplay connection from {peer}: a travel touch is {} bytes and needs 10; it cannot be read.",
                    message.len()
                ),
            );
            return;
        }
        let agent = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
        let other = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
        self.say(
            LogLevel::Debug,
            format!(
                "Gameplay connection from {peer}: the character '{}' touched a travel object in map {}: TRAVEL_INIT agent 0x{agent:08X}, second 0x{other:08X}; no portal row names that agent, so no travel starts.",
                sheet.name,
                state.map_id()
            ),
        );
    }

    /// `/tp <alias>` and `/teleport <alias>`: GWPS's `GameSrv_HandleTeleportCommand`
    /// (`GmCommands.c:155-216`), ported whole from
    /// `ASURA/crates/asura-world/src/travel.rs:184-258` (`teleport`).
    ///
    /// A teleport is not a position change - it is a **server transfer**, the same cycle a portal
    /// starts, so it ends in `begin_transfer` exactly as the client's own request does. GWPS's
    /// refusals are here, in its order: an argument that names nothing, a name no
    /// map has (`Unknown map name. Type /maps.`), a target this world has no row for, and finally the command's own "You are already here."
    ///
    /// What is not here, and is named rather than hidden: the working implementation also loads a
    /// destination on demand (`--on-demand`, `travel.rs:216-247`); this world has no such switch, so a
    /// map it has no row for is refused instead of loaded.
    pub(crate) fn answer_teleport_command(
        &self,
        state: &mut Connection,
        peer: &str,
        sheet: &CharacterSheet,
        argument: &str,
    ) {
        if crate::chat::alias_key(argument).is_empty() {
            // `GmCommand_ToAscii` refuses an empty argument, and the answer is the invalid-command line
            // (`GmChat.c:130-140`), which is the one server-composed sentence GWPS sends.
            self.answer_line(state, peer, "Unknown command");
            return;
        }
        let Some(map) = crate::chat::find_map(argument, self.world.maps(), &self.world.synonyms()) else {
            // `GmCommands.c:172-177`: "Unknown map name. Type /maps." - GWPS's own sentence, sent on
            // the answer channel (`GmChat.c:116-143`). GWPS takes no number, so that answer is this tree's.
            let line = match argument.trim().parse::<u32>() {
                Ok(number) => format!("No map has the number {number}. Type /maps."),
                Err(_) => "Unknown map name. Type /maps.".to_string(),
            };
            self.answer_line(state, peer, &line);
            return;
        };
        let (map_id, label) = (map.id, map.name.clone());
        let Some(destination) = self
            .world
            .maps()
            .iter()
            .find(|map| map.id == map_id && map.is_hostable())
            .cloned()
        else {
            // The map is named; this world hosts no row for it. GWPS pre-spawns one
            // server per map, so its answer would be a transfer; this one can only say so.
            self.answer_line(state, peer, &format!("{label} ({map_id}) is not on this server."));
            return;
        };
        if map_id == state.map_id() {
            // `GmCommands.c:198-202`. **The command's own refusal, not a travel policy**: the
            // client-driven requests (`0x80B1`) are carried out without this check, because there the
            // client has already decided and a second opinion is a gate. A typed alias that names the
            // instance the character stands in is GWPS's "You are already here." and nothing
            // more.
            self.answer_line(state, peer, "You are already here.");
            return;
        }
        // Refused here, while the player still stands somewhere: a map with no point to arrive at refuses
        // the load (`Agents/Entry.rs`), which is after the client has left. AzerothCore checks the
        // destination before it teleports (`MapMgr::IsValidMapCoord`, `cs_tele.cpp:111-115`). A travel
        // forgets the saved position, so the map's own points are all there is.
        if crate::agents::entry_point(&crate::agents::Entering {
            map: &destination,
            spawns: self.world.spawns(),
            landing: None,
            saved: None,
            scatter: self.world.settings().spawn_scatter,
            graphs: self.world.graphs(),
        })
        .is_none()
        {
            self.answer_line(
                state,
                peer,
                &format!("{label} has no arrival point on this server. You stay where you are."),
            );
            return;
        }
        // Said before the redirect, which is the last thing this connection is sent.
        self.answer_line(state, peer, &format!("Travelling to {label}."));
        if !self.begin_transfer(state, peer, sheet, &destination, None, 0) {
            self.answer_line(state, peer, "The travel failed. The server's log says why.");
        }
    }
}
