"""Run with a Windows Python environment containing numpy, scipy and soundfile."""
from pathlib import Path
import subprocess
import sys
import tempfile
import numpy as np
import soundfile as sf

exe = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix='orca voice ') as tmp:
    d = Path(tmp)
    (d / 'core.py').write_text('''import shutil
def run_infer_script(**kw):
    assert kw['pitch'] == -2 and kw['index_rate'] == 0
    open('called','w').close()
    shutil.copyfile(kw['input_path'], kw['output_path'])
''', encoding='utf8')
    (d / 'test.pth').write_bytes(b'synthetic')
    sf.write(d / 'v.wav', np.full(16000, 0.4), 16000)
    sf.write(d / 'b.wav', np.full((48000, 2), 0.8), 24000)
    cmd = [exe, 'rvc', '--python', sys.executable, '--applio', d, '--model', d/'test.pth',
           '--vocals', d/'v.wav', '--pitch', '-2', '--output', d/'out.wav', '--backing', d/'b.wav']
    def preflight(ok):
        result = subprocess.run([*cmd, '--check'], capture_output=True)
        assert (result.returncode == 0) == ok, result.stderr
        assert not (d/'out.wav').exists() and not (d/'called').exists()
    preflight(True)
    sf.write(d/'silent.wav', np.zeros(16000), 16000)
    cmd[-1] = d/'silent.wav'
    preflight(False)
    assert subprocess.run(cmd, capture_output=True).returncode != 0
    assert not (d/'called').exists()
    cmd[-1] = d/'b.wav'
    original = (d/'core.py').read_bytes()
    (d/'core.py').write_text('def run_infer_script(missing): pass', encoding='utf8')
    preflight(False)
    (d/'core.py').write_text('raise SystemExit(0)', encoding='utf8')
    preflight(False)
    (d/'core.py').write_text('def run_infer_script(**kw): raise SystemExit(0)', encoding='utf8')
    preflight(True)
    assert subprocess.run(cmd, capture_output=True).returncode != 0
    assert not (d/'out.wav').exists()
    sf.write(d/'wrong-format.wav', np.full(16000, 0.4), 16000, format='FLAC')
    sf.write(d/'wrong-channels.wav', np.full((16000, 3), 0.4), 16000)
    for invalid in ('wrong-format.wav', 'wrong-channels.wav', 'silent.wav'):
        (d/'core.py').write_text(
            f'import shutil\ndef run_infer_script(**kw): shutil.copyfile({invalid!r}, kw["output_path"])\n',
            encoding='utf8')
        result = subprocess.run(cmd, capture_output=True)
        assert result.returncode != 0, invalid
        assert not (d/'out.wav').exists()
    (d/'core.py').write_bytes(original)
    subprocess.run(cmd, check=True)
    assert (d/'called').exists()
    data, rate = sf.read(d/'out.wav')
    assert data.shape == (32000, 2) and rate == 16000
    assert data.max() < 1 and data[8000,0] > data[24000,0] > 0.4
    before = (d/'out.wav').read_bytes()
    assert subprocess.run(cmd).returncode != 0
    assert (d/'out.wav').read_bytes() == before
    print('mix, resampling and overwrite protection passed')
