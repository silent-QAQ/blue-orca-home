"""Run from town-service with a disposable local PostgreSQL port and service executable."""

import copy
import hashlib
import json
import os
import socket
import subprocess as sp
import sys
import tempfile
import time
import uuid
from pathlib import Path

from tools import legacy_cutover as c

port = str(int(sys.argv[1]))
exe = Path(sys.argv[2]).resolve(strict=True)
os.environ["PGCLIENTENCODING"] = "UTF8"
suffix = uuid.uuid4().hex
created = []


def run(*args, text=None):
    return sp.check_output(args, input=text, encoding="utf8", timeout=35).strip()


def sql(db, q):
    return run(
        "psql",
        "-XAtq",
        "-v",
        "ON_ERROR_STOP=1",
        "-d",
        "postgres://orca_test@127.0.0.1:"
        + port
        + "/"
        + (db if db == "postgres" else db + suffix),
        text=q,
    )


with tempfile.TemporaryDirectory() as root:
    r = Path(root)
    try:
        for db, mode in [("old", "legacy"), ("new", "frontier")]:
            sql("postgres", "create database " + db + suffix)
            created.append(db + suffix)
            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                addr = "127.0.0.1:" + str(s.getsockname()[1])
            p = sp.Popen(
                [exe],
                env=dict(
                    os.environ,
                    TOWN_MODE="game",
                    GAME_RULESET=mode,
                    TOWN_ADDR=addr,
                    GAME_DATABASE_URL="postgres://orca_test@127.0.0.1:"
                    + port
                    + "/"
                    + db
                    + suffix,
                    GAME_ACCOUNT_ORIGIN="http://127.0.0.1:9370",
                ),
            )
            try:
                for i in range(150):
                    if p.poll() is not None:
                        raise Exception("startup")
                    try:
                        socket.create_connection(
                            ("127.0.0.1", int(addr.split(":")[1])), 0.1
                        ).close()
                        break
                    except OSError:
                        time.sleep(0.1)
                else:
                    raise TimeoutError(mode)
            finally:
                p.terminate()
                p.wait()
            print(db, sql(db, "select max(version) from game_schema"), flush=True)
        fields = json.dumps({f"{5400 + i},5400": {"wet": False} for i in range(9)})
        now = int(time.time())
        asset = str(uuid.uuid4())
        data = b"fixture"
        (r / "objects").mkdir()
        (r / "objects" / asset).write_bytes(data)

        def item():
            return json.dumps(dict(id=str(uuid.uuid4()), crop=1, expires=now + 7200))

        stock = item()
        lot = item()
        bag = item()
        sql(
            "old",
            f"""INSERT INTO players(id,display_name,world_id,ox,oy,x,y,balance,farm) VALUES('a','Alice','bay',5400,5400,5400,5400,180,'{{"fields":{fields},"bag":[{bag}]}}');
  INSERT INTO ledger(player,key,delta,balance,reason) VALUES('a','welcome',180,180,'安家补贴');
  INSERT INTO receipts VALUES('a','test','{{}}','{{"ok":true}}');
  INSERT INTO town_files(id,owner,kind,size,digest,ready,discard_at) VALUES('{asset}','a','sprite',7,'{hashlib.sha256(data).hexdigest()}',true,null);
  UPDATE players SET sprite='{asset}'; INSERT INTO designs VALUES('a',2,1,to_jsonb(array_fill(1,array[1024])));
  INSERT INTO guilds(world_id,name) VALUES('bay','A');INSERT INTO stock VALUES('{json.loads(stock)["id"]}',1,'{stock}');
  INSERT INTO listings(seller,world_id,batch,auction,price,fee_bp,deadline,state) VALUES('a','bay','{lot}',false,10,300,{now - 10},'returned');INSERT INTO deliveries VALUES(1,'a','{lot}');""",
        )
        src = json.loads(sql("old", c.export_sql()))
        c.check_files(src, r / "objects")
        bad = copy.deepcopy(src)
        bad["deliveries"].clear()
        bad["listings"][0].update(state="open", bidder="b", auction=True)
        _, blocked = c.convert(bad, {"plots": {"a": {"center": [0, 0]}}}, now)
        assert ["a", "tower"] in blocked["issues"] and any(
            x[0] == "drain order" for x in blocked["issues"]
        )
        d = {
            "cutoff": now,
            "plots": {
                "a": {"fields": {f"{5400 + i},5400": [450 + i, 450] for i in range(9)}}
            },
        }
        _, a = c.convert(src, d, now)
        d["plots"]["a"].update(
            site_checked=a["plots"][0]["fingerprint"],
            consent=a["plots"][0]["fingerprint"],
        )
        d["venues"] = {k: {"tower": "tower_center"} for k in a["venues"]}
        _, a = c.convert(src, d, now)
        assert sum(x[0] == "tower consent" for x in a["issues"]) == 2
        for k, v in a["venues"].items():
            d["venues"][k]["consent"] = v["fingerprint"]
        db, a = c.convert(src, d, now)
        assert not a["issues"], a["issues"]
        c.save(r / "source.json", src)
        c.save(r / "decisions.json", d)
        b = r / "bundle"
        args = ["--approve", a["approval"]]
        cmd = [sys.executable, "-B", "tools/legacy_cutover.py"]
        run(*cmd, "pack", r, *args, "--out", b)
        script = (b / "import.sql").read_text()
        base = sql("new", script)
        (r / "base").write_text(base)
        snap = (b / "snapshot.sql").read_text()
        try:
            sql("new", script)
        except sp.CalledProcessError as e:
            assert e.returncode == 3
        else:
            raise AssertionError("repeat import allowed")
        (r / "current").write_text(sql("new", snap))
        run(
            *cmd,
            "rollback",
            b,
            *args,
            "--baseline",
            r / "base",
            "--current",
            r / "current",
            "--live-objects",
            r / "objects",
            "--out",
            r / "restore",
        )
        assert c.load(r / "restore" / "source.json") == src
        assert (r / "restore" / "objects" / asset).read_bytes() == data
        assert (
            sql(
                "new",
                "select balance,deeds,(select count(*) from farm_cells),(select jsonb_array_length(cells) from home_canvas_revisions where layer='f3'),(select count(*) from frontier_market_lots),(select count(*) from stock),(select count(*) from inventory_batches),(select result->>'ok' from receipts where key='test'),(select seconds from prices where id=0) from players",
            )
            == "200|8|9|1024|1|1|1|true|120"
        )
        sql("new", "UPDATE players SET bio='changed'")
        (r / "current").write_text(sql("new", snap))
        try:
            c.snapshots(r / "base", r / "current", a["approval"])
        except ValueError as e:
            assert "database changed" in str(e)
        else:
            raise AssertionError("unsafe rollback allowed")
        print("cutover and rollback checks passed")
    finally:
        for name in created:
            sql("postgres", "drop database " + name + " with (force)")
