CREATE TABLE IF NOT EXISTS game_schema(version integer PRIMARY KEY);
CREATE TABLE worlds (
 id text PRIMARY KEY CHECK(id ~ '^[a-z0-9_-]{1,48}$'), name text NOT NULL, seed bigint NOT NULL,
 open_for_registration boolean NOT NULL DEFAULT false, next_plot integer NOT NULL DEFAULT 0 CHECK(next_plot BETWEEN 0 AND 250000)
);
INSERT INTO worlds VALUES ('bay','蓝鲸湾',42,true,0);
CREATE TABLE players (
 id text PRIMARY KEY, display_name text NOT NULL, world_id text NOT NULL REFERENCES worlds(id),
 ox int NOT NULL, oy int NOT NULL, x int NOT NULL CHECK(x BETWEEN 0 AND 9999), y int NOT NULL CHECK(y BETWEEN 0 AND 9999),
 last_move bigint NOT NULL DEFAULT 0, last_seen timestamptz NOT NULL DEFAULT now(),
 balance bigint NOT NULL DEFAULT 0 CHECK(balance>=0), farm jsonb NOT NULL DEFAULT '{}',
 bio text NOT NULL DEFAULT '', UNIQUE(world_id,ox,oy)
);
CREATE INDEX players_location ON players(world_id,x,y);
CREATE TABLE receipts(player text REFERENCES players, key text NOT NULL, request jsonb NOT NULL, result jsonb NOT NULL, PRIMARY KEY(player,key));
CREATE TABLE ledger (
 id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, player text NOT NULL REFERENCES players, key text NOT NULL,
 delta bigint NOT NULL, balance bigint NOT NULL CHECK(balance>=0), reason text NOT NULL, at timestamptz NOT NULL DEFAULT now(), UNIQUE(player,key)
);
CREATE FUNCTION protect_ledger() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'ledger is append only'; END $$;
CREATE TRIGGER immutable BEFORE DELETE OR UPDATE OR TRUNCATE ON ledger FOR EACH STATEMENT EXECUTE FUNCTION protect_ledger();
CREATE INDEX ledger_history ON ledger(player,id DESC);
CREATE TABLE prices(id smallint PRIMARY KEY CHECK(id BETWEEN 0 AND 14), seed int NOT NULL CHECK(seed BETWEEN 1 AND 100000), seconds int NOT NULL CHECK(seconds BETWEEN 1 AND 604800), price int NOT NULL CHECK(price BETWEEN 1 AND 1000000), shelf int NOT NULL CHECK(shelf BETWEEN 1 AND 2592000), wet boolean NOT NULL);
INSERT INTO prices VALUES (0,6,120,15,7200,true),(1,2,30,5,3600,false),(2,4,90,10,5400,false),(3,5,150,13,14400,false),(4,3,60,8,7200,false),(5,7,180,17,5400,false),(6,8,210,21,4800,false),(7,9,240,23,4200,false),(8,10,300,26,9600,false),(9,11,360,30,18000,false),(10,12,420,33,43200,false),(11,14,480,38,21600,false),(12,16,600,45,7200,false),(13,18,720,52,3600,false),(14,20,900,60,28800,true);
CREATE TABLE economy(singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton), starter int NOT NULL CHECK(starter>=0), dry int NOT NULL CHECK(dry>=0), wet int NOT NULL CHECK(wet>=0), daily_cap int NOT NULL CHECK(daily_cap>0));
INSERT INTO economy VALUES(true,180,18,28,5000);
CREATE TABLE designs(player text REFERENCES players, layer smallint CHECK(layer BETWEEN -1 AND 3), revision int NOT NULL, cells jsonb NOT NULL, PRIMARY KEY(player,layer,revision));
CREATE TABLE posts(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, sender text NOT NULL REFERENCES players, channel text NOT NULL CHECK(channel IN ('hall','dm','help','board')), target text REFERENCES players, body text NOT NULL CHECK(length(body) BETWEEN 1 AND 1200), created_at timestamptz DEFAULT now(), seen boolean NOT NULL DEFAULT false, closed boolean NOT NULL DEFAULT false);
CREATE INDEX posts_history ON posts(channel,id DESC);
CREATE INDEX posts_inbox ON posts(target,channel,id DESC);
CREATE TABLE relations(player text REFERENCES players, other text REFERENCES players, status text NOT NULL CHECK(status IN ('requested','friend','blocked')), PRIMARY KEY(player,other), CHECK(player<>other));
CREATE TABLE reports(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, player text NOT NULL REFERENCES players, post bigint NOT NULL REFERENCES posts, UNIQUE(player,post));
INSERT INTO game_schema VALUES(1);
