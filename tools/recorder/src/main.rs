//! `kryta-recorder`: says what packet recordings hold, without being told what they are.
//!
//! Give it folders of recordings. It recognises each file, joins split ones, drops copies, cuts each
//! recording by map visit, and answers "what do we have about this message": where it occurs, what
//! its fields held, and which messages come with it more often than chance. It reads the files again
//! each time it starts, and never changes one.
//!
//! ```text
//! kryta-recorder                      the window
//! kryta-recorder C:/my/recordings     the window, with these files or folders added
//! kryta-recorder --open 0x0039        the window, on one message or recording
//! kryta-recorder --list               every recording
//! kryta-recorder --events quest       what happens in them, by name or message
//! kryta-recorder --story whisper      what happens in one recording
//! kryta-recorder --wanted             what is still needed
//! kryta-recorder --find attribute     messages by name or number
//! kryta-recorder --show 0x0039        everything about one message, and an example
//! kryta-recorder --value 910 live     messages that hold a number, by origin
//! kryta-recorder --clean whisper out.jsonl   a copy without names and chat
//! kryta-recorder --learn              keep what the live recordings show as known
//! ```
//!
//! It reads: the folders in `catalog.json` (`catalog.json.dist` until there is one), the files in
//! `data/`, the server's message table and the flavor's map names. It needs no game client and no
//! server; only recording does. A name marked `?` is unproven.

// The portable program is started with a double click, and a console behind its window would only
// puzzle. Built in the repository it keeps the console, for the commands above.
#![cfg_attr(feature = "portable", windows_subsystem = "windows")]

mod catalog;
mod clean;
mod decode;
mod events;
mod home;
mod knowledge;
mod names;
mod recorder;
mod report;
mod settings;
mod source;
mod window;

use std::path::Path;
use std::process::ExitCode;

use catalog::{Catalog, Progress, Query};
use events::History;
use home::Home;
use knowledge::Knowledge;
use settings::Settings;
use source::Origin;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            if cfg!(feature = "portable") {
                rfd::MessageDialog::new()
                    .set_title("Kryta Recorder")
                    .set_description(why)
                    .show();
            }
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let home = Home::find()?;
    let settings = Settings::load(&home)?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let mut add = Vec::new();
    let first = match words[..] {
        [] => None,
        ["--open", what] => Some(what.to_string()),
        // Files dropped on the program itself arrive like this.
        _ if words.iter().all(|word| Path::new(word).exists()) => {
            for word in &words {
                add.push(std::path::absolute(word).map_err(|error| format!("{word}: {error}"))?);
            }
            None
        }
        _ => {
            print!("{}", answer(&home, &settings, &words)?);
            return Ok(());
        }
    };
    window::open(home, settings, first, add)
}

/// The answer to a command, as text.
fn answer(home: &Home, settings: &Settings, words: &[&str]) -> Result<String, String> {
    let catalog = || Catalog::build(&home.root, settings, &Progress::default());
    Ok(match *words {
        ["--list"] => report::list(&catalog()),
        ["--find", text] => report::find(&catalog(), text),
        ["--show", header] => {
            let header =
                report::header(header).ok_or(format!("'{header}' is no message number"))?;
            report::show(&catalog(), header)
        }
        ["--value", value, ref origin @ ..] => {
            let query = Query {
                value: Some(
                    value
                        .parse()
                        .map_err(|_| format!("'{value}' is no number"))?,
                ),
                origin: match *origin {
                    [] => None,
                    [word] => Some(Origin::parse(word).ok_or(format!("'{word}' is no origin"))?),
                    _ => return Err("write the origin as one word: live".to_string()),
                },
                ..Query::default()
            };
            report::found(&catalog(), &query)
        }
        ["--learn"] => {
            let known = events::learn(&catalog().recordings, &Knowledge::load(home)?.wanted);
            known.save(home)?;
            format!(
                "{} patterns are known, from {} game versions\n",
                known.patterns.len(),
                known.clients.len()
            )
        }
        ["--events", text] => {
            let (catalog, knowledge) = (catalog(), Knowledge::load(home)?);
            report::events(
                &History::build(&catalog.recordings, &knowledge),
                &knowledge,
                text,
            )
        }
        ["--wanted"] => {
            let (catalog, knowledge) = (catalog(), Knowledge::load(home)?);
            report::wanted(&History::build(&catalog.recordings, &knowledge), &knowledge)
        }
        ["--story", name] => {
            let (catalog, knowledge) = (catalog(), Knowledge::load(home)?);
            let history = History::build(&catalog.recordings, &knowledge);
            report::story(&catalog, &history, &knowledge, named(&catalog, name)?)
        }
        ["--clean", name, to] => {
            let catalog = catalog();
            let clean = clean::clean(&catalog, named(&catalog, name)?);
            clean.save(Path::new(to))?;
            clean.report()
        }
        _ => {
            return Err(
                "use no argument, files or folders to add, --open <what>, --list, --events <text>, --story <recording>, \
                --wanted, --find <text>, --show <number>, --value <number> [live], \
                --clean <recording> <new file> or --learn"
                    .to_string(),
            );
        }
    })
}

/// The recording whose name holds a text.
fn named(catalog: &Catalog, text: &str) -> Result<usize, String> {
    catalog
        .recordings
        .iter()
        .position(|recording| recording.name.contains(text))
        .ok_or(format!("no recording is named '{text}'"))
}
