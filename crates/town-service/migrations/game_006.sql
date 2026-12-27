ALTER TABLE players ADD COLUMN suspended boolean NOT NULL DEFAULT false,
 ADD COLUMN inside text REFERENCES players, ADD COLUMN floor_no int NOT NULL DEFAULT 0 CHECK(floor_no BETWEEN -1 AND 2),
 ADD COLUMN ix int NOT NULL DEFAULT 16 CHECK(ix BETWEEN 0 AND 31),
 ADD COLUMN iy int NOT NULL DEFAULT 16 CHECK(iy BETWEEN 0 AND 31),
 ADD COLUMN visits text NOT NULL DEFAULT 'private' CHECK(visits IN ('private','friends','public'));
ALTER TABLE economy ADD COLUMN graduation int NOT NULL DEFAULT 30 CHECK(graduation BETWEEN 0 AND 1000000);
CREATE TABLE admins(player text PRIMARY KEY REFERENCES players);
CREATE TABLE guilds(id bigserial PRIMARY KEY,world_id text REFERENCES worlds,name text NOT NULL CHECK(length(name) BETWEEN 1 AND 32),
 funds bigint NOT NULL DEFAULT 0 CHECK(funds>=0), UNIQUE(world_id,name));
CREATE TABLE membership(player text PRIMARY KEY REFERENCES players,guild bigint REFERENCES guilds NOT NULL,
 role text NOT NULL CHECK(role IN ('pending','member','officer','owner')));
CREATE INDEX roster ON membership(guild);
CREATE TABLE stock(batch uuid PRIMARY KEY,guild bigint REFERENCES guilds NOT NULL,item jsonb NOT NULL);
CREATE TABLE goals(id bigserial PRIMARY KEY,guild bigint REFERENCES guilds,crop smallint REFERENCES prices,
 needed int NOT NULL CHECK(needed BETWEEN 1 AND 1000),done int NOT NULL DEFAULT 0 CHECK(done BETWEEN 0 AND needed));
CREATE TABLE journal(id bigserial PRIMARY KEY,guild bigint REFERENCES guilds,actor text REFERENCES players,op text,
 delta bigint,balance bigint,item jsonb,beneficiary text REFERENCES players,at timestamptz DEFAULT now());
CREATE TRIGGER fixed_journal BEFORE UPDATE OR DELETE OR TRUNCATE ON journal FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
CREATE TABLE meetings(id bigserial PRIMARY KEY,host text REFERENCES players,guest text REFERENCES players,
 title text NOT NULL CHECK(length(title) BETWEEN 1 AND 100),starts bigint NOT NULL,
 response text DEFAULT 'pending',reminded boolean DEFAULT false,CHECK(host<>guest));
CREATE INDEX reminder_due ON meetings(starts) WHERE NOT reminded AND response='accepted';
CREATE TABLE forum(id bigserial PRIMARY KEY,author text REFERENCES players,category text NOT NULL CHECK(category IN ('交流','攻略','交易','活动')),
 body text NOT NULL CHECK(length(body) BETWEEN 1 AND 1200),parent bigint REFERENCES forum,hidden boolean DEFAULT false,at timestamptz DEFAULT now());
CREATE TABLE marks(post bigint REFERENCES forum,player text REFERENCES players,kind text,PRIMARY KEY(post,player,kind));
CREATE TABLE flags(id bigserial PRIMARY KEY,post bigint REFERENCES forum,reporter text REFERENCES players,resolved boolean DEFAULT false,UNIQUE(post,reporter));
ALTER TABLE reports ADD COLUMN resolved boolean DEFAULT false;
ALTER TABLE posts ADD COLUMN hidden boolean NOT NULL DEFAULT false;
CREATE TABLE merit(id bigserial PRIMARY KEY,player text REFERENCES players,source text NOT NULL,points int NOT NULL,at timestamptz DEFAULT now(),UNIQUE(player,source));
CREATE TRIGGER fixed_merit BEFORE UPDATE OR DELETE OR TRUNCATE ON merit FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
CREATE TABLE ratings(post bigint PRIMARY KEY REFERENCES posts,stars int NOT NULL CHECK(stars BETWEEN 1 AND 5));
CREATE TABLE lessons(id bigserial PRIMARY KEY,student text REFERENCES players,mentor text REFERENCES players,
 state text DEFAULT 'pending',harvested boolean DEFAULT false,sold boolean DEFAULT false,CHECK(student<>mentor));
CREATE UNIQUE INDEX one_lesson ON lessons(student) WHERE state<>'ended';
CREATE TABLE proposals(id bigserial PRIMARY KEY,world_id text REFERENCES worlds,author text REFERENCES players,body text NOT NULL CHECK(length(body) BETWEEN 1 AND 1200),
 setting text NOT NULL,val int NOT NULL,deadline bigint NOT NULL,outcome text DEFAULT 'open');
CREATE TABLE votes(proposal bigint REFERENCES proposals,voter text REFERENCES players,yes boolean NOT NULL,PRIMARY KEY(proposal,voter));
CREATE TABLE debates(id bigserial PRIMARY KEY,proposal bigint REFERENCES proposals,author text REFERENCES players,body text NOT NULL CHECK(length(body) BETWEEN 1 AND 1200));
CREATE TABLE furniture(owner text REFERENCES players,layer int CHECK(layer BETWEEN -1 AND 2),x int CHECK(x BETWEEN 0 AND 31),y int CHECK(y BETWEEN 0 AND 31),
 kind text NOT NULL CHECK(kind IN ('床','桌','椅','柜','盆栽')),PRIMARY KEY(owner,layer,x,y),CHECK(x<>16 OR y<>16));
CREATE TABLE audit(id bigserial PRIMARY KEY,actor text REFERENCES admins,command jsonb NOT NULL,at timestamptz DEFAULT now());
CREATE TRIGGER fixed_audit BEFORE UPDATE OR DELETE OR TRUNCATE ON audit FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
CREATE TABLE daily(world_id text REFERENCES worlds,day date,summary jsonb NOT NULL,PRIMARY KEY(world_id,day));
CREATE TABLE town_events(id bigserial PRIMARY KEY,world_id text REFERENCES worlds,actor text REFERENCES players,kind text NOT NULL,at timestamptz DEFAULT now());
CREATE INDEX town_history ON town_events(world_id,at);
CREATE TRIGGER fixed_events BEFORE UPDATE OR DELETE OR TRUNCATE ON town_events FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
CREATE FUNCTION town_event() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF TG_TABLE_NAME='listings' THEN
   IF NEW.state='sold' THEN
     INSERT INTO merit(player,source,points) VALUES(NEW.seller,'trade:'||(NEW.batch->>'id'),1) ON CONFLICT DO NOTHING;
     INSERT INTO town_events(world_id,actor,kind) VALUES(NEW.world_id,NEW.seller,'完成交易');
   END IF;
 ELSIF TG_TABLE_NAME='posts' THEN
   IF NEW.settled AND NOT OLD.settled THEN
     INSERT INTO town_events(world_id,actor,kind) SELECT world_id,id,'完成悬赏' FROM players WHERE id=NEW.worker;
   END IF;
 ELSIF TG_TABLE_NAME='delegated_harvest' THEN
   INSERT INTO merit(player,source,points) SELECT helper,'collect:'||to_jsonb(NEW)::text,1 FROM assignments WHERE id=NEW.assignment ON CONFLICT DO NOTHING;
 ELSE
   IF NEW.state='approved' AND OLD.state='submitted' THEN
     INSERT INTO merit(player,source,points) VALUES(NEW.helper,'design:'||NEW.id,1) ON CONFLICT DO NOTHING;
   END IF;
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER trade_event AFTER UPDATE OF state ON listings FOR EACH ROW EXECUTE FUNCTION town_event();
CREATE TRIGGER help_event AFTER UPDATE OF settled ON posts FOR EACH ROW EXECUTE FUNCTION town_event();
CREATE TRIGGER harvest_event AFTER INSERT ON delegated_harvest FOR EACH ROW EXECUTE FUNCTION town_event();
CREATE TRIGGER design_event AFTER UPDATE OF state ON assignments FOR EACH ROW EXECUTE FUNCTION town_event();

CREATE FUNCTION allowed_visit(visitor text,home_id text) RETURNS boolean LANGUAGE sql STABLE AS $$
 SELECT EXISTS(SELECT FROM players h JOIN players v USING(world_id)
 WHERE h.id=home_id AND v.id=visitor AND (h.id=v.id OR (NOT h.suspended AND
 (h.visits='public' OR (h.visits='friends' AND (SELECT count(*) FROM relations WHERE player IN (visitor,home_id) AND other IN (visitor,home_id) AND status='friend')=2))
 AND NOT EXISTS(SELECT FROM relations WHERE player IN (visitor,home_id) AND other IN (visitor,home_id) AND status='blocked'))))
$$;
CREATE FUNCTION evict_guest() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 UPDATE players SET inside=NULL WHERE (id=OLD.player AND inside=OLD.other) OR (id=OLD.other AND inside=OLD.player);
 RETURN OLD;
END $$;
CREATE TRIGGER visit_end AFTER DELETE ON relations FOR EACH ROW EXECUTE FUNCTION evict_guest();
CREATE FUNCTION town_action(me text,receipt text,a jsonb,ts bigint) RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE
 act text:=a->>'op'; target_id bigint:=(a->>'id')::bigint; peer text:=a->>'other';
 item_id uuid:=(a->>'batch')::uuid; goods jsonb:=a->'item'; amount int:=(a->>'amount')::int;
 body_text text:=btrim(a->>'text'); accepted boolean:=(a->>'accept')::boolean;
 who players%ROWTYPE; my_group bigint; grade text; partner text; net bigint:=0; total bigint;
 prop proposals%ROWTYPE; param text:=a->>'setting'; num int:=(a->>'value')::int;
 start_at bigint:=(a->>'starts')::bigint; duration int:=(a->>'seconds')::int;
 xx int:=(a->>'x')::int; yy int:=(a->>'y')::int; level_no int:=(a->>'layer')::int;
 ms bigint:=floor(extract(epoch from clock_timestamp())*1000);
BEGIN
 SELECT * INTO STRICT who FROM players WHERE id=me;
 IF peer IS NOT NULL AND NOT EXISTS(SELECT FROM players WHERE id=peer AND world_id=who.world_id) THEN RAISE EXCEPTION 'peer'; END IF;
 IF act IN ('invite','request_mentor') AND (SELECT count(*) FROM relations WHERE player IN (me,peer) AND other IN (me,peer) AND status='friend')<>2 THEN RAISE EXCEPTION 'friend'; END IF;
 IF act IN ('review','configure','suspend','moderate','resolve','world') THEN
   IF NOT EXISTS(SELECT FROM admins WHERE player=me) THEN RAISE EXCEPTION 'admin'; END IF;
   INSERT INTO audit(actor,command) VALUES(me,a);
 END IF;
 IF act IN ('publish','comment','invite','propose','discuss','request_mentor') AND
 (SELECT count(*) FROM town_events WHERE actor=me AND at>now()-interval '1 minute')>=30 THEN RAISE EXCEPTION 'rate'; END IF;
 SELECT guild,role INTO my_group,grade FROM membership WHERE player=me;
 CASE
 WHEN act='found' THEN
   INSERT INTO guilds(world_id,name) VALUES(who.world_id,btrim(a->>'name')) RETURNING id INTO target_id;
   INSERT INTO membership VALUES(me,target_id,'owner');
 WHEN act='apply' THEN
   INSERT INTO membership SELECT me,id,'pending' FROM guilds WHERE id=target_id AND world_id=who.world_id;
   IF NOT FOUND THEN RAISE EXCEPTION 'guild'; END IF;
 WHEN act='leave' THEN
   DELETE FROM membership WHERE player=me AND role<>'owner';
   IF NOT FOUND THEN RAISE EXCEPTION 'owner'; END IF;
 WHEN act='admit' AND grade IN ('owner','officer') THEN
   IF accepted THEN UPDATE membership SET role='member' WHERE player=peer AND role='pending' AND guild=my_group;
   ELSE DELETE FROM membership WHERE player=peer AND role='pending' AND guild=my_group; END IF;
   IF NOT FOUND THEN RAISE EXCEPTION 'request'; END IF;
 WHEN act='officer' AND grade='owner' THEN
   UPDATE membership SET role=CASE WHEN (a->>'enable')::boolean THEN 'officer' ELSE 'member' END
   WHERE player=peer AND guild=my_group AND role IN ('member','officer');
   IF NOT FOUND THEN RAISE EXCEPTION 'member'; END IF;
 WHEN act='goal' AND grade IN ('owner','officer') THEN
   INSERT INTO goals(guild,crop,needed) VALUES(my_group,(a->>'crop')::smallint,(a->>'count')::int) RETURNING id INTO target_id;
 WHEN act IN ('deposit','withdraw','fund','payout','contribute') AND grade IN ('member','officer','owner') THEN
   CASE act
   WHEN 'deposit' THEN INSERT INTO stock VALUES(item_id,my_group,goods);
   WHEN 'withdraw' THEN
     DELETE FROM stock WHERE batch=item_id AND guild=my_group AND grade IN ('officer','owner') AND (item->>'expires')::bigint>ts RETURNING item INTO goods;
     IF NOT FOUND THEN RAISE EXCEPTION 'stock'; END IF;
   WHEN 'contribute' THEN
     UPDATE goals SET done=done+1 WHERE id=target_id AND guild=my_group AND crop=(goods->>'crop')::int AND done<needed;
     IF NOT FOUND THEN RAISE EXCEPTION 'goal'; END IF;
     INSERT INTO merit(player,source,points) VALUES(me,'goal:'||item_id,1);
   ELSE
     IF amount<=0 OR amount>1000000000 THEN RAISE EXCEPTION 'amount'; END IF;
     IF act='payout' THEN
       IF grade<>'owner' OR NOT EXISTS(SELECT FROM membership WHERE player=peer AND guild=my_group AND role<>'pending') THEN RAISE EXCEPTION 'payment'; END IF;
       net:=-amount;
     ELSE peer:=me; net:=amount; END IF;
     UPDATE players SET balance=balance-net WHERE id=peer AND balance>=net RETURNING balance INTO total;
     IF NOT FOUND THEN RAISE EXCEPTION 'wallet'; END IF;
     INSERT INTO ledger(player,key,delta,balance,reason) VALUES(peer,'guild:'||me||':'||receipt,-net,total,'合作社资金');
   END CASE;
   UPDATE guilds SET funds=funds+net WHERE id=my_group AND funds+net>=0 RETURNING funds INTO total;
   IF NOT FOUND THEN RAISE EXCEPTION 'funds'; END IF;
   INSERT INTO journal(guild,actor,op,delta,balance,item,beneficiary) VALUES(my_group,me,act,net,total,goods,peer);
 WHEN act='invite' AND start_at BETWEEN ts+60 AND ts+31536000 THEN
   INSERT INTO meetings(host,guest,title,starts) VALUES(me,peer,btrim(a->>'title'),start_at) RETURNING id INTO target_id;
   INSERT INTO inbox(owner,actor,message) VALUES(peer,me,'邀请你参加：'||(a->>'title'));
 WHEN act='respond' THEN
   UPDATE meetings SET response=CASE WHEN accepted THEN 'accepted' ELSE 'declined' END WHERE guest=me AND id=target_id AND starts>ts AND response='pending' RETURNING host INTO partner;
   IF NOT FOUND THEN RAISE EXCEPTION 'invite'; END IF;
   INSERT INTO inbox(owner,actor,message) VALUES(partner,me,CASE WHEN accepted THEN '接受了邀约' ELSE '拒绝了邀约' END);
 WHEN act='publish' THEN
   INSERT INTO forum(author,category,body) VALUES(me,a->>'category',body_text) RETURNING id INTO target_id;
 WHEN act IN ('comment','flag','like','bookmark') THEN
   IF NOT EXISTS(SELECT FROM forum f JOIN players p ON p.id=f.author WHERE f.id=target_id AND NOT f.hidden AND p.world_id=who.world_id AND (f.parent IS NULL OR act='flag')) THEN RAISE EXCEPTION 'post'; END IF;
   IF act='comment' THEN
     INSERT INTO forum(author,category,body,parent) SELECT me,category,body_text,id FROM forum WHERE id=target_id RETURNING id INTO target_id;
   ELSIF act='flag' THEN INSERT INTO flags(post,reporter) VALUES(target_id,me);
   ELSE
     DELETE FROM marks WHERE post=target_id AND player=me AND kind=act;
     IF NOT FOUND THEN INSERT INTO marks VALUES(target_id,me,act); END IF;
   END IF;
 WHEN act='rate' THEN
   SELECT worker INTO partner FROM posts WHERE id=target_id AND sender=me AND settled;
   IF NOT FOUND THEN RAISE EXCEPTION 'rating'; END IF;
   INSERT INTO ratings VALUES(target_id,(a->>'stars')::int);
   INSERT INTO merit(player,source,points) VALUES(partner,'rating:'||target_id,(a->>'stars')::int);
 WHEN act='request_mentor' THEN
   INSERT INTO lessons(student,mentor) VALUES(me,peer) RETURNING id INTO target_id;
   INSERT INTO inbox(owner,actor,message) VALUES(peer,me,'申请成为你的学徒');
 WHEN act='teach' THEN
   UPDATE lessons SET state=CASE WHEN accepted THEN 'active' ELSE 'ended' END WHERE id=target_id AND mentor=me AND state='pending';
   IF NOT FOUND THEN RAISE EXCEPTION 'mentor'; END IF;
 WHEN act='dismiss' THEN
   UPDATE lessons SET state='ended' WHERE id=target_id AND me IN (student,mentor) AND state IN ('pending','active');
   IF NOT FOUND THEN RAISE EXCEPTION 'lesson'; END IF;
 WHEN act='graduate' THEN
   UPDATE lessons SET state='graduated' WHERE id=target_id AND student=me AND state='active' AND harvested AND sold RETURNING mentor INTO partner;
   IF NOT FOUND THEN RAISE EXCEPTION 'tasks'; END IF;
   SELECT graduation INTO amount FROM economy;
   WITH paid AS (UPDATE players SET balance=balance+amount WHERE id IN (me,partner) RETURNING id,balance)
   INSERT INTO ledger(player,key,delta,balance,reason) SELECT id,'graduate:'||target_id,amount,balance,'毕业奖励' FROM paid;
   INSERT INTO merit(player,source,points) VALUES(partner,'mentor:'||target_id,3);
 WHEN act='propose' AND duration BETWEEN 60 AND 604800 AND param IN ('notice','open','market_fee_bp','dry','wet','starter','daily_cap','graduation') THEN
   INSERT INTO proposals(world_id,author,body,setting,val,deadline) VALUES(who.world_id,me,body_text,param,num,ts+duration) RETURNING id INTO target_id;
 WHEN act IN ('vote','discuss') THEN
   IF NOT EXISTS(SELECT FROM proposals WHERE id=target_id AND world_id=who.world_id AND deadline>ts AND outcome='open') THEN RAISE EXCEPTION 'closed'; END IF;
   IF act='vote' THEN INSERT INTO votes VALUES(target_id,me,(a->>'yes')::boolean);
   ELSE INSERT INTO debates(proposal,author,body) VALUES(target_id,me,body_text); END IF;
 WHEN act IN ('review','configure') THEN
   IF act='review' THEN
     UPDATE proposals SET outcome=CASE WHEN accepted THEN 'executed' ELSE 'rejected' END WHERE id=target_id AND outcome='pending' RETURNING * INTO prop;
     IF NOT FOUND THEN RAISE EXCEPTION 'review'; END IF;
     param:=prop.setting; num:=prop.val;
   END IF;
   IF act='configure' OR accepted THEN
     IF param='open' AND act='review' THEN UPDATE worlds SET open_for_registration=(num=1) WHERE id=prop.world_id;
     ELSIF param IN ('market_fee_bp','dry','wet','starter','daily_cap','graduation') THEN
       EXECUTE format('UPDATE economy SET %I=$1',param) USING num;
     ELSE RAISE EXCEPTION 'setting'; END IF;
   END IF;
 WHEN act='suspend' AND NOT EXISTS(SELECT FROM admins WHERE player=peer) THEN
   UPDATE players SET suspended=(a->>'enable')::boolean WHERE id=peer;
   UPDATE players SET inside=NULL WHERE inside=peer OR id=peer;
 WHEN act='world' AND length(btrim(a->>'name')) BETWEEN 1 AND 48 THEN
   INSERT INTO worlds(id,name,seed,open_for_registration) VALUES(a->>'world',btrim(a->>'name'),hashtextextended(a->>'world',42),(a->>'enable')::boolean)
   ON CONFLICT(id) DO UPDATE SET name=excluded.name,open_for_registration=excluded.open_for_registration;
 WHEN act='moderate' THEN
   UPDATE flags SET resolved=true WHERE id=target_id AND NOT resolved RETURNING post INTO total;
   IF NOT FOUND THEN RAISE EXCEPTION 'flag'; END IF;
   UPDATE forum SET hidden=(a->>'hide')::boolean WHERE id=total;
 WHEN act='resolve' THEN
   UPDATE reports SET resolved=true WHERE id=target_id AND NOT resolved RETURNING post INTO total;
   IF NOT FOUND THEN RAISE EXCEPTION 'report'; END IF;
   UPDATE posts SET hidden=(a->>'hide')::boolean WHERE id=total AND (closed OR reward=0);
   IF NOT FOUND AND (a->>'hide')::boolean THEN RAISE EXCEPTION 'escrow'; END IF;
 WHEN act='visit_policy' THEN
   UPDATE players SET visits=a->>'policy' WHERE id=me;
   UPDATE players SET inside=NULL WHERE inside=me AND NOT allowed_visit(id,me);
 WHEN act='enter' AND who.inside IS NULL AND allowed_visit(me,peer) THEN
   IF NOT EXISTS(SELECT FROM players WHERE id=peer AND who.x BETWEEN ox AND ox+15 AND who.y BETWEEN oy AND oy+15) THEN RAISE EXCEPTION 'location'; END IF;
   UPDATE players SET inside=peer,ix=16,iy=16,floor_no=0 WHERE id=me;
 WHEN act='exit' THEN UPDATE players SET inside=NULL WHERE id=me;
 WHEN act IN ('walk','floor') AND allowed_visit(me,who.inside) AND ms-who.last_move>=667 THEN
   IF act='walk' THEN
     xx:=(a->>'dx')::int; yy:=(a->>'dy')::int;
     IF abs(xx)+abs(yy)<>1 THEN RAISE EXCEPTION 'step'; END IF;
     xx:=who.ix+xx; yy:=who.iy+yy; level_no:=who.floor_no;
   ELSE xx:=16; yy:=16; END IF;
   IF EXISTS(SELECT FROM furniture WHERE owner=who.inside AND layer=level_no AND x=xx AND y=yy) THEN RAISE EXCEPTION 'blocked'; END IF;
   UPDATE players SET ix=xx,iy=yy,floor_no=level_no,last_move=ms WHERE id=me;
 WHEN act='furnish' THEN
   IF a->>'kind'='' THEN DELETE FROM furniture WHERE owner=me AND layer=level_no AND x=xx AND y=yy;
   ELSE
     IF EXISTS(SELECT FROM players WHERE inside=me AND floor_no=level_no AND ix=xx AND iy=yy) THEN RAISE EXCEPTION 'occupied'; END IF;
     INSERT INTO furniture VALUES(me,level_no,xx,yy,a->>'kind') ON CONFLICT(owner,layer,x,y) DO UPDATE SET kind=excluded.kind;
   END IF;
 ELSE RAISE EXCEPTION 'unavailable';
 END CASE;
 IF act IN ('publish','comment','found','propose','contribute','graduate','invite','request_mentor','discuss') THEN
   INSERT INTO town_events(world_id,actor,kind) VALUES(who.world_id,me,act);
 END IF;
 RETURN jsonb_build_object('ok',true,'id',target_id,'item',goods);
END $$;

CREATE FUNCTION town_tick() RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE ts bigint; today date; changed boolean;
BEGIN
 IF NOT pg_try_advisory_xact_lock(63690124) THEN RETURN false; END IF;
 ts:=floor(extract(epoch from clock_timestamp())); today:=(now() AT TIME ZONE 'Asia/Shanghai')::date;
 WITH due AS (UPDATE meetings SET reminded=true WHERE NOT reminded AND response='accepted' AND starts<=ts RETURNING *)
 INSERT INTO inbox(owner,actor,message) SELECT guest,host,'活动开始：'||title FROM due UNION ALL SELECT host,guest,'活动开始：'||title FROM due;
 changed:=FOUND;
 WITH lost AS (DELETE FROM stock WHERE (item->>'expires')::bigint<=ts RETURNING *)
 INSERT INTO journal(guild,op,delta,balance,item) SELECT guild,'expired',0,funds,item FROM lost JOIN guilds ON guild=id;
 UPDATE proposals p SET outcome=CASE WHEN (SELECT sum(CASE WHEN yes THEN 1 ELSE -1 END) FROM votes WHERE proposal=p.id)>0
 THEN CASE WHEN setting='notice' THEN 'passed' ELSE 'pending' END ELSE 'failed' END WHERE outcome='open' AND deadline<=ts;
 changed:=changed OR FOUND;
 UPDATE players SET farm=jsonb_set(farm,'{bag}',coalesce((SELECT jsonb_agg(b) FROM jsonb_array_elements(farm->'bag') b WHERE (b->>'expires')::bigint>ts),'[]'))
 WHERE id IN (SELECT id FROM players WHERE EXISTS(SELECT FROM jsonb_array_elements(farm->'bag') b WHERE (b->>'expires')::bigint<=ts) LIMIT 100 FOR NO KEY UPDATE SKIP LOCKED);
 INSERT INTO daily SELECT w.id,today,jsonb_build_object(
 'prices',(SELECT jsonb_agg(price ORDER BY id) FROM prices),
 'hot',(SELECT jsonb_agg(t) FROM (SELECT kind,count(*) AS n FROM town_events WHERE world_id=w.id AND kind NOT IN ('invite','request_mentor')
 AND at>=(today-1)::timestamp AT TIME ZONE 'Asia/Shanghai' AND at<today::timestamp AT TIME ZONE 'Asia/Shanghai' GROUP BY kind ORDER BY n DESC LIMIT 5)t),
 'upcoming',(SELECT count(*) FROM meetings m JOIN players p ON p.id=m.host WHERE p.world_id=w.id AND m.starts BETWEEN ts AND ts+86400 AND response='accepted'))
 FROM worlds w WHERE NOT EXISTS(SELECT FROM daily WHERE world_id=w.id AND day=today) ON CONFLICT DO NOTHING;
 RETURN changed OR FOUND;
END $$;
INSERT INTO game_schema VALUES(6);
