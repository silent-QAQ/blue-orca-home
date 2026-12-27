CREATE TABLE frontier_granary_batches (
    id text PRIMARY KEY,
    village text NOT NULL REFERENCES frontier_villages,
    donor text NOT NULL REFERENCES players,
    item text NOT NULL,
    remaining int NOT NULL CHECK(remaining>=0),
    created_at timestamptz NOT NULL,
    expires_at timestamptz CHECK(expires_at>created_at),
    source_key text NOT NULL
);
CREATE INDEX frontier_granary_live ON frontier_granary_batches(village,expires_at,id) WHERE remaining>0;
CREATE TABLE frontier_granary_grants (
    village text REFERENCES frontier_villages,
    resident text REFERENCES players,
    item text,
    remaining int NOT NULL CHECK(remaining>=0),
    PRIMARY KEY(village,resident,item)
);
CREATE TABLE frontier_granary_log (
    village text NOT NULL REFERENCES frontier_villages,
    actor text REFERENCES players,
    operation text,
    kind text NOT NULL CHECK(kind IN ('deposit','withdraw','grant')),
    resident text NOT NULL REFERENCES players,
    item text NOT NULL,
    batch text,
    quantity int NOT NULL CHECK(quantity>=0),
    at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(actor,operation)
);
CREATE TRIGGER immutable_granary_log BEFORE UPDATE OR DELETE OR TRUNCATE ON frontier_granary_log
    FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
INSERT INTO game_schema VALUES(31);
