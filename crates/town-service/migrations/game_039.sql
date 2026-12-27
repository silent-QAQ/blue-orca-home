CREATE TABLE frontier_commissions (
    id text PRIMARY KEY,
    owner text NOT NULL REFERENCES players,
    worker text REFERENCES players,
    world_id text NOT NULL REFERENCES worlds,
    venue_id text NOT NULL,
    recipe text NOT NULL REFERENCES frontier_processing_recipes,
    runs integer NOT NULL CHECK(runs BETWEEN 1 AND 20),
    fee integer NOT NULL CHECK(fee BETWEEN 1 AND 1000000),
    duration_ms integer NOT NULL CHECK(duration_ms>0),
    shelf_hours integer,
    status text NOT NULL DEFAULT 'open' CHECK(status IN ('open','running','done','refunded')),
    deadline timestamptz NOT NULL,
    close_at timestamptz NOT NULL,
    finishes_at timestamptz,
    claimed_at timestamptz,
    CHECK(worker IS DISTINCT FROM owner)
);
CREATE INDEX frontier_commission_venue ON frontier_commissions(world_id,venue_id,close_at,id) WHERE status='open';
CREATE INDEX frontier_commission_close ON frontier_commissions(close_at,id) WHERE status='open';
CREATE UNIQUE INDEX frontier_commission_queue ON frontier_commissions(worker) WHERE status='running';
CREATE INDEX frontier_commission_due ON frontier_commissions(finishes_at,id) WHERE status='running';
CREATE INDEX frontier_commission_owner ON frontier_commissions(owner,deadline DESC);
CREATE INDEX frontier_commission_worker ON frontier_commissions(worker,deadline DESC);
CREATE TABLE frontier_commission_materials (
    commission text REFERENCES frontier_commissions(id),
    original_batch text,
    item text NOT NULL,
    quantity integer NOT NULL CHECK(quantity>0),
    created_at timestamptz NOT NULL,
    expires_at timestamptz,
    cook_level integer,
    PRIMARY KEY(commission,original_batch)
);
CREATE INDEX commission_income ON ledger(player,at) WHERE reason='完成代工';
CREATE OR REPLACE FUNCTION bounty_earned(who text, instant timestamptz) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT coalesce(sum(delta),0)::bigint FROM ledger
    WHERE player=who AND reason IN ('完成悬赏','完成代工')
      AND at >= date_trunc('day',instant,'Asia/Shanghai')
      AND at < date_trunc('day',instant,'Asia/Shanghai')+interval '24 hours'
$$;
INSERT INTO game_schema VALUES(39);
