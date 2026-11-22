//! `ChatHandler` and `CliHandler`: who runs a command, what that speaker may see, and where the
//! command's answers go.
//!
//! AzerothCore: `src/server/game/Chat/Chat.{h,cpp}` at 30a36ec4d. A handler is made for one command
//! line. In-game it holds the speaker's session (`m_session`); on the console it holds no session and
//! a print callback (`CliHandler`, `Chat.h:255-277`), and `IsConsole` is "no session" (`Chat.h:240`).
//! Every command handler is a function of a handler and its typed arguments; the handler is how it
//! answers (`SendSysMessage`, `SendErrorMessage`), how it learns who asked (`IsAvailable`,
//! `HasLowerSecurity`), and how it reaches the player it acts on (`getSelectedPlayer`).
//!
//! The session is a trait here, [`ChatSession`], because the connection that implements it lives in
//! `Server/` and is handed to the handler for the one line - the same borrow AzerothCore makes with a
//! raw `WorldSession*`.
//!
//! **Ported thin, and said so** (`docs/port/09-parity-audit.md` does not list these: they are not
//! packets):
//! - The selection. AzerothCore's `getSelectedPlayer` answers the player the speaker has targeted, and
//!   the speaker when nothing is targeted (`Chat.cpp:382-393`). This tree does not record a target, so
//!   the answer is always the speaker - AzerothCore's own answer for "nothing selected".
//! - A text may hold the client's markup (`Markup.rs`): the session's lines are made ready for the client
//!   where they are sent, and the console prints them without it.
//! - RBAC: `HasPermission` and the `>= 200` permission ids are not here. A command states a security
//!   level, as AzerothCore's `command.security` column does once it overrides the code's id.

use common::common::AccountTypes;

use crate::agents::Agent;
use crate::chat::language;
use crate::world::World;

/// What a command does to the selected body: the copy, the speaker's agent id, the selected one's, and the
/// world's rules.
pub type SelectedBody<'w> =
    dyn FnMut(&mut crate::districts::RunningCopy, u32, u32, &crate::combat::Laws<'_>) + 'w;

/// What a command needs from the speaker's session.
///
/// AzerothCore reaches these through `m_session`: `GetSecurity` (`WorldSession.h:490`),
/// `SendPacket` of a `CHAT_MSG_SYSTEM` line (`Chat.cpp:188-192`), `GetPlayer()`, and the GM log's
/// facts (`LogCommandUsage`, `ChatCommand.cpp:156-189`).
pub trait ChatSession {
    /// The account's security level (`WorldSession::GetSecurity`).
    fn security(&self) -> AccountTypes;
    /// Whether the account holds a permission (`WorldSession::HasPermission`, `WorldSession.cpp:1693-1702`),
    /// its permissions loaded on the first question.
    fn has_permission(&self, permission_id: u32) -> bool;
    /// The speaking player's name, for the texts that name them.
    fn player_name(&self) -> String;
    /// The account the session is for.
    fn account(&self) -> [u8; 16];
    /// The folder the server's logs are written to, for a command that writes a file.
    fn logs_dir(&self) -> std::path::PathBuf;
    /// The time now, as a file's name holds it.
    fn timestamp(&self) -> String;
    /// Send one system line to this session's client.
    fn send_sys_line(&mut self, line: &str);
    /// Send one line that refuses something.
    fn send_error_line(&mut self, line: &str) {
        self.send_sys_line(line);
    }
    /// Say a line on a channel, by the mark the client puts before it: `!` All, `#` Team, `$` Trade.
    fn speak(&mut self, marker: char, text: &str);
    /// Send a whisper: the character's name, a comma, and the words.
    fn whisper(&mut self, text: &str);
    /// Run `work` on the speaking player's body; `false` when the session has none.
    fn with_player(&mut self, work: &mut dyn FnMut(&mut Agent)) -> bool;
    /// Run `work` on the running copy the player is in, with the player's own body and the selected one -
    /// its own when nothing is selected (`getSelectedUnit`, `Chat.cpp:395-406`); `false` when the player is
    /// in no copy.
    fn with_selected_body(&mut self, _work: &mut SelectedBody<'_>) -> bool {
        false
    }
    /// Send whole frames to this session's client.
    fn send_frames(&mut self, frames: Vec<Vec<u8>>, what: &str);
    /// Start a transfer to the map a player typed (the travel family's own machinery).
    fn teleport(&mut self, destination: &str);
    /// Resign: the player dies, and its party is defeated once every member has resigned. Every outcome is
    /// answered by the session, as with `teleport`.
    fn resign(&mut self) {}
    /// Open the Guild Registration window.
    fn register_guild(&mut self) {}
    /// The player's experience, level and skill points.
    fn progress(&self) -> crate::characters::experience::Progress {
        Default::default()
    }
    /// Set the player's total experience, and answer what it then has.
    fn set_experience(&mut self, _total: u32) -> Result<crate::characters::experience::Progress, String> {
        Err("This session has no character.".to_string())
    }
    /// Write a line to the server's log, about this session.
    fn log(&mut self, line: &str);
    /// The account id, the player and where it stands, for the GM log (`LogCommandUsage`).
    fn usage_context(&mut self) -> String;
}

enum Speaker<'a> {
    /// An in-game player (`ChatHandler(WorldSession*)`).
    Session(&'a mut dyn ChatSession),
    /// The console, the control endpoint and anything else without a session
    /// (`CliHandler(void* callbackArg, Print* zprint)`).
    Console(&'a mut dyn FnMut(&str)),
}

/// One command line's handler.
pub struct ChatHandler<'a> {
    world: &'a World,
    speaker: Speaker<'a>,
    sent_error_message: bool,
}

impl<'a> ChatHandler<'a> {
    /// A handler for a player's line (`ChatHandler(WorldSession* session)`).
    pub fn new(world: &'a World, session: &'a mut dyn ChatSession) -> Self {
        Self {
            world,
            speaker: Speaker::Session(session),
            sent_error_message: false,
        }
    }

    /// A console handler that prints through `print` (`CliHandler`, `Chat.h:255-277`).
    pub fn console(world: &'a World, print: &'a mut dyn FnMut(&str)) -> Self {
        Self {
            world,
            speaker: Speaker::Console(print),
            sent_error_message: false,
        }
    }

    /// The world the command runs against.
    pub fn world(&self) -> &'a World {
        self.world
    }

    /// Whether there is no session: the console (`ChatHandler::IsConsole`, `Chat.h:240`).
    pub fn is_console(&self) -> bool {
        matches!(self.speaker, Speaker::Console(_))
    }

    /// The speaker's session, when there is one (`GetSession`).
    pub fn session(&mut self) -> Option<&mut (dyn ChatSession + 'a)> {
        match &mut self.speaker {
            Speaker::Session(session) => Some(&mut **session),
            Speaker::Console(_) => None,
        }
    }

    /// `HasPermission` (`Chat.cpp:58-63`): the console holds every permission, a session its own.
    pub fn has_permission(&self, permission_id: u32) -> bool {
        match &self.speaker {
            Speaker::Console(_) => true,
            Speaker::Session(session) => session.has_permission(permission_id),
        }
    }

    /// `IsAvailable` (`Chat.cpp:52-56`): the console has every level, a session its own.
    pub fn is_available(&self, level: u32) -> bool {
        match &self.speaker {
            Speaker::Console(_) => true,
            Speaker::Session(session) => session.security().level() >= level,
        }
    }

    /// Whether the speaker's level is below the target's, answering the refusal when it is
    /// (`ChatHandler::HasLowerSecurityAccount`, `Chat.cpp:84-111`). The console is never lower.
    ///
    /// `GM.LowerSecurity` with RBAC 47 is the reference's exemption; neither exists here, so the check
    /// is the plain comparison: lower, or not higher when `strong`.
    pub fn has_lower_security(&mut self, target: AccountTypes, strong: bool) -> bool {
        let mine = match &self.speaker {
            Speaker::Console(_) => return false,
            Speaker::Session(session) => session.security(),
        };
        if mine < target || (strong && mine <= target) {
            self.send_error_message(language::LANG_YOURS_SECURITY_IS_LOW);
            return true;
        }
        false
    }

    /// Send a text, one system line per `\n` (`ChatHandler::SendSysMessage`, `Chat.cpp:168-192`);
    /// the console prints it and a line end (`CliHandler::SendSysMessage`, `Chat.cpp:903-907`).
    pub fn send_sys_message(&mut self, text: &str) {
        self.send_lines(text, |session, line| session.send_sys_line(line));
    }

    fn send_lines(&mut self, text: &str, send: impl Fn(&mut dyn ChatSession, &str)) {
        match &mut self.speaker {
            Speaker::Session(session) => {
                // AzerothCore's help rows end their lines with `\r\n`; the WoW client ignores the `\r`,
                // and this client is not sent it.
                for line in text.split('\n') {
                    send(&mut **session, line.strip_suffix('\r').unwrap_or(line));
                }
            }
            Speaker::Console(print) => {
                print(&crate::chat::markup::plain(text));
                print("\r\n");
            }
        }
    }

    /// A formatted text (`PSendSysMessage` with an `AcoreStrings` id).
    pub fn psend_sys_message(&mut self, template: &str, values: &[&dyn std::fmt::Display]) {
        self.send_sys_message(&language::format(template, values));
    }

    /// Send a text and mark the command as failed (`SendErrorMessage`, `Chat.cpp:224-234`).
    pub fn send_error_message(&mut self, text: &str) {
        self.send_lines(text, |session, line| session.send_error_line(line));
        self.set_sent_error_message(true);
    }

    /// A formatted error.
    pub fn psend_error_message(&mut self, template: &str, values: &[&dyn std::fmt::Display]) {
        self.send_error_message(&language::format(template, values));
    }

    /// Whether the command answered an error (`HasSentErrorMessage`).
    pub fn has_sent_error_message(&self) -> bool {
        self.sent_error_message
    }

    /// Set or clear the error mark (`SetSentErrorMessage`).
    pub fn set_sent_error_message(&mut self, value: bool) {
        self.sent_error_message = value;
    }

    /// The name a text gives the player a command acts on (`GetNameLink`), as a link.
    pub fn name_link(&mut self) -> String {
        self.session()
            .map(|session| crate::chat::markup::player_link(&session.player_name()))
            .unwrap_or_default()
    }

    /// Whether there is a selected player (`getSelectedPlayer() != nullptr`). With no recorded
    /// target, it is the speaker, which the console does not have (`Chat.cpp:382-393`).
    pub fn has_selected_player(&mut self) -> bool {
        let mut found = false;
        if let Some(session) = self.session() {
            found = session.with_player(&mut |_| {});
        }
        found
    }

    /// Run `work` on the selected player's body (`getSelectedPlayer()`), answering whether there was one.
    pub fn with_selected_player(&mut self, work: &mut dyn FnMut(&mut Agent)) -> bool {
        match self.session() {
            Some(session) => session.with_player(work),
            None => false,
        }
    }

    /// Run `work` on the copy, the speaker's body and the selected one, when the speaker may: a player of a
    /// higher level is refused (`HasLowerSecurity`). Answers what `work` did, `None` when it did not run and
    /// the speaker was told why.
    pub fn with_selected_body<T>(
        &mut self,
        work: impl FnOnce(&mut crate::districts::RunningCopy, u32, u32, &crate::combat::Laws<'_>) -> T,
    ) -> Option<T> {
        let mine = self.session().map(|session| session.security());
        let (mut work, mut answer, mut higher) = (Some(work), None, false);
        if let Some(session) = self.session() {
            session.with_selected_body(&mut |copy, me, target, laws| {
                higher = me != target && copy.security_of(target) > mine;
                if let Some(work) = work.take_if(|_| !higher) {
                    answer = Some(work(copy, me, target, laws));
                }
            });
        }
        if answer.is_none() {
            self.send_error_message(match higher {
                true => language::LANG_YOURS_SECURITY_IS_LOW,
                false => language::LANG_SELECT_CHAR_OR_CREATURE,
            });
        }
        answer
    }

    /// The selected player's security level, for `HasLowerSecurity(target)`. The selection is the
    /// speaker (module comment), so it is the speaker's own.
    pub fn selected_player_security(&mut self) -> Option<AccountTypes> {
        self.session().map(|session| session.security())
    }

    /// Whether the player a command acted on must be told separately (`needReportToTarget`,
    /// `Chat.cpp:872-876`): when it is not the speaker. The selection is the speaker, so never.
    pub fn need_report_to_target(&self) -> bool {
        false
    }

    /// A player's command line: `/` already taken off by the chat family, so this is the reference's
    /// `ParseCommands` after the marker check (`Chat.cpp:250-271`).
    ///
    /// AzerothCore's marker is `.` or `!`; this client's is `/`, and the chat family has read it as
    /// the line's channel. The reference's other three refusals are kept: a line of the marker alone,
    /// a doubled marker, and a separator straight after the marker are not commands. Answers whether
    /// the line was taken as a command.
    pub fn parse_commands(&mut self, text: &str) -> bool {
        if text.is_empty() || text.starts_with('/') || text.starts_with(' ') {
            return false;
        }
        self.parse_commands_text(text)
    }

    /// The console's `ParseCommands`: a line with or without a leading `.` or `!`
    /// (`CliHandler::ParseCommands`, `Chat.cpp:909-919`) - and `/`, this client's marker.
    pub fn parse_commands_cli(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let text = text
            .strip_prefix('.')
            .or_else(|| text.strip_prefix('!'))
            .or_else(|| text.strip_prefix('/'))
            .unwrap_or(text);
        self.parse_commands_text(text)
    }

    /// `_ParseCommands` (`Chat.cpp:236-248`): run it, or answer that it does not exist.
    ///
    /// AzerothCore answers a player who may not see commands by letting the line be spoken
    /// (`AllowPlayerCommands = 0`); its default is `1` (`worldserver.conf.dist:1486`), which answers
    /// the error, and that default is what this tree does.
    fn parse_commands_text(&mut self, text: &str) -> bool {
        let world = self.world;
        if world.commands().try_execute_command(self, text) {
            return true;
        }
        self.psend_error_message(language::LANG_CMD_INVALID, &[&crate::chat::markup::escape(text)]);
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A session a test drives: a body, the lines it was sent, and a level.
    pub(crate) struct TestSession {
        pub security: AccountTypes,
        pub permissions: std::collections::BTreeSet<u32>,
        pub agent: Option<Agent>,
        pub lines: Vec<String>,
        pub frames: Vec<Vec<u8>>,
        pub teleports: Vec<String>,
        pub logs: Vec<String>,
    }

    impl TestSession {
        pub(crate) fn new(security: AccountTypes, agent: Option<Agent>) -> Self {
            Self {
                security,
                permissions: std::collections::BTreeSet::new(),
                agent,
                lines: Vec::new(),
                frames: Vec::new(),
                teleports: Vec::new(),
                logs: Vec::new(),
            }
        }
    }

    impl ChatSession for TestSession {
        fn security(&self) -> AccountTypes {
            self.security
        }
        fn has_permission(&self, permission_id: u32) -> bool {
            self.permissions.contains(&permission_id)
        }
        fn player_name(&self) -> String {
            "Tester".into()
        }
        fn account(&self) -> [u8; 16] {
            [0; 16]
        }
        fn logs_dir(&self) -> std::path::PathBuf {
            std::env::temp_dir()
        }
        fn timestamp(&self) -> String {
            "now".into()
        }
        fn send_sys_line(&mut self, line: &str) {
            self.lines.push(line.to_string());
        }
        fn speak(&mut self, marker: char, text: &str) {
            self.lines.push(format!("{marker}{text}"));
        }
        fn whisper(&mut self, text: &str) {
            self.lines.push(format!("\"{text}"));
        }
        fn with_player(&mut self, work: &mut dyn FnMut(&mut Agent)) -> bool {
            match self.agent.as_mut() {
                Some(agent) => {
                    work(agent);
                    true
                }
                None => false,
            }
        }
        fn send_frames(&mut self, frames: Vec<Vec<u8>>, _what: &str) {
            self.frames.extend(frames);
        }
        fn teleport(&mut self, destination: &str) {
            self.teleports.push(destination.to_string());
        }
        fn log(&mut self, line: &str) {
            self.logs.push(line.to_string());
        }
        fn usage_context(&mut self) -> String {
            "Player: Tester".into()
        }
    }

    #[test]
    fn the_console_holds_every_level_and_is_never_lower() {
        let world = World::new(1);
        let mut printed = String::new();
        let mut print = |text: &str| printed.push_str(text);
        let mut handler = ChatHandler::console(&world, &mut print);
        assert!(handler.is_console());
        assert!(handler.is_available(AccountTypes::Console.level()));
        assert!(!handler.has_lower_security(AccountTypes::Console, true));
    }

    #[test]
    fn a_player_holds_its_own_level_and_a_line_per_newline() {
        let world = World::new(1);
        let mut session = TestSession::new(AccountTypes::Player, None);
        let mut handler = ChatHandler::new(&world, &mut session);
        assert!(handler.is_available(0));
        assert!(!handler.is_available(2));
        assert!(handler.has_lower_security(AccountTypes::GameMaster, false));
        assert!(handler.has_sent_error_message());
        handler.send_sys_message("one\ntwo");
        assert_eq!(
            session.lines,
            ["You have low security level for this.", "one", "two"]
        );
    }
}
