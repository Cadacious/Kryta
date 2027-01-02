//! `game/Chat/` - the reference's `src/server/game/Chat/`: the channel rule, and the command surface.
//!
//! What a player types into a chat line arrives as `GAME_CMSG_SEND_CHAT_MESSAGE` (`0x8064`); the first
//! unit of its text is the marker that decides what happens - `!` speaks on the all channel, `#` on the
//! group channel, `$` on trade, `"` whispers, `/` starts a command or an emote, and GWPS drops `@` and `%` and
//! refuses the rest (`GmChat.c`, as the working implementation ports it at
//! `ASURA/crates/asura-world/src/chat.rs:193-353`). The connection reads that frame; this module holds
//! the alias rule and the answer `/maps` prints.
//!
//! **Commands are AzerothCore's tree.** A command is declared by a command script in
//! `scripts/src/Commands/` (AzerothCore's `cs_*.cpp`), loaded into one tree
//! ([`chat_commands::CommandMap`], AzerothCore's `ChatCommand.cpp`), and given its help text and
//! security level by `config/flavors/<flavor>/Server/commands.json` (AzerothCore's `command` table).
//! Chat, the console and the control endpoint all run a line through the same tree with a
//! [`chat_handler::ChatHandler`] (`docs/decisions/0011-the-command-surface-is-content.md`).

#[path = "Chat.rs"]
pub mod chat_handler;

#[path = "ChatCommands/mod.rs"]
pub mod chat_commands;

#[path = "Language.rs"]
pub mod language;

#[path = "Markup.rs"]
pub mod markup;

#[path = "Rules.rs"]
pub mod rules;

#[path = "Whispers.rs"]
pub mod whispers;

use crate::maps::synonyms::Synonyms;
use crate::world::MapEntry;

/// What `/maps` produces: the lines GWPS would put on the chat channel, and the table it puts
/// in its log. Two shapes, because GWPS has two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedMaps {
    /// The chat half, wrapped the way GWPS wraps it. Printed, never sent
    /// (`chat.rs:288-324`).
    pub chat: Vec<String>,
    /// The table the log gets: how many maps, then one row for each.
    pub table: Vec<String>,
}

/// How a map alias is compared: lower case, runs of spaces collapsed. GWPS's own rule for
/// `/tp` (`GmCommand_ToAscii`), as the working implementation writes it (`chat.rs:115-120`). An apostrophe
/// is left out as well: the game writes "Lion's Arch" and the map records "Lions Arch".
pub fn alias_key(text: &str) -> String {
    text.to_lowercase()
        .replace('\'', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The map `/tp` reaches: by its number, by its own name, or by one of its synonyms
/// ([`crate::maps::synonyms`]), in that order; failing those, the first map with the typed text in a name
/// or a synonym, as AzerothCore finds a place (`ObjectMgr::GetGameTele`, `ObjectMgr.cpp:9797-9818`). A map
/// this world can load goes before one it cannot.
///
/// GWPS's `/tp` knows a fixed table of names. Here a map's names are its own content (owner, 2026-12-29).
/// The creation instance is not a place and is never answered.
pub fn find_map<'a>(argument: &str, maps: &'a [MapEntry], synonyms: &Synonyms) -> Option<&'a MapEntry> {
    let wanted = alias_key(argument);
    if wanted.is_empty() {
        return None;
    }
    let places = || maps.iter().filter(|map| !map.is_creation());
    if let Ok(id) = wanted.parse::<u32>() {
        return places().find(|map| map.id == id);
    }
    places().find(|map| map.alias() == wanted).or_else(|| {
        let id = synonyms.find(&wanted)?;
        places().find(|map| map.id == id)
    })
    .or_else(|| {
        let has = |map: &&MapEntry| {
            map.alias().contains(&wanted) || synonyms.of(map.id).iter().any(|name| alias_key(name).contains(&wanted))
        };
        places().filter(|map| map.is_hostable()).find(has).or_else(|| places().find(has))
    })
}

/// `/maps`: every map `/tp` reaches, with its number, its name and its synonyms.
///
/// GWPS's command has two outputs (`GmCommand_ListTargets`, as `ASURA/crates/asura-world/src/chat.rs:41-102`
/// ports it), and both are kept: the **chat** half, comma-separated and wrapped its way, and the **table**
/// for the log. Only maps this world hosts and has an entry point for are listed, so nothing is offered that
/// `/tp` would refuse.
pub fn maps_answer(maps: &[MapEntry], spawns: &[crate::maps::MapSpawn], synonyms: &Synonyms) -> MappedMaps {
    let mut places: Vec<&MapEntry> = maps
        .iter()
        .filter(|map| map.is_hostable() && !map.is_creation())
        .filter(|map| spawns.iter().any(|spawn| spawn.map_id == map.id))
        .collect();
    places.sort_by_key(|map| map.id);

    // The chat line, split the way GWPS splits it: `100 <= used + needed` starts a continuation
    // line indented by six spaces, each entry followed by a comma.
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::from("Maps:");
    let mut table = vec![format!("Teleport targets ({} maps):", places.len())];
    for map in &places {
        let mut entry = format!("{} {}", map.id, map.name);
        for synonym in synonyms.of(map.id) {
            entry.push_str(" = ");
            entry.push_str(synonym);
        }
        table.push(format!("  /tp {entry}"));
        if 100 <= current.len() + entry.len() + 3 {
            lines.push(current);
            current = String::from("      ");
        }
        current.push_str(&format!(" {entry},"));
    }
    lines.push(current);
    if let Some(first) = places.first() {
        lines.push(format!("Use: /tp <number or name>, e.g. /tp {}", first.id));
    }
    MappedMaps { chat: lines, table }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::map_kind;

    fn map(id: u32, kind: u8, name: &str) -> MapEntry {
        MapEntry {
            id,
            kind: Some(kind),
            file_id: 1,
            name: name.to_string(),
            instance_value: None,
            name_id: None,
        }
    }

    /// One entry point for each of the maps.
    fn points(maps: &[MapEntry]) -> Vec<crate::maps::MapSpawn> {
        maps.iter()
            .map(|map| crate::maps::MapSpawn { map_id: map.id, index: 0, x: 0.0, y: 0.0, plane: 0, angle: None })
            .collect()
    }

    fn synonyms(map_id: u32, name: &str) -> Synonyms {
        let mut synonyms = Synonyms::default();
        synonyms.hold(map_id, std::path::Path::new("."), vec![name.to_string()]);
        synonyms
    }

    /// A place `/tp` would refuse is not offered: no entry point, no file to host it from, or the creation
    /// instance.
    #[test]
    fn a_map_that_cannot_be_reached_is_not_listed() {
        let mut maps = vec![
            map(146, map_kind::EXPLORABLE, "Lakeside County"),
            map(148, map_kind::OUTPOST, "Ascalon City (pre-Searing)"),
            map(787, map_kind::OUTPOST, "Map 787"),
            map(0, map_kind::CREATION, "Character creation"),
        ];
        maps[2].file_id = 0;
        let answer = maps_answer(&maps, &points(&maps[1..]), &synonyms(148, "ascalon"));
        assert_eq!(
            answer.chat,
            ["Maps: 148 Ascalon City (pre-Searing) = ascalon,", "Use: /tp <number or name>, e.g. /tp 148"]
        );
        assert_eq!(answer.table, ["Teleport targets (1 maps):", "  /tp 148 Ascalon City (pre-Searing) = ascalon"]);
    }

    /// `GmCommand_ToAscii`'s rule, on the three shapes it is asked about.
    #[test]
    fn an_alias_is_lower_case_with_single_spaces() {
        assert_eq!(alias_key("Lakeside County"), "lakeside county");
        assert_eq!(alias_key("  lakeside   county "), "lakeside county");
        assert_eq!(alias_key("ASCALON"), "ascalon");
        assert_eq!(alias_key("   "), "");
    }

    #[test]
    fn a_map_is_found_by_its_number_its_name_or_a_synonym() {
        let maps = vec![
            map(19, map_kind::OUTPOST, "Sanctum Cay  outpost"),
            map(0, map_kind::CREATION, "Character creation"),
        ];
        let synonyms = synonyms(19, "Sanctum Cay");
        for typed in ["19", "sanctum cay outpost", "  Sanctum   CAY ", "sanctum"] {
            assert_eq!(find_map(typed, &maps, &synonyms).map(|map| map.id), Some(19), "{typed}");
        }
        for typed in ["", "20", "sanctuary", "0", "character creation"] {
            assert!(find_map(typed, &maps, &synonyms).is_none(), "{typed}");
        }
    }

    #[test]
    fn a_part_of_a_name_finds_the_first_map_this_world_can_load() {
        let mut maps = vec![
            map(7, map_kind::OUTPOST, "Lions Arch Keep"),
            map(19, map_kind::OUTPOST, "Sanctum Cay outpost"),
            map(55, map_kind::OUTPOST, "Lions Arch"),
            map(808, map_kind::OUTPOST, "Lions Arch - Halloween"),
        ];
        maps[0].file_id = 0;
        let found = |typed: &str| find_map(typed, &maps, &synonyms(19, "The Cay")).map(|map| map.id);
        assert_eq!(found("Sanctum Cay"), Some(19));
        assert_eq!(found("the ca"), Some(19), "a part of a synonym");
        assert_eq!(found("Lion's Arch"), Some(55), "a whole name goes before a part");
        assert_eq!(found("lion"), Some(55), "a map that can be loaded goes first");
        assert_eq!(found("keep"), Some(7), "one that cannot is still named, so the refusal can say so");
    }

    /// The chat half wraps at GWPS's own point: `100 <= used + needed` starts a continuation line indented
    /// by six spaces.
    #[test]
    fn the_chat_half_wraps_the_way_the_reference_wraps_it() {
        let maps: Vec<MapEntry> = (1..12).map(|id| map(id, map_kind::OUTPOST, "Somewhere New")).collect();
        let answer = maps_answer(&maps, &points(&maps), &Synonyms::default());
        assert!(answer.chat.len() > 2);
        assert!(answer.chat[0].starts_with("Maps: 1 Somewhere New,"));
        for line in &answer.chat[1..answer.chat.len() - 1] {
            assert!(line.starts_with("      "), "{line} is not a continuation");
            assert!(line.len() <= 100);
        }
    }
}
