"""Install a pinned proot-distro rootfs inside the private Android data directory."""
import os
import sys
import tarfile
import shutil
from pathlib import Path, PurePosixPath


def unpack(archive, root):
    links = []
    def target(name):
        p = PurePosixPath(name)
        if p.is_absolute() or '..' in p.parts:
            raise ValueError(name)
        return root.joinpath(*p.parts[1:])
    with tarfile.open(archive, 'r|xz') as tar:
        for entry in tar:
            dst = target(entry.name)
            if dst == root:
                continue
            dst.parent.mkdir(parents=True, exist_ok=True)
            if entry.isdir():
                dst.mkdir(exist_ok=True)
            elif entry.isfile():
                with dst.open('wb') as stream:
                    shutil.copyfileobj(tar.extractfile(entry), stream)
                dst.chmod(0o700 if entry.mode & 0o111 else 0o600)
            elif entry.issym() or entry.islnk():
                links.append((dst, entry))
    for dst, e in links:
        if e.islnk():
            os.link(target(e.linkname), dst)
    for dst, e in links:
        if e.issym():
            dst.symlink_to(e.linkname)


def setup(root):
    for name in ['tmp', 'root', 'proc', 'dev', 'sys', 'usr/local/bin']:
        (root / name).mkdir(parents=True, exist_ok=True)
    resolv = root / 'etc/resolv.conf'
    resolv.unlink(missing_ok=True)
    resolv.write_text(''.join('nameserver ' + ip + '\n' for ip in sys.argv[3:]))
    (root / 'etc/apt/apt.conf.d/99orca').write_text('APT::Sandbox::User "root";\nAcquire::Retries "3";\n')
    pkg = root / 'usr/local/bin/pkg'
    pkg.write_text('''#!/bin/bash
case "$1" in
  in|i) shift; exec apt install "$@";;
  un|uninstall) shift; exec apt remove "$@";;
  up) shift; apt update && exec apt upgrade "$@";;
  files) shift; exec dpkg -L "$@";;
  list-installed) shift; exec apt list --installed "$@";;
  list-all) shift; exec apt list "$@";;
  *) exec apt "$@";;
esac
''')
    pkg.chmod(0o755)
    script = root / 'usr/local/bin/orca-install'
    script.write_text('''#!/bin/bash
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends ca-certificates git curl nodejs npm python3 python3-venv ffmpeg
node --version
npm --version
git --version
python3 -m venv /opt/bili
/opt/bili/bin/python -m pip install --upgrade pip
/opt/bili/bin/python -m pip install bili-agent==1.4.0 typer==0.24.1
/opt/bili/bin/python -m pip check
/opt/bili/bin/python -I -m bili_cli.main --help >/dev/null
ln -sf /opt/bili/bin/bili /usr/local/bin/bili
bili --help >/dev/null
printf 'Linux + Node.js + bili OK\\n'
''')
    script.chmod(0o755)


if __name__ == '__main__':
    destination = Path(sys.argv[2])
    unpack(sys.argv[1], destination)
    setup(destination)
