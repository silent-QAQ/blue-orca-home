CREATE INDEX frontier_commission_income ON frontier_commissions(worker,finishes_at)
    WHERE status='running';
CREATE FUNCTION frontier_income_reserved(who text, instant timestamptz) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT coalesce(sum(fee),0)::bigint
    FROM frontier_commissions
    WHERE worker=who AND status='running'
      AND (finishes_at AT TIME ZONE 'Asia/Shanghai')::date
          =(instant AT TIME ZONE 'Asia/Shanghai')::date
$$;
INSERT INTO game_schema VALUES(40);
