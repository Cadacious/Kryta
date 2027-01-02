//! One running copy of a map: the players inside it, their bodies, and its own clock.
//!
//! The reference's `Map` (`src/server/game/Maps/Map.h`): a map owns the players in it
//! (`Map::AddPlayerToMap`, `Map::RemovePlayerFromMap`, `Maps/Map.cpp`) and is advanced by the time
//! the world hands it (`Map::Update(const uint32 t_diff)`), from the world's own update
//! (`MapMgr::Update`, `Maps/MapMgr.cpp:251`). Guild Wars instances every map, so a copy here is one
//! outpost district or one party's explorable (R3, R4), opened and disposed by `Districts`.
//!
//! The copy holds every body in it, by agent id - the players' and everyone else's - as the reference's
//! map holds its units in its grid (`Map::AddToMap`, `Map.cpp`). A player's body enters with the player
//! and leaves with it (`Map::AddPlayerToMap`, `Map.cpp:258-285`; `Map::RemovePlayerFromMap`,
//! `Map.cpp:719-737`): before it enters, the body is its session's, as a `Player` is its session's
//! between `HandlePlayerLogin` and `AddPlayerToMap`.
//!
//! One step of the copy advances every body the same way, whoever it is: its effects, its
//! regeneration, its skills, its attacks, its death and its return, and then the behaviours that drive
//! the bodies no player does (`Map::Update`, `Unit::Update`). Only a player's walk is not here: its
//! client's ticks advance it (`WorldSession::run_clock`).
//!
//! The players and their messages are what the world-wide registry held before
//! (`ASURA/crates/asura-world/src/instance.rs:249-276`: `others`, `standing`, `broadcast`), now held by
//! the copy they are in, so a copy only ever reaches its own players. Frames travel **plaintext**: every
//! session scrambles what it writes with its own cipher.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use super::peers::{PeerView, Standing};
use crate::agents::Agent;
use crate::behaviour::{Happening, UnitAi};
use crate::combat::Laws;
use crate::globals::object_mgr::BodyRules;
use crate::parties::{self, Here, Plan};
use crate::server::packets::{agent_packets, death_packets, party_packets};
use crate::server::world_socket::SessionQueues;
use crate::world::MapEntry;

/// One player inside the copy: the view others are told, which names its body, and its session's
/// outgoing queue.
struct Member {
    view: PeerView,
    outbox: Arc<SessionQueues>,
}

impl Member {
    /// The view states where the body stands.
    fn stand(&mut self, body: Option<&Agent>) {
        if let Some(body) = body {
            self.view.standing = Standing {
                position: body.position,
                plane: body.plane,
                direction: body.facing,
            };
        }
    }
}

/// A travel a player's own session starts for it, on its next update: each connection writes its own
/// hand-off and is sent its own redirect.
#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    /// The countdown of this leader's party has ended: the party goes there.
    Lead(MapEntry),
    /// The party this player is in goes: to this map, where the one who started it arrives, and to the
    /// copy that expects it.
    Follow {
        /// The map.
        destination: MapEntry,
        /// The point a doorway leads to, when it was one.
        landing: Option<(f32, f32)>,
        /// The district that expects the party.
        district: u32,
    },
}

/// A running copy of a map.
pub struct RunningCopy {
    map_id: u32,
    district: u32,
    members: BTreeMap<u32, Member>,
    /// Every body in the copy, by agent id.
    pub(crate) bodies: BTreeMap<u32, Agent>,
    /// The projectiles in the air (`Combat/Fight.rs`).
    pub(crate) shots: Vec<crate::combat::fight::FlyingShot>,
    /// The maximum healths the clients were told of other bodies: player id, agent id.
    told_max_health: BTreeSet<(u32, u32)>,
    /// What drives the bodies no player does, by agent id (`Behaviour/UnitAI.rs`).
    pub(crate) behaviours: BTreeMap<u32, Box<dyn UnitAi>>,
    /// What happened to the bodies since their behaviours last heard.
    pub(crate) happenings: Vec<(u32, Happening)>,
    /// How long this copy has run: the sum of every step the world handed it.
    elapsed: Duration,
    /// The last player number this copy handed out.
    last_player: u32,
    /// The last agent id this copy handed out.
    last_agent: u32,
    /// The parties here (`Parties/mod.rs`).
    pub(crate) parties: parties::Table,
    /// The player numbers kept for a party on its way here, by character.
    kept_numbers: BTreeMap<[u8; 16], u32>,
    /// The travels the players' sessions are to start, by player.
    orders: BTreeMap<u32, Order>,
    /// The numbers this copy's messages name guilds by.
    guild_ids: crate::guilds::LocalIds,
    /// TEMPORARY - the map's population and the agents it was given here, a proof of work
    /// (`docs/port/34-world-simulation.md`, "A temporary demonstration").
    population: Option<(Arc<crate::maps::population::Population>, Vec<super::sight::Spawned>)>,
}

impl RunningCopy {
    /// A copy with nobody inside and no time run.
    pub fn new(map_id: u32, district: u32) -> Self {
        Self {
            map_id,
            district,
            members: BTreeMap::new(),
            bodies: BTreeMap::new(),
            shots: Vec::new(),
            told_max_health: BTreeSet::new(),
            behaviours: BTreeMap::new(),
            happenings: Vec::new(),
            elapsed: Duration::ZERO,
            last_player: 0,
            last_agent: 0,
            parties: parties::Table::default(),
            kept_numbers: BTreeMap::new(),
            orders: BTreeMap::new(),
            guild_ids: crate::guilds::LocalIds::default(),
            population: None,
        }
    }

    /// TEMPORARY - put the map's population in the copy, each agent with the next agent id, and a body for
    /// each that is alive (`docs/port/34-world-simulation.md`, "A temporary demonstration").
    pub fn populate(&mut self, population: Arc<crate::maps::population::Population>, rules: &BodyRules) {
        let spawned = super::sight::spawn_all(&population, || self.allocate_agent());
        for one in &spawned {
            if let Some(body) = super::sight::body_of(&population, one, rules) {
                self.bodies.insert(one.agent_id, body);
            }
        }
        self.population = Some((population, spawned));
    }

    /// TEMPORARY - every agent of the population as it is now, as a load creates them: the frames before
    /// the player's own `0x0059` and the ones after the load's `0x018E` (`Sight.rs`).
    pub fn population_load_frames(&self, rules: &BodyRules) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        match self.population.as_ref() {
            Some((population, spawned)) => super::sight::load_frames(population, spawned, &self.bodies, rules),
            None => (Vec::new(), Vec::new()),
        }
    }

    /// What a client is told of a player's body it was just introduced to, beyond the introduction: the
    /// status word, whether it is dead, and how its health stands. Nothing for a body with nothing on it.
    pub fn present_state(&self, agent_id: u32, rules: &BodyRules) -> Vec<Vec<u8>> {
        let Some(body) = self.bodies.get(&agent_id) else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        if body.status_word() != 0 {
            frames.push(agent_packets::agent_update_effects(agent_id, body.status_word()).1);
        }
        frames.extend(body.present_state(rules));
        if body.combat.is_dead() {
            frames.push(death_packets::agent_update_flags(agent_id, death_packets::FLAGS_DEAD_PLAYER));
        }
        frames
    }

    /// The next player number in this copy, counted from 1.
    ///
    /// Every id is the copy's own: AzerothCore's map keeps one generator per kind of object
    /// (`Map::GenerateLowGuid`, `_guidGenerators`, `Maps/Map.h:530`, `:691-698`), and the client keeps
    /// its lists per instance - the agent array is a slot per agent id, the world context's player
    /// array a slot per player number (`Py4GW_Stealth/py4gw/context/agent_array.py`,
    /// `AgentArrayStruct`; `world_context.py`, `PlayerStruct`). Retail's numbers are per instance:
    /// player 1 on one map and 3 on the next, agents `0x1F` and `0x5C`
    /// (`recordings/client/feature/vitals/retail-map-change.jsonl` seq 953, 938; 2267, 2252).
    pub fn allocate_player(&mut self) -> u32 {
        self.last_player += 1;
        self.last_player
    }

    /// The player number of a character that is loading: the one kept for it when its party was expected
    /// here ([`RunningCopy::expect`]), or the next.
    pub fn number_of(&mut self, character: [u8; 16]) -> u32 {
        self.kept_numbers.remove(&character).unwrap_or_else(|| self.allocate_player())
    }

    /// A party is on its way, its leader first: each member is given its player number, and the party is
    /// kept for them until `hold` has passed.
    pub fn expect(&mut self, characters: &[[u8; 16]], hold: Duration) {
        let members: Vec<u32> = characters
            .iter()
            .map(|character| {
                let number = self.allocate_player();
                self.kept_numbers.insert(*character, number);
                number
            })
            .collect();
        self.parties.expect(&members, self.due_in(hold));
    }

    /// The next agent id in this copy, counted from 1, apart from the player numbers
    /// (`allocate_player`).
    pub fn allocate_agent(&mut self) -> u32 {
        self.last_agent += 1;
        self.last_agent
    }

    /// Which map this is a copy of.
    pub fn map_id(&self) -> u32 {
        self.map_id
    }

    /// Which district of the map it is.
    pub fn district(&self) -> u32 {
        self.district
    }

    /// One step of the copy by the time the world hands it (`Map::Update`): every body advances by it,
    /// then whoever can see a change is told.
    pub fn step(&mut self, diff: Duration, laws: &Laws<'_>) {
        self.elapsed += diff;
        for agent_id in self.agent_ids() {
            self.update_body(agent_id, diff, laws);
        }
        self.step_deaths(laws);
        self.step_parties();
        self.step_shots(laws);
        for agent_id in self.agent_ids() {
            self.step_using(agent_id, laws);
            self.step_attack(agent_id, laws);
        }
        self.run_behaviours(diff, laws);
        for agent_id in self.agent_ids() {
            self.tell_changes(agent_id, laws.rules);
        }
    }

    /// What is due for the parties: a resigned member dies and a party all of whose members resigned is
    /// defeated, a countdown ends, and a place kept too long is given up.
    fn step_parties(&mut self) {
        let now = self.now();
        for (player_id, defeated) in self.parties.due_resignations(now) {
            if let Some(agent_id) = self.members.get(&player_id).map(|member| member.view.agent_id) {
                self.die_resigned(agent_id);
            }
            for member in defeated {
                self.tell_player(member, &[party_packets::party_defeated()]);
            }
        }
        for (leader, destination) in self.parties.ended_countdowns(now) {
            self.order(leader, Order::Lead(destination));
        }
        // Nothing but a party changing asks what the map allows, so an expiry states no size.
        let here = Here { me: 0, in_outpost: false, max_size: None, everyone: self.player_ids() };
        let plan = self.parties.expire(&here, now);
        self.deliver(&plan);
    }

    /// `/resign` of the player whose body this is: it dies after `delay`. False when it has resigned
    /// already, or is no player's.
    pub fn resign(&mut self, agent_id: u32, delay: Duration) -> bool {
        let due = self.due_in(delay);
        match self.player_of(agent_id) {
            Some(player_id) => self.parties.resign(player_id, due),
            None => false,
        }
    }

    /// A time from now, on the copy's clock.
    pub fn due_in(&self, after: Duration) -> u64 {
        self.now() + u64::try_from(after.as_millis()).unwrap_or(u64::MAX / 2)
    }

    /// Ask a player's session to start a travel.
    pub(crate) fn order(&mut self, player_id: u32, order: Order) {
        self.orders.insert(player_id, order);
    }

    /// The travel a player's session is to start, once.
    pub(crate) fn take_order(&mut self, player_id: u32) -> Option<Order> {
        self.orders.remove(&player_id)
    }

    /// Push each player the frames a party's change tells it, in the order they were made.
    pub(crate) fn deliver(&self, plan: &Plan) {
        for (player_id, frames) in plan {
            self.tell_player(*player_id, frames);
        }
    }

    /// Push frames to one player.
    pub(crate) fn tell_player(&self, player_id: u32, frames: &[Vec<u8>]) {
        if let Some(member) = self.members.get(&player_id).filter(|_| !frames.is_empty()) {
            member.outbox.send(frames);
        }
    }

    /// The player whose body this is.
    fn player_of(&self, agent_id: u32) -> Option<u32> {
        self.members.values().map(|member| &member.view).find(|view| view.agent_id == agent_id).map(|view| view.player_id)
    }

    /// The view of a player inside.
    pub fn view(&self, player_id: u32) -> Option<&PeerView> {
        self.members.get(&player_id).map(|member| &member.view)
    }

    /// A player's guild as this copy names it.
    pub fn badge(&mut self, guild: &crate::guilds::Guild) -> crate::guilds::Badge {
        crate::guilds::Badge { local_id: self.guild_ids.of(guild.id), guild: guild.clone() }
    }

    /// Remember a player's guild for players who enter later.
    pub fn wear_guild(&mut self, player_id: u32, badge: Option<crate::guilds::Badge>) {
        if let Some(member) = self.members.get_mut(&player_id) {
            member.view.guild = badge;
        }
    }

    /// One body's own time (`Unit::Update`): its effects run (`_UpdateSpells`), it regenerates over the
    /// same time (`Player::RegenerateAll`), and a body no player walks goes on walking.
    fn update_body(&mut self, agent_id: u32, diff: Duration, laws: &Laws<'_>) {
        let Some(body) = self.bodies.get_mut(&agent_id).filter(|body| !body.combat.is_dead()) else {
            return;
        };
        body.update_effects(diff);
        body.unit.regenerate_all(diff, laws.rules);
        if body.combat.is_player || body.motion.speed == 0.0 {
            return;
        }
        let ms = u32::try_from(diff.as_millis()).unwrap_or(u32::MAX);
        let mut orders = Vec::new();
        for leg in body.advance(ms, |_, _, _| Vec::new()) {
            if let Some((next, plane)) = leg.order {
                let to = (next.pos.x, next.pos.y);
                orders.push(agent_packets::agent_move_to_point(agent_id, to, next.pos.plane, plane).1);
            }
        }
        if body.motion.speed == 0.0 {
            self.happenings.push((agent_id, Happening::Arrived));
        }
        self.tell_all(&orders);
    }

    /// Tell what changed on a body since it was last told (`Object::BuildValuesUpdate`): its effects,
    /// then its health and energy.
    pub(crate) fn tell_changes(&mut self, agent_id: u32, rules: &BodyRules) {
        let Some(body) = self.bodies.get_mut(&agent_id).filter(|body| !body.combat.is_dead()) else {
            return;
        };
        let (effects, vitals) = (body.take_effect_update(), body.take_vitals_update(rules));
        self.tell_owner(agent_id, &effects.own);
        self.tell_others(agent_id, &effects.others);
        self.tell_owner(agent_id, &vitals.own);
        self.tell_others(agent_id, &vitals.others);
        if vitals.max_health {
            self.told_max_health.retain(|(_, of)| *of != agent_id);
        }
    }

    /// Tell a body's maximum health to every client that has not been told it. Retail tells it with the
    /// first hit a client sees on the body (`practice-target.jsonl` seq 142): a hit is a part of it. The
    /// body's own player knows it from its load.
    pub(crate) fn tell_max_health(&mut self, agent_id: u32) {
        let Some(body) = self.bodies.get(&agent_id) else {
            return;
        };
        let frame = agent_packets::agent_property_update_int(
            agent_packets::AGENT_PROPERTY_HEALTH,
            agent_id,
            body.unit.max_health(),
        );
        for (player_id, member) in &self.members {
            if member.view.agent_id != agent_id && self.told_max_health.insert((*player_id, agent_id)) {
                member.outbox.send(std::slice::from_ref(&frame));
            }
        }
    }

    /// The security level of the player whose body this is; `None` for a body no player has.
    pub fn security_of(&self, agent_id: u32) -> Option<common::common::AccountTypes> {
        let mine = self.members.values().find(|member| member.view.agent_id == agent_id)?;
        Some(mine.view.security)
    }

    /// Every agent id with a body here.
    pub fn agent_ids(&self) -> Vec<u32> {
        self.bodies.keys().copied().collect()
    }

    /// A body, by its agent id.
    pub fn body(&self, agent_id: u32) -> Option<&Agent> {
        self.bodies.get(&agent_id)
    }

    /// Run something against any body (`with_body` names a player's by the player).
    pub fn with_agent<T>(&mut self, agent_id: u32, work: impl FnOnce(&mut Agent) -> T) -> Option<T> {
        let answer = work(self.bodies.get_mut(&agent_id)?);
        let body = self.bodies.get(&agent_id);
        if let Some(member) = self.members.values_mut().find(|member| member.view.agent_id == agent_id) {
            member.stand(body);
        }
        Some(answer)
    }

    /// The living bodies within `radius` of a point.
    pub fn living_near(&self, at: (f32, f32), radius: f32) -> impl Iterator<Item = &Agent> {
        self.bodies.values().filter(move |body| !body.combat.is_dead() && body.distance_to(at) <= radius)
    }

    /// The copy's clock in whole milliseconds, which every swing, skill and recharge runs by.
    pub fn now(&self) -> u64 {
        u64::try_from(self.elapsed.as_millis()).unwrap_or(u64::MAX)
    }

    /// Push frames to the player whose body this is, when it is one's.
    pub(crate) fn tell_owner(&self, agent_id: u32, frames: &[Vec<u8>]) {
        if !frames.is_empty() {
            for member in self.members.values().filter(|member| member.view.agent_id == agent_id) {
                member.outbox.send(frames);
            }
        }
    }

    /// Push frames to everyone but the player whose body this is.
    pub(crate) fn tell_others(&self, agent_id: u32, frames: &[Vec<u8>]) {
        if !frames.is_empty() {
            for member in self.members.values().filter(|member| member.view.agent_id != agent_id) {
                member.outbox.send(frames);
            }
        }
    }

    /// Push frames to everyone inside.
    pub(crate) fn tell_all(&self, frames: &[Vec<u8>]) {
        if !frames.is_empty() {
            for member in self.members.values() {
                member.outbox.send(frames);
            }
        }
    }

    /// How long this copy has run.
    pub fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// A loaded player enters with its body, and is answered with everyone already inside, in player
    /// order, which is who it has to be told about (`ASURA/crates/asura-world/src/instance.rs:257-264`,
    /// `others`).
    pub fn join(
        &mut self,
        view: PeerView,
        outbox: Arc<SessionQueues>,
        body: Option<Agent>,
    ) -> Vec<PeerView> {
        let others = self.others(view.player_id);
        let mut member = Member { view, outbox };
        member.stand(body.as_ref());
        self.bodies.extend(body.map(|body| (member.view.agent_id, body)));
        self.members.insert(member.view.player_id, member);
        others
    }

    /// The ids of the players inside, in player order.
    pub fn player_ids(&self) -> Vec<u32> {
        self.members.keys().copied().collect()
    }

    /// The outgoing queues of the players inside, in player order: whose sessions the copy's update
    /// reaches (`Map::Update`, `Map.cpp:442-456`). A player number is the copy's own, so a session is
    /// found by its queue, never by the number.
    pub fn outboxes(&self) -> Vec<Arc<SessionQueues>> {
        self.members.values().map(|member| Arc::clone(&member.outbox)).collect()
    }

    /// Everyone inside except one player.
    pub fn others(&self, player_id: u32) -> Vec<PeerView> {
        self.members
            .values()
            .filter(|member| member.view.player_id != player_id)
            .map(|member| member.view.clone())
            .collect()
    }

    /// A player leaves with its body, answering its view when it was inside.
    pub fn leave(&mut self, player_id: u32) -> Option<PeerView> {
        let view = self.members.remove(&player_id)?.view;
        self.orders.remove(&player_id);
        self.bodies.remove(&view.agent_id);
        self.told_max_health.retain(|(player, of)| *player != player_id && *of != view.agent_id);
        Some(view)
    }

    /// Run something against a player's body, when the player is inside with one. Where the body stands
    /// afterwards is what a later introduction names, so it is the truth
    /// (`ASURA/crates/asura-world/src/instance.rs:249-255`, `standing`).
    pub fn with_body<T>(&mut self, player_id: u32, work: impl FnOnce(&mut Agent) -> T) -> Option<T> {
        let agent_id = self.members.get(&player_id)?.view.agent_id;
        self.with_agent(agent_id, work)
    }

    /// Remember a new displayed title for players who enter later.
    pub fn set_displayed_rank(&mut self, player_id: u32, rank: u32) {
        if let Some(member) = self.members.get_mut(&player_id) {
            member.view.displayed_rank = rank;
        }
    }

    /// Push frames to everyone inside except one player
    /// (`ASURA/crates/asura-world/src/instance.rs:266-276`, `broadcast`). A closed channel is a session
    /// that has gone is unloaded by the world's next update, so a send to it is not an error here.
    pub fn broadcast(&self, except: u32, frames: &[Vec<u8>]) {
        for member in self.members.values().filter(|member| member.view.player_id != except) {
            member.outbox.send(frames);
        }
    }

    /// How many players are inside.
    pub fn len(&self) -> usize {
        self.members.len()
    }

    /// Whether nobody is inside: such a copy is not stepped.
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(player_id: u32) -> PeerView {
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
            map_id: 148,
            district: 1,
        }
    }

    #[test]
    fn a_join_answers_everyone_already_inside() {
        let mut copy = RunningCopy::new(148, 1);
        let queues = Arc::new(SessionQueues::new());
        assert!(copy.join(view(1), Arc::clone(&queues), None).is_empty(), "the first player has nobody to meet");
        assert_eq!(copy.join(view(3), queues, None), vec![view(1)], "the second meets the first");
        assert_eq!(copy.player_ids(), vec![1, 3]);
        assert_eq!(copy.len(), 2);
    }

    #[test]
    fn every_copy_counts_its_own_players_and_agents_from_one() {
        let mut first = RunningCopy::new(148, 1);
        let mut second = RunningCopy::new(146, 1);
        assert_eq!((first.allocate_player(), first.allocate_agent()), (1, 1));
        assert_eq!((first.allocate_player(), first.allocate_agent()), (2, 2));
        assert_eq!(first.allocate_agent(), 3, "agents are counted apart from players");
        assert_eq!(first.allocate_player(), 3);
        assert_eq!((second.allocate_player(), second.allocate_agent()), (1, 1), "another copy starts again");
    }

    #[test]
    fn a_leave_names_what_left_and_takes_it_out() {
        let mut copy = RunningCopy::new(148, 1);
        copy.join(view(7), Arc::new(SessionQueues::new()), None);
        assert_eq!(copy.leave(7).map(|peer| peer.player_id), Some(7));
        assert!(copy.is_empty());
        assert_eq!(copy.leave(7), None, "leaving twice is not an error, and not a second farewell");
    }

    #[test]
    fn a_broadcast_reaches_the_others_and_never_the_sender() {
        let mut copy = RunningCopy::new(148, 1);
        let first = Arc::new(SessionQueues::new());
        let second = Arc::new(SessionQueues::new());
        copy.join(view(1), Arc::clone(&first), None);
        copy.join(view(2), Arc::clone(&second), None);
        copy.broadcast(1, &[vec![0x3C, 0x00]]);
        assert!(first.take_outgoing().is_empty(), "the sender is not told its own news");
        assert_eq!(second.take_outgoing(), vec![vec![0x3C, 0x00]], "the other player is");
    }

    /// The copy holds the body that entered with the player: work on it goes through the copy, and
    /// where it stands afterwards is what the player is introduced at.
    #[test]
    fn the_copy_holds_the_body_and_introduces_it_where_it_stands() {
        let mut copy = RunningCopy::new(148, 1);
        let body = Agent::new(5, (10.0, 20.0), 0, (1.0, 0.0), 288.0);
        copy.join(view(5), Arc::new(SessionQueues::new()), Some(body));
        assert_eq!(copy.others(0)[0].standing.position, (10.0, 20.0), "it enters where its body stands");
        let moved = copy.with_body(5, |body| {
            body.position = (30.0, 40.0);
            body.agent_id
        });
        assert_eq!(moved, Some(5));
        assert_eq!(copy.others(0)[0].standing.position, (30.0, 40.0), "and is introduced where it is now");
        assert_eq!(copy.with_body(9, |body| body.agent_id), None, "a player not inside has no body here");
    }

    #[test]
    fn a_step_advances_the_copy_s_own_clock() {
        let mut copy = RunningCopy::new(148, 1);
        let (rules, skills, graphs) = Default::default();
        let laws = Laws { rules: &rules, skills: &skills, graphs: &graphs };
        copy.step(Duration::from_millis(100), &laws);
        copy.step(Duration::from_millis(50), &laws);
        assert_eq!(copy.elapsed(), Duration::from_millis(150));
    }

    /// A party is expected with its numbers: whoever arrives first, each has the number its party was
    /// told, and everyone else has one of its own.
    #[test]
    fn a_party_arrives_under_the_numbers_kept_for_it() {
        let mut copy = RunningCopy::new(146, 1);
        assert_eq!(copy.number_of([9; 16]), 1);
        copy.expect(&[[1; 16], [2; 16]], Duration::from_secs(900));
        assert_eq!(copy.number_of([2; 16]), 3);
        assert_eq!(copy.number_of([8; 16]), 4);
        assert_eq!(copy.number_of([1; 16]), 2);
        assert_eq!(copy.parties.enter(3).members, vec![2, 3]);
        assert_eq!(copy.parties.leader_and_size(3), (2, 2));
    }

    /// A resignation runs on the copy's clock: the body dies with the recorded pair, the party is
    /// defeated, and the body does not come back by itself.
    #[test]
    fn a_resigned_player_dies_when_its_time_has_come() {
        let rules = BodyRules::default();
        let skills = crate::skills::Catalog::default();
        let graphs = crate::terrain::PathGraphs::default();
        let laws = Laws { rules: &rules, skills: &skills, graphs: &graphs };
        let mut copy = RunningCopy::new(146, 1);
        let queue = Arc::new(SessionQueues::new());
        let mut body = Agent::new(7, (0.0, 0.0), 0, (1.0, 0.0), 288.0);
        body.combat.is_player = true;
        body.unit.set_max_health(100);
        body.unit.fill(100, 100);
        copy.join(PeerView { agent_id: 7, ..view(1) }, Arc::clone(&queue), Some(body));
        copy.parties.enter(1);
        assert!(copy.resign(7, Duration::from_secs(5)));
        copy.step(Duration::from_millis(4900), &laws);
        assert!(copy.is_alive(7));
        queue.take_outgoing();
        copy.step(Duration::from_millis(200), &laws);
        assert!(!copy.is_alive(7));
        let headers: Vec<u16> = queue.take_outgoing().iter().map(|frame| u16::from_le_bytes([frame[0], frame[1]])).collect();
        assert_eq!(headers[..3], [0x002D, 0x0026, 0x01D9], "{headers:04X?}");
        copy.step(Duration::from_secs(600), &laws);
        assert!(!copy.is_alive(7), "a resigned player waits for its party's return");
    }
}
