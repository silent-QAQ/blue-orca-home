"""Run against a disposable local PostgreSQL database only. Uses synthetic identities."""

import concurrent.futures as cf
import http.server as http
import json, os, socket, subprocess as sp, sys, threading, time, uuid
from urllib.parse import quote
from urllib.request import build_opener, ProxyHandler, Request
from urllib.error import HTTPError
from pathlib import Path

http.ThreadingHTTPServer.request_queue_size = 64


class Accounts(http.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        token = self.headers.get("Authorization", "").removeprefix("Bearer ")
        actor_kind, _, user = token.partition(":")
        if not user:
            user, actor_kind = actor_kind, "human"
        if user not in ["alice", "bob", "eve", "charlie", "pending"] or self.path != "/api/v1/me":
            self.send_error(401)
            return
        actor_kind = actor_kind if actor_kind in ("human", "agent") else "human"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(
            json.dumps(
                dict(
                    verified=user != "pending",
                    resident_id=user,
                    display_name=user,
                    actor_kind=actor_kind,
                    client_id=user + "-" + actor_kind + "-session",
                    active_agent_client_id=(user + "-agent-session" if actor_kind == "human" and
                                            (user == "alice" or "--autonomous-village" in sys.argv or "--contention" in sys.argv or "--return-trip" in sys.argv or "--soak" in sys.argv) else None),
                    expires_at=int(time.time()) + 900,
                    server_time=int(time.time()),
                )
            ).encode()
        )


def api(path, user="alice", data=None, status=200):
    r = Request(
        url + path,
        headers={"Content-Type": "application/json", "Authorization": "Bearer " + user},
        data=None if data is None else json.dumps(data).encode(),
    )
    try:
        with build_opener(ProxyHandler({})).open(r, timeout=10) as f:
            result = f.read()
            code = f.status
    except HTTPError as e:
        code = e.code
        result = e.read()
    if isinstance(status, tuple):
        assert code in status, (path, code, status, result[:200])
        return json.loads(result)
    assert code == status, (path, code, status, result[:200])
    return json.loads(result) if code == 200 and path.startswith("/api") else None


def do(kind, user="alice", expect=200, **kw):
    return api(
        "/api/v1/game/action", user, dict(type=kind, key=str(uuid.uuid4())) | kw, expect
    )


def state():
    return api("/api/v1/game/state")


def sql(query):
    return sp.check_output(
        ["psql", dsn, "-XAt", "-v", "ON_ERROR_STOP=1", "-c", query],
        text=True, env=dict(os.environ, PGCLIENTENCODING="UTF8")
    ).strip()


def start():
    global proc
    proc = sp.Popen([exe], env=env)
    for _ in range(100):
        if proc.poll() is not None:
            raise RuntimeError("server exited")
        try:
            api("/healthz")
            return
        except OSError:
            time.sleep(0.05)
    raise TimeoutError()


def stop():
    if proc is not None:
        proc.terminate()
        proc.wait(timeout=5)


def files(path, user, data=None, status=200, prefix="/api/v1/files/"):
    req = Request(url + prefix + path, data=data,
                  headers={"Authorization": "Bearer " + user, "Content-Type": "application/octet-stream"})
    try:
        response = build_opener(ProxyHandler({})).open(req, timeout=10)
    except HTTPError as e:
        response = e
    with response:
        assert response.status == status, (path, response.status, status)
        return response.read()


def frontier_test():
    env["GAME_RULESET"] = "frontier"
    start()
    base = "/api/v2/game/"
    join = base + "join"
    request = dict(key=str(uuid.uuid4()), world_id="bay", tower_id="tower_nw",
                   appearance_version="default")
    api(join, "pending", request, 401)
    api("/api/v1/worlds/bay/chunks/0/0", status=426)
    api("/api/v1/game/join", data={}, status=426)
    sql("INSERT INTO worlds(id,name,seed) VALUES ('closed','closed',1)")
    worlds = api("/api/v2/worlds")["worlds"]
    assert [w["id"] for w in worlds] == ["bay"]
    assert "seed" not in worlds[0] and len(worlds[0]["towers"]) == 5
    api(join, data=request | dict(world_id="closed"), status=409)
    api(join, data=request | dict(tower_id="missing"), status=400)
    assert sql("SELECT count(*) FROM players") == "0"
    with cf.ThreadPoolExecutor(max_workers=8) as pool:
        results = list(pool.map(lambda _: api(join, data=request), range(8)))
    assert all(r == results[0] for r in results) and results[0]["result"]["created"]
    assert api(base+"receipts/"+request["key"]) == results[0]
    api(base+"receipts/"+request["key"], "bob", status=404)
    api(join, data=request | dict(tower_id="tower_center"), status=409)
    retry = api(join, data=request | dict(tower_id="tower_se", key=str(uuid.uuid4())))
    assert not retry["result"]["created"] and retry["result"]["tower_id"] == "tower_nw"
    assert sql("SELECT count(*),sum(delta) FROM ledger") == "1|200"
    assert sql("SELECT count(*) FROM players WHERE ox IS NOT NULL OR oy IS NOT NULL") == "0"
    s = api(base+"state")
    assert s["location"] == dict(world_id="bay", x=-2500, y=-2500,
                                  tower_id="tower_nw", protected=True, market_venue_id="tower_nw")
    assert s["wallet"]["available_coins"] == 200 and s["home"] is None
    assert s["deeds"]["available"] == 8 and not any(s["cooldowns"].values())
    assert s["inventory"] == []
    task_view = api(base+"tasks")
    assert task_view["tasks"] == [] and task_view["next_wake_at"] is None
    assert task_view["revision"] == s["revision"]
    hall = "/api/v2/social?channel=hall"
    hall_post = dict(
        key=str(uuid.uuid4()),
        type="social.say",
        expected_version=s["revision"],
        args=dict(channel="hall", text="frontier social is online"),
    )
    sent = api("/api/v2/game/action", data=hall_post)
    assert api("/api/v2/game/action", data=hall_post) == sent
    assert any(item["text"] == "frontier social is online" for item in api(hall)["items"])

    def frame(data, status=200):
        raw = files("", "bob", data, status, base+"appearance/images")
        if status == 200:
            return json.loads(raw)["asset_id"]

    def publish(args, version, status=200, user="bob"):
        return api(base+"action", user, dict(key=str(uuid.uuid4()), expected_version=version,
                   type="appearance.publish", args=args), status)

    def manifest(ids):
        return dict(entry="idle", images=[dict(id=str(i), asset_id=a) for i,a in enumerate(ids)],
                    states=[dict(id="idle",loop=True,frames=[
                        dict(image=str(i),duration_ms=150) for i in range(len(ids))])])

    png = (Path(__file__).resolve().parents[2] / "assets/town/resident-default.png").read_bytes()
    frame(b"invalid",400)
    frame(png+bytes(65536),400)
    ids = [frame(png) for _ in range(11)]
    publish(manifest(ids[:1]),0)
    publish(manifest(ids[:1]),0,400,"alice")
    publish(manifest(ids[:10]),1)
    publish(manifest(ids),2,400)
    publish(manifest(ids[:1]),1,409)
    invalid = manifest(ids[:2])
    invalid["states"][0]["frames"][0]["image"]="missing"
    publish(invalid,2,400)
    publish(manifest(ids[:1]) | {"transitions":[{"from":"idle","to":"idle","when":"timer","after_ms":0}]},2,400)
    assert api(base+"appearance","bob")["appearance"] == manifest(ids[:10])
    files(ids[0], "alice", status=404, prefix=base+"appearance/images/")
    assert files(ids[0], "bob", prefix=base+"appearance/images/") == png
    assert sql("SELECT count(*) FROM town_files WHERE discard_at IS NULL") == "10"
    api(join,"bob",request,409)
    api(join,"bob",request | dict(appearance_version=2))
    assert files(ids[0], "alice", prefix=base+"appearance/images/") == png
    observer = api(base+"state", "alice")
    chunk = api(f"/api/v2/worlds/bay/chunks/20/20?view_epoch={observer['view_epoch']}", "alice")
    bob_view = next(r for r in chunk["residents"] if r["id"] == "bob")
    assert bob_view["appearance_version"] == 2 and bob_view["appearance"] == manifest(ids[:10])
    sql("UPDATE players SET x=7500,y=7500 WHERE id='bob'")
    files(ids[0], "alice", status=404, prefix=base+"appearance/images/")
    sql("UPDATE players SET x=2500,y=2500 WHERE id='bob'; INSERT INTO relations VALUES ('alice','bob','blocked')")
    files(ids[0], "alice", status=404, prefix=base+"appearance/images/")
    sql("DELETE FROM relations WHERE player='alice' AND other='bob'")
    assert files(ids[0], "alice", prefix=base+"appearance/images/") == png
    stop()
    del env["GAME_RULESET"]
    start()
    assert api(join,data=request) == results[0]
    assert api(base+"state","bob")["appearance"] == manifest(ids[:10])
    publish(manifest(ids[:1]),2)
    assert sql("SELECT count(*) FROM town_files WHERE discard_at IS NULL") == "1"
    publish({"default":True},3)
    assert api(base+"state","bob")["appearance"] is None
    assert sql("SELECT count(*) FROM town_files WHERE discard_at IS NULL") == "0"
    print("Frontier F01: verified join, concurrent grants, receipts, appearance, S3 and restart passed")
    frontier_travel()
    frontier_homestead()
    frontier_farm()
    frontier_market()
    frontier_social()
    frontier_control()


def frontier_social():
    base = "/api/v2/game/"

    def social_action(user, kind, args):
        current = api(base+"state", user)
        request = dict(
            key=str(uuid.uuid4()),
            type=kind,
            expected_version=current["revision"],
            args=args,
        )
        return api(base+"action", user, request)

    social_action("alice", "social.relation", dict(other="bob", op="request"))
    assert next(m for m in api("/api/v2/social?channel=hall")["members"]
                if m["id"] == "bob")["status"] == "requested"
    assert next(m for m in api("/api/v2/social?channel=hall", "bob")["members"]
                if m["id"] == "alice")["status"] == "incoming"
    social_action("bob", "social.relation", dict(other="alice", op="accept"))
    social_action("alice", "social.bio", dict(text="frontier resident profile"))
    assert api(base+"state")["bio"] == "frontier resident profile"
    social_action("alice", "social.say",
                  dict(channel="dm", target="bob", text="frontier private message"))
    dm = api("/api/v2/social?channel=dm&other=alice", "bob")["items"]
    private = next(item for item in dm if item["text"] == "frontier private message")
    social_action("bob", "social.read", dict(other="alice", through=private["id"]))
    assert next(item for item in api("/api/v2/social?channel=dm&other=bob")["items"]
                if item["id"] == private["id"])["seen"]
    social_action("alice", "social.say",
                  dict(channel="board", target="bob", text="frontier guestbook"))
    assert any(item["text"] == "frontier guestbook"
               for item in api("/api/v2/social?channel=board&other=bob", "bob")["items"])
    social_action("alice", "social.say", dict(channel="help", text="frontier ordinary help"))
    ordinary = next(item for item in api("/api/v2/social?channel=help")["items"]
                    if item["text"] == "frontier ordinary help")
    social_action("alice", "social.close", dict(id=ordinary["id"]))
    assert next(item for item in api("/api/v2/social?channel=help")["items"]
                if item["id"] == ordinary["id"])["closed"]
    social_action("alice", "bounty.publish",
                  dict(text="frontier reward help", amount=5))
    reward = next(item for item in api("/api/v2/social?channel=help")["items"]
                  if item["text"] == "frontier reward help")
    social_action("bob", "bounty.claim", dict(id=reward["id"]))
    social_action("alice", "bounty.pay", dict(id=reward["id"]))
    assert next(item for item in api("/api/v2/social?channel=help")["items"]
                if item["id"] == reward["id"])["settled"]
    print("Frontier social: profile, relations, DM, board, help and bounty passed")


def frontier_control():
    base = "/api/v2/game/"

    def action(user, kind, args, status=200):
        current = api(base+"state", user)
        return api(base+"action", user, dict(
            key=str(uuid.uuid4()),
            type=kind,
            expected_version=current["revision"],
            args=args,
        ), (status,) if status != 200 else status)

    assert api(base+"control")["control"]["mode"] == "manual"
    assert action("bob", "control.grant", {}, 409)["error"]["code"] == "AGENT_SESSION_REQUIRED"
    denied = action("agent:alice", "social.bio", {"text":"without control"}, 409)
    assert denied["error"]["code"] == "CONTROL_LOST"
    denied = action("alice", "control.grant", {"client_id":"some-other-session"}, 400)
    assert denied["error"]["code"] == "INVALID_ARGUMENT"
    grant = action("alice", "control.grant", {})
    epoch = grant["result"]["control_epoch"]
    assert api(base+"control", "agent:alice")["control"]["client_id"] == "alice-agent-session"
    denied = action("alice", "social.bio", {"text":"human write during lease"}, 409)
    assert denied["error"]["code"] == "CONTROL_LOST"
    action("agent:alice", "social.bio", {"text":"agent write","control_epoch":epoch})
    old = action("alice", "control.suggest", {"goal":"farm","control_epoch":epoch})["result"]["suggestion"]
    current = action("alice", "control.suggest", {"goal":"earn","control_epoch":epoch})["result"]["suggestion"]
    stale = action("agent:alice", "control.renew", {"control_epoch":epoch, "reason":"旧计划",
                   "suggestion_id":old["id"], "decision":"accepted"})
    assert not stale["result"]["suggestion_updated"]
    assert api(base+"control")["control"]["suggestion"] == current
    renewed = action("agent:alice", "control.renew", {"control_epoch":epoch, "reason":"返塔卖鱼",
                     "suggestion_id":current["id"], "decision":"accepted"})
    assert renewed["result"]["control_epoch"] == epoch
    assert api(base+"control")["control"]["reason"] == "返塔卖鱼"
    sql("UPDATE resident_control SET lease_until=clock_timestamp()-interval '1 second' WHERE resident='alice'")
    denied = action("agent:alice", "social.bio", {"text":"expired write","control_epoch":epoch}, 409)
    assert denied["error"]["code"] == "CONTROL_LOST"
    denied = action("alice", "social.bio", {"text":"implicit resume"}, 409)
    assert denied["error"]["code"] == "CONTROL_LOST"
    expired = api(base+"control")["control"]
    assert expired["mode"] == "paused" and expired["suggestion"] is None and expired["epoch"] == epoch + 1
    taken = action("alice", "control.take", {})
    assert taken["result"]["control_epoch"] == expired["epoch"] + 1
    denied = action("agent:alice", "social.bio", {"text":"stale write","control_epoch":epoch}, 409)
    assert denied["error"]["code"] == "CONTROL_LOST"
    assert api(base+"control")["control"]["mode"] == "manual"
    print("Frontier control: agent lease, renewal and human takeover passed")


def frontier_budget():
    base = "/api/v2/game/"
    rent = api(base+"market/venues/tower_center")["rent_coins"]
    before = api(base+"state")
    request = dict(key=str(uuid.uuid4()), type="market.rent",
                   expected_version=before["revision"],
                   args=dict(venue_id="tower_center", rent_coins=rent))
    def spent():
        return sql("SELECT coalesce(sum(spent),0) FROM frontier_daily_budget WHERE resident='alice'")

    sql(f"UPDATE frontier_budget_config SET daily_limit={rent},single_limit={rent-1}")
    rejected = api(base+"action", data=request, status=(409,))
    assert rejected["error"]["code"] == "SINGLE_SPEND_LIMIT"
    assert spent() == "0"
    assert sql("SELECT count(*) FROM frontier_market_slots") == "0"
    sql(f"UPDATE frontier_budget_config SET single_limit={rent}")
    accepted = api(base+"action", data=request)
    assert api(base+"action", data=request) == accepted and spent() == str(rent)
    after = api(base+"state")
    again = request | dict(key=str(uuid.uuid4()), expected_version=after["revision"])
    assert api(base+"action", data=again, status=(409,))["error"]["code"] == "DAILY_SPEND_LIMIT"
    assert sql("SELECT count(*) FROM frontier_market_slots") == "1"
    assert api(base+"state")["wallet"]["available_coins"] == before["wallet"]["available_coins"] - rent
    print("Frontier budget: single limit, daily limit, rollback and idempotency passed")


def frontier_agent_budget():
    base = "/api/v2/game/"
    rent = api(base+"market/venues/tower_center")["rent_coins"]
    balance = api(base+"state")["wallet"]["available_coins"]

    def action(kind, args, user="alice", status=200):
        request = dict(key=str(uuid.uuid4()), type=kind, args=args,
                       expected_version=api(base+"state", user)["revision"])
        return api(base+"action", user, request, (status,) if status != 200 else status)

    def grant(**limits):
        return action("control.grant", limits)["result"]["control_epoch"]

    def rent_as_agent(epoch, status=409):
        return action("market.rent", dict(venue_id="tower_center", rent_coins=rent,
                      control_epoch=epoch), "agent:alice", status)

    assert rent_as_agent(grant())["error"]["code"] == "AGENT_SINGLE_SPEND_LIMIT"
    epoch = grant(daily_limit=rent, single_limit=rent, min_balance=balance-rent+1)
    assert rent_as_agent(epoch)["error"]["code"] == "AGENT_MIN_BALANCE"
    epoch = grant(daily_limit=rent, single_limit=rent, min_balance=balance-rent)
    rent_as_agent(epoch, 200)
    budget = api(base+"control", "agent:alice")["control"]["budget"]
    assert (budget["used_today"], budget["remaining_today"], budget["available_to_commit"]) == (rent, 0, 0)
    epoch = grant(daily_limit=rent, single_limit=rent)
    assert rent_as_agent(epoch)["error"]["code"] == "AGENT_DAILY_SPEND_LIMIT"
    assert action("rental.renew", dict(id=str(uuid.uuid4()), days=1, version=1,
                  control_epoch=epoch), "agent:alice", 409)["error"]["code"] == "HUMAN_APPROVAL_REQUIRED"
    action("control.take", {})
    action("market.rent", dict(venue_id="tower_center", rent_coins=rent))
    assert sql("SELECT spent,agent_spent FROM frontier_daily_budget WHERE resident='alice'") == f"{rent*2}|{rent}"
    print("Frontier Agent budget: zero default, minimum balance, regrant, deferred debit and manual takeover passed")


def frontier_budget_carryover():
    base = "/api/v2/game/"
    def action(kind, args, user="alice", status=200):
        return api(base+"action", user, dict(key=str(uuid.uuid4()), type=kind, args=args,
                   expected_version=api(base+"state", user)["revision"]),
                   (status,) if status != 200 else status)

    epoch = action("control.grant", dict(daily_limit=15, single_limit=15))["result"]["control_epoch"]
    def owner(kind, **args):
        return action("bounty."+kind, args | dict(control_epoch=epoch), "agent:alice")["result"]

    cancelled = owner("publish", text="Carryover refund", amount=7)["id"]
    completed = owner("publish", text="Carryover payout", amount=8)["id"]
    action("bounty.claim", dict(id=completed), "bob")
    # Move only the fixture's charge day back; the lease and app clock stay real.
    sql("UPDATE frontier_budget_holds SET budget_day=budget_day-1 WHERE resident='alice'; "
        "UPDATE frontier_daily_budget SET budget_day=budget_day-1 WHERE resident='alice'")
    def budget():
        v = api(base+"control", "agent:alice")["control"]["budget"]
        return v["agent_carryover_held"], v["used_today"], v["remaining_today"]

    assert budget() == (15, 0, 0)
    rejected = action("bounty.publish", dict(text="No budget", amount=1, control_epoch=epoch),
                      "agent:alice", 409)
    assert rejected["error"]["code"] == "AGENT_DAILY_SPEND_LIMIT"
    owner("cancel", id=cancelled)
    assert budget() == (8, 0, 7)
    owner("pay", id=completed)
    assert budget() == (0, 8, 7)
    assert sql("SELECT count(*) FROM frontier_budget_holds") == "0"
    action("control.take", {})
    print("Frontier budget carryover: blocked debit, refund, payout and capacity passed")


def frontier_farm():
    base = "/api/v2/game/"
    def read(user="eve"):
        return api(base+"state",user)

    def act(kind,x,user="eve",status=200,**extra):
        args = dict(x=x,y=300,**extra)
        request = dict(key=str(uuid.uuid4()),type="farm."+kind,
                       args=args,expected_version=read(user)["revision"])
        if status!=200:
            return api(base+"action",user,request,(status,))["error"]["code"]
        response = api(base+"action",user,request)
        assert api(base+"action",user,request)==response
        return response["result"]

    def finish(user="eve"):
        sql(f"UPDATE farm_cells SET finish_at=now()-interval '1 millisecond' "
            f"WHERE owner='{user}' AND job IS NOT NULL")
        s=read(user)
        assert s["work"] is None
        return s

    def stand(x,user="eve"):
        sql(f"UPDATE players SET x={5000+x},y=5300,view_epoch=view_epoch+1,last_move=0 WHERE id='{user}'")

    def field(user="eve"):
        return read(user)["fields"][0]

    for user in ("eve","bob"):
        api(base+"join",user,dict(key=str(uuid.uuid4()),world_id="bay",
            tower_id="tower_center",appearance_version="default"))
    catalog=api(base+"catalog","eve")
    assert catalog["rules_version"]=="4.2" and catalog["server_time"].endswith("Z")
    assert (catalog["till_ms"],catalog["ditch_ms"])==(180000,60000)
    crops=catalog["crops"]
    assert len(crops)==15 and [c["id"] for c in crops if c["wet"]]==[0,14]
    assert crops[0]["seed_coins"]==6 and crops[0]["grow_ms"]==2700000 and crops[0]["shelf_ms"]==86400000
    assert act("till",160,status=409)=="NOT_ADJACENT"
    # Deterministic land/water fixture in the disposable DB only. Neither tile
    # is a player-purchasable overlay. x=159/160 straddles chunks 42/43.
    sql("ALTER TABLE terrain_overlays DROP CONSTRAINT terrain_overlays_tile_check")
    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,"
        "CASE WHEN (y=5300 AND x IN (5158,5163)) OR (x=5159 AND y=5299) THEN 3 ELSE 0 END "
        "FROM generate_series(5157,5185) x,generate_series(5298,5302) y")
    stand(160)
    stand(161,"bob")
    job=act("till",160)
    assert job["duration_ms"]==180000 and read()["deeds"]["reserved"]==1
    assert act("till",160,"bob",409)=="SITE_OCCUPIED"
    assert act("ditch",159,status=409)=="WORK_BUSY"
    completed=finish()
    assert not completed["fields"][0]["wet"] and completed["revision"]>job["revision"]
    act("till",161,"bob")
    assert not finish("bob")["fields"][0]["wet"]
    rice=dict(crop=0,crop_version=crops[0]["version"])
    assert act("sow",160,status=409,**rice)=="WATER_MISMATCH"
    assert act("sow",160,"bob",403,**rice)=="NO_PERMISSION"
    assert act("ditch",159)["duration_ms"]==60000
    # A newly planted dry crop must prevent completion of the neighbour's ditch.
    act("sow",161,"bob",crop=1,crop_version=crops[1]["version"])
    assert finish()["farm_events"][0]["event"]=="water_conflict"
    assert act("ditch",159,status=409)=="WATER_CONFLICT"
    act("abandon",161,"bob")
    act("ditch",159)
    stop()
    sql("UPDATE farm_cells SET finish_at=now()-interval '1 second' WHERE job IS NOT NULL")
    start()
    assert field()["wet"] and field("bob")["wet"]
    epoch=read()["view_epoch"]
    for cx,expected in [(42,[159]),(43,[160,161])]:
        chunk=api(f"/api/v2/worlds/bay/chunks/{cx}/44?view_epoch={epoch}","eve")
        assert sorted(c["x"] for c in chunk["farm_cells"] if c["wet"])==expected
    prior=read("bob")["revision"]
    act("fill",159)
    assert not field()["wet"] and not field("bob")["wet"]
    stale=dict(key=str(uuid.uuid4()),type="farm.release",expected_version=prior,args=dict(x=161,y=300))
    assert api(base+"action","bob",stale,(409,))["error"]["code"]=="VERSION_CONFLICT"
    act("ditch",159)
    finish()
    act("ditch",162,"bob")
    finish("bob")
    act("fill",159)
    assert field()["wet"] and field("bob")["wet"]
    act("sow",160,**rice)
    crop_task = next(task for task in api(base+"tasks", "eve")["tasks"] if task["kind"] == "crop")
    assert crop_task["details"]["x"] == 160 and crop_task["status"] == "growing"
    assert crop_task["wake_at"] is not None and crop_task["next_action"] is None
    assert api(base+"tasks", "eve")["next_wake_at"] is not None
    assert read()["wallet"]["available_coins"]==194
    assert act("fill",162,"bob",409)=="WATER_CONFLICT"
    assert act("release",160,status=409)=="NOT_EMPTY"
    assert act("harvest",160,status=409)=="NOT_READY"
    act("ditch",159)
    finish()
    act("fill",162,"bob")
    act("fill",159)
    paused=field()["plant"]
    assert paused["status"]=="needs_water"
    sql("UPDATE farm_cells SET plant=jsonb_set(plant,'{last_ms}',to_jsonb((plant->>'last_ms')::bigint-1200000)) "
        "WHERE owner='eve' AND plant IS NOT NULL")
    assert field()["plant"]==paused
    act("ditch",159)
    finish()
    assert field()["plant"]["status"]=="growing"
    sql("UPDATE prices SET shelf=7200,seed=7 WHERE id=0")
    sql("UPDATE farm_cells SET plant=jsonb_set(plant,'{last_ms}',to_jsonb((plant->>'last_ms')::bigint-2700000)) "
        "WHERE owner='eve' AND plant IS NOT NULL")
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'fixture'||i,'eve','stone',20,'fixture' FROM generate_series(1,100) i")
    assert act("harvest",160,status=409)=="BAG_FULL"
    assert field()["plant"]["status"]=="ready" and read()["skills"]["farming"]["xp"]==0
    crop_task = next(task for task in api(base+"tasks", "eve")["tasks"] if task["kind"] == "crop")
    assert crop_task["status"] == "ready"
    assert crop_task["next_action"] == {
        "type": "farm.harvest",
        "args": {"x": 160, "y": 300},
    }
    sql("DELETE FROM inventory_batches WHERE source_key='fixture'")
    assert act("harvest",160)["item"]=="crop:0"
    assert sql("SELECT expires_at-created_at=interval '24 hours' FROM inventory_batches WHERE owner='eve'")=="t"
    assert read()["skills"]["farming"]["xp"]==1 and field()["plant"] is None
    assert act("harvest",160,status=409)=="NO_CROP"
    assert act("sow",160,status=409,**rice)=="PRICE_CHANGED"
    assert sql("SELECT sum(delta) FROM ledger WHERE player='eve'")=="194"
    print("Frontier F03-03/04: irrigation, neighbour protection, price snapshots and harvest passed")

    # No fabricated grants: six more completed fields plus the original field.
    for x in range(170,176):
        stand(x)
        act("till",x)
        finish()
    stand(177)
    s=read()
    assert s["deeds"]["available"]==1
    barrier=threading.Barrier(2)
    def last_deed(x):
        req=dict(key=str(uuid.uuid4()),type="farm.till",expected_version=s["revision"],args=dict(x=x,y=300))
        barrier.wait()
        return api(base+"action","eve",req,(200,409))
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        competing=list(pool.map(last_deed,[176,178]))
    assert sum(r["ok"] for r in competing)==1
    s=read()
    assert s["deeds"]==dict(total=8,reserved=1,available=0)
    api(base+"action","eve",dict(key=str(uuid.uuid4()),type="work.stop",
        expected_version=s["revision"],args=dict(work_id=s["work"]["work_id"])))
    assert read()["deeds"]["available"]==1
    act("till",176)
    assert finish()["deeds"]["available"]==0
    assert act("till",178,status=409)=="NO_DEEDS"
    act("release",176)
    assert read()["deeds"]["available"]==1
    assert sql("SELECT count(*) FROM farm_cells WHERE world_id='bay' AND x IN (5176,5178)")=="0"
    print("Frontier F03-02: concurrent last deed, cancellation, release and ninth-field rejection passed")


def frontier_commissions():
    base = "/api/v2/game/"
    def req(action, user="alice", **args):
        return dict(type="commission."+action,args=args,key=str(uuid.uuid4()),
                    expected_version=api(base+"commissions",user)["revision"])
    def send(r,user="alice",statuses=(200,)):
        return api(base+"action",user,r,statuses)
    def publish(fee=30):
        request=req("publish",venue_id="tower_center",recipe="flour",runs=1,fee=fee,deadline_seconds=600)
        result=send(request)
        assert send(request)==result
        return result["result"]["id"]
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES ('commission-wheat','alice','crop:1',6,'fixture')")
    first=publish()
    help_path="/api/v2/social/help"
    sql("UPDATE players SET x=5200,y=5200 WHERE id='bob'")
    post=api(help_path,"bob")["posts"][0]
    assert post["id"]==first and post["type"]=="commission"
    assert post["location"]==dict(name=post["location"]["name"],x=0,y=0)
    assert api(base+"commissions","bob")["available"]==[]
    assert send(req("accept","bob",id=first),"bob",(403,))["error"]["code"]=="NOT_AT_VENUE"
    sql("UPDATE players SET x=5000,y=5000 WHERE id='bob'; INSERT INTO relations VALUES ('alice','bob','blocked')")
    assert api(help_path,"bob")["posts"]==[]
    assert api(base+"commissions","bob")["available"]==[]
    assert send(req("accept","bob",id=first),"bob",(409,))["error"]["code"]=="COMMISSION_UNAVAILABLE"
    sql("DELETE FROM relations WHERE player='alice' AND other='bob'")
    assert api(base+"commissions","bob")["available"][0]["id"]==first
    assert api(base+"state")["wallet"]==dict(available_coins=170,frozen_coins=30)
    assert send(req("accept",id=first),statuses=(409,))["error"]["code"]=="COMMISSION_UNAVAILABLE"
    sql("UPDATE economy SET bounty_cap=29")
    assert send(req("accept","bob",id=first),"bob",(409,))["error"]["code"]=="COMMISSION_CAP"
    assert api(base+"commissions","bob")["available"][0]["id"]==first
    sql("UPDATE economy SET bounty_cap=500")
    accept=req("accept","bob",id=first)
    assert send(accept,"bob")==send(accept,"bob")
    assert api(help_path,"eve")["posts"]==[]
    personal=dict(type="processing.start",args=dict(venue_id="tower_center",recipe="flour"),key=str(uuid.uuid4()),expected_version=api(base+"state","bob")["revision"])
    assert send(personal,"bob",(409,))["error"]["code"]=="PROCESSING_BUSY"
    expired=publish(15)
    raced=publish(20)
    a=req("accept","eve",id=raced)
    c=req("cancel",id=raced)
    with cf.ThreadPoolExecutor(2) as pool:
        outcomes=[pool.submit(send,*params) for params in [(a,"eve",(200,409)),(c,"alice",(200,409))]]
        assert sum(o.result()["ok"] for o in outcomes)==1
    stop()
    sql(f"UPDATE frontier_commissions SET finishes_at=now()-interval '1 second' WHERE status='running'; "
        f"UPDATE frontier_commissions SET close_at=now()-interval '1 second' WHERE id='{expired}'")
    start()
    api(base+"state","bob")
    api(base+"state","alice")
    assert api(base+"state","bob")["wallet"]["available_coins"]==230
    assert sql("SELECT count(*) FROM ledger WHERE player='bob' AND delta=30")=="1"
    for id_ in (first,expired):
        request=req("claim",id=id_)
        assert send(request)==send(request)
        assert send(req("claim",id=id_),statuses=(409,))["error"]["code"]=="COMMISSION_UNAVAILABLE"
    assert sql("SELECT quantity FROM inventory_batches WHERE owner='alice' AND item='flour'")=="1"
    assert sql("SELECT sum(quantity) FROM inventory_batches WHERE owner='alice' AND item='crop:1'")=="2"


def frontier_village_commissions():
    from town_agent import Agent, Client

    base = "/api/v2/game/"
    venue = "commission-village"

    def act(user, kind, status=200, **args):
        result = api(base+"action", user, dict(type=kind, args=args, key=str(uuid.uuid4()),
                     expected_version=api(base+"state", user)["revision"]), (status,))
        return result["result"] if status == 200 else result["error"]

    def publish(place, fee):
        return dict(venue_id=place, recipe="flour", runs=1, fee=fee, deadline_seconds=600)

    sql("INSERT INTO frontier_villages(id,world_id,name,x,y,mayor) VALUES "
        "('commission-village','bay','Mill village',5300,5300,'bob'); "
        "INSERT INTO frontier_village_members VALUES ('bob','commission-village'); "
        "INSERT INTO frontier_village_markets(village,world_id,x,y,ready_at,opened_at) "
        "VALUES('commission-village','bay',5300,5300,now()+interval '1 hour',now()+interval '1 hour'); "
        "INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM "
        "generate_series(5294,5308) x,generate_series(5298,5306) y; "
        "UPDATE players SET x=5300,y=5300 WHERE id='bob'; "
        "UPDATE economy SET bounty_cap=35; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('commission-bob','bob','crop:1',6,'fixture'),('commission-eve','eve','crop:1',6,'fixture')")
    assert act("bob", "commission.publish", 403, **publish(venue, 30))["code"] == "NOT_AT_VENUE"
    sql("UPDATE frontier_village_markets SET opened_at=now(),ready_at=now()")
    local = act("bob", "commission.publish", **publish(venue, 30))["id"]
    tower = act("eve", "commission.publish", **publish("tower_center", 10))["id"]
    reward = act("eve", "bounty.publish", text="Help at the mill", amount=10)["id"]
    act("alice", "bounty.claim", id=reward)
    offers = api(base+"commissions")["available"]
    assert [o["id"] for o in offers] == [tower]
    post = next(p for p in api("/api/v2/social/help")["posts"] if p["id"] == local)
    assert post["location"] == dict(name="Mill village", x=300, y=300)
    assert act("alice", "commission.accept", 403, id=local)["code"] == "NOT_AT_VENUE"
    sql("UPDATE players SET x=5296,y=5300 WHERE id='alice'")
    assert api(base+"commissions")["available"] == []
    act("alice", "control.grant")
    client = Client(url, token="agent:alice")
    agent = Agent(client, client.game("game/control"), rent_max=10)
    for _ in range(8):
        agent.tick()
        sql("UPDATE players SET last_move=0 WHERE id='alice'")
        if any(t["id"] == local and t["kind"] == "commission_work" for t in api(base+"tasks")["tasks"]):
            break
    else:
        raise AssertionError(f"Agent could not reach the village mill: {agent.reason}")
    commissions = api(base+"commissions")
    assert commissions["venue_id"] == venue and commissions["available"] == []
    assert commissions["income"] == dict(cap=35, earned=0, reserved=30)
    assert "额度不足" in act("eve", "bounty.pay", 409, id=reward)["message"]
    stop()
    sql(f"UPDATE frontier_commissions SET finishes_at=clock_timestamp()-interval '1 second' WHERE id='{local}'")
    start()
    for _ in range(50):
        if api(base+"commissions")["income"] == dict(cap=35, earned=30, reserved=0):
            break
        time.sleep(.1)
    else:
        raise AssertionError("Village commission did not settle after restart")
    assert "额度不足" in act("eve", "bounty.pay", 409, id=reward)["message"]
    sql("UPDATE players SET x=5000,y=5000 WHERE id='bob'")
    assert act("bob", "commission.claim", 403, id=local)["code"] == "NOT_AT_VENUE"
    sql("UPDATE players SET x=5307,y=5305 WHERE id='bob'")
    act("bob", "commission.claim", id=local)
    assert act("bob", "commission.claim", 409, id=local)["code"] == "COMMISSION_UNAVAILABLE"
    assert sql("SELECT quantity FROM inventory_batches WHERE owner='bob' AND item='flour'") == "1"
    assert sql(f"SELECT count(*) FROM ledger WHERE player='alice' AND key='commission:{local}:pay'") == "1"
    print("Village commissions: venue isolation, agent walk and accept, shared income cap, restart and local claim passed")


def frontier_manufacturing():
    base = "/api/v2/game/"
    tower = "tower_center"

    def act(user, kind, args, status=200):
        return api(
            base + "action",
            user,
            dict(
                type=kind,
                args=args,
                key=str(uuid.uuid4()),
                expected_version=api(base + "state", user)["revision"],
            ),
            (status,),
        )

    from town_agent import Agent, Client
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "VALUES('automatic-wheat','alice','crop:1',2,'fixture')")
    auto = act("alice", "production.start", dict(venue_id=tower, plan_id="bread_from_wheat", runs=1))["result"]["id"]
    act("alice", "control.grant", {})
    client = Client(url, token="agent:alice")
    agent = Agent(client, client.game("game/control"), autonomous=True)
    def count_item(state, item):
        return sum(b["quantity"] for b in state["inventory"] if b["item"] == item)

    initial = client.game("game/state")
    # Drive the real policy until it starts work, not just its first move.
    for _ in range(49):
        delay = agent.tick()
        assert "就近采集" in agent.reason, agent.reason
        snapshot = client.game("game/state")
        if snapshot["work"]:
            break
        time.sleep(delay)
    assert snapshot["work"]
    item = sql("SELECT item FROM gather_nodes WHERE worker='alice'")
    assert item in ("wood", "stone"), item
    sql("UPDATE gather_nodes SET finish_at=now()-interval '1 second' WHERE worker='alice'")
    gathered = client.game("game/state")
    assert not gathered["work"]
    gain = count_item(gathered, item) - count_item(initial, item)
    assert gain > 0, (item, gain)
    assert any(t["id"] == auto and t["status"] == "running" for t in client.game("game/tasks")["tasks"])
    print("Collected during production:", item, gain)
    sql("DELETE FROM inventory_batches WHERE owner='alice' AND item IN ('wood','stone')")
    sql("UPDATE players SET x=5300,y=5300,last_move=0,view_epoch=view_epoch+1,"
        "tower_ready_at=now()+interval '10 minutes' WHERE id='alice'")
    sql(f"UPDATE frontier_production_jobs SET finishes_at=now()-interval '1 second' WHERE id='{auto}'")
    stop()
    start()
    client = Client(url, token="agent:alice")
    fresh = Agent(client, client.game("game/control"), autonomous=True)
    fresh.tick()
    walked = client.game("game/state")["location"]
    assert (walked["x"], walked["y"]) != (300, 300) and not walked.get("tower_id"), fresh.reason
    sql("UPDATE players SET tower_ready_at=DEFAULT WHERE id='alice'")
    fresh.tick()
    assert client.game("game/state")["location"]["tower_id"] == tower, fresh.reason
    fresh.tick()
    assert sql(f"SELECT claimed_at IS NOT NULL FROM frontier_production_jobs WHERE id='{auto}'") == 't', fresh.reason
    act("alice", "control.take", {})
    act("alice", "production.claim", dict(venue_id=tower, job_id=auto), 409)
    for table, column in [("inventory_batches", "quantity"), ("material_log", "delta")]:
        assert sql(f"SELECT sum({column}) FROM {table} WHERE owner='alice' AND item='bread'") == '1'
    print("Automatic production: nearby errand, restart, pickup and duplicate rejection passed")
    preview = api(base + "production/preview/rune_ferry_from_raw/1")
    assert preview["output_item"] == "rune_ferry"
    assert preview["base_duration_ms"] == 88 * 60 * 1000
    assert {row["item"]: row["quantity"] for row in preview["raw_materials"]} == {
        "wood": 16,
        "iron_ore": 8,
        "stone": 4,
    }

    sql(
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('mfg-wood','alice','wood',16,'fixture'),"
        "('mfg-ore','alice','iron_ore',8,'fixture'),"
        "('mfg-stone','alice','stone',4,'fixture')"
    )
    started = act(
        "alice",
        "production.start",
        dict(venue_id=tower, plan_id="rune_ferry_from_raw", runs=1),
    )
    job = started["result"]["id"]
    assert started["result"]["output_item"] == "rune_ferry"
    running_task = next(
        task for task in api(base + "tasks")["tasks"] if task["id"] == job
    )
    assert running_task["kind"] == "production"
    assert running_task["status"] == "running" and running_task["next_action"] is None
    assert sql(
        "SELECT coalesce(sum(quantity),0) FROM inventory_batches "
        "WHERE owner='alice' AND item IN ('wood','iron_ore','stone')"
    ) == "0"
    sql(
        f"UPDATE frontier_production_jobs SET finishes_at=now()-interval '1 second' "
        f"WHERE id='{job}'"
    )
    api(base + "state", "alice")
    ready_task = next(
        task for task in api(base + "tasks")["tasks"] if task["id"] == job
    )
    assert ready_task["status"] == "ready"
    assert ready_task["next_action"]["type"] == "production.claim"
    claimed = act("alice", "production.claim", dict(venue_id=tower, job_id=job))
    assert claimed["result"]["item"] == "rune_ferry"
    assert sql(
        "SELECT sum(quantity) FROM inventory_batches "
        "WHERE owner='alice' AND item='rune_ferry'"
    ) == "1"
    sql(
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "VALUES('mfg-wheat','alice','crop:1',2,'fixture')"
    )
    bread_job = act(
        "alice",
        "production.start",
        dict(venue_id=tower, plan_id="bread_from_wheat", runs=1),
    )["result"]["id"]
    assert sql(
        f"SELECT output_cook_level FROM frontier_production_jobs WHERE id='{bread_job}'"
    ) == "0"
    sql(
        f"UPDATE frontier_production_jobs SET finishes_at=now()-interval '1 second' "
        f"WHERE id='{bread_job}'"
    )
    api(base + "state", "alice")
    bread = act(
        "alice", "production.claim", dict(venue_id=tower, job_id=bread_job)
    )["result"]
    assert bread["cook_level"] == 0
    act("alice", "food.eat", dict(batch_id=bread["batch_id"]))
    assert api(base + "state", "alice")["food_effect"]["item"] == "bread"

    sql(
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('mfg-bob-wood','bob','wood',16,'fixture'),"
        "('mfg-bob-ore','bob','iron_ore',8,'fixture'),"
        "('mfg-bob-stone','bob','stone',4,'fixture')"
    )
    order = act(
        "bob",
        "commission.publish",
        dict(
            venue_id=tower,
            plan_id="rune_ferry_from_raw",
            runs=1,
            fee=40,
            deadline_seconds=7 * 24 * 60 * 60,
        ),
    )["result"]["id"]
    available = api(base + "commissions", "alice")["available"]
    listed = next(item for item in available if item["id"] == order)
    assert listed["plan_id"] == "rune_ferry_from_raw"
    assert listed["recipe"] == "rune_ferry"
    act("alice", "commission.accept", dict(id=order))
    snapshot = sql(
        f"SELECT plan_snapshot::text FROM frontier_commissions WHERE id='{order}'"
    )
    assert '"alchemy"' in snapshot and '"processing"' in snapshot
    sql(
        f"UPDATE frontier_commissions SET finishes_at=now()-interval '1 second' "
        f"WHERE id='{order}'"
    )
    api(base + "state", "alice")
    assert sql(
        f"SELECT status FROM frontier_commissions WHERE id='{order}'"
    ) == "done"
    owner_task = next(
        task for task in api(base + "tasks", "bob")["tasks"] if task["id"] == order
    )
    assert owner_task["kind"] == "commission"
    assert owner_task["next_action"]["type"] == "commission.claim"
    act("bob", "commission.claim", dict(id=order))
    assert not any(task["id"] == order for task in api(base+"tasks","bob")["tasks"])
    assert sql(
        "SELECT sum(quantity) FROM inventory_batches "
        "WHERE owner='bob' AND item='rune_ferry'"
    ) == "1"

    act("bob", "vehicle.mount", dict(item="rune_ferry"))
    assert api(base + "state", "bob")["vehicle"]["item"] == "rune_ferry"
    act("bob", "vehicle.pack", {})
    assert api(base + "state", "bob")["vehicle"] is None

    sql(
        "DELETE FROM inventory_batches WHERE owner='bob'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "VALUES('cart','bob','levitating_cart',1,'fixture'); "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'cart-load-'||n,'bob','wood',1,'fixture' FROM generate_series(1,99) n"
    )
    act("bob", "vehicle.mount", dict(item="levitating_cart"))
    assert api(base + "state", "bob")["inventory_capacity"] == 150
    sql(
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'cart-load-'||n,'bob','stone',1,'fixture' FROM generate_series(100,101) n"
    )
    teleport = dict(mode="tower", target_id="tower_nw")
    assert act("bob", "move.teleport", teleport, 409)["error"]["code"] == "VEHICLE_OVERLOADED"
    assert act("bob", "vehicle.pack", {}, 409)["error"]["code"] == "INVENTORY_FULL"
    sql(
        "DELETE FROM inventory_batches WHERE id IN ('cart-load-100','cart-load-101')"
    )
    act("bob", "vehicle.pack", {})
    assert api(base + "state", "bob")["inventory_capacity"] == 100
    sql(
        "DELETE FROM inventory_batches WHERE owner='bob'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "VALUES('ferry-for-water','bob','rune_ferry',1,'fixture')"
    )

    resident = api(base + "state", "bob")
    world_id = resident["location"]["world_id"]
    view_epoch = resident["view_epoch"]
    water = {3, 4}
    tiles = {}
    blocked = set()
    for cy in range(40, 44):
        for cx in range(40, 44):
            chunk = api(
                f"/api/v2/worlds/{world_id}/chunks/{cx}/{cy}?view_epoch={view_epoch}",
                "bob",
            )
            width = chunk["width"]
            for index, tile in enumerate(chunk["tiles"]):
                point = (
                    chunk["origin_x"] + index % width,
                    chunk["origin_y"] + index // width,
                )
                tiles[point] = tile
            for decoration in chunk["decorations"]:
                if decoration["kind"] <= 9 or 25 <= decoration["kind"] <= 31:
                    blocked.add((decoration["x"], decoration["y"]))
    edge = None
    for (wx, wy), tile in tiles.items():
        if tile not in water or (wx, wy) in blocked:
            continue
        for dx, dy in ((0, -1), (0, 1), (-1, 0), (1, 0)):
            land = (wx + dx, wy + dy)
            if land in tiles and tiles[land] not in water and land not in blocked:
                edge = (land, (-dx, -dy))
                break
        if edge:
            break
    assert edge is not None, "test view must contain a clear shore and water cell"
    land, (dx, dy) = edge
    sql(
        f"UPDATE players SET x={5000 + land[0]},y={5000 + land[1]},"
        "last_move=(extract(epoch FROM clock_timestamp())*1000)::bigint-2000,"
        "revision=revision+1 "
        "WHERE id='bob'"
    )
    assert act("bob", "move.step", dict(dx=dx, dy=dy), 409)["error"]["code"] == "BLOCKED"
    act("bob", "vehicle.mount", dict(item="rune_ferry"))
    act("bob", "move.step", dict(dx=dx, dy=dy))
    on_water = api(base + "state", "bob")
    assert on_water["vehicle"]["item"] == "rune_ferry"
    assert on_water["location"]["x"] == land[0] + dx
    assert on_water["location"]["y"] == land[1] + dy
    assert (
        act("bob", "vehicle.pack", {}, 409)["error"]["code"] == "VEHICLE_ON_WATER"
    )
    act("bob", "move.teleport", dict(mode="tower", target_id="tower_nw"))
    after_boat_teleport = api(base + "state", "bob")
    assert after_boat_teleport["vehicle"] is None
    assert after_boat_teleport["location"]["tower_id"] == "tower_nw"
    assert sql(
        "SELECT sum(quantity) FROM inventory_batches "
        "WHERE owner='bob' AND item='rune_ferry'"
    ) == "1"


def frontier_livestock():
    base = "/api/v2/game/"
    coop = "chicken_coop"
    def req(action, **args):
        return dict(type="livestock."+action, args=args, key=str(uuid.uuid4()),
                    expected_version=api(base+"livestock")["revision"])
    def send(request, status=200):
        return api(base+"action",data=request,status=(status,))
    assert api(base+"livestock")["access"] is None
    assert send(req("build",kind=coop),409)["error"]["code"]=="HOME_REQUIRED"
    sql("INSERT INTO frontier_homes(owner,world_id,cx,cy,door_x,door_y) "
        "VALUES('alice','bay',5300,5300,5300,5302)")
    assert send(req("build",kind=coop),409)["error"]["code"]=="LIVESTOCK_OUT_OF_REACH"
    sql("UPDATE players SET x=5300,y=5303,farming_xp=1 WHERE id='alice'; "
        "INSERT INTO gathering_skills VALUES('alice','woodcutting',60000); "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('wood','alice','wood',10,'fixture')")
    assert send(req("build",kind=coop),409)["error"]["code"]=="MATERIALS_REQUIRED"
    assert sql("SELECT quantity FROM inventory_batches WHERE id='wood'")=="10"
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('stone','alice','stone',5,'fixture')")
    build=req("build",kind=coop)
    assert send(build)==send(build)
    assert send(req("feed",kind=coop),409)["error"]["code"]=="MATERIALS_REQUIRED"
    assert api(base+"livestock")["facilities"][0]["status"]=="idle"
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('corn','alice','crop:2',2,'fixture')")
    feed=req("feed",kind=coop)
    fed=send(feed)
    assert send(feed)==fed and fed["result"]["duration_ms"]==7200000
    assert send(req("feed",kind=coop),409)["error"]["code"]=="LIVESTOCK_NOT_READY_FOR_FEED"
    stop()
    sql("UPDATE frontier_livestock SET finishes_at=now()-interval '1 hour',expires_at=now()+interval '23 hours'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'fill-'||n,'alice','wood',1,'fill' FROM generate_series(1,99) n")
    start()
    assert api(base+"livestock")["facilities"][0]["status"]=="ready"
    claim=lambda: req("claim",kind=coop,round_id=feed["key"])
    assert send(claim(),409)["error"]["code"]=="LIVESTOCK_CLAIM_BLOCKED"
    sql("DELETE FROM inventory_batches WHERE id='fill-1'")
    order=claim()
    received=send(order)
    assert send(order)==received and received["result"]["quantity"]==4
    assert send(claim(),409)["error"]["code"]=="LIVESTOCK_CLAIM_BLOCKED"
    batch=received["result"]["batch_id"]
    assert sql(f"SELECT extract(epoch FROM expires_at-created_at)::int FROM inventory_batches WHERE id='{batch}'")=="86400"
    assert sql("SELECT quantity FROM inventory_batches WHERE id='corn'")=="1"
    assert api(base+"livestock")["facilities"][0]["status"]=="idle"
    skills=api(base+"state")["skills"]
    assert [skills[k]["xp"] for k in ("woodcutting","farming","husbandry")]==[1,1,2]
    sql("UPDATE players SET x=5000,y=5000 WHERE id='alice'")
    market=api(base+"market")
    sale=dict(type="market.sell",key=str(uuid.uuid4()),expected_version=api(base+"state")["revision"],
              args=dict(batch_id=batch,quantity=4,market_day=market["market_day"]))
    assert send(sale)["result"]["income"]==24


def frontier_processing():
    base = "/api/v2/game/"
    tower = "tower_center"
    def req(kind, **args):
        return dict(type="processing."+kind,args=args,key=str(uuid.uuid4()),
                    expected_version=api(base+"state")["revision"])
    def send(r,status=200):
        return api(base+"action",data=r,status=(status,))
    assert len(api(base+"processing")["recipes"]) == 10
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('wheat-a','alice','crop:1',1,'fixture')")
    start_flour=lambda: req("start",venue_id=tower,recipe="flour")
    assert send(start_flour(),409)["error"]["code"]=="MATERIALS_REQUIRED"
    assert sql("SELECT quantity FROM inventory_batches WHERE id='wheat-a'")=="1"
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('wheat-b','alice','crop:1',1,'fixture')")
    order=start_flour()
    receipt=send(order)
    assert send(order)==receipt and receipt["result"]["duration_ms"]==300000
    assert send(start_flour(),409)["error"]["code"]=="PROCESSING_BUSY"
    assert sql("SELECT count(*) FROM inventory_batches WHERE owner='alice'")=="0"
    assert api(base+"processing")["jobs"][0]["status"]=="running"
    tasks=api(base+"tasks")["tasks"]
    assert len(tasks)==1 and tasks[0]["kind"]=="processing" and tasks[0]["status"]=="running"
    assert tasks[0]["wake_at"] is not None and tasks[0]["next_action"] is None
    stop()
    sql("UPDATE frontier_processing_jobs SET finishes_at=now()-interval '1 hour',expires_at=now()+interval '47 hours'")
    start()
    assert api(base+"processing")["jobs"][0]["status"]=="ready"
    ready=api(base+"tasks")["tasks"]
    assert len(ready)==1 and ready[0]["status"]=="ready"
    assert ready[0]["next_action"]["type"]=="processing.claim"
    assert api(base+"state")["skills"]["processing"]["worked_ms"]==300000
    sql("UPDATE players SET x=2500,y=2500 WHERE id='alice'")
    assert send(req("claim",venue_id="tower_nw",job_id=order["key"]),409)["error"]["code"]=="PROCESSING_UNAVAILABLE"
    sql("UPDATE players SET x=5000,y=5000 WHERE id='alice'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'fill-'||n,'alice','wood',1,'fill' FROM generate_series(1,100) n")
    claim=lambda: req("claim",venue_id=tower,job_id=order["key"])
    assert send(claim(),409)["error"]["code"]=="PROCESSING_CLAIM_BLOCKED"
    sql("DELETE FROM inventory_batches WHERE owner='alice' AND source_key='fill'")
    request=claim()
    received=send(request)
    assert send(request)==received
    batch=received["result"]["batch_id"]
    assert sql(f"SELECT extract(epoch FROM expires_at-created_at)::int FROM inventory_batches WHERE id='{batch}'")=="172800"
    market=api(base+"market")
    sale=dict(type="market.sell",key=str(uuid.uuid4()),expected_version=api(base+"state")["revision"],
              args=dict(batch_id=batch,quantity=1,market_day=market["market_day"]))
    assert send(sale)["result"]["income"]==13
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('cook-rice','alice','rice',1,'fixture'); "
        "INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES "
        "('alice','cooking',54000000),('alice','fishing',54000000)")
    meal=lambda: req("start",venue_id=tower,recipe="fisher_meal")
    assert send(meal(),409)["error"]["code"]=="MATERIALS_REQUIRED"
    assert sql("SELECT quantity FROM inventory_batches WHERE id='cook-rice'")=="1"
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES ('cook-fish','alice','fish',1,'fixture')")
    job=meal()
    send(job)
    sql("UPDATE frontier_processing_jobs SET finishes_at=now()-interval '1 minute' WHERE item='fisher_meal'")
    meal_batch=send(req("claim",venue_id=tower,job_id=job["key"]))["result"]["batch_id"]
    assert sql(f"SELECT cook_level FROM inventory_batches WHERE id='{meal_batch}'")=="5"
    def action(kind, args):
        return send(dict(type=kind,args=args,key=str(uuid.uuid4()),expected_version=api(base+"state")["revision"]))["result"]
    assert action("food.eat",dict(batch_id=meal_batch))["duration_seconds"]==2250
    sql("UPDATE players SET x=4974,y=5001 WHERE id='alice'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,expires_at,source_key,cook_level) "
        "VALUES('bread-fixture','alice','bread',1,now()+interval '12 hours','fixture',0)")
    fishing=action("work.fish",dict(x=-26,y=2))
    assert fishing["duration_ms"]==(27000 if fishing["weather"]=="rain" else 29250)
    action("food.eat",dict(batch_id="bread-fixture"))
    observed=api(base+"state")
    assert observed["food_effect"]["item"]=="bread" and observed["work"]["duration_ms"]==fishing["duration_ms"]
    print("Cooking passed: two-ingredient rollback, chef snapshot, duration cap, replacement and existing job stability")
    print("Processing passed: atomic inputs, persistence, original venue, full bag rollback, shelf life and sale")


def frontier_fishing():
    base = "/api/v2/game/"
    spot = dict(x=-26,y=2)
    def act(kind,args,status=200):
        req=dict(type=kind,args=args,key=str(uuid.uuid4()),expected_version=api(base+"state")["revision"])
        return api(base+"action",data=req,status=(status,))
    assert act("work.fish",spot,409)["error"]["code"]=="NOT_ADJACENT"
    sql("UPDATE players SET x=4974,y=5001,last_move=0 WHERE id='alice'")
    assert act("work.fish",dict(x=-26,y=0),409)["error"]["code"]=="NOT_FISHABLE"
    started=act("work.fish",spot)["result"]
    assert started["duration_ms"]==(40500 if started["weather"]=="rain" else 45000)
    assert api(base+"state")["work"]["work_id"]==started["work_id"]
    assert act("work.fish",spot,409)["error"]["code"]=="WORK_BUSY"
    act("move.step",dict(dx=0,dy=-1))
    assert sql("SELECT count(*) FROM frontier_fishing_jobs")=="0"
    assert sql("SELECT count(*) FROM inventory_batches")=="0"
    sql("UPDATE players SET y=5001 WHERE id='alice'")
    started=act("work.fish",spot)["result"]
    stop()
    sql("UPDATE frontier_fishing_jobs SET finish_at=now()-interval '1 hour'")
    start()
    observed=api(base+"state")
    assert observed["work"] is None and observed["skills"]["fishing"]["worked_ms"]==started["duration_ms"]
    batch=started["work_id"]
    assert sql(f"SELECT extract(epoch FROM expires_at-created_at)::int FROM inventory_batches WHERE id='{batch}'")=="21600"
    assert sql(f"SELECT count(*) FROM material_log WHERE operation='{batch}'")=="1"
    sql("UPDATE players SET x=5000,y=5000 WHERE id='alice'")
    market=api(base+"market")
    sale=act("market.sell",dict(batch_id=batch,quantity=1,market_day=market["market_day"]))
    assert sale["result"]["income"]==2
    print("Fishing passed: adjacency, valid water, weather, movement cancellation, restart, preservation and official sale")


def frontier_live():
    from websockets.sync.client import connect

    endpoint = url.replace("http://", "ws://", 1) + "/api/v2/game/live"
    with connect(endpoint, proxy=None, open_timeout=5) as ws:
        ws.send("alice")
        assert ws.recv(timeout=5) == "ready"
        current = api("/api/v2/game/state")
        moved = api(
            "/api/v2/game/action",
            data=dict(
                key=str(uuid.uuid4()),
                type="move.step",
                expected_version=current["revision"],
                args=dict(dx=1, dy=0),
            ),
        )
        assert moved["ok"]
        assert ws.recv(timeout=5) == "refresh"
        sql(
            "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
            "VALUES('live-wheat','alice','crop:1',2,'fixture')"
        )
        current = api("/api/v2/game/state")
        job = api(
            "/api/v2/game/action",
            data=dict(
                key=str(uuid.uuid4()),
                type="processing.start",
                expected_version=current["revision"],
                args=dict(venue_id="tower_center", recipe="flour"),
            ),
        )["result"]["id"]
        assert ws.recv(timeout=5) == "refresh"
        sql(
            "UPDATE frontier_processing_jobs SET finishes_at=now()-interval '1 second' "
            f"WHERE id='{job}'"
        )
        assert ws.recv(timeout=5) == "refresh"
        task = next(
            item for item in api("/api/v2/game/tasks")["tasks"] if item["id"] == job
        )
        assert task["status"] == "ready"
        assert task["next_action"]["type"] == "processing.claim"
    print("Frontier Agent live wake-up passed: authenticate, subscribe and refresh after action")


def frontier_market():
    base="/api/v2/game/"
    for user in ("alice","bob","eve"):
        sql(f"UPDATE players SET x=5000,y=5000,last_move=0 WHERE id='{user}'")
    sql("UPDATE players SET x=5100,y=5100 WHERE id='alice'")
    assert api(base+"market","alice",status=(403,))["error"]["code"]=="NOT_AT_TOWER"
    assert "market.sell" not in api(base+"state","alice")["allowed_actions"]
    sql("UPDATE players SET x=5000,y=5000 WHERE id='alice'")
    def quote(user="alice"):
        return api(base+"market",user)
    q=quote()
    assert q["tower_id"]=="tower_center" and q["daily_cap"]==5000
    assert "market.sell" in api(base+"state","alice")["allowed_actions"]
    crops=[p for p in q["prices"] if p["item"].startswith("crop:")]
    doubled=[p["item"] for p in crops if p["doubled"]]
    assert len(crops)==15 and len(doubled)==3 and len(set(doubled))==3
    for tower,x,y in [("tower_nw",2500,2500),("tower_ne",7500,2500),
                      ("tower_sw",2500,7500),("tower_se",7500,7500)]:
        sql(f"UPDATE players SET x={x},y={y} WHERE id='alice'")
        other=quote()
        assert other["tower_id"]==tower and other["market_day"]==q["market_day"]
        assert other["prices"]==q["prices"]
    sql("UPDATE players SET x=5000,y=5000 WHERE id='alice'")
    sql("UPDATE players SET balance=balance+4997 WHERE id='eve'")
    sql("INSERT INTO ledger(player,key,delta,balance,reason) "
        "SELECT 'eve','market-fixture',4997,balance,convert_from(decode('E5AE98E694B6E8B4AD','hex'),'UTF8') "
        "FROM players WHERE id='eve'")
    assert sql("SELECT encode(convert_to(reason,'UTF8'),'hex') FROM ledger WHERE key='market-fixture'")=="e5ae98e694b6e8b4ad"
    sql(f"INSERT INTO frontier_official_sales(owner,world_id,day,request_key,item,quantity,income) "
        f"VALUES('eve','bay','{q['market_day']}','market-fixture','wood',19988,4997)")
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "VALUES('market-wood','eve','wood',17,'market-fixture')")
    def sell(user,batch,quantity,expected=200,req=None):
        req=req or dict(key=str(uuid.uuid4()),type="market.sell",expected_version=api(base+"state",user)["revision"],
            args=dict(batch_id=batch,quantity=quantity,market_day=quote(user)["market_day"]))
        return api(base+"action",user,req,expected)
    req=dict(key=str(uuid.uuid4()),type="market.sell",expected_version=api(base+"state","eve")["revision"],
        args=dict(batch_id="market-wood",quantity=12,market_day=q["market_day"]))
    before=quote("eve")
    assert before["earned"]==4997
    assert next(v for v in before["previews"] if v["batch_id"]=="market-wood")==dict(
        batch_id="market-wood",item="wood",groups=3,quantity=12,leftover=5,income=3)
    sold=sell("eve","market-wood",12,req=req)
    assert sold["result"]["income"]==3 and sold["result"]["remaining_today"]==0, sold
    assert api(base+"action","eve",req)==sold
    assert sql("SELECT quantity FROM inventory_batches WHERE id='market-wood'")=="5"
    assert sell("eve","market-wood",4,(409,))["error"]["code"]=="DAILY_CAP"
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key) "
        "VALUES('market-expired','bob','crop:0',1,now()-interval '2 hours',now()-interval '1 hour','market-fixture')")
    expired=dict(key=str(uuid.uuid4()),type="market.sell",expected_version=api(base+"state","bob")["revision"],
        args=dict(batch_id="market-expired",quantity=1,market_day=q["market_day"]))
    assert api(base+"action","bob",expired,(409,))["error"]["code"]=="BATCH_EXPIRED"
    assert all(b["batch_id"]!="market-expired" for b in quote("bob")["previews"])
    stale=expired|dict(key=str(uuid.uuid4()),args=expired["args"]|dict(market_day="2000-01-01"))
    assert api(base+"action","bob",stale,(409,))["error"]["code"]=="MARKET_CHANGED"
    sql("UPDATE players SET x=5100,y=5100 WHERE id='bob'")
    assert api(base+"market","bob",status=(403,))["error"]["code"]=="NOT_AT_TOWER"
    sql("UPDATE players SET x=5000,y=5000,balance=balance+4799 WHERE id='alice'")
    sql("INSERT INTO ledger(player,key,delta,balance,reason) "
        "SELECT 'alice','market-race-fixture',4799,balance,convert_from(decode('E5AE98E694B6E8B4AD','hex'),'UTF8') "
        "FROM players WHERE id='alice'")
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES('market-race','alice','wood',8,'market-fixture')")
    race_quote=quote("alice")
    race_state=api(base+"state","alice")
    barrier=threading.Barrier(2)
    def race_sell(_):
        req=dict(key=str(uuid.uuid4()),type="market.sell",expected_version=race_state["revision"],
            args=dict(batch_id="market-race",quantity=4,market_day=race_quote["market_day"]))
        barrier.wait()
        return api(base+"action","alice",req,(200,409))
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        raced=list(pool.map(race_sell,range(2)))
    assert sum(r["ok"] for r in raced)==1
    assert sql("SELECT quantity FROM inventory_batches WHERE id='market-race'")=="4"
    all_sold=sell("alice","market-race",4)
    assert all_sold["result"]["income"]==1
    assert sql("SELECT count(*) FROM inventory_batches WHERE id='market-race'")=="0"
    assert sql(f"SELECT delta FROM material_log WHERE owner='alice' AND operation='{all_sold['key']}'")=="-4"
    assert sql("SELECT balance<>(SELECT sum(delta) FROM ledger WHERE player=players.id) FROM players WHERE id='eve'")=="f"
    assert sql("SELECT sum(delta) FROM material_log WHERE owner='eve' AND operation='"+req["key"]+"'")=="-12"
    print("Frontier F04: shared tower quotes, daily doubles and cap, group sales, expiry and idempotency passed")
    # Only replace the clock in this disposable database. Exercise the real
    # Shanghai conversion, including the last millisecond of the old year.
    def market_time(utc):
        sql("CREATE OR REPLACE FUNCTION frontier_market_now() RETURNS timestamptz "
            f"LANGUAGE sql VOLATILE AS $$ SELECT '{utc}Z'::timestamptz $$")
    market_time("2099-12-31T15:59:59.999")
    sql("UPDATE players SET x=7500,y=7500 WHERE id='bob'")
    sql("UPDATE economy SET daily_cap=1")
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "VALUES('rollover','bob','stone',8,'market-fixture')")
    old=quote("bob")
    assert old["tower_id"]=="tower_se" and old["market_day"]=="2099-12-31" and old["daily_cap"]==1
    last=dict(key=str(uuid.uuid4()),type="market.sell",expected_version=old["revision"],
              args=dict(batch_id="rollover",quantity=4,market_day=old["market_day"]))
    paid=api(base+"action","bob",last)
    sql("UPDATE economy SET daily_cap=5000")
    sql("UPDATE prices SET price=price+20 WHERE id=0")
    same=quote("bob")
    assert same["remaining"]==0 and same["daily_cap"]==1 and same["prices"]==old["prices"]
    market_time("2099-12-31T16:00:00.000")
    assert api(base+"action","bob",last)==paid
    stale=last|dict(key=str(uuid.uuid4()),expected_version=same["revision"])
    assert api(base+"action","bob",stale,(409,))["error"]["code"]=="MARKET_CHANGED"
    with cf.ThreadPoolExecutor(max_workers=3) as pool:
        views=list(pool.map(quote,["alice","bob","eve"]))
    new=views[1]
    assert all(v["market_day"]=="2100-01-01" and v["prices"]==new["prices"] for v in views)
    assert new["remaining"]==5000 and new["earned"]==0
    assert sum(p["doubled"] for p in new["prices"])==3
    def rice(q):
        p=next(p for p in q["prices"] if p["item"]=="crop:0")
        return p["price"]//(2 if p["doubled"] else 1)
    assert rice(new)==rice(old)+20
    assert sell("bob","rollover",4)["result"]["remaining_today"]==4999
    assert sql("SELECT count(*),sum(income),bool_and(day=(at AT TIME ZONE 'Asia/Shanghai')::date) "
               "FROM frontier_official_sales WHERE owner='bob' AND day>='2099-12-31'")=="2|2|t"
    print("F04-07: Shanghai midnight, snapshots, preview, stale quote and receipt replay passed")


def frontier_auction():
    base="/api/v2/game/"
    tower="tower_center"
    def state_of(user):
        return api(base+"state",user)
    def venue(user="alice"):
        return api(base+"market/venues/"+tower,user)
    def request(user,action,**args):
        return dict(type="market."+action,key=str(uuid.uuid4()),
                    expected_version=state_of(user)["revision"],args=dict(venue_id=tower)|args)
    def send(user,r,status=200):
        return api(base+"action",user,r,status)
    def fail(user,r,code,status=409):
        result=send(user,r,(status,))
        assert result["error"]["code"]==code,result
    def wallet(user,available,frozen):
        assert state_of(user)["wallet"]==dict(available_coins=available,frozen_coins=frozen)
        assert sql(f"SELECT sum(delta),sum(frozen_delta) FROM ledger WHERE player='{user}'")==f"{available}|{frozen}"
    def bid(user,order,version,amount):
        return request(user,"bid",order_id=order,order_version=version,amount=amount)
    def list_at(slot,batch,price=80,ends=None,status=200):
        if ends is None:
            ends=int(sql("SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint"))+420000
        return send("alice",request("alice","list",kind="auction",slot_id=slot,
            lots=[dict(batch_id=batch,quantity=1)],price=price,fee_bp=300,ends_at_ms=ends),status)
    def wait_for(check):
        for _ in range(45):
            if check():
                return
            time.sleep(.1)
        raise AssertionError("market worker timed out")

    api(base+"join","charlie",dict(key=str(uuid.uuid4()),world_id="bay",
        tower_id=tower,appearance_version="default"))
    slots=[send("alice",request("alice","rent",rent_coins=3))["result"]["slot_id"] for _ in range(3)]
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('stones','alice','stone',3,'seed'),('timber','alice','wood',1,'seed')")
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key,expires_at) VALUES "
        "('food','alice','crop:0',1,'seed',now()+interval '15 minutes')")
    assert "market.bid" in state_of("bob")["allowed_actions"]
    end=int(sql("SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint"))+600000
    sql(f"UPDATE frontier_market_slots SET expires_at=to_timestamp({end}/1000.0) WHERE id='{slots[0]}'")
    sql(f"UPDATE inventory_batches SET expires_at=to_timestamp({end}/1000.0) WHERE id='food'")
    assert list_at(slots[0],"food",ends=end+1,status=(409,))["error"]["code"]=="SLOT_UNAVAILABLE"
    assert list_at(slots[0],"food",ends=end,status=(409,))["error"]["code"]=="EXPIRED"
    sql("UPDATE inventory_batches SET expires_at=expires_at+interval '2 minutes' WHERE id='food'")
    order=list_at(slots[0],"food",ends=end)["result"]["order_id"]
    entry=venue("bob")["orders"][0]
    assert (entry["kind"],entry["highest_bid"],entry["min_bid"],entry["leading"])==("auction",None,80,False)
    fail("bob",request("bob","buy",order_id=order,order_version=1,max_coins=100),"ORDER_UNAVAILABLE")
    fail("alice",bid("alice",order,1,80),"INVALID_ARGUMENT",400)
    fail("bob",bid("bob",order,1,79),"BID_TOO_LOW")
    sql("UPDATE players SET x=2500,y=2500 WHERE id='bob'")
    fail("bob",bid("bob",order,1,80),"NOT_AT_VENUE",403)
    sql("UPDATE players SET x=5000,y=5000 WHERE id='bob'")
    first=bid("bob",order,1,80)
    accepted=send("bob",first)
    assert accepted["result"]["frozen_delta"]==80 and send("bob",first)==accepted
    assert venue("bob")["commitments"] == dict(occupied_slots=[], leading_until_ms=end)
    assert not venue("eve")["orders"][0]["has_bid"]
    wallet("bob",120,80)
    fail("eve",bid("eve",order,1,100),"VERSION_CONFLICT")
    fail("eve",bid("eve",order,2,80),"BID_TOO_LOW")
    send("eve",bid("eve",order,2,100))
    outbid = venue("bob")
    assert outbid["orders"][0]["has_bid"] and outbid["commitments"]["leading_until_ms"] is None
    wallet("bob",200,0)
    wallet("eve",100,100)
    increase=send("eve",bid("eve",order,3,110))
    assert increase["result"]["frozen_delta"]==10
    fail("charlie",bid("charlie",order,4,201),"INSUFFICIENT_FUNDS")
    fail("alice",request("alice","cancel",order_id=order,order_version=4),"ORDER_UNAVAILABLE")
    wallet("eve",90,110)
    wallet("charlie",200,0)
    wallet("alice",191,0)
    top=venue("eve")["orders"][0]
    assert top["leading"] and top["highest_bid"]==110 and top["min_bid"]==111 and top["order_version"]==4
    assert not venue("bob")["orders"][0]["leading"]
    assert sql("SELECT string_agg(amount::text,',' ORDER BY version) FROM frontier_market_bids")=="80,100,110"

    empty=list_at(slots[1],"timber")["result"]["order_id"]
    cancelled=list_at(slots[2],"stones")["result"]["order_id"]
    send("alice",request("alice","cancel",order_id=cancelled,order_version=1))
    raced=list_at(slots[2],"stones",price=25)["result"]["order_id"]
    barrier=threading.Barrier(2)
    def race(pair):
        barrier.wait()
        return send(*pair,(200,409))
    pending=[(u,bid(u,raced,1,25)) for u in ("bob","charlie")]
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        replies=list(pool.map(race,pending))
    assert sum(r["ok"] for r in replies)==1
    winner=next(u for (u,_),r in zip(pending,replies) if r["ok"])
    wallet(winner,175,25)
    sql(f"UPDATE frontier_market_orders SET listed_at=now()-interval '10 minutes',ends_at=now() WHERE id='{empty}'")
    late=send("bob",bid("bob",empty,1,80),(409,))
    assert late["error"]["code"] in ("EXPIRED","VERSION_CONFLICT","ORDER_CLOSED")
    wait_for(lambda:any(c["order_id"]==empty and c["status"]=="expired" for c in venue()["claims"]))
    assert sql(f"SELECT count(*) FROM frontier_market_bids WHERE order_id='{empty}'")=="0"

    stop()
    sql("UPDATE economy SET market_fee_bp=1000")
    # Simulate a five-minute outage, with perishables expiring two minutes after closing.
    sql(f"UPDATE frontier_market_orders SET listed_at=now()-interval '15 minutes',ends_at=now()-interval '5 minutes' "
        f"WHERE id IN ('{order}','{raced}')")
    sql(f"UPDATE frontier_market_slots SET started_at=now()-interval '1 day',"
        f"expires_at=(SELECT ends_at FROM frontier_market_orders WHERE id='{order}') WHERE id='{slots[0]}'")
    sql(f"UPDATE frontier_market_lots SET created_at=now()-interval '20 minutes',"
        f"expires_at=(SELECT ends_at+interval '2 minutes' FROM frontier_market_orders WHERE id='{order}') "
        f"WHERE order_id='{order}'")
    with socket.socket() as s:
        s.bind(("127.0.0.1",0))
        addr="127.0.0.1:"+str(s.getsockname()[1])
    other=sp.Popen([exe],env=dict(env,TOWN_ADDR=addr))
    try:
        start()
        wait_for(lambda:sql("SELECT count(*) FROM frontier_market_orders WHERE status='sold'")=="2")
        wait_for(lambda:sql(f"SELECT spoiled FROM frontier_market_lots WHERE order_id='{order}'")=="1")
        assert other.poll() is None
        wallet("alice",191+107+24,0)
        wallet("eve",90,0)
        wallet(winner,175,0)
        assert sql(f"SELECT buyer,highest_bid,fee_coins,closed_at=ends_at FROM frontier_market_orders WHERE id='{order}'")=="eve|110|3|t"
        assert sql(f"SELECT claimed,spoiled,spoiled_at=expires_at FROM frontier_market_lots WHERE order_id='{order}'")=="0|1|t"
        assert venue("eve")["claims"]==[]
        fail("eve",request("eve","claim",order_id=order,batch_id="food",quantity=1),"LOT_UNAVAILABLE")
        send(winner,request(winner,"claim",order_id=raced,batch_id="stones",quantity=1))
    finally:
        other.terminate()
        other.wait(timeout=5)
    stop()
    start()
    assert sql(f"SELECT count(*),sum(delta) FROM ledger WHERE key='market-sale:{order}'")=="1|107"
    assert sql("SELECT count(*),sum(frozen_delta) FROM ledger WHERE key LIKE 'auction-win:%'")=="2|-135"
    assert sql("SELECT sum(spoiled) FROM frontier_market_lots")=="1"
    assert sql("SELECT sum(balance) FROM players")==str(800-9-3-1)
    print("Frontier auctions: bids, refunds, concurrent leaders, two workers, outage, claims and spoilage passed")


def frontier_orders():
    base="/api/v2/game/"
    se="tower_se"
    def at(user,venue=se,status=200,suffix=""):
        return api(base+"market/venues/"+venue+suffix,user,status=status)
    def req(user,kind,**kw):
        return dict(key=str(uuid.uuid4()),type="market."+kind,
                    expected_version=api(base+"state",user)["revision"],args=dict(venue_id=se)|kw)
    def send(user,r,status=200):
        return api(base+"action",user,r,status)
    def fail(user,r,code,status=409):
        assert send(user,r,(status,))["error"]["code"]==code
    def ms():
        return int(sql("SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint"))
    def place(user,slot,lots,ends=None,status=200):
        return send(user,req(user,"list",slot_id=slot,lots=lots,price=100,fee_bp=300,
                             ends_at_ms=ms()+360_000 if ends is None else ends),status)
    def order_args(order):
        return dict(order_id=order,order_version=1)
    def relocate(user,x,y):
        sql(f"UPDATE players SET x={x},y={y} WHERE id='{user}'")
    def claim_req(user,order,batch="timber-a",quantity=4):
        return req(user,"claim",order_id=order,batch_id=batch,quantity=quantity)

    relocate("alice",7500,7500)
    slots=[send("alice",req("alice","rent",rent_coins=3))["result"]["slot_id"] for _ in range(2)]
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('timber-a','alice','wood',8,'test'),('timber-b','alice','wood',2,'test'),"
        "('cancel-wood','alice','wood',1,'test')")
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,expires_at,source_key) "
        "VALUES('rice','alice','crop:0',1,clock_timestamp()+interval '12 minutes','test')")
    first=place("alice",slots[0],[dict(batch_id="timber-a",quantity=4),dict(batch_id="timber-b",quantity=2)])["result"]["order_id"]
    assert sql("SELECT quantity FROM inventory_batches WHERE id='timber-a'")=="4"
    assert sql("SELECT count(*) FROM inventory_batches WHERE id='timber-b'")=="0"
    assert place("alice",slots[0],[dict(batch_id="cancel-wood",quantity=1)],status=(409,))["error"]["code"]=="SLOT_OCCUPIED"
    second=place("alice",slots[1],[dict(batch_id="cancel-wood",quantity=1)])["result"]["order_id"]
    page=at("alice",suffix="?limit=1")
    page2=at("alice",suffix="?limit=1&after="+page["next_after"])
    assert {page["orders"][0]["order_id"],page2["orders"][0]["order_id"]}=={first,second}
    assert {p["orders"][0]["order_id"]: p["orders"][0]["lot_count"] for p in (page,page2)} == {first:2,second:1}
    assert page["commitments"] == page2["commitments"] == dict(occupied_slots=sorted(slots),leading_until_ms=None)
    assert page2["next_after"] is None

    buy_args=order_args(first)|dict(max_coins=100)
    assert at("bob",status=(403,))["error"]["code"]=="NOT_AT_VENUE"
    center=at("bob",venue="tower_center")
    assert center["orders"]==[] and center["claims"]==[]
    fail("bob",req("bob","buy",**buy_args),"NOT_AT_VENUE",403)
    fail("bob",req("bob","buy",**(buy_args|dict(venue_id="tower_center"))),"ORDER_UNAVAILABLE")
    relocate("bob",5100,5100)
    fail("bob",req("bob","buy",**buy_args),"NOT_AT_VENUE",403)
    api("/api/v1/game/market","bob",status=426)
    api("/api/v1/game/action","bob",dict(type="buy"),426)
    relocate("bob",7500,7500)
    relocate("eve",7500,7500)
    fail("bob",req("bob","cancel",**order_args(second)),"ORDER_UNAVAILABLE")
    fail("bob",req("bob","buy",**(buy_args|dict(max_coins=99))),"PRICE_CHANGED")
    fail("bob",req("bob","buy",**(buy_args|dict(order_version=2))),"PRICE_CHANGED")
    fail("alice",req("alice","buy",**buy_args),"INVALID_ARGUMENT",400)
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT owner||'-fill-'||i,owner,'stone',1,'test' FROM (VALUES('bob'),('eve')) p(owner),generate_series(1,100) i")
    # Existing orders keep the fee quoted when listed.
    sql("UPDATE economy SET market_fee_bp=500")
    barrier=threading.Barrier(2)
    requests=[(u,req(u,"buy",**buy_args)) for u in ("bob","eve")]
    def race(pair):
        barrier.wait()
        return send(*pair,(200,409))
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        replies=list(pool.map(race,requests))
    assert sum(r["ok"] for r in replies)==1
    winner=next(i for i,r in enumerate(replies) if r["ok"])
    user,pending=requests[winner]
    loser=requests[1-winner][0]
    sold=replies[winner]
    assert replies[1-winner]["error"]["code"]=="ORDER_CLOSED"
    assert (sold["result"]["price"],sold["result"]["fee_coins"],sold["result"]["seller_income"])==(100,3,97)
    assert send(user,pending)==sold
    assert sql("SELECT string_agg(id||':'||balance,',' ORDER BY id) FROM players")==f"alice:291,bob:{100 if user=='bob' else 200},eve:{100 if user=='eve' else 200}"
    assert at(loser)["claims"]==[] and len(at(user)["claims"])==1
    def pickup(owner):
        return next((t for t in api(base+"tasks",owner)["tasks"]
                     if t["kind"]=="market_pickup" and t["id"]==first), None)
    assert pickup(loser) is None and pickup("alice") is None
    assert pickup(user)["details"]["quantity"]==6
    fail(loser,claim_req(loser,first),"ORDER_UNAVAILABLE")
    claim=claim_req(user,first)
    fail(user,claim,"NO_SPACE")
    assert at(user)["claims"][0]["lots"][0]["quantity"]==4
    relocate(user,5000,5000)
    fail(user,claim_req(user,first),"NOT_AT_VENUE",403)
    assert at(user,"tower_center")["claims"]==[]
    relocate(user,7500,7500)
    sql(f"DELETE FROM inventory_batches WHERE id IN ('{user}-fill-1','{user}-fill-2','{user}-fill-3')")
    half=claim_req(user,first,quantity=2)
    received=send(user,half)
    assert received["result"]["remaining"]==2 and send(user,half)==received
    assert pickup(user)["details"]["quantity"]==4
    send(user,claim_req(user,first,quantity=2))
    send(user,claim_req(user,first,"timber-b",2))
    assert at(user)["claims"]==[]
    assert pickup(user) is None
    fail(user,claim_req(user,first),"LOT_UNAVAILABLE")
    assert sql(f"SELECT sum(quantity) FROM inventory_batches WHERE owner='{user}' AND item='wood'")=="6"
    assert sql("SELECT count(*) FROM players p WHERE balance<>(SELECT sum(delta) FROM ledger WHERE player=p.id)")=="0"

    cancel=req("alice","cancel",**order_args(second))
    cancelled=send("alice",cancel)
    assert send("alice",cancel)==cancelled
    send("alice",claim_req("alice",second,"cancel-wood",1))
    sql("UPDATE economy SET market_fee_bp=300")
    ends=ms()+360_000
    sql(f"UPDATE frontier_market_slots SET expires_at=to_timestamp({ends}/1000.0) WHERE id='{slots[0]}'")
    rice=[dict(batch_id="rice",quantity=1)]
    assert place("alice",slots[0],rice,ends+1,(409,))["error"]["code"]=="SLOT_UNAVAILABLE"
    sql(f"UPDATE inventory_batches SET expires_at=to_timestamp({ends}/1000.0) WHERE id='rice'")
    assert place("alice",slots[0],rice,ends,(409,))["error"]["code"]=="EXPIRED"
    sql(f"UPDATE inventory_batches SET expires_at=to_timestamp({ends}/1000.0)+interval '2 minutes' WHERE id='rice'")
    third=place("alice",slots[0],rice,ends)["result"]["order_id"]
    stop()
    sql(f"UPDATE frontier_market_orders SET listed_at=now()-interval '10 minutes',ends_at=now()-interval '1 minute' WHERE id='{third}'")
    sql(f"UPDATE frontier_market_slots SET started_at=now()-interval '24 hours',expires_at=(SELECT ends_at FROM frontier_market_orders WHERE id='{third}') WHERE id='{slots[0]}'")
    start()
    for _ in range(30):
        if at("alice")["claims"]:
            break
        time.sleep(.1)
    assert at("alice")["claims"][0]["status"]=="expired"
    assert at("alice")["active_slots"]==1 and at("alice")["orders"]==[]
    assert sql(f"SELECT closed_at=ends_at FROM frontier_market_orders WHERE id='{third}'")=="t"
    send("alice",claim_req("alice",third,"rice",1))

    # Two opposite trades touch the same wallet rows; neither should deadlock.
    slot=send(loser,req(loser,"rent",rent_coins=3))["result"]["slot_id"]
    alice_order=place("alice",slots[1],[dict(batch_id="timber-a",quantity=4)])["result"]["order_id"]
    other_order=place(loser,slot,[dict(batch_id=loser+"-fill-1",quantity=1)])["result"]["order_id"]
    barrier=threading.Barrier(2)
    cross=[(u,req(u,"buy",**order_args(o),max_coins=100)) for u,o in [(loser,alice_order),("alice",other_order)]]
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        crossed=list(pool.map(race,cross))
    assert sum(r["ok"] for r in crossed)==1
    failed=next(i for i,r in enumerate(crossed) if not r["ok"])
    assert crossed[failed]["error"]["code"]=="VERSION_CONFLICT"
    u,old=cross[failed]
    send(u,req(u,"buy",**{k:v for k,v in old["args"].items() if k!="venue_id"}))
    assert sql("SELECT count(*) FROM players p WHERE balance<>(SELECT sum(delta) FROM ledger WHERE player=p.id)")=="0"
    print("Frontier fixed orders: escrow, concurrent purchases and crossed buys, fees, claims, cancellation and restart passed")


def frontier_slots():
    from datetime import datetime, timedelta

    base="/api/v2/game/"
    center,nw="tower_center","tower_nw"
    def venue(tower=center,user="alice",status=200):
        return api(base+"market/venues/"+tower,user,status=status)
    def request(q,kind="rent",**args):
        return dict(key=str(uuid.uuid4()),type="market."+kind,expected_version=q["revision"],
                    args=dict(venue_id=q["venue_id"],rent_coins=q["rent_coins"])|args)
    def act(req,status=200,user="alice"):
        return api(base+"action",user,req,status)
    def error(req,code,status=409,user="alice"):
        assert act(req,(status,),user)["error"]["code"]==code
    def move(tower):
        s=api(base+"state")
        api(base+"action",data=dict(key=str(uuid.uuid4()),type="move.teleport",
            expected_version=s["revision"],args=dict(mode="tower",target_id=tower)))

    q=venue()
    assert (q["active_slots"],q["slots"],q["rent_coins"],q["slot_limit"],q["rent_hours"])==(0,[],3,3,24)
    assert "market.rent" in api(base+"state")["allowed_actions"]
    error(request(q,venue_id=nw),"NOT_AT_VENUE",403)
    assert venue(nw,status=(403,))["error"]["code"]=="NOT_AT_VENUE"
    sql("UPDATE players SET x=5015 WHERE id='alice'")
    assert venue(status=(403,))["error"]["code"]=="NOT_AT_VENUE"
    error(request(q),"NOT_AT_VENUE",403)
    assert "market.rent" not in api(base+"state")["allowed_actions"]
    sql("UPDATE players SET x=4985,y=5014 WHERE id='alice'")
    error(request(q,rent_coins=4),"PRICE_CHANGED")
    first=act(request(venue()))["result"]
    second=act(request(venue()))["result"]
    q=venue()
    assert q["active_slots"]==2 and len(q["slots"])==2

    barrier=threading.Barrier(2)
    pending=[request(q),request(q)]
    def rent_next(req):
        barrier.wait()
        return act(req,(200,409))
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        replies=list(pool.map(rent_next,pending))
    assert sorted([r["ok"] for r in replies])==[False,True]
    winner=next(i for i,r in enumerate(replies) if r["ok"])
    assert replies[1-winner]["error"]["code"]=="VERSION_CONFLICT"
    assert act(pending[winner])==replies[winner]
    assert replies[winner]["result"]["balance"]==191
    assert venue()["active_slots"]==3
    assert venue(user="bob")["slots"]==[]
    error(request(venue(user="bob"),"renew",slot_id=first["slot_id"]),"SLOT_UNAVAILABLE",user="bob")

    move(nw)
    q=venue(nw)
    assert q["active_slots"]==3 and q["slots"]==[]
    error(request(q),"CAP_REACHED")
    error(request(q,"renew",slot_id=first["slot_id"]),"SLOT_UNAVAILABLE")
    assert venue(status=(403,))["error"]["code"]=="NOT_AT_VENUE"
    move(center)
    renewal=request(venue(),"renew",slot_id=first["slot_id"])
    renewed=act(renewal)
    assert renewed["result"]["balance"]==188 and act(renewal)==renewed
    timestamp=datetime.fromisoformat
    assert timestamp(renewed["result"]["expires_at"])-timestamp(first["expires_at"])==timedelta(hours=24)

    slot=second["slot_id"]
    sql(f"UPDATE frontier_market_slots SET started_at=now()-interval '24 hours',expires_at=now() WHERE id='{slot}'")
    assert venue()["active_slots"]==2
    error(request(venue(),"renew",slot_id=slot),"SLOT_UNAVAILABLE")
    move(nw)
    new=act(request(venue(nw)))["result"]
    assert new["balance"]==185 and new["slot_id"]!=slot
    stop()
    start()
    q=venue(nw)
    assert q["active_slots"]==3 and q["slots"]==[dict(slot_id=new["slot_id"],expires_at=new["expires_at"])]
    assert sql("SELECT count(*) FROM ledger WHERE player='alice' AND delta=-3")=="5"
    assert sql("SELECT balance=(SELECT sum(delta) FROM ledger WHERE player='alice') FROM players WHERE id='alice'")=="t"

    # A configured fee can change; a failed charge must roll back the provisional slot.
    sql("UPDATE economy SET tower_rent_coins=201 WHERE singleton")
    q=venue(user="bob")
    assert q["rent_coins"]==201
    error(request(q,rent_coins=3),"PRICE_CHANGED",user="bob")
    error(request(q),"INSUFFICIENT_FUNDS",user="bob")
    after=venue(user="bob")
    assert after["revision"]==q["revision"] and after["active_slots"]==0
    assert sql("SELECT count(*) FROM frontier_market_slots WHERE owner='bob'")=="0"
    assert sql("SELECT balance FROM players WHERE id='bob'")=="200"
    print("Frontier F04-02: venue-scoped leasing, global cap, concurrency, renewal, expiry and restart passed")


def frontier_travel():
    base = "/api/v2/game/"
    def act(rev, kind, status=200, **args):
        r = api(base+"action",data=dict(key=str(uuid.uuid4()),expected_version=rev,
                type="move."+kind,args=args), status=status)
        if status == 200:
            return r["result"]

    def chunk(cx,cy,epoch,status=200,world="bay"):
        return api(f"/api/v2/worlds/{world}/chunks/{cx}/{cy}?view_epoch={epoch}",status=status)

    s = api(base+"state")
    first = s["view_epoch"]
    assert set(s["weather"]) == {"current","next","changes_at"}
    c = chunk(20,20,first)
    assert c["origin_x"] == -2600 and c["tiles"][100*120+100] == 5
    assert [r["id"] for r in c["residents"]] == ["bob"]
    chunk(18,20,first,403)
    chunk(20,20,first,403,"closed")
    act(s["revision"],"step",400,dx=1,dy=1)
    r = act(s["revision"],"step",dx=1,dy=0)
    assert r["x"] == -2499 and r["view_epoch"] == first
    act(s["revision"],"step",409,dx=0,dy=1)
    act(r["revision"],"teleport",409,mode="home")
    r = act(r["revision"],"teleport",mode="tower",target_id="tower_center")
    assert r["tower_ready_at"] is None and r["window"]["min_cx"] == 40
    chunk(20,20,first,403)
    chunk(40,40,first,403)
    assert chunk(41,41,r["view_epoch"])["residents"] == []
    for dest in ["tower_ne","tower_se","tower_sw","tower_center"]:
        r = act(r["revision"],"teleport",mode="tower",target_id=dest)
        assert r["tower_id"] == dest and r["tower_ready_at"] is None
    sql("UPDATE players SET x=9999,y=9999,view_epoch=view_epoch+1 WHERE id='alice'")
    s = api(base+"state")
    edge = chunk(83,83,s["view_epoch"])
    assert (edge["width"],edge["height"],len(edge["tiles"])) == (40,40,1600)
    chunk(79,83,s["view_epoch"],403)
    chunk(84,83,s["view_epoch"],403)
    r = act(s["revision"],"teleport",mode="tower",target_id="tower_se")
    due = r["tower_ready_at"]
    assert due and api(base+"travel")["cooldowns"]["home_ready_at"] is None
    r = act(r["revision"],"teleport",mode="tower",target_id="tower_nw")
    assert r["tower_ready_at"] == due
    sql("UPDATE players SET x=2515 WHERE id='alice'")
    stop()
    start()
    assert api(base+"travel")["cooldowns"]["tower_ready_at"] == due
    act(r["revision"],"teleport",429,mode="tower",target_id="tower_ne")
    print("Frontier F02: visibility, movement, cross-tower transit, cooldown and restart passed")


def frontier_facilities():
    base = "/api/v2/game/"
    sql("INSERT INTO frontier_villages(id,world_id,name,x,y,mayor) VALUES "
        "('facility-test','bay','Village',5300,5300,'alice'); "
        "INSERT INTO frontier_village_members VALUES ('alice','facility-test'),('bob','facility-test'); "
        "UPDATE players SET x=5300,y=5300; "
        "INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5298,5338) x,generate_series(5298,5310) y; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('wood-facility','alice','wood',100,'test'),('stone-facility','alice','stone',50,'test')")

    def act(user, kind, args, error=None):
        revision = api(base+"state", user)["revision"]
        req = dict(type="village."+kind, args=args, key=str(uuid.uuid4()), expected_version=revision)
        if error:
            assert api(base+"action", user, req, (409,))["error"]["code"] == error
        else:
            return api(base+"action", user, req)["result"]

    notice = dict(title="Town notice", body="Meet at the plaza")
    meeting = dict(kind="meeting",x=300,y=300)
    act("bob","facility.build",meeting,"NO_PERMISSION")
    act("alice","facility.announce",notice,"FACILITY_UNAVAILABLE")
    act("alice","market.donate",dict(item="wood",quantity=100))
    act("alice","facility.build",meeting,"INSUFFICIENT_MATERIALS")
    assert sql("SELECT quantity FROM frontier_village_market_materials WHERE item='wood'")=="100"
    act("alice","market.donate",dict(item="stone",quantity=50))
    assert act("alice","facility.build",meeting)["buildings"][0]["level"]==0
    act("alice","market.build",dict(x=300,y=300),"SITE_OCCUPIED")
    act("alice","facility.build",dict(kind="granary",x=300,y=300),"SITE_OCCUPIED")
    act("alice","facility.announce",notice,"FACILITY_UNAVAILABLE")
    for kind,x in (("plaza",5310),("granary",5321)):
        sql(f"UPDATE players SET x={x} WHERE id='alice'")
        act("alice","facility.build",dict(kind=kind,x=x-5000,y=300))
    sql("UPDATE frontier_village_facilities SET opened_at=now(),ready_at=now(); "
        "UPDATE players SET x=5300 WHERE id='alice'")
    act("bob","facility.announce",notice,"NO_PERMISSION")
    act("alice","facility.announce",notice)
    act("alice","facility.upgrade",dict(kind="meeting"))
    stop()
    start()
    facilities=api(base+"village","bob")["village"]["facilities"]
    assert {(b["kind"],b["size"],b["level"],b["target_level"]) for b in facilities["buildings"]} == {
        ("meeting",6,1,2),("plaza",8,1,1),("granary",6,1,1)}
    assert [a["title"] for a in facilities["announcements"]]==[notice["title"]]
    assert sql("SELECT count(*) FROM facility_land('bay',5300,5300,5339,5307) WHERE facility IS NOT NULL")=="136"
    sql("UPDATE players SET x=5321,y=5300 WHERE id IN ('alice','bob','eve'); "
        "INSERT INTO inventory_batches(id,owner,item,quantity,expires_at,source_key) "
        "VALUES('food-granary','alice','crop:0',8,now()+interval '1 hour','test')")
    act("eve","granary.deposit",dict(batch_id="food-granary",quantity=1),"NO_VILLAGE")
    act("bob","granary.deposit",dict(batch_id="food-granary",quantity=1),"BATCH_UNAVAILABLE")
    stock=act("alice","granary.deposit",dict(batch_id="food-granary",quantity=7))["batch_id"]
    args=dict(batch_id=stock,quantity=3)
    act("bob","granary.withdraw",args,"GRANT_REQUIRED")
    grant=dict(resident="bob",item="crop:0",quantity=4)
    act("bob","granary.grant",grant,"NO_PERMISSION")
    act("alice","granary.grant",grant)
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'full-'||n,'bob','wood',1,'fixture' FROM generate_series(1,100) n")
    act("bob","granary.withdraw",args,"INVENTORY_FULL")
    observed=api(base+"village","bob")["village"]["granary"]
    assert observed["capacity"]==100 and observed["stock"][0]["remaining"]==7
    assert observed["allowances"][0]["remaining"]==4
    sql("DELETE FROM inventory_batches WHERE owner='bob' AND source_key='fixture'")
    req=dict(type="village.granary.withdraw",args=args,key=str(uuid.uuid4()),
             expected_version=api(base+"state","bob")["revision"])
    receipt=api(base+"action","bob",req)
    assert api(base+"action","bob",req)==receipt
    item=receipt["result"]["batch_id"]
    assert sql(f"SELECT a.expires_at=b.expires_at AND a.created_at=b.created_at FROM inventory_batches a,"
               f"frontier_granary_batches b WHERE a.id='{item}' AND b.id='{stock}'")=="t"
    assert sql("SELECT count(*) FROM frontier_granary_log")=="3"
    assert sql("SELECT remaining FROM frontier_granary_grants")=="1"
    sql(f"UPDATE frontier_granary_batches SET created_at=now()-interval '2 hours',"
        f"expires_at=now()-interval '1 hour' WHERE id='{stock}'")
    act("bob","granary.withdraw",dict(batch_id=stock,quantity=1),"BATCH_UNAVAILABLE")
    assert api(base+"village","bob")["village"]["granary"]["stock"]==[]
    sql("UPDATE players SET x=5330 WHERE id='bob'")
    assert api(base+"village","bob")["village"]["granary"] is None
    act("bob","granary.withdraw",dict(batch_id=stock,quantity=1),"NOT_AT_GRANARY")
    destination = dict(mode="village",target_id="facility-test")

    def move(user,args,status=200):
        req=dict(type="move.teleport",args=args,key=str(uuid.uuid4()),
                 expected_version=api(base+"state",user)["revision"])
        return api(base+"action",user,req,(status,))

    assert move("bob",destination,409)["error"]["code"]=="NOT_AT_TOWER"
    sql("UPDATE players SET x=5000,y=5000,tower_ready_at=now()+interval '1 hour',"
        "home_ready_at=now()+interval '30 minutes' WHERE id IN ('bob','eve'); "
        "UPDATE frontier_village_facilities SET ready_at=now()+interval '1 minute',"
        "opened_at=now()+interval '1 minute' WHERE kind='plaza'")
    act("alice","travel.configure",dict(mode="public"),"FACILITY_UNAVAILABLE")
    assert api(base+"travel","eve")["villages"]==[]
    assert move("eve",destination,409)["error"]["code"]=="VILLAGE_TRAVEL_DENIED"
    before=api(base+"state","bob")
    arrived=move("bob",destination)["result"]
    assert arrived["view_epoch"]==before["view_epoch"]+1
    assert api(base+"state","bob")["cooldowns"]==before["cooldowns"]
    assert api(base+"travel","bob")["villages"]==[]
    assert move("bob",dict(mode="tower",target_id="tower_center"),429)["error"]["code"]=="COOLDOWN"
    assert sql("SELECT count(*) FROM frontier_villages WHERE entry_x IS NOT NULL")=="1"
    sql("UPDATE frontier_village_facilities SET opened_at=now(),ready_at=now() WHERE kind='plaza'")
    act("bob","travel.configure",dict(mode="public"),"NO_PERMISSION")
    act("alice","travel.configure",dict(mode="invite"))
    assert move("eve",destination,409)["error"]["code"]=="VILLAGE_TRAVEL_DENIED"
    act("alice","travel.invite",dict(resident="eve",allowed=True))
    assert [v["id"] for v in api(base+"travel","eve")["villages"]]==["facility-test"]
    arrived=move("eve",destination)["result"]
    assert (arrived["x"],arrived["y"])==(313,303)
    sql("UPDATE players SET x=5000,y=5000 WHERE id='eve'")
    act("alice","travel.invite",dict(resident="eve",allowed=False))
    assert move("eve",destination,409)["error"]["code"]=="VILLAGE_TRAVEL_DENIED"
    act("alice","travel.configure",dict(mode="public"))
    stop()
    start()
    assert api(base+"travel","eve")["villages"][0]["visit_mode"]=="public"
    move("eve",destination)
    print("Village travel passed: tower origin, private entry, public and invited visitors, cooldowns and restart")
    proposal=dict(title="Extend harvest hours",body="Proposed schedule",hours=1)
    act("alice","meeting.propose",proposal,"FACILITY_UNAVAILABLE")
    sql("UPDATE frontier_village_facilities SET ready_at=now() WHERE kind='meeting'")
    motion=act("bob","meeting.propose",proposal)
    assert motion["electorate"]==2
    mid=motion["id"]
    act("alice","meeting.propose",proposal,"MEETING_FULL")
    act("eve","meeting.vote",dict(id=mid,approve=True),"NO_VILLAGE")
    sql("INSERT INTO frontier_village_members VALUES('eve','facility-test')")
    act("eve","meeting.vote",dict(id=mid,approve=True),"BALLOT_UNAVAILABLE")
    act("bob","meeting.vote",dict(id=mid,approve=True))
    act("bob","meeting.vote",dict(id=mid,approve=False),"ALREADY_VOTED")
    act("bob","meeting.cancel",dict(id=mid),"CANNOT_CANCEL")
    act("alice","meeting.vote",dict(id=mid,approve=True))
    sql(f"UPDATE frontier_village_motions SET created_at=now()-interval '2 hours',"
        f"closes_at=now()-interval '1 hour' WHERE id='{mid}'")
    second=act("alice","meeting.propose",proposal)["id"]
    act("alice","meeting.cancel",dict(id=second))
    act("eve","meeting.vote",dict(id=second,approve=False),"MOTION_CLOSED")
    stop()
    start()
    motions={m["id"]:m for m in api(base+"village","bob")["village"]["motions"]}
    assert (motions[mid]["status"],motions[mid]["electorate"],motions[mid]["yes"],motions[mid]["my_vote"]) == ("passed",2,2,True)
    assert motions[second]["status"]=="cancelled"
    print("Village meeting passed: level gate, electorate snapshot, one ballot, cancellation and restart")
    sql("UPDATE frontier_village_facilities SET ready_at=date_trunc('milliseconds',now())+interval '3 hours' "
        "WHERE kind='meeting'; UPDATE players SET x=5305,y=5300,last_move=0 WHERE id='bob'")
    due=int(sql("SELECT floor(extract(epoch FROM ready_at)*1000)::bigint FROM frontier_village_facilities WHERE kind='meeting'"))
    began=due-14_400_000

    def construction_time(ms):
        sql("CREATE OR REPLACE FUNCTION construction_ms() RETURNS bigint LANGUAGE sql VOLATILE "
            f"AS $$ SELECT {ms}::bigint $$")

    construction_time(began+3_600_000)
    act("eve","project.assist",dict(kind="meeting"),"NOT_AT_SITE")
    helping=act("bob","project.assist",dict(kind="meeting"))
    assert helping["effective_rate_percent"]==160
    assert helping["finish_at_ms"]==began+10_350_000
    assert api(base+"state","bob")["work"]["work_id"]==helping["work_id"]
    act("bob","project.assist",dict(kind="meeting"),"WORK_BUSY")
    construction_time(began+7_200_000)
    sql("UPDATE players SET x=5306,y=5300,last_move=0 WHERE id='bob'")
    req=dict(type="move.step",args=dict(dx=1,dy=0),key=str(uuid.uuid4()),
             expected_version=api(base+"state","bob")["revision"])
    api(base+"action","bob",req)
    assert api(base+"state","bob")["work"] is None
    assert sql("SELECT worked_ms FROM gathering_skills WHERE owner='bob' AND profession='building'")=="3600000"
    sql("UPDATE players SET x=5305 WHERE id='bob'")
    again=act("bob","project.assist",dict(kind="meeting"))
    construction_time(again["finish_at_ms"]+3_600_000)
    stop()
    start()
    assert api(base+"state","bob")["work"] is None
    assert sql("SELECT remaining FROM frontier_public_projects")=="0"
    assert sql("SELECT worked_ms FROM gathering_skills WHERE owner='bob' AND profession='building'")=="6750000"
    print("Public works passed: shared job slot, time segments, departure, restart and exact experience")
    print("Village facilities passed: shared stock, permissions, occupancy, upgrade and restart")


def frontier_village_market():
    base = "/api/v2/game/"
    venue = "village-market-test"

    def act(user, kind, args, error=None, status=409):
        revision = api(base+"state", user)["revision"]
        request = dict(type=kind, args=args, key=str(uuid.uuid4()), expected_version=revision)
        if error:
            assert api(base+"action", user, request, (status,))["error"]["code"] == error
        else:
            return api(base+"action", user, request)["result"]

    def listing(user, market=venue, error=None, **extra):
        ends = int(sql("SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint"))+360_000
        return act(user, "market.list", dict(venue_id=market, lots=[dict(batch_id="goods-"+user, quantity=1)],
                   price=100, fee_bp=300, ends_at_ms=ends)|extra, error)

    def view(user, market=venue, status=200):
        return api(base+"market/venues/"+market, user, status=status)

    sql("INSERT INTO frontier_villages(id,world_id,name,x,y,mayor) VALUES "
        "('village-market-test','bay','Village',5300,5300,'alice'),"
        "('other-market','bay','Other',5500,5500,'eve'); "
        "INSERT INTO frontier_village_members VALUES ('alice','village-market-test'),('bob','village-market-test'); "
        "UPDATE players SET x=5300,y=5300,balance=1000; "
        "INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5299,5308) x,generate_series(5299,5306) y; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('goods-alice','alice','wood',120,'test'),('rocks','bob','stone',40,'test'),"
        "('goods-bob','bob','wood',4,'test'),('goods-eve','eve','wood',4,'test')")
    act("bob", "village.market.build", dict(x=300,y=300), "NO_PERMISSION")
    act("alice", "village.market.build", dict(x=300,y=300), "INSUFFICIENT_MATERIALS")
    act("alice", "village.market.donate", dict(item="wood",quantity=60))
    act("bob", "village.market.donate", dict(item="stone",quantity=30))
    building = act("alice","village.market.build",dict(x=300,y=300))["building"]
    assert (building["width"],building["height"],building["open"]) == (8,6,False)
    view("alice",status=403)
    sql("UPDATE frontier_village_markets SET opened_at=now()-interval '1 second',ready_at=now()-interval '1 second'; "
        "INSERT INTO frontier_village_markets(village,world_id,x,y,ready_at,opened_at) "
        "VALUES('other-market','bay',5500,5500,now(),now())")
    assert view("alice")["stall_capacity"]==8 and view("eve")["member"] is False
    assert api(base+"state")["location"]["market_venue_id"]==venue
    listing("eve",error="VILLAGE_MEMBERS_ONLY")
    fixed = listing("alice")["order_id"]
    listing("alice",error="SLOT_OCCUPIED")
    auction = listing("bob",kind="auction")["order_id"]
    act("eve","market.bid",dict(venue_id=venue,order_id=auction,order_version=1,amount=100))
    act("alice","village.market.upgrade",{})
    assert view("alice")["stall_capacity"]==8
    sql("UPDATE frontier_village_markets SET ready_at=now() WHERE village='village-market-test'; "
        "UPDATE players SET x=5500,y=5500 WHERE id='eve'")
    assert view("eve","other-market")["orders"]==[]
    act("eve","market.buy",dict(venue_id=venue,order_id=fixed,order_version=1,max_coins=100),"NOT_AT_VENUE",403)
    act("eve","market.buy",dict(venue_id="other-market",order_id=fixed,order_version=1,max_coins=100),"ORDER_UNAVAILABLE")
    sql("UPDATE players SET x=5307,y=5305 WHERE id='eve'; "
        "UPDATE frontier_villages SET created_at=clock_timestamp()-interval '96 hours' WHERE id='village-market-test'")
    assert view("alice")["paused"] and view("alice")["stall_capacity"]==16
    listing("alice",error="VILLAGE_IN_ARREARS")
    act("eve","market.buy",dict(venue_id=venue,order_id=fixed,order_version=1,max_coins=100))
    act("eve","market.claim",dict(venue_id=venue,order_id=fixed,batch_id="goods-alice",quantity=1))
    sql(f"UPDATE frontier_market_orders SET ends_at=clock_timestamp()-interval '1 second',listed_at=clock_timestamp()-interval '1 hour' WHERE id='{auction}'")
    stop()
    start()
    for _ in range(40):
        if sql(f"SELECT status FROM frontier_market_orders WHERE id='{auction}'")=="sold":
            break
        time.sleep(.25)
    act("eve","market.claim",dict(venue_id=venue,order_id=auction,batch_id="goods-bob",quantity=1))
    assert sql("SELECT count(*),sum(treasury_coins),sum(retired_coins) FROM frontier_village_market_fees")=="2|2|4"
    assert sql("SELECT treasury FROM frontier_villages WHERE id='village-market-test'")=="2"
    sql("UPDATE players SET x=5000,y=5000 WHERE id='alice'")
    slot = act("alice","market.rent",dict(venue_id="tower_center",rent_coins=3))["slot_id"]
    assert view("alice","tower_center")["active_slots"]==1
    listing("alice","tower_center",slot_id=slot)
    act("alice","village.donate",dict(amount=58))
    sql("UPDATE players SET x=5300,y=5300 WHERE id='alice'")
    assert view("alice")["paused"] is False
    third=listing("alice")["order_id"]
    act("alice","market.cancel",dict(venue_id=venue,order_id=third,order_version=1))
    act("alice","market.claim",dict(venue_id=venue,order_id=third,batch_id="goods-alice",quantity=1))
    print("Village market passed: construction, isolation, local trades, treasury, arrears, restart and tower separation")


def frontier_village():
    base = "/api/v2/game/"
    api(base+"join","charlie",dict(key=str(uuid.uuid4()),world_id="bay",
        tower_id="tower_center",appearance_version="default"))
    sql("UPDATE players SET x=5300,y=5300,balance=1500; "
        "UPDATE players SET x=5280 WHERE id='bob'; UPDATE players SET x=5320 WHERE id='eve'")

    def act(user, kind, status=200, **args):
        revision = api(base+"state",user)["revision"]
        req = dict(type="village."+kind,args=args,key=str(uuid.uuid4()),expected_version=revision)
        out = api(base+"action",user,req,(status,))
        if status == 200:
            assert api(base+"action",user,req) == out
            return out["result"]
        return out["error"]["code"]

    def propose():
        return act("alice","propose",name="河湾",founders=dict(alice=1000,bob=1000,eve=1000))["id"]

    # The nearest footprint cell is initially 321 tiles from the center.
    sql("INSERT INTO frontier_homes(owner,world_id,cx,cy,door_x,door_y) VALUES "
        "('charlie','bay',5624,5300,5624,5303),('bob','bay',5280,5300,5280,5303)")
    first = propose()
    assert api(base+"village","charlie")["proposals"] == []
    act("bob","vote",id=first,approve=True)
    act("eve","vote",id=first,approve=True)
    sql("UPDATE frontier_homes SET cx=5623 WHERE owner='charlie'")
    assert act("alice","commit",409,id=first) == "CONSENT_CHANGED"
    assert sql("SELECT sum(balance) FROM players") == "6000"
    act("alice","cancel",id=first)
    second = propose()
    assert api(base+"village","charlie")["proposals"][0]["id"] == second
    act("charlie","vote",id=second,approve=False)
    assert act("alice","commit",409,id=second) == "NO_PROPOSAL"
    third = propose()
    for who in ("bob","eve","charlie"):
        act(who,"vote",id=third,approve=True)
    sql("UPDATE players SET x=5321 WHERE id='eve'")
    assert act("alice","commit",409,id=third) == "CONSENT_REQUIRED"
    assert sql("SELECT sum(balance) FROM players") == "6000"
    sql("UPDATE players SET x=5320 WHERE id='eve'; UPDATE players SET balance=999 WHERE id='eve'")
    assert act("alice","commit",409,id=third) == "INSUFFICIENT_FUNDS"
    assert sql("SELECT count(*) FROM ledger WHERE key LIKE 'village:%:founding'") == "0"
    sql("UPDATE players SET balance=1500 WHERE id='eve'")
    assert act("alice","commit",id=third)["size"] == 80
    assert sql("SELECT sum(balance) FROM players") == "3000"
    assert sql("SELECT count(*) FROM frontier_villages WHERE entry_x IS NOT NULL")=="1"
    assert sql("SELECT count(*) FROM ledger WHERE key LIKE 'village:%:founding'") == "3"
    assert api(base+"state","charlie")["village"]["population"] == 1
    sql("INSERT INTO home_rentals(id,owner,tenant,start_ms,end_ms,total,due_ms,bound) "
        "SELECT 'village-fixture','charlie','bob',ms,ms+86400000,0,ms+86400000,true "
        "FROM (SELECT rental_ms() ms) t")
    assert api(base+"state","bob")["village"]["population"] == 0
    api(base+"action","bob",dict(type="rental.bind",key=str(uuid.uuid4()),
        expected_version=api(base+"state","bob")["revision"],args=dict(bound=False)))
    assert api(base+"state","bob")["village"]["population"] == 1
    print("F07 founding: boundary consent, distance, atomic funding and residence population passed")

    def build(user, kind, status=200, **args):
        req = dict(type="home."+kind, args=args, key=str(uuid.uuid4()),
                   expected_version=api(base+"state",user)["revision"])
        return api(base+"action",user,req,(status,))

    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5305,5345) x,generate_series(5305,5345) y; "
        "UPDATE players SET x=5310,y=5310 WHERE id IN ('alice','eve')")
    assert build("eve","build",409,cx=310,cy=310)["error"]["code"] == "PERMIT_REQUIRED"
    assert act("eve","permit.request",409,purpose="build",x1=335,y1=307,x2=340,y2=312,door_x=338) == "NOT_AT_SITE"
    sql("UPDATE players SET x=5338 WHERE id='eve'")
    assert act("eve","permit.request",409,purpose="build",x1=335,y1=307,x2=340,y2=312,door_x=338) == "VILLAGE_BOUNDARY"
    sql("UPDATE players SET x=5310 WHERE id='eve'")
    permit = act("eve","permit.request",purpose="build",x1=307,y1=307,x2=312,y2=312,door_x=310)["id"]
    assert act("bob","permit.review",409,id=permit,approve=True) == "NO_PERMIT"
    act("alice","permit.review",id=permit,approve=True)
    assert build("alice","build",409,cx=310,cy=310,permit_id=permit)["error"]["code"] == "PERMIT_REQUIRED"
    assert build("eve","build",409,cx=311,cy=310,permit_id=permit)["error"]["code"] == "PERMIT_REQUIRED"
    sql("UPDATE players SET x=5300,y=5300 WHERE id='alice'")
    assert build("eve","build",409,cx=310,cy=310,permit_id=permit)["error"]["code"] == "MATERIALS_REQUIRED"
    assert sql(f"SELECT used FROM frontier_build_permits WHERE id='{permit}'") == "f"
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('permit-wood1','eve','wood',20,'fixture'),('permit-wood2','eve','wood',20,'fixture'),"
        "('permit-stone','eve','stone',20,'fixture')")
    assert build("eve","build",cx=310,cy=310,permit_id=permit)["ok"]
    assert sql(f"SELECT used FROM frontier_build_permits WHERE id='{permit}'") == "t"
    assert api(base+"home/expansion","eve")["permit_required"]
    assert build("eve","expand",409,permit_id=permit)["error"]["code"] == "PERMIT_REQUIRED"
    def expansion_permit():
        p = act("eve","permit.request",purpose="expand",x1=306,y1=306,x2=313,y2=313,door_x=310)["id"]
        act("alice","permit.review",id=p,approve=True)
        return p
    expired = expansion_permit()
    sql(f"UPDATE frontier_build_permits SET expires_at=now()-interval '1 second' WHERE id='{expired}'")
    assert build("eve","expand",409,permit_id=expired)["error"]["code"] == "PERMIT_REQUIRED"
    approved = expansion_permit()
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('expand-wood1','eve','wood',20,'fixture'),('expand-wood2','eve','wood',20,'fixture'),"
        "('expand-stone','eve','stone',20,'fixture')")
    assert build("eve","expand",permit_id=approved)["result"]["level"] == 2
    assert sql(f"SELECT used FROM frontier_build_permits WHERE id='{approved}'") == "t"
    print("F07 permits: boundary, reviewer, applicant, footprint, rollback and consumption passed")

    sql("UPDATE frontier_homes SET cx=5345,door_x=5345 WHERE owner='charlie'")
    upgrade = act("alice","upgrade.propose")["id"]
    assert act("alice","upgrade.commit",409,id=upgrade) == "CONSENT_REQUIRED"
    act("charlie","vote",id=upgrade,approve=True)
    assert act("alice","upgrade.commit",409,id=upgrade) == "POPULATION_REQUIRED"
    sql("UPDATE frontier_homes SET cx=5325,door_x=5325 WHERE owner='charlie'")
    assert act("alice","upgrade.commit",409,id=upgrade) == "CONSENT_CHANGED"
    act("alice","cancel",id=upgrade)
    sql("INSERT INTO frontier_homes(owner,world_id,cx,cy,door_x,door_y) VALUES "
        "('alice','bay',5300,5300,5300,5303)")
    upgrade = act("alice","upgrade.propose")["id"]
    sql("INSERT INTO frontier_villages(id,world_id,name,x,y,mayor) VALUES "
        "('neighbor','bay','Fixture',5385,5300,'bob')")
    assert act("alice","upgrade.commit",409,id=upgrade) == "VILLAGE_OVERLAP"
    sql("DELETE FROM frontier_villages WHERE id='neighbor'")
    assert act("alice","upgrade.commit",409,id=upgrade) == "MATERIALS_REQUIRED"
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('village-wood','alice','wood',20,'fixture'),('village-stone','alice','stone',10,'fixture')")
    result = act("alice","upgrade.commit",id=upgrade)
    assert result["size"] == 100 and result["spent"] == dict(wood=20,stone=10)
    sql("UPDATE players SET x=5344,y=5300 WHERE id='bob'")
    assert act("bob","permit.request",purpose="build",x1=341,y1=297,x2=346,y2=302,door_x=344)
    for level,size,tier in ((5,160,"town"),(13,320,"city")):
        sql(f"UPDATE frontier_villages SET level={level}")
        village = api(base+"state","alice")["village"]
        assert (village["size"],village["tier"]) == (size,tier)
    print("F07 upgrades: consent, old boundary population, overlap, materials and tiers passed")

    sql("UPDATE frontier_villages SET level=1")

    def maintenance_at(hours):
        sql("CREATE OR REPLACE FUNCTION village_now() RETURNS timestamptz LANGUAGE sql VOLATILE "
            f"AS $$ SELECT min(created_at)+interval '{hours} hours' FROM frontier_villages $$")

    def treasury():
        return api(base+"village","alice")["village"]["treasury"]

    maintenance_at(24)
    assert treasury()["debt"] == 15 and not treasury()["paused"]
    maintenance_at(95)
    assert treasury()["debt"] == 45 and not treasury()["paused"]
    stop()
    maintenance_at(96)
    start()
    for _ in range(40):
        if sql("SELECT count(*) FROM frontier_village_bills") == "4":
            break
        time.sleep(0.1)
    assert sql("SELECT count(*) FROM frontier_village_bills") == "4"
    assert treasury()["debt"] == 60 and treasury()["paused"]
    proposal = act("alice","upgrade.propose")["id"]
    assert act("alice","upgrade.commit",409,id=proposal) == "VILLAGE_IN_ARREARS"
    partial = act("bob","donate",amount=29)
    assert (partial["balance"],partial["debt"],partial["paused"]) == (14,45,False)
    assert sql("SELECT day FROM frontier_village_bills WHERE paid_at IS NOT NULL") == "1"
    final = act("bob","donate",amount=31)
    assert (final["balance"],final["debt"],final["paused"]) == (0,0,False)
    assert sql("SELECT count(*) FROM frontier_village_bills WHERE paid_at IS NOT NULL") == "4"
    assert sql("SELECT sum(amount) FROM frontier_village_donations") == "60"
    assert api(base+"state","bob")["wallet"]["available_coins"] == 440
    print("F07 maintenance: daily billing, grace boundary, restart catch-up and FIFO payment passed")


def frontier_rental():
    base = "/api/v2/game/"

    def at(hours):
        sql("CREATE OR REPLACE FUNCTION rental_ms() RETURNS bigint LANGUAGE sql VOLATILE "
            f"AS $$ SELECT {hours * 3600000}::bigint $$")

    def state(user):
        return api(base+"state", user)

    def request(user, kind, **args):
        return dict(type=kind, args=args, key=str(uuid.uuid4()),
                    expected_version=state(user)["revision"])

    def act(user, kind, **args):
        return api(base+"action", user, request(user, kind, **args))["result"]

    at(0)
    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5290,5310) x,generate_series(5290,5310) y")
    sql("UPDATE players SET x=5300,y=5300 WHERE id='alice'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('rent1','alice','wood',20,'fixture'),('rent2','alice','wood',20,'fixture'),"
        "('rent3','alice','stone',20,'fixture')")
    act("alice","home.build",cx=300,cy=300)
    first = act("alice","rental.offer",daily=10,max_days=3,enabled=True)["version"]
    second = act("alice","rental.offer",daily=11,max_days=3,enabled=True)["version"]
    sql("UPDATE players SET x=5300,y=5303 WHERE id IN ('bob','eve')")
    assert api(base+"home/rentals","bob")["door_offer"]["daily"] == 11
    stale = request("bob","rental.sign",owner="alice",version=first,days=3)
    assert api(base+"action","bob",stale,(409,))["error"]["code"] == "OFFER_CHANGED"
    def sign(user):
        req = request(user,"rental.sign",owner="alice",version=second,days=3)
        return user,req,api(base+"action",user,req,(200,409))
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        outcomes = list(pool.map(sign, ("bob","eve")))
    [(winner, req, success)] = [r for r in outcomes if r[2]["ok"]]
    [(loser, _, failure)] = [r for r in outcomes if not r[2]["ok"]]
    assert failure["error"]["code"] == "RENTAL_FULL"
    assert api(base+"action",winner,req) == success
    assert state(winner)["wallet"]["available_coins"] == 167
    assert state(winner)["residence"]["owner"] == "alice"
    assert api(base+"home/canvas/f1",winner,(None),(409,))["error"]["code"] == "NO_HOME"
    sql(f"UPDATE players SET x=5000,y=5000 WHERE id='{winner}'")
    assert act(winner,"move.teleport",mode="home")["y"] == 303
    third = act("alice","rental.offer",daily=99,max_days=3,enabled=True)["version"]
    denied = request(loser,"rental.end",id=success["result"]["id"])
    assert api(base+"action",loser,denied,(409,))["error"]["code"] == "NO_RENTAL"
    at(24)
    for _ in range(40):
        if state("alice")["wallet"]["available_coins"] == 211:
            break
        time.sleep(0.1)
    assert state("alice")["wallet"]["available_coins"] == 211
    at(36)
    ended = act(winner,"rental.end",id=success["result"]["id"])
    assert (ended["earned"],ended["refund"]) == (16,17)
    assert state(winner)["residence"] is None
    assert state(winner)["wallet"]["available_coins"] == 184
    assert state("alice")["wallet"]["available_coins"] == 216
    lease = act(loser,"rental.sign",owner="alice",version=third,days=1)
    offer = act("alice","rental.offer",daily=20,max_days=3,enabled=True)["version"]
    asked = act(loser,"rental.renew",id=lease["id"],version=offer,days=1)
    assert state(loser)["wallet"]["available_coins"] == 101
    assert api(base+"home/rentals","alice")["renewal_requests"][0]["id"] == asked["request_id"]
    offer = act("alice","rental.offer",daily=21,max_days=3,enabled=True)["version"]
    stale = request("alice","rental.confirm",id=lease["id"],request_id=asked["request_id"])
    assert api(base+"action","alice",stale,(409,))["error"]["code"] == "RENEWAL_UNAVAILABLE"
    asked = act(loser,"rental.renew",id=lease["id"],version=offer,days=1)
    consent = request("alice","rental.confirm",id=lease["id"],request_id=asked["request_id"])
    renewed = api(base+"action","alice",consent)
    assert api(base+"action","alice",consent) == renewed
    assert renewed["result"]["start_ms"] == lease["end_ms"]
    assert state(loser)["wallet"]["available_coins"] == 80
    stop()
    at(61)
    start()
    assert state(loser)["residence"]["owner"] == "alice"
    for _ in range(40):
        if state("alice")["wallet"]["available_coins"] == 315:
            break
        time.sleep(0.1)
    assert state("alice")["wallet"]["available_coins"] == 315
    at(85)
    assert state(loser)["residence"] is None
    for _ in range(40):
        if state("alice")["wallet"]["available_coins"] == 336:
            break
        time.sleep(0.1)
    assert state("alice")["wallet"]["available_coins"] == 336
    print("F05 rental: concurrent signing, prorated refund, two-party renewal and restart settlement passed")


def frontier_canvas_only():
    base = "/api/v2/game/"

    def state(user="alice"):
        return api(base+"state", user)

    def act(kind, args=None, user="alice", status=200, version=None):
        req = dict(type=kind, args=args or {}, key=str(uuid.uuid4()),
                   expected_version=state(user)["revision"] if version is None else version)
        reply = api(base+"action", user, req, (status,))
        if status != 200:
            return reply["error"]["code"]
        assert api(base+"action", user, req) == reply
        return reply["result"]

    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5280,5320) x,generate_series(5280,5320) y")
    sql("UPDATE players SET x=5300,y=5300,balance=5000 WHERE id='alice'")
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'interior'||i,'alice',CASE WHEN i<=8 THEN 'wood' ELSE 'stone' END,20,'fixture' "
        "FROM generate_series(1,13) i")
    act("home.build", dict(cx=300,cy=300))
    sql("UPDATE players SET x=5301,y=5304 WHERE id='alice'")
    before = state()
    layer = base+"home/canvas/f1"
    color = dict(x=1,y=1,rgba=0x42AB32FF)
    version = api(layer)["version"]
    saved = act("home.save", dict(layer="f1", cells=[color]), version=version)
    assert api(layer)["cells"] == [color]
    assert state()["location"] == before["location"]
    assert state()["view_epoch"] == before["view_epoch"]
    for kind in ("home.enter", "home.step", "home.floor", "home.exit"):
        assert kind not in state()["allowed_actions"]
        assert act(kind, status=400) == "INVALID_ARGUMENT"

    # Simulate a v21 database with a resident still in a room.
    stop()
    sql("DELETE FROM game_schema WHERE version=22; "
        "UPDATE players SET inside=id,floor_no=4,ix=60,iy=52 WHERE id='alice'")
    start()
    outside = state()
    old_epoch = before["view_epoch"]
    chunk = f"/api/v2/worlds/bay/chunks/44/44?view_epoch={old_epoch}"
    assert outside["location"]["x"] == 300 and outside["location"]["y"] == 303
    assert outside["revision"] == before["revision"]+1
    assert outside["view_epoch"] == old_epoch+1 and "room" not in outside
    api(chunk, status=403)
    api(chunk.rsplit("=",1)[0]+"="+str(outside["view_epoch"]))
    assert api(layer)["version"] == saved["version"]
    assert api(layer)["cells"] == [color]
    assert api(layer+"?sequence=1")["blueprint"]["cells"] == [color]
    from town_agent import Agent, Client, Failure, Reconnect, read_canvas
    from tempfile import TemporaryDirectory

    act("control.grant")
    class LostReply(Client):
        writes = []

        def game(self, path, body=None):
            reply = super().game(path, body)
            if path == "game/action":
                self.writes.append(body["key"])
                if len(self.writes) == 1:
                    raise OSError("lost save reply")
            return reply

    client = LostReply(url, token="agent:alice")
    painter = Agent(client, client.game("game/control"))
    retry = Reconnect(sleep=lambda _: None)
    pixel = dict(x=2, y=3, rgba=0xff9911ff)
    with TemporaryDirectory() as folder:
        file = Path(folder) / "draft.json"
        file.write_text(json.dumps(dict(layer="f1", version=saved["version"], cells=[pixel])), encoding="utf8")
        draft = read_canvas(file)
    painted = painter.paint(draft, retry)
    assert len(client.writes) == 2 and len(set(client.writes)) == 1
    assert painted["sequence"] == 2 and api(layer)["cells"] == [color, pixel]
    assert state()["location"] == outside["location"] and state()["view_epoch"] == outside["view_epoch"]
    for reason in ("VERSION_CONFLICT", "CONTROL_LOST"):
        if reason == "CONTROL_LOST":
            act("control.take")
            draft["version"] = painted["version"]
        try:
            painter.paint(draft | {"cells": [pixel | {"rgba": 0}]}, retry)
        except Failure as error:
            assert error.code == reason, error
        else:
            raise AssertionError(reason)
        assert api(layer)["version"] == painted["version"] and api(layer)["cells"] == [color, pixel]
    print("Agent canvas: incremental save, lost reply, stale draft and takeover passed")
    from town_agent import ModelChoice

    class ArtEndpoint(http.BaseHTTPRequestHandler):
        requests = []
        rows = ["." * 12] * 12

        def log_message(self, *_):
            pass

        def do_POST(self):
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            self.requests.append((self.path, self.headers.get("Authorization"), data))
            self.send_response(200)
            self.end_headers()
            text = json.dumps(dict(rows=self.rows))
            self.wfile.write(json.dumps(dict(choices=[dict(message=dict(content=text))])).encode())

    act("control.grant")
    with http.ThreadingHTTPServer(("127.0.0.1", 0), ArtEndpoint) as mock:
        worker = threading.Thread(target=mock.serve_forever, daemon=True)
        worker.start()
        try:
            model = ModelChoice(f"http://127.0.0.1:{mock.server_port}", "fixture", "art-only")
            painter = Agent(client, client.game("game/control"), model_choice=model)
            assert painter.compose("f1", retry) is None and not ArtEndpoint.requests
            # This fixture has only f1 unlocked. Preserve f1 and use a newly unlocked f2.
            sql("UPDATE frontier_homes SET level=3 WHERE owner='alice'")
            second = base + "home/canvas/f2"
            side = api(second)["size"]
            blank = ["." * side] * side
            for rows in (blank, blank[:-1], ["9" * side] + blank[1:]):
                ArtEndpoint.rows = rows
                try:
                    painter.compose("f2", retry)
                except ValueError:
                    pass
                else:
                    raise AssertionError("invalid art accepted")
                assert api(second)["sequence"] == 0
            ArtEndpoint.rows = ["." * (side-1) + "6"] + blank[1:]
            from unittest.mock import patch

            def interrupted_artwork(side, weather):
                pixels = model.artwork(side, weather)
                act("control.take")
                act("control.grant")
                return pixels

            def must_stop(operation):
                try:
                    operation()
                except Failure as error:
                    assert error.code == "CONTROL_LOST", error
                else:
                    raise AssertionError("superseded painter continued")

            old = painter
            with patch.object(client, "game", wraps=client.game) as calls:
                with patch.object(old, "model_choice") as interrupted:
                    interrupted.artwork.side_effect = interrupted_artwork
                    must_stop(lambda: old.compose("f2", retry))
                    assert interrupted.artwork.call_count == 1
                    must_stop(lambda: old.compose("f2", retry))
                    assert interrupted.artwork.call_count == 1
                assert all(call.args[0] != "game/action" for call in calls.call_args_list)
            assert api(second)["sequence"] == 0
            painter = Agent(client, client.game("game/control"), model_choice=model)
            send = client.game
            writes = []

            def offline(path, body=None):
                if path == "game/action":
                    writes.append(body)
                    raise ConnectionResetError("offline before send")
                return send(path, body)

            with patch.object(client, "game", side_effect=offline):
                def takeover(delay):
                    assert len(writes) == 1
                    act("control.take")
                must_stop(lambda: painter.paint(dict(layer="f2", version=api(second)["version"],
                                                   cells=[pixel]), Reconnect(takeover)))
            assert len(writes) == 1 and api(second)["sequence"] == 0
            act("control.grant")
            painter = Agent(client, client.game("game/control"), model_choice=model)
            print("Canvas takeover: stale epoch before generation, after generation and during reconnect stopped before write")
            assert painter.compose("f2", retry)["sequence"] == 1
            assert api(second)["cells"] == [dict(x=side-1, y=0, rgba=0x579DD2FF)]
            assert painter.compose("f2", retry) is None and len(ArtEndpoint.requests) == 5
            for path, auth, data in ArtEndpoint.requests:
                assert path == "/v1/chat/completions" and auth == "Bearer art-only"
                context = json.loads(data["messages"][1]["content"])
                assert set(context) == {"side", "weather"} and context["side"] == side
            assert state()["location"] == outside["location"] and state()["view_epoch"] == outside["view_epoch"]
        finally:
            mock.shutdown()
            worker.join()
    print("Agent compose: scoped model input, invalid artwork rejected, saved once without movement")

    # Follow the public pagination cursor, then restore an entry from the last page.
    act("control.take")
    current = api(second)
    original = current["cells"]
    assert current["sequence"] == 1
    for seq in range(2, 43):
        cell = dict(x=0, y=0, rgba=(seq << 8) | 255)
        current = act("home.save", dict(layer="f2", cells=[cell]), version=current["version"])
        assert current["sequence"] == seq
    latest = api(second)
    seen = []
    page = latest
    for expected_count in (20, 20, 2):
        assert page["layer"] == "f2" and page["version"] == latest["version"]
        assert page["cells"] == latest["cells"]
        entries = [entry["sequence"] for entry in page["history"]]
        assert len(entries) == expected_count
        seen.extend(entries)
        if expected_count == 20:
            assert page["next_before"] == entries[-1]
            page = api(second + "?before=" + str(page["next_before"]))
    assert page["next_before"] is None and seen == list(range(42, 0, -1))
    preview = api(second + "?sequence=" + str(seen[-1]))
    assert preview["blueprint"]["cells"] == original and preview["version"] == latest["version"]
    restore = dict(layer="f2", sequence=seen[-1])
    saved_again = act("home.restore", restore, version=preview["version"])
    assert saved_again["sequence"] == 43 and api(second)["cells"] == original
    assert api(second + "?sequence=42")["blueprint"]["cells"] == latest["cells"]
    assert act("home.restore", dict(layer="f2", sequence=21), status=409,
               version=preview["version"]) == "VERSION_CONFLICT"
    assert api(second)["sequence"] == 43 and state()["location"] == outside["location"]
    assert state()["view_epoch"] == outside["view_epoch"]
    print("canvas history pagination: 20+20+2, oldest restored as 43, prior art retained, stale restore rejected")
    print("F05 canvas-only: remote editing, retired actions, saved player migration and canvas preservation passed")


def frontier_canvas():
    base = "/api/v2/game/"
    hour = 3600000
    color = dict(x=0,y=0,rgba=0xAB32CDFF)
    def at(ms):
        sql("CREATE OR REPLACE FUNCTION construction_ms() RETURNS bigint LANGUAGE sql VOLATILE "
            f"AS $$ SELECT {ms}::bigint $$")
    def read(layer, suffix="", user="alice", status=(200,)):
        return api(base+"home/canvas/"+layer+suffix,user,status=status)
    def state():
        return api(base+"state")
    def act(kind, args, version=None, status=(200,)):
        req=dict(type=kind,args=args,key=str(uuid.uuid4()),
                 expected_version=state()["revision"] if version is None else version)
        r=api(base+"action",data=req,status=status)
        if r["ok"]:
            assert api(base+"action",data=req)==r
            return r["result"]
        return r["error"]["code"]
    def supply(n):
        sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
            f"SELECT '{uuid.uuid4()}'||i,'alice',CASE WHEN i<=ceil({n}/20.0) THEN 'wood' ELSE 'stone' END,20,'fixture' "
            f"FROM generate_series(1,(ceil({n}/20.0)+ceil({n}/40.0))::int) i")
    at(0)
    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5260,5340) x,generate_series(5260,5340) y")
    sql("UPDATE players SET x=5300,y=5300,balance=5000 WHERE id='alice'")
    supply(40)
    act("home.build",dict(cx=300,cy=300))
    assert read("f2",status=(409,))["error"]["code"]=="LAYER_LOCKED"
    assert read("f1",user="bob",status=(409,))["error"]["code"]=="NO_HOME"
    def check_origin(layer, level, sequence=1, saved_origin=(0, 0)):
        scale = 1 if layer == "exterior" else 2
        x, y = (0, 0) if level == 1 else (level * scale, (level-2) * scale)
        view = read(layer)
        assert view["pixel_origin"] == dict(x=x, y=y), (layer, level, view["pixel_origin"])
        history = read(layer, f"?sequence={sequence}")
        assert history["pixel_origin"] == view["pixel_origin"]
        shift = history["blueprint"]["offset"]
        assert shift == dict(x=x-saved_origin[0], y=y-saved_origin[1])
        assert view["cells"] == [color | dict(x=x, y=y)]
        return view["pixel_origin"]

    origins = {}
    versions={}
    for layer in ("exterior","f1"):
        versions[layer]=act("home.save",dict(layer=layer,cells=[color]),read(layer)["version"])["version"]
        check_origin(layer, 1)
    hours=0
    thresholds={3:"f2",5:"b1",7:"f3",9:"f4",11:"roof"}
    unlocked=["exterior","f1"]
    for level in range(2,17):
        supply(8*level+12)
        p=act("home.expand",dict(expand_left=2,expand_up=0) if level==2 else {})
        hours+=p["base_hours"]
        at(hours*hour)
        s=state()
        if level in thresholds:
            unlocked.append(thresholds[level])
            assert read(unlocked[-1])["cells"]==[]
        assert s["home"]["level"]==level and s["home"]["layers"]==unlocked
        if level==2:
            for layer,dx in (("exterior",2),("f1",4)):
                view=read(layer)
                assert view["cells"]==[color|dict(x=dx)]
                old=read(layer,"?sequence=1")["blueprint"]
                assert old["cells"]==[color] and old["offset"]==dict(x=dx,y=0)
                assert act("home.save",dict(layer=layer,cells=[color]),versions[layer],(409,))=="VERSION_CONFLICT"
                erased=act("home.save",dict(layer=layer,cells=[dict(x=dx,y=0,rgba=0)]),view["version"])
                assert read(layer)["cells"]==[]
                restored=act("home.restore",dict(layer=layer,sequence=1),erased["version"])
                assert restored["version"]>erased["version"]
                assert read(layer)["cells"]==[color|dict(x=dx)]
                origins[layer] = check_origin(layer, 2)
        else:
            for layer in ("exterior", "f1"):
                check_origin(layer, level, 3, (origins[layer]["x"], origins[layer]["y"]))
    assert hours==1260 and read("exterior")["size"]==36 and read("roof")["size"]==72
    stop()
    start()
    assert read("f1")["cells"]==[color|dict(x=32,y=28)]
    assert read("f1","?sequence=1")["blueprint"]["cells"]==[color]
    for layer in ("exterior", "f1"):
        check_origin(layer, 16)
        check_origin(layer, 16, 3, (origins[layer]["x"], origins[layer]["y"]))
    print("Canvas origins: levels 1-16, scaled shifts from both baselines and restart passed")
    print("F05-02: independent canvases, historical restore, asymmetric expansion, unlocks and level 16 passed")


def frontier_expansion():
    base="/api/v2/game/"
    hour=3600000
    def at(ms):
        sql("CREATE OR REPLACE FUNCTION construction_ms() RETURNS bigint LANGUAGE sql VOLATILE "
            f"AS $$ SELECT {ms}::bigint $$")
    def read(u="alice"):
        return api(base+"state",u)
    def act(u,kind,status=200,**args):
        req=dict(type=kind,key=str(uuid.uuid4()),expected_version=read(u)["revision"],args=args)
        response=api(base+"action",u,req,(status,))
        if status!=200:
            return response["error"]["code"]
        assert api(base+"action",u,req)==response
        return response["result"]
    def materials(tag):
        sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
            f"SELECT '{tag}'||n,'alice',CASE WHEN n<=2 THEN 'wood' ELSE 'stone' END,20,'fixture' "
            "FROM generate_series(1,3) n")
    at(0)
    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5290,5310) x,generate_series(5290,5310) y")
    sql("UPDATE players SET x=5300,y=5300 WHERE id='alice'")
    materials("first")
    act("alice","home.build",cx=300,cy=300)
    preview=api(base+"home/expansion")
    assert preview["feasible"] and len(preview["cells"])==28
    assert preview["cost"]==dict(wood=28,stone=14,coins=56)
    assert act("alice","home.expand",409)=="MATERIALS_REQUIRED"
    materials("second")
    sql("UPDATE players SET x=5296,y=5300 WHERE id='bob'")
    assert not api(base+"home/expansion")["feasible"]
    assert act("alice","home.expand",409)=="SITE_OCCUPIED"
    sql("UPDATE players SET x=5295 WHERE id='bob'")
    project=act("alice","home.expand")
    assert project["spent"]==preview["cost"] and project["finish_at_ms"]==28*hour
    job=project["project_id"]
    assert act("alice","home.expand",409)=="PROJECT_ACTIVE"
    assert act("alice","home.assist",409,project_id=job)=="SELF_HELP"
    assert act("eve","home.assist",409,project_id=job)=="NOT_AT_SITE"
    assert act("bob","move.step",409,dx=1,dy=0)=="BLOCKED"
    assert read()["home"]["door_y"]==303 and read()["work"] is None
    sql("INSERT INTO gathering_skills VALUES('bob','building',144000000)")
    at(8*hour)
    helping=act("bob","home.assist",project_id=job)
    assert helping["effective_rate_percent"]==200 and helping["finish_at_ms"]==18*hour
    assert read("bob")["work"]["work_id"]==helping["work_id"]
    assert act("bob","farm.till",409,x=295,y=300)=="WORK_BUSY"
    at(18*hour-1)
    assert read()["home"]["construction"]["remaining_work_ms"]==2
    stop()
    at(25*hour)
    start()
    s=read()
    assert s["home"]["level"]==2 and s["home"]["size"]==8 and s["location"]["y"]==304
    assert s["skills"]["building"]["xp"]==36 and s["wallet"]["available_coins"]==144
    assert read("bob")["work"] is None and read("bob")["skills"]["building"]["xp"]==100
    assert sql("SELECT count(*),sum(delta) FROM ledger WHERE player='alice' AND delta<0")=="1|-56"
    assert sql("SELECT count(*),count(*) FILTER(WHERE door) FROM home_cells")=="65|1"
    assert sql("SELECT completed_ms,owner_worked_ms FROM home_projects")==f"{18*hour}|{18*hour}"
    assert sql("SELECT sum(quantity) FROM inventory_batches WHERE owner='alice'")=="18"
    materials("third")
    assert act("alice","home.expand",409,expand_left=2,expand_up=0)=="SITE_OCCUPIED"
    act("bob","move.teleport",mode="tower",target_id="tower_ne")
    p=act("alice","home.expand",expand_left=2,expand_up=0)
    assert (p["cx"],p["cy"],p["added_cells"])==(299,301,36)
    sql("UPDATE players SET x=5293,y=5300 WHERE id='eve'")
    help2=act("eve","home.assist",project_id=p["project_id"])
    act("eve","move.step",dx=0,dy=1)
    assert read("eve")["work"]["work_id"]==help2["work_id"]
    at(35*hour)
    assert read()["home"]["construction"]["effective_rate_percent"]==180
    act("eve","home.leave",work_id=help2["work_id"])
    assert read()["home"]["construction"]["finish_at_ms"]==55*hour
    act("eve","home.assist",project_id=p["project_id"])
    sql("UPDATE players SET last_move=0 WHERE id='eve'")
    act("eve","move.step",dx=-1,dy=0)
    assert read("eve")["work"] is None
    sql("UPDATE players SET last_move=0 WHERE id='eve'")
    act("eve","move.step",dx=1,dy=0)
    act("eve","home.assist",project_id=p["project_id"])
    act("eve","move.teleport",mode="tower",target_id="tower_ne")
    assert read("eve")["work"] is None
    at(55*hour)
    assert read()["home"]["level"]==3 and read()["home"]["cx"]==299
    print("F05-01: footprint, costs, partial help, skill boundary, exit, restart and exact completion passed")


def frontier_home_reserve():
    from unittest.mock import patch
    from town_agent import Agent, Client, point

    base = "/api/v2/game/"
    api(base+"action", data=dict(type="control.grant", key=str(uuid.uuid4()), args={},
                                 expected_version=api(base+"state")["revision"]))
    client = Client(url, token="agent:alice")
    agent = Agent(client, client.game("game/control"), adaptive=True)
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('kit-a','alice','wood',20,'fixture'),('kit-b','alice','wood',20,'fixture'),"
        "('kit-c','alice','stone',20,'fixture')")

    def stock(state):
        return {item: sum(b["quantity"] for b in state["inventory"] if b["item"] == item)
                for item in ("wood", "stone")}

    initial = client.game("game/state")
    assert initial["location"]["tower_id"] == "tower_center" and not initial["home"]
    assert stock(initial) == {"wood": 40, "stone": 20}
    balance = initial["wallet"]["available_coins"]
    # Only site availability is controlled. Quotes, control, inventory and writes use the server.
    with patch.object(agent, "home_site", return_value=(None, None)) as search:
        assert agent.tick() == 15 and search.called
        waiting = client.game("game/state")
        assert waiting["inventory"] == initial["inventory"] and waiting["wallet"] == initial["wallet"]
        assert agent.market_until == 0
        sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
            "('kit-surplus','alice','stone',4,'fixture')")
        market = client.game("game/market")["previews"]
        lot = next(row for row in market if row["batch_id"] == "kit-surplus")
        assert 0 < lot["income"] < max(row["income"] for row in market)
        agent.tick()
        sold = client.game("game/state")
        assert stock(sold) == stock(initial)
        assert sold["wallet"]["available_coins"] == balance + lot["income"]
        assert agent.tick() == 15
    # Return to the real map search once a site can be considered.
    ready = client.game("game/state")
    assert agent.choose_goal(ready, point(ready["location"]))[0] in ("move.step", "home.build")
    print("Home reserve: no-site wait, lower surplus quote sold once, full kit retained, real route resumed")

    # One missing stone lot must not expose the wood supply to the market.
    # Fill every slot with 40 wood, 16 stone and single-unit wheat batches.
    capacity = ready["inventory_capacity"]
    sql("UPDATE players SET balance=300 WHERE id='alice'; "
        "UPDATE inventory_batches SET quantity=16 WHERE id='kit-c'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'reserve-extra-'||i,'alice','crop:1',1,'fixture' FROM generate_series(1,"+str(capacity-3)+") i")
    partial = client.game("game/state")
    assert len(partial["inventory"]) == capacity and stock(partial) == {"wood":40, "stone":16}
    sql("UPDATE players SET x=5300,y=5300,view_epoch=view_epoch+1 WHERE id='alice'")
    assert agent.tick() == 15
    remote = client.game("game/state")
    assert point(remote["location"]) == (300, 300) and remote["cooldowns"] == partial["cooldowns"]
    # Equal totals, different batches. A full-price sale of either 12-unit
    # lot would dip into the 40 wood needed for the house.
    sql("UPDATE inventory_batches SET quantity=12 WHERE id='kit-b'; "
        "UPDATE inventory_batches SET item='wood',quantity=12 WHERE id='reserve-extra-1'")
    split = client.game("game/state")
    assert stock(split) == {"wood":44, "stone":16}
    assert agent.tick() == 15
    assert client.game("game/state")["cooldowns"] == partial["cooldowns"]
    sql("UPDATE players SET x=5000,y=5000,view_epoch=view_epoch+1 WHERE id='alice'")
    quotes = client.game("game/market")["previews"]
    assert sorted(r["quantity"] for r in quotes if r["item"] == "wood") == [12, 12, 20]
    assert agent.tick() == 15
    assert stock(client.game("game/state")) == stock(split)
    sql("UPDATE inventory_batches SET quantity=20 WHERE id='kit-b'; "
        "UPDATE inventory_batches SET item='crop:1',quantity=1 WHERE id='reserve-extra-1'")
    assert agent.tick() == 15
    waiting = client.game("game/state")
    assert waiting["inventory"] == partial["inventory"] and waiting["wallet"] == partial["wallet"]
    # A small independent surplus wood lot can free a slot without selling the kit.
    sql("UPDATE inventory_batches SET item='wood',quantity=4 WHERE id='reserve-extra-1'")
    quote = next(r for r in client.game("game/market")["previews"] if r["batch_id"] == "reserve-extra-1")
    agent.tick()
    freed = client.game("game/state")
    assert stock(freed) == stock(partial) and len(freed["inventory"]) == capacity-1
    assert freed["wallet"]["available_coins"] == 300 + quote["income"]
    assert agent.choose_goal(freed, point(freed["location"]))[0] in ("move.step", "work.gather")
    assert "stone" in agent.reason
    print("Partial kit: full bag held wood and stone, sold surplus only, resumed seeking stone")


def frontier_sale_replan():
    from town_agent import Agent, Client

    base = "/api/v2/game/"
    api(base+"action", data=dict(type="control.grant", key=str(uuid.uuid4()), args={},
                                 expected_version=api(base+"state")["revision"]))
    client = Client(url, token="agent:alice")
    agent = Agent(client, client.game("game/control"), adaptive=True)
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('sale-first','alice','wood',12,'fixture'),('sale-second','alice','wood',4,'fixture')")
    balance = client.game("game/state")["wallet"]["available_coins"]
    send = client.game
    attempts = []

    def change_stock(path, body=None):
        if path == "game/action" and body["type"] == "market.sell":
            attempts.append(body)
            # Mutate only the fixture between the actual quote and locked stock check.
            if len(attempts) == 1:
                sql("UPDATE inventory_batches SET quantity=8 WHERE id='sale-first'")
            elif len(attempts) == 2:
                sql("DELETE FROM inventory_batches WHERE id='sale-first'")
        return send(path, body)

    client.game = change_stock
    for code, remaining in (("INVALID_LOT", 12), ("BATCH_MISSING", 4)):
        agent.tick()
        assert agent.pending_action is None and code in agent.reason, agent.reason
        state = client.game("game/state")
        assert state["wallet"]["available_coins"] == balance
        assert sum(row["quantity"] for row in state["inventory"]) == remaining
        assert sql("SELECT count(*) FROM frontier_official_sales WHERE owner='alice'") == "0"
        assert sql("SELECT count(*) FROM material_log WHERE owner='alice' AND delta<0") == "0"
    quote = next(row for row in client.game("game/market")["previews"] if row["batch_id"] == "sale-second")
    agent.tick()
    assert [(r["args"]["batch_id"], r["args"]["quantity"]) for r in attempts] == [
        ("sale-first", 12), ("sale-first", 8), ("sale-second", 4)]
    assert len({r["key"] for r in attempts}) == 3
    sold = client.game("game/state")
    assert not sold["inventory"] and sold["wallet"]["available_coins"] == balance + quote["income"]
    assert sql("SELECT count(*),sum(quantity) FROM frontier_official_sales WHERE owner='alice'") == "1|4"
    # Keep the obsolete top quote visible after the stock change. The server
    # rejects it for real; only the subsequent market reads are simulated.
    from unittest.mock import patch
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('stale-top','alice','wood',12,'fixture'),('fresh-small','alice','wood',4,'fixture')")
    cached = send("game/market")
    sql("UPDATE inventory_batches SET quantity=8 WHERE id='stale-top'")

    def delayed_market(path, body=None):
        return cached if path == "game/market" else change_stock(path, body)

    client.game = delayed_market
    now = time.monotonic()
    with patch("town_agent.time.monotonic", return_value=now) as clock:
        agent.tick()
        assert "INVALID_LOT" in agent.reason
        agent.tick()
        assert [r["args"]["batch_id"] for r in attempts[3:]] == ["stale-top", "fresh-small"]
        current = send("game/state")
        assert sum(b["quantity"] for b in current["inventory"]) == 8
        cached["previews"] = [row for row in cached["previews"] if row["batch_id"] == "stale-top"]
        assert agent.sale_quote(current, current["inventory"]) is None and agent.market_until == 0
        clock.return_value = now + 31
        assert agent.sale_quote(current, current["inventory"])[0]["batch_id"] == "stale-top"
    client.game = send
    agent.tick()
    assert not send("game/state")["inventory"]
    assert sql("SELECT count(*),sum(quantity) FROM frontier_official_sales WHERE owner='alice'") == "3|16"
    print("Sale replan: changed quantity, missing stock, stale top quote, fallback sale and expiry passed")


def frontier_return_trip():
    from datetime import datetime, timedelta
    from town_agent import Agent, Client, point

    base = "/api/v2/game/"
    sql("UPDATE players SET x=5300,y=5300,last_move=0 WHERE id='alice'")
    api(base+"action", data=dict(type="control.grant", key=str(uuid.uuid4()), args={},
                                 expected_version=api(base+"state")["revision"]))
    client = Client(url, token="agent:alice")
    agent = Agent(client, client.game("game/control"), adaptive=True)
    state = client.game("game/state")
    capacity = state["inventory_capacity"]
    assert 1 <= capacity <= 150
    # A full bag of individual undersized batches cannot produce an official sale.
    # Use a controlled observation for the partials, then real inventory for the trip.
    partial = state | {"inventory": [dict(item="wood", quantity=3) for _ in range(capacity)]}
    assert agent.earn_by_gathering(partial, point(state["location"]))[0] is None
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT 'trip-'||i,'alice','wood',4,'fixture' FROM generate_series(1,"+str(capacity)+") i")
    state = client.game("game/state")
    assert len(state["inventory"]) == capacity
    here = point(state["location"])
    assert here == (300, 300) and not state["location"]["tower_id"]
    now = datetime.fromisoformat(state["server_time"])
    cooling = state | {"cooldowns": state["cooldowns"] | {"tower_ready_at": (now+timedelta(seconds=5)).isoformat()}}
    assert agent.choose_goal(cooling, here)[0] is None
    agent.market_until = time.monotonic() + 60
    assert agent.choose_goal(state, here)[0] is None
    agent.market_until = 0
    assert agent.choose_goal(state, here)[:2] == ("move.teleport", dict(mode="tower", target_id="tower_center"))
    agent.tick()
    arrived = client.game("game/state")
    assert arrived["location"]["tower_id"] == "tower_center" and arrived["cooldowns"]["tower_ready_at"]
    assert arrived["cooldowns"]["home_ready_at"] == state["cooldowns"]["home_ready_at"]
    income = max(p["income"] for p in client.game("game/market")["previews"] if p["item"] == "wood")
    assert income > 0
    agent.tick()
    sold = client.game("game/state")
    assert sold["wallet"]["available_coins"] == arrived["wallet"]["available_coins"] + income
    assert len(sold["inventory"]) == capacity - 1
    print("Return trip: controlled undersized batches and cooldown, market backoff, actual full bag teleport and sale passed")
    # A distant resident with spare slots must still be able to cash out.
    # Reuse Alice's active grant but reset the disposable full-bag fixture.
    sql("DELETE FROM inventory_batches WHERE owner='alice'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('remote-light-kit','alice','wood',20,'fixture'); "
        "UPDATE players SET x=5300,y=5300,last_move=0,view_epoch=view_epoch+1 WHERE id='alice'")
    remote = Agent(client, client.game('game/control'), autonomous=True)
    load = client.game('game/state')
    assert len(load['inventory']) == 1 < load['inventory_capacity']
    assert remote.chunk_at(load,(14,14)) is None
    assert load['cooldowns']['tower_ready_at']
    assert remote.choose_goal(load,(300,300))[0] == 'move.step', remote.reason
    remote.tick()
    walked = client.game('game/state')
    assert point(walked['location']) != (300,300) and walked['inventory']==load['inventory']
    assert walked['cooldowns']==load['cooldowns'] and '分段返塔' in remote.reason
    # Use the real server's cooldown column, not a forged client decision.
    sql("UPDATE players SET tower_ready_at=DEFAULT WHERE id='alice'")
    remote.tick()
    arrival = client.game('game/state')
    assert arrival['location']['tower_id']=='tower_center' and arrival['inventory']==load['inventory'], remote.reason
    assert arrival['cooldowns']['tower_ready_at']
    preview = next(q for q in client.game('game/market')['previews'] if q['batch_id']=='remote-light-kit')
    remote.tick()
    final = client.game('game/state')
    assert final['wallet']['available_coins'] == load['wallet']['available_coins'] + preview['income']
    assert sum(b['quantity'] for b in final['inventory'] if b['item']=='wood') == 20-preview['quantity']
    print('Remote light load: walked during cooldown, teleported, sold at quoted price',flush=True)
    # Reproduce the outer-ring loads observed in the three-resident soak.
    for user, x, y, wood, stone in [('bob',168,47,54,14), ('eve',128,-47,32,36)]:
        sql(f"UPDATE players SET x={5000+x},y={5000+y},last_move=0,view_epoch=view_epoch+1 WHERE id='{user}'; "
            f"INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
            f"('{user}-wood','{user}','wood',{wood},'fixture'),('{user}-stone','{user}','stone',{stone},'fixture')")
        api(base+'action',user,dict(type='control.grant',args={},key=str(uuid.uuid4()),
                                    expected_version=api(base+'state',user)['revision']))
        walker = Client(url,token='agent:'+user)
        policy = Agent(walker, walker.game('game/control'), autonomous=True)
        initial = walker.game('game/state')
        assert point(initial['location']) == (x,y)
        visited = set()
        for _ in range(300):
            state = walker.game('game/state')
            if state['location'].get('tower_id'):
                break
            pos = point(state['location'])
            assert pos not in visited and state['work'] is None, (user,pos,policy.reason)
            visited.add(pos)
            if len(visited) == 41:
                stop()
                start()
                resumed = walker.game('game/state')
                assert point(resumed['location']) == pos
                for field in ('inventory', 'wallet', 'cooldowns'):
                    assert resumed[field] == state[field], (user, field)
                # Discard all local path and quote caches as on a client restart.
                policy = Agent(walker, walker.game('game/control'), autonomous=True)
            policy.tick()
            sql(f"UPDATE players SET last_move=0 WHERE id='{user}'")
        else:
            raise AssertionError((user,policy.reason))
        assert state['location']['tower_id']=='tower_center' and state['cooldowns']==initial['cooldowns']
        assert state['inventory']==initial['inventory']
        policy.tick()
        income = walker.game('game/state')['wallet']['available_coins']-initial['wallet']['available_coins']
        assert income>0, (user,policy.reason)
        assert len(visited) >= 41
        def verify_sale():
            current = walker.game('game/state')
            assert current['wallet']['available_coins'] == initial['wallet']['available_coins'] + income
            rows = sql(f"SELECT s.item,s.quantity,s.income,l.delta,m.delta FROM frontier_official_sales s "
                       f"JOIN ledger l ON l.player=s.owner AND l.key=s.request_key "
                       f"JOIN material_log m ON m.owner=s.owner AND m.operation=s.request_key AND m.item=s.item "
                       f"WHERE s.owner='{user}'").splitlines()
            assert len(rows) == 1, rows
            item, units, price, credit, debit = rows[0].split('|')
            assert int(price) == int(credit) == income and int(units) == -int(debit) > 0, rows
            expected = {'wood':wood, 'stone':stone}
            expected[item] -= int(units)
            assert all(sum(b['quantity'] for b in current['inventory'] if b['item']==kind)==n
                       for kind,n in expected.items()), (expected,current['inventory'])
        verify_sale()
        stop()
        start()
        verify_sale()
        print(f'Outer ring {(x,y)}: {len(visited)} steps, income {income}, mid-route and post-sale restart verified',flush=True)



def frontier_contention():
    from town_agent import Agent, Client, point

    # The east approach has a tree at public (24, 2). Both clients plan
    # against the same idle generation before either can submit a write.
    base = "/api/v2/game/"
    sql("UPDATE players SET x=5024,y=5001,last_move=0 WHERE id IN ('alice','bob')")
    agents = []
    gate = threading.Barrier(2, timeout=10)
    for user in ("alice", "bob"):
        state = api(base+"state", user)
        api(base+"action", user, dict(type="control.grant", key=str(uuid.uuid4()),
                                     expected_version=state["revision"], args={}))
        client = Client(url, token="agent:"+user)
        agent = Agent(client, client.game("game/control"), adaptive=True)
        state = client.game("game/state")
        agent.view = (state["location"]["world_id"], state["view_epoch"])
        kind, args, target, delay = agent.decide(state, point(state["location"]))
        assert kind == "work.gather" and target == (24, 2), (kind, args, target)
        agent.pending_action = (agent.action_body(state, kind, args), args, target, delay)
        agents.append((agent, state))
    assert agents[0][0].pending_action[1] == agents[1][0].pending_action[1]

    def submit(pair):
        agent, snapshot = pair
        gate.wait()
        agent.send_pending(snapshot)
        return agent.client.game("game/state")

    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(submit, agents))
    assert sum(bool(r["work"]) for r in results) == 1, results
    loser_index = next(i for i, r in enumerate(results) if not r["work"])
    loser = agents[loser_index][0]
    winner = agents[1-loser_index][0]
    assert (24, 2) in loser.failed, loser.reason
    assert not any(r["inventory"] for r in results)
    sql("UPDATE players SET view_epoch=view_epoch+1 WHERE id='"+results[loser_index]["resident_id"]+"'")
    for _ in range(12):
        loser.tick()
        current = loser.client.game("game/state")
        assert (24, 2) in loser.failed
        if current["work"]:
            assert point(current["work"]) != (24, 2)
            break
        sql("UPDATE players SET last_move=0 WHERE id='"+current["resident_id"]+"'")
    else:
        raise AssertionError(loser.reason)
    sql("UPDATE gather_nodes SET finish_at=clock_timestamp()-interval '1 second' WHERE worker IS NOT NULL")
    for agent in (winner, loser):
        first = agent.client.game("game/state")
        again = agent.client.game("game/state")
        assert first["work"] is None and first["inventory"] == again["inventory"]
        assert sum(b["quantity"] for b in first["inventory"] if b["item"] in ("wood", "stone")) == 2
    print("Concurrent agents: one winner, loser replanned after view refresh, two distinct jobs settled once")


def frontier_autonomous(homestead=False):
    from town_agent import Agent, Client, Failure

    base = "/api/v2/game/"
    client = Client(url, token="agent:alice")

    def control(kind):
        return api(base+"action", data=dict(type="control."+kind, args={},
                   expected_version=api(base+"state")["revision"], key=str(uuid.uuid4())))

    autonomous_home = "--autonomous-fresh-home" in sys.argv
    fresh = autonomous_home or "--adaptive-home" in sys.argv
    adaptive = fresh or (homestead and "--with-adaptive" in sys.argv)
    if adaptive:
        # Only the short threshold case adjusts the starting wallet.
        from town_agent import HOME_CASH_BUFFER
        if not fresh:
            sql(f"UPDATE players SET balance={HOME_CASH_BUFFER - 1} WHERE id='alice'")
        initial = client.game("game/state")
        assert not initial["inventory"] and not initial["home"] and not initial["residence"]
        assert initial["wallet"]["available_coins"] == (200 if fresh else HOME_CASH_BUFFER - 1)
        actions = []
        keys = {}
        sales = []
        send = client.game

        def record(path, body=None):
            reply = send(path, body)
            if path == "game/action":
                if body["type"] == "market.sell":
                    sales.append(body["key"])
                actions.append(body["type"])
                keys[body["type"]] = body["key"]
            return reply

        client.game = record
    control("grant")
    agent = Agent(client, client.game("game/control"), homestead=homestead and not adaptive,
                  adaptive=adaptive and not autonomous_home, autonomous=autonomous_home)
    starting_balance = api(base+"state")["wallet"]["available_coins"]
    # Use the generated tower approach. Accelerate only the disposable clocks.
    for _ in range(3000 if fresh else 850 if adaptive else 650 if homestead else 120):
        agent.tick()
        if fresh and _ % 100 == 0:
            print(f"tick={_} sales={len(sales)} action={actions[-1:]}", flush=True)
        sql("UPDATE players SET last_move=0 WHERE id='alice'; "
            "UPDATE gather_nodes SET finish_at=clock_timestamp()-interval '1 second' WHERE worker='alice'; "
            "UPDATE frontier_fishing_jobs SET finish_at=clock_timestamp()-interval '1 second' WHERE worker='alice'")
        state = api(base+"state")
        if state["home"] if homestead else state["wallet"]["available_coins"] > starting_balance:
            break
    else:
        raise AssertionError(f"Agent did not complete its goal: {agent.reason}; inventory={state['inventory']}")
    if adaptive:
        assert "market.sell" in actions and actions.count("home.build") == 1, actions[-15:]
        if fresh:
            assert len(sales) > 1
        else:
            assert len(sales) == 1
        assert len(set(sales)) == len(sales)
        last_sale = len(actions) - 1 - actions[::-1].index("market.sell")
        assert "work.gather" in actions[last_sale+1:actions.index("home.build")]
        assert int(sql("SELECT count(*) FROM frontier_official_sales WHERE owner='alice'")) == len(sales)
        # Match each successful request to its material debit and wallet entry.
        # Walk in client order so offsetting errors cannot hide in the final balance.
        rows = sql("SELECT s.request_key,s.income,l.delta,l.balance FROM frontier_official_sales s "
                   "JOIN material_log m ON m.operation=s.request_key AND m.owner=s.owner AND m.item=s.item "
                   "JOIN ledger l ON l.key=s.request_key AND l.player=s.owner "
                   "WHERE s.owner='alice' AND m.delta=-s.quantity").splitlines()
        journal = {key: (int(amount), int(delta), int(after))
                   for key, amount, delta, after in (row.split("|") for row in rows)}
        assert len(rows) == len(sales) and set(journal) == set(sales)
        balance = starting_balance
        for key in sales:
            amount, delta, after = journal[key]
            assert balance < HOME_CASH_BUFFER and amount > 0
            assert delta == amount and after == balance + amount, (key, balance, amount, delta, after)
            balance = after
        assert state["wallet"]["available_coins"] == balance >= HOME_CASH_BUFFER, (
            state["wallet"], balance, HOME_CASH_BUFFER, state["inventory"], len(sales),
            sql("SELECT reason,sum(delta) FROM ledger WHERE player='alice' GROUP BY reason"))
        build_key = keys["home.build"]
        assert sql(f"SELECT item,sum(delta) FROM material_log WHERE owner='alice' AND operation='{build_key}' "
                   "GROUP BY item ORDER BY item") == "stone|-20\nwood|-40"
        mode = 'Autonomous' if autonomous_home else 'Adaptive'
        print(f"{mode} home: {actions.count('move.step')} steps, {starting_balance} -> {balance}, {len(sales)} sales, construction and ledgers passed")
    if homestead:
        assert state["home"]["level"] == 1 and state["home"]["size"] == 6
        if not adaptive:
            assert state["wallet"]["available_coins"] == starting_balance
            assert sql("SELECT item,sum(delta) FROM material_log WHERE owner='alice' AND delta<0 GROUP BY item ORDER BY item") == "stone|-20\nwood|-40"
            assert sql("SELECT count(*) FROM frontier_official_sales") == "0"
    else:
        assert sql("SELECT count(*) FROM frontier_official_sales WHERE owner='alice'") == "1"
        assert int(sql("SELECT count(*) FROM material_log WHERE owner='alice' AND delta>0")) >= 2
    control("take")
    try:
        agent.tick()
    except Failure as error:
        assert error.code == "CONTROL_LOST"
    else:
        raise AssertionError("Agent continued after manual takeover")
    print(f"Frontier autonomous: empty inventory, route, gather, {'first home' if homestead else 'official sale'} and takeover passed")


def frontier_autonomous_rent(adaptive=False):
    from town_agent import Agent, Client, Failure

    base = "/api/v2/game/"

    def act(user, kind, **args):
        return api(base+"action", user, dict(type=kind, args=args, key=str(uuid.uuid4()),
                   expected_version=api(base+"state", user)["revision"]))["result"]

    # A flat test corridor links the two homes to the center tower.
    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM "
        "generate_series(4990,5140) x,generate_series(4990,5020) y; "
        "UPDATE players SET x=5125,y=5000 WHERE id='bob'; "
        "UPDATE players SET x=5135,y=5000 WHERE id='eve'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "SELECT resident||n,resident,CASE WHEN n=3 THEN 'stone' ELSE 'wood' END,20,'fixture' "
        "FROM unnest(ARRAY['bob','eve']) resident CROSS JOIN generate_series(1,3) n")
    for resident, x, daily in (("bob", 125, 11), ("eve", 135, 10)):
        act(resident, "home.build", cx=x, cy=0)
        act(resident, "rental.offer", daily=daily, max_days=3, enabled=True)
    sql("UPDATE players SET x=5000,y=5000 WHERE id='bob'; "
        "UPDATE players SET x=5124,y=5003 WHERE id='alice'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) "
        "VALUES ('rent-commission-wheat','bob','crop:1',6,'fixture')")
    order = act("bob", "commission.publish", venue_id="tower_center", recipe="flour",
                runs=1, fee=30, deadline_seconds=600)["id"]

    def new_agent():
        client = Client(url, token="agent:alice")
        return Agent(client, client.game("game/control"), rent_max=20, adaptive=adaptive)

    act("alice", "control.grant", daily_limit=10, single_limit=10, min_balance=190)
    agent = new_agent()
    for _ in range(180):
        agent.tick()
        sql("UPDATE players SET last_move=0 WHERE id='alice'")
        state = api(base+"state")
        if any(t["id"] == order and t["kind"] == "commission_work" for t in api(base+"tasks")["tasks"]):
            break
    else:
        raise AssertionError(f"Agent did not rent and accept: {agent.reason}; {state['location']}")
    assert (125, 3) in agent.doors_until
    assert state["residence"]["owner"] == "eve"
    assert state["location"]["tower_id"] == "tower_center"
    assert state["wallet"]["available_coins"] == 190
    assert new_agent().tick() >= 1
    assert sql("SELECT count(*) FROM home_rentals WHERE tenant='alice'") == "1"
    assert sql(f"SELECT count(*) FROM ledger WHERE player='alice' AND key='commission:{order}:pay'") == "0"
    sql(f"UPDATE frontier_commissions SET finishes_at=clock_timestamp()-interval '1 second' WHERE id='{order}'")
    for _ in range(50):
        if api(base+"state")["wallet"]["available_coins"] == 220:
            break
        time.sleep(0.1)
    else:
        raise AssertionError("Commission fee was not settled")
    agent.tick()
    assert sql(f"SELECT count(*) FROM ledger WHERE player='alice' AND key='commission:{order}:pay'") == "1"
    if adaptive:
        sql("CREATE OR REPLACE FUNCTION rental_ms() RETURNS bigint LANGUAGE sql VOLATILE "
            "AS $$ SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint+172800000 $$")
        for _ in range(50):
            if sql("SELECT count(*) FROM home_rentals WHERE tenant='alice' AND closed_ms IS NULL") == "0":
                break
            time.sleep(.1)
        else:
            raise AssertionError("Rental did not expire")
        # Seed the construction materials and move to the same visible corridor.
        sql("UPDATE players SET x=5146,y=5008,view_epoch=view_epoch+1,last_move=0 WHERE id='alice'; "
            "INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM "
            "generate_series(5141,5152) x,generate_series(5002,5015) y; "
            "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
            "('rent-build-a','alice','wood',20,'fixture'),('rent-build-b','alice','wood',20,'fixture'),"
            "('rent-build-c','alice','stone',20,'fixture')")
        for _ in range(12):
            agent.tick()
            sql("UPDATE players SET last_move=0 WHERE id='alice'")
            if api(base+"state")["home"]:
                break
        else:
            raise AssertionError(f"No home after rental expiry: {agent.reason}")
        assert sql("SELECT count(*) FROM home_rentals WHERE tenant='alice'") == "1"
    act("alice", "control.take")
    try:
        agent.tick()
    except Failure as error:
        assert error.code == "CONTROL_LOST"
    else:
        raise AssertionError("Agent continued after manual takeover")
    print("Frontier autonomous rent: skipped over-budget offer, signed, walked to venue, resumed waiting, paid once, takeover passed")


def frontier_reconnect():
    from town_agent import Agent, Client, Failure, Reconnect

    base = "/api/v2/game/"

    class RotatingSession(Client):
        def __init__(self):
            super().__init__(url)
            self.set_session(dict(access_token="access0", refresh_token="refresh0"))
            self.calls = []
            self.rotation = 0
            self.lose_refresh = False

        def request(self, origin, path, body=None, token=None):
            self.calls.append(path)
            if path == "/api/v1/auth/refresh":
                if body["refresh_token"] != f"refresh{self.rotation}":
                    raise Failure(401, "invalid_refresh_token")
                self.rotation += 1
                if self.lose_refresh:
                    raise ConnectionResetError("synthetic lost refresh response")
                return dict(access_token=f"access{self.rotation}", refresh_token=f"refresh{self.rotation}")
            assert path == "/api/v2/game/control"
            assert token == f"access{self.rotation}"
            return {"client_id": "same-client"}

    session = RotatingSession()
    session.refresh_at = 0
    assert session.game("game/control") == {"client_id": "same-client"}
    assert session.calls == ["/api/v1/auth/refresh", "/api/v2/game/control"]
    session.refresh_at = 0
    session.lose_refresh = True
    try:
        Reconnect(lambda _: None).run(lambda: session.game("game/control"))
    except Failure as error:
        assert error.code == "AGENT_SESSION_ENDED"
    else:
        raise AssertionError("Agent did not stop after losing a rotated refresh token")
    assert session.calls[2:] == ["/api/v1/auth/refresh"] * 2
    assert session.token is None and session.refresh is None

    def control(kind):
        return api(base+"action", data=dict(type="control."+kind, args={}, key=str(uuid.uuid4()),
                                            expected_version=api(base+"state")["revision"]))

    class InterruptedClient(Client):
        def __init__(self):
            super().__init__(url, token="agent:alice")
            self.sent = []
            self.lose_reply = True

        def game(self, path, body=None):
            if path == "game/action":
                self.sent.append(body)
                if self.lose_reply:
                    self.lose_reply = False
                    super().game(path, body)
                    raise ConnectionResetError("synthetic lost receipt")
            return super().game(path, body)

    control("grant")
    client = InterruptedClient()
    agent = Agent(client, client.game("game/control"))
    agent.decide = lambda state, here: agent.move(here, (1, 0))
    sleeps = []
    Reconnect(sleeps.append).run(agent.tick)
    assert sleeps == [1] and len(client.sent) == 2 and client.sent[0] == client.sent[1]
    assert api(base+"state")["location"]["x"] == 1
    assert agent.pending_action is None

    client.lose_reply = True
    sql("UPDATE players SET last_move=0 WHERE id='alice'")
    try:
        Reconnect(lambda _: control("take")).run(agent.tick)
    except Failure as error:
        assert error.code == "CONTROL_LOST"
    else:
        raise AssertionError("Agent did not stop after control was taken during outage")
    assert len(client.sent) == 3
    assert api(base+"state")["location"]["x"] == 2
    print("Reconnect: reused lost action receipt, and stopped before replay after takeover")


def frontier_agent_cli():
    import town_agent
    from unittest.mock import patch
    from types import SimpleNamespace

    base = "/api/v2/game/"

    def act(user, kind, **args):
        return api(base+"action", user, dict(type=kind, args=args, key=str(uuid.uuid4()),
                   expected_version=api(base+"state", user)["revision"]))["result"]

    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('cli-wood','alice','wood',8,'fixture'),('cli-wheat','bob','crop:1',2,'fixture')")
    order = act("bob", "commission.publish", venue_id="tower_center", recipe="flour",
                runs=1, fee=100, deadline_seconds=600)["id"]
    client = town_agent.Client(url, token="agent:alice")
    before = client.game("game/state")
    assert any(row["item"] == "wood" and 0 < row["income"] < 100
               for row in client.game("game/market")["previews"])
    phases = []

    def advance(delay):
        nonlocal now
        if not phases:
            assert delay == 3
            assert client.game("game/control")["control"]["mode"] != "agent"
            act("alice", "control.grant")
            phases.append("granted")
            now += 721
        elif phases == ["granted"]:
            assert delay == 0.25 and not writes  # journal restored; observe again before acting
            phases.append("restored")
        elif phases == ["granted", "restored"]:
            assert sql(f"SELECT worker,status FROM frontier_commissions WHERE id='{order}'") == "alice|running"
            act("alice", "control.take")
            phases.append("taken")
        else:
            raise AssertionError("CLI did not stop after takeover")

    # Advance only the agent clock during authorization, leaving the game lease intact.
    now = time.monotonic()
    clock = SimpleNamespace(sleep=advance, monotonic=lambda: now)
    requests = []
    writes = []
    original = town_agent.Client.game

    def observe(self, path, body=None):
        if path == "game/action":
            writes.append(body["type"])
        return original(self, path, body)

    class Account(http.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            requests.append((self.path, data, self.headers.get("Authorization")))
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(dict(access_token="agent:alice",
                                            refresh_token=f"fixture-{len(requests)}")).encode())

    with http.ThreadingHTTPServer(("127.0.0.1", 0), Account) as account:
        worker = threading.Thread(target=account.serve_forever, daemon=True)
        worker.start()
        try:
            origin = f"http://127.0.0.1:{account.server_port}"
            argv = ["town_agent.py", "--game", url, "--account", origin, "--autonomous", "--memory", ":memory:"]
            with patch.object(sys, "argv", argv), patch.dict(os.environ, {"TOWN_AGENT_KEY": "fixture"}), \
                    patch.object(town_agent, "time", clock), patch.object(town_agent.Client, "game", observe):
                assert town_agent.main() == 0
        finally:
            account.shutdown()
            worker.join()
    assert requests == [("/api/v1/auth/agent-login", {"key": "fixture"}, None),
                        ("/api/v1/auth/refresh", {"refresh_token": "fixture-1"}, None),
                        ("/api/v1/auth/logout", {}, "Bearer agent:alice")]
    assert writes == ["commission.accept"], writes
    assert phases == ["granted", "restored", "taken"]
    after = client.game("game/state")
    assert after["inventory"] == before["inventory"] and after["wallet"] == before["wallet"]
    print("Autonomous CLI: separate account login and refresh, waited for grant, preferred commission over sale, stopped after takeover")


def frontier_adaptive():
    from town_agent import Agent, Client, ModelChoice

    base = "/api/v2/game/"

    def act(user, kind, **args):
        return api(base+"action", user, dict(type=kind, args=args, key=str(uuid.uuid4()),
                   expected_version=api(base+"state", user)["revision"]))["result"]

    act("alice", "control.grant")
    client = Client(url, token="agent:alice")
    agent = Agent(client, client.game("game/control"), adaptive=True)
    for _ in range(100):
        agent.tick()
        sql("UPDATE players SET last_move=0 WHERE id='alice'")
        if api(base+"state")["work"]:
            break
    else:
        raise AssertionError(f"No work without a commission: {agent.reason}")
    sql("UPDATE gather_nodes SET finish_at=clock_timestamp()-interval '1 second' WHERE worker='alice'")
    sql("UPDATE frontier_fishing_jobs SET finish_at=clock_timestamp()-interval '1 second' WHERE worker='alice'")
    api(base+"state")
    sql("UPDATE players SET x=5000,y=5000,view_epoch=view_epoch+1,last_move=0 WHERE id='alice'; "
        "INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('adaptive-wood','alice','wood',10,'fixture'),('adaptive-wheat','bob','crop:1',6,'fixture')")
    offer = max((p for p in api(base+"market")["previews"] if p["item"] in ("wood", "stone")),
                key=lambda p: p["income"])
    assert offer["income"] > 1

    def publish(fee):
        return act("bob", "commission.publish", venue_id="tower_center", recipe="flour",
                   runs=1, fee=fee, deadline_seconds=600)["id"]

    low = publish(1)
    starting = api(base+"state")["wallet"]["available_coins"]
    if "--with-model" in sys.argv:
        class DecisionEndpoint(http.BaseHTTPRequestHandler):
            reply = b'{"choices":[{"message":{"content":"commission"}}]}'
            status = 200
            requests = []

            def log_message(self, *_):
                pass

            def do_POST(self):
                payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                self.requests.append((self.path, self.headers.get("Authorization"), payload))
                self.send_response(self.status)
                self.end_headers()
                self.wfile.write(self.reply)

        with http.ThreadingHTTPServer(("127.0.0.1", 0), DecisionEndpoint) as mock:
            worker = threading.Thread(target=mock.serve_forever, daemon=True)
            worker.start()
            try:
                origin = f"http://127.0.0.1:{mock.server_port}"
                agent.model_choice = ModelChoice(origin, "fixture", "model-only")
                candidate = agent.choose_goal(client.game("game/state"), (0, 0))
                assert candidate[:2] == ("commission.accept", {"id": low})
                [(path, auth, payload)] = DecisionEndpoint.requests
                assert path == "/v1/chat/completions" and auth == "Bearer model-only"
                assert json.loads(payload["messages"][1]["content"]) == {
                    "sale_income": offer["income"], "commission_fee": 1, "runs": 1}
                for reply, status in ((b'{"choices":[{"message":{"content":"rental.sign"}}]}', 200),
                                      (b" " * 32769, 200), (b"unavailable", 503)):
                    DecisionEndpoint.reply, DecisionEndpoint.status = reply, status
                    agent.model_choice = ModelChoice(origin, "fixture")
                    candidate = agent.choose_goal(client.game("game/state"), (0, 0))
                    assert candidate[0] == "market.sell"

                from town_agent import Failure
                from unittest.mock import patch

                for answer in ("commission", "sale", None):
                    def interrupted_choice(*args):
                        act("alice", "control.take")
                        act("alice", "control.grant")
                        return answer

                    before = client.game("game/state")
                    with patch.object(agent.model_choice, "choose", side_effect=interrupted_choice) as choose, \
                            patch.object(client, "game", wraps=client.game) as calls:
                        try:
                            agent.tick()
                        except Failure as error:
                            assert error.code == "CONTROL_LOST", error
                        else:
                            raise AssertionError("old decision survived takeover")
                        choose.assert_called_once()
                        assert not any(c.args[0] == "game/action" and c.args[1]["type"] != "control.renew"
                                       for c in calls.call_args_list)
                        assert agent.pending_action is None
                    after = client.game("game/state")
                    assert after["wallet"] == before["wallet"] and after["inventory"] == before["inventory"]
                    assert sql(f"SELECT status FROM frontier_commissions WHERE id='{low}'") == "open"
                    agent = Agent(client, client.game("game/control"), adaptive=True, model_choice=agent.model_choice)
                print("Model takeover: sale, commission and fallback stopped before submission")
            finally:
                mock.shutdown()
                worker.join()
        agent.model_choice = None
        print("Adaptive model: selected an existing action, scoped request, rejected invalid and unavailable replies")
    agent.tick()
    assert api(base+"state")["wallet"]["available_coins"] == starting + offer["income"]
    assert sql(f"SELECT status FROM frontier_commissions WHERE id='{low}'") == "open"
    high = publish(100)

    lost_accept = "--lost-accept" in sys.argv

    def accept_order(expected):
        if not lost_accept:
            agent.tick()
            return
        from unittest.mock import patch
        from town_agent import Reconnect
        send = client.game
        attempts = []
        delays = []
        before = client.game("game/state")["wallet"]

        def lose_accept(path, body=None):
            reply = send(path, body)
            if path == "game/action" and body["type"] == "commission.accept":
                attempts.append((json.dumps(body, sort_keys=True), reply))
                if len(attempts) == 1:
                    assert body["args"]["id"] == expected
                    assert sql(f"SELECT worker,status FROM frontier_commissions WHERE id='{expected}'") == "alice|running"
                    raise ConnectionResetError("lost commission acceptance after commit")
            return reply

        with patch.object(client, "game", side_effect=lose_accept):
            Reconnect(delays.append).run(agent.tick)
        assert delays == [1] and len(attempts) == 2 and attempts[0] == attempts[1]
        key = json.loads(attempts[0][0])["key"]
        assert client.game("game/receipts/" + key) == attempts[0][1]
        assert agent.pending_action is None and client.game("game/state")["wallet"] == before
        assert sql(f"SELECT status FROM frontier_commissions WHERE id='{low}'") == "open"

    if "--with-rival" in sys.argv:
        from unittest.mock import patch
        # Keep the total funded by Bob's initial wallet and use the remaining two wheat.
        rival_order = publish(50)
        cached = client.game("game/commissions")
        before = client.game("game/state")
        send = client.game
        attempts = []

        def race(path, body=None):
            if path == "game/commissions":
                return cached
            if path == "game/action" and body["type"] == "commission.accept":
                attempts.append((body["args"]["id"], body["key"]))
                if len(attempts) == 1:
                    assert attempts[0][0] == high
                    act("eve", "commission.accept", id=high)
            return send(path, body)

        with patch.object(client, "game", side_effect=race):
            agent.tick()
            assert "COMMISSION_UNAVAILABLE" in agent.reason and agent.pending_action is None, agent.reason
            after = client.game("game/state")
            assert after["wallet"] == before["wallet"] and after["inventory"] == before["inventory"]
            accept_order(rival_order)
        assert [order for order, key in attempts] == [high, rival_order] + ([rival_order] if lost_accept else [])
        if lost_accept:
            assert attempts[1] == attempts[2]
        assert attempts[0][1] != attempts[1][1]
        assert sql(f"SELECT worker,status FROM frontier_commissions WHERE id='{high}'") == "eve|running"
        assert sql(f"SELECT worker,status FROM frontier_commissions WHERE id='{rival_order}'") == "alice|running"
        assert agent.tick() >= 1
        sql("UPDATE frontier_commissions SET finishes_at=clock_timestamp()-interval '1 second' WHERE status='running'")
        for _ in range(50):
            if sql("SELECT count(*) FROM frontier_commissions WHERE status='done'") == "2":
                break
            time.sleep(.1)
        else:
            raise AssertionError("competing commissions did not settle")
        for _ in range(2):
            assert client.game("game/state")["wallet"]["available_coins"] == starting + offer["income"] + 50
            assert api(base+"state", "eve")["wallet"]["available_coins"] == 300
        assert sql(f"SELECT status FROM frontier_commissions WHERE id='{low}'") == "open"
        if lost_accept:
            assert sql("SELECT count(*) FROM ledger WHERE player='alice' AND delta=50") == "1"
            assert sql("SELECT count(*) FROM ledger WHERE player='eve' AND delta=100") == "1"
            print("Lost fallback receipt: rejected key replaced, accepted key replayed, both payouts unique")
        print("Commission rivalry: lost top order, skipped stale listing, accepted next order, both workers paid once")
        return
    before = client.game("game/state")["wallet"]
    accept_order(high)
    assert sql(f"SELECT worker,status FROM frontier_commissions WHERE id='{high}'") == "alice|running"
    assert agent.tick() >= 1
    assert agent.reason == "等待已接代工自动结算"
    sql(f"UPDATE frontier_commissions SET finishes_at=clock_timestamp()-interval '1 second' WHERE id='{high}'")
    for _ in range(50):
        if sql(f"SELECT status FROM frontier_commissions WHERE id='{high}'") == "done":
            break
        time.sleep(.1)
    else:
        raise AssertionError("Adaptive commission did not settle")
    if "--lost-accept" in sys.argv:
        for _ in range(2):
            assert client.game("game/state")["wallet"]["available_coins"] == before["available_coins"] + 100
        assert sql("SELECT count(*) FROM ledger WHERE player='alice' AND delta=100") == "1"
        assert sql(f"SELECT status FROM frontier_commissions WHERE id='{low}'") == "open"
        print("Lost accept: original request and receipt replayed, one payout, other commission untouched")
    act("bob", "commission.cancel", id=low)
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) VALUES "
        "('adaptive-reserve','alice','wood',10,'fixture')")
    assert api(base+"state")["wallet"]["available_coins"] >= 250
    agent.tick()
    assert "采集可达材料" in agent.reason
    assert sql("SELECT quantity FROM inventory_batches WHERE id='adaptive-reserve'") == "10"
    print("Adaptive agent: gathered without orders, compared sale and commission, then gathered while keeping building materials")


def frontier_adaptive_weather():
    from datetime import datetime, timedelta
    from town_agent import Agent, Client

    base = "/api/v2/game/"
    sql("UPDATE players SET x=4974,y=5001,last_move=0 WHERE id='alice'")
    state = api(base+"state")
    api(base+"action", data=dict(type="control.grant", args={}, key=str(uuid.uuid4()),
                                expected_version=state["revision"]))
    client = Client(url, token="agent:alice")
    agent = Agent(client, client.game("game/control"), adaptive=True)
    # Exercise the policy with controlled observations, leaving server time and
    # weather authoritative for the actual fishing command and its duration.
    state = client.game("game/state")
    now = datetime.fromisoformat(state["server_time"])
    observed = state | {"weather": dict(current="sunny", next="sunny",
                                        changes_at=(now+timedelta(minutes=1)).isoformat())}
    here = (-26, 1)
    assert agent.choose_goal(observed, here)[0] != "work.fish"
    observed["weather"] = dict(current="sunny", next="rain",
                               changes_at=(now+timedelta(seconds=5)).isoformat())
    approach = agent.choose_goal(observed, (-26, 0))
    assert approach[:3] == ("move.step", dict(dx=0, dy=1), here), approach
    waiting = agent.choose_goal(observed, here)
    assert waiting[0] is None and "等待预报降雨" in agent.reason and 0 < waiting[3] <= 5
    observed["weather"] = dict(current="sunny", next="rain",
                               changes_at=(now+timedelta(seconds=30)).isoformat())
    assert agent.rain_fishing(observed, here) is None
    for remaining in (1, 5):
        observed["weather"] = dict(current="rain", next="rain",
                                   changes_at=(now+timedelta(seconds=remaining)).isoformat())
        assert agent.choose_goal(observed, here)[:2] == ("work.fish", dict(x=-26, y=2))
        assert agent.choose_goal(observed, (-26, 0))[:3] == ("move.step", dict(dx=0, dy=1), here)
    observed["weather"]["changes_at"] = state["server_time"]
    assert agent.rain_fishing(observed, here) is None
    observed["weather"] = dict(current="rain", next="sunny",
                               changes_at=(now+timedelta(seconds=1)).isoformat())
    assert agent.choose_goal(observed, here)[0] != "work.fish"
    observed["weather"]["changes_at"] = (now+timedelta(minutes=1)).isoformat()
    choice = agent.choose_goal(observed, here)
    assert choice[:2] == ("work.fish", dict(x=-26, y=2))
    job = agent.act(state, choice[0], **choice[1])["result"]
    assert job["duration_ms"] == (40500 if job["weather"] == "rain" else 45000)
    sql("UPDATE frontier_fishing_jobs SET finish_at=clock_timestamp()-interval '1 second'")
    assert any(b["item"] == "fish" for b in api(base+"state")["inventory"])
    sql("UPDATE players SET x=5000,y=5000,view_epoch=view_epoch+1 WHERE id='alice'")
    balance = api(base+"state")["wallet"]["available_coins"]
    from town_agent import Reconnect
    from unittest.mock import patch

    send = client.game
    attempts = []

    def lose_sale_reply(path, body=None):
        reply = send(path, body)
        if path == "game/action" and body["type"] == "market.sell":
            attempts.append((json.dumps(body, sort_keys=True), reply))
            if len(attempts) == 1:
                raise ConnectionResetError("lost fish sale receipt after commit")
        return reply

    delays = []
    with patch.object(client, "game", side_effect=lose_sale_reply):
        Reconnect(delays.append).run(agent.tick)
    assert delays == [1] and len(attempts) == 2 and attempts[0] == attempts[1]
    assert agent.pending_action is None
    request = json.loads(attempts[0][0])
    key = str(uuid.UUID(request["key"]))
    receipt = api(base+"receipts/"+key, "agent:alice")
    assert receipt == attempts[0][1]
    result = receipt["result"]
    assert result["item"] == "fish" and result["quantity"] == 1 and result["income"] == 2
    assert result["batch_id"] == request["args"]["batch_id"]
    after = api(base+"state")
    assert after["wallet"]["available_coins"] == balance + 2
    assert not any(b["item"] == "fish" for b in after["inventory"])
    assert sql(f"SELECT s.item,s.quantity,s.income,m.batch,m.delta,l.delta,l.balance "
               f"FROM frontier_official_sales s JOIN material_log m ON m.operation=s.request_key "
               f"AND m.owner=s.owner AND m.item=s.item JOIN ledger l ON l.player=s.owner AND l.key=s.request_key "
               f"WHERE s.owner='alice' AND s.request_key='{key}'") == (
                   f"fish|1|2|{result['batch_id']}|-1|2|{balance+2}")
    print("Adaptive weather: fish sale replay matched one receipt, one batch debit and one wallet credit")

    # Exercise the real planner and retry path with deterministic map observations.
    # The two nodes straddle a view change; a stale target must stay on cooldown.
    from town_agent import Failure
    snapshot = client.game("game/state")
    control = client.game("game/control")
    snapshot["inventory"] = []
    snapshot["location"].update(x=0, y=0, tower_id=None, market_venue_id=None)
    snapshot["weather"].update(current="sunny", next="sunny")
    snapshot["home"] = {"level": 1}
    snapshot["work"] = None
    targets = []

    def observe(path, body=None):
        if path == "game/control":
            return control
        if path == "game/state":
            return snapshot
        if path == "game/tasks":
            return {"tasks": []}
        if path.startswith("worlds/"):
            return dict(origin_x=-80, origin_y=-80, width=120, tiles=[0] * 14400,
                        decorations=[dict(x=x, y=0, item="wood", working=False, generation=1, kind=1)
                                     for x in (1, -1)], home_cells=[], farm_cells=[], market_cells=[],
                        facility_cells=[], village_entries=[])
        if path == "game/action" and body["type"] == "control.renew":
            assert body["args"]["reason"] and body["args"]["control_epoch"] == control["control"]["epoch"]
            return {"result": {}}
        assert path == "game/action" and body["type"] == "work.gather", (path, body)
        targets.append(body["args"]["x"])
        if len(targets) == 1:
            raise Failure(409, "NODE_CHANGED")
        return {"result": {}}

    with patch.object(client, "game", side_effect=observe), patch("town_agent.time.monotonic", return_value=100) as clock:
        planner = Agent(client, control, adaptive=True)
        planner.tick()
        assert targets == [1] and (1, 0) in planner.failed
        snapshot["view_epoch"] += 1
        planner.tick()
        assert targets == [1, -1], targets
        clock.return_value = 120
        snapshot["location"]["world_id"] = "other"
        planner.tick()
        assert targets[-1] == 1 and not planner.failed
        planner.failed[(1, 0)] = 121
        clock.return_value = 122
        planner.tick()
        assert targets[-1] == 1 and not planner.failed
    print("Adaptive contention (controlled observations): replan across view changes, world reset and expiry passed")


def frontier_autonomous_village(recruit=False):
    from town_agent import Agent, Client, Failure

    base = "/api/v2/game/"
    plan = dict(name="同路村", world_id="bay", center=[300, 300], leader="alice",
                founders=dict(alice=0, bob=3000, eve=0))

    def act(user, kind, **args):
        return api(base+"action", user, dict(type=kind, args=args, key=str(uuid.uuid4()),
                   expected_version=api(base+"state", user)["revision"]))["result"]

    sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM "
        "generate_series(5268,5332) x,generate_series(5295,5306) y; "
        "UPDATE players SET y=5300,x=CASE id WHEN 'alice' THEN 5298 "
        "WHEN 'bob' THEN 5273 ELSE 5327 END; UPDATE players SET balance=3500 WHERE id='bob'")
    if recruit:
        api(base+"join", "charlie", dict(key=str(uuid.uuid4()), world_id="bay",
            tower_id="tower_center", appearance_version="default"))
        sql("UPDATE players SET x=CASE id WHEN 'alice' THEN 5296 WHEN 'bob' THEN 5283 ELSE 5320 END, "
            "y=5300, last_seen=CASE WHEN id='eve' THEN now()-interval '1 hour' ELSE now() END")
    agents = {}
    for resident in plan["founders"]:
        act(resident, "control.grant")
        client = Client(url, token="agent:"+resident)
        options = dict(village_plan=plan)
        if recruit:
            options = (dict(recruit=(plan["name"], "bob")) if resident == "alice" else
                       dict(trust_founder="alice" if resident == "eve" else "eve"))
        agents[resident] = Agent(client, client.game("game/control"), **options)
    if recruit:
        agents["alice"].tick()
        moved = api(base+"state")["location"]
        assert (moved["x"], moved["y"]) == (297, 300)
        assert api(base+"village", "bob")["proposals"] == []
        sql("UPDATE players SET last_move=0 WHERE id='alice'")
        eve = agents["eve"]
        eve.trust_founder = "bob"
        for _ in range(8):
            agents["alice"].tick()
            sql("UPDATE players SET last_move=0 WHERE id='alice'")
            if api(base+"village", "bob")["proposals"]:
                break
        else:
            raise AssertionError("Recruiter did not find and reach the overlapping founding area")
        first = api(base+"village", "charlie")["proposals"][0]["id"]
        assert api(base+"village", "eve")["proposals"] == []
        agents["alice"].recruit_deadline = 0
        agents["alice"].tick()
        assert api(base+"village", "charlie")["proposals"][0]["status"] == "cancelled"
        sql("UPDATE players SET last_seen=now() WHERE id IN ('bob','eve','charlie')")
        agents["alice"].tick()
        replacement = api(base+"village", "eve")["proposals"][0]
        assert replacement["id"] != first and replacement["status"] == "pending"
        assert len(api(base+"village", "charlie")["proposals"]) == 1
        state = eve.client.game("game/state")
        assert eve.recruit_village(state, (320, 300)) is None
        eve.trust_founder = "alice"
    for _ in range(18):
        for agent in agents.values():
            agent.tick()
        sql("UPDATE players SET last_move=0")
        proposals = api(base+"village", "bob")["proposals"]
        if proposals and proposals[0]["pending"] == 1:
            break
    else:
        raise AssertionError({resident: agent.reason for resident, agent in agents.items()})
    proposal = proposals[0]
    assert (proposal["x"], proposal["y"], proposal["approved"]) == (300, 300, False)
    assert sql("SELECT count(*) FROM frontier_villages") == "0"
    assert api(base+"state", "bob")["wallet"]["available_coins"] == 3500
    try:
        agents["bob"].act(api(base+"state", "bob"), "village.vote", id=proposal["id"], approve=True)
    except Failure as error:
        assert error.code == "HUMAN_APPROVAL_REQUIRED"
    else:
        raise AssertionError("Agent approved deferred founding payment")
    act("bob", "control.take")
    act("bob", "village.vote", id=proposal["id"], approve=True)
    agents["alice"].tick()
    for resident in plan["founders"]:
        assert api(base+"state", resident)["village"]["id"] == proposal["id"]
    agents["alice"].tick()
    assert api(base+"state", "bob")["wallet"]["available_coins"] == 500
    assert sql(f"SELECT count(*),sum(delta) FROM ledger WHERE key='village:{proposal['id']}:founding'") == "1|-3000"
    print("Autonomous village: three independently controlled residents met, consented, paid once and founded")


def frontier_homestead():
    base = "/api/v2/game/"
    def state_of(user):
        return api(base+"state", user)
    def command(user, kind, status=200, **args):
        req = dict(key=str(uuid.uuid4()), expected_version=state_of(user)["revision"],
                   type=kind, args=args)
        result = api(base+"action", user, req, status)
        if status == 200:
            assert api(base+"action", user, req) == result
            return result["result"]
        return result
    def chunk(user, cx, cy):
        epoch = state_of(user)["view_epoch"]
        return api(f"/api/v2/worlds/bay/chunks/{cx}/{cy}?view_epoch={epoch}",user)
    def await_sql(query, expected):
        for _ in range(30):
            if sql(query) == expected:
                return
            time.sleep(.1)
        raise AssertionError(query)

    # Position/clock fixtures only: all production, spending and grants via the API.
    sql("UPDATE players SET x=5024,y=5001,last_move=0,view_epoch=view_epoch+1,"
        "tower_ready_at=NULL,home_ready_at=NULL")
    first = dict(x=24,y=2,generation=1)
    barrier = threading.Barrier(2)
    def race(user):
        rev = state_of(user)["revision"]
        barrier.wait()
        response = api(base+"action",user,dict(type="work.gather",args=first,
                       key=str(uuid.uuid4()),expected_version=rev), (200,409))
        return user,response
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        results = dict(pool.map(race, ["alice","bob"]))
    assert sorted(r["ok"] for r in results.values()) == [False,True]
    user = next(u for u,r in results.items() if r["ok"])
    other = "bob" if user=="alice" else "alice"
    assert results[other]["error"]["code"] == "NODE_CHANGED"
    assert results[user]["result"]["duration_ms"] == 45000
    command(user,"move.step",409,dx=0,dy=1)
    command(user,"move.teleport",409,mode="home")
    assert state_of(user)["work"]["item"]=="wood"
    stop()
    sql("UPDATE gather_nodes SET finish_at=now()-interval '1 second'")
    start()
    await_sql("SELECT count(*) FROM material_log", "1")
    assert state_of(user)["inventory"][0]["quantity"] == 2
    assert not state_of(other)["inventory"]
    assert sql("SELECT regrow_at BETWEEN now()+interval '119 minutes' AND now()+interval '2 hours' FROM gather_nodes")=="t"
    command(user,"move.step",dx=0,dy=1)
    sql("UPDATE gather_nodes SET regrow_at=now()-interval '1 second'")
    await_sql("SELECT regrow_at>now() FROM gather_nodes","t")
    sql("UPDATE players SET y=5001,last_move=0")
    sql("UPDATE gather_nodes SET regrow_at=now()-interval '1 second'")
    await_sql("SELECT generation FROM gather_nodes","2")
    command(user,"work.gather",409,**first)
    task=command(user,"work.gather",**(first|dict(generation=2)))
    command(other,"work.stop",409,work_id=task["work_id"])
    command(user,"work.stop",work_id=task["work_id"])
    command(user,"work.gather",**(first|dict(generation=2)))
    command(user,"move.step",dx=-1,dy=0)
    assert state_of(user)["work"] is None

    nodes = [n for cx in (41,42) for n in chunk(user,cx,41)["decorations"]
             if 24<=n["x"]<=98 and abs(n["y"])==2 and n["generation"]==1]
    worked = {"wood": 45000, "stone": 0}
    for item, target in (("wood",19),("stone",10)):
        todo = [n for n in nodes if n["item"]==item][:target]
        assert len(todo)==target
        for n in todo:
            sql(f"UPDATE players SET x={5000+n['x']},y={5000+n['y']//2} WHERE id='{user}'")
            job = command(user,"work.gather",x=n["x"],y=n["y"],generation=1)
            if item == "stone" and not worked[item]:
                assert job["duration_ms"] == 60000
            worked[item] += job["duration_ms"]
            sql(f"UPDATE gather_nodes SET finish_at=now()-interval '1 second' WHERE worker='{user}'")
            # Resolve the due job before changing its required standing position.
            s = state_of(user)
            assert s["work"] is None
        if item=="wood":
            assert sum(b["quantity"] for b in s["inventory"])==40
            sql(f"UPDATE players SET x=5124,y=5006 WHERE id='{user}'")
            sql("INSERT INTO terrain_overlays SELECT 'bay',x,y,2 FROM generate_series(5121,5126) x,"
                "generate_series(5003,5010) y")
            assert command(user,"home.build",(409,),cx=124,cy=6)["error"]["code"]=="MATERIALS_REQUIRED"
            after = state_of(user)["inventory"]
            assert after == s["inventory"], (s["inventory"],after)
    assert s["skills"]["logging"]["worked_ms"] == worked["wood"]
    assert s["skills"]["quarrying"]["worked_ms"] == worked["stone"]
    assert sorted((b["item"],b["quantity"]) for b in s["inventory"]) == [("stone",20),("wood",20),("wood",20)]
    sql(f"UPDATE players SET x=5123,y=5003 WHERE id='{user}'")
    assert command(user,"home.build",(409,),cx=123,cy=3)["error"]["code"]=="PROTECTED"
    sql(f"UPDATE players SET x=5124,y=5006 WHERE id='{other}'")
    command(user,"home.build",409,cx=124,cy=6)
    sql(f"UPDATE players SET x=5000,y=5000 WHERE id='{other}'")
    h = command(user,"home.build",cx=124,cy=6)
    assert (h["size"],h["interior_size"],h["level"])==(6,12,1)
    assert len(chunk(user,42,41)["home_cells"])==37
    command(user,"home.build",409,cx=124,cy=6)
    assert not state_of(user)["inventory"] and state_of(user)["wallet"]["available_coins"]==200
    assert sql("SELECT sum(delta),count(*) FROM material_log")=="0|33"
    sql("UPDATE players SET last_move=0")
    command(user,"move.step",409,dx=0,dy=-1)
    command(user,"move.teleport",400,mode="home")
    tower=command(user,"move.teleport",mode="tower",target_id="tower_ne")
    command(user,"move.teleport",mode="tower",target_id="tower_sw")
    home=command(user,"move.teleport",mode="home")
    assert (home["x"],home["y"])==(124,9)
    assert home["tower_ready_at"]==tower["tower_ready_at"] and home["home_ready_at"]
    stop()
    start()
    assert state_of(user)["cooldowns"]=={k:home[k] for k in ("tower_ready_at","home_ready_at")}
    command(user,"move.teleport",429,mode="tower",target_id="tower_ne")
    sql("UPDATE players SET tower_ready_at=now()-interval '1 second'")
    command(user,"move.teleport",mode="tower",target_id="tower_ne")
    command(user,"move.teleport",429,mode="home")
    print("Frontier F03-01: gathering race, restart, regrowth, 40 wood + 20 stone, house and independent cooldowns passed")


def file_test():
    import base64
    png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
    files("avatar", "alice", b"bad", 400)
    avatar = json.loads(files("avatar", "alice", png))["id"]
    assert state()["avatar"] == avatar and files(avatar, "bob").startswith(b"\x89PNG")
    resident = (Path(__file__).resolve().parents[2] / "assets/town/resident-default.png").read_bytes()
    files("sprite", "alice", png, 400)
    files("sprite", "alice", resident + bytes(65536), 400)
    assert state()["sprite"] is None
    first = json.loads(files("sprite", "alice", resident))["id"]
    assert state()["sprite"] == first and files(first, "bob") == resident
    second = json.loads(files("sprite", "alice", resident))["id"]
    assert first != second and state()["sprite"] == second
    files(first, "alice", status=409)
    do("reset_sprite")
    assert state()["sprite"] is None and state()["avatar"] == avatar
    files(second, "bob", status=409)
    print("32px sprite size checks, replacement, reset and avatar isolation passed")
    attachment = json.loads(files("attachment", "alice", b"test document"))["id"]
    files(attachment, "bob", status=409)
    do("say", "eve", 409, channel="hall", text="other", attachment=attachment)
    do("say", channel="dm", target="bob", text="document", attachment=attachment)
    do("say", "alice", 409, channel="hall", text="repeat", attachment=attachment)
    message = api("/api/v1/social?channel=dm&other=alice", "bob")["items"][-1]
    assert message["attachment"] == attachment and files(attachment, "bob") == b"test document"
    files(attachment, "eve", status=409)
    sql(f"UPDATE posts SET hidden=true WHERE id={message['id']}")
    files(attachment, "bob", status=409)
    orphan = json.loads(files("attachment", "alice", b"unsent"))["id"]
    sql(f"UPDATE town_files SET discard_at=now() WHERE id='{orphan}'")
    print("S3 avatar, attachment, ownership and visibility passed")
    return avatar


def test():
    start()
    api("/")
    api("/game.js")
    api("/resident-default.png")
    assert sql("SELECT max(version) FROM game_schema") == "10"
    api("/api/v1/auth/login", data={}, status=404)
    api("/api/v1/game/join", "pending", {}, 401)
    api("/api/v1/game/state", "invalid", status=401)
    with cf.ThreadPoolExecutor(16) as pool:
        joins = list(
            pool.map(
                lambda u: api("/api/v1/game/join", u, {}),
                ["alice", "bob", "eve", "alice"] * 4,
            )
        )
    assert len({(p["ox"], p["oy"]) for p in joins}) == 3
    assert sql("SELECT count(*) FROM ledger") == "3"
    p = state()
    assert len(p["crops"]) == 15 and sum(c["multiplier"] == 2 for c in p["crops"]) == 3
    base = "/api/v1/worlds/bay/chunks/"
    assert len(api(base + "83/83")["tiles"]) == 1600
    api(base + "84/0", status=400)
    pos = dict(x=p["x"], y=p["y"])
    key = str(uuid.uuid4())
    do("till", "bob", 400, wet=False, **pos)
    with cf.ThreadPoolExecutor(4) as pool:
        results = list(
            pool.map(lambda _: do("till", key=key, wet=False, **pos), range(4))
        )
    assert all(r["coins"] == 162 for r in results) and state()["coins"] == 162
    do("till", expect=409, key=key, wet=True, **pos)
    do("sow", expect=400, crop=0, **pos)
    do("sow", crop=1, **pos)
    do("harvest", expect=400, **pos)
    sql(
        "UPDATE players SET farm=jsonb_set(farm,ARRAY['fields','%d,%d','plant','ready'],'0') WHERE id='alice'"
        % (p["x"], p["y"])
    )
    do("harvest", **pos)
    batch = state()["farm"]["bag"][0]["id"]
    do("sell", batch=batch)
    do("sell", expect=400, batch=batch)
    assert (
        int(sql("SELECT sum(delta) FROM ledger WHERE player='alice'"))
        == state()["coins"]
    )
    do("step", expect=400, dx=2, dy=0)
    do("step", dx=1, dy=0)
    do("step", expect=429, dx=1, dy=0)
    for l in [-1, 0, 1, 2, 3]:
        cells = [2] * (256 if l == 3 else 1024)
        do("design", layer=l, revision=0, cells=cells)
        do("design", expect=409, layer=l, revision=0, cells=cells)
        do("design", layer=l, revision=1, cells=[5] * len(cells))
        do("restore", layer=l, revision=2, source=1)
        assert api("/api/v1/game/home/" + str(l)) == dict(revision=3, cells=cells)
    do("say", expect=409, channel="dm", target="bob", text="private")
    do("relation", other="bob", op="request")
    do("relation", "bob", other="alice", op="accept")
    do("say", channel="dm", target="bob", text="private")
    feed = "/api/v1/social?channel=dm&other=alice"
    assert not api(feed, "eve")["items"]
    dm = api(feed, "bob")
    assert dm["items"][0]["text"] == "private"
    assert sum(m["unread"] for m in dm["members"]) == 1
    do("read", "bob", other="alice", through=dm["items"][0]["id"])
    assert sum(m["unread"] for m in api(feed, "bob")["members"]) == 0
    do("say", channel="help", text="help")
    post = api("/api/v1/social?channel=help", "eve")["items"][0]["id"]
    do("close", "bob", 409, id=post)
    do("close", id=post)
    do("report", "eve", id=post)
    before = state()["coins"]
    do("offer", expect=409, text="too costly", amount=1000)
    assert state()["coins"] == before
    do("offer", text="parcel", amount=10)
    offer = api("/api/v1/social?channel=help")["items"][-1]["id"]
    assert state()["coins"] == before - 10
    do("close", expect=409, id=offer)
    do("bounty", "bob", op="claim", id=offer)
    do("bounty", "eve", 409, op="claim", id=offer)
    do("bounty", expect=409, op="cancel", id=offer)
    pay = str(uuid.uuid4())
    do("bounty", key=pay, op="pay", id=offer)
    do("bounty", key=pay, op="pay", id=offer)
    do("bounty", expect=409, op="pay", id=offer)
    assert api("/api/v1/game/state", "bob")["coins"] == 190
    assert any(note["subject"] == offer for note in state()["inbox"])
    do("acknowledge", through=state()["inbox"][-1]["id"])
    assert not state()["inbox"]
    do("offer", text="refund", amount=9)
    refund = api("/api/v1/social?channel=help")["items"][-1]["id"]
    do("bounty", id=refund, op="cancel")
    assert state()["coins"] == before - 10
    sql(
        "INSERT INTO posts(sender,target,channel,body) SELECT 'bob','alice','dm',n::text FROM generate_series(1,65) n"
    )
    conversation = "/api/v1/social?channel=dm&other=bob"
    first = api(conversation)["items"]
    assert len(first) == 50 and first[0]["text"] == "1" and first[-1]["text"] == "50"
    assert state()["unread"] == 65
    do("read", other="bob", through=first[-1]["id"])
    rest = api(conversation)["items"]
    assert state()["unread"] == 15 and len(rest) == 15 and rest[0]["text"] == "51"
    assert api(conversation + "&after=" + str(first[-1]["id"]))["items"] == rest
    do("read", other="bob", through=rest[-1]["id"])
    assert state()["unread"] == 0
    collaboration(p)
    if "--s3" in sys.argv:
        avatar = file_test()
    do("relation", "bob", other="alice", op="block")
    if "--s3" in sys.argv:
        files(avatar, "bob", status=409)
    do("say", expect=409, channel="dm", target="bob", text="blocked")
    assert not api(feed, "bob")["items"]
    # The last successful step put Alice immediately east of the initial field.
    # Overlay, state and ledger must agree before and after a restart.
    x, y = p["x"] + 1, p["y"]
    coins = state()["coins"]
    do("landscape", expect=409, tile=1, **pos)
    do("landscape", "bob", 400, tile=1, x=x, y=y)
    do("landscape", tile=7, x=x, y=y)
    assert state()["coins"] == coins - 10
    do("till", expect=409, wet=True, x=x, y=y)
    assert api(base + f"{x // 120}/{y // 120}")["tiles"][(y % 120) * 120 + x % 120] == 7
    assert state()["terrain"][f"{x},{y}"] == 7
    # Place the test fixture next to a boundary, then use real, timed moves.
    sql("UPDATE players SET x=119,y=1,last_move=0 WHERE id='alice'")
    assert do("step", dx=1, dy=0)["x"] == 120
    assert state()["x"] == 120
    c = api(base + "0/0")
    rock = next(
        (t for t in c["decorations"] if t["kind"] < 10 or t["kind"] >= 25), None
    )
    if rock is None:
        j = next(i for i, t in enumerate(c["tiles"]) if t in (3, 4))
        rock = {"x": j % 120, "y": j // 120}
    sql(
        "UPDATE players SET x=%d,y=%d,last_move=0 WHERE id='alice'"
        % (rock["x"] - 1, rock["y"])
    )
    do("step", expect=400, dx=1, dy=0)
    assert state()["x"] == rock["x"] - 1
    assert state()["exterior"] == [2] * 256
    old = state()
    stop()
    start()
    new = state()
    if "--s3" in sys.argv:
        for _ in range(30):
            if sql("SELECT count(*) FROM town_files WHERE discard_at IS NOT NULL") == "0":
                break
            time.sleep(.1)
        assert storage.list_objects_v2(Bucket="town-test")["KeyCount"] == 2
    assert all(old[k] == new[k] for k in ["coins", "farm", "x", "y", "ox", "oy"])
    assert new["terrain"] == old["terrain"]
    if "--browser" in sys.argv:
        browser_test()
    market()
    community()
    print("Game integration passed")


def market():
    def order(user, op, expect=200, key=None, **args):
        return do("market",user,expect,key=key or str(uuid.uuid4()),order=dict(op=op,**args))

    def coins(user):
        return api("/api/v1/game/state",user)["coins"]

    def listing(auction=True):
        batch=str(uuid.uuid4())
        sql(f"""UPDATE players SET farm=jsonb_set(farm,'{{bag}}',coalesce(farm->'bag','[]') ||
             jsonb_build_array(jsonb_build_object('id','{batch}','crop',1,'expires',floor(extract(epoch from now()))+600)))
             WHERE id='alice'""")
        args=dict(auction=auction,batch=batch,price=50,seconds=60)
        order("alice","list",409,**(args|dict(seconds=610)))
        order("bob","list",409,**args)
        k=str(uuid.uuid4())
        a=order("alice","list",key=k,**args)
        assert order("alice","list",key=k,**args)==a
        order("alice","list",409,**args)
        return a["id"]

    initial=coins("alice")
    sale=listing(False)
    assert api("/api/v1/market")["items"][0]["id"]==sale
    order("alice","buy",409,id=sale,price=50)
    order("bob","buy",409,id=sale,price=49)
    order("eve","cancel",409,id=sale)
    sql("INSERT INTO worlds VALUES ('test','test',13); UPDATE players SET world_id='test' WHERE id='eve'")
    order("eve","buy",409,id=sale,price=50)
    sql("UPDATE players SET world_id='bay' WHERE id='eve'")
    def race(user):
        try:
            order(user,"buy",id=sale,price=50)
            return user
        except AssertionError as err:
            assert err.args[0][1]==409
    with cf.ThreadPoolExecutor(2) as pool:
        winner,=[v for v in pool.map(race,["bob","eve"]) if v]
    assert coins("alice")==initial+48
    order("alice","claim",409,id=sale)
    sql(f"""UPDATE players SET farm=jsonb_set(farm,'{{bag}}',(SELECT jsonb_agg(jsonb_build_object('id',gen_random_uuid(),'crop',1,'expires',4000000000))
         FROM generate_series(1,100))) WHERE id='{winner}'""")
    order(winner,"claim",409,id=sale)
    sql(f"UPDATE players SET farm=jsonb_set(farm,'{{bag}}','[]') WHERE id='{winner}'")
    order(winner,"claim",id=sale)
    order(winner,"claim",409,id=sale)
    cancel=listing()
    order("alice","cancel",id=cancel)
    order("alice","claim",id=cancel)
    sale,spoiled,empty=listing(),listing(),listing()
    bob,eve=coins("bob"),coins("eve")
    order("bob","bid",price=50,id=sale)
    assert coins("bob")==bob-50
    order("alice","cancel",409,id=sale)
    order("eve","bid",409,price=5000,id=sale)
    assert coins("bob")==bob-50
    order("eve","bid",price=60,id=sale)
    assert coins("bob")==bob and coins("eve")==eve-60
    order("bob","bid",price=50,id=spoiled)
    stop()
    sql(f"UPDATE listings SET deadline=1,batch=CASE WHEN id={spoiled} THEN jsonb_set(batch,'{{expires}}','2') ELSE batch END WHERE state='open'")
    for _ in range(2):
        start()
        for i in range(50):
            if sql("SELECT count(*) FROM listings WHERE state='open'")=="0": break
            time.sleep(.1)
        assert coins("bob")==bob and coins("eve")==eve-60 and coins("alice")==initial+106
        assert sql(f"SELECT owner FROM deliveries WHERE listing={empty}")=="alice"
        assert sql(f"SELECT owner FROM deliveries WHERE listing={sale}")=="eve"
        assert sql(f"SELECT state FROM listings WHERE id={spoiled}")=="spoiled"
        stop()
    start()
    assert sql("SELECT count(*) FROM players p WHERE balance<>(SELECT sum(delta) FROM ledger WHERE player=p.id)")=="0"
    print("Market passed")


def community():
    def task(op,user="alice",expect=200,**kw):
        return do("community",user,expect,task=dict(op=op,**kw))
    def read(section,user="alice",status=200):
        return api("/api/v1/community/"+section,user,status=status)
    do("relation","bob",op="unblock",other="alice")
    do("relation",other="bob",op="request")
    do("relation","bob",other="alice",op="accept")
    g=task("found",name="farm")["id"]
    task("apply","bob",id=g)
    assert read("guild","bob")["detail"] is None
    task("admit","eve",409,other="bob",accept=True)
    task("admit",other="bob",accept=True)
    task("fund","bob",amount=10)
    task("payout","bob",409,amount=1,other="bob")
    task("payout","alice",409,amount=11,other="bob")
    task("payout",amount=4,other="bob")
    batch=state()["farm"]["bag"][0]["id"]
    task("deposit",batch=batch)
    task("withdraw","bob",409,batch=batch)
    task("officer",other="bob",enable=True)
    task("withdraw","bob",batch=batch)
    goal=task("goal","bob",crop=1,count=1)["id"]
    task("contribute","bob",batch=batch,id=goal)
    d=read("guild")["detail"]
    assert d["funds"]==6 and d["goals"][0]["done"]==1 and len(d["journal"])==5
    event=task("invite",other="bob",title="festival",starts=state()["now"]+600)["id"]
    task("respond","eve",409,id=event,accept=True)
    task("respond","bob",id=event,accept=True)
    assert read("calendar","bob")["items"][0]["response"]=="accepted"
    post=task("publish",category="攻略",text="wheat")["id"]
    task("comment","bob",id=post,text="yes")
    for op in ["like","bookmark","flag"]: task(op,"eve",id=post)
    f=read("forum","eve")["items"][0]
    assert f["likes"]==1 and f["saved"] and f["comments"][0]["body"]=="yes"
    read("admin","bob",400)
    sql("INSERT INTO admins VALUES('alice')")
    flag=read("admin")["flags"][0]["id"]
    task("moderate","bob",409,id=flag,hide=True)
    task("moderate",id=flag,hide=True)
    assert all(item["id"] != post for item in read("forum")["items"] or [])
    rating=read("school")["rate"][0]["id"]
    task("rate",id=rating,stars=4)
    task("rate","alice",409,id=rating,stars=4)
    lesson=task("request_mentor",other="bob")["id"]
    task("teach","bob",id=lesson,accept=True)
    task("graduate","alice",409,id=lesson)
    sql("UPDATE players SET x=ox+8,y=oy+8,last_move=0 WHERE id='alice'")
    p=state()
    xy=dict(x=p["x"],y=p["y"])
    do("sow",crop=1,**xy)
    sql("UPDATE players SET farm=jsonb_set(farm,ARRAY['fields','%d,%d','plant','ready'],'2') WHERE id='alice'"%(p["x"],p["y"]))
    do("harvest",**xy)
    do("sell",batch=state()["farm"]["bag"][-1]["id"])
    coins=state()["coins"]
    task("graduate",id=lesson)
    task("graduate","alice",409,id=lesson)
    assert state()["coins"]==coins+30 and read("school")["rank"]
    proposal=task("propose",text="lower fee",setting="market_fee_bp",value=200,seconds=60)["id"]
    task("vote","bob",id=proposal,yes=True)
    task("vote","bob",409,id=proposal,yes=False)
    task("discuss",id=proposal,text="ok")
    stop()
    sql("UPDATE meetings SET starts=0; UPDATE proposals SET deadline=0")
    start()
    for i in range(60):
        if read("council")["items"][0]["outcome"]=="pending":break
        time.sleep(.1)
    assert read("daily")["issues"] and state()["economy"]["market_fee_bp"]==300
    assert sql("SELECT count(*) FROM inbox WHERE message LIKE '%festival%'")=="3"
    task("review","eve",409,id=proposal,accept=True)
    task("review",id=proposal,accept=True)
    assert state()["economy"]["market_fee_bp"]==200 and len(read("admin")["audit"])==2
    task("enter","bob",409,other="alice")
    task("visit_policy",policy="friends")
    task("enter","bob",other="alice")
    task("furnish",layer=0,x=17,y=16,kind="床")
    task("walk","bob",409,dx=1,dy=0)
    task("walk","bob",dx=0,dy=1)
    sql("UPDATE players SET last_move=0 WHERE id='bob'")
    task("floor","bob",layer=-1)
    assert api("/api/v1/game/state","bob")["room"]["layer"]==-1
    task("walk","bob",400,dx=2,dy=0)
    task("floor","bob",400,layer=3)
    task("furnish","bob",400,layer=0,x=32,y=0,kind="床")
    task("furnish","bob",400,layer=0,x=17,y=16,kind="bad")
    task("visit_policy",policy="private")
    assert not api("/api/v1/game/state","bob")["room"]
    sql("SELECT town_tick()")
    with cf.ThreadPoolExecutor(3) as pool:
        list(pool.map(sql, ["SELECT town_daily_brief()"] * 3))
    assert sql("SELECT count(*) FROM inbox WHERE message LIKE '%festival%'")=="3"
    assert sql("SELECT count(DISTINCT owner),count(*) FROM inbox WHERE brief_day IS NOT NULL")=="3|3"
    task("configure","bob",409,setting="bounty_cap",value=15)
    task("configure",setting="bounty_cap",value=15)
    assert api("/api/v1/game/state","bob")["bounty_earned"] == 10
    do("offer",expect=409,text="too large",amount=16)
    posts=[]
    for i in range(2):
        do("offer",text=f"new {i}",amount=5)
        order=api("/api/v1/social?channel=help")["items"][-1]["id"]
        do("bounty","bob",id=order,op="claim")
        posts.append(order)
    task("configure","alice",409,setting="bounty_cap",value=4)
    before=api("/api/v1/game/state","bob")["coins"]
    def pay(order):
        try:
            do("bounty",id=order,op="pay")
            return None
        except AssertionError as exc:
            assert exc.args[0][1] == 409, exc
            return order
    with cf.ThreadPoolExecutor(2) as pool:
        remaining=[i for i in pool.map(pay,posts) if i]
    assert len(remaining)==1
    paid=api("/api/v1/game/state","bob")
    assert paid["coins"]==before+5 and paid["bounty_earned"]==15
    do("bounty","bob",id=remaining[0],op="withdraw")
    do("bounty","bob",409,id=remaining[0],op="claim")
    do("bounty",id=remaining[0],op="cancel")
    assert sql("SELECT count(*) FROM players p WHERE balance<>(SELECT sum(delta) FROM ledger WHERE player=p.id)")=="0"
    assert sql("SELECT count(*) FROM guilds g WHERE funds<>(SELECT sum(delta) FROM journal WHERE guild=g.id)")=="0"
    print("Community passed")


def collaboration(p):
    def task(user, op, expect=200, other=None, key=None, **kw):
        other = other or ("alice" if user == "bob" else "bob")
        return do(
            "cooperate",
            user,
            expect,
            key=key or str(uuid.uuid4()),
            task=dict(other=other, op=op, **kw),
        )

    task("eve", "grant", 409, minutes=60, layer=None)
    grant = task("alice", "grant", minutes=60, layer=None)["id"]
    task("alice", "grant", 409, minutes=60, layer=None)
    assert api("/api/v1/coop", "eve")["items"] == []
    assert "bag" not in api("/api/v1/coop", "bob")["items"][0]
    x, y = p["x"], p["y"]
    do("sow", crop=1, x=x, y=y)
    sql(
        "UPDATE players SET farm=jsonb_set(farm,ARRAY['fields','%d,%d','plant','ready'],'1') WHERE id='alice'"
        % (x, y)
    )
    args = dict(id=grant, x=x, y=y, ready=1)
    task("bob", "collect", 400, **args)
    task("eve", "collect", 409, other="alice", **args)
    sql("UPDATE players SET x=%d,y=%d WHERE id='bob'" % (x, y))
    task("bob", "collect", 409, id=grant, x=x, y=y, ready=2)
    k = str(uuid.uuid4())
    with cf.ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda _: task("bob", "collect", key=k, **args), range(4)))
    assert (
        len(state()["farm"]["bag"]) == 1
        and not api("/api/v1/game/state", "bob")["farm"]["bag"]
    )
    assert sql("SELECT count(*) FROM delegated_harvest") == "1"
    task("alice", "revoke", id=grant)
    task("bob", "collect", 409, **args)
    offer = task("alice", "grant", minutes=60, layer=0)["id"]
    cells = [7] * 1024
    task("bob", "submit", 400, id=offer, cells=[5])
    task("bob", "submit", id=offer, cells=cells)
    task("bob", "approve", 409, id=offer)
    task("bob", "submit", 409, id=offer, cells=[9] * 1024)
    assert api("/api/v1/game/home/0")["revision"] == 3
    assert api("/api/v1/coop")["items"][0]["proposal"] == cells
    task("alice", "approve", id=offer)
    task("alice", "approve", 409, id=offer)
    assert api("/api/v1/game/home/0") == dict(revision=4, cells=cells)
    stale = task("alice", "grant", minutes=60, layer=0)["id"]
    task("bob", "submit", id=stale, cells=[6] * 1024)
    do("design", layer=0, revision=4, cells=[8] * 1024)
    task("alice", "approve", 409, id=stale)
    assert api("/api/v1/game/home/0")["cells"] == [8] * 1024
    task("bob", "decline", id=stale)
    expired = task("alice", "grant", minutes=60, layer=3)["id"]
    sql("UPDATE assignments SET expires=1 WHERE id=%d" % expired)
    task("bob", "submit", 409, id=expired, cells=[1] * 256)
    fresh = task("alice", "grant", minutes=60, layer=3)["id"]
    do("relation", other="bob", op="remove")
    do("relation", other="bob", op="request")
    do("relation", "bob", other="alice", op="accept")
    task("bob", "submit", 409, id=fresh, cells=[2] * 256)
    assert not api("/api/v1/coop")["items"]
    print("Collaboration passed")


def browser_test():
    from playwright.sync_api import sync_playwright, expect

    errors = []
    with sync_playwright() as driver:
        browser = driver.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(viewport={"width": 390, "height": 840})
        page.on("pageerror", lambda err: errors.append(str(err)))
        page.goto(url)
        page.locator("#mode").select_option("token")
        page.locator("#secret").fill("eve")
        with page.expect_websocket() as socket:
            page.locator("#auth button").click()
        expect(page.locator("#wallet")).to_contain_text("eve")
        expect(page.locator("#dry")).to_be_enabled()
        page.wait_for_function("chunks.size > 0 && Array.from(chunks.values()).every(c => c.tiles)")
        assert page.evaluate("""() => {
            function sample(render, id) {
                ctx.clearRect(0,0,18,18);
                render(id,1,1);
                return ctx.getImageData(0,0,18,18).data.join(',');
            }
            const count=(n,start,fn)=>new Set(Array.from({length:n},(_,i)=>sample(fn,i+start))).size;
            const ok=count(15,0,ripe)===15 && count(7,25,plant)===7 &&
                count(10,0,plant)===10 && count(15,10,plant)===15;
            draw();
            return ok;
        }""")
        for width, height in [(1280, 900), (390, 840)]:
            page.set_viewport_size(dict(width=width, height=height))
            assert page.locator("#tabs").evaluate("el=>el.scrollWidth<=el.clientWidth")
            assert page.locator("#map").evaluate("""c=>{
                const r=c.getBoundingClientRect(), pixels=c.getContext('2d').getImageData(0,28,960,512);
                return c.width===960 && c.height===540 && r.width>250 && r.right<=innerWidth &&
                    document.documentElement.scrollWidth<=innerWidth &&
                    new Set(new Uint32Array(pixels.data.buffer)).size>8;
            }""")
            if "--screens" in sys.argv:
                page.screenshot(path=str(exe.parent / f"town-{width}.png"), full_page=True)
        page.locator("#change").click()
        expect(page.locator("#wallet")).to_contain_text("174")
        page.locator("#land").select_option("0")
        expect(page.locator("#change")).to_be_enabled()
        page.locator("#change").click()
        expect(page.locator("#wallet")).to_contain_text("169")
        page.locator("#dry").click()
        expect(page.locator("#wallet")).to_contain_text("151")
        page.locator("#sow").click()
        expect(page.locator("#cell")).to_contain_text("小麦")
        page.locator("[data-key=home]").click()
        expect(page.locator("#rev")).to_contain_text("版本 0")
        page.locator("#house").click()
        page.locator("#save").click()
        expect(page.locator("#rev")).to_contain_text("版本 1")
        page.locator("[data-key=hall]").click()
        expect(page.locator("#body")).to_be_visible()
        with socket.value.expect_event(
            "framereceived", predicate=lambda x: x == "refresh", timeout=4000
        ):
            do("say", channel="hall", text="hello from alice")
        expect(page.locator("#messages")).to_contain_text("hello from alice")
        if "--s3" in sys.argv:
            page.set_input_files("#attachment", dict(name="memo.txt", mimeType="text/plain", buffer=b"hello"))
            page.fill("#body", "file test")
            page.click("#compose button")
            with page.expect_download() as download:
                page.get_by_role("button", name="下载附件").click()
            assert download.value.path().read_bytes() == b"hello"
            page.locator("[data-key=board]").click()
            page.locator("#profile input[type=file]").set_input_files(
                dict(name="avatar.png",mimeType="image/png",buffer=files(state()["avatar"],"eve")))
            page.wait_for_function("document.querySelector('#profile img')?.naturalWidth>0")
            page.locator("[data-key=hall]").click()
        page.locator("summary").filter(has_text="好友协作").click()
        expect(page.locator("#jobs")).to_contain_text("暂无进行中的委托")
        page.locator("summary").filter(has_text="社区中心").click()
        page.get_by_role("button",name="广场论坛").click()
        page.get_by_placeholder("分享小镇见闻").fill("first post")
        page.get_by_role("button",name="发布帖子").click()
        expect(page.get_by_text("【交流】eve · first post")).to_be_visible()
        page.locator("summary").filter(has_text="作物市场").click()
        expect(page.get_by_text("本页暂无在售作物")).to_be_visible()
        page.locator("[data-key=town]").click()
        page.locator("#doors button").click()
        expect(page.get_by_role("button",name="出门")).to_be_visible()
        page.get_by_role("button",name="出门").click()
        expect(page.locator("#doors")).to_contain_text("进入")
        with page.expect_websocket(timeout=8000):
            page.evaluate("ws.close()")
        assert not errors, errors
        browser.close()
        print("Browser and WebSocket passed")


def await_sql(query, expected):
    for _ in range(120):
        if sql(query) == expected:
            return
        time.sleep(.2)
    raise AssertionError((query, expected, sql(query)))


def prepare_channel():
    base='/api/v2/game/'
    sql("ALTER TABLE terrain_overlays DROP CONSTRAINT terrain_overlays_tile_check; INSERT INTO terrain_overlays SELECT 'bay',x,y,CASE WHEN x=5168 AND y=5300 THEN 3 ELSE 0 END FROM generate_series(5167,5174) x,generate_series(5299,5301) y; UPDATE players SET x=5171,y=5300,last_move=0 WHERE id='alice'")
    def send(kind,**args):
        body=dict(type=kind,key=str(uuid.uuid4()),expected_version=api(base+'state')['revision'],args=args)
        return api(base+'action',data=body)['result']
    send('farm.till',x=171,y=300)
    finish="UPDATE farm_cells SET finish_at=now()-interval '1 second' WHERE job IS NOT NULL"
    sql(finish)
    assert not api(base+'state')['fields'][0]['wet']
    return base,send,finish


def frontier_soak():
    # No time, inventory, terrain or position changes. Only synthetic logins.
    from town_agent import Agent, Client, point, Failure, transient
    from collections import Counter, deque
    duration = int(os.environ.get('TOWN_SOAK_SECONDS','7200'))
    if not 60 <= duration <= 86400:
        raise ValueError('TOWN_SOAK_SECONDS must be 60..86400')
    users = ('alice','bob','eve')
    base = '/api/v2/game/'
    records = {}
    clients = {}
    start_time = time.monotonic()
    def log(user, event, **data):
        print(json.dumps(dict(seconds=round(time.monotonic()-start_time,2), user=user, event=event, **data),ensure_ascii=False),flush=True)
    def bind(user):
        client = Client(url,token='agent:'+user)
        send = client.game
        r = records[user]
        def call(path, body=None):
            try:
                reply = send(path,body)
            except Failure as exc:
                if path=='game/action':
                    failure=(body['type'],exc.code)
                    r['errors'][exc.code]+=1
                    r['repeat']=r['repeat']+1 if r['last_error']==failure else 1
                    r['last_error']=failure
                    if r['repeat']==5: r['flags']['repeated_failure']+=1
                    log(user,'rejected',action=body['type'],code=exc.code)
                raise
            if path=='game/action' and body['key'] not in r['keys']:
                r['keys'].add(body['key'])
                kind=body['type']
                r['actions'][kind]+=1
                if kind!='control.renew':
                    r['last_error']=None
                    r['repeat']=0
                    if kind=='move.step':
                        r['steps']+=1
                        delta=(body['args']['dx'],body['args']['dy'])
                        r['trail'].append(delta)
                        trail=list(r['trail'])
                        if len(trail)==10 and all(a[0]==-b[0] and a[1]==-b[1] for a,b in zip(trail,trail[1:])):
                            r['flags']['oscillation']+=1
                            r['trail'].clear()
                        if r['steps']==100: r['flags']['long_walk']+=1
                    else:
                        r['steps']=0
                        r['trail'].clear()
                    log(user,'action',kind=kind,delta=delta if kind=='move.step' else None)
            return reply
        client.game=call
        return Agent(client,client.game('game/control'),autonomous=True)
    for u in users:
        st=api(base+'state',u)
        assert not st['inventory'] and not st['home'] and st['wallet']['available_coins']==200
        api(base+'action',u,dict(type='control.grant',args={},key=str(uuid.uuid4()),expected_version=st['revision']))
        records[u]=dict(actions=Counter(),flags=Counter(),errors=Counter(),keys=set(),last_error=None,repeat=0,steps=0,trail=deque(maxlen=10),low=200,last_progress=start_time,previous=None,next_tick=0,next_sample=0,recovered=None)
        clients[u]=bind(u)
    def sample(u):
        st=api(base+'state',u)
        r=records[u]
        now=time.monotonic()
        balance=st['wallet']['available_coins']
        r['low']=min(balance,r['low'])
        pos=point(st['location'])
        items=Counter()
        for b in st['inventory']: items[b['item']]+=b['quantity']
        signature=(pos,balance,dict(items),bool(st['home']),len(st['fields']))
        if r['previous']!=signature or st['work']:
            r['last_progress']=now
        elif now-r['last_progress']>=300:
            r['flags']['idle_review']+=1
            r['last_progress']=now
        r['previous']=signature
        log(u,'sample',position=pos,balance=balance,items=items,working=bool(st['work']),home=bool(st['home']),weather=st['weather']['current'],reason=clients[u].reason)
        r['next_sample']=now+10
    restarted=None
    with cf.ThreadPoolExecutor(max_workers=3) as pool:
        while time.monotonic()-start_time<duration:
            now=time.monotonic()
            if restarted is None and now-start_time>=duration/2:
                log('server','restart')
                stop()
                start()
                restarted=time.monotonic()
                for r in records.values(): r['next_tick']=0
                continue
            pending={u:pool.submit(clients[u].tick) for u in users if records[u]['next_tick']<=now}
            for u,future in pending.items():
                r=records[u]
                try:
                    delay=future.result()
                except (OSError,Failure) as err:
                    if not transient(err): raise
                    r['flags']['transient']+=1
                    delay=2
                else:
                    if restarted is not None and r['recovered'] is None:
                        r['recovered']=round(time.monotonic()-restarted,2)
                        log(u,'reconnected',delay=r['recovered'])
                r['next_tick']=time.monotonic()+max(.25,delay)
            for u in users:
                if now>=records[u]['next_sample']: sample(u)
            time.sleep(.1)
    for u,r in records.items():
        sample(u)
        # Compare each official sale against both journals in one database snapshot.
        # A material debit can span rows; check the item and the total.
        audit = sql(f"""
            SELECT count(*), coalesce(sum(s.income),0),
                   count(*) FILTER (WHERE s.income <= 0 OR s.quantity <= 0
                       OR money.entries <> 1 OR money.credit IS DISTINCT FROM s.income
                       OR goods.debit IS DISTINCT FROM -s.quantity
                       OR goods.wrong_item <> 0)
            FROM frontier_official_sales s
            CROSS JOIN LATERAL (
                SELECT count(*) AS entries, sum(delta) AS credit FROM ledger
                WHERE player=s.owner AND key=s.request_key
            ) money
            CROSS JOIN LATERAL (
                SELECT sum(delta) AS debit,
                       count(*) FILTER (WHERE item IS DISTINCT FROM s.item OR delta >= 0) AS wrong_item
                FROM material_log WHERE owner=s.owner AND operation=s.request_key
            ) goods
            WHERE s.owner='{u}'
        """)
        sale_count, sale_income, mismatches = map(int, audit.split('|'))
        assert sale_count == r['actions']['market.sell'] and mismatches == 0, (u, audit, r['actions'])
        log(u,'summary',verified_sales=sale_count,official_income=sale_income,actions=r['actions'],errors=r['errors'],flags=r['flags'],min_balance=r['low'],net=r['previous'][1]-200,reconnect=r['recovered'])
    assert all(r['low']>=0 and r['recovered'] is not None and r['recovered']<=120 and sum(n for k,n in r['actions'].items() if k!='control.renew') for r in records.values())


def frontier_channel():
    base,send,finish=prepare_channel()
    def start_channel(n):
        return send('trip.start',area=[168,300,171,300],targets={'ditch':n},irrigate=[171,300])['trip']
    t=start_channel(1)
    await_sql("SELECT reason FROM field_trips WHERE owner='alice'",'CHANNEL_LIMIT')
    assert sql('SELECT count(*) FROM farm_cells WHERE ditch')=='0'
    send('trip.cancel',trip=t)
    start_channel(2)
    for x in (5169,5170):
        await_sql("SELECT x FROM farm_cells WHERE job IS NOT NULL",str(x))
        sql(finish)
    await_sql("SELECT status FROM field_trips WHERE owner='alice'",'done')
    state=api(base+'state')
    assert state['fields'][0]['wet'] and state['trip']['gains']=={'ditch':2}
    print('Channel: rejected insufficient length before work, source-first route, wet destination passed')


def frontier_trip_land():
    base='/api/v2/game/'
    sql("ALTER TABLE terrain_overlays DROP CONSTRAINT terrain_overlays_tile_check; INSERT INTO terrain_overlays SELECT 'bay',x,y,0 FROM generate_series(5168,5176) x,generate_series(5298,5302) y; UPDATE players SET x=5171,y=5300,last_move=0,deeds=2 WHERE id='alice'")
    def send(kind, **args):
        body=dict(type='trip.'+kind,key=str(uuid.uuid4()),expected_version=api(base+'state')['revision'],args=args)
        return api(base+'action',data=body)['result']['trip']
    jobs="SELECT count(*) FROM farm_cells WHERE owner='alice' AND job IS NOT NULL"
    status="SELECT status FROM field_trips WHERE owner='alice'"
    finish="UPDATE farm_cells SET finish_at=now()-interval '1 second' WHERE job IS NOT NULL"
    t=send('start',area=[170,300,172,300],targets={'till':3})
    await_sql(jobs,'1')
    assert api(base+'state')['trip']['gains']=={}
    send('pause',trip=t)
    assert sql(jobs)=='0' and api(base+'state')['deeds']['reserved']==0
    send('resume',trip=t)
    await_sql(jobs,'1')
    stop()
    sql(finish)
    start()
    await_sql("SELECT gains->>'till' FROM field_trips",'1')
    await_sql(jobs,'1')
    sql(finish)
    await_sql(status,'paused')
    assert api(base+'state')['trip']['reason']=='NO_DEEDS'
    assert api(base+'state')['trip']['gains']=={'till':2}
    send('cancel',trip=t)
    send('start',area=[170,301,171,301],targets={'ditch':2})
    for i in (1,2):
        await_sql(jobs,'1')
        sql(finish)
        await_sql("SELECT gains->>'ditch' FROM field_trips",str(i))
    await_sql(status,'done')
    assert sql("SELECT count(*) FROM farm_cells WHERE ditch AND job IS NULL")== '2'
    print('Two fields, reservation release, restart, no deeds pause, two ditches passed')


def prepare_trip_fields():
    base='/api/v2/game/'
    sql("ALTER TABLE terrain_overlays DROP CONSTRAINT terrain_overlays_tile_check; INSERT INTO terrain_overlays SELECT 'bay',x,y,0 FROM generate_series(5168,5176) x,generate_series(5298,5302) y; UPDATE players SET x=5171,y=5300,last_move=0")
    def act(kind,args,user='alice'):
        body=dict(type=kind,key=str(uuid.uuid4()),expected_version=api(base+'state',user)['revision'],args=args)
        reply=api(base+'action',user,body)
        assert api(base+'action',user,body)==reply
        return reply
    for x,user in [(170,'alice'),(171,'bob'),(172,'alice')]:
        act('farm.till',dict(x=x,y=300),user)
        sql("UPDATE farm_cells SET finish_at=now()-interval '1 second' WHERE job IS NOT NULL")
        api(base+'state',user)
    crop=api(base+'catalog')['crops'][1]
    price=crop['seed_coins']
    area=[170,300,172,300]
    status="SELECT status FROM field_trips WHERE owner='alice'"
    return act, crop, area, status


def frontier_trip_farm():
    base='/api/v2/game/'
    act,crop,area,status=prepare_trip_fields()
    price=crop['seed_coins']
    plan=dict(area=area,targets={'sow':2},seed=dict(crop=1,price=price,version=crop['version'],wet=False))
    act('trip.start',plan)
    await_sql(status,'done')
    assert api(base+'state')['wallet']['available_coins']==200-2*price
    assert sql("SELECT count(*) FROM farm_cells WHERE owner='bob' AND plant IS NOT NULL")=='0'
    sql("UPDATE farm_cells SET plant=jsonb_set(plant,'{last_ms}',to_jsonb((plant->>'last_ms')::bigint-86400000)) WHERE owner='alice'")
    act('trip.start',dict(area=area,targets={'harvest':2}))
    await_sql(status,'done')
    state=api(base+'state')
    assert state['trip']['gains']=={'harvest':2} and state['skills']['farming']['xp']==2
    plan['seed']['price']+=1
    act('trip.start',plan)
    await_sql(status,'paused')
    stop()
    start()
    assert api(base+'state')['trip']['reason']=='PRICE_CHANGED'
    assert api(base+'state')['wallet']['available_coins']==200-2*price
    print('Batch sow and harvest: two own fields, neighbour skipped, exact debit, stale price paused')


def frontier_trip_fish():
    base='/api/v2/game/'
    def state(): return api(base+'state')
    def send(kind, **args):
        body=dict(type='trip.'+kind,key=str(uuid.uuid4()),expected_version=state()['revision'],args=args)
        return api(base+'action',data=body)['result']['trip']
    sql("UPDATE players SET x=4974,y=5000,last_move=0 WHERE id='alice'")
    t=send('start',area=[-26,2,-26,2],targets={'fish':2})
    active="SELECT count(*) FROM frontier_fishing_jobs WHERE worker='alice'"
    status="SELECT status FROM field_trips WHERE owner='alice'"
    await_sql(active,'1')
    assert state()['location']['y']==1
    send('pause',trip=t)
    assert sql(active)=='0' and not state()['inventory']
    sql("INSERT INTO inventory_batches(id,owner,item,quantity,source_key) SELECT 'fill-'||i,'alice','wood',20,'fixture' FROM generate_series(1,frontier_inventory_limit('alice')) i")
    send('resume',trip=t)
    await_sql(status,'full')
    assert state()['trip']['reason']=='BAG_FULL'
    assert sql(active)=='0'
    sql("DELETE FROM inventory_batches WHERE owner='alice' AND source_key='fixture'")
    send('resume',trip=t)
    await_sql(active,'1')
    stop()
    finish="UPDATE frontier_fishing_jobs SET finish_at=now()-interval '1 second' WHERE worker='alice'"
    sql(finish)
    start()
    await_sql("SELECT gains->>'fish' FROM field_trips WHERE owner='alice'",'1')
    await_sql(active,'1')
    sql(finish)
    await_sql(status,'done')
    assert state()['trip']['reason'] is None
    assert state()['trip']['gains']=={'fish':2} and sql(active)=='0'
    assert sql("SELECT sum(delta) FROM material_log WHERE owner='alice' AND item='fish'")=='2'
    print('Fishing trip: shore, pause, full bag, restart, two catches, no extra cast passed')


def frontier_trip_race():
    base = '/api/v2/game/'
    sql("UPDATE players SET x=5024,y=5001,last_move=0")
    def submit(user):
        revision = api(base+'state',user)['revision']
        return api(base+'action',user,dict(type='trip.start',key=str(uuid.uuid4()),expected_version=revision,
                    args=dict(area=[24,-2,42,2],targets={'wood':2})))
    with cf.ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(submit,('alice','bob')))
    await_sql("SELECT count(*) FROM gather_nodes WHERE worker IS NOT NULL",'2')
    assert sql("SELECT count(DISTINCT (x,y)) FROM gather_nodes WHERE worker IS NOT NULL AND x BETWEEN 5024 AND 5042 AND y BETWEEN 4998 AND 5002")=='2'
    sql("UPDATE gather_nodes SET finish_at=now()-interval '1 second' WHERE worker IS NOT NULL")
    await_sql("SELECT count(*) FROM field_trips WHERE status='done'",'2')
    for user in ('alice','bob'):
        assert api(base+'state',user)['trip']['gains']=={'wood':2}
    assert sql("SELECT sum(delta) FROM material_log")=='4'
    print('Concurrent offline trips settled two distinct nodes once each',flush=True)


def frontier_trip_web_farm(land=False, channel=False):
    from playwright.sync_api import sync_playwright
    if channel:
        _,_,finish=prepare_channel()
    elif land:
        sql("ALTER TABLE terrain_overlays DROP CONSTRAINT terrain_overlays_tile_check; INSERT INTO terrain_overlays SELECT 'bay',x,y,0 FROM generate_series(5168,5176) x,generate_series(5298,5302) y; UPDATE players SET x=5171,y=5300,last_move=0,deeds=2 WHERE id='alice'")
    else:
        _,crop,area,status=prepare_trip_fields()
    def read(): return api('/api/v2/game/state')
    with sync_playwright() as driver:
        browser=driver.chromium.launch(channel='msedge',headless=True)
        page=browser.new_page(viewport={'width':1360,'height':1050})
        page.set_default_timeout(15000)
        errors=[]
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.route('**/auth/login',lambda r:r.fulfill(json={'access_token':'alice','refresh_token':'fixture'}))
        def text(t): return page.get_by_text(t,exact=True)
        def select_fields(dy=0):
            text('设为选区起点').wait_for()
            canvas=page.locator('#map')
            canvas.scroll_into_view_if_needed()
            box=canvas.bounding_box()
            def move(dx):
                page.mouse.move(box['x']+(30.5+dx)*box['width']/60,box['y']+(28+(16.5+dy)*16)*box['height']/540,steps=5)
            move(-3 if channel else -1)
            page.mouse.down()
            move(0 if land or channel else 1)
            page.mouse.up()
            text('批量农务 · 仅本人田地').click()
            page.get_by_label('最多处理格数',exact=True).fill('2')
        try:
            page.goto(url)
            page.locator('input[type=email]').fill('alice@example.test')
            page.locator('input[type=password]').fill('local-fixture')
            page.locator('form button').click()
            if channel:
                select_fields()
                page.get_by_role('combobox',name='引水目标').select_option(label='田地 171, 300')
                prompts=[]
                def water_dialog(dialog):
                    prompts.append(dialog.message)
                    if len(prompts)==1: dialog.dismiss()
                    else: dialog.accept()
                page.on('dialog',water_dialog)
                text('智能引水').click()
                assert not read()['trip'] and not read()['fields'][0]['wet']
                text('智能引水').click()
                text('暂停任务').wait_for()
                page.get_by_text('智能引水至田地 (171, 300) · 通水即停',exact=False).wait_for()
                assert len(prompts)==2 and prompts[0]==prompts[1] and '最多挖 2 格' in prompts[1]
                assert read()['trip']['plan']==dict(area=[168,300,171,300],targets={'ditch':2},irrigate=[171,300])
                assert not errors,errors
                page.close()
                for x in (5169,5170):
                    await_sql("SELECT x FROM farm_cells WHERE job IS NOT NULL",str(x))
                    sql(finish)
                await_sql("SELECT status FROM field_trips WHERE owner='alice'",'done')
                final=read()
                assert final['fields'][0]['wet'] and final['trip']['gains']=={'ditch':2}
                print('Edge irrigation: drag, choose field, dismiss, confirm, offline source-first digging and wet field passed')
                return
            if land:
                confirmations=[]
                def approve(dialog):
                    confirmations.append(dialog.message)
                    dialog.accept()
                page.on('dialog',approve)
                select_fields()
                text('批量开田').click()
                text('暂停任务').wait_for()
                assert read()['trip']['plan']==dict(area=[170,300,171,300],targets={'till':2})
                select_fields(1)
                text('排队挖渠').click()
                text('取消整组任务').wait_for()
                trip=read()['trip']
                assert trip['queue'][0]['plan']==dict(area=[170,301,171,301],targets={'ditch':2}),trip
                assert len(confirmations)==2 and '开田' in confirmations[0] and '挖渠' in confirmations[1]
                assert not errors,errors
                page.close()
                for y in (300,301):
                    for n in (1,2):
                        await_sql(f"SELECT count(*) FROM farm_cells WHERE owner='alice' AND job IS NOT NULL AND y={5000+y}",'1')
                        sql("UPDATE farm_cells SET finish_at=now()-interval '1 second' WHERE owner='alice' AND job IS NOT NULL")
                        await_sql(f"SELECT count(*) FROM farm_cells WHERE owner='alice' AND job IS NULL AND y={5000+y} AND x BETWEEN 5170 AND 5171 AND ditch={'true' if y==301 else 'false'}",str(n))
                await_sql("SELECT status FROM field_trips WHERE owner='alice'",'done')
                final=read()
                assert final['trip']['gains']=={'ditch':2} and not final['trip']['queue']
                assert final['deeds']['reserved']==0 and not final['work']
                assert sql("SELECT count(*) FROM farm_cells WHERE owner='alice'")=='4'
                print('Edge: two fields then two queued ditches offline, checked positions, confirmations, reservations and queue')
                return
            select_fields()
            page.get_by_role('combobox',name='选择种子').select_option(str(crop['id']))
            prompts=[]
            def confirm(dialog):
                prompts.append(dialog.message)
                if len(prompts)==1: dialog.dismiss()
                else: dialog.accept()
            page.on('dialog',confirm)
            text('批量播种').click()
            cost=2*crop['seed_coins']
            assert len(prompts)==1 and crop['name'] in prompts[0] and f'{cost} 鲸币' in prompts[0],prompts
            before=read()
            assert not before['trip'] and before['wallet']['available_coins']==200
            text('批量播种').click()
            await_sql(status,'done')
            assert len(prompts)==2 and prompts[0]==prompts[1]
            after=read()
            assert after['trip']['plan']['area']==area and after['trip']['gains']=={'sow':2}
            assert after['wallet']['available_coins']==200-cost
            assert sql("SELECT count(*) FROM farm_cells WHERE owner='bob' AND plant IS NOT NULL")=='0'
            sql("UPDATE farm_cells SET plant=jsonb_set(plant,'{last_ms}',to_jsonb((plant->>'last_ms')::bigint-86400000)) WHERE owner='alice'")
            # Wait for automatic completion instead of racing another redraw.
            page.get_by_text('已完成 · 播种',exact=False).wait_for()
            page.get_by_text(f"{crop['name']} · 下单时 {crop['seed_coins']} 鲸币/格 · 原计划上限 {cost} 鲸币",exact=False).wait_for()
            select_fields()
            page.wait_for_timeout(13500)
            assert page.get_by_label('最多处理格数',exact=True).input_value()=='2'
            text('批量收获').click()
            await_sql("SELECT gains->>'harvest' FROM field_trips WHERE owner='alice' AND status='done'",'2')
            final=read()
            assert final['wallet']['available_coins']==200-cost and final['skills']['farming']['xp']==2
            assert sum(b['quantity'] for b in final['inventory'] if b['item']=='crop:1')==2,final['inventory']
            assert not errors,errors
            print(f'Edge farm: cancelled without charge, sowed two for {cost}, skipped neighbour, harvested two, XP +2')
        except Exception:
            print(errors,page.locator('body').inner_text()[:900],flush=True)
            raise
        finally:
            browser.close()


def frontier_trip_mobile(*, natural=False):
    """Exercise the complete web map using a mobile viewport and touch events."""
    from playwright.sync_api import sync_playwright
    x = 5024
    sql(f"UPDATE players SET x={x},y=5001,last_move=0 WHERE id='alice'")
    with sync_playwright() as driver:
        channel = 'msedge' if sys.platform == 'win32' else None
        browser = driver.chromium.launch(channel=channel, headless=True)
        page=browser.new_page(viewport={'width':390,'height':844},is_mobile=True,has_touch=True)
        page.set_default_timeout(12000)
        errors=[]
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.route('**/auth/login',lambda r:r.fulfill(json={'access_token':'alice','refresh_token':'fixture'}))
        try:
            page.goto(url)
            page.locator('input[type=email]').fill('alice@example.test')
            page.locator('input[type=password]').fill('local-fixture')
            page.locator('form button').click()
            page.get_by_text('设为选区起点',exact=True).wait_for()
            page.get_by_text('开启手指框选',exact=True).tap()
            box=page.locator('#map').bounding_box()
            assert 0 < box['width'] <= 390, box
            c=page.context.new_cdp_session(page)
            for n in range(11):
                x,y=-2+n*.6,-3+n*.7
                c.send('Input.dispatchTouchEvent',{'type':'touchMove' if n else 'touchStart','touchPoints':[{'x':box['x']+(30.5+x)*box['width']/60,'y':box['y']+(28+(16.5+y)*16)*box['height']/540}]})
                page.wait_for_timeout(25)
            c.send('Input.dispatchTouchEvent',{'type':'touchEnd','touchPoints':[]})
            page.get_by_text('退出手指框选，恢复滚动',exact=True).tap()
            page.get_by_label('木材',exact=True).fill('2')
            page.get_by_text('开始区域采集',exact=True).tap()
            page.get_by_text('暂停任务',exact=True).wait_for()
            plan=api('/api/v2/game/state')['trip']['plan']
            assert plan==dict(area=[22,-2,28,5],targets={'wood':2}),plan
            assert not errors,errors
            page.close()
            await_sql("SELECT count(*) FROM gather_nodes WHERE worker='alice'",'1')
            if natural:
                started = time.monotonic()
                remaining = float(sql("SELECT extract(epoch FROM finish_at-now()) FROM gather_nodes WHERE worker='alice'"))
                assert remaining > 0, remaining
                print('Natural gathering, seconds remaining:', remaining, flush=True)
                while sql("SELECT status FROM field_trips WHERE owner='alice'") != 'done':
                    if time.monotonic() - started > remaining + 30:
                        raise AssertionError('Offline gathering did not settle by its deadline')
                    time.sleep(1)
                elapsed = time.monotonic() - started
                assert elapsed + 0.5 >= remaining, (elapsed, remaining)
                print('Natural gathering elapsed:', round(elapsed, 1))
            else:
                sql("UPDATE gather_nodes SET finish_at=now()-interval '1 second' WHERE worker='alice'")
            await_sql("SELECT status FROM field_trips WHERE owner='alice'",'done')
            inventory=api('/api/v2/game/state')['inventory']
            assert sum(b['quantity'] for b in inventory if b['item']=='wood')==2
            assert sql("SELECT sum(delta) FROM material_log WHERE owner='alice' AND item='wood'")=='2'
            if natural:
                stop()
                start()
                again = api('/api/v2/game/state')
                assert again['trip']['status'] == 'done' and again['trip']['gains'] == {'wood': 2}
                assert sum(b['quantity'] for b in again['inventory'] if b['item'] == 'wood') == 2
                assert sql("SELECT count(*),sum(delta) FROM material_log WHERE owner='alice' AND item='wood'") == '1|2'
                print('Restart confirmed a single two-wood credit')
            print('mobile touch selection, close, inventory and ledger passed')
        finally:
            browser.close()

def frontier_trip_web():
    for fishing in (False,True):
        trip_page(fishing)


def trip_page(fishing):
    from playwright.sync_api import sync_playwright
    x = 4974 if fishing else 5024
    sql(f"UPDATE players SET x={x},y=5001,last_move=0 WHERE id='alice'")
    with sync_playwright() as driver:
        browser=driver.chromium.launch(channel='msedge',headless=True)
        page=browser.new_page(viewport={'width':1360,'height':1050})
        page.set_default_timeout(12000)
        errors=[]
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.route('**/auth/login',lambda r:r.fulfill(json={'access_token':'alice','refresh_token':'fixture'}))
        try:
            page.goto(url)
            page.locator('input[type=email]').fill('alice@example.test')
            page.locator('input[type=password]').fill('local-fixture')
            page.locator('form button').click()
            page.get_by_text('设为选区起点',exact=True).wait_for()
            box=page.locator('#map').bounding_box()
            def move(x,y):
                page.mouse.move(box['x']+(30.5+x)*box['width']/60,box['y']+(28+(16.5+y)*16)*box['height']/540,steps=6)
            if fishing:
                # Reopen after offline settlement: use actual wood earned on the first page.
                previous = api('/api/v2/game/state')
                assert sum(b['quantity'] for b in previous['inventory'] if b['item']=='wood') == 2
                page.get_by_text('设为选区起点',exact=True).click()
                page.get_by_label('铁矿',exact=True).fill('7')
                page.get_by_text('填入首宅缺口',exact=True).click()
                for label, value in [('木材','38'), ('石材','20'), ('铁矿','7')]:
                    assert page.get_by_label(label,exact=True).input_value() == value, label
                current = api('/api/v2/game/state')
                assert current['trip'] == previous['trip'] and current['inventory'] == previous['inventory']
                print('Edge: offline wood credited, 38 wood and 20 stone needed, iron unchanged, no submission')
                page.get_by_text('取消选区',exact=True).click()
                page.locator('#map').scroll_into_view_if_needed()
                box=page.locator('#map').bounding_box()
                move(0,1)
                page.mouse.down()
                page.mouse.up()
                page.get_by_text('钓鱼预览 · 已在相邻格，无需步行',exact=True).wait_for()
                assert page.get_by_text('走到这里', exact=True).count() == 0
                page.get_by_label('钓鱼目标（条）',exact=True).fill('2')
                page.get_by_text('连续钓鱼',exact=True).click()
                page.get_by_text('暂停任务',exact=True).wait_for()
                plan=api('/api/v2/game/state')['trip']['plan']
                assert plan==dict(area=[-26,2,-26,2],targets={'fish':2}),plan
                assert not errors,errors
                page.close()
                for caught in (1,2):
                    await_sql("SELECT count(*) FROM frontier_fishing_jobs WHERE worker='alice'",'1')
                    sql("UPDATE frontier_fishing_jobs SET finish_at=now()-interval '1 second' WHERE worker='alice'")
                    await_sql("SELECT gains->>'fish' FROM field_trips WHERE owner='alice'",str(caught))
                await_sql("SELECT status FROM field_trips WHERE owner='alice'",'done')
                inventory=api('/api/v2/game/state')['inventory']
                assert sum(b['quantity'] for b in inventory if b['item']=='fish')==2
                assert sql("SELECT sum(delta) FROM material_log WHERE owner='alice' AND item='fish'")=='2'
                assert sql("SELECT count(*) FROM frontier_fishing_jobs WHERE worker='alice'")=='0'
                print('Edge: selected water, set two fish, closed page, verified inventory and ledger')
                return
            move(-2,0)
            page.mouse.down()
            page.mouse.up()
            page.get_by_text('步行预览 · 2 步',exact=False).wait_for()
            before=api('/api/v2/game/state')
            assert before['location']['x']==24 and not before['trip']
            page.get_by_text('走到这里',exact=True).click()
            await_sql("SELECT status FROM field_trips WHERE owner='alice'",'done')
            arrived=api('/api/v2/game/state')
            assert (arrived['location']['x'],arrived['location']['y'])==(22,1)
            page.get_by_text('已完成 · 步行',exact=False).wait_for()
            box=page.locator('#map').bounding_box()
            move(3,2)
            page.mouse.down()
            move(1,0)
            page.mouse.up()
            page.get_by_text('填入首宅缺口',exact=True).click()
            summary = page.get_by_text('选区内空闲资源点：',exact=False).inner_text()
            assert '木材 ' in summary and ' 处' in summary, summary
            assert page.get_by_label('木材',exact=True).input_value() == '40'
            stone_input = page.get_by_label('石材',exact=True)
            assert stone_input.input_value() == '20'
            assert not api('/api/v2/game/state')['trip']['queue']
            # At least one material is absent in this small selection.
            absent = next(label for label in ('石材','铁矿','香草') if label not in summary)
            extra = page.get_by_label(absent, exact=True)
            extra.fill('7')
            warnings = []
            def decline(dialog):
                warnings.append(dialog.message)
                dialog.dismiss()
            page.once('dialog', decline)
            page.get_by_text('开始区域采集',exact=True).click()
            assert len(warnings)==1 and absent in warnings[0] and '仍要安排' in warnings[0], warnings
            assert extra.input_value()=='7' and page.get_by_label('木材',exact=True).input_value()=='40'
            assert api('/api/v2/game/state')['trip']['status']=='done'
            extra.fill('0')
            print('Edge missing resource: dismissed, selection and quantities retained, no new task')
            stone_input.fill('0')
            page.get_by_label('木材',exact=True).fill('2')
            page.get_by_text('开始区域采集',exact=True).click()
            page.get_by_text('暂停任务',exact=True).wait_for()
            assert api('/api/v2/game/state')['trip']['plan']==dict(area=[23,1,25,3],targets={'wood':2})
            page.get_by_text('暂停任务',exact=True).click()
            page.get_by_text('继续任务',exact=True).wait_for()
            page.get_by_text('已手动暂停，确认位置后可继续。',exact=True).wait_for()
            page.get_by_text('排队走到这里',exact=True).click()
            page.get_by_text('取消整组任务',exact=True).wait_for()
            def paused_queue():
                task = api('/api/v2/game/state')['trip']
                assert task['status'] == 'paused' and task['plan']['targets'] == {'wood':2}, task
                return [entry['trip'] for entry in task['queue']]
            first, = paused_queue()
            page.get_by_text('排队走到这里',exact=True).click()
            page.get_by_text('上移',exact=True).wait_for()
            original, second = paused_queue()
            assert original == first and second != first
            # Identical destinations must still be addressed by distinct queue IDs.
            page.get_by_text('上移',exact=True).click()
            for _ in range(50):
                if paused_queue() == [second, first]:
                    break
                time.sleep(.1)
            assert paused_queue() == [second, first]
            page.get_by_text('下移',exact=True).click()
            for _ in range(50):
                if paused_queue() == [first, second]:
                    break
                time.sleep(.1)
            assert paused_queue() == [first, second]
            page.get_by_text('移除',exact=True).last.click()
            page.get_by_text('上移',exact=True).wait_for(state='hidden')
            assert paused_queue() == [first]
            assert page.get_by_text('下移',exact=True).count() == 0
            print('Edge: paused queue up/down and removal verified by ID')
            page.get_by_text('移除',exact=True).click()
            page.get_by_text('取消任务',exact=True).wait_for()
            page.get_by_text('继续任务',exact=True).click()
            page.get_by_text('暂停任务',exact=True).wait_for()
            page.get_by_text('本次作业剩余',exact=False).wait_for()
            assert not errors,errors
            page.close()
            await_sql("SELECT count(*) FROM gather_nodes WHERE worker='alice'",'1')
            sql("UPDATE gather_nodes SET finish_at=now()-interval '1 second' WHERE worker='alice'")
            await_sql("SELECT status FROM field_trips WHERE owner='alice'",'done')
            assert api('/api/v2/game/state')['trip']['gains']=={'wood':2}
            print('Edge drag selection, pause/resume and offline settlement passed')
        except Exception:
            if not page.is_closed(): print(errors,page.locator('body').inner_text()[:700],flush=True)
            raise
        finally:
            browser.close()


def frontier_trip():
    base = '/api/v2/game/'
    def state(): return api(base+'state')
    def send(kind, **args):
        body = dict(type='trip.'+kind, args=args, key=str(uuid.uuid4()), expected_version=state()['revision'])
        result = api(base+'action', data=body)
        assert api(base+'action',data=body)==result
        return result['result']['trip']
    def wait(query, expected):
        for _ in range(60):
            if sql(query)==expected: return
            time.sleep(.5)
        raise AssertionError((query,state()['trip']))
    sql("UPDATE players SET x=5022,y=5001,last_move=0 WHERE id='alice'")
    status = "SELECT status FROM field_trips WHERE owner='alice'"
    send('start',area=[23,1,23,1],targets={})
    wait(status,'done')
    assert state()['location']['x']==23
    t=send('start',area=[24,2,24,2],targets={'wood':2})
    active="SELECT count(*) FROM gather_nodes WHERE worker='alice'"
    wait(active,'1')
    send('pause',trip=t)
    assert sql(active)=='0' and state()['trip']['status']=='paused'
    def queue(x):
        send('enqueue',trip=t,plan={'area':[x,1,x,1],'targets':{}})
        return state()['trip']['queue'][-1]['trip']
    first = queue(21)
    second = queue(22)
    send('up',trip=t,entry=second)
    assert [q['trip'] for q in state()['trip']['queue']]==[second,first]
    send('remove',trip=t,entry=first)
    assert state()['trip']['status']=='paused' and sql(active)=='0'
    send('resume',trip=t)
    wait(active,'1')
    stop()
    sql("UPDATE gather_nodes SET finish_at=now()-interval '1 second' WHERE worker='alice'")
    start()
    wait(status,'done')
    assert state()['location']['x']==22 and state()['trip']['trip']==second
    assert state()['trip']['queue']==[] and state()['trip']['gains']=={} and sql("SELECT sum(delta) FROM material_log WHERE owner='alice'")=='2'
    t=send('start',area=[24,2,24,2],targets={'wood':2})
    wait(status,'unreachable')
    queue(21)
    send('cancel',trip=t)
    assert state()['trip']['status']=='cancelled' and state()['trip']['queue']==[]
    print('Offline navigation, gathering, pause, resume, restart, replay, depletion and cancellation passed')


def frontier_agent_fish():
    from town_agent import Agent, Client, FieldTask, Failure
    base = '/api/v2/game/'
    def human(kind):
        api(base+'action', data=dict(type=kind, key=str(uuid.uuid4()), args={},
                                    expected_version=api(base+'state')['revision']))
    sql("UPDATE players SET x=4974,y=5000,last_move=0 WHERE id='alice'")
    human('control.grant')
    client=Client(url, token='agent:alice')
    agent=Agent(client, client.game('game/control'))
    agent.field_task=FieldTask((-26,2,-26,2), {'fish':2})
    casts=set()
    for _ in range(12):
        agent.tick()
        if agent.field_task.status: break
        job=sql("SELECT work_id FROM frontier_fishing_jobs WHERE worker='alice'")
        if job:
            assert sql("SELECT x,y FROM frontier_fishing_jobs WHERE worker='alice'")=='4974|5002'
            casts.add(job)
            sql("UPDATE frontier_fishing_jobs SET finish_at=now()-interval '1 second' WHERE worker='alice'")
        sql("UPDATE players SET last_move=0 WHERE id='alice'")
    assert agent.field_task.status=='done', agent.reason
    assert len(casts)==2 and casts==agent.field_task.caught_batches
    assert casts=={b['id'] for b in client.game('game/state')['inventory'] if b['item']=='fish'}
    agent.field_task=FieldTask((-26,2,-26,2), {'fish':1})
    human('control.take')
    try: agent.tick()
    except Failure as e: assert e.code=='CONTROL_LOST'
    else: raise AssertionError('Agent continued after takeover')
    assert sql("SELECT count(*) FROM frontier_fishing_jobs WHERE worker='alice'")=='0'
    print('Agent shore navigation, area bounds, two matching fish batches and takeover passed')


def frontier_area():
    from town_agent import Agent, Client, FieldTask
    base = '/api/v2/game/'
    api(base+'action', data=dict(type='control.grant', key=str(uuid.uuid4()),
        expected_version=api(base+'state')['revision'], args={}))
    client = Client(url, token='agent:alice')
    agent = Agent(client, client.game('game/control'))
    for task in (FieldTask((23,1)), FieldTask((84,31,21,-32), {'wood':40, 'stone':20})):
        agent.field_task = task
        for i in range(600):
            agent.tick()
            if task.status:
                break
            assert not sql("SELECT 1 FROM gather_nodes WHERE worker='alice' AND NOT (x BETWEEN 5021 AND 5084 AND y BETWEEN 4968 AND 5031)")
            sql("UPDATE players SET last_move=0 WHERE id='alice'; UPDATE gather_nodes SET finish_at=now()-interval '1 second' WHERE worker='alice'")
        print(i, agent.reason, flush=True)
        assert task.status == 'done'
    state = client.game('game/state')
    assert state['wallet']['available_coins'] == 200
    assert {k:sum(b['quantity'] for b in state['inventory'] if b['item']==k) for k in task.targets} == task.targets


FRONTIER_MODES = {
    '--agent-fish', '--soak', '--web-channel', '--channel', '--trip-web-land', '--trip-land', '--trip-web-farm', '--trip-farm', '--trip-fish', '--trip-race', '--trip-mobile', '--trip-mobile-natural', '--trip-web', '--trip', '--area',
    '--agent-cli', '--sale-replan', '--adaptive-home', '--autonomous-fresh-home', '--home-reserve', '--return-trip',
    '--contention', '--reconnect', '--adaptive', '--adaptive-weather', '--autonomous',
    '--autonomous-home', '--autonomous-rent', '--autonomous-village', '--budget', '--market',
    '--slots', '--orders', '--auction', '--expansion', '--canvas', '--canvas-only', '--rental',
    '--village', '--village-market', '--village-commissions', '--facilities', '--fishing',
    '--processing', '--livestock', '--commissions', '--manufacturing', '--live'
}


def validate_modes(args):
    primary = FRONTIER_MODES | {"--farm", "--frontier", "--play"}
    modes = [arg for arg in args if arg in primary]
    if len(modes) > 1:
        raise SystemExit("Run only one smoke mode per invocation: " + ", ".join(modes))
    mode = modes[0] if modes else None
    modifiers = {
        "--with-model": ("--adaptive",),
        "--with-rival": ("--adaptive",),
        "--lost-accept": ("--adaptive",),
        "--with-recruit": ("--autonomous-village",),
        "--with-adaptive": ("--autonomous-home", "--autonomous-rent"),
    }
    known = primary | modifiers.keys() | {"--browser", "--screens", "--s3"}
    for arg in args:
        if arg not in known:
            from difflib import get_close_matches
            matches = get_close_matches(arg, sorted(known), n=1, cutoff=0.75)
            hint = f"; did you mean {matches[0]}?" if matches else ""
            raise SystemExit("Unknown smoke option" + hint)
    for option, allowed in modifiers.items():
        if option in args and mode not in allowed:
            raise SystemExit(option + " requires " + " or ".join(allowed))
    if mode == "--frontier" and "--s3" not in args:
        raise SystemExit("frontier checks require --s3")
    return mode


if __name__ == "__main__":
    if len(sys.argv) < 3 or any(arg.startswith("--") for arg in sys.argv[1:3]):
        raise SystemExit("Usage: smoke_game.py EXECUTABLE DATABASE_URL [MODE] [OPTIONS]")
    selected_mode = validate_modes(sys.argv[3:])
    exe = Path(sys.argv[1]).resolve()
    admin = sys.argv[2]
    assert admin.startswith("postgres://orca_test@127.0.0.1:") and admin.endswith(
        "/postgres"
    )
    dbname = "game_test_" + uuid.uuid4().hex
    dsn = admin[:-8] + dbname
    auth = http.ThreadingHTTPServer(("127.0.0.1", 0), Accounts)
    threading.Thread(target=auth.serve_forever, daemon=True).start()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    url = "http://127.0.0.1:" + str(port)
    env = dict(
        os.environ,
        TOWN_MODE="game",
        TOWN_ADDR=url[7:],
        GAME_DATABASE_URL=(dsn.replace('orca_test@', 'orca_test:' + quote(os.environ['PGPASSWORD'], safe='') + '@', 1)
                           if os.environ.get('GITHUB_ACTIONS') == 'true' and os.environ.get('PGPASSWORD') else dsn),
        GAME_ACCOUNT_ORIGIN="http://127.0.0.1:" + str(auth.server_port),
        GAME_RULESET="legacy",
    )
    proc = None
    if "--s3" in sys.argv:
        import boto3, logging
        from moto.server import ThreadedMotoServer
        logging.getLogger("werkzeug").setLevel(logging.ERROR)
        mock = ThreadedMotoServer(ip_address="127.0.0.1", port=0, verbose=False)
        mock.start()
        endpoint = "http://127.0.0.1:" + str(mock.get_host_and_port()[1])
        env.update(GAME_S3_ENDPOINT=endpoint, GAME_S3_BUCKET="town-test", GAME_S3_ACCESS="test",
                   GAME_S3_SECRET="test", GAME_S3_REGION="us-east-1")
        storage = boto3.client("s3", region_name="us-east-1", endpoint_url=endpoint,
                               aws_access_key_id="test", aws_secret_access_key="test")
        storage.create_bucket(Bucket="town-test")
    sp.run(["createdb", "--maintenance-db=" + admin, dbname], check=True)
    try:
        if selected_mode in FRONTIER_MODES:
            env["GAME_RULESET"]="frontier"
            start()
            for user in ("alice","bob","eve"):
                api("/api/v2/game/join",user,dict(key=str(uuid.uuid4()),world_id="bay",
                    tower_id="tower_center",appearance_version="default"))
            idle_tasks=api("/api/v2/game/tasks")
            assert idle_tasks["tasks"]==[] and idle_tasks["next_wake_at"] is None
            if selected_mode == "--agent-fish":
                frontier_agent_fish()
            elif selected_mode == "--soak":
                frontier_soak()
            elif selected_mode == "--web-channel":
                frontier_trip_web_farm(channel=True)
            elif selected_mode == "--channel":
                frontier_channel()
            elif selected_mode == "--trip-web-land":
                frontier_trip_web_farm(land=True)
            elif selected_mode == "--trip-land":
                frontier_trip_land()
            elif selected_mode == "--trip-web-farm":
                frontier_trip_web_farm()
            elif selected_mode == "--trip-farm":
                frontier_trip_farm()
            elif selected_mode == "--trip-fish":
                frontier_trip_fish()
            elif selected_mode == "--trip-race":
                frontier_trip_race()
            elif selected_mode in ("--trip-mobile", "--trip-mobile-natural"):
                frontier_trip_mobile(natural=selected_mode == "--trip-mobile-natural")
            elif selected_mode == "--trip-web":
                frontier_trip_web()
            elif selected_mode == "--trip":
                frontier_trip()
            elif selected_mode == "--area":
                frontier_area()
            elif "--agent-cli" in sys.argv:
                frontier_agent_cli()
            elif "--sale-replan" in sys.argv:
                frontier_sale_replan()
            elif selected_mode in ("--adaptive-home", "--autonomous-fresh-home"):
                frontier_autonomous(homestead=True)
            elif "--home-reserve" in sys.argv:
                frontier_home_reserve()
            elif "--return-trip" in sys.argv:
                frontier_return_trip()
            elif "--contention" in sys.argv:
                frontier_contention()
            elif "--reconnect" in sys.argv:
                frontier_reconnect()
            elif "--adaptive-weather" in sys.argv:
                frontier_adaptive_weather()
            elif "--adaptive" in sys.argv:
                frontier_adaptive()
            elif "--autonomous-village" in sys.argv:
                frontier_autonomous_village(recruit="--with-recruit" in sys.argv)
            elif "--autonomous-rent" in sys.argv:
                frontier_autonomous_rent(adaptive="--with-adaptive" in sys.argv)
            elif "--autonomous" in sys.argv or "--autonomous-home" in sys.argv:
                frontier_autonomous(homestead="--autonomous-home" in sys.argv)
            elif "--budget" in sys.argv:
                frontier_control()
                frontier_agent_budget()
                sql("DELETE FROM frontier_market_slots; DELETE FROM frontier_daily_budget")
                frontier_budget_carryover()
                sql("DELETE FROM frontier_daily_budget")
                frontier_budget()
            elif "--live" in sys.argv:
                frontier_live()
            elif "--commissions" in sys.argv:
                frontier_commissions()
            elif "--village-commissions" in sys.argv:
                frontier_village_commissions()
            elif "--manufacturing" in sys.argv:
                frontier_manufacturing()
            elif "--livestock" in sys.argv:
                frontier_livestock()
            elif "--processing" in sys.argv:
                frontier_processing()
            elif "--fishing" in sys.argv:
                frontier_fishing()
            elif "--facilities" in sys.argv:
                frontier_facilities()
            elif "--village-market" in sys.argv:
                frontier_village_market()
            elif "--village" in sys.argv:
                frontier_village()
            elif "--rental" in sys.argv:
                frontier_rental()
            elif "--canvas-only" in sys.argv:
                frontier_canvas_only()
            elif "--canvas" in sys.argv:
                frontier_canvas()
            elif "--expansion" in sys.argv:
                frontier_expansion()
            elif "--auction" in sys.argv:
                frontier_auction()
            elif "--orders" in sys.argv:
                frontier_orders()
            elif "--slots" in sys.argv:
                frontier_slots()
            else:
                frontier_market()
        elif "--farm" in sys.argv:
            env["GAME_RULESET"]="frontier"
            start()
            frontier_farm()
        elif "--frontier" in sys.argv:
            frontier_test()
        elif "--play" in sys.argv:
            start()
            print("Local synthetic sandbox:",url,"Use token: alice / bob / eve",flush=True)
            proc.wait()
        else:
            test()
    except Exception:
        print("Server status", proc.poll() if proc else "not started", flush=True)
        raise
    finally:
        stop()
        auth.shutdown()
        if "--s3" in sys.argv:
            mock.stop()
        sp.run(["dropdb", "--maintenance-db=" + admin, dbname], check=True)
