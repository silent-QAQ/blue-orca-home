-- Callers hold the community lock and the resident row. The caller resolves the
-- venue from server coordinates; no venue, item or freshness comes from JSON.
CREATE FUNCTION frontier_guild_stock(who text, receipt text, act text, lot text,
    goal_id bigint, venue text) RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE group_id bigint; grade text; total bigint; goods jsonb; batch_row inventory_batches%ROWTYPE;
    crop_id smallint; delta_units integer; token uuid;
BEGIN
    SELECT m.guild,m.role,g.funds INTO group_id,grade,total
    FROM membership m JOIN guilds g ON m.guild=g.id
    WHERE m.player=who AND m.role<>'pending';
    IF NOT FOUND THEN RAISE EXCEPTION 'membership'; END IF;
    IF act='withdraw' AND grade IN ('owner','officer') THEN
        DELETE FROM stock WHERE guild=group_id AND batch=lot::uuid
            AND item->>'venue_id'=venue AND (item->>'expires_at')::timestamptz>clock_timestamp()
            RETURNING item INTO goods;
        IF NOT FOUND OR (SELECT count(*) FROM inventory_batches WHERE owner=who
            AND (expires_at IS NULL OR expires_at>clock_timestamp()))>=frontier_inventory_limit(who)
        THEN RAISE EXCEPTION 'warehouse'; END IF;
        SELECT * INTO batch_row FROM jsonb_populate_record(NULL::inventory_batches,goods);
        batch_row.id:=goods->>'inventory_id';
        batch_row.owner:=who;
        INSERT INTO inventory_batches SELECT (batch_row).*;
        delta_units:=batch_row.quantity;
    ELSIF act IN ('deposit','contribute') THEN
        DELETE FROM inventory_batches WHERE id=lot AND owner=who AND expires_at>clock_timestamp()
            AND item LIKE 'crop:%' RETURNING * INTO batch_row;
        IF NOT FOUND THEN RAISE EXCEPTION 'crop'; END IF;
        crop_id:=split_part(batch_row.item,':',2)::smallint;
        token:=gen_random_uuid();
        goods:=(to_jsonb(batch_row)-'owner')||jsonb_build_object('venue_id',venue,'batch',token,
            'id',token,'inventory_id',batch_row.id,
            'crop',crop_id,'expires',ceil(extract(epoch FROM batch_row.expires_at))::bigint);
        IF act='deposit' THEN
            INSERT INTO stock VALUES(token,group_id,goods);
        ELSE
            UPDATE goals SET done=done+batch_row.quantity WHERE guild=group_id AND id=goal_id
                AND crop=crop_id AND done+batch_row.quantity<=needed;
            IF NOT FOUND THEN RAISE EXCEPTION 'goal'; END IF;
            INSERT INTO merit(player,source,points) VALUES(who,'goal:'||lot,batch_row.quantity);
            INSERT INTO town_events(world_id,actor,kind) SELECT world_id,who,act FROM players WHERE id=who;
        END IF;
        delta_units:=-batch_row.quantity;
    ELSE RAISE EXCEPTION 'role'; END IF;
    INSERT INTO material_log(owner,operation,batch,item,delta)
        VALUES(who,receipt,batch_row.id,batch_row.item,delta_units);
    INSERT INTO journal(guild,actor,op,delta,balance,item)
        VALUES(group_id,who,act,0,total,goods);
    RETURN jsonb_build_object('ok',true,'item',goods,'id',goal_id);
END $$;

CREATE FUNCTION frontier_reputation() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE who text; event_name text;
BEGIN
    IF TG_TABLE_NAME='frontier_market_orders' THEN
        who:=NEW.seller; event_name:='完成交易';
    ELSE
        who:=NEW.worker; event_name:='完成代工';
    END IF;
    INSERT INTO merit(player,source,points) VALUES(who,TG_TABLE_NAME||':'||NEW.id,1)
        ON CONFLICT DO NOTHING;
    IF FOUND THEN
        INSERT INTO town_events(world_id,actor,kind) VALUES(NEW.world_id,who,event_name);
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER frontier_trade_merit AFTER UPDATE OF status ON frontier_market_orders
    FOR EACH ROW WHEN (OLD.status='active' AND NEW.status='sold') EXECUTE FUNCTION frontier_reputation();
CREATE TRIGGER frontier_commission_merit AFTER UPDATE OF status ON frontier_commissions
    FOR EACH ROW WHEN (OLD.status='running' AND NEW.status='done') EXECUTE FUNCTION frontier_reputation();

CREATE OR REPLACE FUNCTION town_tick() RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE ts bigint; today date; changed boolean;
BEGIN
    IF NOT pg_try_advisory_xact_lock(63690124) THEN RETURN false; END IF;
    ts:=floor(extract(epoch FROM clock_timestamp()));
    today:=(now() AT TIME ZONE 'Asia/Shanghai')::date;
    WITH due AS (UPDATE meetings SET reminded=true WHERE NOT reminded AND response='accepted' AND starts<=ts RETURNING *)
    INSERT INTO inbox(owner,actor,message) SELECT guest,host,'活动开始：'||title FROM due
        UNION ALL SELECT host,guest,'活动开始：'||title FROM due;
    changed:=FOUND;
    WITH lost AS (DELETE FROM stock WHERE (item->>'expires_at')::timestamptz<=now() RETURNING *)
    INSERT INTO journal(guild,op,delta,balance,item) SELECT guild,'expired',0,funds,item FROM lost JOIN guilds ON guild=id;
    changed:=changed OR FOUND;
    UPDATE proposals p SET outcome=CASE WHEN (SELECT sum(CASE WHEN yes THEN 1 ELSE -1 END) FROM votes WHERE proposal=p.id)>0
        THEN CASE WHEN setting='notice' THEN 'passed' ELSE 'pending' END ELSE 'failed' END
        WHERE outcome='open' AND deadline<=ts;
    changed:=changed OR FOUND;
    INSERT INTO daily SELECT w.id,today,jsonb_build_object(
        'price_day',today-1,
        'prices',(SELECT jsonb_agg(t) FROM (SELECT item,price,group_size,doubled FROM frontier_market_prices
            WHERE world_id=w.id AND day=today-1 ORDER BY item)t),
        'hot',(SELECT jsonb_agg(t) FROM (SELECT kind,count(*) AS n FROM town_events
            WHERE world_id=w.id AND kind NOT IN ('invite','request_mentor')
            AND at>=(today-1)::timestamp AT TIME ZONE 'Asia/Shanghai' AND at<today::timestamp AT TIME ZONE 'Asia/Shanghai'
            GROUP BY kind ORDER BY n DESC,kind LIMIT 5)t),
        'upcoming',(SELECT count(*) FROM meetings m JOIN players p ON p.id=m.host
            WHERE p.world_id=w.id AND m.starts BETWEEN ts AND ts+86400 AND response='accepted'))
    FROM worlds w WHERE NOT EXISTS(SELECT FROM daily WHERE world_id=w.id AND day=today) ON CONFLICT DO NOTHING;
    RETURN changed OR FOUND;
END $$;
INSERT INTO game_schema VALUES(51);
