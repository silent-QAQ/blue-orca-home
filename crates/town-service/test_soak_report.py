import json
import unittest
from soak_report import activity_windows, report


def sample(at, working=False, balance=200):
    return dict(seconds=at, user='alice', event='sample', position=[0, 1], items={},
                balance=balance, working=working, home=False, weather='sunny')


class ActivityTests(unittest.TestCase):
    def test_waiting_is_not_idle(self):
        v = activity_windows([sample(t, True) for t in range(0, 601, 10)])
        self.assertEqual(v['observed_work_s'], 600)
        self.assertEqual(v['stationary_review'], [])

    def test_gap_breaks_window(self):
        v = activity_windows([sample(t) for t in range(0, 601, 10) if not 240 <= t <= 320])
        self.assertEqual(v['sampling_gaps'], 1)
        self.assertEqual(v['stationary_review'], [])

    def test_idle_episodes_not_samples(self):
        v = activity_windows([sample(t, balance=200 if t < 350 else 201) for t in range(0, 701, 10)])
        self.assertEqual([w['seconds'] for w in v['stationary_review']], [340, 350])

    def test_restart_boundary_is_not_proof_of_new_activity(self):
        events = [sample(0), dict(user='server', event='restart', seconds=5),
                  sample(10, balance=201), sample(20, balance=201)]
        v = report(map(json.dumps, events))['residents']['alice']
        self.assertTrue(v['boundary_change'])
        self.assertIsNone(v['asset_change_delay_s'])
        self.assertFalse(v['summary_seen'])
        self.assertEqual(v['net_coins'], 1)


class RecoveryTests(unittest.TestCase):
    def check_events(self, *events):
        rows = [sample(0), dict(user='server', event='restart', seconds=5), *events]
        return report(map(json.dumps, rows))['residents']['alice']

    def action(self, at, kind='work.gather'):
        return dict(user='alice', seconds=at, event='action', kind=kind)

    def test_new_work_and_sale(self):
        row = self.check_events(sample(10), self.action(12), sample(20, True),
            sample(30, True), dict(sample(40), items={'wood':4}),
            self.action(42, 'market.sell'), sample(50, balance=201))
        self.assertEqual(row['new_gather_gain'], dict(action_s=12, observed_s=40, delay_s=35, items={'wood':4}))
        self.assertEqual(row['new_sale_gain'], dict(action_s=42, sale_times_s=[42], interval_start_s=40, observed_s=50, delay_s=45, coins=1))

    def test_inherited_work_and_spending(self):
        row = self.check_events(sample(10, True), dict(sample(20), items={'stone':4}),
            self.action(22, 'market.sell'), sample(30, balance=190))
        self.assertIsNone(row['new_gather_gain'])
        self.assertIsNone(row['new_sale_gain'])

    def test_gap_and_baseline(self):
        row = self.check_events(self.action(6, 'market.sell'), sample(10, balance=201),
            self.action(11), sample(50, True), dict(sample(60), items={'wood':4}))
        self.assertIsNone(row['new_sale_gain'])
        self.assertIsNone(row['new_gather_gain'])

    def test_no_delayed_credit_for_unrelated_changes(self):
        row = self.check_events(sample(10), self.action(12), sample(20),
            self.action(21, 'market.sell'), sample(30), dict(sample(40, balance=207), items={'wood':2}))
        self.assertIsNone(row['new_gather_gain'])
        self.assertIsNone(row['new_sale_gain'])

    def test_old_job_finishes_before_next_start(self):
        row = self.check_events(sample(10, True), self.action(16),
            dict(sample(20, True), items={'wood':2}),
            dict(sample(30, True), items={'wood':2, 'stone':2}))
        self.assertEqual(row['new_gather_gain']['items'], {'stone':2})
        self.assertEqual(row['new_gather_gain']['observed_s'], 30)


class RestartAccounting(unittest.TestCase):
    def test_windows_and_totals_are_separate(self):
        def event(at, name, **kw):
            return dict(user='alice', seconds=at, event=name, **kw)
        rows = [sample(0), event(1,'action',kind='market.sell'), sample(3,balance=203),
                event(5,'restart'),event(6,'reconnected',delay=.05),sample(7,balance=205),
                event(8,'action',kind='market.sell'),sample(10,balance=209),
                event(11,'summary',verified_sales=2,official_income=7)]
        r=report(map(json.dumps,rows))['residents']['alice']
        self.assertEqual(r['reconnect_s'],.05)
        self.assertEqual(r['post_restart_sales'],1)
        self.assertEqual(r['first_post_restart_sale_s'],8)
        self.assertEqual(r['post_restart_net_coins'],4)
        self.assertEqual(r['official_income_total'],7)
        self.assertEqual(r['verified_sales_total'],2)
        self.assertEqual(r['net_coins'],9)

    def test_missing_evidence_is_not_zero(self):
        r=report([json.dumps(sample(0))])['residents']['alice']
        for key in ('post_restart_sales','post_restart_net_coins','verified_sales_total','official_income_total','reconnect_s'):
            self.assertIsNone(r[key])


class SaleIntervalTests(unittest.TestCase):
    def test_multiple_sales_in_one_sample_are_not_a_single_credit(self):
        events = [sample(0), dict(user='server',event='restart',seconds=5),sample(10),
                  dict(user='alice',event='action',kind='market.sell',seconds=12),
                  dict(user='alice',event='action',kind='market.sell',seconds=12.4),
                  sample(20,balance=204),sample(30,balance=204)]
        v = report(map(json.dumps, events))['residents']['alice']
        self.assertEqual(v['post_restart_sales'], 2)
        self.assertEqual(v['new_sale_gain'], dict(action_s=None, sale_times_s=[12,12.4],
                         interval_start_s=10, observed_s=20, delay_s=15, coins=4))

    def test_sales_before_gap_are_not_carried_forward(self):
        events = [sample(0), dict(user='server',event='restart',seconds=5),sample(10),
                  dict(user='alice',event='action',kind='market.sell',seconds=12),
                  sample(60,balance=202),
                  dict(user='alice',event='action',kind='market.sell',seconds=61),
                  sample(70,balance=203)]
        v = report(map(json.dumps, events))['residents']['alice']
        self.assertEqual(v['new_sale_gain']['sale_times_s'],[61])
        self.assertEqual(v['new_sale_gain']['coins'],1)


class LoadedReviewTests(unittest.TestCase):
    def rows(self):
        for at in range(0, 701, 10):
            yield dict(sample(at, True), items={'wood':16, 'stone':4})
            if at % 60 == 0:
                yield dict(seconds=at+1, user='alice', event='action', kind='work.gather')

    def review(self, rows):
        return report(map(json.dumps,rows))['residents']['alice']['loaded_review']

    def test_working_without_sale_is_one_episode(self):
        window, = self.review(self.rows())
        self.assertEqual((window['seconds'],window['gather_starts'],window['estimated_groups']), (700,12,5))

    def test_sale_restart_gap_and_saving(self):
        for event in [dict(seconds=355,user='alice',event='action',kind='market.sell'),
                      dict(seconds=355,user='server',event='restart')]:
            self.assertEqual(self.review(sorted([*self.rows(),event],key=lambda e:e['seconds'])),[])
        self.assertEqual(self.review(e for e in self.rows() if not 310<=e['seconds']<=340),[])
        self.assertEqual(self.review(dict(e,balance=250) for e in self.rows()),[])
        self.assertEqual(self.review(e for e in self.rows() if e['event']=='sample'),[])

    def test_home_kit_excluded(self):
        self.assertEqual(self.review(dict(e,items={'wood':40,'stone':20}) for e in self.rows()), [])
        for wood,stone in [(40,19),(39,20)]:
            self.assertEqual(len(self.review(dict(e,items={'wood':wood,'stone':stone}) for e in self.rows())),1)

    def test_inventory_drop_splits_loaded_window(self):
        self.assertEqual(self.review(dict(e,items={'wood':19}) if e['seconds']==350 else e for e in self.rows()),[])


class ConcurrentLogTests(unittest.TestCase):
    def test_adjacent_records_and_incomplete_tail(self):
        first = dict(sample(0), reason='literal }{ in text')
        second = dict(sample(1), user='bob')
        lines = ['  ' + json.dumps(first) + json.dumps(second) + '  {',
                 'not json', '{}', json.dumps(sample(10, balance=202))]
        residents = report(lines)['residents']
        self.assertEqual(residents['alice']['net_coins'], 2)
        self.assertEqual(residents['bob']['last_s'], 1)
