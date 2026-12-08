#!/usr/bin/env python3
"""Rebuild the authored SSMCP film, preview and inspection package.

Use --finish when picture.mp4, readme-preview.mp4 and score.wav already exist.
Only generated files under output/ are replaced. No publishing is performed.
"""
from pathlib import Path
import argparse
import hashlib
import json
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
OUT = ROOT / 'output'


def run(*args):
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def finish():
    video = OUT / 'ssmcp-config-to-infrastructure-v3.mp4'
    run('ffmpeg', '-hide_banner', '-loglevel', 'warning', '-y',
        '-i', OUT/'picture.mp4', '-i', OUT/'score.wav',
        '-map', '0:v:0', '-map', '1:a:0', '-c:v', 'copy',
        '-c:a', 'aac', '-b:a', '192k', '-ar', '48000',
        '-shortest', '-movflags', '+faststart', video)
    from score import measure
    measurement=measure(video)
    audio_report={'file':video.name,'sha256':sha(video),
                  'integrated_lufs':float(measurement['input_i']),
                  'true_peak_dbtp':float(measurement['input_tp']),
                  'loudness_range_lu':float(measurement['input_lra']),
                  'method':'FFmpeg loudnorm measurement of the AAC stream in the final MP4',
                  'listening':'not reviewed'}
    (OUT/'final-audio-measurement.json').write_text(json.dumps(audio_report,indent=2)+'\n')
    preview = OUT / 'readme-preview.mp4'
    palette = OUT / 'readme-palette.png'
    gif = OUT / 'ssmcp-config-to-infrastructure-v3.gif'
    run('ffmpeg', '-hide_banner', '-loglevel', 'warning', '-y', '-i', preview,
        '-vf', 'palettegen=max_colors=128:stats_mode=diff', '-frames:v', '1', '-update', '1', palette)
    run('ffmpeg', '-hide_banner', '-loglevel', 'warning', '-y', '-i', preview,
        '-i', palette, '-lavfi', 'paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle',
        '-loop', '0', gif)
    poster = OUT / 'ssmcp-config-to-infrastructure-v3.png'
    run('ffmpeg', '-hide_banner', '-loglevel', 'warning', '-y', '-ss', '35', '-i', video,
        '-frames:v', '1', '-update', '1', poster)
    run(sys.executable, ROOT/'verify_delivery.py', '--video', video)
    manifest = {'film':{}, 'preview':{}, 'poster':{}}
    for name, path in [('film',video),('preview',gif),('poster',poster)]:
        manifest[name] = {'path':str(path.relative_to(ROOT)), 'bytes':path.stat().st_size,
                          'sha256':sha(path)}
    (OUT/'media-manifest.json').write_text(json.dumps(manifest,indent=2)+'\n')
    print(json.dumps(manifest,indent=2))


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--finish',action='store_true')
    options=parser.parse_args()
    OUT.mkdir(exist_ok=True)
    if not options.finish:
        run('blender','--background','--python',ROOT/'scene.py','--','--export')
        run('node',ROOT/'render.mjs','--width','1920','--fps','24','--output','output/picture.mp4')
        run('node',ROOT/'render.mjs','--preview','--duration','10','--width','1024','--fps','16','--output','output/readme-preview.mp4')
        run(sys.executable,ROOT/'score.py')
    finish()


if __name__=='__main__':
    main()
