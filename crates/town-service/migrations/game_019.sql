CREATE FUNCTION construction_ms() RETURNS bigint LANGUAGE sql VOLATILE AS $$
    SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint
$$;
CREATE TABLE home_projects (
    id text PRIMARY KEY, owner text NOT NULL REFERENCES frontier_homes,
    level int NOT NULL CHECK(level BETWEEN 2 AND 16),
    cx int NOT NULL, cy int NOT NULL, door_x int NOT NULL, door_y int NOT NULL,
    expand_left int NOT NULL CHECK(expand_left BETWEEN 0 AND 2),
    expand_up int NOT NULL CHECK(expand_up BETWEEN 0 AND 2),
    started_ms bigint NOT NULL, updated_ms bigint NOT NULL, due_ms bigint NOT NULL,
    remaining bigint NOT NULL CHECK(remaining>=0), owner_worked_ms bigint NOT NULL DEFAULT 0 CHECK(owner_worked_ms>=0),
    completed_ms bigint,
    UNIQUE(owner,level), CHECK(started_ms<=updated_ms AND updated_ms<=due_ms),
    CHECK((completed_ms IS NULL)=(remaining>0))
);
CREATE UNIQUE INDEX active_expansion ON home_projects(owner) WHERE completed_ms IS NULL;
CREATE INDEX construction_due ON home_projects(due_ms) WHERE completed_ms IS NULL;
CREATE TABLE home_helpers (
    worker text NOT NULL REFERENCES players, work_id text NOT NULL,
    project text NOT NULL REFERENCES home_projects, joined_ms bigint NOT NULL,
    initial_skill_ms bigint NOT NULL CHECK(initial_skill_ms>=0),
    worked_ms bigint NOT NULL DEFAULT 0 CHECK(worked_ms>=0), left_ms bigint CHECK(left_ms>=joined_ms),
    PRIMARY KEY(worker,work_id)
);
CREATE UNIQUE INDEX one_build_site ON home_helpers(worker) WHERE left_ms IS NULL;
CREATE INDEX site_workers ON home_helpers(project) WHERE left_ms IS NULL;
ALTER TABLE home_cells ADD COLUMN project text REFERENCES home_projects,
    ADD COLUMN passage boolean NOT NULL DEFAULT false;
CREATE INDEX home_footprint ON home_cells(owner);
CREATE INDEX construction_cells ON home_cells(project) WHERE project IS NOT NULL;

-- Keep the same spatial source for collision checks and clipped chunk reads.
CREATE FUNCTION construction_land(w text,x0 int,y0 int,x1 int,y1 int)
RETURNS TABLE(x int,y int,tile smallint,generation bigint,depleted bool,working bool,
              dwelling text,door bool,farm jsonb,project text,passage bool)
LANGUAGE sql STABLE AS $$
    SELECT c.*,h.project,coalesce(h.passage,false)
    FROM frontier_land(w,x0,y0,x1,y1) c
    LEFT JOIN home_cells h ON h.world_id=w AND h.x=c.x AND h.y=c.y
$$;
INSERT INTO game_schema VALUES(19);
