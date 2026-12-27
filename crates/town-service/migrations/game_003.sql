CREATE TABLE terrain_cost (
    source smallint NOT NULL CHECK(source IN (0,1,2,5,7)),
    dest smallint NOT NULL CHECK(dest IN (0,1,2,5,7)),
    price integer NOT NULL CHECK(price BETWEEN 0 AND 100000),
    PRIMARY KEY(source,dest), CHECK(source<>dest)
);
INSERT INTO terrain_cost
SELECT s,d,CASE d WHEN 0 THEN 2 WHEN 1 THEN 4 WHEN 2 THEN 3 WHEN 5 THEN 6 ELSE 10 END
              +CASE s WHEN 5 THEN 3 WHEN 7 THEN 6 ELSE 0 END
FROM unnest(ARRAY[0,1,2,5,7]) s CROSS JOIN unnest(ARRAY[0,1,2,5,7]) d WHERE s<>d;
CREATE TABLE terrain_overlays (
    world_id text NOT NULL REFERENCES worlds, x int NOT NULL CHECK(x BETWEEN 0 AND 9999),
    y int NOT NULL CHECK(y BETWEEN 0 AND 9999), tile smallint NOT NULL CHECK(tile IN (1,2,5,7)),
    PRIMARY KEY(world_id,x,y)
);
CREATE INDEX help_active_sender ON posts(sender) WHERE channel='help' AND reward>0 AND NOT closed;
CREATE INDEX help_active_worker ON posts(worker) WHERE channel='help' AND reward>0 AND NOT closed;
INSERT INTO game_schema VALUES(3);
