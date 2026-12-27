ALTER TABLE study_notes RENAME TO old_study_notes;
CREATE TABLE study_notes(
 sid TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
 persona TEXT NOT NULL, turn TEXT NOT NULL, sources TEXT NOT NULL,
 body TEXT NOT NULL, created TEXT DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO study_notes SELECT sid,persona,turn,sources,body,created FROM old_study_notes ORDER BY rowid;
DROP TABLE old_study_notes;
CREATE INDEX note_scope ON study_notes(sid,persona);
CREATE INDEX note_turn ON study_notes(sid,persona,turn);
