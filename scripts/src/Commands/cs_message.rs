//! `cs_message`: what is said, and to whom.
//!
//! AzerothCore: `src/server/scripts/Commands/cs_message.cpp` at 30a36ec4d. Carried: `announce` and
//! `nameannounce`, both `Console::Yes`. Beside them the channels typed as a command, which this client
//! leaves to its server: `/a`, `/p`, `/trade`, `/tr`, `/whisper`, `/w`, `/tell` and `/t`
//! (`https://wiki.guildwars.com/wiki/Special_command`; read as Preforged reads them,
//! `research/preforged-source/src/runtime/gw_chat_commands.h:112-118`).
//!
//! **Ported thin, and said so.** `gmannounce`, `gmnameannounce`, `notify`, `gmnotify` and `whispers` are not
//! here, and `/g` waits for guilds.

use game::accounts::rbac;
use game::chat::chat_commands::{ChatCommandBuilder, ChatCommandTable, Console, Tail};
use game::chat::chat_handler::ChatHandler;
use game::chat::language;
use game::scripting::{CommandScript, ScriptMgr, ScriptObject};

struct MessageCommandscript;

impl ScriptObject for MessageCommandscript {
    fn name(&self) -> &str {
        "message_commandscript"
    }
}

impl CommandScript for MessageCommandscript {
    fn get_commands(&self) -> ChatCommandTable {
        vec![
            ChatCommandBuilder::command(
                "nameannounce",
                handle_name_announce_command,
                rbac::RBAC_PERM_COMMAND_NAMEANNOUNCE,
                Console::Yes,
            ),
            ChatCommandBuilder::command(
                "announce",
                handle_announce_command,
                rbac::RBAC_PERM_COMMAND_ANNOUNCE,
                Console::Yes,
            ),
            ChatCommandBuilder::command("a", handle_all_command, 0, Console::No),
            ChatCommandBuilder::command("p", handle_team_command, 0, Console::No),
            ChatCommandBuilder::command("trade", handle_trade_command, 0, Console::No),
            ChatCommandBuilder::command("tr", handle_trade_command, 0, Console::No),
            ChatCommandBuilder::command("whisper", handle_whisper_command, 0, Console::No),
            ChatCommandBuilder::command("w", handle_whisper_command, 0, Console::No),
            ChatCommandBuilder::command("tell", handle_whisper_command, 0, Console::No),
            ChatCommandBuilder::command("t", handle_whisper_command, 0, Console::No),
        ]
    }
}

/// `nameannounce $message` (`HandleNameAnnounceCommand`, `cs_message.cpp`): to every player, with who says it.
fn handle_name_announce_command(handler: &mut ChatHandler<'_>, (Tail(message),): (Tail,)) -> bool {
    if message.is_empty() {
        return false;
    }
    let name = handler.session().map_or("Console".to_string(), |session| session.player_name());
    announce(handler, &language::format(language::LANG_ANNOUNCE_COLOR, &[&name, &message]))
}

/// `announce $message` (`HandleAnnounceCommand`, `cs_message.cpp`): to every player, from the server.
fn handle_announce_command(handler: &mut ChatHandler<'_>, (Tail(message),): (Tail,)) -> bool {
    if message.is_empty() {
        return false;
    }
    announce(handler, &language::format(language::LANG_SYSTEMMESSAGE, &[&message]))
}

/// Send the line. The console sees no chat, so it is told how many players were sent it.
fn announce(handler: &mut ChatHandler<'_>, text: &str) -> bool {
    let told = handler.world().send_server_message(text);
    if handler.is_console() {
        handler.send_sys_message(&format!("Sent to {told} player(s)."));
    }
    true
}

fn speak(handler: &mut ChatHandler<'_>, marker: char, message: &str) -> bool {
    match handler.session() {
        Some(session) if !message.is_empty() => {
            session.speak(marker, message);
            true
        }
        _ => false,
    }
}

/// `a $message`: the All channel.
fn handle_all_command(handler: &mut ChatHandler<'_>, (Tail(message),): (Tail,)) -> bool {
    speak(handler, '!', &message)
}

/// `p $message`: the Team channel.
fn handle_team_command(handler: &mut ChatHandler<'_>, (Tail(message),): (Tail,)) -> bool {
    speak(handler, '#', &message)
}

/// `trade $message` and `tr $message`: the Trade channel.
fn handle_trade_command(handler: &mut ChatHandler<'_>, (Tail(message),): (Tail,)) -> bool {
    speak(handler, '$', &message)
}

/// `whisper $name, $message` and its three short names.
fn handle_whisper_command(handler: &mut ChatHandler<'_>, (Tail(message),): (Tail,)) -> bool {
    match handler.session() {
        Some(session) if !message.is_empty() => {
            session.whisper(&message);
            true
        }
        _ => false,
    }
}

/// `AddSC_message_commandscript`.
pub fn add_sc_message_commandscript(mgr: &mut ScriptMgr) -> Result<(), String> {
    mgr.add_command_script(Box::new(MessageCommandscript))
        .map(|_| ())
}
