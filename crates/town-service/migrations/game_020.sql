CREATE TABLE home_canvas_revisions (
    owner text NOT NULL REFERENCES frontier_homes,
    layer text NOT NULL CHECK(layer IN ('exterior','f1','f2','b1','f3','f4','roof')),
    sequence bigint NOT NULL CHECK(sequence BETWEEN 1 AND 1000000000),
    level integer NOT NULL CHECK(level BETWEEN 1 AND 16),
    origin_x integer NOT NULL CHECK(origin_x>=0),
    origin_y integer NOT NULL CHECK(origin_y>=0),
    cells jsonb NOT NULL CHECK(jsonb_typeof(cells)='array' AND jsonb_array_length(cells)<=5184),
    saved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(owner,layer,sequence)
);
INSERT INTO game_schema VALUES(20);
