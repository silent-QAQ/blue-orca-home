-- A null layer denotes harvest duty. A design always targets exactly one layer.
CREATE TABLE assignments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner text NOT NULL REFERENCES players,
    helper text NOT NULL REFERENCES players,
    layer smallint CHECK (layer BETWEEN -1 AND 3),
    base_revision integer NOT NULL CHECK (base_revision >= 0),
    expires bigint NOT NULL,
    state text NOT NULL DEFAULT 'open' CHECK(state IN ('open','submitted','approved','revoked','declined','expired')),
    proposal jsonb,
    CHECK(owner <> helper),
    CHECK((state IN ('submitted','approved')) = (proposal IS NOT NULL)),
    CHECK(proposal IS NULL OR (layer IS NOT NULL AND jsonb_array_length(proposal) = CASE WHEN layer=3 THEN 256 ELSE 1024 END))
);
CREATE UNIQUE INDEX assignment_slot ON assignments(owner,coalesce(layer,4)) WHERE state IN ('open','submitted');
CREATE INDEX assignment_helper ON assignments(helper,expires) WHERE state IN ('open','submitted');
CREATE TABLE delegated_harvest (
    assignment bigint NOT NULL REFERENCES assignments,
    cell text NOT NULL, ready bigint NOT NULL, crop smallint NOT NULL,
    collected_at bigint NOT NULL, PRIMARY KEY(assignment,cell,ready)
);
-- A fresh friendship must never resurrect the previous grant.
CREATE FUNCTION revoke_assignments() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.status='friend' THEN
        UPDATE assignments SET state='revoked',proposal=NULL
        WHERE owner=OLD.player AND helper=OLD.other AND state IN ('open','submitted');
    END IF;
    RETURN OLD;
END $$;
CREATE TRIGGER assignment_end AFTER DELETE OR UPDATE OF status ON relations
FOR EACH ROW EXECUTE FUNCTION revoke_assignments();
INSERT INTO game_schema VALUES(4);
