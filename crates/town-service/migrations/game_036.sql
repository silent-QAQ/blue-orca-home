CREATE TABLE frontier_processing_recipes (
    item text PRIMARY KEY,
    ingredient text NOT NULL,
    quantity integer NOT NULL CHECK(quantity>0),
    minutes integer NOT NULL CHECK(minutes>0),
    shelf_hours integer CHECK(shelf_hours>0),
    price integer NOT NULL CHECK(price>0)
);
INSERT INTO frontier_processing_recipes VALUES
    ('flour','crop:1',2,5,48,13), ('rice','crop:0',1,5,48,19),
    ('tofu','crop:9',1,8,24,39), ('cotton_thread','crop:10',1,10,NULL,47),
    ('sugar','crop:14',1,15,72,87), ('plank','wood',4,4,NULL,3),
    ('iron_ingot','iron_ore',2,8,NULL,4);
INSERT INTO frontier_market_prices(world_id,day,item,price,group_size,doubled,source_version)
SELECT d.world_id,d.day,r.item,r.price,1,false,NULL
FROM frontier_market_days d CROSS JOIN frontier_processing_recipes r ON CONFLICT DO NOTHING;
CREATE TABLE frontier_processing_jobs (
    id text NOT NULL,
    owner text NOT NULL REFERENCES players,
    world_id text NOT NULL REFERENCES worlds,
    venue_id text NOT NULL,
    item text NOT NULL REFERENCES frontier_processing_recipes,
    duration_ms integer NOT NULL CHECK(duration_ms>0),
    finishes_at timestamptz NOT NULL,
    expires_at timestamptz CHECK(expires_at>finishes_at),
    settled boolean NOT NULL DEFAULT false,
    claimed_at timestamptz,
    PRIMARY KEY(owner,id)
);
CREATE UNIQUE INDEX frontier_processing_running ON frontier_processing_jobs(owner) WHERE NOT settled;
CREATE INDEX frontier_processing_due ON frontier_processing_jobs(finishes_at) WHERE NOT settled;
CREATE INDEX frontier_processing_owner ON frontier_processing_jobs(owner,finishes_at DESC,id);
INSERT INTO game_schema VALUES(36);
