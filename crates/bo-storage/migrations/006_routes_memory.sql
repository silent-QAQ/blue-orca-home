ALTER TABLE model_bindings RENAME TO single_bindings;
CREATE TABLE model_bindings (
    role TEXT NOT NULL,
    model_id TEXT NOT NULL REFERENCES models(id) ON DELETE CASCADE,
    priority INTEGER NOT NULL DEFAULT 0 CHECK(priority BETWEEN 0 AND 31),
    PRIMARY KEY(role, model_id),
    UNIQUE(role, priority)
);
INSERT INTO model_bindings(role,model_id) SELECT role,model_id FROM single_bindings;
DROP TABLE single_bindings;

-- Derived data, rebuilt from messages after an import or policy change.
CREATE TABLE daily_memory (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    persona TEXT NOT NULL,
    person TEXT NOT NULL,
    day TEXT NOT NULL,
    body TEXT NOT NULL,
    compressed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(session_id,persona,person,day)
);
CREATE INDEX daily_due ON daily_memory(compressed,day);
CREATE TABLE memory_pending (
    message_id TEXT PRIMARY KEY NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL
);
CREATE INDEX memory_pending_session ON memory_pending(session_id);
INSERT INTO memory_pending SELECT id,session_id FROM messages
    WHERE type='message' AND role='user' ORDER BY rowid;
CREATE TRIGGER queue_memory AFTER INSERT ON messages
WHEN new.type='message' AND new.role='user' BEGIN
    INSERT INTO memory_pending VALUES(new.id,new.session_id);
END;
