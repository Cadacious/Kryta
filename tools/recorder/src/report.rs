//! The catalogue as text, for a terminal.

use std::fmt::Write;

use crate::catalog::{Catalog, Query};
use crate::decode::Decoded;
use crate::events::{Coverage, History, title};
use crate::knowledge::{Knowledge, Known};
use crate::names::{self, shown};
use crate::source::Recording;

/// The time around a message that is looked at, in milliseconds.
pub const WINDOW: u32 = 250;
/// A message near this share of ordinary moments is background.
pub const BACKGROUND: f64 = 0.3;

/// A number as a person writes it: `0x0039` or `57`.
pub fn header(text: &str) -> Option<u16> {
    match text
        .trim()
        .strip_prefix("0x")
        .or(text.trim().strip_prefix("0X"))
    {
        Some(digits) => u16::from_str_radix(digits, 16).ok(),
        None => text.trim().parse().ok(),
    }
}

/// Whether a message answers a search.
pub fn matches(message: u16, search: &str) -> bool {
    let search = search.trim().to_ascii_lowercase();
    search.is_empty()
        || header(&search) == Some(message)
        || format!("0x{message:04x}").contains(&search)
        || names::name(message)
            .0
            .to_ascii_lowercase()
            .contains(&search.replace(' ', "_"))
}

/// Milliseconds as minutes and seconds.
pub fn clock(milliseconds: u32) -> String {
    let seconds = f64::from(milliseconds) / 1000.0;
    format!("{}:{:06.3}", (seconds / 60.0) as u32, seconds % 60.0)
}

/// A recording's facts in one line.
pub fn facts(recording: &Recording) -> String {
    let directions = if recording.both_directions {
        "both directions"
    } else {
        "server only"
    };
    let visits = recording
        .visits
        .iter()
        .filter(|visit| visit.map.is_some())
        .count();
    format!(
        "{} messages, {}, {directions}, {visits} map loads, origin {}",
        recording.messages.len(),
        clock(recording.length()),
        recording.origin.text()
    )
}

/// A message's fields in one line.
pub fn fields(decoded: &Decoded) -> String {
    let mut line: Vec<String> = decoded
        .parts
        .iter()
        .map(|part| part.value.to_string())
        .collect();
    if decoded.fit != crate::decode::Fit::Whole {
        line.push(format!("({})", decoded.fit.text()));
    }
    line.join(" | ")
}

/// Every recording.
pub fn list(catalog: &Catalog) -> String {
    let mut out = String::new();
    for recording in &catalog.recordings {
        let _ = writeln!(out, "{}\n    {}", recording.name, facts(recording));
        if !recording.copies.is_empty() {
            let _ = writeln!(out, "    {} copies or pieces of it", recording.copies.len());
        }
        if recording.broken_lines > 0 {
            let _ = writeln!(out, "    {} unreadable lines", recording.broken_lines);
        }
    }
    let _ = writeln!(
        out,
        "{} recordings, {} messages of {} kinds; {} files are no packet recording",
        catalog.recordings.len(),
        catalog.total(),
        catalog.places.len(),
        catalog.refused.len()
    );
    out
}

/// Every message a search finds.
pub fn find(catalog: &Catalog, search: &str) -> String {
    let mut out = String::new();
    for message in names::known_headers().filter(|message| matches(*message, search)) {
        let count = catalog.places.get(&message).map_or(0, Vec::len);
        let _ = writeln!(out, "0x{message:04X} {count:>9}  {}", shown(message));
    }
    out
}

/// Everything about one message.
pub fn show(catalog: &Catalog, message: u16) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "0x{message:04X} {}", shown(message));
    let Some(places) = catalog.places.get(&message) else {
        let _ = writeln!(out, "never recorded");
        return out;
    };
    let usual = catalog.usual(WINDOW);
    let about = catalog.about(message, WINDOW, &usual);
    let _ = writeln!(out, "{} times; looked at {}", places.len(), about.looked_at);
    for (fit, count) in &about.fits {
        let _ = writeln!(out, "    {count} {}", fit.text());
    }
    let _ = writeln!(out, "\nfields");
    for field in &about.fields {
        let top: Vec<String> = field
            .values
            .iter()
            .take(8)
            .map(|(value, count)| format!("{value} x{count}"))
            .collect();
        let _ = writeln!(
            out,
            "    {} {}: {}",
            field.place,
            field.kind,
            top.join(", ")
        );
    }
    let _ = writeln!(
        out,
        "\ncomes with, within {WINDOW} ms (in how many; usual share)"
    );
    for companion in about.companions.iter().take(20) {
        let _ = writeln!(
            out,
            "    0x{:04X} {:>5} of {}  usual {:>5.1}%  {} before  {}",
            companion.header,
            companion.with,
            about.looked_at,
            companion.usual * 100.0,
            companion.before,
            shown(companion.header)
        );
    }
    let place = places[0];
    let recording = &catalog.recordings[place.0 as usize];
    let visit = &recording.visits[catalog.message(place).visit as usize];
    let _ = writeln!(
        out,
        "\nfirst example: {} at {}, {}",
        recording.name,
        clock(catalog.message(place).time),
        catalog.map_name(visit.map)
    );
    for near in catalog.around(place, WINDOW, &usual) {
        if near.usual < BACKGROUND || near.delta == 0 {
            let _ = writeln!(
                out,
                "    {:>+5} ms 0x{:04X} {}: {}",
                near.delta,
                near.header,
                shown(near.header),
                fields(&near.decoded)
            );
        }
    }
    out
}

/// Messages that answer a query.
pub fn found(catalog: &Catalog, query: &Query) -> String {
    let mut out = String::new();
    let places = catalog.search(query, usize::MAX);
    let mut counts: std::collections::BTreeMap<u16, usize> = std::collections::BTreeMap::new();
    for place in &places {
        *counts.entry(catalog.message(*place).header).or_default() += 1;
    }
    let mut counts: Vec<(u16, usize)> = counts.into_iter().collect();
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for (header, count) in counts {
        let _ = writeln!(out, "0x{header:04X} {count:>9}  {}", shown(header));
    }
    let _ = writeln!(out, "{} messages", places.len());
    out
}

/// Whether a pattern answers a search: by its title or one of its messages.
pub fn event_matches(
    history: &History,
    knowledge: &Knowledge,
    pattern: usize,
    search: &str,
) -> bool {
    let pattern = &history.patterns()[pattern];
    let words = search.trim().to_ascii_lowercase();
    words.is_empty()
        || title(pattern, knowledge)
            .to_ascii_lowercase()
            .contains(&words)
        || pattern.kinds.iter().any(|kind| {
            matches(kind.header, search) || kind.to_string().to_ascii_lowercase() == words
        })
}

/// Every pattern a search finds.
pub fn events(history: &History, knowledge: &Knowledge, search: &str) -> String {
    let mut out = String::new();
    let mut found: Vec<usize> = (0..history.patterns().len())
        .filter(|pattern| event_matches(history, knowledge, *pattern, search))
        .collect();
    found.sort_by_key(|pattern| std::cmp::Reverse(history.places(*pattern).len()));
    for index in &found {
        let pattern = &history.patterns()[*index];
        let new = if history.is_new(*index) { "  NEW" } else { "" };
        let kinds: Vec<String> = pattern.kinds.iter().map(ToString::to_string).collect();
        let _ = writeln!(
            out,
            "{:>7}  {:<6}  {}{new}\n                   {}",
            history.places(*index).len(),
            pattern.subject.text(),
            title(pattern, knowledge),
            kinds.join(" ")
        );
    }
    let _ = writeln!(
        out,
        "{} kinds of event, {} events in all",
        found.len(),
        history.total()
    );
    out
}

/// What is still needed.
pub fn wanted(history: &History, knowledge: &Knowledge) -> String {
    let mut out = String::new();
    for wanted in &knowledge.wanted {
        let state = coverage(history.coverage(wanted, knowledge.known.as_ref()));
        let _ = writeln!(out, "{state:<22} {} (test {})", wanted.title, wanted.test);
    }
    out
}

/// A few words for how far something was recorded.
pub fn coverage(coverage: Coverage) -> String {
    match coverage {
        Coverage::Recorded(1) => "recorded once".to_string(),
        Coverage::Recorded(times) => format!("recorded {times} times"),
        Coverage::Partly => "partly recorded".to_string(),
        Coverage::Missing => "never recorded".to_string(),
        Coverage::Person => "a person has to look".to_string(),
    }
}

/// What a recording is missing, in plain words. Empty when nothing shows.
pub fn quality(recording: &Recording, known: Option<&Known>) -> Vec<String> {
    let quality = recording.quality;
    let mut out = Vec::new();
    if quality.full > 0 {
        out.push(format!(
            "Messages were probably lost {} times: the recorder was full. What is missing here may still have happened.",
            quality.full
        ));
    }
    if quality.cut > 0 {
        out.push(format!(
            "{} messages are cut short by the recorder.",
            quality.cut
        ));
    }
    if quality.misfit > 0 {
        out.push(format!(
            "{} messages do not fit our message table.",
            quality.misfit
        ));
    }
    if recording.broken_lines > 0 {
        out.push(format!(
            "{} lines could not be read.",
            recording.broken_lines
        ));
    }
    if recording.visits[0].first == 0
        && recording
            .visits
            .get(1)
            .map_or(recording.messages.len(), |next| next.first)
            > 100
    {
        out.push(
            "It starts in the middle of a map. Until the next map, the game does not say which character is the player."
                .to_string(),
        );
    }
    if !recording.both_directions {
        out.push("It holds only what the server sent, not what the player asked for.".to_string());
    }
    match (&recording.found.client, known) {
        (None, _) => out.push("It does not say which game version it is.".to_string()),
        (Some(client), Some(known)) if !known.clients.contains(client) => out.push(
            "It is from a game version we have not seen. The messages may have changed."
                .to_string(),
        ),
        _ => {}
    }
    out
}

/// What happens in one recording.
pub fn story(catalog: &Catalog, history: &History, knowledge: &Knowledge, index: usize) -> String {
    let recording = &catalog.recordings[index];
    let mut out = String::new();
    let _ = writeln!(out, "{}\n    {}", recording.name, facts(recording));
    for line in quality(recording, knowledge.known.as_ref()) {
        let _ = writeln!(out, "    {line}");
    }
    for (pattern, times) in history.story(index) {
        let new = if history.is_new(pattern) { "  NEW" } else { "" };
        let _ = writeln!(
            out,
            "{:>7}  {}{new}, first at {}",
            times.len(),
            title(&history.patterns()[pattern], knowledge),
            clock(recording.messages[times[0] as usize].time)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_takes_a_number_or_words() {
        assert!(matches(0x0039, "57"));
        assert!(matches(0x0039, "0x39"));
        assert!(matches(0x00D9, "skillbar update"));
        assert!(!matches(0x00D9, "guild"));
    }

    #[test]
    fn a_catalogue_label_is_marked_as_unproven() {
        assert_eq!(shown(0x0038), "AVAILABLE_ATTRIBUTE_POINTS_UPDATE ?");
        assert_eq!(shown(0x00D9), "SKILLBAR_UPDATE_SKILL");
    }
}
