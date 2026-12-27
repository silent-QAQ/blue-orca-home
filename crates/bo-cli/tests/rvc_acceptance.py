"""Optional local acceptance run. Supply your own isolated vocal and model."""
import argparse
from pathlib import Path
import subprocess
import sys

import numpy as np
import soundfile as sf
from scipy.signal import resample_poly


def compare(vocals, converted):
    # Bound verification memory independently of the duration of a full song.
    with sf.SoundFile(vocals) as original, sf.SoundFile(converted) as result:
        duration = original.frames / original.samplerate
        actual = result.frames / result.samplerate
        if duration < 1 or abs(actual - duration) > max(0.5, duration * 0.03):
            raise ValueError('请使用至少一秒的干声，并核对转换前后的时长。')
        if result.format not in ('WAV', 'WAVEX', 'RF64'):
            raise ValueError('输出不是 WAV。')
        # Sample several aligned windows, including the end. Compare normalized
        # waveforms to reject simple gain changes and mono/stereo repackaging.
        common = min(duration, actual)
        width = min(4.0, common)
        energy = 0.0
        changed = 0.0
        for start in np.linspace(0, common - width, min(12, int(common / width) + 1)):
            def read(stream):
                rate = stream.samplerate
                stream.seek(round(start * rate))
                data = stream.read(round(width * rate), always_2d=True).mean(axis=1)
                if not np.isfinite(data).all():
                    raise ValueError('采样值异常。')
                return resample_poly(data, 16000, rate)
            x, y = read(original), read(result)
            n = min(len(x), len(y))
            x, y = x[:n], y[:n]
            xx, yy = np.dot(x, x), np.dot(y, y)
            if xx < n * 1e-8:
                continue
            energy += xx
            if yy >= n * 1e-8:
                similarity = abs(np.dot(x, y)) / np.sqrt(xx * yy)
                if similarity < 0.9999:
                    changed += xx
        if not energy or changed / energy < 0.1:
            raise ValueError('没有检测到足够的有效波形变化，可能只是复制或调整音量。')
        return duration, actual


def main():
    parser = argparse.ArgumentParser(description='本地干声转换验收，不混入伴奏。')
    for key in ('orca', 'applio', 'model', 'vocals', 'output', 'index'):
        parser.add_argument('--' + key, type=Path, required=key != 'index')
    args = parser.parse_args()
    if args.output.exists():
        parser.error('请指定新的输出文件。')
    command = [str(args.orca.resolve(strict=True)), 'rvc', '--python', sys.executable,
               '--applio', args.applio, '--model', args.model, '--vocals', args.vocals,
               '--output', args.output, '--pitch', '0']
    if args.index:
        command.extend(['--index', args.index])
    subprocess.run([*command, '--check'], check=True)
    subprocess.run(command, check=True)
    before, after = compare(args.vocals, args.output)
    print(f'干声时长 {before:.2f} 秒，输出时长 {after:.2f} 秒。检测到波形变化，请试听确认音色和清晰度。')


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError, RuntimeError, subprocess.CalledProcessError) as exc:
        sys.exit(f'验收未通过：{exc}')
