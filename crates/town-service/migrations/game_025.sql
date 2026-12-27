CREATE TABLE frontier_villages (
    id text PRIMARY KEY,
    world_id text NOT NULL REFERENCES worlds,
    name text NOT NULL,
    x int NOT NULL,
    y int NOT NULL,
    mayor text NOT NULL REFERENCES players,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX frontier_villages_world ON frontier_villages(world_id);

CREATE TABLE frontier_village_members (
    resident text PRIMARY KEY REFERENCES players,
    village text NOT NULL REFERENCES frontier_villages
);
CREATE INDEX frontier_village_members_village ON frontier_village_members(village);

CREATE TABLE frontier_village_proposals (
    id text PRIMARY KEY,
    founder text NOT NULL REFERENCES players,
    world_id text NOT NULL REFERENCES worlds,
    name text NOT NULL,
    x int NOT NULL,
    y int NOT NULL,
    expires_at timestamptz NOT NULL DEFAULT (clock_timestamp()+interval '24 hours'),
    status text NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','rejected','cancelled','created'))
);
CREATE UNIQUE INDEX frontier_village_pending ON frontier_village_proposals(founder) WHERE status='pending';
CREATE TABLE frontier_village_signatures (
    proposal text REFERENCES frontier_village_proposals,
    resident text REFERENCES players,
    contribution integer CHECK(contribution BETWEEN 0 AND 3000),
    approved boolean NOT NULL DEFAULT false,
    PRIMARY KEY(proposal,resident)
);
CREATE INDEX frontier_village_signatures_resident ON frontier_village_signatures(resident);

CREATE FUNCTION village_affected(world text, px int, py int) RETURNS SETOF text
LANGUAGE sql STABLE AS $$
    SELECT owner FROM frontier_homes
    WHERE world_id=world
      AND greatest(0,cx-level-2-px,px-(cx+level+1))^2
        + greatest(0,cy-level-2-py,py-(cy+level+1))^2<=320*320
$$;

CREATE FUNCTION frontier_village_info(who text, offset_xy int) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('id',v.id,'name',v.name,'x',v.x-offset_xy,'y',v.y-offset_xy,
        'mayor',v.mayor,'size',80,'population',(
            SELECT count(*) FROM frontier_village_members member
            JOIN frontier_homes h ON h.owner=frontier_residence(member.resident,tick.ms)
            WHERE member.village=v.id AND h.world_id=v.world_id
              AND h.cx-h.level-2>=v.x-40 AND h.cx+h.level+2<=v.x+40
              AND h.cy-h.level-2>=v.y-40 AND h.cy+h.level+2<=v.y+40))
    FROM frontier_village_members m JOIN frontier_villages v ON v.id=m.village
    CROSS JOIN (SELECT rental_ms() AS ms) tick
    WHERE m.resident=who
$$;
INSERT INTO game_schema VALUES(25);
