"""Package Android CPython from pinned Chaquopy Maven artifacts."""
import hashlib
import tarfile
import json
import io
from pathlib import Path
import subprocess
import sys
import urllib.request
import zipfile

TARGETS = {
    'arm64-v8a': ('aarch64', '399b58d04898f2c7d5f0044e141bdf3818552e538e5f36d06d7fe0bebc298582'),
    'x86_64': ('x86_64', 'a479a9c74ca9e900f30b6089ffd23a10d74fe7a9f427d967bceddf8f3fe206f1'),
    'x86': ('i686', '03cc81afd7b7b8063249c871d62c1a26b1776aee3783e7c1cd914ed3b4c1d67c'),
}


def package(data, abi, out):
    if hashlib.sha256(data).hexdigest() != TARGETS[abi][1]:
        raise ValueError('unexpected Python artifact: ' + abi)
    out.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for item in archive.namelist():
            if not item.endswith('.so'):
                continue
            name = Path(item).name
            if item.startswith('lib-dynload/'):
                name = 'liborca_py_' + name.split('.')[0] + '.so'
            elif not item.startswith('jniLibs/'):
                continue
            (out / name).write_bytes(archive.read(item))


def runtime(abi, out):
    pins = json.loads(Path('tools/proot-pins.json').read_text())[abi]
    for path, digest in pins:
        with urllib.request.urlopen('https://packages.termux.dev/apt/termux-main/' + path, timeout=60) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError('unexpected Termux package: ' + path)
        offset = data.index(b'data.tar.xz/') + 60
        with tarfile.open(fileobj=io.BytesIO(data[offset:]), mode='r:xz') as tar:
            for entry in tar:
                if not entry.isfile():
                    continue
                name = Path(entry.name).name
                target = {'proot': 'liborca_proot.so', 'loader': 'liborca_loader.so',
                          'libandroid-shmem.so': 'libandroid-shmem.so'}.get(name)
                if name.startswith('libtalloc.so.'):
                    target = 'libtalloc.so'
                if target:
                    (out / target).write_bytes(tar.extractfile(entry).read())
    for name in ['liborca_proot.so', 'liborca_loader.so', 'libandroid-shmem.so', 'libtalloc.so']:
        if not (out / name).read_bytes().startswith(b'\x7fELF'):
            raise ValueError(name)


if __name__ == '__main__':
    host, = (Path(sys.argv[1]) / 'toolchains/llvm/prebuilt').glob('*/bin')
    clang = host / ('clang.exe' if sys.platform == 'win32' else 'clang')
    for abi, (target, _) in TARGETS.items():
        out = Path(sys.argv[2]) / abi
        url = f'https://repo.maven.apache.org/maven2/com/chaquo/python/target/3.11.17-0/target-3.11.17-0-{abi}.zip'
        with urllib.request.urlopen(url, timeout=90) as response:
            package(response.read(), abi, out)
        runtime(abi, out)
        subprocess.run([clang, f'--target={target}-linux-android26', '-fPIE', '-pie', '-O2',
                        '-Wl,-z,max-page-size=16384', 'android/app/src/main/cpp/python_main.c',
                        '-ldl', '-o', out / 'liborca_python.so'], check=True)
