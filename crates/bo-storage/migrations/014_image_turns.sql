ALTER TABLE messages ADD COLUMN has_image INTEGER NOT NULL DEFAULT 0 CHECK(has_image IN (0,1));
CREATE INDEX image_turns ON messages(session_id,persona_id,seq DESC) WHERE has_image=1;
