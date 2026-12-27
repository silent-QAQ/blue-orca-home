"""Local Windows Applio bridge, embedded in orca.exe."""
import inspect
import os
import sys
import tempfile
from pathlib import Path


def source(value, suffix):
    path = Path(value).resolve(strict=True)
    if not path.is_file() or path.suffix.lower() != suffix or not path.stat().st_size:
        raise ValueError(f"Expected {suffix}: {path}")
    return str(path)


def validate_audio(path, sf, np):
    with sf.SoundFile(path) as stream:
        if stream.format not in ('WAV', 'WAVEX', 'RF64') or stream.channels not in (1, 2):
            raise ValueError(f'Expected mono or stereo WAV: {path}')
        frames = 0
        audible = False
        for block in stream.blocks(blocksize=65536, dtype='float32'):
            if not np.isfinite(block).all():
                raise ValueError(f'Non-finite audio: {path}')
            frames += len(block)
            audible |= bool(np.any(block))
        if not audible or frames != stream.frames:
            raise ValueError(f'Silent or incomplete audio: {path}')
        return stream.samplerate


def convert(root, vocals, model, output, pitch, index, backing, mode):
    root = Path(root).resolve(strict=True)
    vocals = source(vocals, '.wav')
    model = source(model, '.pth')
    index = source(index, '.index') if index else ''
    backing = source(backing, '.wav') if backing else ''
    output = Path(output).absolute()
    if output.suffix.lower() != '.wav' or output.exists():
        raise ValueError('Select a new .wav output file')
    sys.argv = [str(root / 'core.py')]
    os.chdir(root)
    sys.path.insert(0, str(root))
    import numpy as np
    import soundfile as sf
    rate_in = validate_audio(vocals, sf, np)
    if backing:
        from scipy.signal import resample_poly
        validate_audio(backing, sf, np)
    from core import run_infer_script
    with tempfile.TemporaryDirectory(dir=output.parent) as work:
        rendered = Path(work) / 'converted.wav'
        options = dict(pitch=int(pitch), index_rate=0.75 if index else 0.0,
                         volume_envelope=1.0, protect=0.33, f0_method='rmvpe',
                         input_path=vocals, output_path=str(rendered), pth_path=model,
                         index_path=index, f0_autotune=False, f0_autotune_strength=0.0,
                         proposed_pitch=False, proposed_pitch_threshold=155.0,
                         export_format='WAV', embedder_model='contentvec')
        inspect.signature(run_infer_script).bind(**options)
        if mode == 'check':
            print(f'Preflight OK: vocals {rate_in} Hz; Applio signature compatible. No inference run.')
            return
        run_infer_script(**options)
        # A successful engine return does not guarantee a usable WAV artifact.
        validate_audio(rendered, sf, np)
        voice, rate = sf.read(rendered, dtype='float32', always_2d=True)
        if not len(voice) or not np.isfinite(voice).all() or not np.any(voice):
            raise ValueError('No usable vocal output')
        if backing:
            music, music_rate = sf.read(backing, dtype='float32', always_2d=True)
            if not len(music) or not np.isfinite(music).all():
                raise ValueError('Invalid backing audio')
            if music_rate != rate:
                music = resample_poly(music, rate, music_rate, axis=0)
            frames = max(len(voice), len(music))
            mix = np.zeros((frames, music.shape[1]), dtype='float32')
            mix[:len(voice)] = voice.mean(axis=1, keepdims=True)
            mix[:len(music)] += music
            voice = mix / max(1.0, np.abs(mix).max() / 0.98)
        final = Path(work) / 'final.wav'
        sf.write(final, voice, rate, subtype='PCM_16')
        if validate_audio(final, sf, np) != rate or sf.info(final).frames != len(voice):
            raise ValueError('Incomplete output')
        # Windows rename fails if another process has created the destination.
        final.rename(output)
    print(output)


if __name__ == '__main__':
    try:
        convert(*sys.argv[1:])
    except SystemExit as exc:
        raise RuntimeError('Applio exited before the requested operation completed') from exc
