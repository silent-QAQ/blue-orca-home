-- A live auction's leading bid is its single source of frozen funds.
ALTER TABLE frontier_market_orders
    ADD COLUMN kind text NOT NULL DEFAULT 'fixed' CHECK(kind IN ('fixed','auction')),
    ADD COLUMN highest_bid integer CHECK(highest_bid BETWEEN price AND 1000000000),
    ADD COLUMN leader text REFERENCES players,
    DROP COLUMN fee_coins;
ALTER TABLE frontier_market_orders
    ADD COLUMN fee_coins integer GENERATED ALWAYS AS
        (((coalesce(highest_bid,price)::bigint*fee_bp+5000)/10000)::int) STORED,
    ADD CHECK((highest_bid IS NULL)=(leader IS NULL)),
    ADD CHECK(leader IS NULL OR (kind='auction' AND leader<>seller AND status IN ('active','sold'))),
    ADD CHECK(kind<>'auction' OR status<>'sold' OR (leader IS NOT NULL AND buyer=leader));
CREATE INDEX frontier_market_holds ON frontier_market_orders(leader)
    INCLUDE(highest_bid) WHERE status='active' AND leader IS NOT NULL;

ALTER TABLE ledger ADD COLUMN frozen_delta bigint NOT NULL DEFAULT 0;
CREATE TABLE frontier_market_bids (
    order_id text NOT NULL REFERENCES frontier_market_orders,
    version int NOT NULL CHECK(version>1),
    bidder text NOT NULL REFERENCES players,
    request_key text NOT NULL,
    amount integer NOT NULL CHECK(amount BETWEEN 1 AND 1000000000),
    at timestamptz NOT NULL,
    PRIMARY KEY(order_id,version),
    UNIQUE(bidder,request_key),
    FOREIGN KEY(bidder,request_key) REFERENCES ledger(player,key)
);
CREATE TRIGGER immutable_market_bids BEFORE UPDATE OR DELETE OR TRUNCATE ON frontier_market_bids
    FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();

INSERT INTO game_schema VALUES(17);
