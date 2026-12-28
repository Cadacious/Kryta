//! Making a recording: starts the sniffer this project already has, and talks to it through files.
//!
//! The sniffer (`tools/client/sniff-capture.py` over Py4GW_Stealth) needs administrator rights, and
//! a program cannot raise its own. So Windows is asked to start the sniffer with them, and this
//! program stays without. The two share a folder:
//!
//! - `alive`: this program writes it every second. The sniffer stops when it goes stale, so a program
//!   that crashed leaves no hooks in the game;
//! - `stop`: written once, to end the recording;
//! - `notes.txt`: one line for each note, which the sniffer puts into the recording at its time;
//! - `status.json`: written by the sniffer: its state, how many messages, and what went wrong.
//!
//! Recording is for Windows, because the game is. Everything else here is not.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::home::Home;

/// How long the sniffer may take to say something. Windows asks the person first.
const START: Duration = Duration::from_secs(90);

/// A game that is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// Its process id.
    pub pid: u32,
    /// Its program's name.
    pub name: String,
}

impl Client {
    /// Which server it plays on, by its name: ours is reached with a patched copy.
    pub fn plays_on(&self) -> &'static str {
        if self.name.eq_ignore_ascii_case("gw.exe") {
            "the live game"
        } else {
            "a private server"
        }
    }
}

/// What the sniffer needs, found on this machine.
#[derive(Debug, Clone)]
pub struct Tools {
    python: PathBuf,
    script: PathBuf,
    injection: PathBuf,
}

impl Tools {
    /// Find them, or say in plain words what is missing.
    pub fn find(home: &Home) -> Result<Self, String> {
        if !cfg!(windows) {
            return Err("Recording works on Windows only. Everything else works here.".to_string());
        }
        let own = home.root.join("recorder");
        let variable = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let below = |name: &str, path: &str| variable(name).map(|folder| folder.join(path));
        let first = |places: Vec<Option<PathBuf>>, what: &str| {
            places
                .into_iter()
                .flatten()
                .find(|path| path.exists())
                .ok_or(format!("{what} is missing."))
        };
        Ok(Self {
            python: first(
                vec![
                    Some(own.join("python/python.exe")),
                    variable("KRYTA_PY32"),
                    below("LOCALAPPDATA", "Programs/Python/Python313-32/python.exe"),
                    below("LOCALAPPDATA", "Programs/Python/Python312-32/python.exe"),
                ],
                "The 32-bit Python the recorder runs on",
            )?,
            script: first(
                vec![
                    Some(own.join("sniff-capture.py")),
                    Some(home.root.join("tools/client/sniff-capture.py")),
                ],
                "The recorder's script",
            )?,
            injection: first(
                vec![
                    Some(own.join("py4gw-stealth")),
                    variable("PY4GW_STEALTH"),
                    below("USERPROFILE", "Py4GW_Stealth"),
                ],
                "Py4GW_Stealth",
            )?,
        })
    }
}

/// The games that are running.
pub fn clients() -> Vec<Client> {
    let mut command = Command::new("tasklist");
    command.args(["/FO", "CSV", "/NH", "/FI", "IMAGENAME eq Gw*"]);
    let Ok(output) = quiet(&mut command).output() else {
        return Vec::new();
    };
    listed(&String::from_utf8_lossy(&output.stdout))
}

/// The rows of `tasklist`: `"Gw.exe","1234",...`.
fn listed(text: &str) -> Vec<Client> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split("\",\"");
            let name = parts.next()?.trim_start_matches('"').to_string();
            let pid = parts.next()?.parse().ok()?;
            let lower = name.to_ascii_lowercase();
            (lower.starts_with("gw.") && lower.ends_with(".exe")).then_some(Client { pid, name })
        })
        .collect()
}

/// What the sniffer says.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Status {
    /// `starting`, `recording`, `saved` or `failed`.
    pub state: String,
    /// How many messages it has written.
    #[serde(default)]
    pub messages: usize,
    /// The file it writes.
    #[serde(default)]
    pub file: String,
    /// What went wrong.
    #[serde(default)]
    pub error: String,
}

/// A recording that is being made. Dropping it ends the recording.
pub struct Session {
    folder: PathBuf,
    status: Arc<Mutex<Status>>,
    over: Arc<AtomicBool>,
    /// When it was asked for.
    pub since: Instant,
}

impl Session {
    /// Start recording a game. `wake` is called whenever the status is news.
    pub fn start(
        home: &Home,
        tools: &Tools,
        client: &Client,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let folder = std::env::temp_dir().join(format!(
            "kryta-recorder-{}-{}",
            std::process::id(),
            client.pid
        ));
        // A folder left by an earlier recording of the same game holds its `stop`.
        let _ = std::fs::remove_dir_all(&folder);
        let failed = |error: std::io::Error| error.to_string();
        std::fs::create_dir_all(&folder).map_err(failed)?;
        std::fs::create_dir_all(&home.recordings).map_err(failed)?;
        std::fs::write(folder.join("alive"), "").map_err(failed)?;
        let to = home.recordings.join("recording-{stamp}.jsonl");
        let arguments: Vec<String> = [
            &*tools.script.to_string_lossy(),
            "--dir",
            "both",
            "--seconds",
            "0",
            "--pid",
            &client.pid.to_string(),
            "--py4gw-root",
            &tools.injection.to_string_lossy(),
            "--control",
            &folder.to_string_lossy(),
            "--out",
            &to.to_string_lossy(),
        ]
        .iter()
        .map(|word| word.to_string())
        .collect();
        let status = Arc::new(Mutex::new(Status {
            state: "starting".to_string(),
            ..Status::default()
        }));
        let over = Arc::new(AtomicBool::new(false));
        let watch = Watch {
            folder: folder.clone(),
            status: status.clone(),
            over: over.clone(),
        };
        let python = tools.python.clone();
        std::thread::spawn(move || watch.run(&python, &arguments, &wake));
        Ok(Self {
            folder,
            status,
            over,
            since: Instant::now(),
        })
    }

    /// What it says now.
    pub fn status(&self) -> Status {
        self.status
            .lock()
            .expect("the watcher does not panic")
            .clone()
    }

    /// Whether it has ended, well or not.
    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// End the recording. The status says when it is saved.
    pub fn stop(&self) {
        let _ = std::fs::write(self.folder.join("stop"), "");
    }

    /// Write something down at this moment of the recording.
    pub fn note(&self, text: &str) -> Result<(), String> {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.folder.join("notes.txt"))
            .and_then(|mut file| writeln!(file, "{}", text.replace(['\r', '\n'], " ")))
            .map_err(|error| error.to_string())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Watch {
    folder: PathBuf,
    status: Arc<Mutex<Status>>,
    over: Arc<AtomicBool>,
}

impl Watch {
    fn run(&self, python: &Path, arguments: &[String], wake: &dyn Fn()) {
        // Asking for the rights waits for the person, so the sign of life is kept meanwhile.
        let ask = start_with_rights(python, arguments);
        let mut child = match ask {
            Ok(child) => child,
            Err(why) => return self.end(why, wake),
        };
        let started = Instant::now();
        let mut allowed = false;
        loop {
            let _ = std::fs::write(self.folder.join("alive"), "");
            if !allowed && let Ok(Some(code)) = child.try_wait() {
                if !code.success() {
                    return self.end(
                        "Windows did not give the recorder administrator rights.".to_string(),
                        wake,
                    );
                }
                allowed = true;
            }
            let read = std::fs::read_to_string(self.folder.join("status.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Status>(&text).ok());
            if let Some(status) = read {
                let ended = matches!(status.state.as_str(), "saved" | "failed");
                *self.status.lock().expect("nobody panics with it") = status;
                if ended {
                    self.over.store(true, Ordering::Relaxed);
                    return wake();
                }
            } else if started.elapsed() > START {
                self.stop_unheard();
                return self.end("The recorder did not start.".to_string(), wake);
            }
            wake();
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Leave a `stop` for a sniffer that starts after nobody waits any more.
    fn stop_unheard(&self) {
        let _ = std::fs::write(self.folder.join("stop"), "");
    }

    fn end(&self, error: String, wake: &dyn Fn()) {
        let mut status = self.status.lock().expect("nobody panics with it");
        status.state = "failed".to_string();
        status.error = error;
        drop(status);
        self.over.store(true, Ordering::Relaxed);
        wake();
    }
}

/// Have Windows start a program with administrator rights and no window of its own.
fn start_with_rights(program: &Path, arguments: &[String]) -> Result<std::process::Child, String> {
    let line: Vec<String> = arguments.iter().map(|word| format!("\"{word}\"")).collect();
    let quoted = |text: &str| format!("'{}'", text.replace('\'', "''"));
    let script = format!(
        "$ErrorActionPreference='Stop'; Start-Process -Verb RunAs -WindowStyle Hidden -FilePath {} -ArgumentList {}",
        quoted(&program.to_string_lossy()),
        quoted(&line.join(" "))
    );
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    quiet(&mut command)
        .spawn()
        .map_err(|error| error.to_string())
}

/// Keep a console program from opening a console window.
fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_games_are_listed() {
        let text = "\"Gw.exe\",\"1234\",\"Console\",\"1\",\"900,000 K\"\r\n\"Gw.kryta.exe\",\"77\",\"Console\",\"1\",\"1 K\"\r\n\"GwToolbox.exe\",\"5\",\"Console\",\"1\",\"1 K\"\r\nINFO: none\r\n";
        let found = listed(text);
        assert_eq!(
            found.iter().map(|client| client.pid).collect::<Vec<_>>(),
            [1234, 77]
        );
        assert_eq!(found[0].plays_on(), "the live game");
        assert_eq!(found[1].plays_on(), "a private server");
    }
}
