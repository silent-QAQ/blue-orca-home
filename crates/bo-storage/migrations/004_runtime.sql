CREATE TABLE runtime_options (
    id INTEGER PRIMARY KEY CHECK (id=1),
    config TEXT NOT NULL CHECK(json_valid(config)),
    revision INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE tool_runs (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_id TEXT NOT NULL, call_id TEXT NOT NULL, name TEXT NOT NULL,
    ok INTEGER CHECK(ok IN (0,1)), created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (session_id,turn_id,call_id)
);
CREATE TABLE diaries (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    persona_id TEXT NOT NULL, body TEXT NOT NULL,
    first_seq INTEGER NOT NULL, last_seq INTEGER NOT NULL CHECK(last_seq>=first_seq),
    valid INTEGER NOT NULL DEFAULT 1 CHECK(valid IN (0,1)),
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX diaries_scope ON diaries(session_id,persona_id,valid,first_seq);
CREATE TABLE diary_sources (
    diary_id TEXT NOT NULL REFERENCES diaries(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    PRIMARY KEY (diary_id,message_id)
);
CREATE INDEX diary_source_lookup ON diary_sources(message_id);
CREATE TRIGGER diary_changed AFTER UPDATE OF text,role,excluded,transient,persona_id,session_id,seq ON messages BEGIN
    UPDATE diaries SET valid=0 WHERE id IN (SELECT diary_id FROM diary_sources WHERE message_id=OLD.id);
END;
CREATE TRIGGER diary_removed BEFORE DELETE ON messages BEGIN
    UPDATE diaries SET valid=0 WHERE id IN (SELECT diary_id FROM diary_sources WHERE message_id=OLD.id);
END;
CREATE TABLE diary_budget (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    persona_id TEXT NOT NULL, day TEXT NOT NULL, spent INTEGER NOT NULL DEFAULT 0,
    paused INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(session_id,persona_id)
);
