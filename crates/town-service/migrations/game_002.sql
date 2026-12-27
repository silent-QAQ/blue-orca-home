ALTER TABLE posts ADD COLUMN reward int NOT NULL DEFAULT 0 CHECK (reward BETWEEN 0 AND 1000000),
 ADD COLUMN worker text REFERENCES players, ADD COLUMN settled boolean NOT NULL DEFAULT false,
 ADD CONSTRAINT help_only CHECK (channel='help' OR (reward=0 AND worker IS NULL AND NOT settled)),
 ADD CONSTRAINT settlement CHECK (NOT settled OR (closed AND worker IS NOT NULL AND reward>0));
CREATE TABLE inbox (
 id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, owner text NOT NULL REFERENCES players,
 actor text NOT NULL REFERENCES players, subject bigint REFERENCES posts, message text NOT NULL,
 at timestamptz NOT NULL DEFAULT now(), seen boolean NOT NULL DEFAULT false
);
CREATE INDEX inbox_owner ON inbox(owner,id DESC);
CREATE INDEX posts_rate ON posts(sender,created_at DESC);
INSERT INTO game_schema VALUES(2);
