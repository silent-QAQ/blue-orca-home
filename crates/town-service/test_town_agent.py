"""Offline policy checks. No service, accounts or model credentials required."""
import unittest
from unittest.mock import Mock

from town_agent import Agent, Failure


class GardenTest(unittest.TestCase):
    def setUp(self):
        self.control = dict(client_id="agent", control=dict(mode="agent", client_id="agent", epoch=2))
        self.client = Mock()
        self.agent = Agent(self.client, self.control, autonomous=True)
        self.agent.budget = dict(single_limit=5, remaining_today=5, available_to_commit=4)
        self.agent.towers = [dict(id="center", x=0, y=0)]
        self.state = dict(fields=[], inventory=[], inventory_capacity=10,
                          home=dict(door_x=200, door_y=0), location=dict(world_id="world", x=200, y=1),
                          wallet=dict(available_coins=200), deeds=dict(available=8),
                          allowed_actions=["farm.till", "farm.sow", "farm.harvest"],
                          server_time="2026-12-28T15:59:00Z", cooldowns=dict(tower_ready_at=None),
                          revision=5, view_epoch=1, work=None)
        self.seeds = [
            dict(id=i, wet=wet, name=f"种子{i}", version=3, grow_ms=1000, shelf_ms=5000, seed_coins=cost)
            for i, wet, cost in [(1, False, 2), (2, False, 3), (3, True, 4), (4, False, 5)]
        ]
        self.client.game.return_value = dict(crops=self.seeds)
        self.herd = dict(revision=5, access=dict(x=200, y=1, at_site=True), facilities=[],
                         catalog=[dict(kind="chicken_coop", feed="crop:2", wood=10, stone=5,
                                       item="egg", quantity=4, price=6)])

    def test_partial_lot_prefers_local_without_ignoring_other_resources(self):
        self.state['inventory'] = [dict(item='wood', quantity=2)]
        nodes = {(0, 1): dict(item='stone', x=0, y=1, generation=5, working=False)}
        self.agent.cell = lambda state, p: (p[1] == 0 and 0 <= p[0] <= 11 and p not in nodes,
                                            nodes.get(p), False)
        def decide():
            return self.agent.earn_by_gathering(self.state, (0, 0), read_market=False)[:2]
        wood = dict(item='wood', x=11, y=0, generation=6, working=False)
        nodes[11, 0] = wood
        self.assertEqual(decide(), ('work.gather', dict(x=0, y=1, generation=5)))
        nodes[0, 1]['working'] = True
        self.assertEqual(decide(), ('move.step', dict(dx=1, dy=0)))
        nodes[0, 1]['working'] = False
        del nodes[11, 0]
        nodes[10, 0] = dict(wood, x=10)
        self.assertEqual(decide(), ('move.step', dict(dx=1, dy=0)))

    def test_ready_product_keeps_last_slot_through_route_backoff(self):
        job = dict(kind="production", id="bread", venue_id="center", status="ready", details={})
        self.agent.pickups = [job]
        self.state["inventory_capacity"] = 1
        self.state["cooldowns"]["tower_ready_at"] = "2026-12-28T17:59:00Z"
        self.agent.route = Mock(return_value=(None, None))
        def plan(now):
            return self.agent.recover_pickup(self.state, (18, 0), None, now)
        self.assertEqual(plan(1), (None, {}, None, 5))
        self.assertEqual(plan(10), (None, {}, None, 5))
        self.agent.route.assert_called_once()
        self.state["inventory_capacity"] = 2
        self.assertIsNone(plan(12))
        self.state["inventory_capacity"] = 1
        job["details"]["expires_at"] = self.state["server_time"]
        self.assertIsNone(plan(13))
        job["details"].clear()
        self.agent.route.return_value = ((-1, 0), None)
        self.assertEqual(plan(31)[0], "move.step")

    def test_arrival_does_not_bypass_rejected_claim(self):
        job = dict(kind="production", id="boat", venue_id="center", status="ready",
                   output_item="rune_ferry", details={})
        self.agent.pickups = [job]
        self.agent.pickup_retry["boat"] = 31
        self.agent.claim_retry["boat"] = float("inf")
        self.assertIsNone(self.agent.recover_pickup(self.state, (0, 0), "center", 2))
        self.assertNotIn("boat", self.agent.pickup_retry)
        bench = dict(venue_id="center", jobs=[])
        plans = dict(venue_id="center", jobs=[job])
        self.assertIsNone(self.agent.manufacture(self.state, bench, plans))
        self.agent.claim_retry["boat"] = 32
        self.assertIsNone(self.agent.recover_pickup(self.state, (0, 0), "center", 31))
        self.assertEqual(self.agent.recover_pickup(self.state, (0, 0), "center", 32)[0], "production.claim")

    def test_distant_workshop_pickup_during_cooldown(self):
        self.agent.pickups = [dict(kind='production', id='boat', venue_id='center',
                                   status='ready', details={})]
        self.agent.towers.append(dict(id='near', x=310, y=0))
        self.state['cooldowns']['tower_ready_at'] = '2026-12-28T17:59:00Z'
        def decide(pos, site=None):
            self.state['location'].update(x=pos[0], y=pos[1], tower_id=site)
            return self.agent.recover_pickup(self.state, pos, site, 1)
        self.agent.cell = lambda state,p: (p[0] != 299 or p[1] == 3, None, False)
        pos = (300,0)
        visited = set()
        for _ in range(22):
            self.assertNotIn(pos, visited)
            visited.add(pos)
            result = decide(pos)
            self.assertEqual(result[0], 'move.step')
            pos = result[2]
        self.assertLessEqual(sum(map(abs,pos)), 284)
        self.agent.cell = lambda state,p: (False,None,False)
        self.assertIsNone(decide(pos))
        self.assertIn('boat', self.agent.pickup_retry)
        self.assertEqual(decide((0,0), 'center')[:2],
                         ('production.claim', dict(venue_id='center', job_id='boat')))

    def test_return_segment_around_wall_and_dead_end(self):
        tower = self.agent.towers[0]
        self.agent.cell = lambda state,p: (p[0] != 299 or p[1] == 3, None, False)
        pos = (300,0)
        visited = set()
        for _ in range(22):
            self.assertNotIn(pos,visited)
            visited.add(pos)
            dx,dy = self.agent.return_segment(self.state,pos,tower)
            pos = pos[0]+dx,pos[1]+dy
        self.assertLessEqual(sum(map(abs,pos)),284)
        self.agent.cell = lambda state,p: (False,None,False)
        self.assertIsNone(self.agent.return_segment(self.state,pos,tower))

    def test_remote_load_does_not_require_full_bag(self):
        self.state.update(home=None, residence=None, inventory=[dict(item='wood',quantity=16),dict(item='stone',quantity=4)])
        self.agent.chunk_at = Mock(return_value=None)
        self.agent.collect = Mock(return_value=('work.gather', {}, (301,0), .25))
        def decide(reserve=None):
            return self.agent.earn_by_gathering(self.state, (300,0), read_market=False, reserve=reserve)
        self.assertEqual(decide()[:2], ('move.teleport',dict(mode='tower',target_id='center')))
        self.state['cooldowns']['tower_ready_at']='2026-12-28T15:59:05Z'
        self.assertEqual(decide(), (None,{},None,5))
        self.agent.collect.assert_not_called()
        self.state['cooldowns']['tower_ready_at']=None
        self.assertEqual(decide({'wood':40,'stone':20})[0], 'work.gather')
        self.state['inventory'][1]['quantity']=3
        self.assertEqual(decide()[0], 'work.gather')

    def test_loaded_return_in_visible_outer_ring(self):
        self.state['inventory'] = [dict(item='wood', quantity=20)]
        self.agent.chunk_at = Mock(return_value=object())
        self.agent.cell = lambda state, p: (True, None, False)
        for here in [(95, 0), (75, 75)]:
            kind, args, dest, delay = self.agent.earn_by_gathering(self.state, here, read_market=False)
            self.assertEqual(kind, 'move.step')
            self.assertLess(sum(map(abs, dest)), sum(map(abs, here)))
        self.agent.chunk_at.assert_called_once_with(self.state, (14, 0))

    def test_gather_at_exact_walking_limit(self):
        node = dict(x=3, y=0, item='wood', working=False, generation=7)
        self.agent.cell = lambda state, p: (p[1] == 0 and 0 <= p[0] < 3,
                                            node if p == (3, 0) else None, False)
        def gather(x, budget):
            return self.agent.collect(self.state, (x, 0), ('wood',), max_steps=budget)
        self.assertIsNone(gather(0, 1)[0])
        self.assertEqual(gather(0, 2)[:2], ('move.step', dict(dx=1, dy=0)))
        self.assertEqual(gather(2, 0)[:2], ('work.gather', dict(x=3, y=0, generation=7)))
        node['working'] = True
        self.assertIsNone(gather(2, 0)[0])

    def test_prepare_feed_materials_and_build(self):
        self.agent.herd = self.herd
        self.agent.herd_refresh = 100
        self.assertIsNone(self.agent.livestock(self.state, (200, 1), 1))
        self.assertEqual(self.agent.seed_choice(self.state, False)["id"], 2)
        self.state["fields"] = [dict(plant=dict(crop=2, status="growing"))]
        self.state["inventory"] = [dict(item="wood", quantity=10)]
        self.agent.collect = Mock(return_value=("work.gather", {}, (200, 2), .25))
        self.assertEqual(self.agent.livestock(self.state, (200, 1), 2)[0], "work.gather")
        self.assertEqual(self.agent.collect.call_args.args[2], ("stone",))
        self.state["inventory"].append(dict(item="stone", quantity=5))
        self.assertEqual(self.agent.livestock(self.state, (200, 1), 3)[:2],
                         ("livestock.build", {"kind": "chicken_coop"}))
        self.assertFalse(self.agent.feed_needed)

    def test_feed_value_access_and_round_recovery(self):
        self.client.game.return_value = self.herd
        self.state["inventory"] = [dict(item="crop:2", quantity=1)]
        coop = dict(kind="chicken_coop", status="expired")
        self.herd["facilities"].append(coop)
        self.agent.price_day = "2026-12-28"
        self.agent.last_prices = {"crop:2": 25}
        self.assertIsNone(self.agent.livestock(self.state, (200, 1), 0))
        self.agent.last_prices["crop:2"] = 11
        self.assertEqual(self.agent.livestock(self.state, (200, 1), 1)[0], "livestock.feed")
        coop.update(status="running")
        self.assertIsNone(self.agent.livestock(self.state, (200, 1), 20))
        coop.update(status="ready", round_id="round-a", expires_at="2026-12-29T00:00:00Z")
        self.state["inventory_capacity"] = 1
        self.assertIsNone(self.agent.livestock(self.state, (200, 1), 40))
        self.state.update(resident_id="alice", residence=dict(owner="alice"), inventory=[])
        self.state["cooldowns"]["home_ready_at"] = None
        self.assertEqual(self.agent.livestock(self.state, (0, 0), 41)[:2],
                         ("move.teleport", {"mode": "home"}))
        self.assertEqual(self.agent.livestock(self.state, (200, 1), 42)[:2],
                         ("livestock.claim", dict(kind="chicken_coop", round_id="round-a")))
        self.state["residence"]["owner"] = "landlord"
        self.assertIsNone(self.agent.livestock(self.state, (0, 0), 43))

    def test_livestock_sell_only_at_tower(self):
        self.state["resident_id"] = "alice"
        goods = [dict(item="egg", quantity=4, id="eggs")]
        self.assertIsNone(self.agent.sale_quote(self.state, goods))
        self.state["location"]["tower_id"] = "center"
        self.client.game.return_value = dict(prices=[dict(item="egg", price=6)], market_day="2026-12-28",
            remaining=100, previews=[dict(item="egg", quantity=4, batch_id="eggs", income=24)])
        self.assertEqual(self.agent.sell(self.agent.sale_quote(self.state, goods))[1]["quantity"], 4)
        self.client.game.return_value.update(remaining=0, previews=[])
        self.assertIsNone(self.agent.sale_quote(self.state, goods))
        self.assertIsNone(self.agent.sale_quote(self.state, goods))
        self.assertEqual(self.client.game.call_count, 2)

    def test_seed_limits_price_day_and_wetness(self):
        self.agent.last_prices = {"crop:1": 5, "crop:2": 15, "crop:3": 10, "crop:4": 100}
        self.agent.price_day = "2026-12-28"
        self.assertEqual(self.agent.seed_choice(self.state, False)["id"], 2)
        self.assertEqual(self.agent.seed_choice(self.state, True)["id"], 3)
        self.state["server_time"] = "2026-12-28T16:00:00Z"
        self.assertEqual(self.agent.seed_choice(self.state, False)["id"], 1)
        self.agent.budget["remaining_today"] = 0
        self.assertIsNone(self.agent.seed_choice(self.state, True))

    def test_mature_first_and_no_abandon(self):
        self.state["fields"] = [dict(x=200, y=1, wet=True, plant=None),
                                dict(x=201, y=1, wet=False, plant=dict(status="ready"))]
        self.assertEqual(self.agent.tend_fields(self.state, (200, 1), 0)[0], "farm.harvest")
        self.state["fields"][1]["plant"]["status"] = "flooded"
        kind, args, *_ = self.agent.tend_fields(self.state, (200, 1), 0)
        self.assertEqual((kind, args), ("farm.sow", dict(x=200, y=1, crop=3, crop_version=3)))
        self.agent.budget = {}
        self.assertIsNone(self.agent.tend_fields(self.state, (200, 1), 0))

    def test_till_and_water_conflict(self):
        raw = dict(origin_x=190, origin_y=-10, width=30, tiles=[0]*900, farm_cells=[])
        self.agent.chunk_at = lambda state, pos: (raw, {}, set(), set())
        decision = self.agent.tend_fields(self.state, (200, 1), 0)
        self.assertEqual(decision[0], "farm.till")
        self.agent.pending_action = (self.agent.action_body(self.state, *decision[:2]), *decision[1:])
        self.client.game.side_effect = Failure(409, "WATER_CONFLICT")
        self.agent.send_pending(self.state)
        self.assertIsNone(self.agent.pending_action)
        self.assertIn((200, 1), self.agent.farm_retry)
        self.state["deeds"]["available"] = 0
        self.assertIsNone(self.agent.tend_fields(self.state, (200, 1), 0))

    def test_delivery_respects_cooldown_and_venue(self):
        crop = dict(item="crop:1", quantity=1, id="batch")
        self.assertIsNone(self.agent.sale_quote(self.state, [crop]))
        self.client.game.assert_not_called()
        self.assertEqual(self.agent.farm_delivery(self.state, (200, 1))[0], "move.teleport")
        self.state["cooldowns"]["tower_ready_at"] = "2026-12-28T17:00:00Z"
        self.agent.route = Mock(return_value=((-1, 0), None))
        self.assertEqual(self.agent.farm_delivery(self.state, (200, 1))[0], "move.step")
        self.state["location"]["tower_id"] = "center"
        self.state["resident_id"] = "alice"
        self.client.game.return_value = dict(prices=[dict(item="crop:1", price=7)], market_day="2026-12-28", remaining=200,
                                             previews=[dict(item="crop:1", batch_id="batch", quantity=1, income=7)])
        quote = self.agent.sale_quote(self.state, [crop])
        self.assertEqual(self.agent.sell(quote)[1], dict(batch_id="batch", quantity=1, market_day="2026-12-28"))

    def test_kitchen_compares_second_input_and_cap(self):
        self.agent.market_remaining = 30
        self.agent.last_prices = {"fish": 2, "rice": 20, "fisher_meal": 26}
        self.state["inventory"] = [dict(item="rice", quantity=1), dict(item="fish", quantity=1)]
        bench = dict(venue_id="center", jobs=[], recipes=[dict(item="fisher_meal", ingredient="rice",
                     quantity=1, second_ingredient="fish", minutes=8)])
        self.assertEqual(self.agent.kitchen(self.state, bench, 0)[0], "processing.start")
        self.agent.market_remaining = 25
        self.assertIsNone(self.agent.kitchen(self.state, bench, 0))
        self.agent.market_remaining = 30
        self.agent.last_prices["rice"] = 24
        self.assertIsNone(self.agent.kitchen(self.state, bench, 0))

    def test_recover_job_at_its_original_bench(self):
        job = dict(venue_id="center", world_id="world", item="flour", id="abc", status="ready")
        bench = dict(venue_id="other", jobs=[job], recipes=[])
        self.assertIsNone(self.agent.kitchen(self.state, bench, 0))
        bench["venue_id"] = "center"
        self.assertEqual(self.agent.kitchen(self.state, bench, 0)[:2],
                         ("processing.claim", dict(venue_id="center", job_id="abc")))
        self.state["inventory_capacity"] = 0
        self.assertIsNone(self.agent.kitchen(self.state, bench, 0))

    def test_manufacturing_preview_groups_and_rare_materials(self):
        self.state["inventory"] = [dict(item="wood", quantity=8), dict(item="iron_ore", quantity=2)]
        self.agent.price_day = "2026-12-28"
        self.agent.market_remaining = 100
        self.agent.last_prices = {"wood": 1, "iron_ore": 1, "rune_ferry": 6, "star_sand": 1}
        self.agent.group_sizes = {"wood": 4}
        bench = dict(venue_id="center", jobs=[])
        plans = dict(venue_id="center", jobs=[], plans=[
            dict(id="ferry", title="渡舟", steps=[dict(recipe="rune_ferry")])])
        preview = dict(output_item="rune_ferry", output_quantity=1, duration_ms=600000,
                       raw_materials=[dict(item="wood", quantity=8), dict(item="iron_ore", quantity=2)])
        self.client.game.return_value = preview
        self.assertEqual(self.agent.manufacture(self.state, bench, plans)[:2],
                         ("production.start", dict(venue_id="center", plan_id="ferry", runs=1)))
        self.state["vehicle"] = dict(item="rune_ferry")
        self.assertIsNone(self.agent.manufacture(self.state, bench, plans))
        self.state["vehicle"] = None
        preview["raw_materials"].append(dict(item="star_sand", quantity=1))
        self.state["inventory"].append(dict(item="star_sand", quantity=1))
        self.assertIsNone(self.agent.manufacture(self.state, bench, plans))

    def test_transport_reserves_materials_and_looks_for_ore(self):
        self.state["inventory"] = [dict(item="wood", quantity=8), dict(item="stone", quantity=4)]
        self.client.game.side_effect = [
            dict(jobs=[], plans=[dict(id="ferry", steps=[dict(recipe="rune_ferry")])]),
            dict(output_item="rune_ferry", output_quantity=1, raw_materials=[
                dict(item="wood", quantity=8), dict(item="stone", quantity=4), dict(item="iron_ore", quantity=2)])]
        self.agent.equipment_supply(self.state, 20)
        fits = self.agent.sale_filter(self.state["inventory"], self.agent.supply)
        self.assertFalse(fits("wood", 4))
        self.assertFalse(fits("stone", 4))
        self.agent.collect = Mock(return_value=("work.gather", {}, (201, 1), 1))
        self.assertEqual(self.agent.gather_equipment(self.state, (200, 1))[0], "work.gather")
        self.assertEqual(self.agent.collect.call_args.args[2], {"iron_ore"})
        self.state["inventory"].append(dict(item="iron_ore", quantity=2))
        self.assertEqual(self.agent.gather_equipment(self.state, (200, 1))[0], "move.teleport")
        self.state["home"]["construction"] = {"level": 2}
        self.agent.equipment_supply(self.state, 21)
        self.assertFalse(self.agent.supply)

    def test_production_freshness_and_recovery(self):
        self.agent.price_day = "2026-12-28"
        self.agent.last_prices = {"crop:1": 5, "bread": 16}
        self.agent.market_remaining = 100
        self.state["inventory"] = [dict(item="crop:1", quantity=2, expires_at="2026-12-28T16:04:00Z")]
        bench = dict(venue_id="center", jobs=[])
        plans = dict(venue_id="center", jobs=[], plans=[
            dict(id="bread", title="面包", steps=[dict(recipe="bread")])])
        self.client.game.return_value = dict(output_item="bread", output_quantity=1,
            duration_ms=600000, raw_materials=[dict(item="crop:1", quantity=2)])
        self.assertIsNone(self.agent.manufacture(self.state, bench, plans))
        self.state["inventory"][0]["expires_at"] = "2026-12-28T17:00:00Z"
        self.assertEqual(self.agent.manufacture(self.state, bench, plans)[0], "production.start")
        plans["jobs"].append(dict(id="job", venue_id="north", status="ready", output_item="bread"))
        self.assertIsNone(self.agent.manufacture(self.state, bench, plans))
        plans["jobs"][0]["venue_id"] = "center"
        self.assertEqual(self.agent.manufacture(self.state, bench, plans)[0], "production.claim")

    def test_production_ready_behind_running(self):
        bench = dict(venue_id="center", jobs=[])
        running = dict(status="running", venue_id="center", output_item="bread",
                       finishes_at="2026-12-28T16:30:00Z")
        plans = dict(venue_id="center", jobs=[running, dict(running, status="ready", id="first")])
        choice = self.agent.manufacture(self.state, bench, plans)
        self.assertEqual(choice[:2], ("production.claim", dict(venue_id="center", job_id="first")))

    def test_production_errand_can_walk_along_radius_without_leaving_it(self):
        job = dict(venue_id="center", wake_at="2026-12-28T16:30:00Z")
        nodes = {(50, 0): dict(x=50, y=0, item="wood", generation=1, working=False),
                 (45, 2): dict(x=45, y=2, item="stone", generation=1, working=False)}
        self.agent.cell = lambda s,p: (p not in nodes, nodes.get(p), False)
        pos = (48, 0)
        for _ in range(4):
            action, args, pos, _ = self.agent.production_errand(self.state, pos, job)
            self.assertEqual(action, "move.step")
            self.assertLessEqual(abs(pos[0]) + abs(pos[1]), 48)
            self.assertIn("就近采集", self.agent.reason)
        self.assertEqual(self.agent.production_errand(self.state, pos, job)[:2],
                         ("work.gather", dict(x=45, y=2, generation=1)))

    def test_blocked_production_return_keeps_last_slot_then_retries(self):
        job = dict(venue_id="center", wake_at="2026-12-28T16:30:00Z")
        self.state["inventory_capacity"] = 1
        self.agent.cell = lambda s, p: (False, None, False)
        def plan():
            return self.agent.production_errand(self.state, (16, 0), job)
        self.assertEqual(plan(), (None, {}, None, 5))
        self.agent.cell = lambda s, p: (True, None, False)
        self.assertEqual(plan()[:2], ("move.step", dict(dx=-1, dy=0)))
        self.state["location"]["tower_id"] = "center"
        self.assertIsNone(self.agent.production_errand(self.state, (14, 0), job))

    def test_production_errand_limits(self):
        job = dict(venue_id="center", wake_at="2026-12-28T16:30:00Z")
        self.agent.cell = lambda s,p: (p != (19,0), dict(x=19,y=0,generation=1,item="wood",
                                                       working=False) if p == (19,0) else None, False)
        def plan(x):
            return self.agent.production_errand(self.state, (x,0), job)
        self.assertEqual(plan(18)[0], "work.gather")
        self.assertIsNone(plan(49))
        self.state["inventory_capacity"] = 1
        self.assertEqual(plan(18)[1], dict(dx=-1, dy=0))
        self.state["inventory_capacity"] = 2
        job["wake_at"] = "2026-12-28T16:00:00Z"
        self.assertEqual(plan(18)[1], dict(dx=-1, dy=0))
        self.agent.scopes.clear()
        self.assertIsNone(plan(18))

    def test_construction_wait_then_takeover(self):
        self.state["work"] = dict(type="home.assist", finish_at_ms=2000000000000)
        self.client.game.side_effect = [self.control, self.state, dict(control=dict(mode="human"))]
        self.assertEqual(self.agent.tick(), 15)
        with self.assertRaises(Failure) as error:
            self.agent.tick()
        self.assertEqual(error.exception.code, "CONTROL_LOST")
        self.assertEqual(self.client.game.call_count, 3)

    def test_harvest_to_sale_via_tick(self):
        self.control["control"]["budget"] = self.agent.budget
        self.state.update(resident_id="alice", residence=dict(owner="alice"),
                          fields=[dict(x=201, y=1, wet=True, plant=dict(status="ready", crop=0))])
        bench = dict(venue_id="center", jobs=[], recipes=[
            dict(item="rice", ingredient="crop:0", quantity=1, minutes=5)])
        prices = {"crop:0": 16, "rice": 19}
        writes = []

        def game(path, body=None):
            if path == "game/control":
                return self.control
            if path == "game/state":
                return self.state
            if path == "game/tasks":
                return dict(tasks=[])
            if path == "game/livestock":
                return dict(self.herd, catalog=[], revision=self.state["revision"])
            if path == "game/processing":
                return bench
            if path == "game/production":
                return dict(venue_id="center", jobs=[], plans=[])
            if path == "game/market":
                self.assertEqual(self.state["location"].get("tower_id"), "center")
                return dict(market_day="2026-12-28", remaining=100,
                            prices=[dict(item=k, price=v) for k, v in prices.items()],
                            previews=[dict(item=b["item"], batch_id=b["id"], quantity=1,
                                           income=prices[b["item"]]) for b in self.state["inventory"]])
            self.assertEqual(path, "game/action")
            self.assertEqual(body["expected_version"], self.state["revision"])
            self.assertEqual(body["args"]["control_epoch"], 2)
            self.state["revision"] += 1
            writes.append(body)
            return {}

        self.client.game.side_effect = game
        self.agent.tick()
        self.state["inventory"] = [dict(id="paddy", item="crop:0", quantity=1)]
        self.state["fields"][0]["plant"] = None
        self.control["control"]["budget"]["remaining_today"] = 0
        self.agent.tick()
        self.state["location"].update(x=0, y=0, tower_id="center")
        self.agent.tick()
        self.state["inventory"] = []
        bench["jobs"] = [dict(venue_id="center", world_id="world", item="rice", id="abc",
                             status="running", finishes_at="2026-12-28T16:04:00Z")]
        self.assertEqual(self.agent.tick(), 15)
        bench["jobs"][0]["status"] = "ready"
        self.agent.tick()
        bench["jobs"] = []
        self.state["inventory"] = [dict(id="cooked", item="rice", quantity=1)]
        self.agent.tick()
        self.assertEqual([b["type"] for b in writes], ["farm.harvest", "move.teleport",
                         "processing.start", "processing.claim", "market.sell"])
        self.assertEqual(writes[-1]["args"]["batch_id"], "cooked")


class VenueTest(unittest.TestCase):
    def setUp(self):
        self.client = Mock()
        control = dict(mode="agent", client_id="a", epoch=1,
                       budget=dict(single_limit=5, remaining_today=4, available_to_commit=3))
        self.control = dict(client_id="a", control=control)
        self.agent = Agent(self.client, self.control, autonomous=True)
        self.agent.budget = control["budget"]
        self.agent.last_prices = {"wood": 1, "crop:1": 10}
        self.agent.group_sizes = {"wood": 4}
        self.agent.price_day = "2026-12-28"
        self.state = dict(resident_id="alice", location=dict(world_id="w", tower_id="t", x=0, y=0),
                          server_time="2026-12-28T00:00:00Z", revision=5, inventory_capacity=2,
                          inventory=[], wallet=dict(available_coins=200), home=None, residence=None,
                          view_epoch=1, work=None, allowed_actions=["market."+k for k in
                              ("claim", "buy", "bid", "rent", "list")])
        self.order = dict(seller_id="bob", order_id="o", order_version=2, item="wood", quantity=8,
                          kind="fixed", price=2, leading=False, lot_count=2, ends_at_ms=1798416060000)
        self.venue = dict(venue_id="t", world_id="w", server_time=self.state["server_time"], revision=5,
                          orders=[self.order], claims=[], slots=[], active_slots=0, slot_limit=3,
                          fee_bp=300, rent_coins=3, commitments=dict(occupied_slots=[], leading_until_ms=None))

    def trade(self):
        return self.agent.venue_trade(self.state, self.venue, {"wood": 8})

    def test_purchase_bounds(self):
        self.assertEqual(self.trade()[1]["max_coins"], 2)
        self.assertIsNone(self.agent.venue_trade(self.state, self.venue, {"wood": 8}, cash_floor=199))
        for key, value in [("price", 3), ("lot_count", 3), ("seller_id", "alice"), ("quantity", 9)]:
            old = self.order[key]
            self.order[key] = value
            self.assertIsNone(self.trade(), key)
            self.order[key] = old
        self.agent.budget["available_to_commit"] = 1
        self.assertIsNone(self.trade())
        self.venue["revision"] += 1
        self.assertIsNone(self.trade()[0])

    def test_purchase_claim_and_race(self):
        self.state["wallet"]["available_coins"] = 252
        writes = []
        def game(path, body=None):
            if path == "game/control":
                return self.control
            if path == "game/state":
                return self.state
            if path == "game/tasks":
                return dict(tasks=[])
            if path == "game/market":
                return dict(market_day=self.agent.price_day, remaining=20, previews=[],
                            prices=[dict(item="wood", price=1, group_size=4)])
            if path == "game/market/venues/t?limit=50":
                return self.venue
            self.assertEqual(path, "game/action")
            self.assertEqual(body["args"]["venue_id"], "t")
            writes.append(body["type"])
            if len(writes) == 1:
                raise Failure(409, "ORDER_CLOSED")
            return dict(result=dict(batch_id="new"))
        self.client.game.side_effect = game
        self.agent.tick()
        self.agent.tick()
        self.assertEqual(writes, ["market.buy"])
        self.agent.trade_after = 0
        self.order.update(order_id="replacement", lot_count=1)
        self.agent.tick()
        self.venue["orders"] = []
        self.venue["claims"] = [dict(order_id="replacement", status="sold", item="wood",
                                    lots=[dict(batch_id="old", quantity=8, expires_at=None)])]
        self.agent.tick()
        self.assertEqual(writes, ["market.buy", "market.buy", "market.claim"])

    def test_auction_wait_and_no_rebid_after_restart(self):
        self.order.update(kind="auction", min_bid=2, has_bid=False)
        self.assertEqual(self.trade()[0], "market.bid")
        self.order["has_bid"] = True
        self.venue["commitments"]["leading_until_ms"] = self.order["ends_at_ms"]
        self.assertIsNone(self.trade()[0])
        self.venue["commitments"]["leading_until_ms"] = None
        self.assertIsNone(self.trade())
        self.order.update(has_bid=False, ends_at_ms=self.order["ends_at_ms"] + 180000)
        self.assertIsNone(self.trade())

    def test_recover_delivery_after_restart(self):
        self.agent.towers = [dict(id="east", x=2500, y=2500)]
        self.state["cooldowns"] = dict(tower_ready_at="2026-12-28T01:00:00Z")
        self.agent.pickups = [dict(id="o", kind="market_pickup", venue_id="east", details={})]
        fresh = self.agent.recover_pickup(self.state, (0, 0), "t", 0)
        self.assertEqual(fresh[:2], ("move.teleport", dict(mode="tower", target_id="east")))
        self.state["location"].pop("tower_id")
        self.assertIsNone(self.agent.recover_pickup(self.state, (0, 0), None, 1))
        self.state["location"]["tower_id"] = "east"
        self.assertIsNone(self.agent.recover_pickup(self.state, (2500, 2500), "east", 2))
        self.agent.pickups = [dict(id="c", kind="commission", venue_id="east", details=dict(lots=2))]
        self.state["inventory"] = [dict(item="wood", quantity=1)]
        self.assertIsNone(self.agent.recover_pickup(self.state, (2500, 2500), "east", 3))
        self.state["inventory"].clear()
        claim = self.agent.recover_pickup(self.state, (2500, 2500), "east", 4)
        self.assertEqual(claim[:2], ("commission.claim", dict(id="c")))
        self.agent.pickups[0]["details"]["expires_at"] = self.state["server_time"]
        self.assertIsNone(self.agent.recover_pickup(self.state, (2500, 2500), "east", 5))

    def test_list_fee_expiry_and_return(self):
        batch = dict(item="crop:1", quantity=2, id="new", expires_at="2026-12-28T00:20:00Z")
        self.state["inventory"] = [batch]
        self.order.update(item="crop:1", quantity=2, price=30)
        def listing():
            return self.agent.venue_listing(self.state, self.venue, {})
        self.assertEqual(listing()[0], "market.rent")
        self.agent.budget.clear()
        self.assertIsNone(listing())
        self.venue["slots"] = [dict(slot_id="s", expires_at="2026-12-28T02:00:00Z")]
        self.assertEqual(listing()[1]["price"], 29)
        self.venue["commitments"]["occupied_slots"] = ["s"]
        self.assertIsNone(listing())
        self.venue["commitments"]["occupied_slots"] = []
        self.venue.update(kind="village", member=False, paused=False, stall_capacity=3, orders=[], slots=[])
        self.assertIsNone(listing())
        self.venue["member"] = True
        self.assertEqual(listing()[1]["kind"], "auction")
        batch["expires_at"] = "2026-12-28T00:05:00Z"
        self.assertIsNone(listing())
        batch["expires_at"] = None
        self.venue["claims"] = [dict(order_id="return", status="expired", item="crop:1",
                                    lots=[dict(batch_id="old", quantity=2, expires_at=None)])]
        decision = self.trade()
        self.agent.pending_action = (self.agent.action_body(self.state, *decision[:2]), *decision[1:])
        self.client.game.return_value = dict(result=dict(batch_id="new"))
        self.agent.send_pending(self.state)
        self.venue["claims"].clear()
        self.assertIsNone(listing())


if __name__ == "__main__":
    unittest.main()
