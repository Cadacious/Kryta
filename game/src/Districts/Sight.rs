//! **TEMPORARY - a proof of work, not a design.** It shows the isle's NPCs on a client and settles
//! nothing: how and when a client is told of a map's own agents is not decided, and no range is used
//! (`docs/port/34-world-simulation.md`, "A temporary demonstration"). The frames are copied from
//! `fea20919` (`Sight.rs` there, `create_frames`); every agent of the population is created at the
//! load and stands still.
//!
//! Every message and its order is retail's isle (`recordings/client/feature/isle/arrive-and-tour.jsonl`,
//! read in `docs/evidence/recordings-2026-12-02/isle-arrival-dialogue-gadgets.md` A.3-A.5):
//!
//! ```text
//! living      [0x0056 [0x0057]] [0x009B] [0x009F 36] 0x00F0 0x0020 [0x0161 [0x015A]]... 0x006D [properties]
//! gadget      [0x0107 | 0x0108] 0x0020 0x0115
//! map object  0x0020 0x0111 0x010E [0x010F]
//! ground item [0x0161] 0x0020
//! ```
//!
//! A definition, a gadget model and an item are told once per connection (A.4).

use std::collections::{BTreeMap, BTreeSet};

use crate::agents::Agent;
use crate::combat::damage::{Armor, Weapon};
use crate::combat::fighter::Home;
use crate::globals::object_mgr::BodyRules;
use crate::maps::population::{GadgetDeclaration, HeldItem, Kind, LoadPhase, Population, Property};
use crate::server::packets::{agent_packets, combat_packets, item_packets, npc_packets};

/// What one load has told a connection so far: each definition, gadget model and item once.
#[derive(Debug, Clone, Default, PartialEq)]
struct Known {
    definitions: BTreeSet<u32>,
    gadget_models: BTreeSet<u32>,
    items: BTreeSet<u32>,
}

/// One agent of the map's population, put in a copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Spawned {
    /// The agent id the copy gave it.
    pub agent_id: u32,
    /// Its entry in the population.
    pub entry: usize,
    /// The ids its items are told by, in the entry's order.
    pub item_ids: Vec<u32>,
}

/// How many item ids each agent's slot holds (`research/Kryta-aeratemark/game/src/Agents/NpcContent.rs:37`,
/// `HELD_ITEMS`).
const HELD_ITEMS: usize = 4;

/// The first item id a held item may take, above the ids a character's own items are given
/// (`research/Kryta-aeratemark/game/src/Server/Packets/NpcPackets.rs:41-50`, from ASURA's `burst.rs:31-40`).
const HELD_ITEM_BASE: u32 = 0x1000;

/// The item id one held item is told by: a slot of [`HELD_ITEMS`] ids per agent id.
fn held_item_id(agent_id: u32, index: usize) -> u32 {
    HELD_ITEM_BASE + (agent_id & 0x7FF) * HELD_ITEMS as u32 + index as u32
}

/// Give every entry of a population an agent id from `allocate`, in the file's order - retail's own
/// creation order - with the ids its items are told by.
pub fn spawn_all(population: &Population, mut allocate: impl FnMut() -> u32) -> Vec<Spawned> {
    population
        .agents
        .iter()
        .enumerate()
        .map(|(entry, agent)| {
            let agent_id = allocate();
            let item_ids = match &agent.kind {
                Kind::Living { items, .. } => {
                    (0..items.len()).map(|slot| held_item_id(agent_id, slot)).collect()
                }
                Kind::GroundItem { .. } => vec![held_item_id(agent_id, 0)],
                _ => Vec::new(),
            };
            Spawned {
                agent_id,
                entry,
                item_ids,
            }
        })
        .collect()
}

/// The body of a living agent, or `None` for a gadget, an object or an item: its numbers for its level
/// from the flavor's rules, with what its definition states on itself in their place, and what it holds.
pub fn body_of(population: &Population, spawned: &Spawned, rules: &BodyRules) -> Option<Agent> {
    let entry = &population.agents[spawned.entry];
    let Kind::Living { definition, level, speed, team, items, weapons, .. } = &entry.kind else {
        return None;
    };
    let stated = population.definition(*definition)?;
    let mut body = Agent::new(spawned.agent_id, entry.position, entry.plane, entry.direction, *speed);
    let level = level.unwrap_or(u32::from(stated.level));
    body.init_for_level(level, rules);
    if let Some(health) = stated.health.and_then(|health| u32::try_from(health).ok()) {
        body.unit.set_max_health(health);
        body.unit.set_health(health);
    }
    if let Some(energy) = stated.energy {
        body.unit.set_max_energy(energy);
        body.unit.set_energy(energy);
    }
    // Its creation is what tells them.
    body.unit.take_changes();
    let here = body.here();
    let fighter = &mut body.combat;
    fighter.team = *team;
    fighter.profession = stated.profession;
    fighter.weapon = weapons[0]
        .and_then(|hand| items.get(hand))
        .and_then(|held| Weapon::of(held.item.item_type, &held.item.modifiers, &rules.combat));
    if let (Some(weapon), Some(damage)) = (fighter.weapon.as_mut(), stated.damage) {
        weapon.damage = Some(damage);
    }
    fighter.armor = match stated.armor {
        Some(armor) => Armor::stated(armor),
        None => Armor::of_level(level, stated.profession, &rules.combat),
    };
    fighter.respawn_after = stated.respawn_after_ms.map(u64::from);
    fighter.home = Home { at: here, facing: entry.direction };
    Some(body)
}

/// Every agent of the copy, created on one loading connection, split as a load sends them: the ones
/// before the player's own `0x0059`, and the ones after the load's `0x018E` (A.3: seq 1088-1116 and
/// 1155-1375).
///
/// A living agent is created where its body stands and as it is: its status word, whether it is dead,
/// its marks and its health.
pub fn load_frames(
    population: &Population,
    spawned: &[Spawned],
    bodies: &BTreeMap<u32, Agent>,
    rules: &BodyRules,
) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut known = Known::default();
    let mut before = Vec::new();
    let mut after = Vec::new();
    for one in spawned {
        let body = bodies.get(&one.agent_id);
        let mut frames = create_frames(population, one, body, &mut known);
        frames.extend(body.map(|body| body.present_state(rules)).unwrap_or_default());
        match population.agents[one.entry].load_phase {
            LoadPhase::BeforePlayer => before.extend(frames),
            LoadPhase::AfterLoadFinish => after.extend(frames),
        }
    }
    (before, after)
}

/// An item's `0x0161`, and its `0x015A` when it was made for a profession.
fn item_frames(item: &HeldItem, id: u32) -> Vec<Vec<u8>> {
    let mut frames = vec![item_packets::create_named_item(&item_packets::NamedItem {
        id,
        ..item.item.clone()
    })];
    if let Some(profession) = item.profession {
        frames.push(item_packets::item_set_profession(id, profession));
    }
    frames
}

/// The messages that create one of the copy's agents on a connection, where its entry stands.
fn create_frames(
    population: &Population,
    spawned: &Spawned,
    body: Option<&Agent>,
    known: &mut Known,
) -> Vec<Vec<u8>> {
    let entry = &population.agents[spawned.entry];
    let agent_id = spawned.agent_id;
    let mut frames = Vec::new();
    let create = agent_packets::CreateAgent {
        agent_id,
        model_id: 0,
        agent_type: agent_packets::AGENT_TYPE_LIVING,
        position: body.map_or(entry.position, |body| body.position),
        plane: body.map_or(entry.plane, |body| body.plane),
        direction: body.map_or(entry.direction, |body| body.facing),
        speed_base: 0.0,
        player_team_token: 0,
    };
    match &entry.kind {
        Kind::Living {
            definition,
            name,
            level,
            speed,
            team,
            items,
            weapons,
            properties,
        } => {
            if known.definitions.insert(*definition)
                && let Some(stated) = population.definition(*definition)
            {
                frames.push(npc_packets::npc_update_properties(&npc_packets::NpcProperties {
                    definition: stated.id,
                    model_file: stated.model_file,
                    h000a: stated.h000a,
                    visual: stated.visual,
                    h0012: stated.h0012,
                    flags: stated.flags,
                    profession: stated.profession,
                    level: stated.level,
                    name: &stated.name,
                }));
                if !stated.model_files.is_empty() {
                    frames.push(npc_packets::npc_update_model(stated.id, &stated.model_files));
                }
            }
            if let Some(name) = name {
                frames.push(npc_packets::agent_update_npc_name(agent_id, name));
            }
            if let Some(level) = level {
                frames.push(agent_packets::agent_property_update_int(
                    agent_packets::AGENT_PROPERTY_PUBLIC_LEVEL,
                    agent_id,
                    *level,
                ));
            }
            // Every map NPC of the isle starts with no effect bit (A.4: `0x00F0 [agent, 0]` in all 99
            // first creates of the map's own bodies); one with effects on it is created with its word.
            let word = body.map_or(0, Agent::status_word);
            frames.push(agent_packets::agent_initial_effects(agent_id, word));
            frames.push(npc_packets::world_create_map_agent(
                &agent_packets::CreateAgent {
                    model_id: npc_packets::CHAR_CLASS_NPC_BASE | definition,
                    speed_base: *speed,
                    player_team_token: *team,
                    ..create
                },
                if body.is_some_and(|body| body.combat.is_dead()) {
                    combat_packets::FLAGS_DEAD_NPC
                } else {
                    npc_packets::H000B_NPC
                },
                npc_packets::H0027_LIVING,
            ));
            for (index, item) in items.iter().enumerate() {
                let id = spawned.item_ids[index];
                if known.items.insert(id) {
                    frames.extend(item_frames(item, id));
                }
            }
            let hand = |hand: Option<usize>| hand.map_or(0, |index| spawned.item_ids[index]);
            frames.push(npc_packets::npc_update_weapons(
                agent_id,
                hand(weapons[0]),
                hand(weapons[1]),
            ));
            for property in properties {
                frames.push(match *property {
                    Property::Int { id, value } => {
                        agent_packets::agent_property_update_int(id, agent_id, value)
                    }
                    Property::Float { id, value } => {
                        agent_packets::agent_property_update_float(id, agent_id, value)
                    }
                });
            }
        }
        Kind::Gadget {
            model,
            h0027,
            flags,
        } => {
            if known.gadget_models.insert(*model)
                && let Some(declared) = population.gadget_model(*model)
            {
                frames.push(match &declared.declaration {
                    GadgetDeclaration::Full {
                        dword1,
                        dword2,
                        byte,
                        name,
                    } => npc_packets::gadget_declare(*model, *dword1, *dword2, *byte, name),
                    GadgetDeclaration::ModelOnly => npc_packets::gadget_declare_model(*model),
                });
            }
            frames.push(npc_packets::world_create_map_agent(
                &agent_packets::CreateAgent {
                    model_id: *model,
                    agent_type: npc_packets::AGENT_TYPE_GADGET,
                    ..create
                },
                npc_packets::H000B_GADGET,
                h0027.to_bits(),
            ));
            frames.push(npc_packets::gadget_set_flags(agent_id, *flags));
        }
        Kind::MapObject {
            model,
            object,
            state_0x0111,
            state_0x010e,
            state_0x010f,
        } => {
            frames.push(npc_packets::world_create_map_agent(
                &agent_packets::CreateAgent {
                    model_id: *model,
                    agent_type: npc_packets::AGENT_TYPE_MAP_OBJECT,
                    ..create
                },
                npc_packets::H000B_OBJECT,
                npc_packets::H0027_OBJECT,
            ));
            frames.push(npc_packets::manipulate_map_object2(
                *object,
                state_0x0111.0,
                state_0x0111.1,
            ));
            frames.push(npc_packets::manipulate_map_object(
                *object,
                state_0x010e.0,
                state_0x010e.1,
            ));
            if let Some(value) = state_0x010f {
                frames.push(npc_packets::map_object_0x010f(*object, *value));
            }
        }
        Kind::GroundItem { item } => {
            let id = spawned.item_ids[0];
            if known.items.insert(id) {
                frames.extend(item_frames(item, id));
            }
            frames.push(npc_packets::world_create_map_agent(
                &agent_packets::CreateAgent {
                    model_id: id,
                    agent_type: npc_packets::AGENT_TYPE_ITEM,
                    ..create
                },
                npc_packets::H000B_OBJECT,
                npc_packets::H0027_OBJECT,
            ));
        }
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isle() -> Population {
        let text = std::fs::read_to_string("../config/flavors/Vanilla/World/maps/unplaced/280/agents.json")
            .expect("the isle's population file");
        Population::from_json(&text, 280).expect("the isle's population reads")
    }

    /// Every agent of the isle is created once at the load, each definition told once, and the map
    /// objects and gadgets the file places before the player come before it.
    #[test]
    fn the_isle_is_created_whole_at_the_load() {
        let isle = isle();
        let mut next = 0;
        let spawned = spawn_all(&isle, || {
            next += 1;
            next
        });
        assert_eq!(spawned.len(), isle.agents.len());
        let rules = BodyRules::load("../config/flavors/Vanilla/World").expect("the rules read");
        let bodies: BTreeMap<u32, Agent> = spawned
            .iter()
            .filter_map(|one| Some((one.agent_id, body_of(&isle, one, &rules)?)))
            .collect();
        let (before, after) = load_frames(&isle, &spawned, &bodies, &rules);
        let creates = before.iter().chain(&after).filter(|frame| frame[..2] == [0x20, 0x00]).count();
        assert_eq!(creates, isle.agents.len(), "one 0x0020 per agent");
        let definitions = before.iter().chain(&after).filter(|frame| frame[..2] == [0x56, 0x00]).count();
        assert_eq!(definitions, isle.definitions.len(), "each definition once");
        assert!(before.iter().any(|frame| frame[..2] == [0x20, 0x00]), "something before the player");
    }
}
