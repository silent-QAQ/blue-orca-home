ALTER TABLE sessions ADD COLUMN study_share_revision INTEGER;
CREATE TRIGGER stop_study_sharing AFTER UPDATE OF deleted_at,current_persona_id ON sessions
 WHEN NEW.deleted_at IS NOT NULL OR NEW.current_persona_id<>OLD.current_persona_id
 BEGIN UPDATE sessions SET study_share_revision=NULL WHERE id=NEW.id; END;
CREATE INDEX study_notes_persona ON study_notes(persona);
