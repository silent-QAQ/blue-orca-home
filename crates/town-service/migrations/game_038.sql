CREATE TABLE frontier_livestock_catalog (
    kind text PRIMARY KEY,
    wood integer NOT NULL CHECK(wood>0),
    stone integer NOT NULL CHECK(stone>0),
    feed text NOT NULL,
    minutes integer NOT NULL CHECK(minutes BETWEEN 1 AND 1440),
    item text NOT NULL UNIQUE,
    quantity integer NOT NULL CHECK(quantity BETWEEN 1 AND 10),
    shelf_hours integer NOT NULL CHECK(shelf_hours BETWEEN 1 AND 168),
    price integer NOT NULL CHECK(price>0)
);
INSERT INTO frontier_livestock_catalog VALUES
    ('chicken_coop',10,5,'crop:2',120,'egg',4,24,6),
    ('cow_barn',20,10,'crop:9',240,'milk',3,12,20);
CREATE TABLE frontier_livestock (
    owner text REFERENCES frontier_homes(owner),
    kind text REFERENCES frontier_livestock_catalog(kind),
    round_id text,
    item text,
    quantity integer,
    finishes_at timestamptz,
    expires_at timestamptz,
    PRIMARY KEY(owner,kind),
    CHECK ((round_id IS NULL AND item IS NULL AND quantity IS NULL AND finishes_at IS NULL AND expires_at IS NULL)
        OR (round_id IS NOT NULL AND item IS NOT NULL AND quantity IS NOT NULL AND quantity>0
            AND finishes_at IS NOT NULL AND expires_at IS NOT NULL AND expires_at>finishes_at))
);
INSERT INTO frontier_market_prices(world_id,day,item,price,group_size,doubled,source_version)
SELECT d.world_id,d.day,r.item,r.price,1,false,NULL
FROM frontier_market_days d CROSS JOIN frontier_livestock_catalog r ON CONFLICT DO NOTHING;
INSERT INTO game_schema VALUES(38);
