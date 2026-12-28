//! What a message is called, and who says so.

use std::collections::HashMap;
use std::sync::OnceLock;

use game::server::protocol::tables;
use shared::packets::types::Packet;

/// The bit this tree sets on a client's header.
pub const FROM_CLIENT: u16 = 0x8000;

const LABELS: &str = include_str!("../data/packet-labels.json");

/// Where a name comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The server's own message table.
    Table,
    /// The imported packet catalogue: a lead, not a confirmed name.
    Label,
    /// Nobody names it.
    Nobody,
}

struct Label {
    name: String,
    why: Option<String>,
}

fn labels() -> &'static HashMap<u16, Label> {
    static CELL: OnceLock<HashMap<u16, Label>> = OnceLock::new();
    CELL.get_or_init(|| {
        let root: serde_json::Value =
            serde_json::from_str(LABELS).expect("the label file is part of the program");
        let rows = root["labels"].as_object().expect("the label file has rows");
        rows.iter()
            .map(|(header, row)| {
                let header = u16::from_str_radix(header.trim_start_matches("0x"), 16)
                    .expect("a label's key is a header");
                let label = Label {
                    name: row["name"]
                        .as_str()
                        .expect("a label has a name")
                        .to_string(),
                    why: row["why"].as_str().map(String::from),
                };
                (header, label)
            })
            .collect()
    })
}

/// The table's row for a header.
pub fn row(header: u16) -> Option<&'static Packet> {
    tables::lookup(header, header & FROM_CLIENT != 0)
}

/// Every header the table holds.
pub fn known_headers() -> impl Iterator<Item = u16> {
    tables::rows().map(|row| row.header)
}

/// A message's name, and who gives it.
pub fn name(header: u16) -> (String, Source) {
    if let Some(name) = row(header).and_then(|row| row.name) {
        let short = name
            .trim_start_matches("GAME_SMSG_")
            .trim_start_matches("GAME_CMSG_");
        return (short.to_string(), Source::Table);
    }
    match labels().get(&header) {
        Some(label) => {
            let short = label
                .name
                .trim_start_matches("GAME_SMSG_")
                .trim_start_matches("GAME_CMSG_");
            (short.to_string(), Source::Label)
        }
        None => ("(no name)".to_string(), Source::Nobody),
    }
}

/// Why the catalogue gives a message its label, when it says.
pub fn reason(header: u16) -> Option<&'static str> {
    labels().get(&header).and_then(|label| label.why.as_deref())
}

/// The name as a line shows it: a catalogue label is marked with `?`.
pub fn shown(header: u16) -> String {
    match name(header) {
        (name, Source::Label) => format!("{name} ?"),
        (name, _) => name,
    }
}
