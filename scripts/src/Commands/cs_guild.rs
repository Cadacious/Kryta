//! `cs_guild`: the guild commands.
//!
//! AzerothCore: `src/server/scripts/Commands/cs_guild.cpp` at 30a36ec4d, whose `guild create` is a game
//! master's and founds a guild for a player. **What is here is ASURA's `/guild create`**
//! (`ASURA/crates/asura-world/src/guild.rs:254-294`), any player's: it opens the client's own Guild
//! Registration window, because no registrar stands in a map yet. The window does the rest
//! (`game/src/Handlers/GuildHandler.rs`).
//!
//! **Ported thin, and said so.** AzerothCore's `guild delete`, `invite`, `uninvite`, `rank` and `info` are
//! not here.

use game::chat::chat_commands::{ChatCommandBuilder, ChatCommandTable, Console};
use game::chat::chat_handler::ChatHandler;
use game::scripting::{CommandScript, ScriptMgr, ScriptObject};

struct GuildCommandscript;

impl ScriptObject for GuildCommandscript {
    fn name(&self) -> &str {
        "guild_commandscript"
    }
}

impl CommandScript for GuildCommandscript {
    fn get_commands(&self) -> ChatCommandTable {
        vec![ChatCommandBuilder::table(
            "guild",
            vec![ChatCommandBuilder::command("create", handle_guild_create_command, 0, Console::No)],
        )]
    }
}

/// `guild create`: the Guild Registration window. The session answers it.
fn handle_guild_create_command(handler: &mut ChatHandler<'_>, (): ()) -> bool {
    let Some(session) = handler.session() else {
        return false;
    };
    session.register_guild();
    true
}

/// `AddSC_guild_commandscript`.
pub fn add_sc_guild_commandscript(mgr: &mut ScriptMgr) -> Result<(), String> {
    mgr.add_command_script(Box::new(GuildCommandscript))
        .map(|_| ())
}
