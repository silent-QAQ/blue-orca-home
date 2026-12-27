CREATE TABLE agent_plans(
 id TEXT PRIMARY KEY, sid TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
 persona TEXT NOT NULL, revision INTEGER NOT NULL, task TEXT NOT NULL,
 period INTEGER NOT NULL, due INTEGER NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
 run TEXT, lease INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT '待执行'
);
CREATE INDEX plans_due ON agent_plans(enabled,due);
CREATE TRIGGER stop_plans AFTER UPDATE OF deleted_at,current_persona_id ON sessions
 WHEN NEW.deleted_at IS NOT NULL OR NEW.current_persona_id<>OLD.current_persona_id
 BEGIN UPDATE agent_plans SET enabled=0,run=NULL,status='会话变更，已暂停' WHERE sid=NEW.id; END;
CREATE TRIGGER stop_persona_plans AFTER UPDATE OF revision ON personas WHEN NEW.revision<>OLD.revision
 BEGIN UPDATE agent_plans SET enabled=0,run=NULL,status='人格已修改，请重新创建' WHERE persona=NEW.id; END;
CREATE TABLE study_notes(
 sid TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, persona TEXT NOT NULL,
 turn TEXT NOT NULL, sources TEXT NOT NULL, body TEXT NOT NULL, created TEXT DEFAULT CURRENT_TIMESTAMP,
 PRIMARY KEY(sid,persona,turn)
);
CREATE TABLE segment_seen(digest BLOB PRIMARY KEY, created INTEGER DEFAULT(unixepoch()));
