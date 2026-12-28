//! A copy of a recording that can be given away.
//!
//! The copy is written anew and holds only what is listed here: the message, its time and its cleaned
//! bytes, and of the first line the tool, the layout and which game program it was. The recorder's
//! first line also names the folder the game lies in, and with it often the person; that is not
//! copied. The recording itself is never changed.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use serde_json::{Value, json};

use crate::catalog::Catalog;
use crate::decode::{Layer, blank};
use crate::names::{FROM_CLIENT, row, shown};

/// Messages that say who or what machine is playing (`recordings/README.md`, the cleaning of
/// 2026-11-24): the client's computer info and its hash, and the identifier in the players request.
const WHO: [u16; 3] = [0x800A, 0x800B, 0x8090];
/// The shortest run of readable sixteen-bit letters that is taken for text wherever it stands, as in
/// `tools/client/sniff-capture.py`.
const TEXT_RUN: usize = 6;

/// A cleaned copy, not yet written.
#[derive(Debug, Clone, Default)]
pub struct Clean {
    /// The file's text.
    pub text: String,
    /// How many messages it holds.
    pub messages: usize,
    /// How many texts and identifiers were blanked.
    pub blanked: usize,
    /// How many messages were emptied whole, because they could not be read or say who is playing.
    pub emptied: usize,
    /// The messages something was blanked in, and how often.
    pub from: BTreeMap<String, usize>,
    /// Notes the person wrote. They are copied as they are.
    pub notes: Vec<String>,
}

/// Make a cleaned copy of a recording.
pub fn clean(catalog: &Catalog, index: usize) -> Clean {
    let recording = &catalog.recordings[index];
    let mut out = Clean::default();
    let _ = writeln!(
        out.text,
        "{}",
        head(&recording.found.files.first_line(), recording.found.layer)
    );
    let start = recording.start.unwrap_or(0);
    let mut notes = recording.notes.iter().peekable();
    let mut note = |out: &mut Clean, until: u32| {
        while let Some((time, text)) = notes.next_if(|(time, _)| *time <= until) {
            let line = json!({"record": "note", "tick": start + u64::from(*time), "text": text});
            let _ = writeln!(out.text, "{line}");
            out.notes.push(text.clone());
        }
    };
    let payloads = catalog.payloads(index);
    for (seq, message) in recording.messages.iter().enumerate() {
        note(&mut out, message.time);
        let data = &payloads[seq];
        let cleaned = if WHO.contains(&message.header) {
            None
        } else {
            blank(row(message.header), recording.found.layer, data).map(|(bytes, removed)| {
                let (bytes, runs) = without_text(bytes);
                (bytes, removed + runs)
            })
        };
        let (bytes, removed) = match cleaned {
            Some((bytes, removed)) => (Some(bytes), removed),
            None => {
                out.emptied += 1;
                (None, 0)
            }
        };
        out.blanked += removed;
        if removed > 0 {
            *out.from.entry(shown(message.header)).or_default() += removed;
        }
        let line = json!({
            "seq": seq + 1,
            "tick": start + u64::from(message.time),
            "direction": if message.header & FROM_CLIENT == 0 { "StoC" } else { "CToS" },
            "header": message.header & !FROM_CLIENT,
            "size": data.len(),
            "data": bytes.map(|bytes| hex(&bytes)),
        });
        let _ = writeln!(out.text, "{line}");
        out.messages += 1;
    }
    note(&mut out, u32::MAX);
    out
}

/// The first line of the copy: only what says how to read it and which game it was.
fn head(first: &str, layer: Layer) -> Value {
    let old: Value = serde_json::from_str(first).unwrap_or_default();
    let client = &old["client"];
    let program = client["path"]
        .as_str()
        .or(client["name"].as_str())
        .unwrap_or_default();
    json!({
        "record": "capture",
        "tool": old["tool"],
        "layer": if layer == Layer::Wire { "wire" } else { "struct" },
        "client": {
            "name": program.rsplit(['/', '\\']).next(),
            "sha256": client["sha256"],
            "file_version": client["file_version"],
        },
        "cleaned": "kryta-recorder",
    })
}

/// Blank readable text that stands where the table says there is none.
fn without_text(mut bytes: Vec<u8>) -> (Vec<u8>, usize) {
    let mut runs = 0;
    for shift in 0..2 {
        let mut from = shift;
        while from + 1 < bytes.len() {
            let mut to = from;
            while to + 1 < bytes.len() && (0x20..0x7F).contains(&bytes[to]) && bytes[to + 1] == 0 {
                to += 2;
            }
            if (to - from) / 2 >= TEXT_RUN {
                bytes[from..to].fill(0);
                runs += 1;
            }
            from = to + 2;
        }
    }
    (bytes, runs)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

impl Clean {
    /// What was removed and what stays, for the person who gives it away.
    pub fn report(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "Removed:");
        let _ = writeln!(
            out,
            "  {} texts and identifiers: names, chat, guild names",
            self.blanked
        );
        let _ = writeln!(
            out,
            "  the contents of {} messages that name you or could not be read",
            self.emptied
        );
        let _ = writeln!(out, "  the folder your game is in, and the date");
        let _ = writeln!(out, "Still in it:");
        let _ = writeln!(
            out,
            "  {} messages with their times: maps, movement, skills, items, numbers",
            self.messages
        );
        for note in &self.notes {
            let _ = writeln!(out, "  your note: {note}");
        }
        out
    }

    /// Write it to a new file. A file that is there is left alone.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        use std::io::Write;
        std::fs::File::create_new(path)
            .and_then(|mut file| file.write_all(self.text.as_bytes()))
            .map_err(|error| format!("{}: {error}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn a_name_is_blanked_wherever_it_stands() {
        for lead in [vec![1, 2, 3, 4], vec![1, 2, 3]] {
            let mut bytes = lead.clone();
            bytes.extend(wide("Some Player"));
            bytes.extend([9, 9]);
            let (clean, runs) = without_text(bytes.clone());
            assert_eq!((clean.len(), runs), (bytes.len(), 1));
            assert_eq!(clean[..lead.len()], lead);
            assert!(
                clean[lead.len()..lead.len() + 22]
                    .iter()
                    .all(|byte| *byte == 0)
            );
        }
    }

    #[test]
    fn a_text_field_is_blanked_and_the_message_still_reads() {
        // 0x005D CHAT_MESSAGE_CORE: one text.
        let row = row(0x005D);
        let mut data = vec![0x5D, 0, 3, 0];
        data.extend([0x07, 0x01, 0x41, 0x00, 0x01, 0x00]);
        let (clean, removed) = blank(row, Layer::Wire, &data).expect("reads");
        assert_eq!((clean, removed), (vec![0x5D, 0, 3, 0, 0, 0, 0, 0, 0, 0], 1));
    }

    #[test]
    fn the_first_line_loses_the_folder() {
        let first = r#"{"tool":"tools/client/sniff-capture.py","started_at":"2026","client":{"pid":4,"path":"C:\\Users\\Somebody\\Gw.exe","sha256":"ab"}}"#;
        let head = head(first, Layer::Struct).to_string();
        assert!(head.contains("Gw.exe") && head.contains("ab"));
        assert!(!head.contains("Somebody") && !head.contains("2026"));
    }
}
