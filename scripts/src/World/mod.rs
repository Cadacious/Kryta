//! `scripts/World/` - AzerothCore's `src/server/scripts/World/`: scripts for the world as a whole.
//!
//! **Ported thin, and said so.** Only `chat_log` is here.

mod chat_log;

use game::scripting::ScriptMgr;

/// Register them (`AddWorldScripts`, `world_script_loader.cpp`).
pub fn add_world_scripts(mgr: &mut ScriptMgr) -> Result<(), String> {
    chat_log::add_sc_chat_log(mgr)
}
