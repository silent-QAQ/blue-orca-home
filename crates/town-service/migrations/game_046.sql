ALTER TABLE frontier_production_jobs
    ALTER COLUMN duration_ms TYPE bigint;

INSERT INTO game_schema VALUES(46);
