CREATE TABLE models (
    id TEXT PRIMARY KEY NOT NULL,
    provider_id TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    UNIQUE(provider_id, name)
);
CREATE TABLE model_bindings (
    role TEXT PRIMARY KEY NOT NULL,
    model_id TEXT NOT NULL REFERENCES models(id) ON DELETE CASCADE
);
CREATE TABLE personas (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    prompt TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0)
);
INSERT INTO personas(id,name,prompt) VALUES('default','大肥鱼','你是大肥鱼，一位耐心、真诚的助手。');
ALTER TABLE sessions ADD COLUMN isolated INTEGER NOT NULL DEFAULT 0 CHECK(isolated IN (0,1));
UPDATE sessions SET current_persona_id='default' WHERE current_persona_id IS NULL;
ALTER TABLE messages ADD COLUMN turn_id TEXT;
ALTER TABLE messages ADD COLUMN reasoning TEXT NOT NULL DEFAULT '';
ALTER TABLE messages ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1));
CREATE UNIQUE INDEX messages_turn_role ON messages(session_id,turn_id,role)
    WHERE turn_id IS NOT NULL AND type='message';
CREATE INDEX messages_persona_seq ON messages(session_id,persona_id,seq);

-- A NULL session denotes a user-maintained shared fact. Local limits also
-- apply to writers importing data directly, outside the command dispatcher.
CREATE TABLE facts (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT REFERENCES sessions(id),
    text TEXT NOT NULL CHECK(length(text)>0 AND instr(text,char(0))=0),
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>0),
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX facts_by_session ON facts(session_id);
CREATE TRIGGER facts_limit_insert BEFORE INSERT ON facts WHEN new.session_id IS NOT NULL BEGIN
    SELECT RAISE(ABORT,'fact_limit') WHERE length(new.text) +
        (SELECT coalesce(sum(length(text)),0) FROM facts WHERE session_id=new.session_id) > 100;
END;
CREATE TRIGGER facts_limit_update BEFORE UPDATE OF text,session_id ON facts WHEN new.session_id IS NOT NULL BEGIN
    SELECT RAISE(ABORT,'fact_limit') WHERE length(new.text) +
        (SELECT coalesce(sum(length(text)),0) FROM facts WHERE session_id=new.session_id AND id<>old.id) > 100;
END;
CREATE TABLE fact_history (
    fact_id TEXT NOT NULL,
    session_id TEXT,
    text TEXT NOT NULL,
    revision INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(fact_id,revision)
);
CREATE TRIGGER facts_record_update BEFORE UPDATE ON facts BEGIN
    INSERT INTO fact_history VALUES(old.id,old.session_id,old.text,old.revision,old.updated_at);
END;
CREATE TRIGGER facts_record_delete BEFORE DELETE ON facts BEGIN
    INSERT INTO fact_history VALUES(old.id,old.session_id,old.text,old.revision,old.updated_at);
END;
CREATE TRIGGER fact_history_prune AFTER INSERT ON fact_history BEGIN
    DELETE FROM fact_history WHERE fact_id=new.fact_id AND revision IN (
        SELECT revision FROM fact_history WHERE fact_id=new.fact_id ORDER BY revision DESC LIMIT -1 OFFSET 20
    );
END;
CREATE TABLE fact_writes (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    turn_id TEXT NOT NULL,
    fact_id TEXT NOT NULL,
    operation TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY(session_id,turn_id)
);

-- Rebuild the derived index with Rust's bigram tokenizer. Pending rows also
-- cover imports and edits made without a running chat client.
CREATE TABLE chat_unindexed (
    message_id TEXT PRIMARY KEY NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL
);
CREATE INDEX chat_unindexed_session ON chat_unindexed(session_id);
DELETE FROM messages_fts;
INSERT INTO chat_unindexed SELECT id,session_id FROM messages WHERE type='message';
CREATE TRIGGER chat_index_insert AFTER INSERT ON messages WHEN new.type='message' BEGIN
    INSERT INTO chat_unindexed VALUES(new.id,new.session_id);
END;
CREATE TRIGGER chat_index_update AFTER UPDATE OF text,session_id,type ON messages BEGIN
    DELETE FROM messages_fts WHERE message_id=old.id;
    INSERT INTO chat_unindexed VALUES(new.id,new.session_id)
        ON CONFLICT(message_id) DO UPDATE SET session_id=excluded.session_id;
END;
CREATE TRIGGER chat_index_remove AFTER DELETE ON messages BEGIN
    DELETE FROM messages_fts WHERE message_id=old.id;
END;
