//! The movement family: the four messages that say where an agent is and where it wants to go.
//!
//! Reference: `src/server/game/Handlers/MovementHandler.cpp`, whose `HandleMovementOpcodes`-family
//! members read the message and call into the movement objects. The behaviours are ASURA's, ported
//! whole - `ASURA/crates/asura-world/src/agent.rs:710` (`handle_move_to_coord`), `:887`
//! (`handle_position_update`), `:1062` (`handle_cancel_movement`) and `:1117` (`handle_last_position`).
//!
//! What lives here is the translation: the message's fields, the answer the handler sends, and the
//! calls it makes into `Agents/` (the agent's own state and steps) and `Maps/Portals.rs` (the wall a
//! step crosses). The doorway check a report can make stays the clock's business too:
//! `WorldSession::step_map` decides it on the segment the agent's own advance walked
//! (`ASURA/crates/asura-world/src/instance.rs:290-308`), and `cross_portal` serves it.
//!
//! Each handler is an `impl WorldSession` method the session's dispatch calls by header.

use common::logging::LogLevel;

use crate::movement::walk_recorder::Decision;
use crate::server::packets::agent_packets;
use crate::server::world_session::{Connection, WorldSession};

impl WorldSession {
    /// Write down what the path system was asked and answered, when `/debug walk` is recording.
    fn record_decision(&self, state: &mut Connection, decision: &Decision) {
        let map_id = state.map_id() as i32;
        self.record_walk(state, |recording, _| recording.decision(self.world.graphs(), map_id, decision));
    }

    /// `GAME_CMSG_MOVE_TO_COORD` (`0x803E`): the agent is asked to walk to a point.
    ///
    /// `ASURA/crates/asura-world/src/agent.rs:710` (`handle_move_to_coord`), ported whole: the finder
    /// is asked for a path from where the agent stands; an empty path sends **nothing** (GWPS
    /// checks `0 < agent->waypoints.len`), and the answer is the finder's first waypoint -
    /// not the client's destination - because the client predicts a straight line and a straight line
    /// through a wall is what this message corrects.
    pub(crate) fn answer_move_to_coord(
        &self,
        state: &mut Connection,
        peer: &str,
        message: &[u8],
    ) {
        let body = &message[2..];
        if body.len() < 12 {
            self.say(
                LogLevel::Warn,
                format!(
                    "Gameplay connection from {peer}: a walk request is {} bytes and its point needs 16; it cannot be read.",
                    message.len()
                ),
            );
            return;
        }
        let destination = (
            f32::from_le_bytes([body[0], body[1], body[2], body[3]]),
            f32::from_le_bytes([body[4], body[5], body[6], body[7]]),
        );
        let plane = u32::from_le_bytes([body[8], body[9], body[10], body[11]]) as u16;
        let to = crate::terrain::Pos {
            x: destination.0,
            y: destination.1,
            plane,
        };
        let Some((agent_id, from, cell)) = self.with_agent(state, |agent| {
            (agent.agent_id, agent.here(), agent.motion.cell)
        }) else {
            return;
        };
        let walked = self.world.graphs().walk(state.map_id() as i32, from, to);
        self.record_decision(state, &Decision {
            asked: "click",
            body: from,
            cell,
            client: to,
            heading: None,
            answer: &walked,
        });
        match walked {
            crate::terrain::Walk::Found(waypoints) => {
                let waypoints = crate::agents::densify(waypoints, from, crate::agents::LIVE_CADENCE_STEP);
                let begun = self.with_agent(state, |agent| {
                    let speed = (agent.move_type != 1 || agent.move_speed != 1.0)
                        .then(|| agent_packets::agent_update_speed(agent_id, 1.0, 1));
                    agent.move_type = 1;
                    agent.move_speed = 1.0;
                    let first = agent.begin_walk(waypoints)?;
                    Some((
                        agent_packets::agent_move_to_point(
                            agent_id,
                            (first.pos.x, first.pos.y),
                            first.pos.plane,
                            agent.plane,
                        ),
                        speed,
                    ))
                });
                if let Some((walk, speed)) = begun.flatten() {
                    let mut reply: Vec<Vec<u8>> = speed.into_iter().map(|(_, f)| f).collect();
                    reply.push(walk.1);
                    // Everyone else is told where this agent is walking: GWPS broadcasts the
                    // same message (`ASURA/crates/asura-world/src/agent.rs:849-855`,
                    // `GameSrv_BroadcastAgentMoveToPoint`), and a client that is not told keeps drawing
                    // the walker where it last stood.
                    if let Some(copy) = self.my_copy(state)
                        && let Ok(copy) = copy.lock()
                    {
                        copy.broadcast(state.player_id(), &reply);
                    }
                    self.send_quiet(peer, &reply, "the walk");
                }
            }
            crate::terrain::Walk::NoPath | crate::terrain::Walk::NoGraph => {
                self.say(
                    LogLevel::Debug,
                    format!(
                        "Gameplay connection from {peer}: agent {agent_id} cannot walk from ({:.1}, {:.1}) plane {} to ({:.1}, {:.1}) plane {plane}: nothing is sent, and the walk it is in goes on.",
                        from.x, from.y, from.plane, destination.0, destination.1
                    ),
                );
            }
        }
    }

    /// `GAME_CMSG_POSITION_UPDATE` (`0x803D`): where the client is, and the offset it is walking in.
    ///
    /// The report chooses where the body walks to, and never where it is (`Agents/mod.rs`): the answer is
    /// the direction, the movement type and the destination, the live capture's own order
    /// (`ASURA/crates/asura-world/src/agent.rs:1000-1029`), with the destination retail's
    /// (`PathGraphs::walk_report`). A report that is not finite, or whose type is outside 1-8, is dropped
    /// (`agent.rs:923-929`).
    pub(crate) fn answer_position_update(
        &self,
        state: &mut Connection,
        peer: &str,
        message: &[u8],
    ) {
        let body = &message[2..];
        if body.len() < 24 {
            self.say(
                LogLevel::Warn,
                format!(
                    "Gameplay connection from {peer}: a position report is {} bytes and needs 26; it cannot be read.",
                    message.len()
                ),
            );
            return;
        }
        let position = (
            f32::from_le_bytes([body[0], body[1], body[2], body[3]]),
            f32::from_le_bytes([body[4], body[5], body[6], body[7]]),
        );
        let plane = u32::from_le_bytes([body[8], body[9], body[10], body[11]]) as u16;
        let offset = (
            f32::from_le_bytes([body[12], body[13], body[14], body[15]]),
            f32::from_le_bytes([body[16], body[17], body[18], body[19]]),
        );
        let move_type = u32::from_le_bytes([body[20], body[21], body[22], body[23]]) as u8;
        if ![position.0, position.1, offset.0, offset.1]
            .iter()
            .all(|value| value.is_finite())
            || !(1..=8).contains(&move_type)
        {
            return;
        }
        let map_id = state.map_id() as i32;
        let report = crate::terrain::Pos {
            x: position.0,
            y: position.1,
            plane,
        };
        let Some((body, cell, walked, reply)) = self.with_agent(state, |agent| {
            let (body, cell) = (agent.here(), agent.motion.cell);
            let walked = self.world.graphs().walk_report(
                map_id,
                body,
                agent.motion.cell,
                report,
                offset,
                crate::terrain::pathfind::directional::DirectionalSettings::default(),
            );
            let reply = match &walked {
                crate::terrain::Walk::Found(points) => {
                    agent.begin_manual_walk(points.clone(), offset, move_type)
                }
                crate::terrain::Walk::NoPath => Vec::new(),
                crate::terrain::Walk::NoGraph => {
                    agent.place(report);
                    Vec::new()
                }
            };
            (body, cell, walked, reply)
        }) else {
            return;
        };
        self.record_decision(state, &Decision {
            asked: "report",
            body,
            cell,
            client: report,
            heading: Some(offset),
            answer: &walked,
        });
        let reply: Vec<Vec<u8>> = reply.into_iter().map(|(_, frame)| frame).collect();
        self.say(
            LogLevel::Debug,
            format!(
                "Gameplay connection from {peer}: a position report ({:.1}, {:.1}) plane {plane}, the body at ({:.1}, {:.1}) plane {}: {}, {} message(s) answered.",
                position.0,
                position.1,
                body.x,
                body.y,
                body.plane,
                match walked {
                    crate::terrain::Walk::Found(points) => format!("{} point(s)", points.len()),
                    crate::terrain::Walk::NoPath => "no way from there".to_string(),
                    crate::terrain::Walk::NoGraph => "the map has no graph".to_string(),
                },
                reply.len()
            ),
        );
        // The step this report moved the character along: the doorway test is the wall the step
        // crosses, not the position a tick may already have advanced
        // (`ASURA/crates/asura-world/src/agent.rs:1038-1041`, `record_portal_step`).
        state.record_portal_step(position);
        if !reply.is_empty() {
            // Everyone else is told what this report made the agent do, before the walker itself is
            // (`ASURA/crates/asura-world/src/agent.rs:1041-1042`: `instance.broadcast`, then `send`).
            if let Some(copy) = self.my_copy(state)
                && let Ok(copy) = copy.lock()
            {
                copy.broadcast(state.player_id(), &reply);
            }
            self.send_quiet(peer, &reply, "the walk the report asked for");
        }
    }

    /// `GAME_CMSG_CANCEL_MOVEMENT` (`0x8028`): the client stopped walking.
    ///
    /// `ASURA/crates/asura-world/src/agent.rs:1062` (`handle_cancel_movement`): the agent's own walk is
    /// cancelled - destination to where it stands, speed to zero - and every client is told it stopped
    /// with `0x0028`. Cancelling is the load-bearing half: without it the server keeps advancing its
    /// copy along the abandoned path and answers the next click from a position the client left behind.
    pub(crate) fn answer_cancel_movement(
        &self,
        state: &mut Connection,
        peer: &str,
    ) {
        let Some((stop, was_walking)) = self.with_agent(state, |agent| {
            let was_walking = 0.0 < agent.motion.speed;
            agent.cancel_movement();
            (agent_packets::agent_stop_moving(agent.agent_id), was_walking)
        }) else {
            return;
        };
        self.say(
            LogLevel::Debug,
            format!(
                "Gameplay connection from {peer}: the client cancelled walking{}.",
                if was_walking {
                    " and a server-side walk was running: cancelled"
                } else {
                    ""
                }
            ),
        );
        // Every client is told it stopped, before the walker itself is
        // (`ASURA/crates/asura-world/src/agent.rs:1103-1104`).
        if let Some(copy) = self.my_copy(state)
            && let Ok(copy) = copy.lock()
        {
            copy.broadcast(state.player_id(), std::slice::from_ref(&stop.1));
        }
        self.send_quiet(peer, &[stop.1], "the stop");
    }

    /// `GAME_CMSG_LAST_POS_BEFORE_MOVE_CANCELED` (`0x8047`): the stopping point a cancel carries.
    ///
    /// The answer is the movement type 9 and the way to that point, whatever the distance: retail's
    /// answer to 47 of the 51 stops of the movement, isle, ground and throttle recordings
    /// (`recordings/client/feature/`), the body being behind the client at every one. ASURA put its own
    /// copy on the point, and answered nothing past a distance (`agent.rs:1117`); the client's copy was
    /// then still walking.
    pub(crate) fn answer_last_position(
        &self,
        state: &mut Connection,
        peer: &str,
        message: &[u8],
    ) {
        let body = &message[2..];
        if body.len() < 12 {
            self.say(
                LogLevel::Warn,
                format!(
                    "Gameplay connection from {peer}: a stopping point is {} bytes and needs 16; it cannot be read.",
                    message.len()
                ),
            );
            return;
        }
        let position = (
            f32::from_le_bytes([body[0], body[1], body[2], body[3]]),
            f32::from_le_bytes([body[4], body[5], body[6], body[7]]),
        );
        let plane = u32::from_le_bytes([body[8], body[9], body[10], body[11]]) as u16;
        if !position.0.is_finite() || !position.1.is_finite() {
            state.portal.last_step = None;
            return;
        }
        let map_id = state.map_id() as i32;
        let stop = crate::terrain::Pos {
            x: position.0,
            y: position.1,
            plane,
        };
        let Some((body, cell, walked, reply)) = self.with_agent(state, |agent| {
            let (body, cell) = (agent.here(), agent.motion.cell);
            let walked = self.world.graphs().walk_to_stop(
                map_id,
                body,
                agent.motion.cell,
                stop,
                crate::terrain::pathfind::directional::DirectionalSettings::default(),
            );
            let reply = match &walked {
                crate::terrain::Walk::Found(points) => agent.stop_manual_walk(points.clone()),
                crate::terrain::Walk::NoPath => Vec::new(),
                crate::terrain::Walk::NoGraph => {
                    agent.place(stop);
                    Vec::new()
                }
            };
            (body, cell, walked, reply)
        }) else {
            return;
        };
        self.record_decision(state, &Decision {
            asked: "stop",
            body,
            cell,
            client: stop,
            heading: None,
            answer: &walked,
        });
        self.say(
            LogLevel::Debug,
            format!(
                "Gameplay connection from {peer}: a stopping point ({:.1}, {:.1}) plane {plane}, the body at ({:.1}, {:.1}) plane {}: {} message(s) answered.",
                position.0,
                position.1,
                body.x,
                body.y,
                body.plane,
                reply.len()
            ),
        );
        // The client's own step to the point crosses a doorway the same way a walk does
        // (`ASURA/crates/asura-world/src/agent.rs:1175-1179`).
        state.record_portal_step(position);
        if !reply.is_empty() {
            let reply: Vec<Vec<u8>> = reply.into_iter().map(|(_, frame)| frame).collect();
            if let Some(copy) = self.my_copy(state)
                && let Ok(copy) = copy.lock()
            {
                copy.broadcast(state.player_id(), &reply);
            }
            self.send_quiet(peer, &reply, "the stopping point");
        }
    }
}
