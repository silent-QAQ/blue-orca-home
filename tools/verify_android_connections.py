"""Exercise M1-01 on an explicitly selected disposable emulator with an empty provider list."""
import argparse
import re
import secrets
import sqlite3
import subprocess
from xml.etree import ElementTree

PACKAGE = 'com.blueorca.home'
DB = 'files/blue-orca-home/orca.sqlite3'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--adb', default='adb')
    parser.add_argument('--serial', required=True)
    args = parser.parse_args()
    name = 'OrcaTest' + secrets.token_hex(4)
    marker = ('Mock' + secrets.token_hex(14)).encode()

    def adb(*parts):
        return subprocess.check_output([args.adb, '-s', args.serial, *parts], timeout=35)

    def shell(*parts):
        return adb('shell', *parts).decode().strip()

    def dump():
        raw = adb('exec-out', 'uiautomator', 'dump', '/dev/tty')
        assert marker not in raw, 'unmasked test value in UI'
        start, end = raw.find(b'<hierarchy'), raw.rfind(b'</hierarchy>')
        if start < 0 or end < start:
            return []
        return [n for n in ElementTree.fromstring(raw[start:end + 12]).iter('node') if n.get('package') == PACKAGE]

    def page(label):
        for _ in range(3):
            nodes = dump()
            if any(n.get('text') == label for n in nodes):
                return nodes
        raise AssertionError('Missing control: ' + label)

    def tap(node):
        x, y, right, bottom = map(int, re.findall(r'\d+', node.get('bounds')))
        shell('input', 'tap', str((x + right) // 2), str((y + bottom) // 2))

    def click(nodes, text):
        tap(next(n for n in nodes if n.get('text') == text))

    def field(nodes, index, value):
        node = [n for n in nodes if n.get('class') == 'android.widget.EditText'][index]
        assert (node.get('password') == 'true') == (index == 3)
        tap(node)
        shell('input', 'keyevent', '123')
        shell('input', 'text', value)
        if 'mInputShown=true' in shell('dumpsys', 'input_method'):
            shell('input', 'keyevent', '4')
        # A focused Compose cursor prevents UIAutomator on API 28 from reaching idle.
        target = 4 if any(n.get('text') == '编辑连接' for n in nodes) else 5
        shell('input', 'keyevent', *(['61'] * (target - index)))

    def data():
        files = shell('run-as', PACKAGE, 'ls', 'files/blue-orca-home').split()
        assert 'orca.sqlite3' in files
        for f in files:
            if f.startswith('orca.sqlite3'):
                blob = adb('exec-out', 'run-as', PACKAGE, 'cat', 'files/blue-orca-home/' + f)
                assert marker not in blob
                if f == 'orca.sqlite3':
                    raw = blob
        assert raw.startswith(b'SQLite format 3\x00')
        # Every app operation closes the last writer. Read a private in-memory copy only.
        assert 'orca.sqlite3-wal' not in files
        con = sqlite3.connect(':memory:')
        try:
            con.deserialize(raw[:18] + b'\x01\x01' + raw[20:])
            assert con.execute('PRAGMA user_version').fetchone() == (2,)
            return con.execute('SELECT name,enabled,revision,api_key_cipher FROM providers').fetchall()
        finally:
            con.close()

    def logs():
        pid = shell('pidof', PACKAGE)
        assert pid.isdecimal()
        assert marker not in adb('exec-out', 'logcat', '-d', '--pid=' + pid)

    def save():
        nodes = dump()
        if not any(n.get('text') == '保存连接' for n in nodes):
            shell('input', 'swipe', '510', '993', '510', '349', '300')
        click(page('保存连接'), '保存连接')
        return page('编辑')

    def restart():
        shell('am', 'force-stop', PACKAGE)
        shell('am', 'start', '-W', '-n', PACKAGE + '/.MainActivity')
        click(page('模型连接'), '模型连接')

    if not __debug__ or not args.serial.startswith('emulator-') or shell('wm', 'size') != 'Physical size: 720x1280':
        raise RuntimeError('Only use a 720x1280 test emulator with assertions enabled')
    if data():
        raise RuntimeError('Requires an empty provider list')
    restart()
    click(page('还没有模型连接'), '新增连接')
    form = page('连接名称')
    field(form, 0, name)
    field(page('服务地址'), 1, 'https://example.invalid/v1')
    field(page('API 密钥（可选）'), 3, marker.decode())
    nodes = save()
    [(saved, enabled, rev, blob)] = data()
    assert (saved, enabled, rev) == (name, 1, 1)
    assert len(blob) == len(marker) + 29 and blob[0] == 1
    logs()
    print('create, encrypted envelope, masked field and database/log checks passed', flush=True)
    restart()
    click(page(name), '编辑')
    form = page('密钥可用，留空保留')
    field(form, 0, 'Edited')
    nodes = save()
    assert data() == [(name + 'Edited', 1, 2, blob)]
    click(nodes, '停用')
    click(page('启用'), '启用')
    nodes = page('停用')
    assert data() == [(name + 'Edited', 1, 4, blob)]
    print('cold start, decryption, blank edit and disable/enable passed', flush=True)
    click(nodes, '编辑')
    form = page('密钥可用，留空保留')
    field(form, 1, '/new')
    nodes = page('地址或协议已修改，请重新输入密钥或勾选清除。')
    assert data() == [(name + 'Edited', 1, 4, blob)]
    tap(next(n for n in nodes if n.get('checkable') == 'true' and n.get('checked') == 'false'))
    nodes = save()
    assert data() == [(name + 'Edited', 1, 5, None)]
    assert any(n.get('text') == '未设置密钥' for n in nodes)
    click(nodes, '删除')
    click(page('确认删除'), '确认删除')
    page('还没有模型连接')
    assert data() == []
    logs()
    print('address change guard, explicit clear, confirmed delete and logs passed')


if __name__ == '__main__':
    main()
