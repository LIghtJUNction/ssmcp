#!/usr/bin/env python3
"""Render and package the SSMCP film; generated media stays under output/."""
from pathlib import Path
import hashlib
import json
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
OUT = ROOT / 'output'
STEM = 'ssmcp-follow-command-v2'


def run(*args):
    subprocess.run(list(map(str, args)), cwd=ROOT, check=True)


def main():
    OUT.mkdir(exist_ok=True)
    run('node', 'render.mjs', '--output', 'output/ssmcp-follow-command-picture.mp4')
    run(sys.executable, 'score.py')
    run('ffmpeg', '-hide_banner', '-loglevel', 'error', '-y',
        '-i', OUT / 'ssmcp-follow-command-picture.mp4', '-i', OUT / 'score.wav',
        '-map', '0:v:0', '-map', '1:a:0',
        '-vf', 'scale=in_range=auto:out_range=limited,format=yuv420p',
        '-c:v', 'libx264', '-preset', 'slow', '-crf', '17',
        '-pix_fmt', 'yuv420p', '-color_range', 'tv',
        '-c:a', 'aac', '-b:a', '192k', '-movflags', '+faststart', OUT / f'{STEM}.mp4')
    run('node', 'render.mjs', '--preview', '--width', '1280', '--fps', '18',
        '--output', 'output/preview-picture.mp4')
    run('ffmpeg', '-hide_banner', '-loglevel', 'error', '-y',
        '-i', OUT / 'preview-picture.mp4', '-filter_complex',
        '[0:v]fps=18,scale=1024:-1:flags=lanczos,split[v][p];'
        '[p]palettegen=max_colors=128:stats_mode=diff[pal];'
        '[v][pal]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle',
        '-loop', '0', OUT / f'{STEM}.gif')
    run('ffmpeg', '-hide_banner', '-loglevel', 'error', '-y', '-ss', '33.4',
        '-i', OUT / f'{STEM}.mp4', '-frames:v', '1', OUT / f'{STEM}-poster.png')
    files = []
    for suffix in ['.mp4', '.gif', '-poster.png']:
        p = OUT / (STEM + suffix)
        files.append({'name': p.name, 'size': p.stat().st_size,
                      'sha256': hashlib.sha256(p.read_bytes()).hexdigest()})
    streams = json.loads(subprocess.check_output([
        'ffprobe', '-v', 'error', '-show_streams', '-show_format', '-of', 'json',
        str(OUT / f'{STEM}.mp4')]))
    report = {'files': files, 'video': streams,
              'review_note': 'Stream metadata and hashes do not replace visual playback or listening.'}
    (OUT / f'{STEM}-manifest.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(files, indent=2))


if __name__ == '__main__':
    main()
