"""Headless starter policy for Frontier. Python 3.11+, standard library only."""

import argparse
from collections import deque
from datetime import datetime
from http.client import HTTPException
import json
import os
import time
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener
from uuid import uuid4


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
          "NOT_AT_TOWER", "ALREADY_HOUSED", "MATERIALS_REQUIRED", "NOT_FISHABLE"} | SITE_REJECTED
RENT_REPLAN = {"NO_OFFER", "OFFER_CHANGED", "RENTAL_FULL", "RENTAL_EXISTS", "INSUFFICIENT_FUNDS",
               "SINGLE_SPEND_LIMIT", "DAILY_SPEND_LIMIT", "AGENT_SINGLE_SPEND_LIMIT",
               "AGENT_DAILY_SPEND_LIMIT", "AGENT_MIN_BALANCE"}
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


class Agent:
    def __init__(self, client, control, *, homestead=False, rent_max=None, village_plan=None,
                 adaptive=False, recruit=None, trust_founder=None, model_choice=None):
        self.client = client
        self.epoch = control["control"]["epoch"]
        self.client_id = control["client_id"]
        self.renewed = time.monotonic()
        self.view = None
        self.chunks = {}
        self.failed = {}
        self.rejected_sites = {}
        self.homestead = homestead
        self.rent_max = rent_max
        self.village_plan = village_plan
        self.adaptive = adaptive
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
        walkable = tile not in (3, 4) and not blocked and pos not in walls
        return walkable, obj, walkable and tile in (0, 1, 2, 6) and pos not in reserved and not (obj and obj["working"])

    def route(self, state, start, desired=(), tower=None, destination=None, limit=8500, max_steps=None):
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
            if max_steps is not None and steps >= max_steps:
                continue
            for dx, dy in DIRECTIONS:
                there = x + dx, y + dy
                walkable, node, _ = self.cell(state, there)
                if (not tower and node and node["item"] in desired and not node["working"]
                        and there not in self.failed):
                    return first[here], node
                if walkable and there not in first and there not in self.failed:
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
        control = self.client.game("game/control")["control"]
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
        if time.monotonic() - self.renewed >= 25:
            self.act(state, "control.renew")
            self.renewed = time.monotonic()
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
            self.view = view
        self.failed = {pos: end for pos, end in self.failed.items() if end > time.monotonic()}
        if state["work"]:
            self.reason = "等待现场工作完成"
            self.chunks.clear()
            return max(0.25, min(15, seconds_until(state["work"]["finish_at"], state["server_time"])))
        location = state["location"]
        here = point(location)
        kind, args, target, delay = self.decide(state, here)
        if kind is None:
            self.chunks.clear()
            return delay
        self.pending_action = (self.action_body(state, kind, args), args, target, delay)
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
            rental_rejected = kind == "rental.sign" and error.code in RENT_REPLAN
            order_rejected = kind == "commission.accept" and error.code in ORDER_REPLAN
            village_rejected = kind.startswith("village.") and error.code in VILLAGE_REPLAN
            sale_rejected = kind == "market.sell" and error.status == 409 and error.code in {
                "BATCH_MISSING", "BATCH_CHANGED", "INVALID_LOT", "ITEM_NOT_BUYABLE",
            }
            if not (error.code in REPLAN or sale_rejected or rental_rejected or order_rejected or village_rejected):
                raise
            if sale_rejected or (kind == "market.sell" and error.code == "BATCH_EXPIRED"):
                self.rejected_sales[self.sale_key(state, args["market_day"], args)] = time.monotonic() + 30
            if rental_rejected:
                self.doors_until[target] = time.monotonic() + (3 if error.code == "OFFER_CHANGED" else 60)
                if error.code == "RENTAL_EXISTS":
                    self.rent_scan_after = time.monotonic() + 60
            if order_rejected:
                self.orders_until[target] = time.monotonic() + (10 if error.code == "PROCESSING_BUSY" else 60)
            if error.code in {"BLOCKED", "NODE_CHANGED", "NOT_ADJACENT", "NOT_FISHABLE"} and target:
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
            return 10 if village_rejected else 2
        self.pending_action = None
        if self.adaptive and kind == "rental.sign":
            self.seek_work_after_rent = True
        if self.recruit and kind == "village.propose":
            self.recruited_proposal = result["result"]["id"]
            self.recruited_peer = next(p for p in args["founders"] if p not in (
                state["resident_id"], self.recruit[1]))
            self.recruit_deadline = time.monotonic() + RECRUIT_WAIT
            self.recruit_commit_stale = False
        return delay

    def decide(self, state, here):
        if self.village_plan:
            return self.found_village(state, here)
        if self.recruit or self.trust_founder:
            if (choice := self.recruit_village(state, here)) is not None:
                return choice
        if self.adaptive:
            return self.choose_goal(state, here)
        if self.rent_max is not None:
            return self.rent_and_work(state, here)
        if self.homestead and not state["home"]:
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
        available = {}
        for batch in materials:
            item = batch["item"]
            available[item] = available.get(item, 0) + batch["quantity"]
        for item, quantity in (reserve or {}).items():
            available[item] = available.get(item, 0) - quantity

        def fits(item, quantity):
            return quantity > 0 and (item not in MATERIALS or quantity <= available.get(item, 0))

        return fits

    @staticmethod
    def sale_key(state, day, lot):
        location = state["location"]
        return (location["world_id"], location["tower_id"], day, lot["batch_id"], lot["quantity"])

    def sale_quote(self, state, materials, *, reserve=None):
        if not (state["location"].get("tower_id") and materials and time.monotonic() >= self.market_until):
            return None
        market = self.client.game("game/market")
        items = (*MATERIALS, "fish") if self.adaptive else MATERIALS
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
        if any(b["quantity"] >= 4 for b in materials):
            self.market_until = time.monotonic() + 60
        return None

    def sell(self, quote):
        sale, day = quote
        self.reason = "按当前塔内报价出售可收购材料"
        return "market.sell", dict(batch_id=sale["batch_id"], quantity=sale["quantity"], market_day=day), None, 0.2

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
        sale_ready = can_sell and time.monotonic() >= self.market_until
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
                if max(abs(tower["x"] - here[0]), abs(tower["y"] - here[1])) <= 85:
                    step, _ = self.route(state, here, (), tower)
                    if step:
                        break
            if step:
                self.reason = "带着可收购货物，沿可见路线返塔"
                return self.move(here, step)
        if full:
            ready = state["cooldowns"]["tower_ready_at"]
            if (self.adaptive and not at_tower and sale_ready and self.towers
                    and (not ready or seconds_until(ready, state["server_time"]) <= 0)):
                tower = min(self.towers, key=lambda t: abs(t["x"] - here[0]) + abs(t["y"] - here[1]))
                self.reason = "背包已满且无可达步行路线，传送回塔出售"
                return "move.teleport", dict(mode="tower", target_id=tower["id"]), None, 0.7
            self.reason = "背包已满，等待可用收购或调整库存"
            return None, {}, None, 15
        partial = {b["item"] for b in materials if b["quantity"] < 4}
        choice = self.collect(state, here, partial or MATERIALS)
        if choice[0] is None and partial:
            return self.collect(state, here, MATERIALS)
        return choice

    def choose_goal(self, state, here):
        materials = [b for b in state["inventory"] if b["item"] in MATERIALS]
        fish = [b for b in state["inventory"] if b["item"] == "fish"]
        needs_home = not (state["home"] or state["residence"])
        stocked = all(sum(b["quantity"] for b in materials if b["item"] == item) >= cost
                      for item, cost in HOME_COST.items())
        preparing = needs_home and (stocked or state["wallet"]["available_coins"] >= HOME_CASH_BUFFER)
        now = time.monotonic()
        at_site = state["location"].get("market_venue_id") or state["location"].get("tower_id")
        if at_site or now >= self.commission_scan_after:
            tasks = self.client.game("game/tasks")
            if (waiting := self.wait_for_commission(tasks)):
                return waiting
            self.commission_scan_after = now + 15
        if needs_home and stocked:
            building = self.build_home(state, here)
            if building[0]:
                return building
        # Protect each resource independently, including a partial kit when
        # a full bag or a missing node prevents the next gathering step.
        offer = self.sale_quote(state, materials + fish, reserve=HOME_COST if preparing else None)
        if at_site:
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
        if not fish and (fishing := self.rain_fishing(state, here)):
            return fishing
        return self.earn_by_gathering(state, here, read_market=False,
                                      reserve=HOME_COST if preparing else None)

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

    def collect(self, state, here, desired, *, max_steps=None):
        step, node = self.route(state, here, desired, max_steps=max_steps)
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
    parser.add_argument("--account", required=True)
    policy = parser.add_mutually_exclusive_group()
    policy.add_argument("--compose", choices=("f1", "f2", "b1", "f3", "f4", "roof"),
                        help="让模型在从未保存过的指定画布上创作一次后退出")
    policy.add_argument("--paint", metavar="JSON", help="按指定画布版本提交一次像素画稿后退出")
    policy.add_argument("--homestead", action="store_true", help="先采集材料并建第一间家园")
    parser.add_argument("--rent-max", type=int, metavar="鲸币", help="短租的日租上限；可与 --adaptive 同用")
    policy.add_argument("--village-plan", metavar="JSON", help="按约定队伍和地点协作建村")
    policy.add_argument("--village-recruit", nargs=2, metavar=("村名", "出资居民"), help="就地招募第三位创办人")
    policy.add_argument("--trust-village-founder", metavar="居民", help="只自动接受该居民发起的本地零出资建村邀请")
    policy.add_argument("--autonomous", action="store_true",
                        help="从当前状态自主选择采集、官收、钓鱼、代工、租住或筹备首宅")
    policy.add_argument("--adaptive", action="store_true", help="根据现场条件在采集、官收、代工和建家间选择")
    parser.add_argument("--decision-origin", help="可选的模型服务源地址，使用 /v1/chat/completions")
    parser.add_argument("--decision-model", help="模型名称")
    args = parser.parse_args()
    try:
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
    key = os.environ.get("TOWN_AGENT_KEY")
    if not key:
        parser.error("请从环境变量 TOWN_AGENT_KEY 提供 Agent 密钥")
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
        agent = Agent(client, view, homestead=args.homestead, rent_max=args.rent_max,
                      village_plan=village_plan, adaptive=(args.adaptive or args.autonomous),
                      recruit=args.village_recruit,
                      trust_founder=args.trust_village_founder, model_choice=model_choice)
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
            time.sleep(delay)
    except KeyboardInterrupt:
        return 0
    except Failure as error:
        if (args.compose or draft) and error.code in ("CONTROL_LOST", "VERSION_CONFLICT"):
            print(f"画稿未获保存确认：{error.code}，请检查授权并重新读取画布。", flush=True)
            return 1
        if error.code == "CONTROL_LOST":
            print("控制权已结束，Agent 停止执行。", flush=True)
            return 0
        if error.code == "AGENT_SESSION_ENDED":
            print("账号会话无法续期，Agent 已停止。请在账号端处理旧会话，再重新登录并授权。", flush=True)
            return 1
        print(f"Agent 已停止：{error}", flush=True)
        return 1
    except (OSError, HTTPException, ValueError, KeyError) as error:
        print(f"Agent 已停止：{type(error).__name__}", flush=True)
        return 1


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
