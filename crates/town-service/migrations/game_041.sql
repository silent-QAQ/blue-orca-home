CREATE TABLE frontier_production_plans (
    id text PRIMARY KEY,
    title text NOT NULL,
    steps jsonb NOT NULL CHECK(jsonb_typeof(steps)='array'),
    CHECK(jsonb_array_length(steps) BETWEEN 2 AND 20)
);

CREATE TABLE frontier_production_jobs (
    id text NOT NULL,
    owner text NOT NULL REFERENCES players,
    world_id text NOT NULL REFERENCES worlds,
    venue_id text NOT NULL,
    plan_id text NOT NULL REFERENCES frontier_production_plans,
    output_item text NOT NULL REFERENCES frontier_processing_recipes,
    quantity integer NOT NULL CHECK(quantity BETWEEN 1 AND 20),
    snapshot jsonb NOT NULL,
    duration_ms integer NOT NULL CHECK(duration_ms>0),
    finishes_at timestamptz NOT NULL,
    expires_at timestamptz CHECK(expires_at>finishes_at),
    settled boolean NOT NULL DEFAULT false,
    claimed_at timestamptz,
    PRIMARY KEY(owner,id)
);
CREATE UNIQUE INDEX frontier_production_running ON frontier_production_jobs(owner) WHERE NOT settled;
CREATE INDEX frontier_production_due ON frontier_production_jobs(finishes_at) WHERE NOT settled;
CREATE INDEX frontier_production_owner ON frontier_production_jobs(owner,finishes_at DESC,id);

INSERT INTO frontier_production_plans(id,title,steps) VALUES
('bread_from_wheat','麦田面包',
 '[{"recipe":"flour","depends":[]},{"recipe":"bread","depends":["flour"]}]'),
('fisher_meal_from_paddy','稻田鱼饭',
 '[{"recipe":"rice","depends":[]},{"recipe":"fisher_meal","depends":["rice"]}]');

INSERT INTO game_schema VALUES(41);
