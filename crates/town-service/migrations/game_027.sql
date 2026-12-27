ALTER TABLE frontier_villages ADD COLUMN level int NOT NULL DEFAULT 1 CHECK(level BETWEEN 1 AND 13);
ALTER TABLE frontier_villages ADD COLUMN half int GENERATED ALWAYS AS (30+10*level) STORED;
ALTER TABLE frontier_village_proposals
    ADD COLUMN upgrade_village text REFERENCES frontier_villages,
    ADD COLUMN target_level int CHECK(target_level BETWEEN 2 AND 13),
    ADD CHECK ((upgrade_village IS NULL)=(target_level IS NULL));

CREATE FUNCTION frontier_population(v frontier_villages, at_ms bigint) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT count(*) FROM frontier_village_members m
    JOIN frontier_homes h ON h.owner=frontier_residence(m.resident,at_ms)
    WHERE m.village=v.id AND h.world_id=v.world_id
      AND h.cx-h.level-2>=v.x-v.half AND h.cx+h.level+2<=v.x+v.half
      AND h.cy-h.level-2>=v.y-v.half AND h.cy+h.level+2<=v.y+v.half
$$;

CREATE OR REPLACE FUNCTION frontier_village_info(who text, offset_xy int) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('id',v.id,'name',v.name,'x',v.x-offset_xy,'y',v.y-offset_xy,
        'mayor',v.mayor,'level',v.level,'size',2*v.half,
        'tier',CASE WHEN v.level=13 THEN 'city' WHEN v.level>=5 THEN 'town' ELSE 'village' END,
        'population',frontier_population(v,rental_ms()))
    FROM frontier_village_members m JOIN frontier_villages v ON v.id=m.village
    WHERE m.resident=who
$$;

-- Include reserved expansions as well as completed plots.
CREATE FUNCTION frontier_expansion_owners(v frontier_villages) RETURNS SETOF text
LANGUAGE sql STABLE AS $$
    SELECT DISTINCT owner FROM (
        SELECT owner,cx,cy,level FROM frontier_homes WHERE world_id=v.world_id
        UNION ALL
        SELECT j.owner,j.cx,j.cy,j.level FROM home_projects j JOIN frontier_homes h USING(owner)
        WHERE h.world_id=v.world_id AND j.completed_ms IS NULL
    ) p
    WHERE cx-level-2<v.x+v.half+10 AND cx+level+2>v.x-v.half-10
      AND cy-level-2<v.y+v.half+10 AND cy+level+2>v.y-v.half-10
      AND NOT (cx-level-2>=v.x-v.half AND cx+level+2<=v.x+v.half
           AND cy-level-2>=v.y-v.half AND cy+level+2<=v.y+v.half)
$$;
INSERT INTO game_schema VALUES(27);
