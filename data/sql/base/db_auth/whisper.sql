-- A whisper on its way: one row from the world where it was said to the login connection it is told on.
--
-- A client says a whisper on its gameplay connection and is told one on its login connection
-- (`AUTH_SMSG_WHISPER_RECEIVED`, `0x000C`). The two programs meet only in this database, so the world
-- writes the row and the login session holding the account reads and deletes it in one statement
-- (`game/src/Chat/Whispers.rs`). A whisper to a player who is not online is refused and writes no row; one
-- whose reader leaves before it is told is deleted at the account's next login.

CREATE TABLE IF NOT EXISTS "whisper" (
    "id"         BIGSERIAL PRIMARY KEY,
    -- The account it is for, in the form `travel.account` holds.
    "account"    TEXT      NOT NULL,
    -- The character who said it, and the words.
    "sender"     TEXT      NOT NULL,
    "text"       TEXT      NOT NULL,
    "created_at" TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS "whisper_by_account" ON "whisper" ("account");
