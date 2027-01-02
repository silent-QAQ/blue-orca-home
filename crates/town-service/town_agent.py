"""Headless starter policy for Frontier. Python 3.11+, standard library only."""

import argparse
from collections import deque
from datetime import datetime, timedelta, timezone
from http.client import HTTPException
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener
from uuid import UUID, uuid4


class Failure(Exception):
    def __init__(self, status, code):
        super().__init__(f"HTTP {status}: {code}")
        self.status, self.code = status, code


def transient(error):
    return (isinstance(error, (OSError, HTTPException))
            or isinstance(error, Failure) and (error.status in (408, 500, 502, 503, 504)
                                               or error.status == 429 and error.code != "COOLDOWN"))


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


class ModelChoice:
    """Optional OpenAI-compatible selector; never receives game credentials or action arguments."""

    def __init__(self, origin, model, key=None):
        self.origin = Client.check_origin(origin)
        self.model = model
        self.key = key
        self.http = build_opener(NoRedirect(), ProxyHandler({}))
        self.previous = None
        self.retry_after = 0

    def choose(self, sale_income, commission_fee, runs):
        snapshot = (sale_income, commission_fee, runs)
        now = time.monotonic()
        if self.previous and self.previous[0] == snapshot and now < self.previous[2]:
            return self.previous[1]
        if now < self.retry_after:
            return None
        self.retry_after = now + 10
        payload = dict(model=self.model, messages=[
            dict(role="system", content="Choose a town business action. Sale pays immediately; "
                 "commission pays after work and its duration is unknown. Reply with exactly "
                 "sale or commission. Never supply parameters."),
            dict(role="user", content=json.dumps(dict(sale_income=sale_income,
                                                      commission_fee=commission_fee, runs=runs))),
        ])
        try:
            answer = self.complete(payload, timeout=4)
            if isinstance(answer, str) and (answer := answer.strip()) in ("sale", "commission"):
                self.previous = (snapshot, answer, now + 30)
                return answer
        except (OSError, HTTPException, ValueError, KeyError, IndexError, TypeError):
            pass
        return None


    def complete(self, payload, timeout):
        headers = {"Content-Type": "application/json"}
        if self.key:
            headers["Authorization"] = "Bearer " + self.key
        request = Request(self.origin + "/v1/chat/completions", json.dumps(payload).encode(), headers)
        with self.http.open(request, timeout=timeout) as response:
            raw = response.read(32769)
        if len(raw) > 32768:
            raise ValueError("模型响应过大")
        try:
            text = json.loads(raw)["choices"][0]["message"]["content"]
        except (KeyError, IndexError, TypeError) as error:
            raise ValueError("模型响应结构无效") from error
        if not isinstance(text, str):
            raise ValueError("模型未返回文本")
        return text

    def artwork(self, side, weather):
        prompt = ("Invent an original tiny pixel landscape inspired by the weather. "
                  "Return only JSON with exactly one key, rows, an array of side strings each "
                  "of length side. Use . for transparent and digits 0-8 for dark ink, ivory, "
                  "red, orange, yellow, green, blue, violet, brown respectively. No other keys.")
        text = self.complete(dict(model=self.model, messages=[
            dict(role="system", content=prompt),
            dict(role="user", content=json.dumps(dict(side=side, weather=weather))),
        ]), timeout=30)
        return canvas_pixels(json.loads(text), side)


def canvas_pixels(data, side):
    # Match the Android canvas brushes, with transparency represented by omission.
    palette = (0x252738FF, 0xF4EFE3FF, 0xD9535BFF, 0xEC934FFF, 0xF2CF65FF,
               0x65AD68FF, 0x579DD2FF, 0xA07BC6FF, 0x835D49FF)
    if not isinstance(data, dict) or set(data) != {"rows"}:
        raise ValueError("画稿只允许包含像素行")
    rows = data["rows"]
    if not isinstance(rows, list) or len(rows) != side:
        raise ValueError("画稿高度与画布不符")
    cells = []
    for y, row in enumerate(rows):
        if not isinstance(row, str) or len(row) != side or set(row) - set(".012345678"):
            raise ValueError("画稿宽度或色号无效")
        cells.extend(dict(x=x, y=y, rgba=palette[int(c)]) for x, c in enumerate(row) if c != ".")
    if not cells:
        raise ValueError("模型返回空白作品")
    return cells


class Client:
    # The account service issues access tokens for 15 minutes. Leave a margin
    # for transport delays without comparing the game and account clocks.
    REFRESH_AFTER = 12 * 60

    def __init__(self, origin, account=None, token=None):
        self.origin = self.check_origin(origin)
        self.account = self.check_origin(account) if account else self.origin
        self.token, self.refresh = token, None
        self.refresh_at = None
        self.http = build_opener(NoRedirect(), ProxyHandler({}))

    @staticmethod
    def check_origin(value):
        url = urlsplit(value)
        if (not url.hostname or url.username is not None or url.path not in ("", "/")
                or url.query or url.fragment
                or not (url.scheme == "https" or
                        url.scheme == "http" and url.hostname in ("localhost", "127.0.0.1", "::1"))):
            raise ValueError("服务地址必须是 HTTPS 或本机 HTTP origin")
        return value.rstrip("/")

    def request(self, origin, path, body=None, token=None):
        headers = {"Content-Type": "application/json"}
        if token:
            headers["Authorization"] = "Bearer " + token
        req = Request(origin + path, None if body is None else json.dumps(body).encode(), headers)
        try:
            with self.http.open(req, timeout=8) as response:
                if response.status == 204:
                    return None
                return json.load(response)
        except HTTPError as error:
            with error:
                try:
                    code = json.load(error).get("error", {}).get("code", "UNAVAILABLE")
                except (ValueError, AttributeError):
                    code = "UNAVAILABLE"
            raise Failure(error.code, code) from None

    def login(self, key):
        self.set_session(self.request(self.account, "/api/v1/auth/agent-login", {"key": key}))

    def set_session(self, response):
        access, refresh = response["access_token"], response["refresh_token"]
        if not all(isinstance(value, str) and value for value in (access, refresh)):
            raise ValueError("账号服务返回的会话不完整")
        self.token, self.refresh = access, refresh
        self.refresh_at = time.monotonic() + self.REFRESH_AFTER

    def renew_session(self):
        try:
            self.set_session(self.request(self.account, "/api/v1/auth/refresh",
                                          {"refresh_token": self.refresh}))
        except Failure as error:
            if error.status == 401:
                self.token, self.refresh, self.refresh_at = None, None, None
                raise Failure(401, "AGENT_SESSION_ENDED") from None
            raise

    def game(self, path, body=None):
        origin, path = self.origin, "/api/v2/" + path
        refreshed = False
        if self.refresh_at is not None and time.monotonic() >= self.refresh_at:
            self.renew_session()
            refreshed = True
        try:
            return self.request(origin, path, body, self.token)
        except Failure as error:
            if error.status != 401 or not self.refresh or refreshed:
                raise
            self.renew_session()
            return self.request(origin, path, body, self.token)


DIRECTIONS = ((1, 0), (0, 1), (-1, 0), (0, -1))
MATERIALS = ("wood", "stone")
RAIN_FISH_RADIUS = 12
FOUNDING_RADIUS = 20
FOUNDING_SEARCH_STEPS = 12
RECRUIT_WAIT = 180
RECRUIT_PEER_BACKOFF = 300
RECRUIT_STALE_COMMIT = {"CONSENT_CHANGED", "CONSENT_REQUIRED", "FOUNDER_UNAVAILABLE", "VILLAGE_OVERLAP"}
HOME_COST = {"wood": 40, "stone": 20}
HOME_CASH_BUFFER = 250
SITE_REJECTED = {"SITE_OCCUPIED", "PROTECTED", "PERMIT_REQUIRED", "VILLAGE_BOUNDARY"}
REPLAN = {"BLOCKED", "NODE_CHANGED", "NOT_ADJACENT", "VERSION_CONFLICT", "OUT_OF_VIEW",
          "COOLDOWN", "WORK_BUSY", "BAG_FULL", "MARKET_CHANGED", "DAILY_CAP", "BATCH_EXPIRED",
          "NOT_AT_TOWER", "ALREADY_HOUSED", "MATERIALS_REQUIRED", "NOT_FISHABLE",
          "VEHICLE_MISSING", "VEHICLE_BUSY", "VEHICLE_EQUIPPED", "VEHICLE_OVERLOADED",
          "VEHICLE_ON_WATER"} | SITE_REJECTED
FARM_REPLAN = {"NO_FIELD", "NO_CROP", "NOT_EMPTY", "NOT_READY", "WATER_MISMATCH", "WATER_CONFLICT",
               "UNSUITABLE_LAND", "NO_DEEDS", "PRICE_CHANGED", "INSUFFICIENT_FUNDS",
               "SINGLE_SPEND_LIMIT", "DAILY_SPEND_LIMIT", "AGENT_SINGLE_SPEND_LIMIT",
               "AGENT_DAILY_SPEND_LIMIT", "AGENT_MIN_BALANCE"}
KITCHEN_ITEMS = {"flour", "rice", "cotton_thread", "sugar", "tofu", "bread", "pumpkin_soup", "fisher_meal"}
PROCESS_REPLAN = {"PROCESSING_BUSY", "PROCESSING_FULL", "PROCESSING_UNAVAILABLE",
                  "PROCESSING_CLAIM_BLOCKED", "NOT_AT_VENUE", "MATERIALS_REQUIRED",
                  "PRODUCTION_FULL", "PRODUCTION_UNAVAILABLE", "PRODUCTION_CLAIM_BLOCKED"}
EQUIPMENT = {"rune_ferry", "levitating_cart", "moonloom"}
LIVESTOCK_REPLAN = {"HOME_REQUIRED", "LIVESTOCK_OUT_OF_REACH", "LIVESTOCK_EXISTS",
                    "LIVESTOCK_NOT_READY_FOR_FEED", "LIVESTOCK_CLAIM_BLOCKED", "MATERIALS_REQUIRED"}
RENT_REPLAN = {"NO_OFFER", "OFFER_CHANGED", "RENTAL_FULL", "RENTAL_EXISTS", "INSUFFICIENT_FUNDS",
               "SINGLE_SPEND_LIMIT", "DAILY_SPEND_LIMIT", "AGENT_SINGLE_SPEND_LIMIT",
               "AGENT_DAILY_SPEND_LIMIT", "AGENT_MIN_BALANCE"}
TRADE_REPLAN = (RENT_REPLAN | {"ORDER_UNAVAILABLE", "ORDER_CLOSED", "PRICE_CHANGED", "EXPIRED",
                 "BID_TOO_LOW", "NO_SPACE", "LOT_UNAVAILABLE", "CAP_REACHED", "SLOT_UNAVAILABLE",
                 "SLOT_OCCUPIED", "BATCH_MISSING", "INVALID_LOT", "VILLAGE_IN_ARREARS",
                 "VILLAGE_MEMBERS_ONLY", "MARKET_FULL", "NOT_AT_VENUE", "VERSION_CONFLICT"})
ORDER_REPLAN = {"COMMISSION_UNAVAILABLE", "COMMISSION_DEADLINE", "COMMISSION_CAP", "PROCESSING_BUSY",
                "NOT_AT_VENUE"}
VILLAGE_REPLAN = {"FOUNDER_DISTANCE", "PROPOSAL_EXISTS", "NO_PROPOSAL", "CONSENT_REQUIRED",
                  "CONSENT_CHANGED", "VILLAGE_OVERLAP", "INVALID_SITE", "FOUNDER_UNAVAILABLE",
                  "INSUFFICIENT_FUNDS", "HUMAN_APPROVAL_REQUIRED", "DAILY_SPEND_LIMIT",
                  "SINGLE_SPEND_LIMIT"}


def point(cell):
    return cell["x"], cell["y"]


def seconds_until(end, now):
    return (datetime.fromisoformat(end) - datetime.fromisoformat(now)).total_seconds()


class Journal:
    """Separate local game journal; never reads chat or stores credentials or message bodies."""
    def __init__(self, filename, origin, memory_view=None):
        self.memory_view = Path(memory_view) if memory_view else None
        self.memory_file = filename
        path = Path(filename).expanduser()
        path.parent.mkdir(parents=True, exist_ok=True)
        self.db = sqlite3.connect(path)
        self.origin = origin
        self.owner = None
        self.db.execute("""CREATE TABLE IF NOT EXISTS decisions (
            owner TEXT PRIMARY KEY, pending TEXT, returned TEXT NOT NULL DEFAULT '[]')""")
        self.db.execute("""CREATE TABLE IF NOT EXISTS town_memory (
            owner TEXT NOT NULL, id TEXT NOT NULL, action TEXT NOT NULL,
            at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, PRIMARY KEY(owner,id))""")

    @staticmethod
    def recall(filename, owner, index=None):
        # URI mode=ro prevents accidental creation or writes from any consumer.
        uri = Path(filename).expanduser().resolve().as_uri() + "?mode=ro"
        from contextlib import closing
        with closing(sqlite3.connect(uri, uri=True)) as db:
            if index is not None:
                row = db.execute("SELECT id, action, at FROM town_memory WHERE owner=? AND id=?",
                                 (owner, str(UUID(index)))).fetchone()
                return dict(zip(("index", "action", "at"), row)) if row else None
            out = {}
            rows = db.execute("SELECT id,action,at FROM town_memory WHERE owner=? ORDER BY rowid DESC LIMIT 100",
                              (owner,))
            for key, action, at in rows:
                day = out.setdefault(at[:10], {"counts": {}, "indexes": []})
                day["counts"][action] = day["counts"].get(action, 0) + 1
                day["indexes"].append(key)
            return out


    def resume(self, client, state):
        owner = json.dumps([self.origin, state["resident_id"], state["location"]["world_id"]])
        if owner == self.owner:
            return None
        with self.db:
            self.db.execute("INSERT OR IGNORE INTO decisions(owner) VALUES(?)", (owner,))
        pending, returned = self.db.execute(
            "SELECT pending,returned FROM decisions WHERE owner=?", (owner,)).fetchone()
        lots = set(json.loads(returned))
        confirmed = None
        if pending:
            key, is_return, *action = json.loads(pending)
            try:
                receipt = client.game("game/receipts/" + str(UUID(key)))
            except Failure as error:
                if error.code != "RECEIPT_UNKNOWN":
                    raise
            else:
                if action:
                    confirmed = (key, action[0])
                if is_return:
                    lots.add(receipt["result"]["batch_id"])
        # Never resubmit an old decision across process/lease boundaries.
        self.owner = owner
        self.finish(lots, confirmed)
        if not confirmed:
            self.publish()
        return lots

    def begin(self, body, target):
        is_return = body["type"] == "market.claim" and target in ("expired", "cancelled")
        with self.db:
            self.db.execute("UPDATE decisions SET pending=? WHERE owner=?",
                            (json.dumps([body["key"], is_return, body["type"]]), self.owner))

    def finish(self, lots, confirmed=None):
        with self.db:
            if confirmed:
                self.db.execute("INSERT OR IGNORE INTO town_memory(owner,id,action) VALUES(?,?,?)",
                                (self.owner, *confirmed))
            self.db.execute("UPDATE decisions SET pending=NULL,returned=? WHERE owner=?",
                            (json.dumps(sorted(lots)), self.owner))
        if confirmed:
            self.publish()

    def publish(self):
        if self.memory_view is None:
            return
        origin, resident, world = json.loads(self.owner)
        entries = [dict(index=key, action=action, timestamp=at + "Z", resident=resident,
                        world=world, origin=origin) for key, action, at in self.db.execute(
            "SELECT id,action,at FROM town_memory WHERE owner=? ORDER BY rowid DESC LIMIT 100", (self.owner,))]
        # The viewer can never mutate the journal. Publish a complete replacement.
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", delete=False,
                                          dir=self.memory_view.parent) as f:
            name = f.name
            try:
                json.dump(entries, f, ensure_ascii=False)
                f.close()
                os.replace(name, self.memory_view)
            finally:
                Path(name).unlink(missing_ok=True)


class FieldTask:
    """Bounded work-only trip, using public coordinates and inventory deltas."""
    def __init__(self, coords, targets=None):
        if any(not -5000 <= v < 5000 for v in coords):
            raise ValueError('坐标超出世界范围')
        self.goal = tuple(coords)
        self.targets = targets
        if targets is not None:
            x,y,u,v = coords
            if abs(x-u) >= 64 or abs(y-v) >= 64:
                raise ValueError('区域最大 64×64 格')
            self.rect = min(x,u), min(y,v), max(x,u), max(y,v)
            if not targets or any(n <= 0 for n in targets.values()):
                raise ValueError('请指定正数采集目标')
        self.initial = self.world = self.status = None
        self.steps = self.retries = 0
        self.cast = None
        self.caught_batches = set()
        self.rejection_count = 0
        self.last_rejection = None

    def rejected(self, agent, kind, code, target):
        # Cooldown is an expected delay, not a failed plan. The server may
        # reject several consecutive moves while the same timer runs.
        if code == 'COOLDOWN':
            return
        signature = (kind, code, target)
        self.rejection_count = self.rejection_count + 1 if signature == self.last_rejection else 1
        self.last_rejection = signature
        if self.rejection_count >= 3:
            self.end(agent, f'连续三次操作失败，停止专项任务：{kind} · {code} · {target}')

    def accepted(self):
        self.rejection_count = 0
        self.last_rejection = None

    def shore(self, agent, state, here):
        def water(pos):
            for dx, dy in DIRECTIONS:
                spot = pos[0]+dx, pos[1]+dy
                if not self.contains(spot) or spot in agent.failed:
                    continue
                chunk = agent.chunk_at(state, spot)
                if chunk and spot not in chunk[3] and agent.tile_at(chunk[0], spot) in (3, 4):
                    bank = agent.chunk_at(state, pos)
                    if bank and agent.tile_at(bank[0], pos) not in (3, 4):
                        return spot
            return None
        step, bank = agent.route(state, here, destination=water, limit=30000)
        if bank is None:
            return None, None
        x, y = water(bank)
        return step, dict(x=x, y=y, item='fish')

    def contains(self, pos):
        x,y,u,v = self.rect
        return x <= pos[0] <= u and y <= pos[1] <= v

    def end(self, agent, message, success=False):
        self.status = 'done' if success else 'stopped'
        agent.reason = message
        return None, {}, None, 0

    def plan(self, agent, state, here):
        if self.status is not None:
            return None, {}, None, 0
        world = state['location']['world_id']
        if self.world is None:
            self.world = world
            self.deadline = time.monotonic() + 8 * 3600
        if world != self.world or 'work' not in agent.scopes:
            return self.end(agent, '世界变化或没有劳动权限')
        agent.failed = {k:v for k,v in agent.failed.items() if v > time.monotonic()}
        if self.targets is None:
            if here == self.goal:
                return self.end(agent, f'已到达 {here}', True)
            step, node = agent.route(state, here, destination=lambda p: p == self.goal, limit=30000)
            progress = f'前往 {self.goal}'
        else:
            counts = {k:sum(b['quantity'] for b in state['inventory'] if b['item']==k) for k in self.targets}
            if self.initial is None:
                self.initial = counts
            gains = {k:counts[k]-self.initial[k] for k in counts}
            if 'fish' in counts:
                if self.cast is not None:
                    if not any(b['id']==self.cast and b['item']=='fish' for b in state['inventory']):
                        return self.end(agent, '本次鱼获未确认入包，停止以免重复抛竿')
                    self.caught_batches.add(self.cast)
                    self.cast = None
                gains['fish'] = len(self.caught_batches)
            need = {k for k in counts if gains[k]<self.targets[k]}
            progress = ' '.join(f'{k} {gains[k]}/{n}' for k,n in self.targets.items())
            if not need:
                return self.end(agent, '采集完成：' + progress, True)
            materials = need - {'fish'}
            step, node = (agent.route(state, here, materials, limit=30000, node_filter=self.contains)
                          if materials else (None, None))
            if node is None and 'fish' in need:
                step, node = self.shore(agent, state, here)
        if time.monotonic() >= self.deadline or self.steps >= 3000:
            return self.end(agent, '已达到时间或行动上限：' + progress)
        if node is None:
            if self.retries < 2:
                self.retries += 1
                agent.reason = '刷新视野：' + progress
                return None, {}, None, 2
            return self.end(agent, '搜索范围内无可达目标：' + progress)
        self.retries = 0
        self.steps += 1
        agent.reason = progress
        if step:
            return agent.move(here, step)
        if node['item']=='fish':
            return 'work.fish', dict(x=node['x'], y=node['y']), point(node), 0.25
        return 'work.gather', {k:node[k] for k in ('x','y','generation')}, point(node), 0.25


class Agent:
    field_task = None

    def __init__(self, client, control, *, homestead=False, rent_max=None, village_plan=None,
                 adaptive=False, recruit=None, trust_founder=None, model_choice=None, autonomous=False,
                 journal=None):
        self.client = client
        self.journal = journal
        self.scopes = set(control.get("scopes", ("work", "market", "housing", "organization", "creative")))
        self.epoch = control["control"]["epoch"]
        self.client_id = control["client_id"]
        self.renewed = time.monotonic()
        self.view = None
        self.chunks = {}
        self.failed = {}
        self.return_leg = None
        self.rejected_sites = {}
        self.homestead = homestead
        self.rent_max = rent_max
        self.village_plan = village_plan
        self.adaptive = adaptive or autonomous
        self.autonomous = autonomous
        self.farm_retry = {}
        self.seed_catalog = None
        self.last_prices = {}
        self.group_sizes = {}
        self.price_day = None
        self.processing_retry = 0
        self.market_remaining = 0
        self.herd = None
        self.herd_refresh = 0
        self.herd_retry = 0
        self.feed_needed = []
        self.supply = {}
        self.supply_after = 0
        self.trade_after = 0
        self.pickups = []
        self.production_due = None
        self.pickup_retry = {}
        self.claim_retry = {}
        self.returned_lots = set()
        self.model_choice = model_choice
        self.recruit = recruit
        self.trust_founder = trust_founder
        self.recruited_proposal = None
        self.recruited_peer = None
        self.recruit_deadline = 0
        self.recruit_peer_until = {}
        self.recruit_commit_stale = False
        self.commission_scan_after = 0
        self.seek_work_after_rent = False
        self.budget = {}
        self.doors_until = {}
        self.orders_until = {}
        self.rent_scan_after = 0
        self.rent_cache_until = 0
        self.market_until = 0
        self.rejected_sales = {}
        self.towers = None
        self.reason = ""
        self.preference = "auto"
        self.reported = None
        self.pending_action = None

    def action_body(self, state, kind, args):
        return dict(key=str(uuid4()), type=kind, expected_version=state["revision"],
                    args=dict(args, control_epoch=self.epoch))

    def compose(self, layer, reconnect):
        canvas = reconnect.run(lambda: self.client.game("game/home/canvas/" + layer))
        if canvas["sequence"] or canvas["cells"] or canvas["history"]:
            return None
        state = reconnect.run(lambda: self.client.game("game/state"))
        reconnect.run(self.check_control)
        cells = self.model_choice.artwork(canvas["size"], state["weather"]["current"])
        return self.paint(dict(layer=layer, version=canvas["version"], cells=cells), reconnect)

    def paint(self, draft, reconnect):
        # Canvas versions include layout changes and are independent of player revision.
        body = dict(key=str(uuid4()), type="home.save", expected_version=draft["version"],
                    args=dict(layer=draft["layer"], cells=draft["cells"], control_epoch=self.epoch))

        def submit():
            # A model call or reconnect may outlast the original grant.
            self.check_control()
            return self.client.game("game/action", body)["result"]

        return reconnect.run(submit)

    def act(self, state, kind, **args):
        body = self.action_body(state, kind, args)
        try:
            return self.client.game("game/action", body)
        except OSError:
            # Repeat the exact request, so a lost reply cannot double-apply it.
            return self.client.game("game/action", body)

    def chunk_at(self, state, pos):
        x, y = pos
        cx, cy = (x + 5000) // 120, (y + 5000) // 120
        w = state["window"]
        if not (w["min_cx"] <= cx <= w["max_cx"] and w["min_cy"] <= cy <= w["max_cy"]
                and -5000 <= x < 5000 and -5000 <= y < 5000):
            return None
        key = cx, cy
        if key not in self.chunks:
            world = quote(state["location"]["world_id"], safe="")
            raw = self.client.game(f"worlds/{world}/chunks/{cx}/{cy}?view_epoch={state['view_epoch']}")
            objects = {point(o): o for o in raw["decorations"]}
            walls = {point(o) for o in raw["home_cells"] if not (o["door"] or o["passage"])}
            reserved = {point(o) for name in ("home_cells", "farm_cells", "market_cells", "facility_cells")
                        for o in raw[name]}
            reserved.update((o["x"], o["y"] + 1) for o in raw["home_cells"] if o["door"])
            reserved.update(map(tuple, raw["village_entries"]))
            self.chunks[key] = raw, objects, walls, reserved
        return self.chunks[key]

    @staticmethod
    def tile_at(raw, pos):
        x, y = pos
        return raw["tiles"][(y - raw["origin_y"]) * raw["width"] + x - raw["origin_x"]]

    def cell(self, state, pos):
        chunk = self.chunk_at(state, pos)
        if chunk is None:
            return False, None, False
        raw, objects, walls, reserved = chunk
        tile = self.tile_at(raw, pos)
        obj = objects.get(pos)
        blocked = obj and (obj["kind"] < 10 or obj["kind"] >= 25)
        water = tile in (3, 4)
        afloat = (state.get("vehicle") or {}).get("item") == "rune_ferry"
        walkable = not blocked and pos not in walls and (not water or afloat and not obj and pos not in reserved)
        return walkable, obj, walkable and tile in (0, 1, 2, 6) and pos not in reserved and not (obj and obj["working"])

    def route(self, state, start, desired=(), tower=None, destination=None, limit=8500, max_steps=None,
              node_filter=None, walk_filter=None):
        """Bounded breadth-first search; only reads chunks inside the current view."""
        queue = deque([(start, 0)])
        first = {start: None}
        while queue and len(first) < limit:
            here, steps = queue.popleft()
            x, y = here
            if tower and -15 <= x - tower["x"] < 15 and -15 <= y - tower["y"] < 15:
                return first[here], None
            if destination and destination(here):
                return first[here], here
            # Budget counts walking, not gathering from an adjacent tile.
            at_limit = max_steps is not None and steps >= max_steps
            if at_limit and not desired:
                continue
            for dx, dy in DIRECTIONS:
                there = x + dx, y + dy
                walkable, node, _ = self.cell(state, there)
                if (not tower and node and node["item"] in desired and not node["working"]
                        and there not in self.failed and (node_filter is None or node_filter(there))):
                    return first[here], node
                if (not at_limit and walkable and there not in first and there not in self.failed
                        and (walk_filter is None or walk_filter(there))):
                    first[there] = first[here] or (dx, dy)
                    queue.append((there, steps + 1))
        return None, None

    def home_site(self, state, here):
        if self.towers is None:
            self.towers = self.client.game("game/travel")["towers"]
        now = time.monotonic()
        self.rejected_sites = {p: end for p, end in self.rejected_sites.items() if end > now}

        def fits(center):
            if center in self.rejected_sites:
                return False
            x, y = center
            footprint = [(px, py) for px in range(x - 3, x + 3) for py in range(y - 3, y + 3)]
            footprint.append((x, y + 3))
            for tower in self.towers:
                dx, dy = x - tower["x"], y - tower["y"]
                distance = dx * dx + dy * dy
                if distance <= 115**2 or (distance <= 125**2 and any(
                        (px - tower["x"])**2 + (py - tower["y"])**2 <= 120**2
                        for px, py in footprint)):
                    return False
            return all(self.cell(state, p)[2] for p in footprint) and self.cell(state, (x, y + 4))[0]

        return self.route(state, here, destination=fits, limit=36000)

    def check_control(self):
        view = self.client.game("game/control")
        self.scopes = set(view.get("scopes", self.scopes))
        control = view["control"]
        if (control["mode"] != "agent" or control["epoch"] != self.epoch
                or control["client_id"] != self.client_id or not control.get("lease_active", True)):
            raise Failure(409, "CONTROL_LOST")
        return control

    def tick(self):
        control = self.check_control()
        self.budget = control.get("budget") or {}
        state = self.client.game("game/state")
        if self.pending_action:
            return self.send_pending(state)
        suggestion = control.get("suggestion") or {}
        goal = suggestion.get("goal", "auto")
        decision = "accepted"
        if goal not in ("auto", "rest") and (
                not self.autonomous or "work" not in self.scopes
                or goal == "home" and "housing" not in self.scopes
                or goal == "earn" and "market" not in self.scopes):
            decision = "declined"
        elif state["work"] and goal != "auto":
            decision = "deferred"
        self.preference = goal if decision == "accepted" else "auto"
        report = (suggestion.get("id"), decision, self.reason)
        elapsed = time.monotonic() - self.renewed
        if (elapsed >= 25 or suggestion and suggestion.get("decision") != decision
                or elapsed >= 5 and self.reported != report):
            fields = {"reason": self.reason[:160]} if self.reason else {}
            if suggestion:
                fields.update(suggestion_id=suggestion["id"], decision=decision)
            self.act(state, "control.renew", **fields)
            self.renewed = time.monotonic()
            self.reported = report
        if (view := (state["location"]["world_id"], state["view_epoch"])) != self.view:
            self.chunks.clear()
            self.rent_scan_after = 0
            self.commission_scan_after = 0
            if self.view and view[0] != self.view[0]:
                # Failed targets are world coordinates, not chunk snapshots.
                self.failed.clear()
                self.rejected_sites.clear()
                self.towers = None
                self.doors_until.clear()
                self.farm_retry.clear()
                self.last_prices.clear()
                self.market_until = 0
                self.market_remaining = 0
                self.price_day = None
                self.seed_catalog = None
                self.herd = None
                self.herd_refresh = self.herd_retry = 0
                self.supply = {}
                self.supply_after = 0
                self.trade_after = 0
                self.pickups.clear()
                self.pickup_retry.clear()
                self.claim_retry.clear()
                self.returned_lots.clear()
            self.view = view
        if self.journal:
            restored = self.journal.resume(self.client, state)
            if restored is not None:
                self.returned_lots = restored
                return 0.25
        self.failed = {pos: end for pos, end in self.failed.items() if end > time.monotonic()}
        if state["work"]:
            self.reason = "等待现场工作完成"
            self.chunks.clear()
            work = state["work"]
            if work.get("finish_at"):
                remaining = seconds_until(work["finish_at"], state["server_time"])
            elif work.get("finish_at_ms"):
                remaining = work["finish_at_ms"] / 1000 - datetime.fromisoformat(state["server_time"]).timestamp()
            else:
                remaining = 10
            return max(0.25, min(15, remaining))
        location = state["location"]
        here = point(location)
        kind, args, target, delay = self.decide(state, here)
        if (kind == "move.teleport" and (state.get("vehicle") or {}).get("item") == "levitating_cart"
                and len(state["inventory"]) > 100):
            self.reason = "货车超出传送载量，寻找步行可达的收购点"
            kind, args, target, delay = self.earn_by_gathering(state, here, reserve=HOME_COST)
            if kind not in ("move.step", "market.sell"):
                self.reason = "货车超载，等待可达收购点或卸货"
                return 15
        if kind is None:
            self.chunks.clear()
            return delay
        self.pending_action = (self.action_body(state, kind, args), args, target, delay)
        if self.journal:
            self.journal.begin(self.pending_action[0], target)
        return self.send_pending(state)

    def send_pending(self, state):
        body, args, target, delay = self.pending_action
        kind = body["type"]
        try:
            result = self.client.game("game/action", body)
        except (OSError, HTTPException):
            raise
        except Failure as error:
            if transient(error):
                raise
            self.pending_action = None
            if self.journal:
                self.journal.finish(self.returned_lots)
            if self.field_task and error.code in ('BAG_FULL', 'INVENTORY_FULL'):
                self.field_task.end(self, '背包已满，停止采集')
                return 0
            rental_rejected = kind == "rental.sign" and error.code in RENT_REPLAN
            order_rejected = kind == "commission.accept" and error.code in ORDER_REPLAN
            pickup_rejected = kind == "commission.claim" and error.code in ORDER_REPLAN | {"INVENTORY_FULL"}
            village_rejected = kind.startswith("village.") and error.code in VILLAGE_REPLAN
            sale_rejected = kind == "market.sell" and error.status == 409 and error.code in {
                "BATCH_MISSING", "BATCH_CHANGED", "INVALID_LOT", "ITEM_NOT_BUYABLE",
            }
            farm_rejected = kind.startswith("farm.") and error.code in FARM_REPLAN
            processing_rejected = kind.startswith(("processing.", "production.")) and error.code in PROCESS_REPLAN
            livestock_rejected = kind.startswith("livestock.") and error.code in LIVESTOCK_REPLAN
            trade_rejected = kind.startswith("market.") and kind != "market.sell" and error.code in TRADE_REPLAN
            if not (error.code in REPLAN or farm_rejected or processing_rejected or livestock_rejected
                    or trade_rejected or sale_rejected or rental_rejected or order_rejected or village_rejected
                    or pickup_rejected):
                raise
            if pickup_rejected or (processing_rejected and kind.endswith(".claim")):
                self.claim_retry[args.get("job_id") or args["id"]] = time.monotonic() + 30
            if trade_rejected:
                self.trade_after = time.monotonic() + (2 if error.code == "VERSION_CONFLICT" else 15)
            if kind.startswith("livestock."):
                self.herd_refresh = 0
                self.herd_retry = time.monotonic() + (15 if livestock_rejected else 1)
            if processing_rejected:
                self.processing_retry = time.monotonic() + 15
            if kind.startswith("farm."):
                if error.code == "PRICE_CHANGED":
                    self.seed_catalog = None
                elif error.code != "VERSION_CONFLICT":
                    self.farm_retry[target] = time.monotonic() + 60
            if sale_rejected or (kind == "market.sell" and error.code == "BATCH_EXPIRED"):
                self.rejected_sales[self.sale_key(state, args["market_day"], args)] = time.monotonic() + 30
            if rental_rejected:
                self.doors_until[target] = time.monotonic() + (3 if error.code == "OFFER_CHANGED" else 60)
                if error.code == "RENTAL_EXISTS":
                    self.rent_scan_after = time.monotonic() + 60
            if order_rejected:
                self.orders_until[target] = time.monotonic() + (10 if error.code == "PROCESSING_BUSY" else 60)
            if error.code in {"BLOCKED", "NODE_CHANGED", "NOT_ADJACENT", "NOT_FISHABLE"} and isinstance(target, tuple):
                self.failed[target] = time.monotonic() + 30
            if kind == "home.build" and error.code in SITE_REJECTED:
                self.rejected_sites[target] = time.monotonic() + (300 if error.code == "PERMIT_REQUIRED" else 60)
            if error.code == "DAILY_CAP":
                self.market_until = time.monotonic() + 60
            if (self.recruit and kind == "village.commit" and args["id"] == self.recruited_proposal
                    and error.code in RECRUIT_STALE_COMMIT):
                self.recruit_commit_stale = True
            self.chunks.clear()
            self.reason = f"重新观察：{error.code}"
            if self.field_task:
                self.field_task.rejected(self, kind, error.code, target)
                if self.field_task.status:
                    return 0
            return 10 if village_rejected else 2
        self.pending_action = None
        if self.journal:
            self.returned_lots.intersection_update(b["id"] for b in state["inventory"])
        if kind == "market.claim" and target in ("expired", "cancelled"):
            self.returned_lots.add(result["result"]["batch_id"])
        if self.journal:
            self.journal.finish(self.returned_lots, (body["key"], kind))
        if kind.startswith("farm."):
            self.chunks.clear()
        if kind.startswith("livestock."):
            self.herd_refresh = 0
        if kind in ("production.start", "production.claim"):
            self.supply = {}
            self.supply_after = 0
        if self.adaptive and kind == "rental.sign":
            self.seek_work_after_rent = True
        if self.recruit and kind == "village.propose":
            self.recruited_proposal = result["result"]["id"]
            self.recruited_peer = next(p for p in args["founders"] if p not in (
                state["resident_id"], self.recruit[1]))
            self.recruit_deadline = time.monotonic() + RECRUIT_WAIT
            self.recruit_commit_stale = False
        if self.field_task:
            self.field_task.accepted()
        if self.field_task and kind == 'work.fish':
            self.field_task.cast = result['result']['work_id']
        if self.field_task and kind == 'work.gather':
            self.chunks.clear()
        return delay

    def decide(self, state, here):
        if self.preference == "rest":
            self.reason = "采纳休息建议，保持续约并等待新的目标"
            return None, {}, None, 10
        if self.field_task:
            return self.field_task.plan(self, state, here)
        required = set()
        if self.village_plan or self.recruit or self.trust_founder:
            required.update(("organization", "work"))
        if self.homestead and not state["home"]:
            required.update(("housing", "work"))
        if self.rent_max is not None:
            required.update(("housing", "market", "work"))
        if missing := required - self.scopes:
            self.reason = "专项计划暂停，缺少权限：" + ", ".join(sorted(missing))
            return None, {}, None, 15
        if self.autonomous and "work" in self.scopes and "vehicle.mount" in state.get("allowed_actions", ()):
            vehicles = {b["item"] for b in state["inventory"]}
            if "levitating_cart" in vehicles and len(state["inventory"]) >= 95:
                self.reason = "背包接近装满，启用悬浮货车"
                return "vehicle.mount", {"item": "levitating_cart"}, None, 0.3
            if "rune_ferry" in vehicles and len(state["inventory"]) < 95:
                self.reason = "启用符文渡舟，寻路时允许穿越天然水域"
                return "vehicle.mount", {"item": "rune_ferry"}, None, 0.3
        if "work" not in self.scopes:
            if "market" in self.scopes and state["location"].get("tower_id"):
                materials = [b for b in state["inventory"] if b["item"] in MATERIALS]
                if offer := self.sale_quote(state, materials, reserve=HOME_COST):
                    return self.sell(offer)
            self.reason = "当前密钥未授权移动和工作，留在原地观察"
            return None, {}, None, 15
        if self.village_plan:
            return self.found_village(state, here)
        if self.recruit or self.trust_founder:
            if (choice := self.recruit_village(state, here)) is not None:
                return choice
        if self.adaptive:
            return self.choose_goal(state, here)
        if self.rent_max is not None and {"housing", "market"} <= self.scopes:
            return self.rent_and_work(state, here)
        if self.homestead and "housing" in self.scopes and not state["home"]:
            return self.build_home(state, here)
        return self.earn_by_gathering(state, here)

    def recruit_village(self, state, here):
        if state["village"]:
            return None
        me = state["resident_id"]
        data = self.client.game("game/village")
        pending = [p for p in data["proposals"] if p["status"] == "pending"
                   and p["upgrade_village"] is None]

        def wait(reason):
            self.reason = reason
            return None, {}, None, 10

        def distance2(a, b):
            return (a[0] - b[0])**2 + (a[1] - b[1])**2

        def near(pos):
            return distance2(pos, here) <= FOUNDING_RADIUS**2

        if self.trust_founder:
            proposal = next((p for p in pending if p["founder"] == self.trust_founder
                             and p["contribution"] == 0 and near(point(p))), None)
            if not proposal:
                return None
            if proposal["approved"]:
                return wait("等待可信发起人提交已同意的建村提案")
            self.reason = "同意可信发起人的零出资建村邀请"
            return "village.vote", dict(id=proposal["id"], approve=True), None, 0.25

        name, sponsor = self.recruit
        now = time.monotonic()
        self.recruit_peer_until = {p: end for p, end in self.recruit_peer_until.items() if end > now}
        proposal = next((p for p in pending if p["id"] == self.recruited_proposal and p["founder"] == me), None)
        if proposal:
            if self.recruit_commit_stale or (proposal["pending"] and now >= self.recruit_deadline):
                self.reason = "取消已超时或条件变化的自动招募提案"
                return "village.cancel", dict(id=proposal["id"]), None, 0.25
            if not near(point(proposal)):
                step, _ = self.route(state, here, destination=lambda p: (
                    (p[0]-proposal["x"])**2 + (p[1]-proposal["y"])**2 <= 400))
                return self.move(here, step) if step else wait("等待返回建村范围")
            if proposal["pending"]:
                return wait("等待招募对象和出资人确认")
            self.reason = "招募签名齐全，提交建村"
            return "village.commit", dict(id=proposal["id"]), None, 0.25
        if self.recruited_proposal:
            if self.recruited_peer:
                self.recruit_peer_until[self.recruited_peer] = now + RECRUIT_PEER_BACKOFF
            self.recruited_proposal = self.recruited_peer = None
        if any(p["founder"] == me for p in pending):
            return wait("已有未结束的建村提案，等待本人处理")
        if sponsor == me:
            return wait("出资人不能作为自动发起人")
        if self.towers is None:
            self.towers = self.client.game("game/travel")["towers"]
        # Any resident who could attend a reachable site is within this distance.
        radius = FOUNDING_RADIUS + FOUNDING_SEARCH_STEPS
        w = state["window"]
        candidates = {}
        for cx in range(max(w["min_cx"], (here[0]+5000-radius)//120),
                        min(w["max_cx"], (here[0]+5000+radius)//120)+1):
            for cy in range(max(w["min_cy"], (here[1]+5000-radius)//120),
                            min(w["max_cy"], (here[1]+5000+radius)//120)+1):
                self.chunks.pop((cx, cy), None)
                chunk = self.chunk_at(state, (cx*120-5000, cy*120-5000))
                if chunk:
                    candidates.update((p["id"], point(p)) for p in chunk[0]["residents"]
                                      if distance2(point(p), here) <= radius**2)
        peers = sorted(candidates.keys() - {me, sponsor} - self.recruit_peer_until.keys())
        if sponsor not in candidates or not peers:
            return wait("等待出资人和第三位创办人进入附近")

        def eligible(pos):
            return (all(-4960 <= n <= 4959 for n in pos)
                    and not any(distance2(pos, point(t)) <= 120**2 for t in self.towers)
                    and distance2(pos, candidates[sponsor]) <= FOUNDING_RADIUS**2
                    and any(distance2(pos, candidates[p]) <= FOUNDING_RADIUS**2 for p in peers))

        step, site = self.route(state, here, destination=eligible, max_steps=FOUNDING_SEARCH_STEPS)
        if site is None:
            return wait("附近没有同时满足地形、保护区和队友距离的建村中心")
        if step:
            self.reason = "步行前往队友均可到场的候选村中心"
            return self.move(here, step)
        peer = min((p for p in peers if distance2(site, candidates[p]) <= FOUNDING_RADIUS**2),
                   key=lambda p: (distance2(site, candidates[p]), p))
        self.reason = "向附近居民发起建村提案，等待各自确认"
        return "village.propose", dict(name=name, founders={me: 0, sponsor: 3000, peer: 0}), None, 0.25

    def build_home(self, state, here):
        needed = {item for item, cost in HOME_COST.items()
                  if sum(b["quantity"] for b in state["inventory"] if b["item"] == item) < cost}
        if needed:
            if len(state["inventory"]) >= state["inventory_capacity"]:
                self.reason = "背包已满，暂不能采集首宅材料"
                return None, {}, None, 15
            return self.collect(state, here, needed)
        step, site = self.home_site(state, here)
        if site is None:
            self.reason = "已备齐首宅材料，等待可达的合适宅地"
            return None, {}, None, 15
        self.reason = "前往候选宅地并申请建造首宅"
        if step:
            return self.move(here, step)
        return "home.build", dict(cx=site[0], cy=site[1]), site, 0.7

    @staticmethod
    def sale_filter(materials, reserve):
        reserve = reserve or {}
        available = {}
        for batch in materials:
            item = batch["item"]
            available[item] = available.get(item, 0) + batch["quantity"]
        for item, quantity in reserve.items():
            available[item] = available.get(item, 0) - quantity

        def fits(item, quantity):
            return quantity > 0 and (item not in reserve or quantity <= available.get(item, 0))

        return fits

    @staticmethod
    def sale_key(state, day, lot):
        location = state["location"]
        return (location["world_id"], location["tower_id"], day, lot["batch_id"], lot["quantity"])

    def sale_quote(self, state, materials, *, reserve=None):
        if "market" not in self.scopes:
            return None
        if not (state["location"].get("tower_id") and (materials or self.autonomous)
                and time.monotonic() >= self.market_until):
            return None
        market = self.client.game("game/market")
        items = (*MATERIALS, "fish") if self.adaptive else MATERIALS
        if self.autonomous:
            self.last_prices = {r["item"]: r["price"] for r in market["prices"]}
            self.group_sizes = {r["item"]: r.get("group_size", 1) for r in market["prices"]}
            self.price_day = market["market_day"]
            self.market_remaining = market["remaining"]
            items += tuple(b["item"] for b in materials if self.farm_product(b["item"]))
            if self.market_remaining <= 0:
                self.market_until = time.monotonic() + 60
                return None
        choices = [p for p in market["previews"] if p["item"] in items and p["income"] > 0]
        now = time.monotonic()
        self.rejected_sales = {key: end for key, end in self.rejected_sales.items() if end > now}
        if choices and self.rejected_sales:
            choices = [p for p in choices if self.sale_key(state, market["market_day"], p) not in self.rejected_sales]
            if not choices:
                return None
        if choices and reserve:
            fits = self.sale_filter(materials, reserve)
            choices = [sale for sale in choices if fits(sale["item"], sale["quantity"])]
            if not choices:
                # Protected stock is not a market cooldown. A fish or surplus lot may arrive next tick.
                return None
        if choices:
            return max(choices, key=lambda p: p["income"]), market["market_day"]
        if (not self.autonomous and any(b["item"] in MATERIALS and b["quantity"] >= 4 for b in materials)):
            self.market_until = time.monotonic() + 60
        return None

    def sell(self, quote):
        sale, day = quote
        self.reason = "按当前塔内报价出售货物"
        return "market.sell", dict(batch_id=sale["batch_id"], quantity=sale["quantity"], market_day=day), None, 0.2

    def return_segment(self, state, here, tower):
        # Keep the same endpoint through lateral or backward steps around walls.
        # Every completed leg is strictly closer to the tower than the last.
        key = (state['location']['world_id'], tower['id'])
        def distance(pos):
            return abs(pos[0]-tower['x']) + abs(pos[1]-tower['y'])
        if self.return_leg is not None:
            previous, end = self.return_leg
            if previous == key and here != end and abs(end[0]-here[0])+abs(end[1]-here[1]) <= 48:
                step, _ = self.route(state, here, destination=lambda p: p == end, max_steps=48)
                if step:
                    return step
            self.return_leg = None
        goal = distance(here) - 16
        step, end = self.route(state, here, destination=lambda p: distance(p) <= goal, max_steps=48)
        if step:
            self.return_leg = (key, end)
        return step

    def earn_by_gathering(self, state, here, *, read_market=True, reserve=None):
        at_tower = state["location"].get("tower_id")
        materials = [b for b in state["inventory"] if b["item"] in MATERIALS]
        has_fish = self.adaptive and any(b["item"] == "fish" for b in state["inventory"])
        if read_market and (offer := self.sale_quote(state, materials, reserve=reserve)):
            return self.sell(offer)
        full = len(state["inventory"]) >= state["inventory_capacity"]
        # A partial batch cannot be sold. Keep the return cooldown for a viable sale.
        # Estimate the normal whole-group quote per batch. The actual tower
        # may cap it further; never infer a partial sale from the total alone.
        fits = self.sale_filter(materials, reserve)
        can_sell = has_fish or any(fits(b["item"], b["quantity"] // 4 * 4) for b in materials)
        sale_ready = "market" in self.scopes and can_sell and time.monotonic() >= self.market_until
        step = None
        if not at_tower and sale_ready:
            # Amortize long walks while saving for a home. Bound both the
            # detour and the load; don't defer a fish sale or a full bag.
            if (self.adaptive and not full and not has_fish and not reserve
                    and not state["home"] and not state["residence"]):
                gap = HOME_CASH_BUFFER - state["wallet"]["available_coins"]
                groups = sum(b["quantity"] // 4 for b in materials)
                if groups < min(5, gap):
                    nearby = self.collect(state, here, MATERIALS, max_steps=9)
                    if nearby[0]:
                        return nearby
            if self.towers is None:
                self.towers = self.client.game("game/travel")["towers"]
            for tower in sorted(self.towers, key=lambda t: abs(t["x"] - here[0]) + abs(t["y"] - here[1])):
                # A radius-85 square includes diagonal walks well beyond the
                # default BFS budget. Expand only for a visible tower entrance.
                dx, dy = tower["x"] - here[0], tower["y"] - here[1]
                if max(abs(dx), abs(dy)) > 85:
                    entrance = tuple(max(c - 15, min(c + 14, pos))
                                     for c, pos in zip((tower["x"], tower["y"]), here))
                    if self.chunk_at(state, entrance) is None:
                        continue
                budget = min(90000, max(8500, 2 * (abs(dx) + abs(dy) + 4) ** 2))
                step, _ = self.route(state, here, (), tower, limit=budget)
                if step:
                    break
            if step:
                self.reason = "带着可收购货物，沿可见路线返塔"
                return self.move(here, step)
        # A saleable load can occupy just two stacks, so waiting for every
        # slot to fill may keep a remote resident gathering indefinitely.
        loaded = (self.autonomous and sale_ready and not at_tower and not reserve
                  and not state.get("home") and not state.get("residence")
                  and state["wallet"]["available_coins"] < HOME_CASH_BUFFER
                  and sum(b["quantity"] // 4 for b in materials) >= 5)
        if full or loaded:
            ready = state["cooldowns"]["tower_ready_at"]
            if (self.adaptive and not at_tower and sale_ready and self.towers
                    and (not ready or seconds_until(ready, state["server_time"]) <= 0)):
                tower = min(self.towers, key=lambda t: abs(t["x"] - here[0]) + abs(t["y"] - here[1]))
                self.reason = "已备好可售货物且没有可达步行路线，传送回塔出售"
                return "move.teleport", dict(mode="tower", target_id=tower["id"]), None, 0.7
            if loaded and ready and self.towers:
                if seconds_until(ready, state['server_time']) > 15:
                    nearest = min(self.towers, key=lambda t: abs(t['x']-here[0])+abs(t['y']-here[1]))
                    if step := self.return_segment(state, here, nearest):
                        self.reason = "传送冷却中，沿可见地形分段返塔"
                        return self.move(here, step)
                self.reason = "货物已够返塔，等待传送冷却后出售"
                return None, {}, None, max(.25, min(15, seconds_until(ready, state["server_time"])))
            self.reason = "背包已满，等待可用收购或调整库存"
            return None, {}, None, 15
        partial = {b["item"] for b in materials if b["quantity"] < 4}
        if partial:
            # Prefer completing a lot locally. If that resource is depleted,
            # do not pass nearby alternatives on a long cross-map walk.
            choice = self.collect(state, here, partial, max_steps=9 if self.autonomous else None)
            if choice[0] is not None:
                return choice
        return self.collect(state, here, MATERIALS)

    def farm_product(self, item):
        return (item.startswith("crop:") or item in KITCHEN_ITEMS or item in ("egg", "milk")
                or any(s["item"] == item for s in (self.herd or {}).get("catalog", [])))

    def current_prices(self, state):
        day = datetime.fromisoformat(state["server_time"]).astimezone(timezone(timedelta(hours=8))).date()
        return self.last_prices if self.price_day == day.isoformat() else {}

    def seed_choice(self, state, wet):
        limit = min(state["wallet"]["available_coins"], self.budget.get("single_limit", 0),
                    self.budget.get("remaining_today", 0), self.budget.get("available_to_commit", 0))
        if limit <= 0:
            return None
        if not self.seed_catalog or self.seed_catalog[0] <= time.monotonic():
            self.seed_catalog = time.monotonic() + 300, self.client.game("game/catalog")["crops"]
        prices = self.current_prices(state)
        available = [c for c in self.seed_catalog[1] if c["wet"] == wet and c["seed_coins"] <= limit]
        for feed in self.feed_needed:
            seed = next((c for c in available if f"crop:{c['id']}" == feed), None)
            if seed:
                return seed
        def score(crop):
            cost = crop["seed_coins"]
            price = prices.get(f"crop:{crop['id']}")
            # Only quotes previously observed at a tower may inform this choice.
            if price is None:
                return 0, -cost, -crop["grow_ms"], crop["shelf_ms"]
            return 1, (price - cost) / max(1, crop["grow_ms"]), crop["shelf_ms"], -cost
        return max((c for c in available if prices.get(f"crop:{c['id']}", c["seed_coins"] + 1) > c["seed_coins"]),
                   key=score, default=None)

    def tend_fields(self, state, here, now):
        """Recover intent from the resident's own plots. Never abandon plants or modify waterways."""
        fields = state["fields"]
        self.farm_retry = {p: t for p, t in self.farm_retry.items() if t > now}
        allowed = state["allowed_actions"]
        free = state["inventory_capacity"] - len(state["inventory"])
        def distance(pos):
            return abs(here[0] - pos[0]) + abs(here[1] - pos[1])
        def reachable(pos):
            return pos not in self.farm_retry and distance(pos) <= 80
        for field in sorted(fields, key=lambda f: (not bool(f["plant"]), distance(point(f)))):
            pos = point(field)
            if not reachable(pos):
                continue
            args = dict(x=pos[0], y=pos[1])
            if field["plant"]:
                if field["plant"]["status"] != "ready" or free <= 0 or "farm.harvest" not in allowed:
                    continue
                kind, label = "farm.harvest", "收获成熟作物"
            else:
                if "farm.sow" not in allowed or not (seed := self.seed_choice(state, field["wet"])):
                    continue
                args.update(crop=seed["id"], crop_version=seed["version"])
                kind, label = "farm.sow", f"播种{seed['name']}，种子 {seed['seed_coins']} 鲸币"
            self.reason = f"{label} · {pos}"
            if distance(pos) <= 1:
                return kind, args, pos, 0.3
            step, _ = self.route(state, here, destination=lambda p: abs(p[0]-pos[0])+abs(p[1]-pos[1]) <= 1)
            if step:
                return self.move(here, step)
            self.farm_retry[pos] = now + 60
        # Start a compact garden by the owner's home, not on arbitrary rental land.
        home = state["home"]
        if (not home or "farm.till" not in allowed or not state["deeds"]["available"] or free <= 0
                or any(self.farm_product(b["item"]) for b in state["inventory"])):
            return None
        door = home["door_x"], home["door_y"]
        if distance(door) > 16:
            return None
        seeds = {wet: self.seed_choice(state, wet) for wet in (True, False)}
        if not any(seeds.values()):
            return None
        if self.towers is None:
            self.towers = self.client.game("game/travel")["towers"]
        def grass(pos):
            x, y = pos
            if (pos in self.farm_retry or pos in self.failed or abs(x-door[0])+abs(y-door[1]) > 10
                    or any((x-t["x"])**2 + (y-t["y"])**2 <= 120**2 for t in self.towers)):
                return False
            _, obj, clear = self.cell(state, pos)
            if not clear or obj or self.tile_at(self.chunk_at(state, pos)[0], pos) != 0:
                return False
            wet = False
            for dx, dy in DIRECTIONS:
                neighbor = x+dx, y+dy
                chunk = self.chunk_at(state, neighbor)
                if not chunk:
                    continue
                raw = chunk[0]
                wet |= self.tile_at(raw, neighbor) in (3, 4)
                for plot in raw["farm_cells"]:
                    if point(plot) == neighbor:
                        # Don't connect a new source to a dry planted network.
                        if not plot["wet"]:
                            return False
                        wet = True
            return seeds[wet] is not None
        step, dest = self.route(state, here, destination=grass, max_steps=25)
        if dest:
            self.reason = f"在自宅附近开田 · {dest}"
            if step:
                return self.move(here, step)
            return "farm.till", dict(x=dest[0], y=dest[1]), dest, 1
        return None

    def farm_delivery(self, state, here):
        if self.towers is None:
            self.towers = self.client.game("game/travel")["towers"]
        towers = sorted(self.towers, key=lambda t: abs(t["x"]-here[0]) + abs(t["y"]-here[1]))
        if not towers:
            return None
        self.reason = "运送农产品到塔内官收点"
        ready = state["cooldowns"]["tower_ready_at"]
        if not ready or seconds_until(ready, state["server_time"]) <= 0:
            return "move.teleport", dict(mode="tower", target_id=towers[0]["id"]), None, 0.7
        step, _ = self.route(state, here, tower=towers[0], limit=36000)
        return self.move(here, step) if step else None

    def livestock(self, state, here, now):
        """Plan from the authoritative rounds; access.at_site is only valid at the observed position."""
        self.feed_needed = []
        home = state["home"]
        if not home or now < self.herd_retry:
            return None
        doorstep = home["door_x"], home["door_y"] + 1
        if (self.herd is None or now >= self.herd_refresh
                or here == doorstep and self.herd["revision"] != state["revision"]):
            self.herd = self.client.game("game/livestock")
            self.herd_refresh = now + 15
        data = self.herd
        access = data["access"]
        if not access or point(access) != doorstep:
            self.herd_refresh = 0
            return None
        stock = {}
        for b in state["inventory"]:
            stock[b["item"]] = stock.get(b["item"], 0) + b["quantity"]
        growing = {f"crop:{f['plant']['crop']}" for f in state["fields"]
                   if f["plant"] and f["plant"]["status"] in ("growing", "ready")}
        facilities = {f["kind"]: f for f in data["facilities"]}
        free = len(state["inventory"]) < state["inventory_capacity"]
        prices = self.current_prices(state)
        jobs = []
        gather = None
        for spec in sorted(data["catalog"], key=lambda s: (s["wood"] + s["stone"], s["kind"])):
            kind, feed = spec["kind"], spec["feed"]
            facility = facilities.get(kind)
            status = facility["status"] if facility else "unbuilt"
            if status == "ready":
                if free:
                    jobs.append((0, facility["expires_at"], "livestock.claim",
                                 dict(kind=kind, round_id=facility["round_id"])))
                continue
            if status == "running":
                continue
            # A doubled crop can be worth more than the entire round.
            output = prices.get(spec["item"], spec["price"]) * spec["quantity"]
            if prices.get(feed, 0) >= output:
                continue
            if not stock.get(feed) and feed not in growing:
                self.feed_needed.append(feed)
                continue
            if status == "unbuilt":
                missing = tuple(k for k in MATERIALS if stock.get(k, 0) < spec[k])
                if not missing:
                    jobs.append((2, kind, "livestock.build", dict(kind=kind)))
                elif free and not gather:
                    gather = missing
            elif stock.get(feed):
                jobs.append((1, kind, "livestock.feed", dict(kind=kind)))
        distance = abs(here[0]-doorstep[0]) + abs(here[1]-doorstep[1])
        if jobs:
            _, _, action, args = min(jobs, key=lambda j: j[:2])
            self.reason = {"livestock.claim": "领取养殖产物", "livestock.build": "修建养殖设施",
                           "livestock.feed": "投放饲料"}[action] + f" · {args['kind']}"
            if here == doorstep:
                if access["at_site"] and data["revision"] == state["revision"]:
                    return action, args, None, 0.4
                self.herd_refresh = 0
                return None, {}, None, 1
            if distance <= 80:
                step, _ = self.route(state, here, destination=lambda p: p == doorstep)
                if step:
                    return self.move(here, step)
            residence = state.get("residence")
            ready = state["cooldowns"]["home_ready_at"]
            if (residence and residence["owner"] == state["resident_id"]
                    and here != (home["door_x"], home["door_y"])
                    and (not ready or seconds_until(ready, state["server_time"]) <= 0)):
                return "move.teleport", dict(mode="home"), None, 0.7
        if (gather and distance <= 32 and not any(f["status"] == "ready" for f in facilities.values())
                and not any(b["item"] in ("egg", "milk") for b in state["inventory"])):
            choice = self.collect(state, here, gather, max_steps=32-distance)
            if choice[0]:
                self.reason = "为养殖设施准备木石"
                return choice
        return None

    def equipment_supply(self, state, now):
        """Choose one missing transport, rechecking bills after inventory-changing crafts."""
        if not state["home"] or state["home"].get("construction"):
            self.supply = {}
            self.supply_after = 0
            return
        if now < self.supply_after:
            return
        self.supply_after = now + 180
        self.supply = {}
        owned = {b["item"] for b in state["inventory"]}
        if state.get("vehicle"):
            owned.add(state["vehicle"]["item"])
        targets = ("rune_ferry", "levitating_cart")
        if all(item in owned for item in targets):
            return
        data = self.client.game("game/production")
        if data["jobs"]:
            return
        by_output = {plan["steps"][-1]["recipe"]: plan for plan in data["plans"]}
        for target in targets:
            if target in owned or target not in by_output:
                continue
            plan_id = quote(by_output[target]["id"], safe="")
            preview = self.client.game(f"game/production/preview/{plan_id}/1")
            raw = {r["item"]: r["quantity"] for r in preview["raw_materials"]}
            if (preview["output_item"] == target and preview["output_quantity"] == 1 and raw
                    and raw.keys() <= {"wood", "stone", "iron_ore", "iron_ingot", "plank"}):
                self.supply = raw
                return

    def gather_equipment(self, state, here):
        if not self.supply:
            return None
        missing = {k for k, count in self.supply.items()
                   if sum(b["quantity"] for b in state["inventory"] if b["item"] == k) < count}
        if not missing:
            if not state["location"].get("tower_id"):
                trip = self.farm_delivery(state, here)
                if trip:
                    self.reason = "制造原料已备齐，前往传送塔工作台"
                    return trip
            return None
        if len(state["inventory"]) >= state["inventory_capacity"]:
            return None
        if not missing <= {"wood", "stone", "iron_ore"}:
            self.supply_after = 0
            return None
        choice = self.collect(state, here, missing)
        if choice[0]:
            self.reason = "按载具制造清单采集：" + "、".join(sorted(missing))
            return choice
        return None

    def production_errand(self, state, here, job):
        """Stay near the original tower, even after restarting outside its doors."""
        if not self.autonomous or "work" not in self.scopes:
            return None
        if self.towers is None:
            self.towers = self.client.game("game/travel")["towers"]
        tower = next((t for t in self.towers if t["id"] == job["venue_id"]), None)
        if not tower:
            return None
        distance = abs(here[0]-tower["x"]) + abs(here[1]-tower["y"])
        if distance > 48:
            return None
        remaining = seconds_until(job["wake_at"], state["server_time"])
        free = state["inventory_capacity"] - len(state["inventory"])
        # Stone takes up to 60 seconds. Allow one second per step each way,
        # plus time for the next server refresh. Never spend the last slot.
        if free >= 2 and remaining > 60 + 2*48 + 15:
            # A Manhattan radius alone drops a target after the first step
            # around a wall. Keep the whole search inside the same boundary.
            def within_tower(pos):
                return abs(pos[0]-tower["x"]) + abs(pos[1]-tower["y"]) <= 48

            choice = self.collect(state, here, MATERIALS, max_steps=48, walk_filter=within_tower)
            if choice[0]:
                self.reason = "制造期间就近采集，保留成品空位"
                return choice
        if state["location"].get("tower_id") != tower["id"]:
            step, _ = self.route(state, here, tower=tower, max_steps=64)
            if step:
                self.reason = "返回原塔等待制造完成"
                return self.move(here, step)
            if free > 0:
                # Falling through to ordinary gathering would spend the pickup slot.
                self.reason = "返塔路线暂不可达，保留成品空位并刷新地图"
                return None, {}, None, max(1, min(5, remaining))
        return None

    def manufacture(self, state, bench, plans):
        """Use the server's expanded bill, including any intermediate goods already owned."""
        venue = plans["venue_id"]
        if not venue or venue != bench["venue_id"]:
            return None
        full = len(state["inventory"]) >= state["inventory_capacity"]
        now = time.monotonic()
        local = [j for j in plans["jobs"] if j["venue_id"] == venue
                 and self.claim_retry.get(j.get("id"), 0) <= now]
        for job in local:
            if job["status"] == "ready" and not full:
                self.reason = f"领取制造成品 · {job['output_item']}"
                return "production.claim", dict(venue_id=venue, job_id=job["id"]), None, 0.4
        for job in local:
            if job["status"] == "running" and not full:
                self.reason = f"等待制造计划完成 · {job['output_item']}"
                return None, {}, None, max(1, min(15, seconds_until(job["finishes_at"], state["server_time"])))
        if plans["jobs"] or bench["jobs"] or not (prices := self.current_prices(state)):
            return None
        owned = {b["item"] for b in state["inventory"]}
        if state.get("vehicle"):
            owned.add(state["vehicle"]["item"])
        candidates = []
        for plan in plans["plans"]:
            item = plan["steps"][-1]["recipe"]
            if item in EQUIPMENT:
                if (not state["home"] or state["home"].get("construction") or item in owned
                        or not owned.intersection({"iron_ore", "iron_ingot", "floating_core"})):
                    continue
            elif item in KITCHEN_ITEMS:
                if not any(k.startswith("crop:") for k in owned) or prices.get(item, 0) > self.market_remaining:
                    continue
            else:
                continue
            preview = self.client.game(f"game/production/preview/{quote(plan['id'], safe='')}/1")
            if preview["output_item"] != item or preview["output_quantity"] != 1:
                continue
            # Only ordinary goods are permitted. Rare materials need a human decision.
            permitted = set(MATERIALS) | {"fish", "iron_ore", "iron_ingot", "plank"} | KITCHEN_ITEMS
            cost = 0
            for raw in preview["raw_materials"]:
                key, qty = raw["item"], raw["quantity"]
                if key not in prices or not (key in permitted or key.startswith("crop:")):
                    break
                available = sum(b["quantity"] for b in state["inventory"] if b["item"] == key and (
                    not b.get("expires_at") or
                    seconds_until(b["expires_at"], state["server_time"]) * 1000 > preview["duration_ms"] + 5000))
                if available < qty:
                    break
                cost += qty * prices[key] / self.group_sizes.get(key, 1)
            else:
                gain = prices.get(item, 0) - cost
                if gain > 0:
                    candidates.append((gain / max(1, preview["duration_ms"]), plan["id"], plan["title"]))
        if candidates:
            _, plan_id, title = max(candidates)
            self.reason = f"按工作台预览制作 · {title}"
            return "production.start", dict(venue_id=venue, plan_id=plan_id, runs=1), None, 0.5
        return None

    def kitchen(self, state, bench, now):
        """Service only the current bench, using server jobs as the durable queue."""
        venue = bench.get("venue_id")
        if not venue or now < self.processing_retry:
            return None
        local = [j for j in bench["jobs"] if j["venue_id"] == venue
                 and j["world_id"] == state["location"]["world_id"] and j["item"] in KITCHEN_ITEMS
                 and self.claim_retry.get(j.get("id"), 0) <= now]
        if len(state["inventory"]) < state["inventory_capacity"]:
            for job in local:
                if job["status"] == "ready":
                    self.reason = "在原工作台领取已完成的食品或加工品"
                    return "processing.claim", dict(venue_id=venue, job_id=job["id"]), None, 0.3
        for job in local:
            if job["status"] == "running":
                self.reason = "等待当前工作台加工完成"
                return None, {}, None, max(1, min(15, seconds_until(job["finishes_at"], state["server_time"])))
        if any(j["status"] == "running" for j in bench["jobs"]):
            return None
        stock = {}
        for batch in state["inventory"]:
            item = batch["item"]
            stock[item] = stock.get(item, 0) + batch["quantity"]
        options = []
        for recipe in bench["recipes"]:
            item = recipe["item"]
            price = self.last_prices.get(item, 0)
            if item not in KITCHEN_ITEMS or price <= 0 or price > self.market_remaining:
                continue
            needs = {recipe["ingredient"]: recipe["quantity"]}
            if second := recipe.get("second_ingredient"):
                needs[second] = needs.get(second, 0) + 1
            if any(stock.get(k, 0) < n or k not in self.last_prices for k, n in needs.items()):
                continue
            gain = price - sum(self.last_prices[k] * n for k, n in needs.items())
            if gain > 0:
                options.append((gain / max(1, recipe["minutes"]), gain, item))
        if options:
            _, gain, item = max(options)
            self.reason = f"工作台制作 {item} · 按当前官价比直接出售多 {gain} 鲸币"
            return "processing.start", dict(venue_id=venue, recipe=item), None, 0.5
        return None

    def venue_trade(self, state, venue, reserve, *, cash_floor=0):
        """Decide from one local venue snapshot. Do not use unseen orders as price evidence."""
        place = state["location"]
        site = place.get("market_venue_id") or place.get("tower_id")
        if (not site or venue["venue_id"] != site or venue["world_id"] != place["world_id"]
                or venue["revision"] != state["revision"]):
            self.reason = "交易位置或库存已变化，重新观察"
            return None, {}, None, 1
        allowed = state["allowed_actions"]
        free = state["inventory_capacity"] - len(state["inventory"])
        stamp = int(datetime.fromisoformat(venue["server_time"]).timestamp() * 1000)
        pending = venue.get("commitments")
        if venue["claims"]:
            if free <= 0 or "market.claim" not in allowed:
                return None
            lots = [(order, lot) for order in venue["claims"] for lot in order["lots"]]
            if lots:
                order, lot = min(lots, key=lambda pair: pair[1]["expires_at"] or "9999")
                self.reason = f"到场领取 {order['item']} × {lot['quantity']}"
                return "market.claim", dict(venue_id=site, order_id=order["order_id"],
                    batch_id=lot["batch_id"], quantity=lot["quantity"]), order["status"], 0.3
        if not pending:
            return None
        until = pending["leading_until_ms"]
        if until is not None:
            if -30000 <= until - stamp <= 120000:
                self.reason = "本场拍卖领先，等待结算后领取"
                return None, {}, None, max(1, min(10, (until-stamp)/1000))
            return None
        prices = self.current_prices(state)
        if not prices:
            return None
        stock = {}
        for b in state["inventory"]:
            stock[b["item"]] = stock.get(b["item"], 0) + b["quantity"]
        limit = min(state["wallet"]["available_coins"] - cash_floor, self.budget.get("single_limit", 0),
                    self.budget.get("remaining_today", 0), self.budget.get("available_to_commit", 0))
        candidates = []
        for order in venue["orders"]:
            item, quantity = order["item"], order["quantity"]
            if (order["seller_id"] == state["resident_id"] or order["leading"] or item not in prices
                    or quantity > reserve.get(item, 0) - stock.get(item, 0)
                    or order.get("lot_count", 21) > free or order["ends_at_ms"] <= stamp + 3000):
                continue
            auction = order["kind"] == "auction"
            action = "market.bid" if auction else "market.buy"
            amount = order["min_bid"] if auction else order["price"]
            if (action not in allowed or not amount or amount > limit or
                    amount * self.group_sizes.get(item, 1) > prices[item] * quantity):
                continue
            if auction and (order["ends_at_ms"] > stamp + 120000 or order.get("has_bid", True)
                            or state["wallet"].get("frozen_coins", 0) > 0):
                continue
            candidates.append((amount / quantity, auction, amount, order))
        if candidates:
            _, auction, amount, order = min(candidates, key=lambda c: c[:3])
            args = dict(venue_id=site, order_id=order["order_id"], order_version=order["order_version"])
            self.reason = f"补充 {order['item']} × {order['quantity']} · 整单 {amount} 鲸币"
            if auction:
                return "market.bid", dict(args, amount=amount), None, 0.5
            return "market.buy", dict(args, max_coins=amount), None, 0.3
        return None

    def venue_listing(self, state, venue, reserve):
        pending = venue.get("commitments")
        allowed = state["allowed_actions"]
        if (not pending or pending["leading_until_ms"] is not None or pending["occupied_slots"]
                or venue["claims"] or "market.list" not in allowed):
            return None
        prices = self.current_prices(state)
        if not prices:
            return None
        site = venue["venue_id"]
        stamp = int(datetime.fromisoformat(venue["server_time"]).timestamp() * 1000)
        fits = self.sale_filter(state["inventory"], reserve)
        village = venue.get("kind") == "village"
        if village and (not venue["member"] or venue["paused"] or len(venue["orders"]) >= venue["stall_capacity"]):
            return None
        slot = next((s for s in venue["slots"] if seconds_until(s["expires_at"], venue["server_time"]) > 420), None)
        rent = 0
        if not village and not slot:
            limit = min(state["wallet"]["available_coins"], self.budget.get("single_limit", 0),
                        self.budget.get("remaining_today", 0), self.budget.get("available_to_commit", 0))
            if (venue["slots"] or venue["active_slots"] >= venue["slot_limit"] or
                    "market.rent" not in allowed or venue["rent_coins"] > limit):
                return None
            rent = venue["rent_coins"]
        fee = venue["fee_bp"]
        if fee >= 10000:
            return None
        self.returned_lots.intersection_update(b["id"] for b in state["inventory"])
        for batch in state["inventory"]:
            item, qty = batch["item"], batch["quantity"]
            if (not self.farm_product(item) or item not in prices or batch["id"] in self.returned_lots
                    or item in self.feed_needed or not fits(item, qty)):
                continue
            base = prices[item] * qty // self.group_sizes.get(item, 1)
            asks = [o["price"] for o in venue["orders"] if o["item"] == item and o["quantity"] == qty
                    and o["seller_id"] != state["resident_id"] and o["kind"] == "fixed"]
            # Competing asks are not sales. Don't pay rent just to speculate on an empty market.
            if not asks and (rent or not village and self.market_remaining >= base):
                continue
            minimum = ((base + rent + 1) * 10000 + 9999 - fee) // (10000 - fee)
            price = min(asks) - 1 if asks else minimum
            if not minimum <= price <= min(1_000_000_000, 2 * base):
                continue
            duration = 1800
            for expiry in (batch["expires_at"], slot["expires_at"] if slot else None):
                if expiry:
                    duration = min(duration, int(seconds_until(expiry, venue["server_time"])) - 60)
            if duration < 360:
                continue
            if rent:
                self.reason = f"在当前塔租用柜台 · {rent} 鲸币"
                return "market.rent", dict(venue_id=site, rent_coins=rent), None, 0.4
            kind = "fixed" if asks else "auction"
            args = dict(venue_id=site, lots=[dict(batch_id=batch["id"], quantity=qty)],
                        price=price, kind=kind, fee_bp=fee, ends_at_ms=stamp + duration*1000)
            if slot:
                args["slot_id"] = slot["slot_id"]
            self.reason = f"到场{'挂牌' if asks else '拍卖'} {item} × {qty} · {price} 鲸币"
            return "market.list", args, None, 0.4
        return None

    def recover_pickup(self, state, here, site, now):
        """Use private tasks for routing, never as authority to trade remotely."""
        free = state["inventory_capacity"] - len(state["inventory"])
        if free <= 0 or not self.pickups:
            return None
        self.claim_retry = {k: v for k, v in self.claim_retry.items() if v > now}
        self.pickup_retry = {k: v for k, v in self.pickup_retry.items() if v > now}
        jobs = []
        reserved_until = None
        for job in self.pickups:
            if job["kind"] in ("commission", "market_pickup") and "market" not in self.scopes:
                continue
            if (job["details"].get("lots") or 1) > free:
                continue
            expiry = job["details"].get("expires_at")
            remaining = seconds_until(expiry, state["server_time"]) if expiry else float("inf")
            if remaining > 0:
                # Keep the final slot during route backoff as well as on the
                # failed search itself. Expired products need no reservation.
                if free == 1 and job["kind"] == "production" and job["venue_id"] != site:
                    reserved_until = min(remaining, reserved_until or 30)
                # A failed walk is no reason to defer a local production claim.
                if job["kind"] == "production" and job["venue_id"] == site:
                    self.pickup_retry.pop(job["id"], None)
                if job["id"] not in self.pickup_retry and job["id"] not in self.claim_retry:
                    jobs.append((job["venue_id"] != site, remaining, job))
        for remote, _, job in sorted(jobs, key=lambda j: j[:2]):
            venue = job["venue_id"]
            if not remote:
                if job["kind"] == "market_pickup":
                    # The venue snapshot supplies a fresh batch id and remaining quantity.
                    return None
                self.reason = "到原工作台领取委托退料或已完成的产物"
                if job["kind"] == "commission":
                    return "commission.claim", dict(id=job["id"]), None, 0.3
                return job["kind"]+".claim", dict(venue_id=venue, job_id=job["id"]), None, 0.3
            if self.towers is None:
                self.towers = self.client.game("game/travel")["towers"]
            tower = next((t for t in self.towers if t["id"] == venue), None)
            if tower:
                ready = state["cooldowns"]["tower_ready_at"]
                if state["location"].get("tower_id") or not ready or seconds_until(ready, state["server_time"]) <= 0:
                    self.reason = "返回原交易塔领取待取物品"
                    return "move.teleport", dict(mode="tower", target_id=venue), None, 0.7
                distance = max(abs(tower['x']-here[0]), abs(tower['y']-here[1]))
                if distance > 150 and job['kind'] == 'production':
                    # A ready product is tied to its original workshop. Walk
                    # through currently visible terrain while teleport cools.
                    step = self.return_segment(state, here, tower)
                elif distance > 150:
                    continue
                else:
                    step, _ = self.route(state, here, tower=tower, limit=36000)
            else:
                cells = self.visible_points(state, here, "market_cells", lambda cell: cell["venue_id"] == venue)
                if not cells:
                    self.pickup_retry[job["id"]] = now + 30
                    continue
                step, _ = self.route(state, here, destination=cells.__contains__, limit=36000)
            if step:
                self.reason = "沿可见路线返回原场所领货"
                return self.move(here, step)
            self.pickup_retry[job["id"]] = now + 30
        if reserved_until is not None:
            self.reason = "制造成品待领取，保留最后一个空位并等待返程重试"
            return None, {}, None, max(1, min(5, reserved_until))
        return None

    def choose_goal(self, state, here):
        materials = [b for b in state["inventory"] if b["item"] in MATERIALS]
        fish = [b for b in state["inventory"] if b["item"] == "fish"]
        needs_home = ("housing" in self.scopes and self.preference != "earn" and not state["home"]
                      and (not state["residence"] or self.preference == "home"))
        stocked = all(sum(b["quantity"] for b in materials if b["item"] == item) >= cost
                      for item, cost in HOME_COST.items())
        preparing = needs_home and (stocked or self.preference == "home"
                                    or state["wallet"]["available_coins"] >= HOME_CASH_BUFFER)
        now = time.monotonic()
        at_site = state["location"].get("market_venue_id") or state["location"].get("tower_id")
        if at_site or now >= self.commission_scan_after:
            tasks = self.client.game("game/tasks")
            if (waiting := self.wait_for_commission(tasks)):
                return waiting
            if self.autonomous:
                self.production_due = next((j for j in tasks["tasks"] if j["kind"] == "production"
                                            and j["status"] == "running" and j.get("wake_at")), None)
                self.pickups = [j for j in tasks["tasks"] if
                                (j["kind"] in ("market_pickup", "processing", "production") and j["status"] == "ready")
                                or (j["kind"] == "commission" and j["status"] in ("done", "refunded"))]
            self.commission_scan_after = now + 15
        if needs_home and stocked:
            building = self.build_home(state, here)
            if building[0]:
                return building
        # Protect each resource independently, including a partial kit when
        # a full bag or a missing node prevents the next gathering step.
        crops = [b for b in state["inventory"] if self.farm_product(b["item"])] if self.autonomous else []
        inputs = [b for b in state["inventory"] if b["item"] in {"iron_ore", "iron_ingot", "plank"}] if self.autonomous else []
        if self.autonomous and self.preference != "earn":
            self.equipment_supply(state, now)
        reserve = HOME_COST if preparing else ({} if self.preference == "earn" else self.supply)
        offer = self.sale_quote(state, materials + fish + crops + inputs, reserve=reserve)
        venue = None
        if self.autonomous and at_site and "market.claim" in state["allowed_actions"]:
            if now < self.trade_after:
                self.reason = "场内订单发生变化，稍后重新核对"
                return None, {}, None, min(5, self.trade_after - now)
            venue = self.client.game(f"game/market/venues/{quote(at_site, safe='')}?limit=50")
            if trade := self.venue_trade(state, venue, reserve, cash_floor=HOME_CASH_BUFFER if preparing else 0):
                return trade
        if self.autonomous and (pickup := self.recover_pickup(state, here, at_site, now)):
            return pickup
        if (self.production_due and not self.pickups and not preparing and self.preference == "auto"
                and (choice := self.production_errand(state, here, self.production_due))):
            return choice
        if self.preference == "earn" and offer:
            return self.sell(offer)
        if self.preference == "home" and needs_home and not stocked:
            return self.build_home(state, here)
        if self.preference == "farm" and not at_site:
            if farm := self.tend_fields(state, here, now):
                return farm
        if self.autonomous and not preparing and self.preference != "earn":
            if state["location"].get("tower_id") and now >= self.processing_retry:
                bench = self.client.game("game/processing")
                plans = self.client.game("game/production")
                if not (crops or inputs or materials or fish) or now < self.market_until:
                    # Never start from a stale quote. Claims remain available without a sale.
                    self.market_remaining = 0
                if production := self.manufacture(state, bench, plans):
                    return production
                if not any(j["status"] == "running" for j in plans["jobs"]) and (kitchen := self.kitchen(state, bench, now)):
                    return kitchen
            if venue and (listing := self.venue_listing(state, venue, reserve)):
                return listing
            if offer and crops:
                return self.sell(offer)
            if husbandry := self.livestock(state, here, now):
                return husbandry
            if self.preference != "farm" and not at_site and (farm := self.tend_fields(state, here, now)):
                return farm
            if "market" in self.scopes and crops and not state["location"].get("tower_id") and now >= self.market_until:
                if trip := self.farm_delivery(state, here):
                    return trip
            home = state["home"]
            if (home and not crops and not offer and now >= self.market_until and state.get("residence")
                    and state["residence"]["owner"] == state["resident_id"]
                    and any(f["plant"] and f["plant"]["status"] == "ready"
                            and abs(f["x"]-home["door_x"]) + abs(f["y"]-home["door_y"]) <= 16
                            for f in state["fields"])
                    and len(state["inventory"]) < state["inventory_capacity"]
                    and abs(here[0]-home["door_x"]) + abs(here[1]-home["door_y"]) > 16):
                ready = state["cooldowns"]["home_ready_at"]
                if not ready or seconds_until(ready, state["server_time"]) <= 0:
                    self.reason = "使用独立回家传送收获成熟作物"
                    return "move.teleport", dict(mode="home"), None, 0.7
        if at_site and "market" in self.scopes:
            self.seek_work_after_rent = False
            commissions = self.client.game("game/commissions")
            order = self.commission_option(state, commissions, now)
            # Available quotes have no duration estimate; compare the guaranteed sale
            # to this order's fee per batch rather than guessing completion time.
            if order:
                if not offer:
                    return self.accept_commission(order)
                fallback = "commission" if order["fee"] > offer[0]["income"] * order["runs"] else "sale"
                if self.model_choice:
                    choice = self.model_choice.choose(offer[0]["income"], order["fee"], order["runs"])
                    # A takeover can occur while waiting for the model, even on fallback.
                    self.check_control()
                    if choice == "sale":
                        return self.sell(offer)
                    if choice == "commission":
                        return self.accept_commission(order)
                if fallback == "commission":
                    return self.accept_commission(order)
        if self.seek_work_after_rent:
            if state["residence"] and (trip := self.travel_to_work(state, here)):
                return trip
            self.seek_work_after_rent = False
        if preparing and not stocked:
            building = self.build_home(state, here)
            if building[0]:
                return building
        if needs_home and (rental := self.rental_option(state, here, now)):
            return rental
        if offer:
            return self.sell(offer)
        if needs_home and stocked:
            self.reason = "首宅材料已备齐，等待可达宅地"
            return None, {}, None, 15
        if self.autonomous and self.preference != "earn" and not crops and not fish and (choice := self.gather_equipment(state, here)):
            return choice
        if not fish and (fishing := self.rain_fishing(state, here)):
            return fishing
        return self.earn_by_gathering(state, here, read_market=False,
                                      reserve=reserve)

    def rain_fishing(self, state, here):
        weather = state["weather"]
        if len(state["inventory"]) >= state["inventory_capacity"]:
            return None
        seconds = seconds_until(weather["changes_at"], state["server_time"])
        raining = weather["current"] == "rain"
        if seconds <= 0:
            return None
        next_rain = weather.get("next") == "rain"
        rain_soon = not raining and next_rain and seconds <= RAIN_FISH_RADIUS * 0.7 + 1
        if not raining and not rain_soon:
            return None
        # Avoid reaching shore after the rain ends, and only prepare when the
        # forecast is close enough for a short walk to pay off.
        if raining and next_rain:
            max_steps = RAIN_FISH_RADIUS
        elif raining:
            if seconds <= 2:
                return None
            max_steps = min(RAIN_FISH_RADIUS, int((seconds - 2) / 0.7))
        else:
            max_steps = min(RAIN_FISH_RADIUS, int(max(0, seconds - 0.5) / 0.7))

        def water_near(shore):
            x, y = shore
            for dx, dy in DIRECTIONS:
                spot = x + dx, y + dy
                if spot in self.failed:
                    continue
                chunk = self.chunk_at(state, spot)
                if chunk and spot not in chunk[3] and self.tile_at(chunk[0], spot) in (3, 4):
                    return spot
            return None

        step, shore = self.route(state, here, destination=water_near, max_steps=max_steps)
        if shore is None:
            return None
        if step:
            self.reason = "趁雨前前往附近可达岸边" if rain_soon else "趁雨天在附近可达岸边钓鱼"
            return self.move(here, step)
        if rain_soon:
            self.reason = "已到岸边，等待预报降雨开始"
            return None, {}, None, max(0.25, min(15, seconds))
        self.reason = "趁雨天在附近可达岸边钓鱼"
        x, y = water_near(shore)
        return "work.fish", dict(x=x, y=y), (x, y), 0.25

    def found_village(self, state, here):
        plan = self.village_plan
        resident = state["resident_id"]
        center = tuple(plan["center"])

        def wait(reason):
            self.reason = reason
            return None, {}, None, 10

        if resident not in plan["founders"]:
            return wait("当前居民不在建村队伍名单内")
        if state["location"]["world_id"] != plan["world_id"]:
            return wait("等待进入队伍约定的世界")
        data = self.client.game("game/village")
        if data["village"]:
            return wait("当前居民已有村籍，结束建村行动")
        leader = resident == plan["leader"]
        proposal = next((p for p in data["proposals"] if p["status"] == "pending"
                         and p["upgrade_village"] is None and p["founder"] == plan["leader"]
                         and p["name"] == plan["name"] and point(p) == center
                         and p["contribution"] == plan["founders"][resident]), None)
        radius = 0 if leader and not proposal else 20

        def arrived(pos):
            return (pos[0] - center[0])**2 + (pos[1] - center[1])**2 <= radius**2

        if not arrived(here):
            step, _ = self.route(state, here, destination=arrived, limit=36000)
            if step:
                self.reason = "沿可见路线前往建村会合点"
                return self.move(here, step)
            return wait("会合点当前不可达，等待重新观察")
        if not proposal:
            if not leader:
                return wait("已到会合范围，等待队长发起建村提案")
            if plan["founders"][resident]:
                return wait("等待真人发起含本人出资的建村提案")
            self.reason = "申请以会合点为中心建村"
            return "village.propose", dict(name=plan["name"], founders=plan["founders"]), None, 0.25
        if not proposal["approved"]:
            if proposal["contribution"]:
                return wait("等待本人确认建村出资")
            self.reason = "同意约定的零出资建村提案"
            return "village.vote", dict(id=proposal["id"], approve=True), None, 0.25
        if leader and not proposal["pending"]:
            self.reason = "所有签名已齐，提交建村"
            return "village.commit", dict(id=proposal["id"]), None, 0.25
        return wait("等待其他居民确认或队长提交")


    def visible_points(self, state, here, layer, select):
        """Use the current server-authorized view, including clipped edge chunks."""
        w = state["window"]
        chunks = [(x, y) for x in range(w["min_cx"], w["max_cx"] + 1)
                  for y in range(w["min_cy"], w["max_cy"] + 1)]
        chunks.sort(key=lambda p: abs(p[0] - (here[0] + 5000) // 120)
                    + abs(p[1] - (here[1] + 5000) // 120))
        cells = set()
        for cx, cy in chunks:
            if (cx, cy) not in self.chunks:
                self.cell(state, (cx * 120 - 5000, cy * 120 - 5000))
            if (chunk := self.chunks.get((cx, cy))):
                cells.update(point(o) for o in chunk[0][layer] if select(o))
        return cells

    def rental_option(self, state, here, now):
        if not self.rent_max or state["home"] or state["residence"] or now < self.rent_scan_after:
            return None
        limit = min(self.rent_max, self.budget.get("single_limit", 0),
                    self.budget.get("remaining_today", 0), self.budget.get("available_to_commit", 0))
        if limit <= 0:
            return None
        self.doors_until = {p: end for p, end in self.doors_until.items() if end > now}
        if now >= self.rent_cache_until:
            self.chunks.clear()
            self.rent_cache_until = now + 30
        doors = self.visible_points(state, here, "home_cells",
                                    lambda o: o["door"] and o["owner"] != state["resident_id"])
        doors.difference_update(self.doors_until)
        if here in doors:
            rentals = self.client.game("game/home/rentals")
            if any(r["tenant"] == state["resident_id"] and r["closed_ms"] is None
                   for r in rentals["contracts"]):
                self.rent_scan_after = now + 60
                return None
            offer = rentals["door_offer"]
            if offer and offer["max_days"] >= 1 and offer["daily"] <= limit and (
                    offer["occupied"] < offer["capacity"]):
                self.reason = "在门口按当前报价签一天租约"
                return "rental.sign", dict(owner=offer["owner"], version=offer["version"], days=1), here, 0.25
            self.doors_until[here] = now + 120
            doors.discard(here)
        if doors:
            step, _ = self.route(state, here, destination=doors.__contains__, limit=36000)
            if step:
                self.reason = "步行到可见住宅门口查看租住报价"
                return self.move(here, step)
        self.rent_scan_after = now + 45
        return None

    def rent_and_work(self, state, here):
        now = time.monotonic()
        if (waiting := self.wait_for_commission(self.client.game("game/tasks"))):
            return waiting
        if (rental := self.rental_option(state, here, now)):
            return rental

        commissions = self.client.game("game/commissions")
        if commissions["venue_id"]:
            if (order := self.commission_option(state, commissions, now)):
                return self.accept_commission(order)
            self.reason = "等待现场可承接的代工单"
            return None, {}, None, 12
        if (trip := self.travel_to_work(state, here)):
            return trip
        self.reason = "等待可达工作台或赴塔冷却"
        return None, {}, None, 15

    def travel_to_work(self, state, here):
        if self.towers is None:
            self.towers = self.client.game("game/travel")["towers"]
        markets = self.visible_points(state, here, "market_cells", lambda _: True)
        towers = [t for t in self.towers if max(abs(t["x"] - here[0]), abs(t["y"] - here[1])) <= 150]

        def at_venue(pos):
            return pos in markets or any(-15 <= pos[0] - t["x"] < 15 and -15 <= pos[1] - t["y"] < 15
                                         for t in towers)

        if markets or towers:
            step, _ = self.route(state, here, destination=lambda p: p != here and at_venue(p), limit=36000)
            if step:
                self.reason = "沿可见路线前往传送塔或村集市的工作台"
                return self.move(here, step)
        ready = state["cooldowns"]["tower_ready_at"]
        if self.towers and not state["location"].get("tower_id") and (
                not ready or seconds_until(ready, state["server_time"]) <= 0):
            tower = min(self.towers, key=lambda t: abs(t["x"] - here[0]) + abs(t["y"] - here[1]))
            self.reason = "没有可达的附近工作台，使用已就绪的赴塔传送"
            return "move.teleport", dict(mode="tower", target_id=tower["id"]), None, 0.7
        return None

    def wait_for_commission(self, tasks):
        running = next((job for job in tasks["tasks"] if job["kind"] == "commission_work"), None)
        if running:
            self.reason = "等待已接代工自动结算"
            return None, {}, None, max(1, min(15, seconds_until(running["wake_at"], tasks["server_time"])))
        return None

    def commission_option(self, state, commissions, now):
        self.orders_until = {p: end for p, end in self.orders_until.items() if end > now}
        income = commissions["income"]
        room = income["cap"] - income["earned"] - income["reserved"]
        choices = [o for o in commissions["available"] if o["id"] not in self.orders_until
                   and o["fee"] <= room and seconds_until(o["close_at"], state["server_time"]) > 1]
        return max(choices, key=lambda o: (o["fee"] / o["runs"], o["fee"]), default=None)

    def accept_commission(self, order):
        self.reason = "在工作台按工费和批次选择代工单"
        return "commission.accept", dict(id=order["id"]), order["id"], 0.25

    def collect(self, state, here, desired, *, max_steps=None, walk_filter=None):
        options = {"walk_filter": walk_filter} if walk_filter else {}
        step, node = self.route(state, here, desired, max_steps=max_steps, **options)
        if node:
            self.reason = f"采集可达材料：{node['item']}"
            if step:
                return self.move(here, step)
            return "work.gather", {k: node[k] for k in ("x", "y", "generation")}, point(node), 0.25
        self.reason = "附近暂时没有可达木石资源"
        return None, {}, None, 15

    @staticmethod
    def move(here, step):
        dx, dy = step
        return "move.step", dict(dx=dx, dy=dy), (here[0] + dx, here[1] + dy), 0.70


def read_canvas(filename):
    with open(filename, encoding="utf-8-sig") as source:
        draft = json.load(source)
    if (not isinstance(draft, dict) or set(draft) != {"layer", "version", "cells"}
            or draft["layer"] not in ("exterior", "f1", "f2", "b1", "f3", "f4", "roof")
            or type(draft["version"]) is not int or draft["version"] < 0
            or not isinstance(draft["cells"], list) or not draft["cells"]):
        raise ValueError("画稿需要图层、原画布版本和非空像素列表")
    seen = set()
    for cell in draft["cells"]:
        if (not isinstance(cell, dict) or set(cell) != {"x", "y", "rgba"}
                or any(type(v) is not int or v < 0 for v in cell.values())
                or cell["rgba"] > 0xffffffff or point(cell) in seen):
            raise ValueError("像素坐标不能重复，颜色须为无符号 32 位 RGBA")
        seen.add(point(cell))
    return draft


def read_village_plan(filename):
    with open(filename, encoding="utf-8") as source:
        plan = json.load(source)
    if not isinstance(plan, dict) or set(plan) != {"name", "world_id", "leader", "center", "founders"}:
        raise ValueError("建村配置应包含 name、world_id、leader、center、founders")
    if not all(isinstance(plan[key], str) and plan[key].strip() for key in ("name", "world_id", "leader")):
        raise ValueError("建村配置的名称、世界和队长不能为空")
    plan["name"] = plan["name"].strip()
    center, founders = plan["center"], plan["founders"]
    if (not isinstance(center, list) or len(center) != 2
            or not all(type(n) is int and -4960 <= n <= 4959 for n in center)):
        raise ValueError("建村中心应为世界边界内的两个整数坐标")
    if (not isinstance(founders, dict) or len(founders) != 3 or plan["leader"] not in founders
            or not all(key.strip() and type(n) is int and 0 <= n <= 3000 for key, n in founders.items())
            or sum(founders.values()) != 3000):
        raise ValueError("建村需指定三名创办人及其出资，合计 3000 鲸币")
    return plan



def main():
    parser = argparse.ArgumentParser(description="AI 小镇无头经营 Agent")
    parser.add_argument("--game", required=True)
    parser.add_argument("--account")
    parser.add_argument("--read-memory", nargs=2, metavar=("RESIDENT", "WORLD"), help="只读查看最近的游戏记忆摘要，不需 Agent 密钥")
    parser.add_argument("--key-stdin", action="store_true", help="从标准输入读取密钥")
    parser.add_argument("--memory-view", help="发布只读查看用的最近操作快照")
    parser.add_argument("--memory-index", help="配合 --read-memory 查看某个完整记录")
    parser.add_argument("--memory", help="本地决策日志路径，自主模式默认 ~/.blue-orca/town.sqlite3")
    policy = parser.add_mutually_exclusive_group()
    policy.add_argument('--navigate', nargs=2, type=int, metavar=('X','Y'), help='步行到指定坐标')
    policy.add_argument('--gather-area', nargs=4, type=int, metavar=('X1','Y1','X2','Y2'), help='采集区域的两个对角')
    for resource_id in ('wood','stone','iron_ore','herb','fish'):
        parser.add_argument('--' + resource_id.replace('_','-'), type=int, help='本次新增数量')
    policy.add_argument("--compose", choices=("f1", "f2", "b1", "f3", "f4", "roof"),
                        help="让模型在从未保存过的指定画布上创作一次后退出")
    policy.add_argument("--paint", metavar="JSON", help="按指定画布版本提交一次像素画稿后退出")
    policy.add_argument("--homestead", action="store_true", help="先采集材料并建第一间家园")
    parser.add_argument("--rent-max", type=int, metavar="鲸币", help="短租的日租上限；可与 --adaptive 同用")
    policy.add_argument("--village-plan", metavar="JSON", help="按约定队伍和地点协作建村")
    policy.add_argument("--village-recruit", nargs=2, metavar=("村名", "出资居民"), help="就地招募第三位创办人")
    policy.add_argument("--trust-village-founder", metavar="居民", help="只自动接受该居民发起的本地零出资建村邀请")
    policy.add_argument("--autonomous", action="store_true",
                        help="自主选择采集、官收、钓鱼、代工、租住、建家和种植经营")
    policy.add_argument("--adaptive", action="store_true", help="根据现场条件在采集、官收、代工和建家间选择")
    parser.add_argument("--decision-origin", help="可选的模型服务源地址，使用 /v1/chat/completions")
    parser.add_argument("--decision-model", help="模型名称")
    args = parser.parse_args()
    if args.read_memory:
        try:
            owner = json.dumps([Client.check_origin(args.game), *args.read_memory])
            print(json.dumps(Journal.recall(args.memory or "~/.blue-orca/town.sqlite3", owner,
                                            args.memory_index), ensure_ascii=False))
        except (OSError, ValueError, sqlite3.Error) as error:
            parser.error(f"无法读取小镇记忆：{error}")
        return
    if args.memory_index or not args.account:
        parser.error("运行 Agent 需要 --account；--memory-index 仅用于读取记忆")
    try:
        targets = {k:getattr(args,k) for k in ('wood','stone','iron_ore','herb','fish') if getattr(args,k) is not None}
        if targets and not args.gather_area:
            parser.error('资源数量需要搭配 --gather-area')
        task = FieldTask(args.gather_area, targets) if args.gather_area else FieldTask(args.navigate) if args.navigate else None
        if task and (args.memory or args.rent_max is not None):
            parser.error('专项劳动不使用经营日志或租房策略')
        draft = read_canvas(args.paint) if args.paint is not None else None
        village_plan = read_village_plan(args.village_plan) if args.village_plan else None
        if args.compose or args.decision_origin or args.decision_model:
            if not ((args.compose or args.adaptive or args.autonomous) and args.decision_origin and args.decision_model):
                parser.error("模型调用需要同时指定 --compose/--adaptive/--autonomous、--decision-origin 和 --decision-model")
            model_choice = ModelChoice(args.decision_origin, args.decision_model,
                                       os.environ.get("TOWN_DECISION_KEY"))
        else:
            model_choice = None
    except (OSError, ValueError) as error:
        parser.error(str(error))
    if args.rent_max is not None and args.rent_max <= 0:
        parser.error("--rent-max 必须为正整数")
    if args.rent_max is not None and (args.compose or draft or args.homestead or village_plan or args.village_recruit or args.trust_village_founder):
        parser.error("--rent-max 只能独立使用或与 --adaptive 同用")
    if args.village_recruit:
        name, sponsor = args.village_recruit
        if not name.strip() or len(name.strip()) > 32 or not sponsor.strip() or any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in name):
            parser.error("请填写有效的村名和出资居民")
        args.village_recruit = (name.strip(), sponsor.strip())
    if args.memory_view and not (args.memory or args.autonomous):
        parser.error("--memory-view 需要启用游戏日志")
    if args.key_stdin:
        key = sys.stdin.readline(4097).strip()
        if not key or len(key) > 4096:
            parser.error("无效的 Agent 密钥")
    else:
        key = os.environ.get("TOWN_AGENT_KEY")
    if not key and (credentials := os.environ.get("CREDENTIALS_DIRECTORY")):
        try:
            key = (Path(credentials) / "agent-key").read_text(encoding="utf-8").strip()
        except OSError:
            parser.error("无法读取常驻服务的 agent-key 凭据")
    if not key:
        parser.error("请从环境变量 TOWN_AGENT_KEY 提供 Agent 密钥")
    client = None
    try:
        client = Client(args.game, args.account)
        client.login(key)
        print("Agent 已登录，等待同账号真人授权。", flush=True)
        reconnect = Reconnect()
        while True:
            view = reconnect.run(lambda: client.game("game/control"))
            c = view["control"]
            if c["mode"] == "agent" and c["client_id"] == view["client_id"] and c.get("lease_active", True):
                break
            time.sleep(3)
        memory = args.memory or ("~/.blue-orca/town.sqlite3" if args.autonomous else None)
        agent = Agent(client, view, homestead=args.homestead, rent_max=args.rent_max,
                      journal=Journal(memory, client.origin, args.memory_view) if memory else None,
                      village_plan=village_plan, adaptive=args.adaptive, autonomous=args.autonomous,
                      recruit=args.village_recruit,
                      trust_founder=args.trust_village_founder, model_choice=model_choice)
        agent.field_task = task
        if args.compose or draft:
            result = agent.compose(args.compose, reconnect) if args.compose else agent.paint(draft, reconnect)
            if result is None:
                print("该画布已有作品或保存历史，跳过创作。")
                return 0
            print(f"画稿已保存：{result['layer']}，版本 {result['version']}")
            return 0
        last = None
        while True:
            delay = reconnect.run(agent.tick)
            if agent.reason != last:
                print(agent.reason, flush=True)
                last = agent.reason
            if task and task.status:
                return 0 if task.status == 'done' else 2
            time.sleep(delay)
    except KeyboardInterrupt:
        if task:
            print("专项任务已中断，未确认完成。", flush=True)
            return 130
        return 0
    except Failure as error:
        if (args.compose or draft) and error.code in ("CONTROL_LOST", "VERSION_CONFLICT"):
            print(f"画稿未获保存确认：{error.code}，请检查授权并重新读取画布。", flush=True)
            return 1
        if error.code == "CONTROL_LOST":
            if task:
                print("控制权已结束，专项任务未确认完成。请核对当前位置和背包后再安排。", flush=True)
                return 2
            print("控制权已结束，Agent 停止执行。", flush=True)
            return 0
        if error.code == "AGENT_SESSION_ENDED":
            print("账号会话无法续期，Agent 已停止。请在账号端处理旧会话，再重新登录并授权。", flush=True)
            return 1
        print(f"Agent 已停止：{error}", flush=True)
        return 1
    except (OSError, HTTPException, ValueError, KeyError, sqlite3.Error) as error:
        print(f"Agent 已停止：{type(error).__name__}", flush=True)
        return 1
    finally:
        if client and client.token:
            try:
                client.request(client.account, "/api/v1/auth/logout", {}, client.token)
            except (OSError, HTTPException, Failure, ValueError):
                print("退出时未确认注销，旧会话到期或被撤销后才能重新登录。", flush=True)


class Reconnect:
    def __init__(self, sleep=time.sleep):
        self.sleep = sleep

    def run(self, operation):
        delay = 1
        while True:
            try:
                return operation()
            except (OSError, HTTPException, Failure) as error:
                if not transient(error):
                    raise
                if delay == 1:
                    print("游戏服务暂不可用，正在等待重连。", flush=True)
                self.sleep(delay)
                delay = min(delay * 2, 15)


if __name__ == "__main__":
    raise SystemExit(main())
