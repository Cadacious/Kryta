//! What `/debug walk` writes down: one player's walk as this server saw and answered it.
//!
//! This tree's own, a debugging surface and not a port: nothing here is sent to a client, and with no
//! recording running nothing here is written. The command is `scripts/src/Commands/cs_debug.rs`.
//!
//! One file, one JSON object per line, in the order things happened. `t` is milliseconds since the start.
//!
//! | `row` | is |
//! |---|---|
//! | `start` | the first line: the format's version |
//! | `map` | the map, its file and the agent the rows after it are about; again after every map change |
//! | `message` | a movement message, plaintext with its two-byte header; `from` is `client` or `server` |
//! | `path` | one decision of the path system: what it was asked, from where, and what it answered. The inputs are whole, so the decision can be made again from the file |
//! | `body` | where this server's copy of the player is, and the walk it is in; after every tick and answer |
//! | `mark` | what the player typed, and where the body was |
//! | `stop` | the last line: the counts |
//!
//! A recording belongs to the account, so it goes on through a map change, which is a new connection. It
//! holds no name, account or address.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use serde_json::{json, Value};

use crate::agents::Agent;
use crate::server::world_socket::SessionQueues;
use crate::terrain::pathfind::PathGraphs;
use crate::terrain::{Pos, Walk};

/// The version of the rows above.
const VERSION: u32 = 1;

/// The server's messages that move a body: the tick, direction, base speed, stop, destination, speed and
/// position (`game/src/Server/Packets/AgentPackets.rs`).
const SERVER_MOVEMENT: [u16; 7] = [0x001E, 0x0025, 0x0027, 0x0028, 0x0029, 0x002B, 0x002C];

/// One decision of the path system.
pub struct Decision<'a> {
    /// What asked: `click`, `report` or `stop`.
    pub asked: &'static str,
    /// Where the body was.
    pub body: Pos,
    /// The cell it was known to be in.
    pub cell: Option<u32>,
    /// The point the client named: where it clicked, is or stopped.
    pub client: Pos,
    /// The heading of a report.
    pub heading: Option<(f32, f32)>,
    /// The answer.
    pub answer: &'a Walk,
}

/// What a recording has counted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counts {
    /// How long it ran.
    pub seconds: u64,
    /// Marks the player made.
    pub marks: u32,
    /// Decisions the path system was asked for.
    pub asked: u32,
    /// Those it found no way for: nothing was sent, and the client went on alone.
    pub unanswered: u32,
    /// Points the client named that have no ground on their plane.
    pub client_off_ground: u32,
    /// Times this server's own body went where its plane has no ground.
    pub body_off_ground: u32,
    /// The farthest the client was from this server's body when it named a point, in game units. The body
    /// follows, so it is never zero while walking: retail's is 22-183
    /// (`recordings/client/feature/isle/arrive-and-tour.jsonl`).
    pub farthest: f32,
}

/// One running recording.
pub struct WalkRecording {
    file: std::fs::File,
    path: PathBuf,
    started: Instant,
    /// The connection the rows are about, held weakly so that its address is not another's.
    session: Weak<SessionQueues>,
    counts: Counts,
    body_on_ground: bool,
    /// Why a row could not be written; the first failure ends the file.
    failure: Option<String>,
}

impl WalkRecording {
    fn row(&mut self, mut row: Value) {
        if self.failure.is_some() {
            return;
        }
        row["t"] = json!(self.started.elapsed().as_millis() as u64);
        // Written at once: a server under test is often killed, and a walk is some twenty rows a second.
        if let Err(error) = self.file.write_all(format!("{row}\n").as_bytes()) {
            self.failure = Some(error.to_string());
        }
    }

    /// A message the client sent.
    pub fn from_client(&mut self, message: &[u8]) {
        self.row(json!({ "row": "message", "from": "client", "data": hex(message) }));
    }

    /// What the path system was asked, and answered.
    pub fn decision(&mut self, graphs: &PathGraphs, map_id: i32, decision: &Decision) {
        self.counts.asked += 1;
        let (answer, points) = match decision.answer {
            Walk::Found(points) => ("found", points.as_slice()),
            Walk::NoPath => {
                self.counts.unanswered += 1;
                ("no way", [].as_slice())
            }
            Walk::NoGraph => ("no graph", [].as_slice()),
        };
        let ground = graphs.is_ground(map_id, decision.client);
        if !ground {
            self.counts.client_off_ground += 1;
        }
        let apart = (decision.client.x - decision.body.x).hypot(decision.client.y - decision.body.y);
        // A click names a place to go, not where the client is.
        if decision.asked != "click" {
            self.counts.farthest = self.counts.farthest.max(apart);
        }
        self.row(json!({
            "row": "path",
            "asked": decision.asked,
            "body": point(decision.body),
            "cell": decision.cell,
            "client": point(decision.client),
            "client_on_ground": ground,
            "heading": decision.heading.map(|(x, y)| json!([x, y])),
            "answer": answer,
            "points": points
                .iter()
                .map(|at| json!([at.pos.x, at.pos.y, at.pos.plane, at.trap_id]))
                .collect::<Vec<_>>(),
        }));
    }

    /// Where the body is now.
    pub fn body(&mut self, graphs: &PathGraphs, map_id: i32, body: &Agent) {
        let ground = graphs.is_ground(map_id, body.here());
        if !ground && self.body_on_ground {
            self.counts.body_off_ground += 1;
        }
        self.body_on_ground = ground;
        let walk = &body.motion;
        self.row(json!({
            "row": "body",
            "at": point(body.here()),
            "on_ground": ground,
            "cell": walk.cell,
            "speed": walk.speed,
            "destination": (walk.speed > 0.0).then(|| point(walk.destination)),
            "heading": walk.heading.map(|(x, y)| json!([x, y])),
        }));
    }

    /// What the player has to say about it.
    pub fn mark(&mut self, text: &str, body: Pos) -> u32 {
        self.counts.marks += 1;
        self.row(json!({ "row": "mark", "text": text, "body": point(body) }));
        self.counts.marks
    }
}

/// Every recording that is running, one per account.
#[derive(Default)]
pub struct WalkRecordings(Mutex<HashMap<[u8; 16], WalkRecording>>);

impl WalkRecordings {
    fn running(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 16], WalkRecording>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Start one in `folder`, and answer its file. An error is what the player is told.
    pub fn start(&self, account: [u8; 16], folder: &Path, stamp: &str) -> Result<PathBuf, String> {
        let mut running = self.running();
        if let Some(recording) = running.get(&account) {
            return Err(format!("A walk is already being recorded: {}.", recording.path.display()));
        }
        let path = folder.join(format!("walk-{stamp}.jsonl"));
        let file = std::fs::File::create_new(&path)
            .map_err(|error| format!("{} cannot be written: {error}.", path.display()))?;
        let mut recording = WalkRecording {
            file,
            path: path.clone(),
            started: Instant::now(),
            session: Weak::new(),
            counts: Counts::default(),
            body_on_ground: true,
            failure: None,
        };
        recording.row(json!({ "row": "start", "version": VERSION }));
        running.insert(account, recording);
        Ok(path)
    }

    /// Make a mark, and answer its number. `None` when nothing is being recorded.
    pub fn mark(&self, account: &[u8; 16], text: &str, body: Pos) -> Option<u32> {
        self.running().get_mut(account).map(|recording| recording.mark(text, body))
    }

    /// End one, and answer its file, what it counted, and why it is not whole when it is not.
    pub fn stop(&self, account: &[u8; 16]) -> Option<(PathBuf, Counts, Option<String>)> {
        let mut recording = self.running().remove(account)?;
        recording.counts.seconds = recording.started.elapsed().as_secs();
        let counts = recording.counts.clone();
        recording.row(json!({
            "row": "stop",
            "marks": counts.marks,
            "asked": counts.asked,
            "unanswered": counts.unanswered,
            "client_off_ground": counts.client_off_ground,
            "body_off_ground": counts.body_off_ground,
            "farthest": counts.farthest,
        }));
        Some((recording.path, counts, recording.failure))
    }

    /// Run `work` on this account's recording, when there is one. The first call of a connection writes
    /// the map its rows are about: the map, its file and the agent.
    pub(crate) fn with(
        &self,
        account: &[u8; 16],
        session: &Arc<SessionQueues>,
        map: impl FnOnce() -> (u32, u32, u32),
        work: impl FnOnce(&mut WalkRecording),
    ) {
        let mut running = self.running();
        let Some(recording) = running.get_mut(account) else {
            return;
        };
        if !std::ptr::eq(recording.session.as_ptr(), Arc::as_ptr(session)) {
            recording.session = Arc::downgrade(session);
            recording.body_on_ground = true;
            let (map_id, file_id, agent) = map();
            recording.row(json!({ "row": "map", "map": map_id, "map_file": file_id, "agent": agent }));
        }
        work(recording);
    }

    /// The movement messages among what a connection is sent.
    pub(crate) fn sent(&self, session: &Arc<SessionQueues>, frames: &[Vec<u8>]) {
        let mut running = self.running();
        let Some(recording) = running
            .values_mut()
            .find(|recording| std::ptr::eq(recording.session.as_ptr(), Arc::as_ptr(session)))
        else {
            return;
        };
        for frame in frames {
            if frame.len() >= 2 && SERVER_MOVEMENT.contains(&u16::from_le_bytes([frame[0], frame[1]])) {
                recording.row(json!({ "row": "message", "from": "server", "data": hex(frame) }));
            }
        }
    }
}

fn point(at: Pos) -> Value {
    json!([at.x, at.y, at.plane])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
