//! `AddScripts`: the function a program hands the script manager as its loader.
//!
//! Reference: `void AddScripts()`, whose body calls one `Add*Scripts` per script module in the tree
//! (`src/server/scripts/ScriptLoader.cpp.in.cmake`). This tree has two modules: the command scripts
//! (`Commands/`, AzerothCore's `AddCommandsScripts`) and the world scripts (`World/`, `AddWorldScripts`).

use game::scripting::ScriptMgr;

/// Register every script this build has.
pub fn add_scripts(mgr: &mut ScriptMgr) {
    if let Err(error) = crate::commands::add_commands_scripts(mgr).and_then(|()| crate::world::add_world_scripts(mgr)) {
        // Two scripts under one name is a bug in this crate, not a state a server runs in.
        panic!("the scripts cannot be registered: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loader registers the seven command scripts and the chat log, which answers one hook.
    #[test]
    fn the_loader_registers_the_scripts() {
        let mut mgr = ScriptMgr::new();
        mgr.set_script_loader(add_scripts);
        let summary = mgr.initialize().unwrap();
        assert_eq!(summary.scripts, 8);
        assert_eq!(summary.hooks, 1);
        assert_eq!(mgr.get_chat_commands().len(), 7);
    }
}
