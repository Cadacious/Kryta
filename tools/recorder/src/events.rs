//! What happens in a recording: its messages put together into events.
//!
//! The server ends each of its steps with `WORLD_SIMULATION_TICK`, so the messages between two of
//! them were sent together. An event is what one step says about one agent. A message that names no
//! agent is about the player. What a client asks for belongs to the player's next event, when that
//! follows soon enough to be the answer. A map load is one event.
//!
//! Messages that are always there, a walk or the clock, are left out: a kind that is in a large share
//! of all the steps says nothing about any of them.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::catalog::Place;
use crate::knowledge::{Knowledge, Known, Wanted};
use crate::names::{FROM_CLIENT, name};
use crate::source::{Kind, Message, Origin, Recording};

/// `WORLD_SIMULATION_TICK`.
const TICK: u16 = 0x001E;
/// `INSTANCE_LOAD_HEAD`.
const LOAD_HEAD: u16 = 0x017C;
/// Without a tick between them, messages this far apart are not one step.
const STEP_GAP: u32 = 60;
/// How long an answer may take, in milliseconds.
const ANSWER: u32 = 600;
/// A kind in more than this share of the seconds of play is background.
const CONSTANT: f64 = 0.12;

/// Whom an event is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Subject {
    /// The player.
    Player,
    /// Any other agent.
    Other,
    /// A map load.
    Load,
}

impl Subject {
    /// The word in the data files.
    pub fn text(self) -> &'static str {
        match self {
            Subject::Player => "player",
            Subject::Other => "other",
            Subject::Load => "load",
        }
    }

    /// The subject a word names.
    pub fn parse(text: &str) -> Option<Self> {
        [Subject::Player, Subject::Other, Subject::Load]
            .into_iter()
            .find(|one| one.text() == text)
    }
}

/// One thing that happened.
#[derive(Debug, Clone)]
pub struct Event {
    /// Whom it is about.
    pub subject: Subject,
    /// The kinds of message in it, background left out.
    pub kinds: BTreeSet<Kind>,
    /// Its messages, by index in the recording.
    pub messages: Vec<u32>,
}

/// Whom a message is about, and its kind. Every monster casts all the time and the player does not,
/// so what is constant is asked for each apart.
pub type About = (Subject, Kind);

/// Whom a message is about, in the world.
fn about(recording: &Recording, message: &Message) -> Subject {
    let player = recording.visits[message.visit as usize].player;
    if message.agent == 0 || Some(message.agent) == player {
        Subject::Player
    } else {
        Subject::Other
    }
}

/// Kinds that are there most of the time.
pub fn background<'a>(recordings: impl Iterator<Item = &'a Recording>) -> HashSet<About> {
    let mut seconds = 0usize;
    let mut counts: HashMap<About, usize> = HashMap::new();
    for recording in recordings {
        let mut now = u32::MAX;
        let mut seen: HashSet<About> = HashSet::new();
        for message in &recording.messages {
            if message.time / 1000 != now {
                now = message.time / 1000;
                seconds += 1;
                seen.clear();
            }
            let about = (about(recording, message), message.kind());
            if seen.insert(about) {
                *counts.entry(about).or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count as f64 > CONSTANT * seconds as f64)
        .map(|(kind, _)| kind)
        .collect()
}

/// The events of a recording, in order.
pub fn events(recording: &Recording, background: &HashSet<About>) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    let mut step: HashMap<Option<u32>, usize> = HashMap::new();
    let mut asked: Vec<u32> = Vec::new();
    let mut loading: Option<usize> = None;
    let mut last = 0;
    for (index, message) in recording.messages.iter().enumerate() {
        let at = index as u32;
        if message.header == LOAD_HEAD {
            events.push(Event {
                subject: Subject::Load,
                kinds: BTreeSet::new(),
                messages: Vec::new(),
            });
            loading = Some(events.len() - 1);
            step.clear();
        }
        let player = recording.visits[message.visit as usize].player;
        if let Some(load) = loading {
            // The first step of the world ends the load.
            if message.header == TICK && player.is_some() {
                loading = None;
            } else {
                events[load].messages.push(at);
                events[load].kinds.insert(message.kind());
            }
            last = message.time;
            continue;
        }
        if message.header == TICK || message.time - last > STEP_GAP {
            step.clear();
        }
        last = message.time;
        if background.contains(&(about(recording, message), message.kind())) {
            continue;
        }
        if message.header & FROM_CLIENT != 0 {
            asked.push(at);
            continue;
        }
        let subject = about(recording, message);
        let agent = (subject == Subject::Other).then_some(message.agent);
        let event = *step.entry(agent).or_insert_with(|| {
            events.push(Event {
                subject,
                kinds: BTreeSet::new(),
                messages: Vec::new(),
            });
            events.len() - 1
        });
        if subject == Subject::Player {
            for ask in asked.drain(..) {
                let request = recording.messages[ask as usize];
                if message.time - request.time <= ANSWER {
                    events[event].messages.push(ask);
                    events[event].kinds.insert(request.kind());
                } else {
                    events.push(alone(ask, request.kind()));
                }
            }
        }
        events[event].messages.push(at);
        events[event].kinds.insert(message.kind());
    }
    events.extend(
        asked
            .into_iter()
            .map(|ask| alone(ask, recording.messages[ask as usize].kind())),
    );
    events.retain(|event| !event.kinds.is_empty());
    events.sort_by_key(|event| event.messages[0]);
    events
}

/// A request nothing answered.
fn alone(ask: u32, kind: Kind) -> Event {
    Event {
        subject: Subject::Player,
        kinds: BTreeSet::from([kind]),
        messages: vec![ask],
    }
}

/// A set of messages that come together, whatever else happens in the same step.
///
/// Two things can happen at once: a level gained while a quest is handed in is one event with two
/// patterns in it. So what is counted and named is the pattern, not the event.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pattern {
    /// Whom it is about.
    pub subject: Subject,
    /// The kinds an event must hold.
    pub kinds: BTreeSet<Kind>,
}

impl Pattern {
    /// Whether an event holds it.
    pub fn is_in(&self, event: &Event) -> bool {
        self.subject == event.subject && self.kinds.is_subset(&event.kinds)
    }
}

/// A kind belongs to another's pattern when it is there in this share of the other's events.
const TOGETHER: f64 = 0.9;
/// A kind seen in fewer events than this proves no pattern: it stands alone.
const ENOUGH: usize = 3;

/// The patterns in a pile of events: for each kind, the kinds that are nearly always with it.
pub fn patterns<'a>(events: impl Iterator<Item = &'a Event>) -> BTreeSet<Pattern> {
    let mut counts: HashMap<(Subject, Kind), usize> = HashMap::new();
    let mut pairs: HashMap<(Subject, Kind, Kind), usize> = HashMap::new();
    for event in events.filter(|event| event.subject != Subject::Load) {
        for kind in &event.kinds {
            *counts.entry((event.subject, *kind)).or_default() += 1;
            for other in &event.kinds {
                if other != kind {
                    *pairs.entry((event.subject, *kind, *other)).or_default() += 1;
                }
            }
        }
    }
    let mut found: HashMap<(Subject, Kind), BTreeSet<Kind>> = counts
        .keys()
        .map(|key| (*key, BTreeSet::from([key.1])))
        .collect();
    for ((subject, kind, other), together) in pairs {
        let all = counts[&(subject, kind)];
        if all >= ENOUGH
            && together as f64 >= TOGETHER * all as f64
            && let Some(kinds) = found.get_mut(&(subject, kind))
        {
            kinds.insert(other);
        }
    }
    let mut patterns: BTreeSet<Pattern> = found
        .into_iter()
        .map(|((subject, _), kinds)| Pattern { subject, kinds })
        .collect();
    patterns.insert(Pattern {
        subject: Subject::Load,
        kinds: BTreeSet::new(),
    });
    patterns
}

/// Finds the patterns an event holds.
#[derive(Debug, Default)]
pub struct Finder {
    patterns: Vec<Pattern>,
    /// The patterns by one of their kinds.
    by_kind: HashMap<Kind, Vec<usize>>,
    load: Option<usize>,
}

impl Finder {
    /// A finder of these patterns. Each is known by its place in the list.
    pub fn new(patterns: Vec<Pattern>) -> Self {
        let mut by_kind: HashMap<Kind, Vec<usize>> = HashMap::new();
        let mut load = None;
        for (index, pattern) in patterns.iter().enumerate() {
            match pattern.kinds.first() {
                Some(kind) => by_kind.entry(*kind).or_default().push(index),
                None if pattern.subject == Subject::Load => load = Some(index),
                None => {}
            }
        }
        Self {
            patterns,
            by_kind,
            load,
        }
    }

    /// The patterns.
    pub fn patterns(&self) -> &[Pattern] {
        &self.patterns
    }

    /// Those an event holds, without the ones that are only a part of another it holds.
    pub fn find(&self, event: &Event) -> Vec<usize> {
        if event.subject == Subject::Load {
            return self.load.into_iter().collect();
        }
        let held: Vec<usize> = event
            .kinds
            .iter()
            .filter_map(|kind| self.by_kind.get(kind))
            .flatten()
            .copied()
            .filter(|index| self.patterns[*index].is_in(event))
            .collect();
        let part = |a: usize, b: usize| {
            let (a, b) = (&self.patterns[a].kinds, &self.patterns[b].kinds);
            a.len() < b.len() && a.is_subset(b)
        };
        held.iter()
            .copied()
            .filter(|one| !held.iter().any(|other| part(*one, *other)))
            .collect()
    }
}

/// Events with the same kinds about the same subject.
#[derive(Debug, Clone)]
pub struct Shape {
    /// Whom they are about.
    pub subject: Subject,
    /// Their kinds.
    pub kinds: BTreeSet<Kind>,
    /// The patterns they hold.
    pub holds: Vec<usize>,
    /// How many of them are from the live game.
    pub live: usize,
}

/// How far something wanted has been recorded on the live game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    /// So many events hold all of it.
    Recorded(usize),
    /// Some of its messages were recorded, never all in one event.
    Partly,
    /// None of its messages was recorded.
    Missing,
    /// Messages cannot show it: a person has to look.
    Person,
}

/// Everything that happens in the recordings.
#[derive(Debug, Default)]
pub struct History {
    finder: Finder,
    /// How many of the patterns were seen before; those after them are new.
    known: usize,
    /// How often each was seen before.
    before: Vec<usize>,
    shapes: Vec<Shape>,
    /// For each recording, its events: the shape and the first message.
    events: Vec<Vec<(u32, u32)>>,
    /// For each pattern, where it happens.
    places: Vec<Vec<Place>>,
    /// Whether it happens anywhere but on our own server, which can be wrong in ways of its own.
    outside: Vec<bool>,
}

/// The kinds of an event that none of these patterns explains.
fn unexplained(finder: &Finder, event: &Event) -> BTreeSet<Kind> {
    if event.subject == Subject::Load {
        return BTreeSet::new();
    }
    let mut left = event.kinds.clone();
    for index in finder.find(event) {
        for kind in &finder.patterns()[index].kinds {
            left.remove(kind);
        }
    }
    left
}

/// What the live recordings show, to be kept as known.
pub fn learn(recordings: &[Recording], wanted: &[Wanted]) -> Known {
    let live = || {
        recordings
            .iter()
            .filter(|recording| recording.origin == Origin::Live)
    };
    let background = background(live());
    let all: Vec<Event> = live()
        .flat_map(|recording| events(recording, &background))
        .collect();
    let mut patterns = patterns(all.iter());
    // A kind can lack one of its companions now and then. What is left over then was seen too.
    let finder = Finder::new(patterns.iter().cloned().collect());
    for event in &all {
        let kinds = unexplained(&finder, event);
        if !kinds.is_empty() {
            patterns.insert(Pattern {
                subject: event.subject,
                kinds,
            });
        }
    }
    let finder = Finder::new(patterns.into_iter().collect());
    let mut times = vec![0; finder.patterns().len()];
    for event in &all {
        for index in finder.find(event) {
            times[index] += 1;
        }
    }
    let patterns = finder
        .patterns()
        .iter()
        .cloned()
        .zip(times)
        .filter(|(_, times)| *times > 0)
        .collect();
    let clients = live()
        .filter_map(|recording| recording.found.client.clone())
        .collect();
    let recorded = wanted
        .iter()
        .filter(|wanted| !wanted.needs.is_empty())
        .map(|wanted| {
            let holds = |event: &&Event| {
                event.subject != Subject::Load && wanted.needs.is_subset(&event.kinds)
            };
            (wanted.title.clone(), all.iter().filter(holds).count())
        })
        .filter(|(_, times)| *times > 0)
        .collect();
    Known {
        background,
        patterns,
        clients,
        recorded,
    }
}

impl History {
    /// Find what happens in the recordings.
    pub fn build(recordings: &[Recording], knowledge: &Knowledge) -> Self {
        let known = knowledge
            .known
            .clone()
            .unwrap_or_else(|| learn(recordings, &knowledge.wanted));
        let mut before: Vec<usize> = known.patterns.iter().map(|(_, times)| *times).collect();
        let mut patterns: Vec<Pattern> = known
            .patterns
            .into_iter()
            .map(|(pattern, _)| pattern)
            .collect();
        for name in &knowledge.names {
            if !patterns.contains(&name.pattern) {
                patterns.push(name.pattern.clone());
                before.push(0);
            }
        }
        let seen_before = patterns.len();
        let finder = Finder::new(patterns.clone());
        let mut by_shape: HashMap<(Subject, BTreeSet<Kind>), usize> = HashMap::new();
        let mut shapes: Vec<Shape> = Vec::new();
        let mut all = Vec::with_capacity(recordings.len());
        let mut new: BTreeSet<Pattern> = BTreeSet::new();
        for recording in recordings {
            let mut own = Vec::new();
            for event in events(recording, &known.background) {
                let first = event.messages[0];
                let key = (event.subject, event.kinds.clone());
                let index = *by_shape.entry(key).or_insert_with(|| {
                    let kinds = unexplained(&finder, &event);
                    if !kinds.is_empty() {
                        new.insert(Pattern {
                            subject: event.subject,
                            kinds,
                        });
                    }
                    shapes.push(Shape {
                        subject: event.subject,
                        kinds: event.kinds.clone(),
                        holds: Vec::new(),
                        live: 0,
                    });
                    shapes.len() - 1
                });
                shapes[index].live += usize::from(recording.origin == Origin::Live);
                own.push((index as u32, first));
            }
            all.push(own);
        }
        patterns.extend(new);
        before.resize(patterns.len(), 0);
        let finder = Finder::new(patterns);
        for shape in &mut shapes {
            shape.holds = finder.find(&Event {
                subject: shape.subject,
                kinds: shape.kinds.clone(),
                messages: Vec::new(),
            });
        }
        let mut places: Vec<Vec<Place>> = vec![Vec::new(); finder.patterns().len()];
        for (recording, own) in all.iter().enumerate() {
            for (shape, first) in own {
                for pattern in &shapes[*shape as usize].holds {
                    places[*pattern].push((recording as u32, *first));
                }
            }
        }
        let outside = places
            .iter()
            .map(|places| {
                places
                    .iter()
                    .any(|place| recordings[place.0 as usize].origin != Origin::OwnServer)
            })
            .collect();
        Self {
            finder,
            known: seen_before,
            before,
            shapes,
            events: all,
            places,
            outside,
        }
    }

    /// The patterns, each known by its place in the list.
    pub fn patterns(&self) -> &[Pattern] {
        self.finder.patterns()
    }

    /// Whether a pattern was never seen before these recordings. What only our own server does is not
    /// news about the game.
    pub fn is_new(&self, pattern: usize) -> bool {
        pattern >= self.known && self.outside[pattern]
    }

    /// How often it was seen before, in the recordings the program was taught with.
    pub fn before(&self, pattern: usize) -> usize {
        self.before[pattern]
    }

    /// Where a pattern happens: the recording and the event's first message.
    pub fn places(&self, pattern: usize) -> &[Place] {
        &self.places[pattern]
    }

    /// How many events there are.
    pub fn total(&self) -> usize {
        self.events.iter().map(Vec::len).sum()
    }

    /// What happens in one recording: each pattern and where, new ones first, then the rarest.
    pub fn story(&self, recording: usize) -> Vec<(usize, Vec<u32>)> {
        let mut found: HashMap<usize, Vec<u32>> = HashMap::new();
        for (shape, first) in &self.events[recording] {
            for pattern in &self.shapes[*shape as usize].holds {
                found.entry(*pattern).or_default().push(*first);
            }
        }
        let mut story: Vec<(usize, Vec<u32>)> = found.into_iter().collect();
        story.sort_by_key(|(pattern, _)| {
            (
                !self.is_new(*pattern),
                self.before[*pattern].max(self.places[*pattern].len()),
                *pattern,
            )
        });
        story
    }

    /// How far something wanted was recorded, here or in what the program was taught with.
    pub fn coverage(&self, wanted: &Wanted, known: Option<&Known>) -> Coverage {
        if wanted.needs.is_empty() {
            return Coverage::Person;
        }
        let live = || {
            self.shapes
                .iter()
                .filter(|shape| shape.live > 0 && shape.subject != Subject::Load)
        };
        let here: usize = live()
            .filter(|shape| wanted.needs.is_subset(&shape.kinds))
            .map(|shape| shape.live)
            .sum();
        let before = known
            .and_then(|known| known.recorded.get(&wanted.title))
            .copied()
            .unwrap_or(0);
        // The recordings it was taught with may be the ones that are read, so the two are not added.
        let whole = here.max(before);
        if whole > 0 {
            Coverage::Recorded(whole)
        } else if live().any(|shape| !wanted.needs.is_disjoint(&shape.kinds))
            || self.finder.patterns()[..self.known]
                .iter()
                .zip(&self.before)
                .any(|(pattern, times)| *times > 0 && !wanted.needs.is_disjoint(&pattern.kinds))
        {
            Coverage::Partly
        } else {
            Coverage::Missing
        }
    }
}

/// What a pattern is called: its name, or the messages in it.
pub fn title(pattern: &Pattern, knowledge: &Knowledge) -> String {
    match knowledge.name(pattern) {
        Some(name) if name.confirmed => name.name.clone(),
        Some(name) => format!("{} ?", name.name),
        None if pattern.subject == Subject::Load => "Map load".to_string(),
        None => plain(pattern),
    }
}

/// The messages of a pattern in plain words, the first three.
fn plain(pattern: &Pattern) -> String {
    let words = |kind: &Kind| {
        let word = name(kind.header).0.to_ascii_lowercase().replace('_', " ");
        if kind.property == 0 {
            word
        } else {
            format!("property {}", kind.property)
        }
    };
    let mut names: Vec<String> = pattern.kinds.iter().map(words).collect();
    names.dedup();
    let more = names.len().saturating_sub(3);
    names.truncate(3);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("[{}{more}]", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(headers: &[u16]) -> Event {
        let kinds = headers
            .iter()
            .map(|header| Kind {
                header: *header,
                property: 0,
            })
            .collect();
        Event {
            subject: Subject::Player,
            kinds,
            messages: vec![0],
        }
    }

    #[test]
    fn a_pattern_is_found_inside_a_busier_event() {
        // 1 and 2 always come together, 3 comes alone and once beside them.
        let all = [
            event(&[1, 2]),
            event(&[1, 2]),
            event(&[1, 2, 3]),
            event(&[3]),
            event(&[3]),
        ];
        let finder = Finder::new(patterns(all.iter()).into_iter().collect());
        let kinds = |event: &Event| -> Vec<usize> {
            finder
                .find(event)
                .iter()
                .map(|index| finder.patterns()[*index].kinds.len())
                .collect()
        };
        assert_eq!(kinds(&all[0]), [2]);
        assert_eq!(kinds(&all[3]), [1]);
        let mut both = kinds(&all[2]);
        both.sort_unstable();
        assert_eq!(both, [1, 2]);
    }

    #[test]
    fn what_no_known_pattern_explains_is_left_over() {
        let finder = Finder::new(
            patterns([event(&[1, 2]), event(&[1, 2]), event(&[1, 2])].iter())
                .into_iter()
                .collect(),
        );
        assert!(unexplained(&finder, &event(&[1, 2])).is_empty());
        assert_eq!(unexplained(&finder, &event(&[1, 2, 9])).len(), 1);
    }

    #[test]
    fn a_kind_is_written_and_read_the_same() {
        for text in ["0x0039", "0x009F.37", "0x800F"] {
            assert_eq!(text.parse::<Kind>().expect("reads").to_string(), text);
        }
        assert!("57".parse::<Kind>().is_err());
    }
}
