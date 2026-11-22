//! `cs_misc`: the commands that belong to no other subject.
//!
//! AzerothCore: `src/server/scripts/Commands/cs_misc.cpp` at 30a36ec4d. Carried: `help` and
//! `commands` (both `Console::Yes`, level 0 in `command.sql`), and GWPS's `stuck`, which is
//! AzerothCore's `unstuck` subject but GWPS's behaviour (`GmChat.c`, as
//! `ASURA/crates/asura-world/src/chat.rs:260-287` ports it): it broadcasts where the agent stands,
//! **not** `AGENT_STOP_MOVING` - that is what `0x8028` answers. And `effect` and `effect remove`, which put a
//! skill's effect on the selected body and take it off; `damage`, `die`, `revive` and `combatstop` on the
//! selected body, and `skill` and `skill back` (`cs_cast.cpp`'s `cast` and `cast back`, in this game's word).
//! A body that is not a player's is taken where AzerothCore's `revive` and `combatstop` take players only.
//!
//! **Ported thin, and said so.** The rest of `cs_misc` (`kick`, `mute`, `summon`, `appear`, `gps`, `save`
//! and the others) is not here; nor are `damage`'s `#school` and `#spellid`, `cast`'s `triggered`, and a player
//! named instead of selected.

use game::accounts::rbac;
use game::chat::chat_commands::{ChatCommandBuilder, ChatCommandTable, Console, Tail};
use game::chat::chat_handler::ChatHandler;
use game::chat::language;
use game::combat::Refusal;
use game::scripting::{CommandScript, ScriptMgr, ScriptObject};

struct MiscCommandscript;

impl ScriptObject for MiscCommandscript {
    fn name(&self) -> &str {
        "misc_commandscript"
    }
}

impl CommandScript for MiscCommandscript {
    fn get_commands(&self) -> ChatCommandTable {
        vec![
            ChatCommandBuilder::table(
                "effect",
                vec![
                    ChatCommandBuilder::command(
                        "remove",
                        handle_effect_remove_command,
                        rbac::RBAC_PERM_COMMAND_UNAURA,
                        Console::No,
                    ),
                    ChatCommandBuilder::command(
                        "",
                        handle_effect_command,
                        rbac::RBAC_PERM_COMMAND_AURA,
                        Console::No,
                    ),
                ],
            ),
            ChatCommandBuilder::table(
                "skill",
                vec![
                    ChatCommandBuilder::command(
                        "back",
                        handle_skill_back_command,
                        rbac::RBAC_PERM_COMMAND_CAST_BACK,
                        Console::No,
                    ),
                    ChatCommandBuilder::command(
                        "",
                        handle_skill_command,
                        rbac::RBAC_PERM_COMMAND_CAST,
                        Console::No,
                    ),
                ],
            ),
            ChatCommandBuilder::command(
                "damage",
                handle_damage_command,
                rbac::RBAC_PERM_COMMAND_DAMAGE,
                Console::No,
            ),
            ChatCommandBuilder::command("die", handle_die_command, rbac::RBAC_PERM_COMMAND_DIE, Console::No),
            ChatCommandBuilder::command(
                "revive",
                handle_revive_command,
                rbac::RBAC_PERM_COMMAND_REVIVE,
                Console::No,
            ),
            ChatCommandBuilder::command(
                "combatstop",
                handle_combat_stop_command,
                rbac::RBAC_PERM_COMMAND_COMBATSTOP,
                Console::No,
            ),
            ChatCommandBuilder::command(
                "commands",
                handle_commands_command,
                rbac::RBAC_PERM_COMMAND_COMMANDS,
                Console::Yes,
            ),
            ChatCommandBuilder::command(
                "help",
                handle_help_command,
                rbac::RBAC_PERM_COMMAND_HELP,
                Console::Yes,
            ),
            ChatCommandBuilder::command("resign", handle_resign_command, 0, Console::No),
            ChatCommandBuilder::command("stuck", handle_stuck_command, 0, Console::No),
            ChatCommandBuilder::command("xp", handle_xp_command, 0, Console::No),
        ]
    }
}

/// `effect #skillid` (`HandleAuraCommand`, `cs_misc.cpp:651-677`): the skill's effect on the selected body,
/// put there by that body itself, at rank 0 and for the skill's own duration. AzerothCore answers
/// nothing when it works. A skill whose effect this server does not carry yet is answered with that.
fn handle_effect_command(handler: &mut ChatHandler<'_>, (skill_id,): (u32,)) -> bool {
    let Some(skill) = handler.world().skills().get(skill_id) else {
        handler.send_error_message(language::LANG_COMMAND_NOSPELLFOUND);
        return false;
    };
    let added = handler.with_selected_body(|copy, _, target, _| {
        if !copy.is_alive(target) {
            return Err(Refusal::Dead.says().to_string());
        }
        copy.with_agent(target, |body| body.add_effect(skill, target, 0)).unwrap_or(Ok(()))
    });
    let Some(added) = added else {
        return false;
    };
    if let Err(reason) = added {
        handler.send_error_message(&format!("{reason}."));
        return false;
    }
    true
}

/// `effect remove #skillid` and `effect remove all` (`HandleUnAuraCommand`, `cs_misc.cpp:722-756`): the skill's effects
/// off the selected body, or every effect.
fn handle_effect_remove_command(handler: &mut ChatHandler<'_>, (skills,): (String,)) -> bool {
    if skills == "all" {
        let done = handler.with_selected_body(|copy, _, target, _| {
            copy.with_agent(target, |body| body.remove_all_effects());
        });
        return done.is_some();
    }
    let known = skills.parse().ok().filter(|id| handler.world().skills().get(*id).is_some());
    let Some(skill_id) = known else {
        handler.send_error_message(language::LANG_COMMAND_NOSPELLFOUND);
        return false;
    };
    let done = handler.with_selected_body(|copy, _, target, _| {
        copy.with_agent(target, |body| body.remove_effects_of(skill_id));
    });
    done.is_some()
}

/// `skill #skillid` (`HandleCastCommand`, `cs_cast.cpp:92-118`): the speaker uses the skill on the selected
/// body, whether or not it is on its bar, by its own rules: cost, range, activation and recharge.
fn handle_skill_command(handler: &mut ChatHandler<'_>, (skill_id,): (u32,)) -> bool {
    let used = handler.with_selected_body(|copy, me, target, laws| {
        copy.use_skill(me, skill_id, 0, Some(target), None, laws)
    });
    say_skill(handler, skill_id, used)
}

/// `skill back #skillid` (`HandleCastBackCommand`, `cs_cast.cpp:120-146`): the selected body uses the skill on
/// the speaker.
fn handle_skill_back_command(handler: &mut ChatHandler<'_>, (skill_id,): (u32,)) -> bool {
    let used = handler.with_selected_body(|copy, me, target, laws| {
        copy.use_skill(target, skill_id, 0, Some(me), None, laws)
    });
    say_skill(handler, skill_id, used)
}

/// Why a skill was not used, or what of it this server does not do yet.
fn say_skill(handler: &mut ChatHandler<'_>, skill_id: u32, used: Option<Result<(), Refusal>>) -> bool {
    let Some(used) = used else {
        return false;
    };
    let Some(skill) = handler.world().skills().get(skill_id) else {
        handler.send_error_message(language::LANG_COMMAND_NOSPELLFOUND);
        return false;
    };
    if let Err(refusal) = used {
        handler.send_error_message(&format!("{} is not used: {}.", skill.name, refusal.says()));
        return false;
    }
    let missing = game::skills::using::not_done(skill);
    if !missing.is_empty() {
        handler.send_sys_message(&format!("{} also does what this server does not do yet: {}.", skill.name, missing.join("; ")));
    }
    true
}

/// `damage #amount [pct]` (`HandleDamageCommand`, `cs_misc.cpp:3244-3274`): the speaker takes that much health
/// from the selected body, or that part of its maximum.
fn handle_damage_command(handler: &mut ChatHandler<'_>, (amount, percent): (u32, Option<String>)) -> bool {
    let percent = percent.is_some_and(|percent| "pct".starts_with(percent.as_str())) && amount <= 100;
    let done = handler.with_selected_body(|copy, me, target, laws| {
        let max = copy.body(target).map_or(0, |body| body.unit.max_health());
        let points = if percent { max * amount / 100 } else { amount };
        points == 0 || copy.deal_damage(target, Some(me), points, false, laws)
    });
    say_state(handler, done, Refusal::Dead.says())
}

/// `die` (`HandleDieCommand`, `cs_misc.cpp:1164-1199`): the selected body dies.
fn handle_die_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let done = handler.with_selected_body(|copy, me, target, laws| copy.kill(target, Some(me), laws));
    say_state(handler, done, "the body is dead already")
}

/// `revive` (`HandleReviveCommand`, `cs_misc.cpp:1201-1224`): the selected body comes back now.
fn handle_revive_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let done = handler.with_selected_body(|copy, _, target, laws| copy.revive(target, laws));
    say_state(handler, done, "the body is not dead")
}

/// `combatstop` (`HandleCombatStopCommand`, `cs_misc.cpp:3276-3300`): the selected body stops its attack and the
/// skill it is using.
fn handle_combat_stop_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let done = handler.with_selected_body(|copy, _, target, _| {
        let used = copy.stop_using(target);
        copy.stop_attack(target) || used
    });
    say_state(handler, done, "the body is not fighting")
}

/// Answer a command that did nothing with why.
fn say_state(handler: &mut ChatHandler<'_>, done: Option<bool>, why_not: &str) -> bool {
    if done == Some(false) {
        handler.send_error_message(&format!("Nothing changed: {why_not}."));
    }
    done == Some(true)
}

/// `commands` (`HandleCommandsCommand`, `cs_misc.cpp:1158-1162`): every command the speaker can see.
fn handle_commands_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let world = handler.world();
    world.commands().send_command_help_for(handler, "");
    true
}

/// `help [$command]` (`HandleHelpCommand`, `cs_misc.cpp:1264-1274`): the command's help, and with no
/// command, the list and `help`'s own help.
fn handle_help_command(handler: &mut ChatHandler<'_>, (cmd,): (Tail,)) -> bool {
    let world = handler.world();
    world
        .commands()
        .send_command_help_for(handler, cmd.as_str());
    if cmd.as_str().is_empty() {
        world.commands().send_command_help_for(handler, "help");
    }
    true
}

/// `resign`: Guild Wars' own, typed in the chat. The session answers it.
fn handle_resign_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let Some(session) = handler.session() else {
        return false;
    };
    session.resign();
    true
}

/// `xp`: the speaker's experience, level and skill points (`ASURA/crates/asura-world/src/chat.rs:624-631`).
fn handle_xp_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let Some(session) = handler.session() else {
        return false;
    };
    let line = super::progress_line(&session.progress());
    session.send_sys_line(&line);
    true
}

/// `stuck`: the frame that says where the speaker's agent stands, sent to the speaker.
fn handle_stuck_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let mut frame = None;
    handler.with_selected_player(&mut |agent| {
        frame = Some(
            game::server::packets::agent_packets::agent_update_position(
                agent.agent_id,
                agent.position,
                agent.plane,
            )
            .1,
        );
    });
    let (Some(frame), Some(session)) = (frame, handler.session()) else {
        return false;
    };
    session.send_frames(vec![frame], "the stuck command's position");
    true
}

/// `AddSC_misc_commandscript`.
pub fn add_sc_misc_commandscript(mgr: &mut ScriptMgr) -> Result<(), String> {
    mgr.add_command_script(Box::new(MiscCommandscript))
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use game::agents::Agent;
    use game::chat::chat_handler::{ChatHandler, ChatSession};
    use game::world::World;

    /// A game master with a body, and the lines it was answered.
    struct GameMaster {
        agent: Agent,
        lines: Vec<String>,
    }

    impl ChatSession for GameMaster {
        fn security(&self) -> common::common::AccountTypes {
            common::common::AccountTypes::GameMaster
        }
        fn has_permission(&self, _permission_id: u32) -> bool {
            true
        }
        fn player_name(&self) -> String {
            "Tester".into()
        }
        fn account(&self) -> [u8; 16] {
            [7; 16]
        }
        fn logs_dir(&self) -> std::path::PathBuf {
            std::env::temp_dir()
        }
        fn timestamp(&self) -> String {
            format!("command-test-{}", std::process::id())
        }
        fn send_sys_line(&mut self, line: &str) {
            self.lines.push(line.to_string());
        }
        fn speak(&mut self, _marker: char, _text: &str) {}
        fn whisper(&mut self, _text: &str) {}
        fn with_player(&mut self, work: &mut dyn FnMut(&mut Agent)) -> bool {
            work(&mut self.agent);
            true
        }
        fn send_frames(&mut self, _frames: Vec<Vec<u8>>, _what: &str) {}
        fn teleport(&mut self, _destination: &str) {}
        fn log(&mut self, _line: &str) {}
        fn usage_context(&mut self) -> String {
            String::new()
        }
    }

    /// The commands as a player types them, and the file they leave.
    #[test]
    fn debug_walk_records_from_start_to_stop_with_the_marks_in_it() {
        let log = common::logging::Log::new();
        let mut scripts = game::scripting::ScriptMgr::new();
        scripts.set_script_loader(crate::add_scripts);
        scripts.initialize().unwrap();
        let mut world = World::new(1);
        world.set_scripts(scripts);
        world.load_commands("../config/flavors/Vanilla/Server/commands.json", &log).unwrap();
        let mut master = GameMaster {
            agent: Agent::new(1, (12.5, -3.0), 4, (1.0, 0.0), 288.0),
            lines: Vec::new(),
        };
        let path = master.logs_dir().join(format!("walk-{}.jsonl", master.timestamp()));
        let _ = std::fs::remove_file(&path);
        let mut say = |line: &str| -> Vec<String> {
            ChatHandler::new(&world, &mut master).parse_commands(line);
            std::mem::take(&mut master.lines)
        };
        let none = "No walk is being recorded. /debug walk start starts one.";
        // This session has no character, so its progress is empty and cannot be changed.
        assert_eq!(say("xp"), ["Experience 0, level 0, skill points 0 of 0 earned."]);
        assert_eq!(say("modify experience 2000")[0], "This session has no character.");
        assert_eq!(say("debug walk mark \"too early\""), [none]);
        assert_eq!(say("debug walk stop"), [none]);
        assert_eq!(say("debug walk start"), [format!("Recording your walk: {}", path.display())]);
        assert!(say("debug walk start")[0].starts_with("A walk is already being recorded"));
        assert_eq!(say("debug walk mark \"rubber band at the stairs\""), ["Mark 1: rubber band at the stairs"]);
        assert_eq!(say("debug walk mark stuck again"), ["Mark 2: stuck again"]);
        assert!(say("debug walk mark")[0].starts_with("<c=@Label>Syntax:</c> /debug walk mark"), "no text is answered with the help");
        let told = say("debug walk stop");
        assert_eq!(told[0], "Walk recorded: 0 s, 2 mark(s), 0 movement(s).");
        let rows = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let rows: Vec<&str> = rows.lines().collect();
        assert_eq!(rows.len(), 4, "start, two marks, stop");
        assert!(rows[1].contains("rubber band at the stairs") && rows[1].contains("[12.5,-3.0,4]"), "{}", rows[1]);
    }

    /// A game master in a copy, with itself selected.
    struct InCopy<'w> {
        master: GameMaster,
        world: &'w World,
        copy: game::districts::RunningCopy,
    }

    impl ChatSession for InCopy<'_> {
        fn security(&self) -> common::common::AccountTypes {
            self.master.security()
        }
        fn has_permission(&self, permission_id: u32) -> bool {
            self.master.has_permission(permission_id)
        }
        fn player_name(&self) -> String {
            self.master.player_name()
        }
        fn account(&self) -> [u8; 16] {
            self.master.account()
        }
        fn logs_dir(&self) -> std::path::PathBuf {
            self.master.logs_dir()
        }
        fn timestamp(&self) -> String {
            self.master.timestamp()
        }
        fn send_sys_line(&mut self, line: &str) {
            self.master.send_sys_line(line);
        }
        fn speak(&mut self, _marker: char, _text: &str) {}
        fn whisper(&mut self, _text: &str) {}
        fn with_player(&mut self, work: &mut dyn FnMut(&mut Agent)) -> bool {
            self.copy.with_agent(1, |body| work(body)).is_some()
        }
        fn with_selected_body(&mut self, work: &mut game::chat::chat_handler::SelectedBody<'_>) -> bool {
            work(&mut self.copy, 1, 1, &self.world.laws());
            true
        }
        fn send_frames(&mut self, _frames: Vec<Vec<u8>>, _what: &str) {}
        fn teleport(&mut self, _destination: &str) {}
        fn log(&mut self, _line: &str) {}
        fn usage_context(&mut self) -> String {
            String::new()
        }
    }

    /// The commands as a player types them, against the flavor's own command table, rules and skills.
    #[test]
    fn the_body_commands_act_on_the_selected_body() {
        let log = common::logging::Log::new();
        let mut scripts = game::scripting::ScriptMgr::new();
        scripts.set_script_loader(crate::add_scripts);
        scripts.initialize().unwrap();
        let mut world = World::new(1);
        world.set_scripts(scripts);
        world.load_commands("../config/flavors/Vanilla/Server/commands.json", &log).unwrap();
        world.load_body_rules("../config/flavors/Vanilla/World", &log).unwrap();
        world.load_skills("../config/flavors/Vanilla/World", &log).unwrap();
        let mut body = Agent::new(1, (0.0, 0.0), 0, (1.0, 0.0), 288.0);
        assert!(body.init_for_level(20, world.body_rules()));
        body.combat.is_player = true;
        let mut copy = game::districts::RunningCopy::new(280, 1);
        let view = game::districts::PeerView {
            player_id: 1,
            agent_id: 1,
            name: "Tester".into(),
            account: [7; 16],
            security: common::common::AccountTypes::GameMaster,
            standing: game::districts::Standing { position: (0.0, 0.0), plane: 0, direction: (1.0, 0.0) },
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
        };
        copy.join(view, std::sync::Arc::new(game::server::world_socket::SessionQueues::new()), Some(body));
        let master = GameMaster { agent: Agent::new(1, (0.0, 0.0), 0, (1.0, 0.0), 288.0), lines: Vec::new() };
        let mut session = InCopy { master, world: &world, copy };
        let mut say = |line: &str| -> (Vec<u32>, u32, Vec<String>) {
            ChatHandler::new(&world, &mut session).parse_commands(line);
            let unit = &session.copy.body(1).unwrap().unit;
            let on = unit.effects().iter().map(|effect| effect.skill_id).collect();
            (on, unit.health(), std::mem::take(&mut session.master.lines))
        };
        let none: Vec<String> = Vec::new();
        assert_eq!(say("effect 478"), (vec![478], 480, none.clone()));
        assert_eq!(say("effect 478").0, [478], "again is a renewal, not a second one");
        assert_eq!(say("effect 480").0, [478, 480]);
        assert_eq!(say("effect remove 478"), (vec![480], 480, none.clone()));
        assert_eq!(say("effect remove all").0, [0; 0]);
        assert_eq!(say("effect 999999").2, ["No skills found!"]);
        assert_eq!(say("effect remove nothing").2, ["No skills found!"]);
        assert_eq!(say("effect 194").2, ["Flare (194) leaves nothing in force."]);
        assert_eq!(say("damage 80"), (vec![], 400, none.clone()));
        assert_eq!(say("damage 50 pct"), (vec![], 160, none.clone()));
        assert_eq!(say("combatstop").2, ["Nothing changed: the body is not fighting."]);
        assert_eq!(say("skill 999999").2, ["No skills found!"]);
        assert_eq!(say("skill 194").2, ["Flare is not used: the target is not one it can be used on."]);
        assert_eq!(say("revive").2, ["Nothing changed: the body is not dead."]);
        assert_eq!(say("die"), (vec![], 0, none.clone()));
        assert_eq!(say("die").2, ["Nothing changed: the body is dead already."]);
        let (_, health, lines) = say("revive");
        assert!(health > 0 && lines.is_empty(), "{health} {lines:?}");
    }
}
