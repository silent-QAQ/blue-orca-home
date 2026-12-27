CREATE OR REPLACE FUNCTION town_daily_brief() RETURNS integer LANGUAGE plpgsql AS $$
DECLARE sent integer;
BEGIN
    INSERT INTO inbox(owner,actor,message)
    SELECT p.id,p.id,'小镇日报 '||d.day::text||' 已更新：行情、热点和活动预告可查看'
    FROM players p
    JOIN daily d ON d.world_id=p.world_id
    WHERE d.day=(now() AT TIME ZONE 'Asia/Shanghai')::date
      AND NOT EXISTS (
        SELECT FROM inbox i
        WHERE i.owner=p.id AND i.actor=p.id
          AND i.message='小镇日报 '||d.day::text||' 已更新：行情、热点和活动预告可查看'
      );
    GET DIAGNOSTICS sent = ROW_COUNT;
    RETURN sent;
END $$;

INSERT INTO game_schema VALUES(7);
