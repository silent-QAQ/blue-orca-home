ALTER TABLE economy ADD COLUMN tower_rent_coins integer NOT NULL DEFAULT 3
    CHECK(tower_rent_coins BETWEEN 1 AND 1000000);

CREATE TABLE frontier_market_slots (
    id text PRIMARY KEY,
    owner text NOT NULL REFERENCES players,
    world_id text NOT NULL REFERENCES worlds,
    venue_id text NOT NULL CHECK(venue_id IN ('tower_center','tower_nw','tower_ne','tower_sw','tower_se')),
    started_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL CHECK(expires_at>started_at),
    UNIQUE(id,world_id,venue_id)
);
CREATE INDEX frontier_market_slots_owner_expiry ON frontier_market_slots(owner,expires_at);

INSERT INTO game_schema VALUES(15);
