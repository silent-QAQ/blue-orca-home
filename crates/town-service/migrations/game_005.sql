ALTER TABLE economy ADD COLUMN market_fee_bp integer NOT NULL DEFAULT 300
    CHECK(market_fee_bp BETWEEN 0 AND 10000);
CREATE TABLE listings (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    seller text NOT NULL REFERENCES players,
    world_id text NOT NULL REFERENCES worlds,
    batch jsonb NOT NULL,
    auction boolean NOT NULL,
    price bigint NOT NULL CHECK(price BETWEEN 1 AND 1000000000),
    fee_bp integer NOT NULL CHECK(fee_bp BETWEEN 0 AND 10000),
    deadline bigint NOT NULL,
    bidder text REFERENCES players,
    state text NOT NULL DEFAULT 'open' CHECK(state IN ('open','sold','returned','spoiled')),
    CHECK (seller IS DISTINCT FROM bidder),
    CHECK (deadline < (batch->>'expires')::bigint)
);
CREATE UNIQUE INDEX escrow_batch ON listings ((batch->>'id')) WHERE state='open';
CREATE INDEX due_listings ON listings(deadline,id) WHERE state='open';
CREATE INDEX market_history ON listings(seller,id DESC);
CREATE INDEX bidder_history ON listings(bidder,id DESC);
CREATE TABLE deliveries (
    listing bigint PRIMARY KEY REFERENCES listings,
    owner text NOT NULL REFERENCES players,
    batch jsonb NOT NULL
);
CREATE INDEX outstanding_delivery ON deliveries(owner,listing);
CREATE TABLE market_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    listing bigint NOT NULL REFERENCES listings,
    actor text NOT NULL REFERENCES players,
    action text NOT NULL,
    amount bigint NOT NULL,
    at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TRIGGER immutable_market BEFORE DELETE OR UPDATE OR TRUNCATE ON market_events
    FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
INSERT INTO game_schema VALUES(5);
