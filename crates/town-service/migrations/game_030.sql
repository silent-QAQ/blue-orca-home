CREATE TABLE frontier_village_facilities (
    village text NOT NULL REFERENCES frontier_villages,
    world_id text NOT NULL REFERENCES worlds,
    kind text NOT NULL CHECK(kind IN ('meeting','plaza','granary')),
    x integer NOT NULL CHECK(x>=0),
    y integer NOT NULL CHECK(y>=0),
    size integer GENERATED ALWAYS AS (CASE WHEN kind='plaza' THEN 8 ELSE 6 END) STORED,
    level integer NOT NULL DEFAULT 1 CHECK(level BETWEEN 1 AND 3),
    ready_at timestamptz NOT NULL,
    opened_at timestamptz NOT NULL CHECK(opened_at<=ready_at),
    PRIMARY KEY(village,kind),
    CHECK(x+size<=10000 AND y+size<=10000)
);
CREATE INDEX frontier_village_facilities_world ON frontier_village_facilities(world_id,x,y);

CREATE FUNCTION facility_land(w text,x0 int,y0 int,x1 int,y1 int)
RETURNS TABLE(x int,y int,tile smallint,generation bigint,depleted bool,working bool,
              dwelling text,door bool,farm jsonb,project text,passage bool,market text,facility jsonb)
LANGUAGE sql STABLE AS $$
    WITH facilities AS (
        SELECT a.x,b.y,jsonb_build_object('kind',f.kind,'village',f.village,
            'open',f.opened_at<=statement_timestamp(),
            'level',f.level-(f.ready_at>statement_timestamp())::int) AS info
        FROM frontier_village_facilities f
        CROSS JOIN LATERAL generate_series(greatest(x0,f.x),least(x1,f.x+f.size-1)) a(x)
        CROSS JOIN LATERAL generate_series(greatest(y0,f.y),least(y1,f.y+f.size-1)) b(y)
        WHERE f.world_id=w AND f.x<=x1 AND f.x+f.size-1>=x0 AND f.y<=y1 AND f.y+f.size-1>=y0
    )
    SELECT coalesce(c.x,f.x),coalesce(c.y,f.y),c.tile,coalesce(c.generation,1),
           coalesce(c.depleted,false),coalesce(c.working,false),c.dwelling,c.door,c.farm,
           c.project,coalesce(c.passage,false),c.market,f.info
    FROM village_land(w,x0,y0,x1,y1) c FULL JOIN facilities f USING(x,y)
$$;

CREATE TABLE frontier_village_announcements (
    village text NOT NULL REFERENCES frontier_villages,
    id text NOT NULL,
    author text NOT NULL REFERENCES players,
    title text NOT NULL CHECK(char_length(title) BETWEEN 1 AND 80),
    body text NOT NULL CHECK(char_length(body) BETWEEN 1 AND 1200),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(village,id)
);
CREATE INDEX frontier_village_announcements_recent ON frontier_village_announcements(village,created_at DESC,id);

INSERT INTO game_schema VALUES(30);
