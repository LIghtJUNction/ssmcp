#!/usr/bin/env python3
"""Measure the encoded delivery and extract review evidence; never infer taste."""
from pathlib import Path
import argparse
import hashlib
import json
import subprocess

from PIL import Image, ImageChops, ImageDraw, ImageFont, ImageStat

ROOT=Path(__file__).resolve().parent
SAMPLES=[0,.5,3.8,6,6.75,6.8,7.2,8.6,10.6,11.8,12.8,13.1,14,14.5,15.79,15.8,17,21,23,24.75,24.8,25.3,26.8,28.45,28.5,30.3,31.4,33,35,35.95]


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--video',type=Path,default=ROOT/'output/ssmcp-config-to-infrastructure-v3.mp4')
    options=parser.parse_args()
    options.video=options.video.resolve()
    out=ROOT/'output/inspection'
    out.mkdir(parents=True,exist_ok=True)
    metadata=json.loads(subprocess.check_output(['ffprobe','-v','error','-count_frames','-show_format','-show_streams','-of','json',str(options.video)]))
    video=next(s for s in metadata['streams'] if s['codec_type']=='video')
    audio=next(s for s in metadata['streams'] if s['codec_type']=='audio')
    expected={'width':1920,'height':1080,'codec_name':'h264','pix_fmt':'yuv420p','r_frame_rate':'24/1','nb_read_frames':'864'}
    checks={k:{'expected':v,'observed':video.get(k),'passed':video.get(k)==v} for k,v in expected.items()}
    checks['duration']={'expected':36,'observed':float(metadata['format']['duration']),'passed':abs(float(metadata['format']['duration'])-36)<.05}
    checks['audio']={'expected':'AAC, 48 kHz, stereo','observed':{k:audio.get(k) for k in ['codec_name','sample_rate','channels']},'passed':audio['codec_name']=='aac' and audio['sample_rate']=='48000' and audio['channels']==2}
    font=ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf',17)
    sheet=Image.new('RGB',(1920,244*6),'#eef0ed')
    draw=ImageDraw.Draw(sheet)
    frames=[]
    for i,t in enumerate(SAMPLES):
        path=out/f'frame-{t:05.2f}.png'
        subprocess.run(['ffmpeg','-v','error','-y','-ss',str(t),'-i',str(options.video),'-frames:v','1','-update','1',str(path)],check=True)
        im=Image.open(path).convert('RGB')
        frame=i%5; row=i//5
        sheet.paste(im.resize((384,216),Image.Resampling.LANCZOS),(frame*384,row*244))
        draw.text((frame*384+10,row*244+220),f'{t:05.2f} s',font=font,fill='#202730')
        frames.append({'at':t,'path':str(path.relative_to(ROOT))})
    sheet.save(out/'timeline-contact-sheet.jpg',quality=94,subsampling=0)
    report={
        'artifact':{'path':str(options.video.relative_to(ROOT)),'sha256':hashlib.sha256(options.video.read_bytes()).hexdigest()},
        'checks':checks,'passed':all(c['passed'] for c in checks.values()),
        'metadata':metadata,'samples':frames,
        'review_scopes':{'visual':'Sampling only; reviewer findings belong in curation.json.','playback':'not reviewed','audio_listening':'not reviewed'},
        'limitation':'Correct metadata and sampled frames do not establish smooth motion, synchronization or perceived audio quality.'
    }
    (out/'report.json').write_text(json.dumps(report,indent=2)+'\n')
    gif_path=ROOT/'output/ssmcp-config-to-infrastructure-v3.gif'
    gif=Image.open(gif_path)
    first=gif.convert('RGB').copy()
    duration_ms=0
    for i in range(gif.n_frames):
        gif.seek(i)
        duration_ms+=gif.info.get('duration',0)
    last=gif.convert('RGB').copy()
    difference=ImageChops.difference(first,last)
    delta=ImageStat.Stat(difference)
    seam=Image.new('RGB',(2048,616),'#eef0ed')
    seam.paste(first,(0,0));seam.paste(last,(1024,0))
    seam_draw=ImageDraw.Draw(seam)
    seam_draw.text((12,586),'FIRST FRAME',font=font,fill='#202730')
    seam_draw.text((1036,586),'LAST FRAME',font=font,fill='#202730')
    seam.save(out/'gif-loop-endpoints.png')
    gif_report={
        'width':gif.width,'height':gif.height,'frames':gif.n_frames,
        'duration_seconds':duration_ms/1000,'loop':gif.info.get('loop'),
        'bytes':gif_path.stat().st_size,
        'sha256':hashlib.sha256(gif_path.read_bytes()).hexdigest(),
        'budget_bytes':8388608,'within_budget':gif_path.stat().st_size<=8388608,
        'first_last_mean_absolute_rgb_delta':delta.mean,
        'first_last_max_channel_delta':[v[1] for v in difference.getextrema()],
        'review':'Decoded endpoint comparison only; complete loop playback remains not reviewed.'
    }
    (ROOT/'output/gif-report.json').write_text(json.dumps(gif_report,indent=2)+'\n')
    print(json.dumps({'passed':report['passed'],'checks':checks,'samples':len(frames)},indent=2))
    if not report['passed']:
        raise SystemExit('Encoded delivery contract failed')


if __name__=='__main__':
    main()
