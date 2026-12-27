CREATE TABLE frontier_vehicle_state (
    owner text PRIMARY KEY REFERENCES players,
    item text NOT NULL CHECK(item IN ('rune_ferry','levitating_cart')),
    equipped_at timestamptz NOT NULL DEFAULT statement_timestamp()
);

CREATE OR REPLACE FUNCTION frontier_inventory_limit(who text) RETURNS integer
LANGUAGE sql STABLE AS $$
    SELECT CASE WHEN EXISTS(
        SELECT FROM frontier_vehicle_state WHERE owner=who AND item='levitating_cart'
    ) THEN 149 ELSE 100 END
$$;

INSERT INTO game_schema VALUES(43);
