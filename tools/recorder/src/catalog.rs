//! What the recordings hold, all together.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::decode::{Decoded, Fit, Value, decode, kind_name};
use crate::names::row;
use crate::settings::Settings;
use crate::source::{self, Found, Message, Origin, Recording};

/// How many occurrences a question looks at when there are more.
const SAMPLE: usize = 5000;
/// How many moments say what is usual.
const USUAL_SAMPLE: usize = 20_000;
/// How many different values of a field are counted one by one.
const DISTINCT: usize = 200;

/// One occurrence: a recording and a message in it.
pub type Place = (u32, u32);

/// Everything that was read.
#[derive(Debug, Default)]
pub struct Catalog {
    /// The recordings, by name.
    pub recordings: Vec<Recording>,
    /// Files that are no packet recording, and why.
    pub refused: Vec<(String, String)>,
    /// Every occurrence of every message.
    pub places: BTreeMap<u16, Vec<Place>>,
    /// Names of maps.
    pub maps: HashMap<u32, String>,
}

/// What to look for among all messages. An empty part is not asked about.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// The message.
    pub header: Option<u16>,
    /// A number one of its fields holds.
    pub value: Option<u32>,
    /// A map, by its number or a part of its name.
    pub map: String,
    /// Where it was recorded.
    pub origin: Option<Origin>,
}

/// How far a read has come, for the window.
#[derive(Debug, Default)]
pub struct Progress {
    /// Files to read.
    pub total: AtomicUsize,
    /// Files read.
    pub done: AtomicUsize,
}

/// A message that is found near another.
#[derive(Debug, Clone)]
pub struct Companion {
    /// Its header.
    pub header: u16,
    /// In how many of the looked-at occurrences it is near.
    pub with: usize,
    /// The share of ordinary moments that have it near: what is usual.
    pub usual: f64,
    /// How many times its nearest instance came first.
    pub before: usize,
}

/// What a field held.
#[derive(Debug, Clone)]
pub struct FieldValues {
    /// The field's place in the message.
    pub place: usize,
    /// Its kind, in a word.
    pub kind: &'static str,
    /// The values, most frequent first.
    pub values: Vec<(String, usize)>,
    /// Whether there were more different values than are counted.
    pub many: bool,
    /// The smallest and the largest, for a number.
    pub range: Option<(u32, u32)>,
}

/// The answer to "what do we have about this message".
#[derive(Debug, Clone)]
pub struct About {
    /// The message.
    pub header: u16,
    /// How many occurrences were looked at.
    pub looked_at: usize,
    /// What is near it, most telling first.
    pub companions: Vec<Companion>,
    /// What its fields held.
    pub fields: Vec<FieldValues>,
    /// How many of the looked-at messages were whole, cut and so on.
    pub fits: Vec<(Fit, usize)>,
}

/// A message near another one.
#[derive(Debug, Clone)]
pub struct Near {
    /// Which message.
    pub index: usize,
    /// Milliseconds from the one asked about.
    pub delta: i64,
    /// Its header.
    pub header: u16,
    /// Its fields.
    pub decoded: Decoded,
    /// The share of ordinary moments that have it near.
    pub usual: f64,
}

impl Catalog {
    /// Read every folder of the settings.
    pub fn build(root: &Path, settings: &Settings, progress: &Progress) -> Self {
        let mut found: Vec<(usize, Found, String)> = Vec::new();
        let mut refused = Vec::new();
        let mut seen: HashMap<(u64, u64), usize> = HashMap::new();
        let mut copies: Vec<Vec<String>> = Vec::new();
        let mut known_paths = HashSet::new();
        for (order, folder) in settings.folders.iter().enumerate() {
            let folder_path = root.join(folder);
            if !folder_path.exists() {
                refused.push((folder.clone(), "the folder is not there".to_string()));
                continue;
            }
            for files in source::candidates(&folder_path) {
                if !known_paths.insert(files.path().to_path_buf()) {
                    continue;
                }
                let name = shown_path(root, files.path());
                let bytes = files.bytes;
                match source::probe(files) {
                    Err(why) => refused.push((name, why)),
                    Ok(one) => {
                        // The same recording at the same length is a plain copy: it is not read twice.
                        if let Some(index) = seen.get(&(one.fingerprint, bytes)) {
                            copies[*index].push(name);
                            continue;
                        }
                        seen.insert((one.fingerprint, bytes), found.len());
                        copies.push(Vec::new());
                        found.push((order, one, name));
                    }
                }
            }
        }
        progress.total.store(found.len(), Ordering::Relaxed);
        let (recordings, broken) = read_all(found, copies, settings, progress);
        refused.extend(broken);
        let recordings = keep_longest(recordings);
        let mut places: BTreeMap<u16, Vec<Place>> = BTreeMap::new();
        for (index, recording) in recordings.iter().enumerate() {
            for (at, message) in recording.messages.iter().enumerate() {
                places
                    .entry(message.header)
                    .or_default()
                    .push((index as u32, at as u32));
            }
        }
        Self {
            recordings,
            refused,
            places,
            maps: map_names(&root.join(&settings.maps)),
        }
    }

    /// The message at a place.
    pub fn message(&self, place: Place) -> Message {
        self.recordings[place.0 as usize].messages[place.1 as usize]
    }

    /// How many messages there are.
    pub fn total(&self) -> usize {
        self.recordings
            .iter()
            .map(|recording| recording.messages.len())
            .sum()
    }

    /// A message's fields, read from the disk.
    pub fn read(&self, place: Place) -> Decoded {
        let recording = &self.recordings[place.0 as usize];
        let message = recording.messages[place.1 as usize];
        let data = recording.found.files.payload_at(message.offset);
        decode(row(message.header), recording.found.layer, &data)
    }

    /// Every message's bytes in one recording.
    pub fn payloads(&self, recording: usize) -> Vec<Vec<u8>> {
        let recording = &self.recordings[recording];
        let index: HashMap<u64, usize> = recording
            .messages
            .iter()
            .enumerate()
            .map(|(index, message)| (message.offset, index))
            .collect();
        let mut payloads = vec![Vec::new(); recording.messages.len()];
        recording.found.files.scan(
            |offset| index.contains_key(&offset),
            |offset, data| payloads[index[&offset]] = data,
        );
        payloads
    }

    /// The messages that answer a query, up to `most`.
    pub fn search(&self, query: &Query, most: usize) -> Vec<Place> {
        let map = query.map.trim().to_ascii_lowercase();
        let visit_fits: Vec<Vec<bool>> = self
            .recordings
            .iter()
            .map(|recording| {
                let fits = |visit: &source::Visit| {
                    map.is_empty()
                        || visit.map.is_some_and(|id| {
                            id.to_string() == map
                                || self.map_name(visit.map).to_ascii_lowercase().contains(&map)
                        })
                };
                recording.visits.iter().map(fits).collect()
            })
            .collect();
        let fits = |place: Place| {
            let recording = &self.recordings[place.0 as usize];
            let message = &recording.messages[place.1 as usize];
            query.origin.is_none_or(|origin| origin == recording.origin)
                && query.header.is_none_or(|header| header == message.header)
                && visit_fits[place.0 as usize][message.visit as usize]
        };
        let candidates: Vec<Place> = match query.header {
            Some(header) => self.places.get(&header).cloned().unwrap_or_default(),
            None => self.places.values().flatten().copied().collect(),
        };
        let mut by_recording: BTreeMap<u32, HashMap<u64, u32>> = BTreeMap::new();
        for place in candidates.into_iter().filter(|place| fits(*place)) {
            by_recording
                .entry(place.0)
                .or_default()
                .insert(self.message(place).offset, place.1);
        }
        let Some(value) = query.value else {
            let mut places: Vec<Place> = by_recording
                .into_iter()
                .flat_map(|(recording, offsets)| {
                    offsets.into_values().map(move |at| (recording, at))
                })
                .collect();
            places.sort_unstable();
            places.truncate(most);
            return places;
        };
        let queue = Mutex::new(by_recording.into_iter().collect::<Vec<_>>());
        let found: Mutex<Vec<Place>> = Mutex::default();
        let workers = std::thread::available_parallelism()
            .map_or(4, usize::from)
            .min(8);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let next = queue.lock().expect("no worker panics").pop();
                        let Some((index, offsets)) = next else { break };
                        let recording = &self.recordings[index as usize];
                        let mut own = Vec::new();
                        recording.found.files.scan(
                            |offset| offsets.contains_key(&offset),
                            |offset, data| {
                                let at = offsets[&offset];
                                let header = recording.messages[at as usize].header;
                                if decode(row(header), recording.found.layer, &data).holds(value) {
                                    own.push((index, at));
                                }
                            },
                        );
                        found.lock().expect("no worker panics").extend(own);
                    }
                });
            }
        });
        let mut places = found.into_inner().expect("no worker panics");
        places.sort_unstable();
        places.truncate(most);
        places
    }

    /// A map's name, or its number.
    pub fn map_name(&self, map: Option<u32>) -> String {
        match map {
            None => "map not shown".to_string(),
            Some(map) => match self.maps.get(&map) {
                Some(name) => format!("{name} ({map})"),
                None => format!("map {map}"),
            },
        }
    }

    /// The messages within `window` milliseconds of a place, itself left out.
    fn near(&self, place: Place, window: u32) -> impl Iterator<Item = usize> + '_ {
        let messages = &self.recordings[place.0 as usize].messages;
        let at = place.1 as usize;
        let time = messages[at].time;
        let before = messages[..at]
            .iter()
            .rev()
            .take_while(move |message| time - message.time <= window)
            .count();
        let after = messages[at + 1..]
            .iter()
            .take_while(move |message| message.time - time <= window)
            .count();
        (at - before..=at + after).filter(move |index| *index != at)
    }

    /// For each message, the share of ordinary moments that have it near.
    pub fn usual(&self, window: u32) -> HashMap<u16, f64> {
        let total = self.total();
        let step = (total / USUAL_SAMPLE).max(1);
        let mut counts: HashMap<u16, usize> = HashMap::new();
        let mut moments = 0;
        let mut skip = 0;
        for (index, recording) in self.recordings.iter().enumerate() {
            let mut at = skip;
            while at < recording.messages.len() {
                moments += 1;
                let near: HashSet<u16> = self
                    .near((index as u32, at as u32), window)
                    .map(|index| recording.messages[index].header)
                    .collect();
                for header in near {
                    *counts.entry(header).or_default() += 1;
                }
                at += step;
            }
            skip = at - recording.messages.len();
        }
        counts
            .into_iter()
            .map(|(header, count)| (header, count as f64 / moments.max(1) as f64))
            .collect()
    }

    /// What there is to know about one message.
    pub fn about(&self, header: u16, window: u32, usual: &HashMap<u16, f64>) -> About {
        let places = self
            .places
            .get(&header)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let step = places.len().div_ceil(SAMPLE).max(1);
        let sample: Vec<Place> = places.iter().copied().step_by(step).collect();
        About {
            header,
            looked_at: sample.len(),
            companions: self.companions(&sample, header, window, usual),
            fits: Vec::new(),
            fields: Vec::new(),
        }
        .with_values(self, &sample)
    }

    fn companions(
        &self,
        sample: &[Place],
        own: u16,
        window: u32,
        usual: &HashMap<u16, f64>,
    ) -> Vec<Companion> {
        // For each neighbour, how often it is near and how often its nearest instance came first.
        let mut counts: HashMap<u16, (usize, usize)> = HashMap::new();
        for place in sample {
            let messages = &self.recordings[place.0 as usize].messages;
            let at = place.1 as usize;
            let mut nearest: HashMap<u16, usize> = HashMap::new();
            for index in self.near(*place, window) {
                let header = messages[index].header;
                let best = nearest.entry(header).or_insert(index);
                if index.abs_diff(at) < best.abs_diff(at) {
                    *best = index;
                }
            }
            for (header, index) in nearest {
                let count = counts.entry(header).or_default();
                count.0 += 1;
                count.1 += usize::from(index < at);
            }
        }
        let score = |companion: &Companion| {
            let share = companion.with as f64 / sample.len() as f64;
            share * (share / companion.usual.max(1e-6)).ln()
        };
        let mut companions: Vec<Companion> = counts
            .into_iter()
            .filter(|(header, _)| *header != own)
            .map(|(header, (with, before))| Companion {
                header,
                with,
                before,
                usual: usual.get(&header).copied().unwrap_or(0.0),
            })
            .filter(|companion| score(companion) > 0.05)
            .collect();
        companions.sort_by(|a, b| score(b).total_cmp(&score(a)).then(a.header.cmp(&b.header)));
        companions.truncate(40);
        companions
    }

    /// The messages around a place, in order, itself included.
    pub fn around(&self, place: Place, window: u32, usual: &HashMap<u16, f64>) -> Vec<Near> {
        let messages = &self.recordings[place.0 as usize].messages;
        let at = place.1 as usize;
        let mut indexes: Vec<usize> = self.near(place, window).collect();
        // The nearest ones, when a map load puts thousands in the window.
        indexes.sort_by_key(|index| index.abs_diff(at));
        indexes.truncate(400);
        indexes.push(at);
        indexes.sort_unstable();
        indexes
            .into_iter()
            .map(|index| Near {
                index,
                delta: i64::from(messages[index].time) - i64::from(messages[at].time),
                header: messages[index].header,
                decoded: self.read((place.0, index as u32)),
                usual: usual.get(&messages[index].header).copied().unwrap_or(0.0),
            })
            .collect()
    }
}

impl About {
    fn with_values(mut self, catalog: &Catalog, sample: &[Place]) -> Self {
        struct Tally {
            kind: &'static str,
            values: HashMap<String, usize>,
            many: bool,
            range: Option<(u32, u32)>,
        }
        let mut fits: Vec<(Fit, usize)> = Vec::new();
        let mut tallies: BTreeMap<usize, Tally> = BTreeMap::new();
        for place in sample {
            let decoded = catalog.read(*place);
            match fits.iter_mut().find(|(fit, _)| *fit == decoded.fit) {
                Some((_, count)) => *count += 1,
                None => fits.push((decoded.fit, 1)),
            }
            for part in decoded.parts {
                let tally = tallies.entry(part.place).or_insert_with(|| Tally {
                    kind: kind_name(part.kind),
                    values: HashMap::new(),
                    many: false,
                    range: None,
                });
                if let Value::Number(n) = part.value {
                    let (low, high) = tally.range.unwrap_or((n, n));
                    tally.range = Some((low.min(n), high.max(n)));
                }
                let text = part.value.to_string();
                if let Some(count) = tally.values.get_mut(&text) {
                    *count += 1;
                } else if tally.values.len() < DISTINCT {
                    tally.values.insert(text, 1);
                } else {
                    tally.many = true;
                }
            }
        }
        self.fits = fits;
        self.fields = tallies
            .into_iter()
            .map(|(place, tally)| {
                let mut values: Vec<(String, usize)> = tally.values.into_iter().collect();
                values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                FieldValues {
                    place,
                    kind: tally.kind,
                    values,
                    many: tally.many,
                    range: tally.range,
                }
            })
            .collect();
        self
    }
}

type Read = (Vec<(usize, Recording)>, Vec<(String, String)>);

fn read_all(
    found: Vec<(usize, Found, String)>,
    copies: Vec<Vec<String>>,
    settings: &Settings,
    progress: &Progress,
) -> Read {
    let queue = Mutex::new(found.into_iter().zip(copies).collect::<Vec<_>>());
    let results: Mutex<Read> = Mutex::default();
    let workers = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .min(8);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().expect("no worker panics").pop();
                    let Some(((order, one, name), copies)) = next else {
                        break;
                    };
                    let origin = settings.origin(&name).unwrap_or(one.shown_origin);
                    let read = source::read(one, name.clone(), origin);
                    let mut results = results.lock().expect("no worker panics");
                    match read {
                        Ok(mut recording) => {
                            recording.copies = copies;
                            results.0.push((order, recording));
                        }
                        Err(error) => results.1.push((name, error.to_string())),
                    }
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    results.into_inner().expect("no worker panics")
}

/// Of the copies of one recording, the longest; of equal ones, the first folder's. A piece cut out
/// of another recording counts as a copy of it, or its events would be counted twice.
fn keep_longest(mut read: Vec<(usize, Recording)>) -> Vec<Recording> {
    read.sort_by(|(order_a, a), (order_b, b)| {
        b.messages
            .len()
            .cmp(&a.messages.len())
            .then(order_a.cmp(order_b))
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut kept: Vec<Recording> = Vec::new();
    let mut by_fingerprint: HashMap<u64, usize> = HashMap::new();
    for (_, recording) in read {
        match by_fingerprint.get(&recording.found.fingerprint) {
            Some(index) => {
                let same = &mut kept[*index].copies;
                same.push(recording.name);
                same.extend(recording.copies);
            }
            None => {
                // Longest first, so what a piece was cut from is already here.
                if let Some(whole) = kept.iter_mut().find(|whole| recording.is_piece_of(whole)) {
                    whole.copies.push(recording.name);
                    whole.copies.extend(recording.copies);
                    continue;
                }
                by_fingerprint.insert(recording.found.fingerprint, kept.len());
                kept.push(recording);
            }
        }
    }
    kept.sort_by(|a, b| a.name.cmp(&b.name));
    kept
}

/// A path as it is shown and stated: relative to the repository, with forward slashes.
pub fn shown_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The names in a flavor's maps folder, where every `basic.json` states its map's id and name, or in
/// one file that lists them by id.
pub fn map_names(folder: &Path) -> HashMap<u32, String> {
    if folder.is_file() {
        let text = std::fs::read_to_string(folder).unwrap_or_default();
        return serde_json::from_str(&text).unwrap_or_default();
    }
    let mut names = HashMap::new();
    let mut folders = vec![PathBuf::from(folder)];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if entry.file_name() == "basic.json"
                && let Ok(text) = std::fs::read_to_string(&path)
                && let Ok(map) = serde_json::from_str::<serde_json::Value>(&text)
                && let (Some(id), Some(name)) = (map["map_id"].as_u64(), map["name"].as_str())
            {
                names.insert(id as u32, name.to_string());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files a stranger could hand over: each is read or refused, and none brings the program down.
    #[test]
    fn broken_and_hostile_files_are_survived() {
        let folder =
            std::env::temp_dir().join(format!("kryta-catalog-hostile-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let good = r#"{"direction":"StoC","tick":5,"header":30,"data":"1e00000032000000"}"#;
        let strange = [
            ("empty", String::new()),
            ("noise", "\u{0}\u{1}{{{[[".repeat(50)),
            ("deep", "[".repeat(200_000)),
            (
                "long",
                format!("{good}\n{{\"direction\":\"{}", "x".repeat(5 << 20)),
            ),
            (
                "clock",
                format!(
                    "{good}\n{}\n{good}",
                    good.replace(":5,", ":18446744073709551615,")
                ),
            ),
            (
                "time",
                format!("{good}\n{}", good.replace("\"tick\":5", "\"t\":1e308")),
            ),
            (
                "header",
                format!("{good}\n{}", good.replace(":30,", ":4294967295,")),
            ),
            (
                "odd hex",
                format!("{good}\n{}", good.replace("1e00", "1e0")),
            ),
            (
                "no hex",
                format!("{good}\n{}", good.replace("1e00", "zz\u{e9}")),
            ),
            (
                "lists",
                format!(
                    "{good}\n{}",
                    good.replace(":30,", ":219,")
                        .replace("32000000", "ffffffff")
                ),
            ),
            ("cut", format!("{good}\n{}", &good[..20])),
        ];
        for (name, text) in &strange {
            std::fs::write(folder.join(format!("{name}.jsonl")), text).expect("a file");
        }
        let settings = Settings {
            folders: vec![folder.to_string_lossy().into_owned()],
            ..Settings::default()
        };
        let catalog = Catalog::build(Path::new(""), &settings, &Progress::default());
        let history = crate::events::History::build(
            &catalog.recordings,
            &crate::knowledge::Knowledge::default(),
        );
        let usual = catalog.usual(250);
        for index in 0..catalog.recordings.len() {
            crate::clean::clean(&catalog, index);
            history.story(index);
            catalog.around((index as u32, 0), 250, &usual);
        }
        assert!(catalog.recordings.len() + catalog.refused.len() > 0);
        assert!(
            catalog
                .refused
                .iter()
                .any(|(name, _)| name.contains("deep"))
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Twenty seconds of a clock that ticks ten times a second, and every five seconds an attribute
    /// total with its points left.
    fn log(shift: u64) -> String {
        let mut text = String::new();
        let mut line = |tick: u64, opcode: u16, hex: &str| {
            text.push_str(&format!(
                "{{\"direction\":\"StoC\",\"tick_ms\":{},\"opcode\":{opcode},\"hex\":\"{hex}\"}}\n",
                shift + tick
            ));
        };
        for tick in 0..200 {
            line(tick * 100, 0x1E, "1e00000027000000");
            if tick % 50 == 0 {
                line(tick * 100 + 10, 0x39, "390000001f00000005000000");
                line(tick * 100 + 20, 0x38, "380000001f00000005000000");
            }
        }
        text
    }

    fn catalog(name: &str, files: &[(&str, String)]) -> Catalog {
        let root =
            std::env::temp_dir().join(format!("kryta-catalog-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("makes it");
            std::fs::write(path, text).expect("writes");
        }
        let settings = Settings {
            folders: vec!["one".into(), "two".into()],
            ..Settings::default()
        };
        Catalog::build(&root, &settings, &Progress::default())
    }

    #[test]
    fn what_comes_together_ranks_above_what_is_always_there() {
        let catalog = catalog(
            "together",
            &[("one/a.jsonl", log(0)), ("two/b.jsonl", log(7))],
        );
        assert_eq!(catalog.places[&0x39].len(), 8);
        let usual = catalog.usual(250);
        let about = catalog.about(0x39, 250, &usual);
        assert_eq!(about.companions[0].header, 0x38);
        assert_eq!(
            (about.companions[0].with, about.companions[0].before),
            (8, 0)
        );
        let clock = about
            .companions
            .iter()
            .position(|companion| companion.header == 0x1E);
        assert_ne!(clock, Some(0));
        assert_eq!(about.fields[1].values, [("5".to_string(), 8)]);
    }

    #[test]
    fn a_piece_of_a_recording_is_not_counted_again() {
        let piece: String = log(0)
            .lines()
            .skip(100)
            .take(9)
            .map(|line| format!("{line}\n"))
            .collect();
        let other = log(3);
        let files = [
            ("one/a.jsonl", log(0)),
            ("one/b.jsonl", other),
            ("two/piece.jsonl", piece),
        ];
        let catalog = catalog("piece", &files);
        assert_eq!(
            catalog.recordings.len(),
            2,
            "another run at other times is no piece"
        );
        assert_eq!(catalog.recordings[0].copies, ["two/piece.jsonl"]);
    }

    #[test]
    fn a_copy_is_counted_once_and_the_longest_is_kept() {
        let files = [
            ("one/a.jsonl", log(0)),
            ("two/a.jsonl", log(0)),
            ("two/b.jsonl", log(0) + &log(40_000)),
        ];
        let catalog = catalog("copies", &files);
        assert_eq!(catalog.recordings.len(), 1);
        assert_eq!(catalog.recordings[0].name, "two/b.jsonl");
        assert_eq!(catalog.recordings[0].copies, ["one/a.jsonl", "two/a.jsonl"]);
    }
}
