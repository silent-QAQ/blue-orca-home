"""Build local single-file candidates and SHA-256 sidecars. No signing or upload.

Run `python tools/package_release.py desktop` on the native desktop target, or
`python tools/package_release.py android` with the project's Android toolchain.
Python 3.11+ uses only the standard library (PSF-2.0).
"""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import tomllib
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
DESKTOP = {
    ("Windows", "amd64"): ("windows-x64", "x86_64-pc-windows-msvc", ".exe"),
    ("Linux", "x86_64"): ("linux-x64", "x86_64-unknown-linux-gnu", ""),
    ("Linux", "aarch64"): ("linux-arm64", "aarch64-unknown-linux-gnu", ""),
}


def desktop() -> tuple[Path, str, str]:
    key = (platform.system(), platform.machine().lower())
    if key not in DESKTOP:
        raise SystemExit("Desktop packaging requires Windows x64 or Linux x64/ARM64.")
    label, triple, suffix = DESKTOP[key]
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--target", triple,
         "--target-dir", TARGET, "-p", "bo-cli", "--bin", "orca"],
        cwd=ROOT, check=True,
    )
    source = TARGET / triple / "release" / ("orca" + suffix)
    with tempfile.TemporaryDirectory() as empty:
        subprocess.run([source, "--version"], cwd=empty, timeout=15, check=True)
    return source, label, suffix


def android() -> tuple[Path, str, str]:
    wrapper = ["gradlew.bat"] if os.name == "nt" else ["sh", "./gradlew"]
    if os.name == "nt":
        wrapper[0] = str(ROOT / "android" / wrapper[0])
    subprocess.run([*wrapper, "--no-daemon", ":app:assembleRelease"], cwd=ROOT / "android", check=True)
    source = ROOT / "android/app/build/outputs/apk/release/app-release-unsigned.apk"
    with ZipFile(source) as apk:
        names = set(apk.namelist())
        for abi in ("arm64-v8a", "x86_64", "x86"):
            for name in ("liborca_proot.so", "liborca_loader.so", "libtalloc.so", "liborca_python.so", "libpython3.11.so", "liborca_py__ssl.so", "liborca_py__sqlite3.so"):
                apk.getinfo(f"lib/{abi}/{name}")
            lib = apk.getinfo(f"lib/{abi}/libbo_core.so")
            print(f"{abi} libbo_core.so {lib.file_size} bytes")
        if "AndroidManifest.xml" not in names or apk.testzip() is not None:
            raise SystemExit("Invalid APK.")
        if any(name.lower().endswith((".keystore", ".jks", ".p12", ".pem", ".key", ".sqlite3"))
               or name.lower().startswith(("assets/plugins/", "assets/node_modules/", "assets/proot/"))
               for name in names):
            raise SystemExit("Unexpected data, key material or legacy runtime in APK.")
    return source, "android-universal-unsigned", ".apk"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("desktop", "android"))
    args = parser.parse_args()
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["workspace"]["package"]["version"]
    source, label, suffix = desktop() if args.platform == "desktop" else android()
    if not source.is_file() or source.is_symlink() or not source.stat().st_size:
        raise SystemExit("Missing or invalid build output.")
    destination = TARGET / "packages"
    destination.mkdir(parents=True, exist_ok=True)
    name = f"orca-{version}-{label}{suffix}"
    artifact = destination / name
    # Stage only the selected binary. Never traverse the workspace or user data.
    with tempfile.TemporaryDirectory(dir=destination) as staging:
        candidate = Path(staging) / name
        checksum = Path(staging) / (name + ".sha256")
        shutil.copy(source, candidate)
        with candidate.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        checksum.write_text(f"{digest}  {name}\n", encoding="ascii", newline="\n")
        candidate.replace(artifact)
        checksum.replace(destination / checksum.name)
    print(f"{artifact} {artifact.stat().st_size} bytes SHA256 {digest}")


if __name__ == "__main__":
    main()
