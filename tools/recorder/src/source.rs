//! A recording as it lies on disk: what kind of file it is, and its messages.
//!
//! Nobody has to say what a file is. Its layout, its directions and its map visits are read from its
//! contents. Three writers are known: the tools of this tree and ASURA (a `record` header line, then
//! `header`/`data` lines), and Preforged's packet logger (`schema` lines, then `opcode`/`hex`
//! lines), whose long logs are split into `.partNNN` files that cut a line in two.

use std::borrow::Cow;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::decode::{Fit, Layer, Value, decode, from_hex};
use crate::names::{FROM_CLIENT, row};

/// `INSTANCE_LOAD_HEAD`: the first message of a map load.
const LOAD_HEAD: u16 = 0x017C;
/// `INSTANCE_LOAD_INFO`: which map it is (`game/src/Server/Packets/InstancePackets.rs`).
const LOAD_INFO: u16 = 0x019A;
/// `WORLD_UPDATE_CONTROLLED_AGENT`: which agent the player is.
const CONTROLLED: u16 = 0x0022;
/// One agent's property in its five shapes: its first field says which property, and each property is
/// a message of its own in meaning (`docs/port/28-skill-system.md`).
const PROPERTIES: std::ops::RangeInclusive<u16> = 0x009F..=0x00A3;
/// How many lines are read to decide what a file is. Preforged's logs open with 483 schema lines.
const PROBE_LINES: usize = 1500;
/// How many messages identify a recording.
const PROBE_MESSAGES: usize = 64;

/// The longest line that is read. The longest message, written out, is far shorter; a file from a
/// stranger can hold anything.
const LONGEST: u64 = 4 << 20;
/// The latest clock that is believed, in milliseconds: beyond it a file is not telling the time.
const LATEST: u64 = 1 << 52;

/// Read one line. One that is too long is an error, before it fills the memory.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<usize> {
    let length = reader.take(LONGEST).read_until(b'\n', line)?;
    if length as u64 == LONGEST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a line is longer than any message",
        ));
    }
    Ok(length)
}

/// One line of either writer. Everything else on the line is ignored.
#[derive(Deserialize)]
struct Line<'a> {
    #[serde(borrow, default)]
    direction: Option<Cow<'a, str>>,
    #[serde(default)]
    header: Option<u32>,
    #[serde(default)]
    opcode: Option<u32>,
    #[serde(default)]
    t: Option<f64>,
    #[serde(default)]
    tick: Option<u64>,
    #[serde(default)]
    tick_ms: Option<u64>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    bytes: Option<u64>,
    #[serde(borrow, default)]
    data: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    hex: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    record: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    text: Option<Cow<'a, str>>,
}

impl Line<'_> {
    /// The message's header with this tree's client bit, or `None` when the line is no message.
    fn message(&self) -> Option<u16> {
        let header = u16::try_from(self.header.or(self.opcode)?).ok()?;
        match self.direction.as_deref()? {
            "CToS" | "CtoS" => Some(header | FROM_CLIENT),
            "StoC" => Some(header),
            _ => None,
        }
    }

    /// The client's own clock, in milliseconds.
    fn client_clock(&self) -> Option<u64> {
        self.tick_ms.or(self.tick.filter(|tick| *tick != 0))
    }

    /// The clock in milliseconds: the client's own when the line has it.
    fn clock(&self) -> u64 {
        self.client_clock()
            .unwrap_or_else(|| (self.t.unwrap_or(0.0) * 1000.0).max(0.0) as u64)
            .min(LATEST)
    }

    fn payload(&self) -> Vec<u8> {
        self.hex
            .as_deref()
            .or(self.data.as_deref())
            .map(from_hex)
            .unwrap_or_default()
    }
}

/// The files of one recording, in order, and where each begins.
#[derive(Debug, Clone)]
pub struct Files {
    parts: Vec<(PathBuf, u64)>,
    /// All of them together.
    pub bytes: u64,
}

impl Files {
    fn new(paths: Vec<PathBuf>) -> io::Result<Self> {
        let mut parts = Vec::new();
        let mut bytes = 0;
        for path in paths {
            let size = std::fs::metadata(&path)?.len();
            parts.push((path, bytes));
            bytes += size;
        }
        Ok(Self { parts, bytes })
    }

    /// The first file.
    pub fn path(&self) -> &Path {
        &self.parts[0].0
    }

    /// A reader from a byte of the whole recording to its end.
    fn open_at(&self, offset: u64) -> io::Result<impl BufRead + use<>> {
        let index = self
            .parts
            .partition_point(|(_, start)| *start <= offset)
            .max(1)
            - 1;
        let mut first = File::open(&self.parts[index].0)?;
        first.seek(SeekFrom::Start(offset - self.parts[index].1))?;
        let mut reader: Box<dyn Read> = Box::new(first);
        for (path, _) in &self.parts[index + 1..] {
            reader = Box::new(reader.chain(File::open(path)?));
        }
        Ok(BufReader::with_capacity(1 << 16, reader))
    }

    /// The first line, as text.
    pub fn first_line(&self) -> String {
        let mut line = Vec::new();
        let read = self
            .open_at(0)
            .and_then(|mut reader| next_line(&mut reader, &mut line));
        if read.is_err() {
            String::new()
        } else {
            String::from_utf8_lossy(&line).into_owned()
        }
    }

    /// Go through every line, with the byte it starts at. The lines wanted are asked for by `wanted`,
    /// and their bytes are handed to `take`.
    pub fn scan(&self, mut wanted: impl FnMut(u64) -> bool, mut take: impl FnMut(u64, Vec<u8>)) {
        let Ok(mut reader) = self.open_at(0) else {
            return;
        };
        let mut line = Vec::new();
        let mut offset = 0;
        loop {
            line.clear();
            match next_line(&mut reader, &mut line) {
                Ok(0) | Err(_) => return,
                Ok(length) => {
                    if wanted(offset)
                        && let Ok(line) = serde_json::from_slice::<Line>(&line)
                    {
                        take(offset, line.payload());
                    }
                    offset += length as u64;
                }
            }
        }
    }

    /// A message's bytes, read again from the disk.
    pub fn payload_at(&self, offset: u64) -> Vec<u8> {
        let mut line = Vec::new();
        let read = self
            .open_at(offset)
            .and_then(|mut reader| next_line(&mut reader, &mut line));
        if read.is_err() {
            return Vec::new();
        }
        serde_json::from_slice::<Line>(&line)
            .map(|line| line.payload())
            .unwrap_or_default()
    }
}

/// One message: where it is, not what it holds.
#[derive(Debug, Clone, Copy)]
pub struct Message {
    /// Milliseconds since the recording's first message.
    pub time: u32,
    /// The byte its line starts at.
    pub offset: u64,
    /// The header, with the client bit.
    pub header: u16,
    /// The visit it belongs to: an index into [`Recording::visits`].
    pub visit: u16,
    /// Which property it is about, for an agent's property message; 0 for every other.
    pub property: u16,
    /// The first agent it names; 0 when it names none.
    pub agent: u32,
}

impl Message {
    /// What kind of message it is: the header, and the property when it has one.
    pub fn kind(&self) -> Kind {
        Kind {
            header: self.header,
            property: self.property,
        }
    }
}

impl std::fmt::Display for Kind {
    /// As the data files write it: `0x0039`, or `0x009F.37` for property 37.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "0x{:04X}", self.header)?;
        if self.property == 0 {
            Ok(())
        } else {
            write!(f, ".{}", self.property)
        }
    }
}

impl std::str::FromStr for Kind {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("'{text}' is no message; write 0x0039 or 0x009F.37");
        let (header, property) = text.split_once('.').unwrap_or((text, "0"));
        let digits = header.strip_prefix("0x").ok_or_else(wrong)?;
        Ok(Self {
            header: u16::from_str_radix(digits, 16).map_err(|_| wrong())?,
            property: property.parse().map_err(|_| wrong())?,
        })
    }
}

/// A kind of message. An agent's property message is as many kinds as there are properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Kind {
    /// The header, with the client bit.
    pub header: u16,
    /// The property, or 0.
    pub property: u16,
}

/// A stay in one map.
#[derive(Debug, Clone)]
pub struct Visit {
    /// The map, once the load has named it. The first visit has none: it is what was already
    /// running when the recording began.
    pub map: Option<u32>,
    /// The index of its first message.
    pub first: usize,
    /// The agent the player is there, once the server has said.
    pub player: Option<u32>,
}

/// Which server answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The live game.
    Live,
    /// This project's server, or ASURA's.
    OwnServer,
    /// Nobody has said, and the file does not show it.
    Unknown,
}

impl Origin {
    /// The word used in the settings file and on the screen.
    pub fn text(self) -> &'static str {
        match self {
            Origin::Live => "live",
            Origin::OwnServer => "own server",
            Origin::Unknown => "unknown",
        }
    }

    /// The origin a word names.
    pub fn parse(text: &str) -> Option<Self> {
        [Origin::Live, Origin::OwnServer, Origin::Unknown]
            .into_iter()
            .find(|origin| origin.text() == text)
    }
}

/// A file that is a recording, before it is read whole.
#[derive(Debug, Clone)]
pub struct Found {
    /// Its files.
    pub files: Files,
    /// How its messages are laid out.
    pub layer: Layer,
    /// Equal for two copies of one recording.
    pub fingerprint: u64,
    /// What its first line says of its writer.
    pub tool: Option<String>,
    /// The origin its own contents show.
    pub shown_origin: Origin,
    /// The game program's SHA-256, when the recorder wrote it.
    pub client: Option<String>,
}

/// What a recording is missing, as far as it shows.
#[derive(Debug, Clone, Copy, Default)]
pub struct Quality {
    /// Messages of which the recorder kept only the start.
    pub cut: usize,
    /// Messages whose size disagrees with our table.
    pub misfit: usize,
    /// How often the sniffer handed over exactly as many messages as it could hold, so that more
    /// may have been lost.
    pub full: usize,
}

/// A recording read whole.
#[derive(Debug)]
pub struct Recording {
    /// What was known before reading it.
    pub found: Found,
    /// Its path as shown.
    pub name: String,
    /// Which server it was made against.
    pub origin: Origin,
    /// Every message, in time order.
    pub messages: Vec<Message>,
    /// The maps it passes through.
    pub visits: Vec<Visit>,
    /// Whether it holds the client's messages too.
    pub both_directions: bool,
    /// Lines that are not readable.
    pub broken_lines: usize,
    /// Other places the same recording, or a piece of it, was found.
    pub copies: Vec<String>,
    /// The client's clock at the first message, when the recorder kept it.
    pub start: Option<u64>,
    /// What it is missing.
    pub quality: Quality,
    /// What the person playing wrote down, and when.
    pub notes: Vec<(u32, String)>,
}

impl Recording {
    /// How long it runs, in milliseconds.
    pub fn length(&self) -> u32 {
        self.messages.last().map_or(0, |message| message.time)
    }

    /// Whether this is a piece cut out of `whole`: both keep the client's clock, and each of its
    /// messages is in `whole` at the same millisecond.
    pub fn is_piece_of(&self, whole: &Recording) -> bool {
        let (Some(start), Some(from)) = (self.start, whole.start) else {
            return false;
        };
        if start < from
            || start + u64::from(self.length()) > from + u64::from(whole.length())
            || self.messages.len() >= whole.messages.len()
        {
            return false;
        }
        self.messages.iter().all(|message| {
            let time = start + u64::from(message.time) - from;
            let at = whole
                .messages
                .partition_point(|other| u64::from(other.time) < time);
            whole.messages[at..]
                .iter()
                .take_while(|other| u64::from(other.time) == time)
                .any(|other| other.header == message.header)
        })
    }
}

/// Every file under a folder that could be a recording, its parts joined.
pub fn candidates(folder: &Path) -> Vec<Files> {
    let mut paths = Vec::new();
    collect(folder, &mut paths);
    paths.sort();
    let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for path in paths {
        let whole = match path.extension().and_then(|ext| ext.to_str()) {
            Some(ext) if is_part(ext) => path.with_extension(""),
            _ => path.clone(),
        };
        match groups.last_mut() {
            Some((name, parts)) if *name == whole && is_split(&path) => parts.push(path),
            _ => groups.push((whole, vec![path])),
        }
    }
    groups
        .into_iter()
        .filter_map(|(_, parts)| Files::new(parts).ok())
        .collect()
}

fn is_part(extension: &str) -> bool {
    extension
        .strip_prefix("part")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_split(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_part)
}

fn collect(path: &Path, into: &mut Vec<PathBuf>) {
    if path.is_file() {
        let wanted = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("jsonl") || ext.eq_ignore_ascii_case("log") || is_part(ext)
            });
        if wanted {
            into.push(path.to_path_buf());
        }
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        collect(&entry.path(), into);
    }
}

/// Decide what a file is from its start. The error is why it is no packet recording.
pub fn probe(files: Files) -> Result<Found, String> {
    let mut reader = files.open_at(0).map_err(|error| error.to_string())?;
    let mut hasher = DefaultHasher::new();
    let mut line = Vec::new();
    let (mut seen, mut wire, mut memory) = (0, 0, 0);
    let mut tool = None;
    let mut shown_origin = Origin::Unknown;
    let mut client = None;
    for number in 0..PROBE_LINES {
        line.clear();
        if next_line(&mut reader, &mut line).map_err(|error| error.to_string())? == 0 {
            break;
        }
        if number == 0 {
            if line.first() != Some(&b'{') {
                return Err("not a JSON-lines file".to_string());
            }
            if let Ok(head) = serde_json::from_slice::<serde_json::Value>(&line) {
                tool = head["tool"].as_str().map(String::from);
                shown_origin = origin_of(&head);
                client = head["client"]["sha256"].as_str().map(String::from);
            }
        }
        let Ok(parsed) = serde_json::from_slice::<Line>(&line) else {
            continue;
        };
        let Some(header) = parsed.message() else {
            continue;
        };
        if seen < PROBE_MESSAGES {
            (header, parsed.clock(), parsed.size.or(parsed.bytes)).hash(&mut hasher);
        }
        seen += 1;
        let data = parsed.payload();
        wire += usize::from(decode(row(header), Layer::Wire, &data).fit == Fit::Whole);
        memory += usize::from(decode(row(header), Layer::Struct, &data).fit == Fit::Whole);
    }
    if seen == 0 {
        return Err("holds no packets".to_string());
    }
    if wire == memory {
        return Err("its messages fit neither known layout".to_string());
    }
    let layer = if wire > memory {
        Layer::Wire
    } else {
        Layer::Struct
    };
    Ok(Found {
        files,
        layer,
        fingerprint: hasher.finish(),
        tool,
        shown_origin,
        client,
    })
}

/// The sniffer's drains. It empties the injection's buffer every fiftieth of a second or slower, so
/// a run of lines written without a pause is one drain.
#[derive(Default)]
struct Drain {
    last: f64,
    count: usize,
}

impl Drain {
    /// The buffer's size, in server messages: 64 until version 8 of Py4GW_Stealth's shared block, 1024
    /// since (`py4gw/game_thread/shared_block.py`, `EVENT_DEPTH`).
    const HOLDS: [usize; 2] = [64, 1024];

    /// Count a server message written at `at` seconds; whether the drain before it was a full buffer.
    fn is_full_before(&mut self, at: f64) -> bool {
        let new = at - self.last > 0.03;
        let full = new && Self::HOLDS.contains(&self.count);
        self.count = if new { 1 } else { self.count + 1 };
        self.last = at;
        full
    }
}

/// The server a file's own first line shows.
///
/// A server that recorded itself names itself. The sniffer names the client it was attached to, and
/// the client decides the server: ours is reached with a patched copy, because the patch replaces the
/// keys of the handshake (`tools/client/patch-gw.py`), and the untouched `Gw.exe` reaches the live
/// game alone. A file that shows neither is for a person to state.
fn origin_of(head: &serde_json::Value) -> Origin {
    let tool = head["tool"].as_str().unwrap_or_default();
    if matches!(tool, "worldserver" | "asura-world") {
        return Origin::OwnServer;
    }
    if !tool.ends_with("tools/client/sniff-capture.py") && !tool.ends_with("tools/sniff-capture.py")
    {
        return Origin::Unknown;
    }
    // A capture started by process id has a path and no name.
    let client = head["client"]["path"]
        .as_str()
        .or(head["client"]["name"].as_str())
        .unwrap_or_default();
    let program = client
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match program.as_str() {
        "gw.exe" => Origin::Live,
        "gw.kryta.exe" | "gw.custom.exe" => Origin::OwnServer,
        _ => Origin::Unknown,
    }
}

/// Read a recording whole.
pub fn read(found: Found, name: String, origin: Origin) -> io::Result<Recording> {
    let mut reader = found.files.open_at(0)?;
    let mut line = Vec::new();
    let mut offset = 0u64;
    let mut clocks: Vec<(u64, u64, u16, Option<u32>, u16, u32)> = Vec::new();
    let mut broken_lines = 0;
    let mut client_clock = true;
    let mut quality = Quality::default();
    let mut drain = Drain::default();
    let mut notes = Vec::new();
    loop {
        line.clear();
        let length = next_line(&mut reader, &mut line)? as u64;
        if length == 0 {
            break;
        }
        match serde_json::from_slice::<Line>(&line) {
            Ok(parsed) => {
                if parsed.record.as_deref() == Some("note")
                    && let Some(text) = &parsed.text
                {
                    notes.push((parsed.clock(), text.to_string()));
                }
                if let Some(header) = parsed.message() {
                    client_clock &= parsed.client_clock().is_some();
                    let decoded = decode(row(header), found.layer, &parsed.payload());
                    quality.cut += usize::from(decoded.fit == Fit::Cut);
                    quality.misfit += usize::from(decoded.fit == Fit::Misfit);
                    if let (Some(at), true) = (parsed.t, header & FROM_CLIENT == 0) {
                        quality.full += usize::from(drain.is_full_before(at));
                    }
                    let number = |at: usize| match decoded.parts.get(at)?.value {
                        Value::Number(number) => Some(number),
                        _ => None,
                    };
                    // The player's number, then the map.
                    let map = if header == LOAD_INFO { number(1) } else { None };
                    let agent = if header == CONTROLLED {
                        number(0)
                    } else {
                        decoded.agent()
                    };
                    let property = if PROPERTIES.contains(&header) {
                        number(0)
                    } else {
                        None
                    };
                    clocks.push((
                        parsed.clock(),
                        offset,
                        header,
                        map,
                        property.and_then(|id| u16::try_from(id).ok()).unwrap_or(0),
                        agent.unwrap_or(0),
                    ));
                }
            }
            Err(_) if line.iter().all(u8::is_ascii_whitespace) => {}
            Err(_) => broken_lines += 1,
        }
        offset += length;
    }
    // The two directions are drained separately, so a line can be a little out of order.
    clocks.sort_by_key(|(clock, ..)| *clock);
    let start = clocks.first().map_or(0, |(clock, ..)| *clock);
    let mut visits = vec![Visit {
        map: None,
        first: 0,
        player: None,
    }];
    let mut loading = false;
    let mut messages = Vec::with_capacity(clocks.len());
    for (index, (clock, offset, header, map, property, agent)) in clocks.into_iter().enumerate() {
        if header == LOAD_HEAD {
            visits.push(Visit {
                map: None,
                first: index,
                player: None,
            });
            loading = true;
        }
        if header == LOAD_INFO {
            if !loading {
                visits.push(Visit {
                    map: None,
                    first: index,
                    player: None,
                });
            }
            loading = false;
            if let Some(visit) = visits.last_mut() {
                visit.map = map;
            }
        }
        if header == CONTROLLED
            && let Some(visit) = visits.last_mut()
        {
            visit.player = visit.player.or((agent != 0).then_some(agent));
        }
        messages.push(Message {
            time: u32::try_from(clock - start).unwrap_or(u32::MAX),
            offset,
            header,
            visit: u16::try_from(visits.len() - 1).unwrap_or(u16::MAX),
            property,
            agent,
        });
    }
    let both_directions = messages
        .iter()
        .any(|message| message.header & FROM_CLIENT != 0);
    Ok(Recording {
        found,
        name,
        origin,
        messages,
        visits,
        both_directions,
        broken_lines,
        copies: Vec::new(),
        start: client_clock.then_some(start),
        quality,
        notes: notes
            .into_iter()
            .map(|(clock, text)| {
                (
                    u32::try_from(clock.saturating_sub(start)).unwrap_or(u32::MAX),
                    text,
                )
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("kryta-catalog-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a scratch folder");
        folder
    }

    /// Preforged's shape: a tick, a visit to map 146, then an attribute total.
    const LOG: &str = concat!(
        "{\"event\":\"schema\",\"opcode\":57,\"fields\":[57,16,260]}\n",
        "{\"event\":\"packet\",\"direction\":\"StoC\",\"tick_ms\":1000,\"opcode\":30,\"bytes\":8,\"hex\":\"1e00000027000000\"}\n",
        "{\"event\":\"packet\",\"direction\":\"StoC\",\"tick_ms\":1100,\"opcode\":380,\"bytes\":20,\"hex\":\"7c0100001f0000001f0000000000000000000000\"}\n",
        "{\"event\":\"packet\",\"direction\":\"StoC\",\"tick_ms\":1200,\"opcode\":410,\"bytes\":32,\"hex\":\"9a01000001000000920000000100000000000000000000000000000000000000\"}\n",
        "{\"event\":\"packet\",\"direction\":\"StoC\",\"tick_ms\":1300,\"opcode\":57,\"bytes\":12,\"hex\":\"390000001f00000005000000\"}\n",
    );

    fn read_all(folder: &Path) -> Vec<Recording> {
        candidates(folder)
            .into_iter()
            .filter_map(|files| probe(files).ok())
            .map(|found| read(found, String::new(), Origin::Unknown).expect("reads"))
            .collect()
    }

    #[test]
    fn a_blind_log_gives_up_its_layout_and_its_visits() {
        let folder = folder("blind");
        std::fs::write(folder.join("a.jsonl"), LOG).expect("writes");
        let read = read_all(&folder);
        assert_eq!(read[0].found.layer, Layer::Struct);
        assert_eq!(read[0].messages.len(), 4, "a schema line is no message");
        assert_eq!(
            read[0]
                .visits
                .iter()
                .map(|visit| visit.map)
                .collect::<Vec<_>>(),
            [None, Some(146)]
        );
        assert_eq!(read[0].messages[3].time, 300);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_log_split_inside_a_line_reads_as_one() {
        let folder = folder("split");
        let (one, two) = LOG.split_at(LOG.len() - 40);
        std::fs::write(folder.join("a.jsonl.part001"), one).expect("writes");
        std::fs::write(folder.join("a.jsonl.part002"), two).expect("writes");
        let read = read_all(&folder);
        assert_eq!(read.len(), 1);
        assert_eq!((read[0].messages.len(), read[0].broken_lines), (4, 0));
        let last = read[0].messages[3];
        assert_eq!(
            read[0].found.files.payload_at(last.offset),
            from_hex("390000001f00000005000000")
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_file_without_packets_is_refused_with_a_reason() {
        let folder = folder("none");
        std::fs::write(folder.join("a.jsonl"), "{\"t\":1,\"map_id\":148}\n").expect("writes");
        std::fs::write(folder.join("b.log"), "[2026] info: started\n").expect("writes");
        let refused: Vec<String> = candidates(&folder)
            .into_iter()
            .filter_map(|files| probe(files).err())
            .collect();
        assert_eq!(refused, ["holds no packets", "not a JSON-lines file"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_file_shows_its_server_by_its_tool_or_its_client() {
        let of = |head: serde_json::Value| origin_of(&head);
        let sniffer = "tools/client/sniff-capture.py";
        assert_eq!(
            of(serde_json::json!({"tool": "worldserver"})),
            Origin::OwnServer
        );
        assert_eq!(
            of(serde_json::json!({"tool": sniffer, "client": {"name": "Gw.kryta.exe"}})),
            Origin::OwnServer
        );
        assert_eq!(
            of(
                serde_json::json!({"tool": sniffer, "client": {"name": null, "path": "C:\\GW1\\Gw.exe"}})
            ),
            Origin::Live
        );
        assert_eq!(
            of(serde_json::json!({"tool": sniffer, "client": {"name": "Gw.other.exe"}})),
            Origin::Unknown
        );
        assert_eq!(
            of(serde_json::json!({"client": {"name": "Gw.exe"}})),
            Origin::Unknown
        );
    }
}
