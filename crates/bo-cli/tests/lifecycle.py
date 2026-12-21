"""Run with Python 3 and a path to the built orca executable."""

import http.client
import json
import os
from pathlib import Path
import signal
import socket
import subprocess as sp
import sys
from tempfile import TemporaryDirectory


def console(client, iteration, data):
    origin = f'http://127.0.0.1:{client.port}'
    headers = {'Origin': origin, 'Content-Type': 'application/json'}
    key = 'synthetic-key-2026'
    password = 'local-test-only'

    def post(route, obj, expected=200, custom=None):
        client.request('POST', '/api/' + route, json.dumps(obj), headers | (custom or {}))
        response = client.getresponse()
        raw = response.read()
        assert response.status == expected, (route, response.status)
        assert key.encode() not in raw and password.encode() not in raw
        return json.loads(raw), response

    for path, marker in [('/', '大肥鱼之家'), ('/console.js', 'getReader'), ('/console.css', '#composer')]:
        client.request('GET', path)
        r = client.getresponse()
        assert r.status == 200 and marker.encode() in r.read()
        assert "frame-ancestors 'none'" in r.getheader('Content-Security-Policy')
    post('command', {'op': 'snapshot'}, 401)
    post('command', {'op': 'snapshot'}, 403, {'Origin': 'https://example.invalid'})
    post('command', {'op': 'snapshot'}, 403, {'Host': 'example.invalid'})
    login, response = post('unlock', {'password': password, 'create': iteration == 0})
    cookie = response.getheader('Set-Cookie')
    assert 'HttpOnly' in cookie and 'SameSite=Strict' in cookie
    headers['Cookie'] = cookie.split(';')[0]
    post('command', {'op': 'snapshot'}, 401)
    headers['X-Orca-Session'] = login['session']
    post('command', {'op': 'unsupported'}, 400)
    config = dict(op='save', id='local', name='本机', revision=0, base_url='http://127.0.0.1:1/v1',
                  enabled=True, timeout_seconds=5, key=key, clear=False)
    if iteration == 0:
        post('connections', config)
        model, _ = post('command', {'op': 'put_model', 'provider_id': 'local', 'name': 'test'})
        post('command', {'op': 'bind', 'purpose': 'chat', 'model_id': model['id']})
    snapshot, _ = post('command', {'op': 'snapshot'})
    assert snapshot['models'][0]['id'] == snapshot['bindings']['chat']
    items, _ = post('connections', {'op': 'list'})
    assert items[0]['has_key'] and items[0]['revision'] == 1
    if iteration == 1:
        post('connections', config | dict(key='', revision=1, base_url='https://example.invalid'), 400)
        post('connections', config | dict(key='', revision=1, clear=True))
        items, _ = post('connections', {'op': 'list'})
        assert not items[0]['has_key']
    post('logout', {})
    post('command', {'op': 'snapshot'}, 401)
    for path in data.iterdir():
        if path.is_file():
            raw = path.read_bytes()
            assert key.encode() not in raw and password.encode() not in raw


binary = Path(sys.argv[1]).resolve(strict=True)
version = sp.check_output([binary, '--version'], text=True).strip().split()[1]
flags = sp.CREATE_NEW_PROCESS_GROUP if os.name == 'nt' else 0
stop = signal.CTRL_BREAK_EVENT if os.name == 'nt' else signal.SIGINT
with socket.socket() as probe:
    probe.bind(('127.0.0.1', 0))
    port = probe.getsockname()[1]

with TemporaryDirectory() as temp:
    data = Path(temp) / '测试 data' / 'orca'
    marker = data / 'marker'
    cmd = [binary, 'serve', '--port', str(port), '--data', data]
    for iteration in range(2):
        server = sp.Popen(cmd, stdout=sp.PIPE, creationflags=flags, cwd=temp)
        try:
            assert f'127.0.0.1:{port}'.encode() in server.stdout.readline()
            assert data.is_dir()
            if iteration == 0:
                marker.write_bytes(b'keep')
                conflict = sp.run(cmd, capture_output=True, timeout=5)
                assert conflict.returncode != 0 and b'--port' in conflict.stderr, conflict
            assert marker.read_bytes() == b'keep'
            client = http.client.HTTPConnection('127.0.0.1', port, timeout=5)
            try:
                client.request('GET', '/api/status')
                response = client.getresponse()
                assert response.status == 200
                assert json.load(response) == {'version': version, 'ready': True}
                console(client, iteration, data)
            finally:
                client.close()
            server.send_signal(stop)
            assert server.wait(timeout=5) == 0
            print(f'pass {iteration + 1}: {version}, port {port}, clean exit')
        finally:
            if server.poll() is None:
                server.kill()
                server.wait(timeout=5)
