CREATE TABLE town_files (
 id text PRIMARY KEY, owner text NOT NULL REFERENCES players,
 kind text NOT NULL CHECK(kind IN ('avatar','attachment')),
 size int NOT NULL CHECK(size BETWEEN 1 AND 4194304),
 digest text NOT NULL, created_at timestamptz NOT NULL DEFAULT now(),
 ready boolean NOT NULL DEFAULT false,
 discard_at timestamptz DEFAULT now()+interval '1 hour',
 deleting boolean NOT NULL DEFAULT false
);
CREATE INDEX files_by_owner ON town_files(owner,created_at);
CREATE INDEX files_expiring ON town_files(discard_at) WHERE discard_at IS NOT NULL;
ALTER TABLE players ADD COLUMN avatar text REFERENCES town_files;
ALTER TABLE posts ADD COLUMN attachment text UNIQUE REFERENCES town_files;
INSERT INTO game_schema VALUES(9);
