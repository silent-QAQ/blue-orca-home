-- The service has no client-controlled clock. Disposable integration databases
-- can replace this function to exercise the exact Shanghai day boundary.
CREATE FUNCTION frontier_market_now() RETURNS timestamptz
LANGUAGE sql VOLATILE AS $$ SELECT clock_timestamp() $$;

CREATE TABLE frontier_market_days (
    world_id text NOT NULL REFERENCES worlds,
    day date NOT NULL,
    daily_cap integer NOT NULL CHECK(daily_cap>0),
    PRIMARY KEY(world_id,day)
);
-- Older price sheets did not store the limit; preserve the currently active
-- limit for the transition day without regenerating any prices or sales.
INSERT INTO frontier_market_days
SELECT DISTINCT p.world_id,p.day,e.daily_cap
FROM frontier_market_prices p CROSS JOIN economy e;
ALTER TABLE frontier_market_prices ADD FOREIGN KEY(world_id,day)
    REFERENCES frontier_market_days(world_id,day);
INSERT INTO game_schema VALUES(18);
