CREATE FUNCTION rental_ms() RETURNS bigint LANGUAGE sql VOLATILE AS $$
    SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint
$$;

CREATE TABLE home_rental_offers (
    owner text PRIMARY KEY REFERENCES frontier_homes,
    daily integer NOT NULL CHECK(daily BETWEEN 0 AND 1000000),
    max_days integer NOT NULL CHECK(max_days BETWEEN 1 AND 30),
    enabled boolean NOT NULL,
    version bigint NOT NULL DEFAULT 1
);

CREATE TABLE home_rentals (
    id text PRIMARY KEY,
    owner text NOT NULL REFERENCES frontier_homes,
    tenant text NOT NULL REFERENCES players,
    start_ms bigint NOT NULL,
    end_ms bigint NOT NULL CHECK(end_ms>start_ms),
    total bigint NOT NULL CHECK(total>=0),
    released bigint NOT NULL DEFAULT 0 CHECK(released BETWEEN 0 AND total),
    due_ms bigint NOT NULL,
    closed_ms bigint,
    bound boolean NOT NULL DEFAULT false,
    CHECK(owner<>tenant)
);
CREATE UNIQUE INDEX home_rental_tenant ON home_rentals(tenant) WHERE closed_ms IS NULL;
CREATE INDEX home_rental_owner ON home_rentals(owner,end_ms) WHERE closed_ms IS NULL;
CREATE INDEX home_rental_due ON home_rentals(due_ms) WHERE closed_ms IS NULL;

CREATE FUNCTION frontier_residence(resident text, at_ms bigint) RETURNS text LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        (SELECT owner FROM home_rentals WHERE tenant=resident AND bound
         AND closed_ms IS NULL AND end_ms>at_ms),
        (SELECT owner FROM frontier_homes WHERE owner=resident)
    )
$$;
CREATE FUNCTION rental_capacity(level integer) RETURNS integer LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE WHEN level>=16 THEN 16 WHEN level>=12 THEN 8 WHEN level>=8 THEN 4
                WHEN level>=4 THEN 2 ELSE 1 END
$$;
INSERT INTO game_schema VALUES(23);
