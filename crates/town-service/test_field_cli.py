import io
import unittest
from contextlib import redirect_stdout
from unittest.mock import patch

import town_agent as town


class ExitTests(unittest.TestCase):
    def run_agent(self, args, failure=None):
        argv = ['agent', '--game', 'http://127.0.0.1:9372', '--account', 'http://127.0.0.1:9370', *args]
        output = io.StringIO()
        with patch.dict('os.environ', TOWN_AGENT_KEY='fixture'), patch('sys.argv', argv), \
                patch.object(town, 'Client') as client, patch.object(town, 'Agent') as agent, \
                redirect_stdout(output):
            client.return_value.game.return_value = dict(client_id='test', control=dict(mode='agent',client_id='test',lease_active=True))
            def tick():
                if failure:
                    raise failure
                agent.return_value.field_task.status = 'done'
                return 0
            agent.return_value.tick.side_effect = tick
            result = town.main()
            agent.return_value.tick.assert_called_once()
            return result, output.getvalue()

    def test_takeover_does_not_signal_arrival(self):
        for args in (['--navigate','1','2'], ['--gather-area','1','2','3','4','--wood','2']):
            code, message = self.run_agent(args, town.Failure(409,'CONTROL_LOST'))
            self.assertEqual(code, 2)
            self.assertIn('未确认完成', message)

    def test_normal_stop_for_background_agent(self):
        self.assertEqual(self.run_agent([], town.Failure(409,'CONTROL_LOST'))[0], 0)

    def test_interrupt_is_not_success(self):
        self.assertEqual(self.run_agent(['--navigate','0','1'], KeyboardInterrupt())[0], 130)

    def test_completed_trip_is_success(self):
        self.assertEqual(self.run_agent(['--navigate','0','1'])[0], 0)


class FieldRecoveryTests(unittest.TestCase):
    def setUp(self):
        self.task = town.FieldTask((1, 2))
        self.agent = type('Resident', (), {'reason': ''})()

    def reject(self, code='VERSION_CONFLICT', target=(1, 2)):
        self.task.rejected(self.agent, 'move.step', code, target)

    def test_three_repeated_failures_stop_and_remain_terminal(self):
        self.reject()
        self.reject()
        self.assertIsNone(self.task.status)
        self.reject()
        self.assertEqual(self.task.status, 'stopped')
        self.assertIn('VERSION_CONFLICT', self.agent.reason)
        self.assertIsNone(self.task.plan(self.agent, {}, (1, 2))[0])
        self.assertEqual(self.task.status, 'stopped')

    def test_different_targets_and_success_break_streak(self):
        self.reject()
        self.reject()
        self.reject(target=(2, 2))
        self.reject(target=(2, 2))
        self.task.accepted()
        self.reject(target=(2, 2))
        self.assertIsNone(self.task.status)
        self.assertEqual(self.task.rejection_count, 1)

    def test_cooldown_is_not_a_planning_failure(self):
        for _ in range(6):
            self.reject('COOLDOWN')
        self.assertIsNone(self.task.status)
        self.assertEqual(self.task.rejection_count, 0)

    def test_world_change_stops_before_arrival(self):
        self.task.world = 'bay'
        self.task.plan(self.agent, {'location': {'world_id': 'other'}}, (1, 2))
        self.assertEqual(self.task.status, 'stopped')
