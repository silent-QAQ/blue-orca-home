-- Populate the catalogue once, in the migration transaction. Prices are
-- editable independently of the snapshot stored in each planted field.
ALTER TABLE prices ADD COLUMN crop_version bigint NOT NULL DEFAULT 1;
ALTER TABLE prices ADD COLUMN crop_name text;
CREATE FUNCTION frontier_bump_crop() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF (NEW.seed,NEW.wet,NEW.seconds,NEW.shelf,NEW.price)
        IS DISTINCT FROM (OLD.seed,OLD.wet,OLD.seconds,OLD.shelf,OLD.price)
        AND OLD.crop_name IS NOT NULL THEN
        NEW.crop_version := OLD.crop_version+1;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER frontier_crop_revision BEFORE UPDATE ON prices
    FOR EACH ROW EXECUTE FUNCTION frontier_bump_crop();
CREATE TABLE farm_cells (
    world_id text REFERENCES worlds, x int CHECK(x BETWEEN 0 AND 9999),
    y int CHECK(y BETWEEN 0 AND 9999), owner text NOT NULL REFERENCES players,
    ditch boolean NOT NULL, source boolean NOT NULL, wet boolean NOT NULL DEFAULT false,
    job text, finish_at timestamptz, plant jsonb,
    PRIMARY KEY(world_id,x,y),
    CHECK ((job IS NULL) = (finish_at IS NULL)),
    CHECK (plant IS NULL OR (NOT ditch AND job IS NULL))
);
CREATE UNIQUE INDEX farm_site_worker ON farm_cells(owner) WHERE job IS NOT NULL;
CREATE INDEX farm_due ON farm_cells(finish_at) WHERE job IS NOT NULL;
CREATE INDEX farm_owner_fields ON farm_cells(owner) WHERE NOT ditch;
ALTER TABLE players ADD COLUMN farming_xp bigint NOT NULL DEFAULT 0 CHECK(farming_xp>=0);
CREATE TABLE farm_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner text NOT NULL REFERENCES players,
    x int NOT NULL, y int NOT NULL, event text NOT NULL, at_ms bigint NOT NULL
);
CREATE INDEX farm_events_owner ON farm_events(owner,id DESC);

CREATE FUNCTION frontier_land(w text, x0 integer, y0 integer, x1 integer, y1 integer)
RETURNS TABLE (x int, y int, tile smallint, generation bigint, depleted bool,
               working bool, dwelling text, door bool, farm jsonb) LANGUAGE sql STABLE AS $$
    SELECT x,y,c.tile,coalesce(c.generation,1),coalesce(c.depleted,false),
           coalesce(c.working,false),c.dwelling,c.door,
           CASE WHEN f.owner IS NOT NULL THEN jsonb_build_object(
             'owner',f.owner,'ditch',f.ditch,'wet',f.wet,'building',f.job IS NOT NULL,
             'crop',f.plant->'crop') END
    FROM frontier_cells(w,x0,y0,x1,y1) c FULL JOIN
      (SELECT * FROM farm_cells WHERE world_id=w AND x BETWEEN x0 AND x1 AND y BETWEEN y0 AND y1) f USING(x,y)
$$;

-- Include active reservations in the lock set; only completed land conducts
-- water. Both halves of a cut must be revisited even after a disconnection.
CREATE FUNCTION farm_network(w text, ax int, ay int)
RETURNS TABLE (x int,y int) LANGUAGE sql STABLE AS $$
    WITH RECURSIVE connected(x,y) AS (
        VALUES(ax,ay)
        UNION
        SELECT f.x,f.y FROM connected c
        CROSS JOIN (VALUES(0,1),(0,-1),(1,0),(-1,0)) d(dx,dy)
        JOIN farm_cells f ON f.world_id=w AND f.x=c.x+d.dx AND f.y=c.y+d.dy
    )
    SELECT x,y FROM connected
$$;
INSERT INTO game_schema VALUES(13);
