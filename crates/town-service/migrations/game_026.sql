CREATE TABLE frontier_build_permits (
    id text PRIMARY KEY,
    village text NOT NULL REFERENCES frontier_villages,
    applicant text NOT NULL REFERENCES players,
    purpose text NOT NULL CHECK(purpose IN ('build','expand')),
    x1 int NOT NULL,
    y1 int NOT NULL,
    x2 int NOT NULL,
    y2 int NOT NULL,
    door_x int NOT NULL,
    approved boolean NOT NULL DEFAULT false,
    used boolean NOT NULL DEFAULT false,
    expires_at timestamptz NOT NULL DEFAULT (clock_timestamp()+interval '24 hours')
);
CREATE INDEX frontier_build_permits_village ON frontier_build_permits(village,expires_at);
CREATE INDEX frontier_build_permits_applicant ON frontier_build_permits(applicant,expires_at);
INSERT INTO game_schema VALUES(26);
