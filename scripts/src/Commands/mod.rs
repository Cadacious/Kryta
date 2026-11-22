//! `scripts/Commands/` - AzerothCore's `src/server/scripts/Commands/`: one command script per
//! subject, and the loader that registers them (`cs_script_loader.cpp`, `AddCommandsScripts`).
//!
//! **Ported thin, and said so.** AzerothCore has 54 `cs_*.cpp` files. These are the ones this server
//! has commands for: `cs_debug` (`debug walk`), `cs_guild` (`guild create`), `cs_message` (the announcements and the typed channels), `cs_misc` (`help`, `commands`, `resign`, `xp`, and GWPS's `stuck`), `cs_modify` (`modify experience`, and `modify health` and
//! `modify energy`, each with `max`), `cs_server` (`server info`, `server exit`, `server restart`) and `cs_tele` (GWPS's
//! `tp`, `teleport` and `maps`). Each file says which of its reference's commands it carries.

#[path = "cs_debug.rs"]
mod cs_debug;
#[path = "cs_guild.rs"]
mod cs_guild;
#[path = "cs_message.rs"]
mod cs_message;
#[path = "cs_misc.rs"]
mod cs_misc;
#[path = "cs_modify.rs"]
mod cs_modify;
#[path = "cs_server.rs"]
mod cs_server;
#[path = "cs_tele.rs"]
mod cs_tele;

use game::scripting::ScriptMgr;

/// A player's progress, as `/xp` and `/modify experience` tell it.
fn progress_line(progress: &game::characters::experience::Progress) -> String {
    format!(
        "Experience {}, level {}, skill points {} of {} earned.",
        progress.experience, progress.level, progress.skill_points, progress.skill_points_total
    )
}

/// Register every command script (`AddCommandsScripts`, `cs_script_loader.cpp`).
pub fn add_commands_scripts(mgr: &mut ScriptMgr) -> Result<(), String> {
    cs_debug::add_sc_debug_commandscript(mgr)?;
    cs_guild::add_sc_guild_commandscript(mgr)?;
    cs_message::add_sc_message_commandscript(mgr)?;
    cs_misc::add_sc_misc_commandscript(mgr)?;
    cs_modify::add_sc_modify_commandscript(mgr)?;
    cs_server::add_sc_server_commandscript(mgr)?;
    cs_tele::add_sc_tele_commandscript(mgr)?;
    Ok(())
}
