-- Frontier uses its own database; the legacy mode retains the old limits.
ALTER TABLE players
    DROP CONSTRAINT players_floor_no_check,
    DROP CONSTRAINT players_ix_check,
    DROP CONSTRAINT players_iy_check,
    ADD CHECK (floor_no BETWEEN -1 AND 4),
    ADD CHECK (ix BETWEEN 0 AND 71),
    ADD CHECK (iy BETWEEN 0 AND 71);
INSERT INTO game_schema VALUES(21);
