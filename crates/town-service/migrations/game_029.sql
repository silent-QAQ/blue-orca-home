CREATE TABLE frontier_village_markets (
    village text PRIMARY KEY REFERENCES frontier_villages,
    world_id text NOT NULL REFERENCES worlds,
    x int NOT NULL CHECK(x BETWEEN 0 AND 9992),
    y int NOT NULL CHECK(y BETWEEN 0 AND 9994),
    level int NOT NULL DEFAULT 1 CHECK(level BETWEEN 1 AND 3),
    ready_at timestamptz NOT NULL,
    opened_at timestamptz NOT NULL CHECK(opened_at<=ready_at),
    UNIQUE(village,world_id)
);
CREATE INDEX frontier_village_markets_world ON frontier_village_markets(world_id,x,y);

CREATE TABLE frontier_village_market_materials (
    village text REFERENCES frontier_villages,
    item text CHECK(item IN ('wood','stone')),
    quantity int NOT NULL CHECK(quantity>=0),
    PRIMARY KEY(village,item)
);
CREATE TABLE frontier_village_market_material_log (
    village text NOT NULL REFERENCES frontier_villages,
    resident text NOT NULL REFERENCES players,
    operation text NOT NULL,
    item text NOT NULL CHECK(item IN ('wood','stone')),
    delta int NOT NULL CHECK(delta<>0),
    at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(resident,operation,item)
);

ALTER TABLE frontier_market_slots DROP CONSTRAINT frontier_market_slots_venue_id_check;
ALTER TABLE frontier_market_slots ADD COLUMN village text,
    ADD FOREIGN KEY(village,world_id) REFERENCES frontier_village_markets(village,world_id),
    ADD CHECK((village IS NULL AND venue_id IN ('tower_center','tower_nw','tower_ne','tower_sw','tower_se'))
              OR (village IS NOT NULL AND venue_id=village));
CREATE UNIQUE INDEX frontier_market_stall_owner ON frontier_market_slots(village,owner) WHERE village IS NOT NULL;
CREATE INDEX frontier_market_slots_village ON frontier_market_slots(village);

CREATE FUNCTION village_land(w text,x0 int,y0 int,x1 int,y1 int)
RETURNS TABLE(x int,y int,tile smallint,generation bigint,depleted bool,working bool,
              dwelling text,door bool,farm jsonb,project text,passage bool,market text)
LANGUAGE sql STABLE AS $$
    WITH markets AS (
        SELECT a.x,b.y,m.village
        FROM frontier_village_markets m
        CROSS JOIN LATERAL generate_series(greatest(x0,m.x),least(x1,m.x+7)) a(x)
        CROSS JOIN LATERAL generate_series(greatest(y0,m.y),least(y1,m.y+5)) b(y)
        WHERE m.world_id=w AND m.x<=x1 AND m.x+7>=x0 AND m.y<=y1 AND m.y+5>=y0
    )
    SELECT coalesce(c.x,m.x),coalesce(c.y,m.y),c.tile,coalesce(c.generation,1),
           coalesce(c.depleted,false),coalesce(c.working,false),c.dwelling,c.door,c.farm,
           c.project,coalesce(c.passage,false),m.village
    FROM construction_land(w,x0,y0,x1,y1) c FULL JOIN markets m USING(x,y)
$$;

CREATE TABLE frontier_village_market_fees (
    order_id text PRIMARY KEY REFERENCES frontier_market_orders,
    village text NOT NULL REFERENCES frontier_villages,
    treasury_coins integer NOT NULL CHECK(treasury_coins>=0),
    retired_coins integer NOT NULL CHECK(retired_coins>=0)
);
CREATE FUNCTION village_market_credit() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    destination text;
    share integer;
BEGIN
    SELECT village INTO destination FROM frontier_market_slots WHERE id=NEW.slot_id;
    IF destination IS NOT NULL THEN
        share := NEW.fee_coins/2;
        INSERT INTO frontier_village_market_fees VALUES(NEW.id,destination,share,NEW.fee_coins-share);
        IF share>0 THEN
            UPDATE frontier_villages SET treasury=treasury+share WHERE id=destination;
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER frontier_village_market_credit AFTER UPDATE OF status ON frontier_market_orders
    FOR EACH ROW WHEN (OLD.status='active' AND NEW.status='sold') EXECUTE FUNCTION village_market_credit();
CREATE TRIGGER immutable_village_market_fees BEFORE UPDATE OR DELETE OR TRUNCATE ON frontier_village_market_fees
    FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
CREATE TRIGGER immutable_village_market_material_log BEFORE UPDATE OR DELETE OR TRUNCATE ON frontier_village_market_material_log
    FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();

INSERT INTO game_schema VALUES(29);
