CREATE TABLE field_trips (
 owner text PRIMARY KEY REFERENCES players(id) ON DELETE CASCADE,
 trip text NOT NULL, world text NOT NULL, plan jsonb NOT NULL,
 gains jsonb NOT NULL DEFAULT '{}', status text NOT NULL DEFAULT 'running',
 job text, expires timestamptz NOT NULL DEFAULT now()+interval '8 hours',
 wake timestamptz NOT NULL DEFAULT now(), steps int NOT NULL DEFAULT 0
);
CREATE INDEX field_wake ON field_trips(wake) WHERE status='running';
INSERT INTO game_schema VALUES(54);
