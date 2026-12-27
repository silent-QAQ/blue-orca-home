-- One immutable official price sheet per world and Shanghai business day.
CREATE TABLE frontier_market_prices (
    world_id text NOT NULL REFERENCES worlds,
    day date NOT NULL,
    item text NOT NULL,
    price integer NOT NULL CHECK(price>0),
    group_size integer NOT NULL CHECK(group_size>0),
    doubled boolean NOT NULL DEFAULT false,
    source_version bigint,
    PRIMARY KEY(world_id,day,item)
);
CREATE INDEX frontier_market_day ON frontier_market_prices(world_id,day);
CREATE TABLE frontier_official_sales (
    owner text NOT NULL REFERENCES players,
    world_id text NOT NULL REFERENCES worlds,
    day date NOT NULL,
    request_key text NOT NULL,
    item text NOT NULL,
    quantity integer NOT NULL CHECK(quantity>0),
    income bigint NOT NULL CHECK(income>0),
    at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(owner,request_key)
);
CREATE INDEX frontier_official_sales_day ON frontier_official_sales(owner,world_id,day);
INSERT INTO game_schema VALUES(14);
