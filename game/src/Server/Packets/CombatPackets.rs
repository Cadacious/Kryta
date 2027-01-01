//! The combat message family: a body's attack - its speed, its swings, the damage they deal - and what
//! a body that is attacked is told to turn into: dead, alive again, healed.
//!
//! Reference: `src/server/game/Server/Packets/CombatPackets.{h,cpp}` (`SMSG_ATTACKSTART`,
//! `SMSG_ATTACKSTOP`, `SMSG_ATTACKERSTATEUPDATE`), with this game's messages; a family of its own, as
//! one file per family is this tree's rule (`AGENTS.md`).
//!
//! Every layout is the game table's row (`game/src/Server/Protocol/Tables.rs`) and every use is a retail
//! recording of 2026-12-02 on the Isle of the Nameless (`recordings/client/feature/isle/
//! practice-target.jsonl`, `armour-suits.jsonl`, `master-of-damage.jsonl`, read in
//! `docs/evidence/recordings-2026-12-02/isle-attacks-and-skill.md`). The recordings are the struct
//! layer, where every field is widened to four bytes; the wire writes the table's field types.
//!
//! The general notice is one message in four shapes (`docs/port/28-skill-system.md`, "The general
//! notice"): `0x009F [kind, agent, int]` and `0x00A2 [kind, agent, float]` are built in
//! `AgentPackets.rs`; the two shapes that name a second agent are here. Which agent comes first is read
//! per kind (`docs/evidence/isle-of-the-nameless/rurik.md`, section 3: "for 0x00A0 value 4, slot 1 is
//! the attacker"; "The first slot of 0x00A3 is the target").

/// `0x0035` (14 bytes; `Tables.rs:263`): `[agent, base, modifier]`, the attack's two speeds as floats.
pub const AGENT_UPDATE_ATTACK_SPEED: u16 = 0x0035;
/// `GAME_SMSG_AGENT_PROPERTY_UPDATE_INT_TARGET` (`0x00A0`, 18 bytes; `Tables.rs:370`).
pub const AGENT_PROPERTY_UPDATE_INT_TARGET: u16 = 0x00A0;
/// `GAME_SMSG_AGENT_PROPERTY_UPDATE_FLOAT_TARGET` (`0x00A3`, 18 bytes; `Tables.rs:373`).
pub const AGENT_PROPERTY_UPDATE_FLOAT_TARGET: u16 = 0x00A3;
/// `0x00CF` (10 bytes; `Tables.rs:417`): `[agent, adrenaline gained]`.
pub const AGENT_ADRENALINE_GAINED: u16 = 0x00CF;
/// `GAME_SMSG_AGENT_PROJECTILE_LAUNCHED` (`0x00A4`, 29 bytes).
pub const AGENT_PROJECTILE_LAUNCHED: u16 = 0x00A4;
/// `0x00A7` (14 bytes): a projectile arrives - the shooter, its handle, the damage type.
pub const AGENT_PROJECTILE_ARRIVED: u16 = 0x00A7;
/// `GAME_SMSG_AGENT_UPDATE_DESTINATION` (`0x002A`, 22 bytes): walk to an agent.
pub const AGENT_UPDATE_DESTINATION: u16 = 0x002A;

/// `0x00A0` kind 4 `[4, attacker, target, 0]`: a swing begins (`practice-target.jsonl` seq 130, 149).
pub const NOTICE_SWING: u32 = 4;
/// `0x009F` kind 8 `[8, agent, 1]` when an attack starts, `[8, agent, 0]` when it ends
/// (`practice-target.jsonl` seq 131 and 315). No source names its meaning
/// (`isle-attacks-and-skill.md`, open question 9).
pub const PROPERTY_ACTING: u32 = 8;
/// `0x009F` kind 1 `[1, agent, 0]`: a swing has landed, sent before its damage (`practice-target.jsonl`
/// seq 140).
pub const PROPERTY_SWING_LANDED: u32 = 1;
/// `0x009F` kind 3 `[3, agent, 0]`: a swing cut off before it landed (`armour-suits.jsonl` seq 257,
/// `own-skill.jsonl` seq 20).
pub const PROPERTY_SWING_CUT: u32 = 3;
/// `0x00A3` kind 16: damage, a fraction of the taker's maximum Health (`practice-target.jsonl` seq 143;
/// `rurik.md`: "16 and 17 debit health").
pub const NOTICE_DAMAGE: u32 = 16;
/// `0x00A3` kind 17: a critical hit's damage (`practice-target.jsonl` seq 181; `rurik.md`: "17 is a
/// critical hit").
pub const NOTICE_CRITICAL: u32 = 17;
/// `0x00A2` kind 55: Health given, a fraction of the maximum - `1.0` at an NPC's return
/// (`practice-target.jsonl` seq 555) and at the Master of Damage's heal (`master-of-damage.jsonl` seq
/// 220).
pub const PROPERTY_HEALTH_GIVEN: u32 = 55;
/// `0x0026` flags of a dead NPC (`practice-target.jsonl` seq 313; `rurik.md`: "an NPC is 8 dead and 9
/// alive").
pub const FLAGS_DEAD_NPC: u8 = 8;
/// `0x0026` flags of a living NPC again (`practice-target.jsonl` seq 557).
pub const FLAGS_LIVING_NPC: u8 = 9;

/// A frame: the `u16` header and then the body.
fn frame(header: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + body.len());
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// `0x0035`: an agent's attack speed - the weapon's base duration in seconds and the modifier on it
/// (`practice-target.jsonl` seq 129: `[25, 1.33, 0.67]`; `armour-suits.jsonl` seq 68: `[25, 1.33,
/// 1.0]`). Rurik reads it as `AvChar::SetAttackSpeed` (`rurik.md`, section 2).
pub fn agent_update_attack_speed(agent: u32, base: f32, modifier: f32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&agent.to_le_bytes());
    body.extend_from_slice(&base.to_le_bytes());
    body.extend_from_slice(&modifier.to_le_bytes());
    frame(AGENT_UPDATE_ATTACK_SPEED, &body)
}

/// `0x00A0`: an int notice naming two agents - `[kind, first, second, value]`.
pub fn property_update_int_target(kind: u32, first: u32, second: u32, value: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&kind.to_le_bytes());
    body.extend_from_slice(&first.to_le_bytes());
    body.extend_from_slice(&second.to_le_bytes());
    body.extend_from_slice(&value.to_le_bytes());
    frame(AGENT_PROPERTY_UPDATE_INT_TARGET, &body)
}

/// `0x00A3`: a float notice naming two agents - `[kind, first, second, value]`.
pub fn property_update_float_target(kind: u32, first: u32, second: u32, value: f32) -> Vec<u8> {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&kind.to_le_bytes());
    body.extend_from_slice(&first.to_le_bytes());
    body.extend_from_slice(&second.to_le_bytes());
    body.extend_from_slice(&value.to_le_bytes());
    frame(AGENT_PROPERTY_UPDATE_FLOAT_TARGET, &body)
}

/// `0x00A0 [4, attacker, target, 0]`: a swing begins.
pub fn swing_begins(attacker: u32, target: u32) -> Vec<u8> {
    property_update_int_target(NOTICE_SWING, attacker, target, 0)
}

/// `0x00A3 [16 or 17, taker, dealer, -points / maximum]`: damage as a fraction of the taker's maximum
/// Health, the whole points first (`docs/game-rules.md` E181, `research/Rurik/toolkit/authsrv/
/// authsrv.py:1738-1774`: "whole points first", overkill sent raw). `practice-target.jsonl` seq 143:
/// 32 points of 480 is `-0.0666667`.
pub fn damage(taker: u32, dealer: u32, points: u32, max_health: u32, critical: bool) -> Vec<u8> {
    let kind = if critical {
        NOTICE_CRITICAL
    } else {
        NOTICE_DAMAGE
    };
    let fraction = -(points as f32) / max_health.max(1) as f32;
    property_update_float_target(kind, taker, dealer, fraction)
}

/// `0x00CF`: `[agent, adrenaline]`, the adrenaline a landed swing gives (`practice-target.jsonl` seq
/// 141: `[25, 25]`; the trio's reading is Rurik's, `Tables.rs:417`).
pub fn adrenaline_gained(agent: u32, amount: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&agent.to_le_bytes());
    body.extend_from_slice(&amount.to_le_bytes());
    frame(AGENT_ADRENALINE_GAINED, &body)
}

/// `0x00A4`: a projectile leaves - who shoots, the point it flies to, its plane, the seconds it flies,
/// what the client draws, the shooter's number for it, and 1 for an arrow or a spear
/// (`recordings/client/feature/isle/master-of-hexes-death.jsonl` seq 109-150;
/// `arrive-and-tour.jsonl` seq 6650-6704; Rurik `authsrv.py:15950-16010`).
pub fn projectile_launched(shooter: u32, to: (f32, f32), plane: u16, flight: f32, shot: (u32, u8), handle: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(27);
    body.extend_from_slice(&shooter.to_le_bytes());
    body.extend_from_slice(&to.0.to_le_bytes());
    body.extend_from_slice(&to.1.to_le_bytes());
    body.extend_from_slice(&plane.to_le_bytes());
    body.extend_from_slice(&flight.to_le_bytes());
    body.extend_from_slice(&shot.0.to_le_bytes());
    body.extend_from_slice(&handle.to_le_bytes());
    body.push(shot.1);
    frame(AGENT_PROJECTILE_LAUNCHED, &body)
}

/// `0x00A7`: the projectile arrives (same recordings).
pub fn projectile_arrived(shooter: u32, handle: u32, damage_type: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&shooter.to_le_bytes());
    body.extend_from_slice(&handle.to_le_bytes());
    body.extend_from_slice(&damage_type.to_le_bytes());
    frame(AGENT_PROJECTILE_ARRIVED, &body)
}

/// `0x002A`: an agent walks to another one: who, where, the plane there, the plane it starts on, and
/// the one it walks to.
pub fn walk_to_agent(agent: u32, to: (f32, f32), plane: u16, from_plane: u16, target: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&agent.to_le_bytes());
    body.extend_from_slice(&to.0.to_le_bytes());
    body.extend_from_slice(&to.1.to_le_bytes());
    body.extend_from_slice(&plane.to_le_bytes());
    body.extend_from_slice(&from_plane.to_le_bytes());
    body.extend_from_slice(&target.to_le_bytes());
    frame(AGENT_UPDATE_DESTINATION, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wire is the table's row: every field a dword, so `0x0035` is 14 bytes, `0x00A0` and `0x00A3`
    /// 18, `0x00CF` and `0x002F` 10.
    #[test]
    fn the_combat_messages_are_the_table_sizes() {
        assert_eq!(agent_update_attack_speed(25, 1.33, 1.0).len(), 14);
        assert_eq!(swing_begins(25, 29).len(), 18);
        assert_eq!(damage(29, 25, 32, 480, false).len(), 18);
        assert_eq!(adrenaline_gained(25, 25).len(), 10);
        assert_eq!(projectile_launched(25, (1.0, 2.0), 0, 0.5, (143, 1), 1).len(), 29);
        assert_eq!(projectile_arrived(25, 1, 1).len(), 14);
        assert_eq!(walk_to_agent(25, (1.0, 2.0), 0, 0, 29).len(), 22);
    }
}
