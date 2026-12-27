CREATE TABLE frontier_public_projects (
    id text PRIMARY KEY,
    village text NOT NULL REFERENCES frontier_villages,
    kind text NOT NULL CHECK(kind IN ('market','meeting','granary','plaza')),
    level int NOT NULL CHECK(level BETWEEN 1 AND 3),
    updated_ms bigint NOT NULL,
    remaining bigint NOT NULL CHECK(remaining>=0),
    due_ms bigint NOT NULL,
    UNIQUE(village,kind,level)
);
CREATE TABLE frontier_public_helpers (
    work_id text PRIMARY KEY,
    project text NOT NULL REFERENCES frontier_public_projects,
    worker text NOT NULL REFERENCES players,
    joined_ms bigint NOT NULL,
    initial_skill_ms bigint NOT NULL,
    worked_ms bigint NOT NULL DEFAULT 0,
    left_ms bigint
);
CREATE UNIQUE INDEX frontier_public_helper_active ON frontier_public_helpers(worker) WHERE left_ms IS NULL;
CREATE INDEX frontier_public_helper_crew ON frontier_public_helpers(project,worker) WHERE left_ms IS NULL;
INSERT INTO game_schema VALUES(34);
