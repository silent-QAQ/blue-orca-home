"""Offline preflight for the Blue Orca APK. Never opens a device connection."""

import argparse
from pathlib import Path
from zipfile import BadZipFile, ZipFile

# ELF class and machine (little-endian Android targets).
TARGETS = {'x86': (1, 3), 'x86_64': (2, 62), 'arm64-v8a': (2, 183),
           'armeabi-v7a': (1, 40)}


def inspect_apk(path):
    with ZipFile(path) as apk:
        files = set(apk.namelist())
        if not {'AndroidManifest.xml', 'classes.dex'} <= files:
            raise ValueError('缺少 Android 清单或应用代码')
        abis = sorted({p.split('/')[1] for p in files
                       if p.startswith('lib/') and p.endswith('.so') and p.count('/') == 2})
        if not abis:
            raise ValueError('APK 未包含原生库')
        for abi in abis:
            for lib in ('libbo_core.so', 'libjnidispatch.so'):
                name = f'lib/{abi}/{lib}'
                if name not in files:
                    raise ValueError(f'缺少 {name}，该架构无法调用核心')
                with apk.open(name) as stream:
                    header = stream.read(20)
                if (len(header) != 20 or header[:4] != b'\x7fELF' or header[5] != 1
                        or (header[4], int.from_bytes(header[18:20], 'little')) != TARGETS.get(abi)):
                    raise ValueError(f'{name} 的 ELF 架构与目录不一致')
        return abis


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('apk', type=Path)
    parser.add_argument('--abis', help='模拟器 ro.product.cpu.abilist 的值，逗号分隔')
    args = parser.parse_args()
    try:
        available = inspect_apk(args.apk)
    except (OSError, BadZipFile, ValueError) as error:
        parser.error(str(error))
    print('Rust + JNA:', ', '.join(available))
    if args.abis is not None:
        match = next((x.strip() for x in args.abis.split(',') if x.strip() in available), None)
        if not match:
            parser.error('没有匹配的架构，请切换模拟器实例或为目标架构重新构建')
        print('匹配架构:', match)


if __name__ == '__main__':
    main()
