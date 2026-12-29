//! `cs_debug`: commands for finding out what the server is doing.
//!
//! AzerothCore: `src/server/scripts/Commands/cs_debug.cpp` at 30a36ec4d, whose `debug` is a table with
//! tables under it (`debug play`, `debug send`, `:59-126`), each command at `RBAC_PERM_COMMAND_DEBUG` or a
//! narrower permission. Here: `debug walk`, which is this tree's own and has no counterpart there.
//!
//! **Ported thin, and said so.** None of AzerothCore's own `debug` commands is here.

use game::accounts::rbac;
use game::chat::chat_commands::{ChatCommandBuilder, ChatCommandTable, Console, Tail};
use game::chat::chat_handler::ChatHandler;
use game::scripting::{CommandScript, ScriptMgr, ScriptObject};
use game::terrain::Pos;

struct DebugCommandscript;

impl ScriptObject for DebugCommandscript {
    fn name(&self) -> &str {
        "debug_commandscript"
    }
}

impl CommandScript for DebugCommandscript {
    fn get_commands(&self) -> ChatCommandTable {
        let debug_walk_command_table = vec![
            ChatCommandBuilder::command(
                "start",
                handle_debug_walk_start_command,
                rbac::RBAC_PERM_COMMAND_DEBUG,
                Console::No,
            ),
            ChatCommandBuilder::command(
                "mark",
                handle_debug_walk_mark_command,
                rbac::RBAC_PERM_COMMAND_DEBUG,
                Console::No,
            ),
            ChatCommandBuilder::command(
                "stop",
                handle_debug_walk_stop_command,
                rbac::RBAC_PERM_COMMAND_DEBUG,
                Console::No,
            ),
        ];
        vec![ChatCommandBuilder::table(
            "debug",
            vec![ChatCommandBuilder::table("walk", debug_walk_command_table)],
        )]
    }
}

const NOT_RECORDING: &str = "No walk is being recorded. /debug walk start starts one.";

/// `debug walk start`: write down everything about the speaker's walk (`game/src/Movement/WalkRecorder.rs`).
fn handle_debug_walk_start_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let world = handler.world();
    let Some(session) = handler.session() else {
        return false;
    };
    let (account, folder, stamp) = (session.account(), session.logs_dir(), session.timestamp());
    match world.walks().start(account, &folder, &stamp) {
        Ok(path) => {
            handler.send_sys_message(&format!("Recording your walk: {}", path.display()));
            true
        }
        Err(reason) => {
            handler.send_error_message(&reason);
            false
        }
    }
}

/// `debug walk mark $text`: something is wrong here. Quotation marks around the text are not part of it.
fn handle_debug_walk_mark_command(handler: &mut ChatHandler<'_>, (text,): (Tail,)) -> bool {
    let text = text.as_str().trim().trim_matches('"').trim();
    if text.is_empty() {
        return false;
    }
    let world = handler.world();
    let mut body = Pos::default();
    handler.with_selected_player(&mut |player| body = player.here());
    let Some(session) = handler.session() else {
        return false;
    };
    let account = session.account();
    match world.walks().mark(&account, text, body) {
        Some(number) => {
            handler.send_sys_message(&format!("Mark {number}: {text}"));
            true
        }
        None => {
            handler.send_error_message(NOT_RECORDING);
            false
        }
    }
}

/// `debug walk stop`: end the recording and say what it counted.
fn handle_debug_walk_stop_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let world = handler.world();
    let Some(session) = handler.session() else {
        return false;
    };
    let account = session.account();
    let Some((path, counts, failure)) = world.walks().stop(&account) else {
        handler.send_error_message(NOT_RECORDING);
        return false;
    };
    handler.send_sys_message(&format!(
        "Walk recorded: {} s, {} mark(s), {} movement(s).",
        counts.seconds, counts.marks, counts.asked
    ));
    handler.send_sys_message(&format!(
        "No way found: {}. Off the ground: you {}, the server {}. Farthest apart: {:.0}.",
        counts.unanswered, counts.client_off_ground, counts.body_off_ground, counts.farthest
    ));
    handler.send_sys_message(&path.display().to_string());
    if let Some(failure) = failure {
        handler.send_error_message(&format!("The file is not whole: {failure}."));
        return false;
    }
    true
}

/// `AddSC_debug_commandscript`.
pub fn add_sc_debug_commandscript(mgr: &mut ScriptMgr) -> Result<(), String> {
    mgr.add_command_script(Box::new(DebugCommandscript)).map(|_| ())
}
