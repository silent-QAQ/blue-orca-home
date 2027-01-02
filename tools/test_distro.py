import io
import runpy
import tarfile
import tempfile
import unittest
from pathlib import Path

unpack = runpy.run_path(str(Path(__file__).with_name('orca-distro.py')))['unpack']


class ArchiveTest(unittest.TestCase):
    def test_strip_one_component_and_reject_traversal(self):
        with tempfile.TemporaryDirectory() as tmp:
            archive = Path(tmp) / 'root.tar.xz'
            root = Path(tmp) / 'stage'
            with tarfile.open(archive, 'w:xz') as tar:
                for name in ['debian/usr/bin/a', 'debian/../outside']:
                    entry = tarfile.TarInfo(name)
                    entry.size = 3
                    tar.addfile(entry, io.BytesIO(b'abc'))
            with self.assertRaises(ValueError):
                unpack(archive, root)
            self.assertEqual((root / 'usr/bin/a').read_bytes(), b'abc')
            self.assertFalse((Path(tmp) / 'outside').exists())
