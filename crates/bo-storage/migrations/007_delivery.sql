CREATE TABLE delivery_receipts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    digest BLOB NOT NULL UNIQUE,
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL UNIQUE,
    persona TEXT NOT NULL,
    revision INTEGER NOT NULL,
    sender TEXT NOT NULL,
    archived INTEGER NOT NULL,
    candidate TEXT,
    voice TEXT,
    status TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
ALTER TABLE messages ADD COLUMN memory_origin TEXT NOT NULL DEFAULT 'native'
    CHECK(memory_origin IN ('native','qq','app','unknown'));
-- Rebuild summaries from user statements only. Old imports with no attribution
-- have neither a native turn ID nor a channel namespace.
UPDATE messages SET memory_origin='unknown' WHERE turn_id IS NULL
    AND session_id NOT LIKE 'onebot:%';
DELETE FROM daily_memory;
DELETE FROM memory_pending;
INSERT INTO memory_pending SELECT id,session_id FROM messages
    WHERE type='message' AND role='user' ORDER BY rowid;
CREATE TABLE memory_sources (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL, persona TEXT NOT NULL, person TEXT NOT NULL, day TEXT NOT NULL,
    FOREIGN KEY(session_id,persona,person,day) REFERENCES daily_memory(session_id,persona,person,day)
        ON DELETE CASCADE ON UPDATE CASCADE
);
CREATE INDEX memory_source_day ON memory_sources(session_id,persona,person,day);
