//! Who is in a running copy of a map, and the two sequences that say so.
//!
//! Ported from `ASURA/crates/asura-world/src/instance.rs:406-473` - `PeerView`, `introduction` and
//! `farewell` - and from the block a load builds with them (`player.rs:499-533`).
//!
//! A running copy of a map is a place other players can be in, and the client learns about them from
//! the server alone: `GameSrv_SendWorldAgents` (`GmAgent.c:310-331`) tells a joining player about each
//! body already there - the player, their party size, their party, then the agent itself - and
//! `GameSrv_BroadcastPlayerDestroy` (`GmPlayer.c:314`) with `GameSrv_BroadcastAgentRemove`
//! (`GmAgent.c:60`) takes one back out when it leaves.
//!
//! Who is inside which copy is the copy's own (`Running.rs`); what stays here is what every copy
//! shares: a player's view and the two sequences. The ids are the copy's own
//! (`RunningCopy::allocate_player`, `RunningCopy::allocate_agent`).

use crate::server::packets::{
    agent_packets, character_packets, instance_packets, item_packets, misc_packets, party_packets, title_packets,
};

/// Where a body stands, as the messages that carry it want it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Standing {
    /// The point, in the game's own units.
    pub position: (f32, f32),
    /// Which plane it stands on.
    pub plane: u16,
    /// Which way it faces, as the unit vector `WORLD_CREATE_AGENT` carries.
    pub direction: (f32, f32),
}

/// A peer as it is copied out of a running copy: everything a joining player needs to be told.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerView {
    /// The player's id, which the player messages name.
    pub player_id: u32,
    /// The character it is, which its unlocked maps and its place in a travelling party are kept by.
    pub character: [u8; 16],
    /// The agent the player drives.
    pub agent_id: u32,
    /// The character's name, as the client shows it.
    pub name: String,
    /// The account it belongs to, which a whisper to it is told on.
    pub account: [u8; 16],
    /// Its account's security level, which a command on it is compared with.
    pub security: common::common::AccountTypes,
    /// Where the body stands.
    pub standing: Standing,
    /// The nine item ids the body is drawn wearing, by slot.
    pub equipped: [u32; 9],
    /// The look the client builds its model from.
    pub appearance: u32,
    /// Its primary profession.
    pub profession: u8,
    /// Its secondary profession; 0 until it has one.
    pub secondary_profession: u8,
    /// The level the party and target windows show.
    pub level: u8,
    /// What it wears, a piece each.
    pub wearing: Vec<item_packets::NamedItem>,
    /// Its guild, by the number this copy gives it.
    pub guild: Option<crate::guilds::Badge>,
    /// The single rank the player displays, or zero when hidden.
    pub displayed_rank: u32,
    /// Which map this body is in.
    pub map_id: u32,
    /// Which district of it.
    pub district: u32,
}

/// The frames that introduce one player to another, in retail's order
/// (`recordings/client/feature/maps/pre-searing-load-3.jsonl` seq 210-228 and 299-312;
/// `ASURA/crates/asura-world/src/instance.rs:1031-1124`, `introduction`): the player, its guild when it
/// has one, its party's size and leader, its professions and level, its title when it shows one, its
/// flags, its effects, the agent, each piece it wears, the nine worn slots and its cape.
///
/// `party` is the leader of its party and how many are in it, as the copy's table has them. `speed` is the
/// world's own `World.AgentSpeed`, so the introduction states the same walking speed the instance advances
/// the same body by, and `team_token` is the one a load gives the client. Retail sends the title's own
/// record (`0x00F3`) before the title; a load here has sent every record it may name already.
pub fn introduction(peer: &PeerView, party: (u32, u32), speed: f32, team_token: u32) -> Vec<Vec<u8>> {
    let (leader, size) = party;
    let (player, agent) = (peer.player_id, peer.agent_id);
    let mut frames = vec![instance_packets::player_create(player, agent, peer.appearance, &peer.name)];
    if let Some(badge) = &peer.guild {
        frames.extend(crate::guilds::badge_frames(badge, agent));
    }
    frames.extend([
        party_packets::player_update_party_size(leader, size),
        party_packets::player_update_party(player, leader),
        agent_packets::agent_update_profession(agent, peer.profession, peer.secondary_profession),
        agent_packets::agent_property_update_int(
            agent_packets::AGENT_PROPERTY_PUBLIC_LEVEL,
            agent,
            u32::from(peer.level),
        ),
    ]);
    if peer.displayed_rank != 0 {
        frames.push(title_packets::rank_display(player as u16, peer.displayed_rank));
    }
    frames.extend([
        misc_packets::player_update_flags(player as u16, 0, 7),
        agent_packets::agent_initial_effects(agent, 0),
        agent_packets::world_create_agent(&agent_packets::CreateAgent {
            agent_id: agent,
            model_id: agent_packets::CHAR_CLASS_PLAYER_BASE | player,
            agent_type: agent_packets::AGENT_TYPE_LIVING,
            position: peer.standing.position,
            plane: peer.standing.plane,
            direction: peer.standing.direction,
            speed_base: speed,
            player_team_token: team_token,
        }),
    ]);
    frames.extend(peer.wearing.iter().map(item_packets::item_low_detail));
    frames.push(misc_packets::update_agent_visual_equipment(agent, peer.equipped));
    frames.push(misc_packets::agent_display_cape(agent, 1));
    frames
}

/// The frames that take one player back out of another's world: the player destroyed, then its agent
/// removed, in that order (`ASURA/crates/asura-world/src/instance.rs:466-473`, `farewell`).
pub fn farewell(player_id: u32, agent_id: u32) -> Vec<Vec<u8>> {
    vec![
        character_packets::player_destroy(player_id).1,
        agent_packets::world_remove_agent(agent_id).1,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(player_id: u32, map_id: u32, district: u32) -> PeerView {
        PeerView {
            player_id,
            agent_id: player_id,
            name: format!("player {player_id}"),
            account: [0; 16],
            security: common::common::AccountTypes::Player,
            standing: Standing {
                position: (1.0, 2.0),
                plane: 0,
                direction: (0.0, 1.0),
            },
            equipped: [0u32; 9],
            character: [0; 16],
            appearance: 0x0310_0000,
            profession: 1,
            secondary_profession: 0,
            level: 1,
            wearing: Vec::new(),
            guild: None,
            displayed_rank: 0,
            map_id,
            district,
        }
    }

    /// The order of retail's player 0x14 (`pre-searing-load-3.jsonl` seq 299-312), less its guild and what
    /// it wears.
    #[test]
    fn an_introduction_is_in_retails_order() {
        let order = |view: &PeerView| -> Vec<u16> {
            introduction(view, (9, 2), 288.0, 0xBAAD_F00D)
                .iter()
                .map(|frame| u16::from_le_bytes([frame[0], frame[1]]))
                .collect()
        };
        let mut peer = view(4, 148, 1);
        assert_eq!(
            order(&peer),
            vec![0x0059, 0x00B0, 0x00B1, 0x00A6, 0x009F, 0x003C, 0x00F0, 0x0020, 0x006E, 0x0048]
        );
        peer.displayed_rank = 0x98;
        assert_eq!(order(&peer)[5..7], [0x00F4, 0x003C], "a title goes before the flags (seq 218, 219)");
        let frames = introduction(&peer, (9, 2), 288.0, 0xBAAD_F00D);
        assert_eq!(frames[1], vec![0xB0, 0, 9, 0, 2], "the leader and how many");
        assert_eq!(frames[2], vec![0xB1, 0, 4, 0, 9, 0], "the player and its leader");
    }

    #[test]
    fn a_farewell_is_the_player_then_its_agent() {
        let frames = farewell(4, 4);
        let headers: Vec<u16> = frames
            .iter()
            .map(|frame| u16::from_le_bytes([frame[0], frame[1]]))
            .collect();
        assert_eq!(headers, vec![0x005A, 0x0021]);
    }
}
