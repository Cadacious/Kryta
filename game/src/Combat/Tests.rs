//! Fights in a running copy, by the flavor's own files: what the bodies come to and what the clients
//! are told, in order. The orders are retail's (`Fight.rs`, `Death.rs`, `Skills/Using.rs` name the
//! recordings); what is not a test here is whether a client shows them.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use super::damage::{Armor, Weapon};
use super::fighter::Home;
use super::{Laws, Refusal};
use crate::agents::Agent;
use crate::behaviour::{Happening, UnitAi};
use crate::districts::{PeerView, RunningCopy, Standing};
use crate::globals::object_mgr::BodyRules;
use crate::server::world_socket::SessionQueues;
use crate::skills::Catalog;
use crate::terrain::{PathGraphs, Pos};

const WORLD: &str = "../config/flavors/Vanilla/World";
const PLAYER: u32 = 1;
const FOE: u32 = 2;
const FRIEND: u32 = 3;
const FLARE: u32 = 194;
const TICK: Duration = Duration::from_millis(50);

struct Ground {
    rules: BodyRules,
    skills: Catalog,
    graphs: PathGraphs,
}

fn ground() -> &'static Ground {
    static GROUND: OnceLock<Ground> = OnceLock::new();
    GROUND.get_or_init(|| Ground {
        rules: BodyRules::load(WORLD).expect("the rules read"),
        skills: Catalog::load(&std::path::Path::new(WORLD).join("skills")).expect("the skills read"),
        graphs: PathGraphs::default(),
    })
}

fn laws() -> Laws<'static> {
    let ground = ground();
    Laws { rules: &ground.rules, skills: &ground.skills, graphs: &ground.graphs }
}

fn body(id: u32, x: f32) -> Agent {
    let mut body = Agent::new(id, (x, 0.0), 0, (1.0, 0.0), 288.0);
    body.init_for_level(20, laws().rules);
    body.unit.take_changes();
    body.combat.armor = Armor::stated(60);
    body.combat.home = Home { at: Pos { x, y: 0.0, plane: 0 }, facing: (1.0, 0.0) };
    body
}

fn view(id: u32) -> PeerView {
    PeerView {
        player_id: id,
        agent_id: id,
        name: format!("player {id}"),
        account: [0; 16],
        security: common::common::AccountTypes::Player,
        standing: Standing { position: (0.0, 0.0), plane: 0, direction: (1.0, 0.0) },
        equipped: [0; 9],
        character: [0; 16],
        appearance: 0x0310_0000,
        profession: 1,
        secondary_profession: 0,
        level: 1,
        wearing: Vec::new(),
        guild: None,
        displayed_rank: 0,
        map_id: 280,
        district: 1,
    }
}

/// A copy with a player, a second one watching far away, and a foe `away` from the first.
fn arena(away: f32, item_type: u8) -> (RunningCopy, Arc<SessionQueues>, Arc<SessionQueues>) {
    let mut copy = RunningCopy::new(280, 1);
    let (own, other) = (Arc::new(SessionQueues::new()), Arc::new(SessionQueues::new()));
    for (id, x, queue) in [(PLAYER, 0.0, &own), (FRIEND, 9000.0, &other)] {
        let mut player = body(id, x);
        player.combat.is_player = true;
        player.combat.team = crate::agents::player::PLAYER_TEAM_TOKEN;
        player.combat.weapon = Weapon::of(item_type, &[], &laws().rules.combat);
        if let Some(weapon) = player.combat.weapon.as_mut() {
            weapon.damage = Some((20, 20));
        }
        copy.join(view(id), Arc::clone(queue), Some(player));
    }
    let mut foe = body(FOE, away);
    foe.combat.team = u32::from_be_bytes(*b"mon1");
    foe.combat.respawn_after = Some(30_000);
    copy.bodies.insert(FOE, foe);
    (copy, own, other)
}

fn run(copy: &mut RunningCopy, milliseconds: u64) {
    for _ in 0..milliseconds / 50 {
        copy.step(TICK, &laws());
    }
}

/// The messages in a queue as header and first dword: for the property messages the dword is the kind.
fn told(queue: &SessionQueues) -> Vec<(u16, u32)> {
    let word = |frame: &[u8], at: usize| {
        frame.get(at..at + 4).map_or(0, |four| u32::from_le_bytes([four[0], four[1], four[2], four[3]]))
    };
    queue
        .take_outgoing()
        .iter()
        .map(|frame| {
            let header = u16::from_le_bytes([frame[0], frame[1]]);
            let property = matches!(header, 0x009F | 0x00A0 | 0x00A2 | 0x00A3);
            (header, if property { word(frame, 2) } else { 0 })
        })
        .collect()
}

#[test]
fn a_sword_s_fight_is_told_in_retail_s_order() {
    let (mut copy, own, other) = arena(100.0, 27);
    copy.attack(PLAYER, FOE, &laws()).expect("it attacks");
    run(&mut copy, 50);
    assert_eq!(told(&own), [(0x0035, 0), (0x00A0, 4), (0x009F, 8)]);
    assert_eq!(told(&other), [(0x0035, 0), (0x00A0, 4)], "that the body acts is its own player's");
    run(&mut copy, 600);
    let landed = told(&own);
    assert_eq!(landed[..3], [(0x009F, 1), (0x00CF, 0), (0x009F, 42)]);
    assert!(matches!(landed[3], (0x00A3, 16 | 17)), "{landed:?}");
    assert!(copy.body(FOE).unwrap().unit.health() < 480);
    run(&mut copy, 1400);
    let again = told(&own);
    assert!(!again.contains(&(0x0035, 0)), "the speed is told once: {again:?}");
    assert!(!again.contains(&(0x009F, 42)), "and the maximum: {again:?}");
    assert!(copy.stop_attack(PLAYER));
}

#[test]
fn a_foe_that_falls_is_told_dead_later_and_comes_back() {
    let (mut copy, own, _) = arena(100.0, 27);
    copy.with_agent(FOE, |foe| foe.unit.set_health(1));
    copy.attack(PLAYER, FOE, &laws()).expect("it attacks");
    run(&mut copy, 650);
    assert!(!copy.is_alive(FOE));
    assert_eq!(copy.attack(PLAYER, FOE, &laws()), Err(Refusal::NoTarget));
    told(&own);
    run(&mut copy, 300);
    assert_eq!(told(&own), [(0x00F1, 0), (0x0026, 0)]);
    run(&mut copy, 1000);
    assert!(told(&own).contains(&(0x009F, 8)), "the attack ended");
    run(&mut copy, 29_500);
    assert!(copy.is_alive(FOE));
    assert_eq!(told(&own), [(0x00D0, 0), (0x00F1, 0), (0x00A2, 55), (0x0026, 0)]);
}

#[test]
fn a_bow_s_arrow_does_its_damage_when_it_arrives() {
    let (mut copy, own, _) = arena(1200.0, 5);
    copy.attack(PLAYER, FOE, &laws()).expect("it attacks");
    run(&mut copy, 1250);
    assert_eq!(told(&own), [(0x0035, 0), (0x00A0, 4), (0x009F, 8), (0x00A4, 0)]);
    assert_eq!(copy.body(FOE).unwrap().unit.health(), 480, "it is still in the air");
    run(&mut copy, 800);
    let arrived = told(&own);
    assert_eq!(arrived[0], (0x00A7, 0));
    assert!(copy.body(FOE).unwrap().unit.health() < 480, "{arrived:?}");
}

#[test]
fn flare_costs_flies_and_hurts() {
    let (mut copy, own, _) = arena(900.0, 27);
    copy.with_agent(PLAYER, |body| body.combat.bar.push(FLARE));
    let energy = copy.body(PLAYER).unwrap().unit.energy();
    copy.use_skill(PLAYER, FLARE, 0, Some(FOE), Some(12), &laws()).expect("it is used");
    assert_eq!(told(&own), [(0x00E4, 0), (0x00A2, 62), (0x00A0, 60), (0x009F, 8)]);
    assert!(copy.body(PLAYER).unwrap().unit.energy() < energy);
    assert_eq!(copy.use_skill(PLAYER, FLARE, 0, Some(FOE), None, &laws()), Err(Refusal::Busy));
    run(&mut copy, 1050);
    let done = told(&own);
    assert!(done.contains(&(0x009F, 58)) && done.contains(&(0x00A4, 0)), "{done:?}");
    run(&mut copy, 1500);
    let arrived = told(&own);
    assert!(arrived.contains(&(0x00A7, 0)) && arrived.contains(&(0x00E3, 0)), "{arrived:?}");
    assert!(copy.body(FOE).unwrap().unit.health() < 480);
}

#[test]
fn a_skill_that_is_stopped_does_nothing() {
    let (mut copy, own, _) = arena(900.0, 27);
    copy.with_agent(PLAYER, |body| body.combat.bar.push(FLARE));
    copy.use_skill(PLAYER, FLARE, 0, Some(FOE), None, &laws()).expect("it is used");
    run(&mut copy, 200);
    told(&own);
    assert!(copy.stop_using(PLAYER));
    assert_eq!(told(&own), [(0x009F, 59), (0x00E2, 0), (0x009F, 8)]);
    run(&mut copy, 3000);
    assert_eq!(copy.body(FOE).unwrap().unit.health(), 480);
}

#[test]
fn a_player_dies_with_a_penalty_and_returns_where_the_map_puts_it() {
    let (mut copy, own, other) = arena(900.0, 27);
    let whole = copy.body(PLAYER).unwrap().unit.max_health();
    copy.with_agent(PLAYER, |body| body.position = (500.0, 0.0));
    assert!(copy.deal_damage(PLAYER, Some(FOE), 9999, false, &laws()));
    let dying = told(&own);
    assert!(dying.contains(&(0x002D, 0)) && dying.contains(&(0x00EE, 0)), "{dying:?}");
    assert!(told(&other).contains(&(0x002D, 0)));
    assert_eq!(copy.attack(PLAYER, FOE, &laws()), Err(Refusal::Dead));
    run(&mut copy, 200);
    assert_eq!(told(&own), [(0x0180, 0)]);
    run(&mut copy, 9900);
    let back = copy.body(PLAYER).unwrap();
    assert!(!back.combat.is_dead());
    assert_eq!(back.position, (0.0, 0.0));
    assert!(back.unit.max_health() < whole);
    assert_eq!(told(&own)[..4], [(0x017E, 0), (0x00BA, 0), (0x0025, 0), (0x002C, 0)]);
}

/// A behaviour that answers an attack with one of its own, by the functions a player's client reaches.
struct Answers(Arc<Mutex<Vec<Happening>>>);

impl UnitAi for Answers {
    fn happened(&mut self, me: u32, what: Happening, copy: &mut RunningCopy, laws: &Laws<'_>) {
        self.0.lock().unwrap().push(what);
        if let Happening::Attacked { by } = what {
            copy.attack(me, by, laws).expect("it can answer");
        }
    }
}

#[test]
fn a_behaviour_hears_an_attack_and_answers_it() {
    let (mut copy, _, _) = arena(100.0, 27);
    let heard = Arc::new(Mutex::new(Vec::new()));
    copy.with_agent(FOE, |foe| {
        foe.combat.weapon = Weapon::of(27, &[], &laws().rules.combat);
        if let Some(weapon) = foe.combat.weapon.as_mut() {
            weapon.damage = Some((20, 20));
        }
    });
    assert!(copy.set_behaviour(FOE, Box::new(Answers(Arc::clone(&heard)))));
    copy.attack(PLAYER, FOE, &laws()).expect("it attacks");
    run(&mut copy, 1500);
    let heard = heard.lock().unwrap();
    assert_eq!(heard[0], Happening::Attacked { by: PLAYER });
    assert!(heard.iter().any(|what| matches!(what, Happening::Hurt { by: Some(PLAYER), .. })), "{heard:?}");
    let player = copy.body(PLAYER).unwrap();
    assert!(player.unit.health() < player.unit.max_health());
}

/// On the real ground of the Isle of the Nameless, where its first practice target stands: a foe out of reach
/// walks to the player, stops beside it and hits it; and stops for good when the player is dead.
#[test]
fn a_foe_out_of_reach_walks_to_its_target() {
    let graphs = PathGraphs::from_dump("../data/path-graphs.bin").expect("the shipped graphs");
    let isle = crate::world::MapEntry {
        id: 280,
        kind: Some(crate::world::map_kind::OUTPOST),
        file_id: 165_811,
        name: "Isle of the Nameless".to_string(),
        instance_value: None,
        name_id: None,
    };
    assert_eq!(graphs.bind(&[isle]), 1);
    let laws = Laws { graphs: &graphs, ..laws() };
    let (mut copy, own, _) = arena(0.0, 27);
    let mut foe = copy.bodies.remove(&FOE).unwrap();
    let mut player = copy.bodies.remove(&PLAYER).unwrap();
    copy = RunningCopy::new(280, 1);
    let at = Pos { x: -5915.0, y: 2079.0, plane: 0 };
    let away = (0..48)
        .map(|step| {
            let (radius, turn) = (700.0 - 100.0 * (step / 16) as f32, (step % 16) as f32 * std::f32::consts::TAU / 16.0);
            Pos { x: at.x + radius * turn.cos(), y: at.y + radius * turn.sin(), plane: 0 }
        })
        .find(|from| matches!(graphs.walk(280, *from, at), crate::terrain::Walk::Found(_)))
        .expect("ground around the practice target");
    player.position = (at.x, at.y);
    foe.position = (away.x, away.y);
    foe.combat.weapon = player.combat.weapon.clone();
    copy.join(view(PLAYER), Arc::clone(&own), Some(player));
    copy.bodies.insert(FOE, foe);
    copy.attack(FOE, PLAYER, &laws).expect("it attacks");
    copy.step(TICK, &laws);
    assert!(told(&own).contains(&(0x002A, 0)), "it is told to walk to the player");
    for _ in 0..200 {
        copy.step(TICK, &laws);
    }
    let hits = told(&own);
    assert!(hits.contains(&(0x0028, 0)) && hits.contains(&(0x00A0, 4)), "{hits:?}");
    assert!(copy.distance(FOE, PLAYER).unwrap() <= 144.0);
    let player = copy.body(PLAYER).unwrap();
    assert!(player.unit.health() < player.unit.max_health());
    assert!(copy.kill(PLAYER, Some(FOE), &laws));
    for _ in 0..40 {
        copy.step(TICK, &laws);
    }
    assert!(copy.body(FOE).unwrap().combat.attack.is_none());
}

/// Every skill of the flavor can be used by a body without a fault, whatever its file says.
#[test]
fn every_skill_of_the_flavor_can_be_tried() {
    let (mut copy, _, _) = arena(100.0, 27);
    let ids: Vec<u32> = ground().skills.iter().map(|skill| skill.id).collect();
    for skill in ids {
        for id in [PLAYER, FOE] {
            copy.revive(id, &laws());
            copy.with_agent(id, |body| {
                body.unit.fill(100, 100);
                body.combat.using = None;
                body.combat.attack = None;
            });
        }
        let _ = copy.use_skill(PLAYER, skill, 0, Some(FOE), Some(12), &laws());
        run(&mut copy, 300);
    }
}
