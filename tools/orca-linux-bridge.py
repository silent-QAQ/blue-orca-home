#!/usr/bin/env python3
"""One-shot bridge from Orca to a locally configured MCP stdio tool server."""
import hashlib
import json
import shutil
import os
from pathlib import Path
import subprocess
import sys

LIMIT = 32768
CONFIG = Path.home() / '.config/orca-linux-bridge.json'


def read(stream):
    line = stream.readline(LIMIT + 1)
    if not line or len(line) > LIMIT or not line.endswith(b'\n'):
        raise ValueError('missing or oversized JSON frame')
    obj = json.loads(line)
    if not isinstance(obj, dict):
        raise ValueError('JSON object expected')
    return obj


def send(stream, obj):
    data = json.dumps(obj, ensure_ascii=False, allow_nan=False).encode() + b'\n'
    if len(data) > LIMIT:
        raise ValueError('result exceeds 32 KiB')
    stream.write(data)
    stream.flush()


def bridge(req):
    method = req.get('method')
    if method not in ('list_tools', 'call_tool'):
        raise ValueError('unsupported method')
    with CONFIG.open('rb') as fp:
        data = fp.read(LIMIT + 1)
    if len(data) > LIMIT:
        raise ValueError('configuration exceeds 32 KiB')
    revision = hashlib.sha256(data)
    cfg = json.loads(data)
    allow = cfg['allow']
    if not isinstance(allow, list) or not 1 <= len(allow) <= 32 or not all(
            isinstance(v, str) and 1 <= len(v) <= 128 for v in allow):
        raise ValueError('invalid bridge configuration')
    if method == 'call_tool' and (req.get('name') not in allow or not isinstance(req.get('args'), dict)):
        raise ValueError('tool is not allowed or arguments are invalid')
    env = {key: os.environ[key] for key in ('HOME', 'PATH', 'PREFIX', 'TMPDIR', 'LANG', 'SystemRoot', 'TEMP', 'USERPROFILE') if key in os.environ}
    if 'plugins' in cfg:
        plugins = cfg['plugins']
        if 'argv' in cfg or not isinstance(plugins, list) or not 1 <= len(plugins) <= 16:
            raise ValueError('expected 1 to 16 local plugin files, without argv')
        node = shutil.which('node')
        if not node:
            raise ValueError('请在 Termux 安装 nodejs-lts')
        for entry in plugins:
            path = Path(entry['path']).expanduser()
            if not path.is_absolute() or path.suffix not in ('.ts', '.mts', '.mjs', '.js', '.cjs'):
                raise ValueError('expected absolute plugin entry file')
            entry['path'] = str(path.resolve(strict=True))
            with path.open('rb') as stream:
                for part in iter(lambda: stream.read(65536), b''):
                    revision.update(part)
        argv = [node, str(Path(__file__).with_name('orca-dsh.mjs'))]
    else:
        argv = cfg['argv']
        if (not isinstance(argv, list) or not argv or not all(isinstance(v, str) for v in argv)
                or not Path(argv[0]).is_absolute()):
            raise ValueError('invalid MCP argv')
    digest = revision.hexdigest()
    if 'revision' in req and req['revision'] != digest:
        raise ValueError('配置或插件已更新，请重新连接')
    with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, env=env) as proc:
        def rpc(rid, name, params):
            send(proc.stdin, {'jsonrpc': '2.0', 'id': rid, 'method': name, 'params': params})
            for _ in range(32):
                obj = read(proc.stdout)
                if obj.get('jsonrpc') != '2.0' or 'method' in obj and 'id' in obj:
                    raise ValueError('unsupported reverse MCP request')
                if 'id' not in obj:
                    continue
                if obj['id'] != rid or 'error' in obj or 'result' not in obj:
                    raise ValueError('MCP request failed')
                return obj['result']
            raise ValueError('MCP reply missing')
        try:
            if 'plugins' in cfg:
                send(proc.stdin, {'plugins': plugins, 'allow': allow, 'request': req})
                response = read(proc.stdout)
                if 'error' in response:
                    raise ValueError(response['error'])
                result = response['result']
                if method == 'list_tools':
                    result['revision'] = digest
                return result
            init = rpc(1, 'initialize', {'protocolVersion': '2024-11-05', 'capabilities': {},
                                          'clientInfo': {'name': 'orca-linux-bridge', 'version': '1.0'}})
            if init.get('protocolVersion') not in ('2024-11-05', '2025-03-26', '2025-06-18', '2025-11-25'):
                raise ValueError('unsupported MCP version')
            send(proc.stdin, {'jsonrpc': '2.0', 'method': 'notifications/initialized'})
            if method == 'call_tool':
                return rpc(2, 'tools/call', {'name': req['name'], 'arguments': req['args']})
            tools = []
            params = {}
            for rid in range(2, 10):
                result = rpc(rid, 'tools/list', params)
                tools.extend(t for t in result['tools'] if t.get('name') in allow)
                cursor = result.get('nextCursor')
                if not cursor:
                    return {'tools': tools, 'revision': digest}
                params = {'cursor': cursor}
            raise ValueError('too many MCP tools pages')
        finally:
            if proc.poll() is None:
                proc.kill()


def main():
    try:
        send(sys.stdout.buffer, {'result': bridge(read(sys.stdin.buffer))})
    except (ValueError, OSError, KeyError, TypeError, AttributeError) as exc:
        send(sys.stdout.buffer, {'error': str(exc)[:300]})


if __name__ == '__main__':
    main()
