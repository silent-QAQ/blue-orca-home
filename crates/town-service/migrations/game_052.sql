-- Private refresh hints, not copies of chat bodies or remote market data.
-- A per-resident transactional head prevents a slow commit from arriving
-- behind a cursor already observed by a reconnecting client.
CREATE TABLE frontier_event_heads (
    owner text PRIMARY KEY REFERENCES players ON DELETE CASCADE,
    cursor_id bigint NOT NULL
);
CREATE TABLE frontier_events (
    owner text NOT NULL REFERENCES players ON DELETE CASCADE,
    cursor_id bigint NOT NULL,
    kind text NOT NULL,
    subject text NOT NULL,
    at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(owner,cursor_id)
);

CREATE FUNCTION frontier_emit(who text, topic text, ref text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE n bigint;
BEGIN
    INSERT INTO frontier_event_heads(owner,cursor_id) VALUES(who,1)
        ON CONFLICT(owner) DO UPDATE SET cursor_id=frontier_event_heads.cursor_id+1
        RETURNING cursor_id INTO n;
    INSERT INTO frontier_events(owner,cursor_id,kind,subject) VALUES(who,n,topic,ref);
    IF n>1024 THEN
        DELETE FROM frontier_events WHERE owner=who AND cursor_id=n-1024;
    END IF;
END $$;

CREATE FUNCTION frontier_capture_event() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    CASE TG_TABLE_NAME
        WHEN 'inbox' THEN PERFORM frontier_emit(NEW.owner,'inbox',NEW.id::text);
        WHEN 'ledger' THEN PERFORM frontier_emit(NEW.player,'ledger',NEW.id::text);
        WHEN 'posts' THEN PERFORM frontier_emit(NEW.target,'dm',NEW.id::text);
        WHEN 'frontier_market_orders' THEN
            PERFORM frontier_emit(coalesce(NEW.buyer,NEW.seller),'market_pickup',NEW.id);
            IF NEW.buyer IS NOT NULL THEN
                INSERT INTO inbox(owner,actor,message) VALUES
                  (NEW.seller,NEW.buyer,'交易已成交，鲸币已结算。'),
                  (NEW.buyer,NEW.seller,'交易已成交，请在原交易场所领取未过期的货物。');
            ELSE
                INSERT INTO inbox(owner,actor,message) VALUES
                  (NEW.seller,NEW.seller,'挂单已结束，请在原交易场所取回未过期的余货。');
            END IF;
        WHEN 'frontier_commissions' THEN
            PERFORM frontier_emit(NEW.owner,'commission',NEW.id);
            INSERT INTO inbox(owner,actor,message) VALUES
              (NEW.owner,coalesce(NEW.worker,NEW.owner),CASE WHEN NEW.status='done'
               THEN '代工已完成，请到原工作台领取成品。' ELSE '代工已退款，请到原工作台领取未过期的原料。' END);
        WHEN 'home_rentals' THEN
            PERFORM frontier_emit(NEW.tenant,'rental',NEW.id);
            INSERT INTO inbox(owner,actor,message) VALUES
              (NEW.tenant,NEW.owner,'租约已结束，租金已结算。'),
              (NEW.owner,NEW.tenant,'房客租约已结束，名额已释放。');
        WHEN 'home_projects' THEN
            INSERT INTO inbox(owner,actor,message) VALUES
              (NEW.owner,NEW.owner,'家园已升至 '||NEW.level||' 级，画布尺寸已更新。');
        WHEN 'frontier_processing_jobs','frontier_production_jobs' THEN
            INSERT INTO inbox(owner,actor,message) VALUES
              (NEW.owner,NEW.owner,CASE WHEN NEW.expires_at<=now()
               THEN '工单已完成，成品已过期。' ELSE '工单已完成，请到原工作台领取成品。' END);
    END CASE;
    RETURN NULL;
END $$;

CREATE TRIGGER frontier_inbox_event AFTER INSERT ON inbox
    FOR EACH ROW EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_ledger_event AFTER INSERT ON ledger
    FOR EACH ROW EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_dm_event AFTER INSERT ON posts
    FOR EACH ROW WHEN (NEW.channel='dm' AND NEW.target IS NOT NULL)
    EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_pickup_event AFTER UPDATE OF status ON frontier_market_orders
    FOR EACH ROW WHEN (OLD.status='active' AND NEW.status<>'active')
    EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_commission_event AFTER UPDATE OF status ON frontier_commissions
    FOR EACH ROW WHEN (OLD.status<>NEW.status AND NEW.status IN ('done','refunded'))
    EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_rental_event AFTER UPDATE OF closed_ms ON home_rentals
    FOR EACH ROW WHEN (OLD.closed_ms IS NULL AND NEW.closed_ms IS NOT NULL)
    EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_home_event AFTER UPDATE OF completed_ms ON home_projects
    FOR EACH ROW WHEN (OLD.completed_ms IS NULL AND NEW.completed_ms IS NOT NULL)
    EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_processing_event AFTER UPDATE OF settled ON frontier_processing_jobs
    FOR EACH ROW WHEN (NOT OLD.settled AND NEW.settled) EXECUTE FUNCTION frontier_capture_event();
CREATE TRIGGER frontier_production_event AFTER UPDATE OF settled ON frontier_production_jobs
    FOR EACH ROW WHEN (NOT OLD.settled AND NEW.settled) EXECUTE FUNCTION frontier_capture_event();
INSERT INTO game_schema VALUES(52);
