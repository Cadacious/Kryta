//! A message's bytes, read as fields.
//!
//! A recording holds one of two layouts (`docs/port/02-wire.md`, "Three kinds of capture"). `Wire` is
//! the packed frame a server records. `Struct` is what a tool inside the client records: a four-byte
//! header, every field widened to four bytes, a string at its full capacity with no count, a list as
//! a four-byte count and its full capacity, and a repeated group as a four-byte count and its full
//! capacity of repeats. The struct layout was checked on 2026-12-27 against the sizes in the
//! recordings: 318 server messages of Preforged's packet logs have exactly the size it predicts.
//!
//! Nothing is guessed. A message whose bytes end early is `Cut`, and one whose size disagrees with
//! the table is `Misfit` and shows no fields.

use shared::packets::types::{Field, FieldKind, Packet};

/// Which layout a recording's messages are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// The packed frame, two-byte header.
    Wire,
    /// The client's own memory, four-byte header.
    Struct,
}

/// One field's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A whole number.
    Number(u32),
    /// One float, or a vector's parts.
    Floats(Vec<f32>),
    /// A list of numbers.
    List(Vec<u32>),
    /// Opaque bytes.
    Bytes(Vec<u8>),
    /// A string's sixteen-bit units. The game codes its own text, so it is often not readable.
    Text(Vec<u16>),
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Number(n) => write!(f, "{n}"),
            Value::Floats(parts) => {
                let parts: Vec<String> = parts.iter().map(|x| format!("{x:.3}")).collect();
                write!(f, "{}", parts.join(", "))
            }
            Value::List(items) => {
                let shown: Vec<String> = items.iter().take(16).map(u32::to_string).collect();
                let more = if items.len() > 16 { ", ..." } else { "" };
                write!(f, "[{}{more}] ({})", shown.join(", "), items.len())
            }
            Value::Bytes(bytes) => {
                for byte in bytes.iter().take(24) {
                    write!(f, "{byte:02x}")?;
                }
                if bytes.len() > 24 {
                    write!(f, "...")
                } else {
                    Ok(())
                }
            }
            Value::Text(units) => {
                if units.is_empty() {
                    return write!(f, "(empty)");
                }
                if units.iter().all(|unit| (0x20..0x7f).contains(unit)) {
                    return write!(f, "\"{}\"", String::from_utf16_lossy(units));
                }
                let shown: Vec<String> = units
                    .iter()
                    .take(12)
                    .map(|unit| format!("{unit:04x}"))
                    .collect();
                let more = if units.len() > 12 { " ..." } else { "" };
                write!(f, "coded {}{more}", shown.join(" "))
            }
        }
    }
}

/// How well the bytes agree with the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Every field was read and nothing is left over.
    Whole,
    /// The recording holds only the start of the message.
    Cut,
    /// The size disagrees with the table's fields.
    Misfit,
    /// The recorder removed the bytes.
    Removed,
    /// The table has no such message.
    Unknown,
}

impl Fit {
    /// A few words for a line.
    pub fn text(self) -> &'static str {
        match self {
            Fit::Whole => "whole",
            Fit::Cut => "cut short by the recorder",
            Fit::Misfit => "does not fit our table",
            Fit::Removed => "contents removed by the recorder",
            Fit::Unknown => "not in our table",
        }
    }
}

/// One decoded field: the position of its row in the table, what kind it is, and its value.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// The field's place in the message, counted from 1.
    pub place: usize,
    /// The field's kind.
    pub kind: FieldKind,
    /// What it holds.
    pub value: Value,
}

/// A message read as fields.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    /// The fields that could be read. Empty for a misfit.
    pub parts: Vec<Part>,
    /// How well the bytes agreed.
    pub fit: Fit,
}

impl Decoded {
    /// The first agent the message is about.
    pub fn agent(&self) -> Option<u32> {
        self.parts
            .iter()
            .find_map(|part| match (part.kind, &part.value) {
                (FieldKind::AgentId, Value::Number(n)) if *n != 0 => Some(*n),
                _ => None,
            })
    }

    /// Whether any field, or any item of a list, is this number.
    pub fn holds(&self, number: u32) -> bool {
        self.parts.iter().any(|part| match &part.value {
            Value::Number(n) => *n == number,
            Value::List(items) => items.contains(&number),
            _ => false,
        })
    }

    /// Whether any plain number in it is `id`.
    pub fn mentions(&self, id: u32) -> bool {
        self.parts.iter().any(|part| {
            matches!(part.kind, FieldKind::AgentId | FieldKind::Dword)
                && part.value == Value::Number(id)
        })
    }
}

/// A short word for a field's kind.
pub fn kind_name(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::MsgHeader | FieldKind::MsgHeaderGame => "header",
        FieldKind::AgentId => "agent",
        FieldKind::Float => "float",
        FieldKind::Vect2 => "x, y",
        FieldKind::Vect3 => "x, y, z",
        FieldKind::Byte | FieldKind::Word | FieldKind::Dword => "number",
        FieldKind::Blob => "bytes",
        FieldKind::String16 => "text",
        FieldKind::Array8 | FieldKind::Array16 | FieldKind::Array32 => "list",
        FieldKind::NestedStruct => "group",
    }
}

/// Read a message.
pub fn decode(row: Option<&Packet>, layer: Layer, data: &[u8]) -> Decoded {
    let nothing = |fit| Decoded {
        parts: Vec::new(),
        fit,
    };
    let Some(row) = row else {
        return nothing(Fit::Unknown);
    };
    if data.is_empty() {
        return nothing(Fit::Removed);
    }
    let mut reader = Reader {
        data,
        at: 0,
        layer,
        parts: Vec::new(),
        private: Vec::new(),
    };
    let start = match layer {
        Layer::Wire => 2,
        Layer::Struct => 4,
    };
    reader.at = start;
    match reader.fields(row.fields, 0) {
        Ok(()) if reader.at < data.len() => nothing(Fit::Misfit),
        Ok(()) => Decoded {
            parts: reader.parts,
            fit: Fit::Whole,
        },
        Err(Fit::Misfit) => nothing(Fit::Misfit),
        Err(fit) => Decoded {
            parts: reader.parts,
            fit,
        },
    }
}

/// Bytes with everything that can hold a name or an identity set to zero, and how many places that
/// was. `None` when the message cannot be read whole: then nothing in it can be vouched for.
///
/// Text goes as a whole, and with it what the client's memory held behind its end; so does every run
/// of opaque bytes, which is how identifiers are sent. The size stays, so the rest reads as before.
pub fn blank(row: Option<&Packet>, layer: Layer, data: &[u8]) -> Option<(Vec<u8>, usize)> {
    let mut reader = Reader {
        data,
        at: 0,
        layer,
        parts: Vec::new(),
        private: Vec::new(),
    };
    reader.at = match layer {
        Layer::Wire => 2,
        Layer::Struct => 4,
    };
    reader.fields(row?.fields, 0).ok()?;
    if reader.at < data.len() {
        return None;
    }
    let mut clean = data.to_vec();
    let mut removed = 0;
    for (from, to) in reader.private {
        let bytes = clean.get_mut(from..to.min(data.len()))?;
        removed += usize::from(bytes.iter().any(|byte| *byte != 0));
        bytes.fill(0);
    }
    Some((clean, removed))
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    layer: Layer,
    parts: Vec<Part>,
    /// Where text, opaque bytes and unused room lie.
    private: Vec<(usize, usize)>,
}

fn padded(bytes: usize) -> usize {
    bytes.next_multiple_of(4)
}

impl Reader<'_> {
    fn take(&mut self, bytes: usize) -> Result<&[u8], Fit> {
        let from = self.at;
        let to = from + bytes;
        let slice = self.data.get(from..to).ok_or(Fit::Cut)?;
        self.at = to;
        Ok(slice)
    }

    fn unsigned(&mut self, bytes: usize) -> Result<u32, Fit> {
        let slice = self.take(bytes)?;
        Ok(slice
            .iter()
            .rev()
            .fold(0, |total, byte| (total << 8) | u32::from(*byte)))
    }

    /// A small number: its own width on the wire, four bytes in the client.
    fn number(&mut self, width: usize) -> Result<u32, Fit> {
        match self.layer {
            Layer::Wire => self.unsigned(width),
            Layer::Struct => {
                let value = self.unsigned(4)?;
                Ok(if width == 4 {
                    value
                } else {
                    value & ((1 << (width * 8)) - 1)
                })
            }
        }
    }

    fn floats(&mut self, count: usize) -> Result<Value, Fit> {
        let mut parts = Vec::with_capacity(count);
        for _ in 0..count {
            parts.push(f32::from_bits(self.unsigned(4)?));
        }
        Ok(Value::Floats(parts))
    }

    fn list(&mut self, unit: usize, capacity: usize) -> Result<Vec<u32>, Fit> {
        let count = match self.layer {
            Layer::Wire => self.unsigned(2)?,
            Layer::Struct => self.unsigned(4)?,
        } as usize;
        if count > capacity {
            return Err(Fit::Misfit);
        }
        let start = self.at;
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(self.unsigned(unit)?);
        }
        if self.layer == Layer::Struct {
            // The room behind the last item still holds whatever the client had there.
            self.private
                .push((self.at, start + padded(capacity * unit)));
            self.at = start + padded(capacity * unit);
        }
        Ok(items)
    }

    fn text(&mut self, capacity: usize) -> Result<Vec<u16>, Fit> {
        if self.layer == Layer::Wire {
            let units = self.list(2, capacity)?;
            self.private.push((self.at - units.len() * 2, self.at));
            return Ok(units.into_iter().map(|unit| unit as u16).collect());
        }
        self.private.push((self.at, self.at + padded(capacity * 2)));
        let bytes = self.take(padded(capacity * 2))?;
        Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect())
    }

    fn fields(&mut self, fields: &[Field], before: usize) -> Result<(), Fit> {
        for (index, field) in fields.iter().enumerate() {
            let place = before + index;
            let capacity = field.length as usize;
            let value = match field.kind {
                FieldKind::MsgHeader => continue,
                FieldKind::MsgHeaderGame => {
                    // The header's second half: already inside the client's four-byte header.
                    if self.layer == Layer::Wire {
                        self.take(2)?;
                    }
                    continue;
                }
                FieldKind::AgentId | FieldKind::Dword => Value::Number(self.number(4)?),
                FieldKind::Word => Value::Number(self.number(2)?),
                FieldKind::Byte => Value::Number(self.number(1)?),
                FieldKind::Float => self.floats(1)?,
                FieldKind::Vect2 => self.floats(2)?,
                FieldKind::Vect3 => self.floats(3)?,
                FieldKind::Blob => {
                    self.private.push((self.at, self.at + capacity));
                    let bytes = self.take(capacity)?.to_vec();
                    if self.layer == Layer::Struct {
                        self.at += padded(capacity) - capacity;
                    }
                    Value::Bytes(bytes)
                }
                FieldKind::String16 => Value::Text(self.text(capacity)?),
                FieldKind::Array8 => Value::List(self.list(1, capacity)?),
                FieldKind::Array16 => Value::List(self.list(2, capacity)?),
                FieldKind::Array32 => Value::List(self.list(4, capacity)?),
                FieldKind::NestedStruct => {
                    let count = match self.layer {
                        Layer::Wire => self.unsigned(1)?,
                        Layer::Struct => self.unsigned(4)?,
                    } as usize;
                    if count > capacity {
                        return Err(Fit::Misfit);
                    }
                    self.parts.push(Part {
                        place,
                        kind: field.kind,
                        value: Value::Number(count as u32),
                    });
                    let start = self.at;
                    for _ in 0..count {
                        self.fields(&fields[index + 1..], place + 1)?;
                    }
                    if self.layer == Layer::Struct
                        && let Some(each) = struct_size(&fields[index + 1..])
                    {
                        self.private.push((self.at, start + capacity * each));
                        self.at = start + capacity * each;
                    }
                    return Ok(());
                }
            };
            self.parts.push(Part {
                place,
                kind: field.kind,
                value,
            });
        }
        Ok(())
    }
}

/// The bytes a run of fields takes in the client's layout, when no group is inside it.
fn struct_size(fields: &[Field]) -> Option<usize> {
    let mut total = 0;
    for field in fields {
        let capacity = field.length as usize;
        total += match field.kind {
            FieldKind::Vect2 => 8,
            FieldKind::Vect3 => 12,
            FieldKind::Blob => padded(capacity),
            FieldKind::String16 => padded(capacity * 2),
            FieldKind::Array8 => 4 + padded(capacity),
            FieldKind::Array16 => 4 + padded(capacity * 2),
            FieldKind::Array32 => 4 + capacity * 4,
            FieldKind::NestedStruct => return None,
            _ => 4,
        };
    }
    Some(total)
}

/// Bytes from a hexadecimal string; empty when it is not one.
pub fn from_hex(text: &str) -> Vec<u8> {
    let digit = |byte: u8| (byte as char).to_digit(16).map(|value| value as u8);
    if !text.len().is_multiple_of(2) {
        return Vec::new();
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect::<Option<Vec<u8>>>()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::row;

    fn read(header: u16, layer: Layer, hex: &str) -> Decoded {
        decode(row(header), layer, &from_hex(hex))
    }

    fn numbers(decoded: &Decoded) -> Vec<String> {
        decoded
            .parts
            .iter()
            .map(|part| part.value.to_string())
            .collect()
    }

    #[test]
    fn the_same_map_load_reads_alike_in_both_layouts() {
        // recordings/client/feature/vitals/retail-map-change.jsonl seq 71, and the same fields packed.
        let client = read(
            0x019A,
            Layer::Struct,
            "9a01000001000000920000000100000000000000000000000000000000000000",
        );
        let wire = read(0x019A, Layer::Wire, "9a010100000092000100000000000000");
        assert_eq!(client.fit, Fit::Whole);
        assert_eq!(numbers(&client)[..3], ["1", "146", "1"]);
        assert_eq!(client.parts, wire.parts);
    }

    #[test]
    fn a_list_the_recorder_dropped_is_cut_and_not_empty() {
        // How Preforged's logger writes the skill bar.
        assert_eq!(read(0x00DA, Layer::Struct, "da000000").fit, Fit::Cut);
    }

    #[test]
    fn a_size_the_table_does_not_explain_shows_no_fields() {
        let decoded = read(0x0039, Layer::Struct, "390000001f0000000500000000000000");
        assert_eq!(decoded.fit, Fit::Misfit);
        assert!(decoded.parts.is_empty());
    }

    #[test]
    fn a_removed_payload_says_so() {
        assert_eq!(decode(row(0x0039), Layer::Struct, &[]).fit, Fit::Removed);
    }
}
