CREATE TABLE frontier_market_orders (
    id text PRIMARY KEY,
    slot_id text NOT NULL,
    world_id text NOT NULL,
    venue_id text NOT NULL,
    seller text NOT NULL REFERENCES players,
    buyer text REFERENCES players,
    item text NOT NULL,
    price integer NOT NULL CHECK(price BETWEEN 1 AND 1000000000),
    fee_bp integer NOT NULL CHECK(fee_bp BETWEEN 0 AND 10000),
    fee_coins integer GENERATED ALWAYS AS (((price::bigint*fee_bp+5000)/10000)::int) STORED,
    listed_at timestamptz NOT NULL,
    ends_at timestamptz NOT NULL CHECK(ends_at>listed_at),
    closed_at timestamptz,
    status text NOT NULL DEFAULT 'active' CHECK(status IN ('active','sold','cancelled','expired')),
    version integer NOT NULL DEFAULT 1 CHECK(version>0),
    FOREIGN KEY(slot_id,world_id,venue_id) REFERENCES frontier_market_slots(id,world_id,venue_id),
    CHECK((status='active')=(closed_at IS NULL)),
    CHECK((status='sold')=(buyer IS NOT NULL)),
    CHECK(seller<>buyer)
);
CREATE UNIQUE INDEX frontier_market_order_slot ON frontier_market_orders(slot_id) WHERE status='active';
CREATE INDEX frontier_market_order_venue ON frontier_market_orders(world_id,venue_id,id) WHERE status='active';
CREATE INDEX frontier_market_order_due ON frontier_market_orders(ends_at,id) WHERE status='active';
CREATE INDEX frontier_market_order_recipient ON frontier_market_orders((coalesce(buyer,seller)),world_id,venue_id,id)
    WHERE status<>'active';

CREATE TABLE frontier_market_lots (
    order_id text NOT NULL REFERENCES frontier_market_orders,
    batch_id text NOT NULL,
    quantity integer NOT NULL CHECK(quantity>0),
    created_at timestamptz NOT NULL,
    expires_at timestamptz CHECK(expires_at>created_at),
    source_key text NOT NULL,
    claimed integer NOT NULL DEFAULT 0 CHECK(claimed>=0),
    spoiled integer NOT NULL DEFAULT 0 CHECK(spoiled>=0 AND claimed+spoiled<=quantity),
    spoiled_at timestamptz,
    PRIMARY KEY(order_id,batch_id),
    CHECK((spoiled=0)=(spoiled_at IS NULL))
);
CREATE INDEX frontier_market_lot_due ON frontier_market_lots(expires_at,order_id,batch_id)
    WHERE expires_at IS NOT NULL AND quantity>claimed+spoiled;

INSERT INTO game_schema VALUES(16);
