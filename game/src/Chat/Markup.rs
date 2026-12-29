//! The markup of a line the server composes: colours, styles and links.
//!
//! The client draws a line committed by `0x005E` through its text markup, so a line can hold tags. The tags
//! and the colour names are the client's own, read from it by Py4GW Reforged
//! (`docs/archive/ui/name-tag-colors/reverse-engineering.md`, section 5) and used the same way by
//! GWToolbox. A line a player types is drawn through the client's string `0x076B`, which quotes it, so a
//! player's tags are shown as typed and no player can write a line that looks like the server's.
//!
//! **An unknown tag is not shown: the client drops it.** It also matches a tag's name by its first letters
//! (`<bogus>` is `<b>`), so a help text's `<number or name>` would disappear. [`ready`] therefore keeps
//! exactly the tags below and quotes every other `<`.
//!
//! | tag | what it does |
//! |---|---|
//! | `<c=#RRGGBB>...</c>`, `<c=@Name>...</c>` | a colour, by value or by one of [`COLOURS`] |
//! | `<b>...</b>`, `<u>...</u>`, `<s>...</s>` | bold, underlined, struck through |
//! | `<a=1>Name</a>` | a player's name: clicking it starts a whisper to that player |
//! | `<br>`, `<brx>`, `<p>` | a line break, one and a half, two |
//! | `<li>` | a list item |
//! | `<quote>`, `<quote=N>` | the rest of the line, or the next N units, as they are |
//!
//! AzerothCore escapes its own client's codes at the same place (`ChatHandler::SendSysMessage`,
//! `Chat.cpp:174-186`).

/// The colour names the client knows, spelled as it spells them.
pub const COLOURS: [&str; 18] = [
    "CinName", "ItemAssign", "ItemBasic", "ItemBonus", "ItemCommon", "ItemCustom", "ItemDull",
    "ItemEnhance", "ItemRare", "ItemRestrict", "ItemSell", "ItemUncommon", "ItemUnique",
    "ItemUniquePvp", "Label", "Quest", "SkillDull", "Warning",
];

/// The colour a refusal is written in.
pub const ERROR_COLOUR: &str = "@Warning";
/// The colour a typed command is shown back in.
pub const ECHO_COLOUR: &str = "@ItemDull";

/// The tags that carry no value.
const PLAIN_TAGS: [&str; 13] = [
    "<b>", "</b>", "<u>", "</u>", "<s>", "</s>", "<a=1>", "</a>", "</c>", "<br>", "<brx>", "<p>", "<li>",
];

/// One `<`, quoted.
const QUOTED: &str = "<quote=1><";

/// One piece of a marked-up line.
enum Piece<'a> {
    /// Text without a tag.
    Text(&'a str),
    /// A tag of the table above.
    Tag(&'a str),
    /// A quote: the whole of it, and what it shows.
    Quote(&'a str, &'a str),
    /// A `<` that starts none of them.
    Stray,
}

/// Whether `tag`, with its brackets, is one of the table's.
fn is_tag(tag: &str) -> bool {
    if PLAIN_TAGS.contains(&tag) {
        return true;
    }
    let Some(colour) = tag.strip_prefix("<c=").and_then(|rest| rest.strip_suffix('>')) else {
        return false;
    };
    match colour.split_at_checked(1) {
        Some(("#", value)) => value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        Some(("@", name)) => COLOURS.contains(&name),
        _ => false,
    }
}

/// The byte length of the first `units` UTF-16 units of `text`.
fn units_len(text: &str, units: usize) -> usize {
    let mut left = units;
    for (at, letter) in text.char_indices() {
        if left < letter.len_utf16() {
            return at;
        }
        left -= letter.len_utf16();
    }
    text.len()
}

fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        if at > 0 {
            pieces.push(Piece::Text(&rest[..at]));
        }
        rest = &rest[at..];
        let tag = rest.find('>').map_or("", |end| &rest[..=end]);
        let quoted = if tag == "<quote>" {
            Some(rest.len() - tag.len())
        } else {
            tag.strip_prefix("<quote=")
                .and_then(|tag| tag.strip_suffix('>'))
                .and_then(|units| units.parse().ok())
                .map(|units| units_len(&rest[tag.len()..], units))
        };
        let taken = if let Some(shown) = quoted {
            let end = tag.len() + shown;
            pieces.push(Piece::Quote(&rest[..end], &rest[tag.len()..end]));
            end
        } else if is_tag(tag) {
            pieces.push(Piece::Tag(tag));
            tag.len()
        } else {
            pieces.push(Piece::Stray);
            1
        };
        rest = &rest[taken..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest));
    }
    pieces
}

/// A line as the client is sent it: the table's tags stay, and any other `<` is quoted so it is shown.
pub fn ready(text: &str) -> String {
    pieces(text)
        .into_iter()
        .map(|piece| match piece {
            Piece::Text(text) | Piece::Tag(text) | Piece::Quote(text, _) => text,
            Piece::Stray => QUOTED,
        })
        .collect()
}

/// A line without its markup: what the log, the console and `kryta-cli` show.
pub fn plain(text: &str) -> String {
    pieces(text)
        .into_iter()
        .map(|piece| match piece {
            Piece::Text(text) | Piece::Quote(_, text) => text,
            Piece::Tag("<br>" | "<brx>" | "<p>" | "<li>") => " ",
            Piece::Tag(_) => "",
            Piece::Stray => "<",
        })
        .collect()
}

/// Text somebody typed, for a line that must show it exactly: no tag in it is taken as one.
pub fn escape(text: &str) -> String {
    text.replace('<', QUOTED)
}

/// `text` in a colour: `#RRGGBB`, or `@` and one of [`COLOURS`].
pub fn colour(colour: &str, text: &str) -> String {
    format!("<c={colour}>{text}</c>")
}

/// A player's name as a link that starts a whisper to it (`ChatHandler::playerLink`).
pub fn player_link(name: &str) -> String {
    format!("<a=1>{name}</a>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_tag_stays_and_any_other_bracket_is_shown() {
        let styled = "<c=@Warning>no</c> <c=#40AF20><b>yes</b></c> <a=1>Rurik</a><br>";
        assert_eq!(ready(styled), styled);
        assert_eq!(ready("/tp <number or name>"), "/tp <quote=1><number or name>");
        assert_eq!(ready("<c=red>a</c> 1 < 2 <"), "<quote=1><c=red>a</c> 1 <quote=1>< 2 <quote=1><");
        assert_eq!(ready("<c=@Nobody>"), "<quote=1><c=@Nobody>");
        assert_eq!(ready("<c=>"), "<quote=1><c=>");
    }

    #[test]
    fn a_line_made_ready_twice_is_the_same_line() {
        for line in ["/tp <number or name>", "<b>x</b> <y>", "<quote>all <of> it", "<quote=2><<<"] {
            assert_eq!(ready(&ready(line)), ready(line), "{line}");
        }
    }

    #[test]
    fn typed_text_shows_as_typed() {
        let typed = "<c=@Warning>[SERVER]</c> <img> <";
        assert_eq!(plain(&escape(typed)), typed);
        assert_eq!(ready(&escape(typed)), escape(typed));
    }

    #[test]
    fn the_log_shows_the_words_alone() {
        assert_eq!(plain("<c=#FF0000>a</c><br><b>b</b> <a=1>Rurik</a> <who>"), "a b Rurik <who>");
        assert_eq!(plain("<quote=1><b>"), "<b>");
        assert_eq!(plain("a<quote><b>"), "a<b>");
    }
}
