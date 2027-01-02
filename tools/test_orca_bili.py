import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import unittest
import tempfile
import os
from unittest.mock import patch


SCRIPT = Path(__file__).with_name('orca-bili.py')
SPEC = importlib.util.spec_from_file_location('orca_bili', SCRIPT)
ADAPTER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ADAPTER)


class AdapterTests(unittest.TestCase):
    def test_mcp_initialize_and_catalog(self):
        requests = [
            {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {}},
            {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list', 'params': {}},
        ]
        proc = subprocess.run([sys.executable, '-I', '-X', 'utf8', str(SCRIPT), '--mcp'],
                              input=''.join(json.dumps(r) + '\n' for r in requests),
                              capture_output=True, text=True, encoding='utf-8', timeout=10)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        replies = [json.loads(line) for line in proc.stdout.splitlines()]
        self.assertEqual(replies[0]['result']['protocolVersion'], '2024-11-05')
        self.assertEqual({tool['name'] for tool in replies[1]['result']['tools']},
                         {'bili_run', 'bili_job', 'bili_catalog'})

    def test_readiness_rejects_missing_cli_schema(self):
        proc = subprocess.CompletedProcess([], 1, b'', b'internal diagnostics')
        with patch.object(ADAPTER, 'cli', return_value=proc):
            with self.assertRaisesRegex(ValueError, 'bili schema') as failure:
                ADAPTER.installed_schema()
            self.assertNotIn('internal diagnostics', str(failure.exception))

    def test_adapter_schema_is_valid_for_agent_validator(self):
        for tool in ADAPTER.TOOLS:
            schema = tool['inputSchema']
            self.assertEqual(schema['type'], 'object')
            self.assertFalse(schema['additionalProperties'])
            self.assertLessEqual(len(schema['properties']), 16)
            for field in schema['properties'].values():
                self.assertIn(field['type'], ('string', 'integer', 'number', 'boolean'))

    def test_catalog_uses_installed_schema_and_pages_it(self):
        commands = [{'command': f'bili video item{i}'} for i in range(180)]
        result = {'ok': True, 'data': {'version': 'test', 'commands': commands}}
        with patch.object(ADAPTER, 'cli', return_value=type('Proc', (), {
                'stdout': json.dumps(result).encode(), 'returncode': 0})()):
            for prefix in ('', 'video'):
                text = ''
                while True:
                    part = ADAPTER.call('bili_catalog', {'prefix': prefix, 'offset': len(text)})
                    self.assertTrue(part['text'])
                    text += part['text']
                    if part['next_offset'] is None:
                        break
                    self.assertEqual(part['next_offset'], len(text))
                self.assertEqual(len(text), part['total_chars'])
                self.assertEqual(json.loads(text), commands if prefix else [c['command'][5:] for c in commands])

    def test_long_write_is_submitted_once_and_receipt_is_paged(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(ADAPTER, 'ROOT', Path(tmp)):
            with patch.object(ADAPTER.subprocess, 'Popen') as spawn:
                spawn.return_value.wait.side_effect = subprocess.TimeoutExpired('worker', 4)
                args = {'arguments': '["dynamic","post","--file","-","--dry-run"]', 'stdin': '中文测试'}
                result = ADAPTER.call('bili_run', args)
                self.assertEqual(result['state'], 'running')
                with self.assertRaises(ValueError):
                    ADAPTER.call('bili_run', args)
                spawn.assert_called_once()
            job = result['job']
            folder = ADAPTER.job_dir(job)
            payload = {'ok': False, 'error': {'message': '测' * 5000}}
            with patch.object(ADAPTER, 'cli', return_value=subprocess.CompletedProcess([], 1, json.dumps(payload).encode())) as run:
                ADAPTER.worker(job)
                run.assert_called_once_with(json.loads(args['arguments']), args['stdin'])
            self.assertFalse((folder / 'request.json').exists())
            self.assertFalse((Path(tmp) / 'active').exists())
            first = ADAPTER.call('bili_job', {'job': job})
            second = ADAPTER.call('bili_job', {'job': job, 'offset': first['next_offset']})
            self.assertFalse(first['ok'])
            self.assertEqual(json.loads(first['text'] + second['text']), payload)

    @unittest.skipUnless(importlib.util.find_spec('bili_cli'), 'requires bili-agent')
    def test_real_cli_and_termux_bridge(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            config = root / '.config/orca-linux-bridge.json'
            config.parent.mkdir()
            config.write_text(json.dumps({'argv': [sys.executable, str(SCRIPT.resolve()), '--mcp', '--check-ready'],
                                          'allow': [t['name'] for t in ADAPTER.TOOLS]}))
            def invoke(script, **req):
                raw = subprocess.check_output([sys.executable, '-I', str(script), '--check-ready'], timeout=26,
                    input=json.dumps(req).encode() + b'\n', env=dict(os.environ, HOME=tmp, USERPROFILE=tmp,
                    BILI_CLI_HOME=tmp, BILI_CLI_STATE_DIR=tmp))
                self.assertLessEqual(len(raw), 32768)
                return json.loads(raw)['result']
            for script in (SCRIPT, SCRIPT.with_name('orca-linux-bridge.py')):
                rev = invoke(script, method='list_tools')['revision']
                def tool(name, **args):
                    reply = invoke(script, method='call_tool', revision=rev, name=name, args=args)
                    self.assertFalse(reply['isError'], reply)
                    return json.loads(reply['content'][0]['text'])
                names = json.loads(tool('bili_catalog')['text'])
                self.assertIn('upload video', names)
                self.assertIn('video watch', names)
                print(script.name, len(names), 'commands')
                receipt = tool('bili_run', arguments='["schema"]')
                self.assertEqual(receipt['state'], 'finished')
                self.assertTrue(receipt['ok'])
                follow = tool('bili_job', job=receipt['job'], offset=receipt['next_offset'])
                self.assertEqual(follow['offset'], receipt['next_offset'])

    def test_untrusted_state_changes_do_not_run_commands(self):
        with self.assertRaises(ValueError):
            ADAPTER.call('bili_run', {'arguments': '["skills","install"]'})
        with self.assertRaises(ValueError):
            ADAPTER.job_dir('../other')


if __name__ == '__main__':
    unittest.main()
