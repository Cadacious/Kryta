//! Whispers on their way: from the world where one was said to the login connection of the player it is for.
//!
//! The client is told a whisper on its **login** connection (`AUTH_SMSG_WHISPER_RECEIVED`, `0x000C`;
//! `research/Headquarter/code/client/chat.c:235-270`), and says one on its gameplay connection. The two
//! programs meet only in the login database, as they do for a travel (`Maps/Travels.rs`), so a whisper
//! crosses it as a row (`data/sql/base/db_auth/whisper.sql`): the world writes it, and the login session
//! that holds the account reads and deletes it.

use std::sync::{Arc, Mutex};

use database::database::{DatabaseWorkerPool, Param};

const INSERT_WHISPER: &str =
    "INSERT INTO \"whisper\" (\"account\", \"sender\", \"text\") VALUES ($1, $2, $3)";
const TAKE_WHISPERS: &str =
    "DELETE FROM \"whisper\" WHERE \"account\" = $1 RETURNING \"id\", \"sender\", \"text\"";

/// One whisper, as its reader is told it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Whisper {
    /// The character who said it.
    pub sender: String,
    /// What was said.
    pub text: String,
}

/// The login database's `whisper` table, as both programs use it.
pub struct DatabaseWhispers {
    pool: Arc<Mutex<DatabaseWorkerPool>>,
}

impl DatabaseWhispers {
    /// A source that asks this pool.
    pub fn new(pool: Arc<Mutex<DatabaseWorkerPool>>) -> Self {
        Self { pool }
    }

    fn ask(&self, statement: &str, values: Vec<Param>) -> Result<Vec<database::database::Row>, String> {
        let reply = match self.pool.lock() {
            Ok(pool) => pool.query_reply(statement, values),
            Err(_) => return Err("the login database pool is poisoned".to_string()),
        };
        reply
            .recv()
            .map_err(|_| "the login database answered no query: it is shutting down".to_string())?
            .map_err(|error| format!("the whisper table cannot be used: {error}"))
    }

    /// Put a whisper on its way to an account.
    pub fn record(&self, account: &[u8; 16], whisper: &Whisper) -> Result<(), String> {
        self.ask(
            INSERT_WHISPER,
            vec![
                Param::Text(crate::characters::uuid_text(account)),
                Param::Text(whisper.sender.clone()),
                Param::Text(whisper.text.clone()),
            ],
        )
        .map(|_| ())
    }

    /// Take every whisper waiting for an account, the oldest first. A whisper is taken once.
    pub fn take(&self, account: &[u8; 16]) -> Result<Vec<Whisper>, String> {
        let rows = self.ask(TAKE_WHISPERS, vec![Param::Text(crate::characters::uuid_text(account))])?;
        let mut taken: Vec<(i64, Whisper)> = rows
            .iter()
            .map(|row| (row.get(0), Whisper { sender: row.get(1), text: row.get(2) }))
            .collect();
        taken.sort_by_key(|(id, _)| *id);
        Ok(taken.into_iter().map(|(_, whisper)| whisper).collect())
    }
}
