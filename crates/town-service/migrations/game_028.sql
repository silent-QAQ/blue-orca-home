ALTER TABLE frontier_villages ADD COLUMN treasury bigint NOT NULL DEFAULT 0 CHECK(treasury>=0);
ALTER TABLE frontier_villages ADD COLUMN billed_days integer NOT NULL DEFAULT 0 CHECK(billed_days>=0);

CREATE TABLE frontier_village_bills (
    village text REFERENCES frontier_villages,
    day integer,
    due_at timestamptz NOT NULL,
    amount integer NOT NULL CHECK(amount>0),
    paid_at timestamptz,
    PRIMARY KEY(village,day)
);
CREATE INDEX frontier_village_unpaid ON frontier_village_bills(village,day) WHERE paid_at IS NULL;

CREATE TABLE frontier_village_donations (
    village text REFERENCES frontier_villages,
    resident text REFERENCES players,
    operation text,
    amount bigint NOT NULL CHECK(amount>0),
    PRIMARY KEY(resident,operation)
);

CREATE FUNCTION village_now() RETURNS timestamptz LANGUAGE sql VOLATILE AS $$
    SELECT clock_timestamp()
$$;

CREATE FUNCTION village_bill(village_id text, at_time timestamptz) RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE
    v frontier_villages%ROWTYPE;
    elapsed integer;
    outstanding record;
    debt bigint;
    oldest timestamptz;
BEGIN
    SELECT * INTO STRICT v FROM frontier_villages WHERE id=village_id FOR UPDATE;
    elapsed := greatest(v.billed_days, floor(extract(epoch FROM (at_time-v.created_at))/86400)::int);
    INSERT INTO frontier_village_bills(village,day,due_at,amount)
    SELECT v.id,d,v.created_at+d*interval '24 hours',10+5*v.level
    FROM generate_series(v.billed_days+1,elapsed) d;
    FOR outstanding IN
        SELECT day,amount FROM frontier_village_bills
        WHERE village=v.id AND paid_at IS NULL ORDER BY day
    LOOP
        EXIT WHEN v.treasury<outstanding.amount;
        v.treasury := v.treasury-outstanding.amount;
        UPDATE frontier_village_bills SET paid_at=at_time WHERE village=v.id AND day=outstanding.day;
    END LOOP;
    UPDATE frontier_villages SET billed_days=elapsed,treasury=v.treasury
    WHERE id=v.id AND (billed_days<>elapsed OR treasury<>v.treasury);
    SELECT coalesce(sum(amount),0),min(due_at) INTO debt,oldest
    FROM frontier_village_bills WHERE village=v.id AND paid_at IS NULL;
    RETURN jsonb_build_object('balance',v.treasury,'debt',debt,
        'paused',coalesce(at_time>=oldest+interval '72 hours',false),
        'next_due_at',v.created_at+(elapsed+1)*interval '24 hours',
        'daily_fee',10+5*v.level,'days_covered',greatest(0,v.treasury-debt)/(10+5*v.level));
END;
$$;
INSERT INTO game_schema VALUES(28);
