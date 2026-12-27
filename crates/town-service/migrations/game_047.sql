CREATE TABLE resident_control (
    resident text PRIMARY KEY REFERENCES players(id) ON DELETE CASCADE,
    mode text NOT NULL DEFAULT 'manual'
        CHECK (mode IN ('manual', 'agent', 'paused')),
    epoch bigint NOT NULL DEFAULT 1 CHECK (epoch > 0),
    client_id text,
    lease_until timestamptz,
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK (
        (mode = 'agent' AND client_id IS NOT NULL AND lease_until IS NOT NULL)
        OR (mode <> 'agent' AND client_id IS NULL AND lease_until IS NULL)
    )
);

INSERT INTO game_schema VALUES(47);
