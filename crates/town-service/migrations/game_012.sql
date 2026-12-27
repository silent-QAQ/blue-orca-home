-- Natural nodes exist implicitly at generation 1 until first worked.
CREATE TABLE gather_nodes (
    world_id text REFERENCES worlds, x int CHECK(x BETWEEN 0 AND 9999),
    y int CHECK(y BETWEEN 0 AND 9999), generation bigint NOT NULL DEFAULT 1,
    worker text UNIQUE REFERENCES players, work_id text, item text,
    duration_ms integer, finish_at timestamptz, regrow_at timestamptz,
    PRIMARY KEY(world_id,x,y),
    CHECK ((worker IS NULL AND work_id IS NULL AND item IS NULL AND duration_ms IS NULL AND finish_at IS NULL)
        OR (worker IS NOT NULL AND work_id IS NOT NULL AND item IS NOT NULL AND duration_ms IS NOT NULL
            AND duration_ms>0 AND finish_at IS NOT NULL AND regrow_at IS NULL))
);
CREATE INDEX gather_due ON gather_nodes(finish_at) WHERE finish_at IS NOT NULL;
CREATE INDEX gather_regrow ON gather_nodes(regrow_at) WHERE regrow_at IS NOT NULL;
CREATE TABLE gathering_skills (
    owner text REFERENCES players, profession text, worked_ms bigint NOT NULL CHECK(worked_ms>=0),
    PRIMARY KEY(owner,profession)
);
CREATE FUNCTION gather_level(ms bigint) RETURNS int LANGUAGE sql IMMUTABLE AS $$
    SELECT width_bucket(ms/60000,ARRAY[20,80,200,450,900]::bigint[])
$$;
CREATE TABLE material_log (
    owner text REFERENCES players, operation text, batch text, item text NOT NULL,
    delta int NOT NULL CHECK(delta<>0), at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(owner,operation,batch)
);
CREATE TABLE frontier_homes (
    owner text PRIMARY KEY REFERENCES players, world_id text NOT NULL REFERENCES worlds,
    cx int NOT NULL, cy int NOT NULL, door_x int NOT NULL, door_y int NOT NULL,
    level int NOT NULL DEFAULT 1 CHECK(level BETWEEN 1 AND 16),
    UNIQUE(owner,world_id)
);
CREATE TABLE home_cells (
    world_id text, x int CHECK(x BETWEEN 0 AND 9999), y int CHECK(y BETWEEN 0 AND 9999),
    owner text NOT NULL, door boolean NOT NULL, PRIMARY KEY(world_id,x,y),
    FOREIGN KEY(owner,world_id) REFERENCES frontier_homes(owner,world_id)
);
CREATE UNIQUE INDEX home_door ON home_cells(owner) WHERE door;

-- The map, collisions, gathering and placement must see the same sparse overrides.
CREATE FUNCTION frontier_cells(w text, x0 integer, y0 integer, x1 integer, y1 integer)
RETURNS TABLE (x int, y int, tile smallint, generation bigint, depleted bool,
               working bool, dwelling text, door bool) LANGUAGE sql STABLE AS $$
    SELECT x,y,t.tile,coalesce(n.generation,1),n.regrow_at IS NOT NULL,
           n.worker IS NOT NULL,h.owner,h.door
    FROM (SELECT * FROM terrain_overlays WHERE world_id=w AND x BETWEEN x0 AND x1 AND y BETWEEN y0 AND y1) t
    FULL JOIN (SELECT * FROM gather_nodes WHERE world_id=w AND x BETWEEN x0 AND x1 AND y BETWEEN y0 AND y1) n USING(x,y)
    FULL JOIN (SELECT * FROM home_cells WHERE world_id=w AND x BETWEEN x0 AND x1 AND y BETWEEN y0 AND y1) h USING(x,y)
$$;
INSERT INTO game_schema VALUES(12);
