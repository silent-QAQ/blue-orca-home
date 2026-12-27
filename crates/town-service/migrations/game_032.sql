ALTER TABLE frontier_villages
    ADD COLUMN entry_x integer CHECK(entry_x BETWEEN 0 AND 9999),
    ADD COLUMN entry_y integer CHECK(entry_y BETWEEN 0 AND 9999),
    ADD COLUMN visit_mode text NOT NULL DEFAULT 'members' CHECK(visit_mode IN ('members','public','invite')),
    ADD CHECK((entry_x IS NULL)=(entry_y IS NULL));
CREATE INDEX frontier_village_entry ON frontier_villages(world_id,entry_x,entry_y) WHERE entry_x IS NOT NULL;
CREATE TABLE frontier_village_travel_invites (
    village text REFERENCES frontier_villages,
    resident text REFERENCES players,
    PRIMARY KEY(village,resident)
);
CREATE FUNCTION travel_land(w text,x0 int,y0 int,x1 int,y1 int)
RETURNS TABLE(x int,y int,tile smallint,generation bigint,depleted bool,working bool,
              dwelling text,door bool,farm jsonb,project text,passage bool,market text,facility jsonb,entry bool)
LANGUAGE sql STABLE AS $$
    SELECT coalesce(c.x,v.entry_x),coalesce(c.y,v.entry_y),c.tile,coalesce(c.generation,1),
           coalesce(c.depleted,false),coalesce(c.working,false),c.dwelling,c.door,c.farm,
           c.project,coalesce(c.passage,false),c.market,c.facility,v.entry_x IS NOT NULL
    FROM facility_land(w,x0,y0,x1,y1) c FULL JOIN (
        SELECT entry_x,entry_y FROM frontier_villages WHERE world_id=w
        AND entry_x BETWEEN x0 AND x1 AND entry_y BETWEEN y0 AND y1
    ) v ON c.x=v.entry_x AND c.y=v.entry_y
$$;
INSERT INTO game_schema VALUES(32);
