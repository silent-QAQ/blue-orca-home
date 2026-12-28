"""Offline, fail-closed game_010 cutover. No database driver or network access."""
import argparse
import base64
import copy
import hashlib
import json
import re
import shutil
import sys
import uuid
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path

LEGACY = """game_schema worlds prices economy terrain_cost terrain_overlays town_files players
receipts ledger designs posts relations reports inbox assignments delegated_harvest listings
deliveries market_events admins guilds membership stock goals journal meetings forum marks
flags merit ratings lessons proposals votes debates furniture audit daily town_events""".split()
NEW = """resident_profiles appearance_frames inventory_batches frontier_homes home_cells
farm_cells home_canvas_revisions frontier_market_slots frontier_market_orders frontier_market_lots""".split()
TOWERS = {"tower_center": (0, 0), "tower_nw": (-2500, -2500), "tower_ne": (2500, -2500),
          "tower_sw": (-2500, 2500), "tower_se": (2500, 2500)}
INK = [int(c + "ff", 16) for c in
       "ede5d1 fff9e7 243942 936748 d79456 efbc86 e96d64 a5484d efaac4 f6cf51 9bc96f 438561 359491 7dc7dd 4f77ac 91618f".split()]
CROP_NAMES = ["水稻", "小麦", "玉米", "土豆", "胡萝卜", "卷心菜", "西红柿", "黄瓜", "辣椒", "大豆",
              "棉花", "南瓜", "西瓜", "草莓", "甘蔗"]
LAYERS = {-1: "b1", 0: "f1", 1: "f2", 2: "f3", 3: "exterior"}
BONUS = "cutover:welcome:180:200"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate key")
        result[key] = value
    return result


def encode(obj):
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def stamp(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).isoformat()


def load(path):
    with path.open(encoding="utf-8-sig") as stream:
        return json.load(stream, object_pairs_hook=unique)


def index(table, key):
    return unique((row[key], row) for row in table)


def check_files(db, root):
    objects = index(db["town_files"], "id")
    players = index(db["players"], "id")
    for asset, row in objects.items():
        require(str(uuid.UUID(asset)) == asset and row["owner"] in players, "invalid object owner or id")
        require(row["ready"] and not row["deleting"] and not row["discard_at"], "pending object " + asset)
        file = root / asset
        require(file.resolve().parent == root.resolve() and file.is_file(), "missing object " + asset)
        require(file.stat().st_size == row["size"] and digest(file.read_bytes()) == row["digest"],
                "object mismatch " + asset)
    for table, kind, key in [("players", "avatar", "id"), ("players", "sprite", "id"),
                             ("posts", "attachment", "sender")]:
        for row in db[table]:
            if row[kind]:
                obj = objects[row[kind]]
                require(obj["owner"] == row[key] and obj["kind"] == kind, "invalid object reference")


def accounts(db, issues):
    wallets = {}
    for table, ledger, ident, balance in [("players", "ledger", "player", "balance"),
                                           ("guilds", "journal", "guild", "funds")]:
        running = defaultdict(int)
        owners = index(db[table], "id")
        for row in sorted(db[ledger], key=lambda r: r["id"]):
            who = row[ident]
            require(who in owners, "orphan ledger")
            running[who] += row["delta"]
            if row["balance"] != running[who]:
                issues.append([ledger, row["id"], "running balance"])
        for who, owner in owners.items():
            if owner[balance] != running[who]:
                issues.append([table, who, "closing balance"])
            wallets[encode([owner["world_id"], table, who])] = owner[balance]
    for post in db["posts"]:
        if not post["closed"] and post["reward"]:
            wallets[encode(["escrow", post["sender"], post["id"]])] = post["reward"]
    for order in db["listings"]:
        if order["state"] == "open" and order["bidder"]:
            wallets[encode(["frozen", order["bidder"], order["id"]])] = order["price"]
    return wallets


def visuals(db, now):
    third = set()
    revisions = db["home_canvas_revisions"]
    for d in db["designs"]:
        n = 16 if d["layer"] == 3 else 32
        if d["layer"] == 2:
            third.add(d["player"])
        require(len(d["cells"]) == n*n and all(type(c) is int and 0 <= c < 16 for c in d["cells"]),
                "invalid canvas")
        cells = [dict(x=i % n, y=i // n, rgba=INK[c]) for i, c in enumerate(d["cells"])]
        revisions.append(dict(owner=d["player"], layer=LAYERS[d["layer"]], sequence=d["revision"],
                              level=6, origin_x=0, origin_y=0, cells=cells, saved_at=stamp(now)))
    for p in db["players"]:
        who, asset = p["id"], p["sprite"]
        if who not in third:
            revisions.append(dict(owner=who, layer="f3", sequence=1, level=6, origin_x=0,
                                  origin_y=0, cells=[], saved_at=stamp(now)))
        manifest = None
        if asset:
            manifest = {"entry": "idle", "images": [{"id": "legacy", "asset_id": asset}],
                        "states": [{"id": "idle", "loop": True,
                                    "frames": [{"image": "legacy", "duration_ms": 1000}]}],
                        "transitions": []}
            db["appearance_frames"].append(dict(resident=who, asset=asset))
        db["resident_profiles"].append(dict(id=who, appearance_version=int(bool(asset)), appearance=manifest))


def position(pair):
    require(len(pair) == 2 and all(type(v) is int for v in pair), "invalid coordinate")
    return tuple(v + 5000 for v in pair)


def plots(db, decisions, report, now):
    issues, used, doors = report["issues"], {}, {}
    prices = index(db["prices"], "id")
    require(set(prices) == set(range(15)), "incomplete crop catalogue")
    for p in db["players"]:
        world, who = p["world_id"], p["id"]
        choice = decisions.get("plots", {}).get(who, {})
        old = [p["ox"] - 4992, p["oy"] - 4992]
        center = choice.get("center", old)
        cx, cy = position(center)
        doors[who] = (world, cx, cy + 8)
        db["frontier_homes"].append(dict(owner=who, world_id=world, cx=cx, cy=cy,
                                         level=6, door_x=cx, door_y=cy + 8))
        problems = set()

        def reserve(x, y):
            if not (0 <= x < 10000 and 0 <= y < 10000):
                problems.add("out of bounds")
            if any((x - 5000 - a)**2 + (y - 5000 - b)**2 <= 120**2 for a, b in TOWERS.values()):
                problems.add("tower")
            key = (world, x, y)
            if key in used:
                problems.add("overlap:" + used[key])
            used[key] = who

        for x in range(cx - 8, cx + 8):
            for y in range(cy - 8, cy + 8):
                reserve(x, y)
                db["home_cells"].append(dict(world_id=world, x=x, y=y, owner=who, door=False))
        reserve(cx, cy + 8)
        reserve(cx, cy + 9)
        db["home_cells"].append(dict(world_id=world, x=cx, y=cy + 8, owner=who, door=True))
        fields = p["farm"].get("fields", {})
        plan = dict(owner=who, world=world, old_center=old, center=center, fields={},
                    door=[cx-5000, cy-4992], passage=[cx-5000, cy-4991])
        for key, field in sorted(fields.items()):
            ox, oy = map(int, key.split(","))
            require(p["ox"] <= ox < p["ox"]+16 and p["oy"] <= oy < p["oy"]+16, "invalid old plot")
            dest = choice.get("fields", {}).get(key)
            plan["fields"][key] = dict(old=[ox-5000, oy-5000], new=dest, wet=field["wet"])
            if dest is None:
                problems.add("missing field:" + key)
                continue
            x, y = position(dest)
            reserve(x, y)
            plant = field.get("plant")
            if plant:
                crop = plant["crop"]
                ms = prices[crop]["seconds"] * 1000
                ready = plant["ready"]
                require(plant["shelf"] > 0 and ready > 0, "invalid old crop")
                # No change to an existing maturation contract. The first 1 ms after
                # ready-1 completes under every weather rate, never a millisecond early.
                pending = int(ready > now)
                plant = dict(crop=crop, version=0, needs_water=field["wet"], grow_ms=ms,
                             shelf_seconds=plant["shelf"], level=0, last_ms=ready*1000-pending,
                             units=(ms-pending)*100)
            db["farm_cells"].append(dict(world_id=world, x=x, y=y, owner=who, ditch=False,
                                         source=field["wet"], wet=field["wet"], plant=plant))
        fingerprint = digest(encode([report["source"], plan]).encode())
        if (center != old or fields) and choice.get("consent") != fingerprint:
            problems.add("owner consent")
        if choice.get("site_checked") != fingerprint:
            problems.add("terrain clearance")
        report["plots"].append(dict(plan, fingerprint=fingerprint))
        issues.extend([who, problem] for problem in sorted(problems))
    for p in db["players"]:
        world, x, y = doors[p["inside"] or p["id"]]
        require(p["world_id"] == world, "cross-world interior")
        if p["inside"] or (world, p["x"], p["y"]) in used:
            p.update(x=x, y=y)
        p.update(ox=None, oy=None, inside=None, ix=16, iy=16, floor_no=0, deeds=8,
                 birth_tower=min(TOWERS, key=lambda t: (x-5000-TOWERS[t][0])**2 +
                                 (y-5000-TOWERS[t][1])**2))


def goods(db, decisions, report, now):
    players, groups = index(db["players"], "id"), index(db["guilds"], "id")
    seen = set()

    def batch(old, world, container, owner):
        ident, crop, expires = old["id"], old["crop"], old["expires"]
        require(str(uuid.UUID(ident)) == ident and ident not in seen, "duplicate or invalid batch")
        seen.add(ident)
        require(set(old) == {"id", "crop", "expires"} and crop in range(15), "unknown item")
        report["items"].append([world, container, owner, ident, crop, expires, 1])
        if expires <= now:
            report["issues"].append(["expired", ident])
        return dict(id=ident, item=f"crop:{crop}", quantity=1, created_at=stamp(now),
                    expires_at=stamp(expires), source_key="legacy:" + ident)

    def venue(key, owner):
        choice = decisions.get("venues", {}).get(key, {})
        signature = digest(encode([report["source"], owner, key, choice.get("tower")]).encode())
        report["venues"][key] = dict(owner=owner, tower=choice.get("tower"), fingerprint=signature)
        if choice.get("tower") not in TOWERS or choice.get("consent") != signature:
            report["issues"].append(["tower consent", key])
            return None
        return choice["tower"]

    for p in db["players"]:
        farm = p["farm"]
        require(set(farm) <= {"bag", "fields", "income", "day"}, "unsupported legacy farm")
        for old in farm.get("bag", []):
            item = batch(old, p["world_id"], "bag", p["id"])
            db["inventory_batches"].append(dict(item, owner=p["id"]))
        # Keep the old income meter as an audit record. Do not reset today's quota.
        if farm.get("income", 0) and farm["day"] == (now+28800)//86400:
            report["issues"].append([p["id"], "wait until next Shanghai business day"])
        p["farm"] = {k: v for k, v in farm.items() if k in ("income", "day")}
    for stock in db["stock"]:
        old, guild = stock["item"], stock["guild"]
        item = batch(old, groups[guild]["world_id"], "guild", guild)
        require(old["id"] == stock["batch"], "stock identity mismatch")
        stock["item"] = dict(old, **{k: v for k, v in item.items() if k != "id"},
                             batch=old["id"], inventory_id=old["id"],
                             venue_id=venue("stock:" + old["id"], guild))
    orders = index(db["listings"], "id")
    for row in db["deliveries"]:
        listing, who = row["listing"], row["owner"]
        old = orders[listing]
        world = players[who]["world_id"]
        expected = {"sold": old["bidder"], "returned": old["seller"]}.get(old["state"])
        require(expected == who and old["world_id"] == world and old["batch"] == row["batch"],
                "delivery owner or batch mismatch")
        item = batch(row["batch"], world, "delivery", who)
        label = "delivery:" + str(listing)
        tower = venue(label, who)
        key = str(uuid.uuid5(uuid.NAMESPACE_URL, "blue-orca:game010:" + label))
        report["venues"][label]["order_id"] = key
        # An already closed return with an expired slot only grants pickup. The
        # original listing, payment and market events remain the trade history.
        db["frontier_market_slots"].append(dict(id=key, owner=who, world_id=world, venue_id=tower,
                                                started_at=stamp(now-2), expires_at=stamp(now)))
        db["frontier_market_orders"].append(dict(id=key, seller=who, world_id=world, venue_id=tower,
            slot_id=key, item=item["item"], price=old["price"], fee_bp=old["fee_bp"],
            listed_at=stamp(now-2), ends_at=stamp(now), closed_at=stamp(now), status="cancelled"))
        db["frontier_market_lots"].append(dict(order_id=key, batch_id=item["id"], quantity=1,
            created_at=item["created_at"], expires_at=item["expires_at"], source_key=item["source_key"]))
    db["deliveries"] = []


def convert(source, decisions, now):
    require(set(source) == set(LEGACY), "incomplete or unexpected table list")
    require(set(index(source["game_schema"], "version")) == set(range(1, 11)), "expected game_010")
    require(len(source["economy"]) == 1 and len(source["terrain_cost"]) == 20, "missing economy")
    require("bay" in index(source["worlds"], "id"), "missing default world")
    db = copy.deepcopy(source)
    db.update({name: [] for name in NEW})
    db["prices"] = [dict(row, crop_name=CROP_NAMES[row["id"]], crop_version=1)
                    for row in sorted(source["prices"], key=lambda r: r["id"])]
    issues = []
    report = dict(source=digest(encode(source).encode()), cutoff=now, issues=issues, plots=[],
                  venues={}, items=[], grants=[], counts={k: len(v) for k, v in source.items()})
    report["before"] = accounts(source, issues)
    for row in source["listings"]:
        if row["state"] == "open":
            issues.append(["drain order", row["id"], row["bidder"], row["price"] if row["bidder"] else 0,
                           row["batch"]["id"]])
    for row in source["assignments"]:
        if row["state"] in ("open", "submitted"):
            issues.append(["resolve assignment", row["id"]])
    history = unique(((r["player"], r["key"]), r) for r in db["ledger"])
    last = max((r["id"] for r in db["ledger"]), default=0)
    expected = dict(report["before"])
    for p in db["players"]:
        who = p["id"]
        grant = history.get((who, "welcome"), {})
        existing = history.get((who, BONUS))
        if existing:
            require(existing["delta"] == 20 and existing["reason"] == "安家补差", "ambiguous grant")
        elif grant.get("delta") == 180 and grant.get("reason") == "安家补贴":
            if any(r["player"] == who and "补差" in r["reason"] for r in source["ledger"]):
                issues.append(["ambiguous grant", who])
                continue
            last += 1
            p["balance"] += 20
            expected[encode([p["world_id"], "players", who])] += 20
            db["ledger"].append(dict(id=last, player=who, key=BONUS, delta=20, balance=p["balance"],
                                     reason="安家补差", at=stamp(now)))
            report["grants"].append([who, grant["id"], last, 20])
    report["after"] = accounts(db, issues)
    require(expected == report["after"], "unbalanced money")
    visuals(db, now)
    plots(db, decisions, report, now)
    goods(db, decisions, report, now)
    db["furniture"] = []  # retained only in the immutable source bundle
    if db["economy"][0]["starter"] == 180:
        db["economy"][0]["starter"] = 200
    report["target"] = digest(encode(db).encode())
    report["approval"] = digest(encode(report).encode())
    return db, report


SQL_START = """\\set ON_ERROR_STOP on
BEGIN;
SET LOCAL search_path = public, pg_catalog;
SET LOCAL TIME ZONE 'UTC';
SET LOCAL DateStyle = 'ISO, YMD';
"""


def export_sql():
    # Generate a single JSON document. Run with psql -XqAt -f ... -o ..., never COPY text.
    tables = ",\n".join(f"'{t}', (SELECT coalesce(jsonb_agg(to_jsonb(r) ORDER BY "
                        f"to_jsonb(r)::text COLLATE \"C\"),'[]') FROM {t} r)" for t in LEGACY)
    return SQL_START.replace("BEGIN;", "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;") + \
        f"SELECT jsonb_build_object({tables});\nCOMMIT;\n"


# A fresh export includes ALL public application tables, not only migrated columns.
# Snapshot before opening writes; compare again after stopping all writers.
SNAPSHOT = r"""
SELECT format('SELECT jsonb_build_object(''table'',%L,''count'', count(*),''hash'',
  encode(sha256(convert_to(coalesce(string_agg(h,'''' ORDER BY h COLLATE "C"),''''),''UTF8'')),''hex''))
  FROM (SELECT encode(sha256(convert_to(to_jsonb(r)::text,''UTF8'')),''hex'') h FROM public.%I r) s',
  tablename,tablename)
FROM pg_tables WHERE schemaname='public' ORDER BY tablename COLLATE "C"
\gexec
SELECT jsonb_build_object('sequence',sequencename,'value',last_value)
FROM pg_sequences WHERE schemaname='public' ORDER BY sequencename COLLATE "C";
"""


def import_sql(db, approval):
    yield SQL_START
    yield """DO $guard$
DECLARE t text; used boolean;
BEGIN
 IF (SELECT array_agg(version ORDER BY version) FROM game_schema)
      IS DISTINCT FROM ARRAY(SELECT generate_series(1,53))
    OR (SELECT count(*) FROM worlds)<>1 OR NOT EXISTS(SELECT FROM worlds WHERE id='bay' AND next_plot=0)
    OR (SELECT count(*) FROM prices WHERE crop_name IS NOT NULL)<>15
 THEN RAISE EXCEPTION 'expected fresh game_053'; END IF;
 FOR t IN SELECT tablename FROM pg_tables WHERE schemaname='public'
 LOOP
   EXECUTE format('LOCK TABLE public.%I IN ACCESS EXCLUSIVE MODE',t);
   -- First startup can publish an empty daily digest before shutdown.
   -- Only discard this exact bootstrap shape, inside the import transaction.
   IF t='daily' THEN
     DELETE FROM daily WHERE world_id='bay' AND summary=jsonb_build_object(
        'price_day',day-1,'prices',NULL,'hot',NULL,'upcoming',0);
   END IF;
   IF t NOT IN ('game_schema','worlds','prices','economy','terrain_cost',
         'frontier_processing_recipes','frontier_livestock_catalog','frontier_production_plans',
         'frontier_budget_config') THEN
     EXECUTE format('SELECT EXISTS(SELECT FROM public.%I)',t) INTO used;
     IF used THEN RAISE EXCEPTION 'target not empty: %',t; END IF;
   END IF;
 END LOOP;
END $guard$;
ALTER TABLE inbox DISABLE TRIGGER frontier_inbox_event;
ALTER TABLE posts DISABLE TRIGGER frontier_dm_event;
ALTER TABLE ledger DISABLE TRIGGER frontier_ledger_event;
"""
    # The only SQL identifiers derived from exported rows are conservative column
    # names. Strings, including chat text and receipt payloads, never enter SQL.
    order = ["resident_profiles"] + LEGACY + NEW[1:]
    for table in order:
        rows = db[table]
        if not rows or table == "game_schema":
            continue
        columns = sorted(rows[0])
        require(all(re.fullmatch("[a-z_][a-z_0-9]*", c) for c in columns), "invalid column")
        require(all(sorted(row) == columns for row in rows), "inconsistent table columns")
        names = ",".join(f'"{c}"' for c in columns)
        primary = {"worlds": ["id"], "prices": ["id"], "terrain_cost": ["source", "dest"],
                   "economy": ["singleton"]}.get(table)
        on_conflict = ""
        if primary:
            updates = ",".join(f'"{c}"=excluded."{c}"' for c in columns if c not in primary)
            on_conflict = f" ON CONFLICT ({','.join(primary)}) DO UPDATE SET {updates}"
        for i in range(0, len(rows), 100):
            data = base64.b64encode(encode(rows[i:i+100]).encode()).decode()
            yield (f"INSERT INTO {table} ({names}) OVERRIDING SYSTEM VALUE SELECT {names} FROM "
                   f"jsonb_populate_recordset(NULL::{table},convert_from(decode('{data}','base64'),"
                   f"'UTF8')::jsonb) WHERE true{on_conflict};\n")
        yield (f"DO $$ BEGIN IF (SELECT count(*) FROM {table})<>{len(rows)} THEN "
               f"RAISE EXCEPTION 'count mismatch {table}'; END IF; END $$;\n")
        if "id" in columns and type(rows[0]["id"]) is int:
            yield (f"DO $$ DECLARE seq text:=pg_get_serial_sequence('{table}','id'); BEGIN "
                   f"IF seq IS NOT NULL THEN EXECUTE format('ALTER SEQUENCE %s RESTART WITH %s',"
                   f"seq,(SELECT max(id)+1 FROM {table})); END IF; END $$;\n")
    yield """ALTER TABLE inbox ENABLE TRIGGER frontier_inbox_event;
ALTER TABLE posts ENABLE TRIGGER frontier_dm_event;
ALTER TABLE ledger ENABLE TRIGGER frontier_ledger_event;
DO $$ BEGIN
 IF EXISTS (SELECT FROM inventory_batches WHERE expires_at<=clock_timestamp())
 OR EXISTS (SELECT FROM stock WHERE (item->>'expires_at')::timestamptz<=clock_timestamp())
 OR EXISTS (SELECT FROM frontier_market_lots WHERE expires_at<=clock_timestamp())
 THEN RAISE EXCEPTION 'expired during staging'; END IF;
END $$;
"""
    yield f"SELECT jsonb_build_object('approval','{approval}');\n"
    yield SNAPSHOT
    yield "COMMIT;\n"


def reconcile(db, report):
    actual = []
    players = index(db["players"], "id")
    groups = index(db["guilds"], "id")
    orders = index(db["frontier_market_orders"], "id")
    for row in db["inventory_batches"]:
        actual.append([players[row["owner"]]["world_id"], "bag", row["owner"], row["id"],
                       int(row["item"].split(":")[1]), row["expires_at"], row["quantity"]])
    for row in db["stock"]:
        item = row["item"]
        actual.append([groups[row["guild"]]["world_id"], "guild", row["guild"], item["inventory_id"],
                       int(item["item"].split(":")[1]), item["expires_at"], item["quantity"]])
    for row in db["frontier_market_lots"]:
        order = orders[row["order_id"]]
        actual.append([order["world_id"], "delivery", order["seller"], row["batch_id"],
                       int(order["item"].split(":")[1]), row["expires_at"], row["quantity"]])
    expected = [r[:5] + [stamp(r[5]), r[6]] for r in report["items"]]
    require(sorted(actual) == sorted(expected), "unbalanced inventory")
    require(len(db["farm_cells"]) == sum(len(p["fields"]) for p in report["plots"]), "missing field")


def save(path, obj):
    with path.open("x", encoding="utf-8", newline="\n") as stream:
        stream.write(encode(obj) + "\n")


def payload(db, report):
    reconcile(db, report)
    return "".join(import_sql(db, report["approval"])).encode()


def snapshots(baseline, current, approval):
    def lines(path):
        return [json.loads(line, object_pairs_hook=unique)
                for line in path.read_text(encoding="utf-8-sig").splitlines() if line.strip()]
    before = lines(baseline)
    require(before and before[0] == {"approval": approval}, "wrong baseline")
    require(set(LEGACY + NEW) <= {r.get("table") for r in before}, "incomplete baseline")
    require(before[1:] == lines(current), "database changed; preserve deltas, no downgrade")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["export", "plan", "pack", "verify", "rollback"])
    parser.add_argument("root", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--approve")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--current", type=Path)
    parser.add_argument("--live-objects", type=Path)
    args = parser.parse_args()
    root, out = args.root, args.out
    if args.command == "export":
        with root.open("x", encoding="utf-8") as stream:
            stream.write(export_sql())
        return
    source = load(root / "source.json")
    decisions = load(root / "decisions.json")
    cutoff = decisions["cutoff"]
    require(type(cutoff) is int and cutoff > 0, "bad cutoff")
    check_files(source, root / "objects")
    db, report = convert(source, decisions, cutoff)
    if args.command == "plan":
        require(out is not None, "missing --out")
        save(out, report)
        print("issues:", len(report["issues"]), "approval:", report["approval"])
        return 2 if report["issues"] else 0
    require(not report["issues"] and report["approval"] == args.approve, "blocked or plan changed")
    sql = payload(db, report)
    snapshot = (SQL_START.replace("BEGIN;", "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;")
                + SNAPSHOT + "COMMIT;\n").encode()
    if args.command in ("verify", "rollback"):
        require(load(root / "report.json") == report and load(root / "target.json") == db
                and (root / "import.sql").read_bytes() == sql
                and (root / "snapshot.sql").read_bytes() == snapshot, "bundle mismatch")
        if args.command == "verify" and not (args.baseline or args.current or args.live_objects):
            print("offline bundle verified")
            return
        require(args.baseline and args.current and args.live_objects, "missing snapshot or live objects")
        snapshots(args.baseline, args.current, args.approve)
        check_files(source, args.live_objects)
        require({p.name for p in args.live_objects.iterdir()} == set(index(source["town_files"], "id")),
                "object manifest changed; preserve new objects")
        if args.command == "verify":
            print("baseline matches")
            return
    require(out is not None and not out.exists(), "new --out directory required")
    out.mkdir(mode=0o700)
    # Publish the marker last. A partial directory is never a usable bundle.
    save(out / "source.json", source)
    save(out / "decisions.json", decisions)
    (out / "objects").mkdir()
    for asset in source["town_files"]:
        shutil.copyfile(root / "objects" / asset["id"], out / "objects" / asset["id"])
    check_files(source, out / "objects")
    if args.command == "pack":
        save(out / "target.json", db)
        (out / "snapshot.sql").write_bytes(snapshot)
        (out / "import.sql").write_bytes(sql)
    save(out / "report.json", report)
    print(args.command, args.approve)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (KeyError, TypeError, OSError, OverflowError, IndexError, ValueError) as exc:
        # Avoid printing arbitrary input data (including messages) from parse errors.
        reason = str(exc) if type(exc) is ValueError else type(exc).__name__
        sys.exit("cutover blocked: " + reason)
