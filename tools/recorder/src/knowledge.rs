//! What is already known about events: their names, which ones were seen before, and which are wanted.
//!
//! Three files in `data/`, plain JSON, handed out with the program and replaced to update it:
//!
//! - `event-names.json`: a person's names for patterns. A name nobody confirmed is a suggestion.
//! - `known-events.json`: written by `--learn` from live recordings. A pattern that is not in it is new.
//! - `wanted.json`: what is still needed, and the messages that would show it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::events::{About, Pattern, Subject};
use crate::home::Home;
use crate::source::Kind;

/// A pattern as the files write it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PatternRow {
    about: String,
    messages: Vec<String>,
}

impl PatternRow {
    fn of(pattern: &Pattern) -> Self {
        Self {
            about: pattern.subject.text().to_string(),
            messages: pattern.kinds.iter().map(Kind::to_string).collect(),
        }
    }

    fn read(&self) -> Result<Pattern, String> {
        Ok(Pattern {
            subject: Subject::parse(&self.about)
                .ok_or(format!("'{}' is not whom an event is about", self.about))?,
            kinds: kinds(&self.messages)?,
        })
    }
}

fn kinds(texts: &[String]) -> Result<BTreeSet<Kind>, String> {
    texts.iter().map(|text| text.parse()).collect()
}

/// A name for a pattern.
#[derive(Debug, Clone)]
pub struct Name {
    /// The pattern.
    pub pattern: Pattern,
    /// Its name, as a player would say it.
    pub name: String,
    /// Whether a person has checked it.
    pub confirmed: bool,
    /// Where the name comes from.
    pub why: String,
}

#[derive(Serialize, Deserialize)]
struct NameRow {
    name: String,
    confirmed: bool,
    #[serde(default)]
    why: String,
    #[serde(flatten)]
    pattern: PatternRow,
}

#[derive(Serialize, Deserialize)]
struct NameFile {
    information: String,
    names: Vec<NameRow>,
}

/// What was seen before.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// Kinds that are there most of the time.
    pub background: HashSet<About>,
    /// The patterns, and how often each was seen.
    pub patterns: Vec<(Pattern, usize)>,
    /// The game programs they were recorded with, by SHA-256.
    pub clients: BTreeSet<String>,
    /// How often each wanted thing was recorded, by its title.
    pub recorded: BTreeMap<String, usize>,
}

#[derive(Serialize, Deserialize)]
struct KnownRow {
    times: usize,
    #[serde(flatten)]
    pattern: PatternRow,
}

#[derive(Serialize, Deserialize)]
struct KnownFile {
    information: String,
    background: Vec<PatternRow>,
    clients: BTreeSet<String>,
    #[serde(default)]
    recorded: BTreeMap<String, usize>,
    patterns: Vec<KnownRow>,
}

/// Something still needed.
#[derive(Debug, Clone)]
pub struct Wanted {
    /// What a player would do.
    pub title: String,
    /// What to know about it.
    pub note: String,
    /// The test in the recording checklist.
    pub test: u32,
    /// The messages one event has to hold. Empty when no message can show it.
    pub needs: BTreeSet<Kind>,
}

#[derive(Deserialize)]
struct WantedRow {
    title: String,
    #[serde(default)]
    note: String,
    test: u32,
    #[serde(default)]
    needs: Vec<String>,
}

#[derive(Deserialize)]
struct WantedFile {
    wanted: Vec<WantedRow>,
}

/// The three files.
#[derive(Debug, Clone, Default)]
pub struct Knowledge {
    /// Names.
    pub names: Vec<Name>,
    /// What was seen before; `None` before the first `--learn`.
    pub known: Option<Known>,
    /// What is needed.
    pub wanted: Vec<Wanted>,
}

const NAMES: &str = "event-names.json";
const KNOWN: &str = "known-events.json";
const WANTED: &str = "wanted.json";
const NAMES_SAY: &str = "Names for patterns of messages, given by people. 'confirmed' is false until somebody has \
    checked the name against an example. 'about' is player, other or load.";

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn save(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    // Written beside it and moved over it, so a crash never leaves half a file.
    let beside = path.with_extension("json.new");
    std::fs::write(&beside, text + "\n")
        .and_then(|()| std::fs::rename(&beside, path))
        .map_err(|error| format!("{}: {error}", path.display()))
}

impl Knowledge {
    /// Read the files.
    pub fn load(home: &Home) -> Result<Self, String> {
        let names: NameFile = read(&home.data.join(NAMES))?;
        let wanted: WantedFile = read(&home.data.join(WANTED))?;
        let known_path = home.data.join(KNOWN);
        let known = if known_path.is_file() {
            Some(read::<KnownFile>(&known_path)?)
        } else {
            None
        };
        Ok(Self {
            names: names
                .names
                .into_iter()
                .map(|row| {
                    Ok(Name {
                        pattern: row.pattern.read()?,
                        name: row.name,
                        confirmed: row.confirmed,
                        why: row.why,
                    })
                })
                .collect::<Result<_, String>>()?,
            known: known
                .map(|file| {
                    Ok::<_, String>(Known {
                        background: file
                            .background
                            .iter()
                            .map(|row| {
                                let row = row.read()?;
                                Ok(row.kinds.into_iter().map(move |kind| (row.subject, kind)))
                            })
                            .collect::<Result<Vec<_>, String>>()?
                            .into_iter()
                            .flatten()
                            .collect(),
                        patterns: file
                            .patterns
                            .iter()
                            .map(|row| Ok((row.pattern.read()?, row.times)))
                            .collect::<Result<_, String>>()?,
                        clients: file.clients,
                        recorded: file.recorded,
                    })
                })
                .transpose()?,
            wanted: wanted
                .wanted
                .into_iter()
                .map(|row| {
                    Ok(Wanted {
                        needs: kinds(&row.needs)?,
                        title: row.title,
                        note: row.note,
                        test: row.test,
                    })
                })
                .collect::<Result<_, String>>()?,
        })
    }

    /// The name of a pattern.
    pub fn name(&self, pattern: &Pattern) -> Option<&Name> {
        self.names.iter().find(|name| name.pattern == *pattern)
    }

    /// Give a pattern a name, or take it away with an empty one, and write the file.
    pub fn set_name(
        &mut self,
        home: &Home,
        pattern: &Pattern,
        name: &str,
        confirmed: bool,
    ) -> Result<(), String> {
        let why = self
            .name(pattern)
            .map_or("named in the program".to_string(), |old| old.why.clone());
        self.names.retain(|old| old.pattern != *pattern);
        if !name.trim().is_empty() {
            let name = name.trim().to_string();
            self.names.push(Name {
                pattern: pattern.clone(),
                name,
                confirmed,
                why,
            });
        }
        let names = self
            .names
            .iter()
            .map(|name| NameRow {
                name: name.name.clone(),
                confirmed: name.confirmed,
                why: name.why.clone(),
                pattern: PatternRow::of(&name.pattern),
            })
            .collect();
        save(
            &home.data.join(NAMES),
            &NameFile {
                information: NAMES_SAY.to_string(),
                names,
            },
        )
    }
}

impl Known {
    /// Write the file.
    pub fn save(&self, home: &Home) -> Result<(), String> {
        let background = [Subject::Player, Subject::Other].map(|subject| {
            let own = self
                .background
                .iter()
                .filter(|(about, _)| *about == subject);
            PatternRow::of(&Pattern {
                subject,
                kinds: own.map(|(_, kind)| *kind).collect(),
            })
        });
        save(
            &home.data.join(KNOWN),
            &KnownFile {
                information: "Written by 'kryta-recorder --learn' from live recordings: the messages \
                    that are always there, and every pattern seen so far. Not edited by hand."
                    .to_string(),
                background: background.to_vec(),
                clients: self.clients.clone(),
                recorded: self.recorded.clone(),
                patterns: self
                    .patterns
                    .iter()
                    .map(|(pattern, times)| KnownRow { times: *times, pattern: PatternRow::of(pattern) })
                    .collect(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_committed_files_are_readable_and_a_name_is_given_once() {
        let home = Home::find().expect("the tests run inside the repository");
        let knowledge = Knowledge::load(&home).expect("reads");
        let mut seen = BTreeSet::new();
        for name in &knowledge.names {
            assert!(
                seen.insert(name.pattern.clone()),
                "{} names a pattern again",
                name.name
            );
        }
        assert!(!knowledge.wanted.is_empty());
    }
}
