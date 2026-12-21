"""Explicitly selected Android device only. No installation or launch without --install."""

import argparse
from pathlib import Path
import re
import subprocess
import sys
from xml.etree import ElementTree

from check_android_target import inspect_apk

PACKAGE = 'com.blueorca.home'


def check_page(xml, version):
    start = xml.find('<hierarchy')
    end = xml.rfind('</hierarchy>')
    if start < 0 or end <= start:
        raise ValueError('无法获取前台页面，请解锁模拟器并将应用切到前台')
    tree = ElementTree.fromstring(xml[start:end + len('</hierarchy>')])
    labels = [node.get(key, '') for node in tree.iter('node')
              if node.get('package') == PACKAGE for key in ('text', 'content-desc')]
    if not labels:
        raise ValueError('前台未检测到大肥鱼之家')
    pattern = r'(?<![0-9.])' + re.escape(version) + r'(?![0-9a-zA-Z.+-])'
    if not any(re.search(pattern, label) for label in labels):
        raise ValueError(f'未找到版本 {version}，请查看应用是否加载成功，或用 --verify 重新检查')


def main():
    parser = argparse.ArgumentParser(description='雷电模拟器兼容性与首页验收。默认只读取设备属性。')
    parser.add_argument('apk', type=Path)
    parser.add_argument('--serial', required=True, help='adb devices 中选定的设备序列号')
    parser.add_argument('--adb', default='adb', help='adb 可执行文件路径')
    parser.add_argument('--cli', type=Path, default=Path(__file__).resolve().parents[1] / 'target/release/orca.exe')
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument('--install', action='store_true', help='安装或覆盖调试包，启动应用并检查版本')
    actions.add_argument('--verify', action='store_true', help='仅核对当前前台应用的版本')
    args = parser.parse_args()

    def adb(*argv):
        result = subprocess.run([args.adb, '-s', args.serial, *argv], capture_output=True,
                                timeout=55, encoding='utf-8', errors='replace')
        if result.returncode:
            raise ValueError(result.stderr.strip() or f'adb {argv[0]} 执行失败')
        return result.stdout.strip()

    abis = inspect_apk(args.apk)
    api = int(adb('shell', 'getprop', 'ro.build.version.sdk'))
    supported = adb('shell', 'getprop', 'ro.product.cpu.abilist').split(',')
    match = next((abi for abi in supported if abi in abis), None)
    if api < 26 or match is None:
        raise ValueError(f'实例不兼容：API {api}，架构 {supported}；需要 API 26+ 和 {abis} 之一')
    print(f'{args.serial}: API {api}, {match}')
    if not (args.install or args.verify):
        return
    cli = subprocess.check_output([args.cli, '--version'], text=True, timeout=5).strip()
    if not re.fullmatch(r'orca [0-9]+\.[0-9]+\.[0-9]+(?:[-+][\w.+-]+)?', cli):
        raise ValueError('无法识别桌面版本')
    if args.install:
        result = adb('install', '-r', str(args.apk.resolve(strict=True)))
        if 'Success' not in result.splitlines():
            raise ValueError(result or '安装失败')
        launch = adb('shell', 'am', 'start', '-W', '-n', PACKAGE + '/.MainActivity')
        if 'Status: ok' not in launch:
            raise ValueError('启动失败，请检查应用入口与模拟器系统版本')
    check_page(adb('exec-out', 'uiautomator', 'dump', '/dev/tty'), cli.split()[1])
    print('已在应用前台页面找到与桌面一致的版本：', cli)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, ElementTree.ParseError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
