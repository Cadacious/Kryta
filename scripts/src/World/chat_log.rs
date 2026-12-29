//! `chat_log`: what players say, in the log.
//!
//! AzerothCore: `src/server/scripts/World/chat_log.cpp` at 30a36ec4d - the same loggers and the same words,
//! under `ChatLog.Enable`. Guild and officer lines arrive with those channels. No line names a
//! language: this client's chat has none.

use common::logging::{Log, LogLevel};
use game::scripting::{ChatTarget, PlayerScript, ScriptMgr, ScriptObject};
use game::world::World;

struct ChatLogScript;

impl ScriptObject for ChatLogScript {
    fn name(&self) -> &str {
        "ChatLogScript"
    }
}

impl PlayerScript for ChatLogScript {
    fn on_player_can_use_chat(
        &self,
        world: &World,
        log: &Log,
        player: &str,
        target: ChatTarget<'_>,
        msg: &str,
    ) -> bool {
        if !world.settings().chat_log {
            return true;
        }
        let (kind, line) = match target {
            ChatTarget::Say => ("chat.say", format!("Player {player} says: {msg}")),
            // No party exists here yet, and AzerothCore writes a missing one's leader this way.
            ChatTarget::Party => (
                "chat.party",
                format!("Player {player} tells party with leader <unknown>: {msg}"),
            ),
            ChatTarget::Channel(name) => (
                "chat.channel",
                format!("Player {player} tells channel {name}: {msg}"),
            ),
            ChatTarget::Whisper(receiver) => (
                "chat.whisper",
                format!("Player {player} whisper {receiver}: {msg}"),
            ),
        };
        log.out(LogLevel::Info, kind, line);
        true
    }
}

/// `AddSC_chat_log`.
pub fn add_sc_chat_log(mgr: &mut ScriptMgr) -> Result<(), String> {
    mgr.add_player_script(Box::new(ChatLogScript)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each channel under its own logger, and nothing when the setting is off.
    #[test]
    fn what_a_player_says_is_in_the_log_when_it_is_on() {
        let dir = std::env::temp_dir().join(format!("kryta-chat-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let config = common::configuration::Config::parse(
            &format!(
                "LogsDir = \"{}\"\nAppender.Chat = 2,5,4,Chat.log,w\nLogger.chat = 4,Chat\nChatLog.Enable = 1\n",
                dir.display()
            ),
            "test.conf".into(),
            Default::default(),
        );
        let log = Log::new();
        assert!(log.initialize(&config).expect("a log").is_empty());

        let mut mgr = ScriptMgr::new();
        add_sc_chat_log(&mut mgr).expect("it registers");
        let mut world = World::new(1);
        assert!(mgr.on_player_can_use_chat(&world, &log, "Tester", ChatTarget::Say, "unseen"));
        world.set_settings(game::world::world_config::WorldConfig::read(&config).expect("settings").0);
        for (target, msg) in [
            (ChatTarget::Say, "hello"),
            (ChatTarget::Party, "team"),
            (ChatTarget::Channel("Trade"), "wts"),
            (ChatTarget::Whisper("Rurik"), "psst"),
        ] {
            assert!(mgr.on_player_can_use_chat(&world, &log, "Tester", target, msg));
        }
        log.shutdown();
        let written = std::fs::read_to_string(dir.join("Chat.log")).expect("the file");
        std::fs::remove_dir_all(&dir).expect("the folder is removed");
        assert_eq!(
            written.lines().collect::<Vec<_>>(),
            [
                "[chat.say] Player Tester says: hello",
                "[chat.party] Player Tester tells party with leader <unknown>: team",
                "[chat.channel] Player Tester tells channel Trade: wts",
                "[chat.whisper] Player Tester whisper Rurik: psst",
            ]
        );
    }
}
