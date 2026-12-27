ALTER TABLE home_rentals ADD COLUMN predecessor text UNIQUE REFERENCES home_rentals;
DROP INDEX home_rental_tenant;
CREATE UNIQUE INDEX home_rental_tenant ON home_rentals(tenant)
    WHERE closed_ms IS NULL AND predecessor IS NULL;

CREATE TABLE home_rental_requests (
    rental text PRIMARY KEY REFERENCES home_rentals,
    id text NOT NULL UNIQUE,
    version bigint NOT NULL,
    days integer NOT NULL CHECK(days BETWEEN 1 AND 30)
);

CREATE FUNCTION rental_active(r home_rentals, at_ms bigint) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT r.closed_ms IS NULL AND r.predecessor IS NULL
       AND (r.end_ms>at_ms OR EXISTS (SELECT FROM home_rentals n
           WHERE n.predecessor=r.id AND n.closed_ms IS NULL AND n.end_ms>at_ms))
$$;

CREATE OR REPLACE FUNCTION frontier_residence(resident text, at_ms bigint) RETURNS text LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        (SELECT r.owner FROM home_rentals r
         WHERE r.tenant=resident AND r.bound AND rental_active(r,at_ms)),
        (SELECT owner FROM frontier_homes WHERE owner=resident)
    )
$$;
INSERT INTO game_schema VALUES(24);
