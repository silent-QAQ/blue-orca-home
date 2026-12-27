ALTER TABLE frontier_production_jobs
    ADD COLUMN output_cook_level integer CHECK(output_cook_level BETWEEN 0 AND 5);

ALTER TABLE frontier_commissions
    ADD COLUMN output_cook_level integer CHECK(output_cook_level BETWEEN 0 AND 5);

INSERT INTO game_schema VALUES(45);
