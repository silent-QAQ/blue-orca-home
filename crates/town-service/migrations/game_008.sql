ALTER TABLE economy ADD COLUMN bounty_cap int NOT NULL DEFAULT 500
    CHECK(bounty_cap BETWEEN 1 AND 1000000);
CREATE INDEX bounty_income ON ledger(player,at) WHERE reason='完成悬赏';
CREATE FUNCTION bounty_earned(who text, instant timestamptz) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT coalesce(sum(delta),0)::bigint FROM ledger
    WHERE player=who AND reason='完成悬赏'
      AND at >= date_trunc('day',instant,'Asia/Shanghai')
      AND at < date_trunc('day',instant,'Asia/Shanghai')+interval '24 hours'
$$;

-- Delivery is keyed by business date, even when two schedulers overlap.
ALTER TABLE inbox ADD COLUMN brief_day date;
CREATE UNIQUE INDEX brief_once ON inbox(owner,brief_day) WHERE brief_day IS NOT NULL;
WITH existing AS (
    SELECT i.owner,d.day,min(i.id) AS first_id
    FROM inbox i JOIN players p ON i.owner=p.id JOIN daily d ON d.world_id=p.world_id
    WHERE i.actor=i.owner AND i.message='小镇日报 '||d.day::text||' 已更新：行情、热点和活动预告可查看'
    GROUP BY i.owner,d.day
)
UPDATE inbox SET brief_day=existing.day FROM existing WHERE inbox.id=existing.first_id;
CREATE OR REPLACE FUNCTION town_daily_brief() RETURNS integer LANGUAGE plpgsql AS $$
DECLARE sent integer;
BEGIN
    INSERT INTO inbox(owner,actor,message,brief_day)
    SELECT p.id,p.id,'小镇日报 '||d.day::text||' 已更新：行情、热点和活动预告可查看',d.day
    FROM players p JOIN daily d ON d.world_id=p.world_id
    WHERE d.day=(now() AT TIME ZONE 'Asia/Shanghai')::date
      AND NOT EXISTS(SELECT FROM inbox i WHERE i.owner=p.id AND i.brief_day=d.day)
    LIMIT 1000 ON CONFLICT DO NOTHING;
    GET DIAGNOSTICS sent = ROW_COUNT;
    RETURN sent;
END $$;
INSERT INTO game_schema VALUES(8);
