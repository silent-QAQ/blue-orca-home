CREATE TABLE app_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
INSERT INTO app_settings(key, value) VALUES ('storage_created_at', unixepoch());

CREATE TABLE sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    current_persona_id TEXT,
    meta_json TEXT,
    deleted_at TEXT
);
CREATE TABLE messages (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    ts TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    timezone TEXT, type TEXT NOT NULL, role TEXT NOT NULL, text TEXT,
    name TEXT, args_json TEXT, result_json TEXT, ok INTEGER,
    persona_id TEXT, persona_name TEXT, persona_revision TEXT, origin_json TEXT,
    sender TEXT, sender_profile_json TEXT, external_message_id TEXT, delivery_id TEXT,
    transient INTEGER NOT NULL DEFAULT 0, excluded INTEGER NOT NULL DEFAULT 0,
    tool_protocol_original TEXT,
    UNIQUE(session_id, seq)
);
CREATE VIRTUAL TABLE messages_fts USING fts5(session_id UNINDEXED, message_id UNINDEXED, body, tokenize='unicode61');
