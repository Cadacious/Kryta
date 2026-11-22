//! The chat family: `GAME_CMSG_SEND_CHAT_MESSAGE` (`0x8064`), a spoken line or one of GWPS's
//! own commands.
//!
//! Reference: `src/server/game/Handlers/ChatHandler.cpp`, which reads the message, applies the language
//! and command gates, and calls into the chat object. The behaviour is the GameServer's, ported whole:
//! `research/OpenTyria/code/OpenTyria/GmChat.c:183-210` (`GameSrv_HandleChatMessage`) for the channel
//! rule, `:163-181` (`GameSrv_HandleLocalMessage`) for a spoken line, `:145-161`
//! (`GameSrv_HandleChatCommand`) for a command and `:116-143` (`GameSrv_SendInvalidCommand`) for the
//! answer. The command table and the answers are `game/src/Chat/`; a command that teleports ends in
//! `answer_teleport_command`, which is the travel family's (`Handlers/TravelHandler.rs`).
//!
//! **A line is a pair and it is sent.** The text body (`0x005D`, fragmented at 121 units and wrapped as
//! the coded string the client parses) then exactly one commit tag: `0x0061` for a player's line,
//! `0x005E` for one the server composed. A lone body renders nothing, and the client renders no local
//! copy of a typed line either, so the echo is the only render path
//! (`research/Rurik/studies/chat/FINDINGS.md:263-268`). `docs/decisions/0012-chat-text-is-sent.md`
//! records why the guessed table this family carried before is wrong.

use common::logging::LogLevel;

use crate::scripting::ChatTarget;
use crate::chat::markup;
use crate::server::packets::agent_packets::agent_property_update_int;
use crate::server::packets::chat_packets;
use crate::server::world_session::{CharacterSheet, Connection, WorldSession};

impl WorldSession {
    /// `GAME_CMSG_SEND_CHAT_MESSAGE` (`0x8064`): the client speaks.
    ///
    /// The frame is `{agent u32, text String16}` - the table's own field list
    /// (`ASURA/docs/reference/client-protocol.md:920-926`), which is why the text's count sits four
    /// bytes in - and the **first unit of the text is the channel**: `!` all, `#` group, `$` trade,
    /// `/` a command or an emote, `"` a whisper, `@`/`%` dropped as GWPS drops them, and anything else
    /// refused (`GmChat.c:193-207`).
    pub(crate) fn answer_chat_message(
        &self,
        state: &mut Connection,
        peer: &str,
        message: &[u8],
        sheet: &CharacterSheet,
    ) {
        let body = &message[2..];
        if body.len() < 6 {
            self.say(
                LogLevel::Warn,
                format!(
                    "Gameplay connection from {peer}: a chat line is {} bytes and carries no text; it cannot be read.",
                    message.len()
                ),
            );
            return;
        }
        let units = u16::from_le_bytes([body[4], body[5]]) as usize;
        let text: Vec<u16> = (0..units)
            .map(|index| {
                let at = 6 + index * 2;
                u16::from_le_bytes([
                    body.get(at).copied().unwrap_or(0),
                    body.get(at + 1).copied().unwrap_or(0),
                ])
            })
            .collect();
        let Some(channel) = text.first().copied() else {
            // An empty message, which GWPS drops.
            return;
        };
        let spoken: String = char::decode_utf16(text[1.min(text.len())..].iter().copied())
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();

        match u8::try_from(channel).unwrap_or(0) as char {
            marker @ ('!' | '#' | '$') => self.speak(state, peer, sheet, marker, &spoken),
            '"' => self.whisper(state, peer, sheet, &spoken),
            '/' => {
                // A command: AzerothCore's `ChatHandler(session).ParseCommands(msg)`
                // (`Handlers/ChatHandler.cpp:302-308`), with `/` - this client's marker, read above as
                // the channel - in place of AzerothCore's `.` and `!`. The commands are the command
                // scripts' (`scripts/src/Commands/`), with the flavor's help and levels laid over them
                // (`docs/decisions/0011-the-command-surface-is-content.md`). There is no match on a
                // command here.
                self.log_chat("chat.command", || format!("Player {} types: /{spoken}", sheet.name));
                // The text comes back in the answers, so it is held to a spoken line's rule.
                if !chat_packets::valid_user_message(&text[1.min(text.len())..]) {
                    return;
                }
                // An emote is a word of the flavor's `chat.json`, and any account may use one.
                if let Some(emote) = self.world.chat().and_then(|rules| rules.emote(spoken.split(' ').next()?)) {
                    self.perform_emote(state, peer, emote);
                    return;
                }
                // Above a player's level the chat is a console: the line typed is shown, and every line
                // is answered. A player's client shows what retail's does
                // (`docs/decisions/0011-the-command-surface-is-content.md`).
                let console = state.security > common::common::AccountTypes::Player;
                if console {
                    let echo = markup::escape(&format!("> /{spoken}"));
                    self.send_server_line(state, peer, &markup::colour(markup::ECHO_COLOUR, &echo));
                }
                let world = std::sync::Arc::clone(&self.world);
                let mut line = ChatLine { session: self, state, peer, sheet, answered: false };
                let mut handler = crate::chat::chat_handler::ChatHandler::new(&world, &mut line);
                if !handler.parse_commands(&spoken) {
                    self.say(
                        LogLevel::Debug,
                        format!("Gameplay connection from {peer}: {spoken:?} is not a command line."),
                    );
                    if console {
                        self.answer_error(state, peer, "Not a command. /commands lists them.");
                    }
                } else if console && !line.answered {
                    self.answer_line(state, peer, "Done.");
                }
            }
            other => {
                // `@` and `%` are ignored by GWPS; anything else it refuses (`GmChat.c:195-206`).
                self.say(
                    LogLevel::Debug,
                    format!("Gameplay connection from {peer}: a line on channel {other:?} is not carried."),
                );
                if matches!(other, '@' | '%') && state.security > common::common::AccountTypes::Player {
                    self.answer_error(state, peer, "This server has no guilds yet, so guild and alliance chat reach nobody.");
                }
            }
        }
    }

    /// A line on All, Team or Trade: `!`, `#` or `$`.
    ///
    /// All and Trade are told to everyone in the copy, the speaker included: GWPS broadcasts the body and
    /// the tag (`GmChat.c:176-177`), and the speaker's own client shows nothing unless it is told. A Team
    /// line goes to the members of the party who are in the map (`Parties/mod.rs`). Then the notice, when
    /// nobody else heard it, or the throttle's refusal in place of the line (`Chat/Rules.rs`).
    fn speak(&self, state: &mut Connection, peer: &str, sheet: &CharacterSheet, marker: char, spoken: &str) {
        // The body is the coded string the client parses, so a terminator in the text would end it early:
        // GWPS refuses it (`GmText.c:32-41`, `GmText_ValidateUserMessage`).
        if spoken.is_empty() || !chat_packets::valid_user_message(&spoken.encode_utf16().collect::<Vec<_>>()) {
            return;
        }
        let (channel, target) = match marker {
            '#' => (chat_packets::CHANNEL_GROUP, ChatTarget::Party),
            '$' => (chat_packets::CHANNEL_TRADE, ChatTarget::Channel("Trade")),
            _ => (chat_packets::CHANNEL_ALL, ChatTarget::Say),
        };
        let Some(player) = self.player_tag(state, peer) else {
            return;
        };
        // `Player::UpdateSpeakTime` (`Player.cpp`): an account with the permission is not counted.
        if let Some(rules) = self.world.chat()
            && !self.has_permission(state, crate::accounts::rbac::RBAC_PERM_SKIP_CHECK_CHAT_SPAM)
            && !state.speaker.admit(&rules.throttle, channel, std::time::Instant::now())
        {
            self.send(
                peer,
                &chat_packets::advisory_frames(&chat_packets::THROTTLE_REFUSAL, player),
                "a line refused by the throttle",
            );
            return;
        }
        if !self.may_speak(sheet, target, spoken) {
            return;
        }
        let mut frames = chat_packets::all_chat_frames(spoken);
        frames.push(chat_packets::chat_message_local(player, channel));
        let mut alone = true;
        if let Some(copy) = self.my_copy(state)
            && let Ok(copy) = copy.lock()
        {
            let me = state.player_id();
            let mut heard_by = copy.player_ids();
            if channel == chat_packets::CHANNEL_GROUP {
                heard_by = copy.parties.party_of(me).map(|party| party.present()).unwrap_or_default();
            }
            heard_by.retain(|player| *player != me);
            alone = heard_by.is_empty();
            for player in heard_by {
                copy.tell_player(player, &frames);
            }
        }
        let kind = self.world.maps().iter().find(|map| map.id == state.map_id()).and_then(|map| map.kind);
        if let Some(notice) = crate::chat::rules::notice_after(kind, channel, alone) {
            frames.extend(chat_packets::advisory_frames(notice, player));
        }
        self.send(peer, &frames, "a spoken line");
    }

    /// `sScriptMgr->OnPlayerCanUseChat` (`Player.cpp:9594`, `ChatHandler.cpp:466`, `:600`): the chat log is one
    /// of its scripts (`scripts/src/World/chat_log.rs`).
    fn may_speak(&self, sheet: &CharacterSheet, target: ChatTarget<'_>, spoken: &str) -> bool {
        self.world.scripts().lock().is_ok_and(|scripts| {
            scripts.on_player_can_use_chat(&self.world, self.log(), &sheet.name, target, spoken)
        })
    }

    /// `WorldSession::HasPermission` (`WorldSession.cpp:1693-1702`): the permissions are loaded on the first
    /// question and kept for the connection.
    fn has_permission(&self, state: &Connection, permission_id: u32) -> bool {
        state
            .rbac
            .get_or_init(|| self.load_permissions(state))
            .has_permission(permission_id)
    }

    /// A whisper: `"name,words` from the chat's whisper tab, or `/whisper name, words`.
    ///
    /// The sender is answered on this connection by `0x000E`, once for every whisper
    /// (`recordings/client/feature/chat/whisper.jsonl` seq 985-991 and three more): its own copy, or that the
    /// player is not online. The receiver is told on its login connection, wherever it is (R107), which
    /// the login program does from the row written here (`Chat/Whispers.rs`). The parts are read as
    /// Preforged reads them (`research/preforged-source/src/runtime/gw_chat_commands.h:70-81`).
    ///
    /// **Ported thin:** a player on another world, or between two maps, counts as not online, and the
    /// answers for a player who is away or does not want to be disturbed wait for the friends list.
    fn whisper(&self, state: &mut Connection, peer: &str, sheet: &CharacterSheet, line: &str) {
        let (name, text) = line.split_once(',').unwrap_or((line, ""));
        let (name, text) = (name.trim(), text.trim());
        if name.is_empty()
            || text.is_empty()
            || name.encode_utf16().count() > 19
            || !chat_packets::valid_user_message(&line.encode_utf16().collect::<Vec<_>>())
        {
            self.answer_error(state, peer, "Usage: /whisper <character name>, <message>");
            return;
        }
        let Some(receiver) = self.world.find_player_by_name(name) else {
            let answer = chat_packets::chat_text(chat_packets::TEXT_NOT_ONLINE, name, "");
            self.send(peer, &[answer], "a whisper to a player who is not online");
            return;
        };
        if !self.may_speak(sheet, ChatTarget::Whisper(&receiver.name), text) {
            return;
        }
        let whisper = crate::chat::whispers::Whisper { sender: sheet.name.clone(), text: text.to_string() };
        let sent = match self.login.as_ref() {
            Some(login) => crate::chat::whispers::DatabaseWhispers::new(std::sync::Arc::clone(login))
                .record(&receiver.account, &whisper),
            None => Err("this world has no login database".to_string()),
        };
        match sent {
            Ok(()) => {
                let answer = chat_packets::chat_text(chat_packets::TEXT_WHISPER_SENT, &receiver.name, text);
                self.send(peer, &[answer], "a whisper");
            }
            Err(error) => {
                self.say(LogLevel::Error, format!("Gameplay connection from {peer}: a whisper was not sent: {error}"));
                self.answer_error(state, peer, "The whisper was not sent: the server could not pass it on.");
            }
        }
    }

    /// An emote: its chat line, then the animation, to everyone in the map (R112), and to the emoting player
    /// that it is held by it.
    ///
    /// `recordings/client/feature/chat/commands-and-emote.jsonl`: `/dance` is answered by `0x005D`
    /// [`#1693`, `0x010D`, player] + `0x005E` [player, 6] (seq 804-805), `0x009F` [`0x1C`, agent, the
    /// animation] (seq 806) and `0x009F` [8, agent, 1] (seq 807); `/bow` the same with `#1687` and
    /// property `0x16` (seq 1482-1485). Retail sent the two `0x009F` 100-150 ms after the line; they are
    /// sent with it here, in the recorded order. The others are told the line
    /// (`creation-armor-head-hidden-from-login-unfiltered.jsonl` seq 5886-5887) and the animation
    /// (`pre-searing-load.jsonl` seq 14), and never property 8, which no recording has for another player.
    fn perform_emote(&self, state: &mut Connection, peer: &str, emote: &crate::chat::rules::Emote) {
        let (Some(player), Some(rules)) = (self.player_tag(state, peer), self.world.chat()) else {
            return;
        };
        let Some(agent) = self.with_agent(state, |agent| agent.agent_id) else {
            return;
        };
        let property = if emote.held {
            chat_packets::PROPERTY_ANIMATION_LOOPED
        } else {
            chat_packets::PROPERTY_ANIMATION
        };
        let mut frames = chat_packets::emote_line_frames(emote.text_id, player);
        frames.extend(emote.animation.map(|animation| agent_property_update_int(property, agent, animation)));
        self.tell_others(state, &frames);
        if let Some(animation) = emote.animation {
            let now = std::time::Instant::now();
            frames.push(agent_property_update_int(chat_packets::PROPERTY_FREEZE_PLAYER, agent, 1));
            state.speaker.hold(crate::chat::rules::Holding {
                agent,
                ends_at: (!emote.held).then(|| now + rules.emote_once),
                repeat: emote.held.then(|| (animation, now + rules.emote_repeat)),
            });
        }
        self.send(peer, &frames, "an emote");
    }

    /// Frames for everyone else in this player's copy.
    fn tell_others(&self, state: &Connection, frames: &[Vec<u8>]) {
        if let Some(copy) = self.my_copy(state)
            && let Ok(copy) = copy.lock()
        {
            copy.broadcast(state.player_id(), frames);
        }
    }

    /// The player moved: an emote holding it ends with `0x009F` [8, agent, 0], before the move is answered
    /// (`commands-and-emote.jsonl` seq 1330 the client's `0x803D`, seq 1336 the release, seq 1338 the move's
    /// own answer). A click to walk (`0x803E`) ends it the same way, which no recording shows yet.
    pub(crate) fn end_emote_on_move(&self, state: &mut Connection, peer: &str) {
        if let Some(agent) = state.speaker.release() {
            let end = agent_property_update_int(chat_packets::PROPERTY_FREEZE_PLAYER, agent, 0);
            self.send(peer, &[end], "an emote's end");
        }
    }

    /// The emote's share of the map's clock: one that plays once ends when its time is up
    /// (`commands-and-emote.jsonl` seq 1545), answered as the frame for its player, and one that is held is
    /// told to the others again.
    pub(crate) fn run_emote(&self, state: &mut Connection) -> Option<Vec<u8>> {
        let rules = self.world.chat()?;
        let now = std::time::Instant::now();
        if let Some((agent, animation)) = state.speaker.repeat_due(now, rules.emote_repeat) {
            let again = agent_property_update_int(chat_packets::PROPERTY_ANIMATION_LOOPED, agent, animation);
            self.tell_others(state, &[again]);
        }
        let agent = state.speaker.release_due(now)?;
        Some(agent_property_update_int(chat_packets::PROPERTY_FREEZE_PLAYER, agent, 0))
    }

    /// A line for the chat log that no script hook carries: a command as it was typed, whoever typed it and
    /// whether or not it is taken, and what the server answered. AzerothCore logs only the commands that ran
    /// for an account above a player (`docs/decisions/0011-the-command-surface-is-content.md`).
    fn log_chat(&self, kind: &str, line: impl FnOnce() -> String) {
        if self.world.settings().chat_log {
            self.log().out(LogLevel::Info, kind, line());
        }
    }

    /// One line the server composed, on the wire and in the log.
    ///
    /// Reference: `GameSrv_SendInvalidCommand` (`GmChat.c:116-143`) - the body, then `0x005E` on
    /// `Channel_Global`. **One divergence, named:** GWPS broadcasts the body to every
    /// connection but sends the tag to the asker alone, which leaves an orphaned body in every other
    /// client's buffer; both frames go to the asker here, because an unanswered body is what the client
    /// silently holds (`Rurik/studies/chat/FINDINGS.md:49-50`).
    pub(crate) fn answer_line(
        &self,
        state: &mut Connection,
        peer: &str,
        text: &str,
    ) {
        let sent = self.send_server_line(state, peer, text);
        self.log_chat("chat.system", || {
            format!(
                "Player number {} is {}: {}",
                state.player_id(),
                if sent { "answered" } else { "not answered" },
                markup::plain(text)
            )
        });
        self.say(LogLevel::Debug, format!("Gameplay connection from {peer}: {}", markup::plain(text)));
    }

    /// A line that refuses something.
    pub(crate) fn answer_error(&self, state: &mut Connection, peer: &str, text: &str) {
        self.answer_line(state, peer, &markup::colour(markup::ERROR_COLOUR, text));
    }

    /// The pair on the wire, and whether it was sent.
    fn send_server_line(&self, state: &Connection, peer: &str, text: &str) -> bool {
        let Some(player) = self.player_tag(state, peer) else {
            return false;
        };
        let mut frames = chat_packets::all_chat_frames(&markup::ready(text));
        frames.push(chat_packets::chat_message_server(
            player,
            chat_packets::CHANNEL_GLOBAL,
        ));
        self.send(peer, &frames, "an answer")
    }

}

/// One command line's session: what AzerothCore's `ChatHandler` reaches through `m_session`, for the
/// connection the line arrived on.
struct ChatLine<'s> {
    session: &'s WorldSession,
    state: &'s mut Connection,
    peer: &'s str,
    sheet: &'s CharacterSheet,
    /// Whether the command has said anything.
    answered: bool,
}

impl crate::chat::chat_handler::ChatSession for ChatLine<'_> {
    /// The level the connection was made with (`WorldSession::GetSecurity`).
    fn security(&self) -> common::common::AccountTypes {
        self.state.security
    }

    fn has_permission(&self, permission_id: u32) -> bool {
        self.session.has_permission(self.state, permission_id)
    }

    fn player_name(&self) -> String {
        self.sheet.name.clone()
    }

    fn account(&self) -> [u8; 16] {
        self.state.account
    }

    fn logs_dir(&self) -> std::path::PathBuf {
        self.session.log().logs_dir()
    }

    fn timestamp(&self) -> String {
        common::logging::log_message::backup_suffix().replace(' ', "_")
    }

    /// One `CHAT_MSG_SYSTEM` line is this client's server-composed line (`answer_line`).
    fn send_sys_line(&mut self, line: &str) {
        self.answered = true;
        self.session.answer_line(self.state, self.peer, line);
    }

    fn send_error_line(&mut self, line: &str) {
        self.answered = true;
        self.session.answer_error(self.state, self.peer, line);
    }

    fn speak(&mut self, marker: char, text: &str) {
        self.answered = true;
        self.session.speak(self.state, self.peer, self.sheet, marker, text);
    }

    fn whisper(&mut self, text: &str) {
        self.answered = true;
        self.session.whisper(self.state, self.peer, self.sheet, text);
    }

    fn with_player(&mut self, work: &mut dyn FnMut(&mut crate::agents::Agent)) -> bool {
        self.session.with_agent(self.state, |agent| work(agent)).is_some()
    }

    fn with_selected_body(&mut self, work: &mut crate::chat::chat_handler::SelectedBody<'_>) -> bool {
        let selected = self.state.selected;
        let ran = self.session.in_copy(self.state, |copy, me, laws| {
            let target = selected.filter(|agent| copy.body(*agent).is_some()).unwrap_or(me);
            work(copy, me, target, laws);
        });
        ran.is_some()
    }

    fn send_frames(&mut self, frames: Vec<Vec<u8>>, what: &str) {
        self.session.send(self.peer, &frames, what);
    }

    fn teleport(&mut self, destination: &str) {
        // It answers every outcome itself, before the redirect.
        self.answered = true;
        self.session.answer_teleport_command(self.state, self.peer, self.sheet, destination);
    }

    fn resign(&mut self) {
        self.answered = true;
        self.session.resign(self.state, self.peer);
    }

    fn register_guild(&mut self) {
        self.answered = true;
        self.session.open_guild_registration(self.state, self.peer);
    }

    fn progress(&self) -> crate::characters::experience::Progress {
        self.state.progress.unwrap_or_else(|| self.sheet.progress())
    }

    fn set_experience(&mut self, total: u32) -> Result<crate::characters::experience::Progress, String> {
        self.session.set_experience(self.state, self.peer, self.sheet, total)
    }

    fn log(&mut self, line: &str) {
        // `LOG_GM(accountId, ...)`: the `commands.gm` logger, with the account for a file name's `%s`
        // (`ChatCommand.cpp:156-190`, `Log.h:164-165`).
        self.session.log().out_with_param(
            LogLevel::Info,
            "commands.gm",
            line,
            self.state.account_id.to_string(),
        );
    }

    fn usage_context(&mut self) -> String {
        format!(
            "Player: {} (Connection: {}) Map: {} Player id: {}",
            self.sheet.name,
            self.peer,
            self.state.map_id(),
            self.state.player_id()
        )
    }
}

impl WorldSession {
    /// This connection's player id as the chat tag carries it: `0x0061` and `0x005E` hold a `u16`
    /// (`research/OpenTyria/code/OpenTyria/GameMsg.h:591-595`, `msgdefs.info` `GAME_SMSG_0097`), and the
    /// ids each copy allocates start at one (`Districts/Running.rs`, `allocate_player`), so the
    /// bound holds. A connection that ever outgrew it is refused rather than truncated.
    fn player_tag(&self, state: &Connection, peer: &str) -> Option<u16> {
        let id = state.player_id();
        match u16::try_from(id) {
            Ok(tag) => Some(tag),
            Err(_) => {
                self.say(
                    LogLevel::Warn,
                    format!(
                        "Gameplay connection from {peer}: player id {id} does not fit the chat tag's 16 bits; nothing is sent."
                    ),
                );
                None
            }
        }
    }
}
