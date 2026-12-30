"""Use ORCA_TEST_GREET to also test the official Harness greet.ts tutorial."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class BridgeTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.config = self.root / '.config/orca-linux-bridge.json'
        self.config.parent.mkdir()

    def request(self, method, **params):
        script = Path(__file__).with_name('orca-linux-bridge.py')
        payload = json.dumps(dict(method=method, **params)).encode() + b'\n'
        return json.loads(subprocess.check_output(
            [sys.executable, script], input=payload, timeout=10,
            env=dict(os.environ, HOME=str(self.root), USERPROFILE=str(self.root))))

    def test_mcp(self):
        server = self.root / 'server.py'
        server.write_text('''import sys, json
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req:
        continue
    if req['method'] == 'initialize':
        result = {'protocolVersion': '2024-11-05'}
    elif req['method'] == 'tools/list':
        if 'cursor' in req['params']:
            result = {'tools': [{'name': 'echo', 'inputSchema': {'type':'object'}}]}
        else:
            result = {'tools': [{'name': 'blocked'}], 'nextCursor': 'second'}
    else:
        result = {'content': [{'type':'text','text':req['params']['arguments']['text']}]}
    print(json.dumps(dict(jsonrpc='2.0', id=req['id'], result=result)), flush=True)
''', encoding='utf8')
        self.config.write_text(json.dumps({'argv': [sys.executable, str(server)], 'allow': ['echo']}))
        data = self.request('list_tools')['result']
        self.assertEqual([item['name'] for item in data['tools']], ['echo'])
        params = dict(name='echo', args={'text': 'hello'}, revision=data['revision'])
        self.assertEqual(self.request('call_tool', **params)['result']['content'][0]['text'], 'hello')
        self.assertIn('error', self.request('call_tool', name='blocked', args={}))
        self.config.write_text(self.config.read_text() + ' ')
        self.assertIn('error', self.request('call_tool', **params))

    @unittest.skipUnless(os.getenv('ORCA_TEST_GREET'), 'provide the official greet.ts')
    def test_harness(self):
        self.config.write_text(json.dumps({'plugins': [{'path': os.environ['ORCA_TEST_GREET']}], 'allow': ['greet']}))
        revision = self.request('list_tools')['result']['revision']
        result = self.request('call_tool', name='greet', args={'name': 'Ada'}, revision=revision)
        self.assertEqual(result['result']['content'][0]['text'], 'Hello, Ada!')
        self.assertIn('error', self.request('call_tool', name='greet', args={}))
        plugin = self.root / 'dependent.mjs'
        plugin.write_text('export const inject=["session"];export function apply(){}')
        self.config.write_text(json.dumps({'plugins': [{'path': str(plugin)}], 'allow': ['greet']}))
        self.assertIn('宿主', self.request('list_tools')['error'])


if __name__ == '__main__':
    unittest.main()
