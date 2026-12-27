CREATE TABLE frontier_fishing_jobs (
    worker text PRIMARY KEY REFERENCES players,
    work_id text NOT NULL UNIQUE,
    world_id text NOT NULL REFERENCES worlds,
    x integer NOT NULL CHECK(x BETWEEN 0 AND 9999),
    y integer NOT NULL CHECK(y BETWEEN 0 AND 9999),
    duration_ms integer NOT NULL CHECK(duration_ms>0),
    weather text NOT NULL,
    finish_at timestamptz NOT NULL
);
CREATE INDEX frontier_fishing_due ON frontier_fishing_jobs(finish_at);
INSERT INTO frontier_market_prices(world_id,day,item,price,group_size,doubled,source_version)
SELECT world_id,day,'fish',2,1,false,NULL FROM frontier_market_days ON CONFLICT DO NOTHING;
INSERT INTO game_schema VALUES(35);
