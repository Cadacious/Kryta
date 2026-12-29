//! `cs_tele`: travel by name.
//!
//! AzerothCore's `src/server/scripts/Commands/cs_tele.cpp` is the subject - a named place, and a
//! command that takes a player there - and these are GWPS's commands for it
//! (`GmCommands.c`, `GameSrv_TryHandleGmCommand`, as `ASURA/crates/asura-world/src/chat.rs` ports it):
//! `tp <name>` and its other name `teleport`, and `maps`, the list of names. Level 0, as GWPS answers
//! them for every player; the flavor's command table may say otherwise.
//!
//! `map add synonym` and `map del synonym` give a map another name for `tp` and take it away: AzerothCore's
//! `teleport add` and `teleport del` (`HandleTeleAddCommand`, `HandleTeleDelCommand`), with their permissions.
//! They name a map and not a point of it, so the map's number is given.
//!
//! `tp` with no name is a failure with no message, so the tree answers its help
//! (`TryExecuteCommand`, `ChatCommand.cpp:338-342`). The transfer is the travel family's own machinery
//! (`answer_teleport_command`), with its refusals.
//!
//! `maps` has GWPS's two outputs: the chat half to the player and the table to the log. From the
//! console, which has no chat, the table is the answer.

use game::accounts::rbac;
use game::chat::chat_commands::{ChatCommandBuilder, ChatCommandTable, Console, Tail};
use game::chat::chat_handler::ChatHandler;
use game::scripting::{CommandScript, ScriptMgr, ScriptObject};

struct TeleCommandscript;

impl ScriptObject for TeleCommandscript {
    fn name(&self) -> &str {
        "tele_commandscript"
    }
}

impl CommandScript for TeleCommandscript {
    fn get_commands(&self) -> ChatCommandTable {
        vec![
            ChatCommandBuilder::command("tp", handle_tp_command, 0, Console::No),
            ChatCommandBuilder::command("teleport", handle_tp_command, 0, Console::No),
            ChatCommandBuilder::command("maps", handle_maps_command, 0, Console::Yes),
            ChatCommandBuilder::table(
                "map",
                vec![
                    ChatCommandBuilder::table(
                        "add",
                        vec![ChatCommandBuilder::command(
                            "synonym",
                            handle_map_add_synonym_command,
                            rbac::RBAC_PERM_COMMAND_TELE_ADD,
                            Console::Yes,
                        )],
                    ),
                    ChatCommandBuilder::table(
                        "del",
                        vec![ChatCommandBuilder::command(
                            "synonym",
                            handle_map_del_synonym_command,
                            rbac::RBAC_PERM_COMMAND_TELE_DEL,
                            Console::Yes,
                        )],
                    ),
                ],
            ),
        ]
    }
}

/// `tp <name>`: a transfer to the map the name stands for.
fn handle_tp_command(handler: &mut ChatHandler<'_>, (destination,): (Tail,)) -> bool {
    let destination = destination.as_str().trim();
    if destination.is_empty() {
        return false;
    }
    let Some(session) = handler.session() else {
        return false;
    };
    session.teleport(destination);
    true
}

/// `maps`: the names `tp` takes.
fn handle_maps_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let answer = game::chat::maps_answer(handler.world().maps(), handler.world().spawns(), &handler.world().synonyms());
    if handler.is_console() {
        handler.send_sys_message(&answer.table.join("\n"));
        return true;
    }
    for line in &answer.chat {
        handler.send_sys_message(line);
    }
    if let Some(session) = handler.session() {
        for line in &answer.table {
            session.log(line);
        }
    }
    true
}

/// A name as it was typed, without the quotes around it.
fn unquoted(name: &str) -> &str {
    let name = name.trim();
    name.strip_prefix('"').and_then(|name| name.strip_suffix('"')).unwrap_or(name).trim()
}

/// `map add synonym <number> "<name>"`: another name for a map, from now on and after a restart.
fn handle_map_add_synonym_command(handler: &mut ChatHandler<'_>, (map_id, name): (u32, Tail)) -> bool {
    let name = unquoted(name.as_str());
    if name.is_empty() {
        return false;
    }
    let world = handler.world();
    let added = world.synonyms().add(map_id, name, world.maps());
    match added {
        Ok(()) => {
            let map = world.map(map_id).map(|map| map.label()).unwrap_or_default();
            handler.send_sys_message(&format!("'{name}' now leads to {map}."));
            true
        }
        Err(refusal) => {
            handler.send_error_message(&refusal);
            false
        }
    }
}

/// `map del synonym "<name>"`: the name leads nowhere again.
fn handle_map_del_synonym_command(handler: &mut ChatHandler<'_>, (name,): (Tail,)) -> bool {
    let name = unquoted(name.as_str());
    if name.is_empty() {
        return false;
    }
    let world = handler.world();
    let removed = world.synonyms().remove(name);
    match removed {
        Ok(map_id) => {
            let map = world.map(map_id).map(|map| map.label()).unwrap_or_default();
            handler.send_sys_message(&format!("'{name}' no longer leads to {map}."));
            true
        }
        Err(refusal) => {
            handler.send_error_message(&refusal);
            false
        }
    }
}

/// `AddSC_tele_commandscript`.
pub fn add_sc_tele_commandscript(mgr: &mut ScriptMgr) -> Result<(), String> {
    mgr.add_command_script(Box::new(TeleCommandscript))
        .map(|_| ())
}
