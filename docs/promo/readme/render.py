#!/usr/bin/env python3
"""Render the SSMCP README loops with Python 3, Pillow and DejaVu Sans.

Run python render.py OUTPUT_DIR [transfer packages mount read].
Only the GIFs go to the documentation release. All paths and text are examples.
"""
from functools import lru_cache
from math import sin, pi, exp
from pathlib import Path
import sys

from PIL import Image, ImageDraw, ImageFont, ImageColor

W, H, S = 1200, 336, 2
BG = '#101115'
PAPER = '#F6F4EC'
MUTE = '#92959F'
DIM = '#424550'
ORANGE = '#FF6437'
PEACH = '#FFBB89'
WHITE = '#FFFFFF'


def unit(x):
    return min(1, max(0, x))


def ease(t, start, end):
    u = unit((t - start) / (end - start))
    return u * u * (3 - 2 * u)


def mix(a, b, u):
    return tuple(round(x + (y - x)*unit(u)) for x, y in
                 zip(ImageColor.getrgb(a), ImageColor.getrgb(b)))


def point(x, y):
    return round(S*x), round(S*y)


@lru_cache(None)
def font(size, face):
    name = 'DejaVuSans' + ('Mono' if 'm' in face else '') + ('-Bold' if 'b' in face else '')
    return ImageFont.truetype(name+'.ttf', size*S, layout_engine=ImageFont.Layout.BASIC)


class Canvas:
    def __init__(self, bg=BG):
        self.image = Image.new('RGB', (W*S, H*S), bg)
        self.pen = ImageDraw.Draw(self.image)

    def label(self, x, y, value, size, color=PAPER, face='mb', anchor='mm'):
        self.pen.text(point(x, y), value, color, font(size, face), anchor=anchor)

    def box(self, x, y, w, h, radius, fill, outline=None, stroke=2):
        self.pen.rounded_rectangle([point(x, y), point(x+w, y+h)],
                                   round(S*radius), fill, outline, round(stroke*S))

    def line(self, pts, color, width=3):
        self.pen.line([point(x, y) for x, y in pts], color, round(S*width), joint='curve')

    def poly(self, pts, color):
        self.pen.polygon([point(x, y) for x, y in pts], color)

    def dot(self, x, y, r, color):
        if r > 0:
            self.pen.ellipse([point(x-r, y-r), point(x+r, y+r)], color)

    def check(self, x, y, radius, color=BG):
        self.line([(x-radius*.47, y), (x-radius*.12, y+radius*.34),
                   (x+radius*.5, y-radius*.35)], color, max(2, radius*.15))

    def frame(self, offset=0):
        image = self.image.resize((W, H), Image.Resampling.LANCZOS)
        if offset:
            centered = Image.new('RGB', (W, H), BG)
            centered.paste(image, (offset, 0))
            return centered
        return image


def amplitude(i, n):
    x = i/(n-1)
    return .09 + .91 * max(exp(-((x-a)/b)**2)*z for a, b, z in
                            ((.18, .08, .6), (.42, .1, 1), (.64, .06, .45), (.8, .06, .78)))


def wave(c, x, y, width, height, n, color, progress=1):
    for i in range(n):
        a = amplitude(i, n)
        h = 5 + a*height*unit(progress*n-i)
        w = width/n*.62
        c.box(x+(i+.5)*width/n-w/2, y-h/2, w, h, w/2, color if i < n*progress else DIM)


def transfer(t):
    c = Canvas()
    # The source stays intact. The same four peaks travel through the receiver.
    c.box(91, 45, 286, 183, 17, BG, PAPER, 7)
    c.box(68, 232, 332, 12, 6, PAPER)
    c.box(202, 228, 64, 7, 3, BG)
    wave(c, 128, 134, 212, 104, 31, ORANGE)
    c.label(234, 285, 'beat.wav', 35)
    c.box(884, 24, 145, 232, 26, BG, PAPER, 7)
    c.box(938, 38, 37, 7, 4, PAPER)
    c.box(931, 237, 51, 5, 2, PAPER)
    done = ease(t, 3.18, 3.58) - ease(t, 4.85, 5.2)
    received = ease(t, 1.19, 3.43) - ease(t, 4.85, 5.23)
    wave(c, 901, 139, 111, 86, 25, ORANGE, received)
    c.label(956, 292, 'beat.wav', 35, mix(MUTE, PAPER, done))
    # A vertical slit compresses the wave and lets it expand again.
    for j in range(-2, 3):
        x = 633 + j*12
        h = 180 - 45*abs(j)
        c.box(x-2, 140-h/2, 4, h, 2, DIM if j else MUTE)
    for i in range(48):
        x = 411+i*9.5
        if abs(x-633) > 39:
            c.dot(x, 140, 1.6, DIM)
    for i in range(48):
        u = unit((t-.18 - i*.042)/1.19)
        x = 398 + u*472
        width = 6 * min(1, u*22, (1-u)*22)
        if width < .5:
            continue
        h = 6 + 89*amplitude(i, 48)*(1-.91*exp(-((x-633)/40)**2))
        c.box(x-width/2, 140-h/2, width, h, width/2, PEACH if abs(x-633)<37 else ORANGE)
    c.line([(477, 282), (778, 282)], DIM, 3)
    p = ease(t, .18, 3.44)*(1-ease(t, 4.85, 5.2))
    if p:
        c.line([(477, 282), (477+301*p, 282)], ORANGE, 4)
    c.line([(765, 270), (778, 282), (765, 294)], mix(DIM, ORANGE, p), 4)
    if done > .05:
        r = 34*done*(1+.1*sin(pi*done))
        c.dot(1024, 208, r+5, BG)
        c.dot(1024, 208, r, ORANGE)
        c.check(1024, 208, r)
    return c.frame(offset=42)


def packages(t):
    c = Canvas(PAPER)
    # A punched stub drops into place for each platform. Keep all three pairings visible.
    for idx, (name, ext) in enumerate([('Android', '.apk'), ('Windows', '.zip'), ('Linux / macOS', 'install.sh')]):
        x = 223 + idx*377
        z = t-idx*1.64
        active = ease(z, 0, .27)-ease(z, 1.37, 1.64)
        cut = ease(z, .18, .63)-ease(z, 1.07, 1.45)
        gap = 18*cut
        y = 181 - gap*.5
        c.box(x-174, y-138, 348, 138, 16, BG)
        c.box(x-174, y-37, 348, 36, 1, BG)
        for i in range(23):
            c.box(x-161+i*14, y-6, 7, 3, 1, PAPER)
        c.dot(x-174, y, 13, PAPER)
        c.dot(x+174, y, 13, PAPER)
        c.label(x, y-92, name, 37 if idx<2 else 35, PAPER, 'b')
        a = y-51 + 11*cut
        color = mix(PAPER, ORANGE, active)
        c.line([(x, a-12), (x, a+12)], color, 5)
        c.line([(x-14, a-1), (x, a+13), (x+14, a-1)], color, 5)
        y += gap
        base = ORANGE if active >= .5 else BG
        c.box(x-174, y, 348, 105, 16, base)
        c.box(x-174, y, 348, 38, 1, base)
        c.dot(x-174, y, 13, PAPER)
        c.dot(x+174, y, 13, PAPER)
        c.label(x, y+48, ext, 49 if idx<2 else 44, BG if active >= .5 else PAPER, 'mb')
    return c.frame()


def document(c, x, y, ink, fill, p):
    c.poly([(x-53,y-62), (x+15,y-62), (x+54,y-23), (x+54,y+65), (x-53,y+65)], fill)
    c.line([(x-53,y-62), (x+15,y-62), (x+54,y-23), (x+54,y+65),
            (x-53,y+65), (x-53,y-62)], ink, 5)
    c.poly([(x+15,y-62), (x+15,y-23), (x+54,y-23)], ink)
    for i, w in enumerate([57, 58, 32]):
        k = unit(p*3-i)
        if k > 0:
            c.box(x-32, y-5+i*18, k*w, 6, 3, ink)


def mount(t):
    c = Canvas()
    lock = ease(t, .81, 1.2) - ease(t, 4.21, 4.63)
    p = ease(t, .2, 2.25) - ease(t, 4.02, 4.64)
    a = ease(t, 1.89, 2.48) - ease(t, 3.99, 4.37)
    document(c, 205, 133, PAPER, BG, 1)
    document(c, 994, 133, mix(MUTE, ORANGE, a), BG, a)
    c.label(205, 266, 'note.txt', 46)
    c.label(994, 266, '/hello.txt', 46, mix(PAPER, ORANGE, a))
    # Three lines on the sheet are threaded through the read-only mount.
    for i in [-1, 0, 1]:
        route = [(u+307, 133+i*(19+27*sin(2*pi*u/585)**2)) for u in range(586)]
        c.line(route, DIM, 3)
        n = round(585*unit(p*1.10-(i+1)*.047))
        if n > 0:
            c.line(route[:n+1], ORANGE, 4)
            if n < 585:
                c.dot(*route[n], 7, PEACH)
    c.dot(600, 133, 94, BG)
    y = 64+lock*23
    c.box(569, y, 62, 84, 31, BG, mix(PAPER, ORANGE, lock), 10)
    c.box(538, 119, 124, 82, 15, mix(PAPER, ORANGE, lock))
    c.dot(600, 153, 11, BG)
    c.box(595, 154, 10, 25, 4, BG)
    c.label(600, 266, '0400', 40, mix(PAPER, ORANGE, lock))
    for x in (307, 892):
        c.dot(x, 133, 6, ORANGE if x == 307 or a else MUTE)
    return c.frame()


def read(t):
    c = Canvas()
    # One real path is the bridge from the example mount into the conversation.
    pulse = ease(t, .22, 1.42) - ease(t, 4.61, 5.21)
    result = ease(t, 1.48, 2.02) - ease(t, 4.27, 4.65)
    c.line([(65, 54), (85, 74), (65, 94)], ORANGE, 7)
    c.label(122, 72, 'read /_hosts/laptop/hello.txt', 53, PAPER, 'mb', 'lm')
    c.line([(124, 125), (1047, 125)], DIM, 3)
    if pulse:
        end = 124+923*pulse
        c.line([(124, 125), (end, 125)], ORANGE, 4)
        c.dot(end, 125, 7, ORANGE)
    # The text appears as the waiting dots fade.
    c.box(124, 169, 924, 123, 31, PAPER)
    c.poly([(124, 220), (124, 256), (101, 273), (157, 273)], PAPER)
    for i in range(3):
        k = 1-ease(t, 1.38, 1.57)+ease(t, 4.64, 4.86)
        y = 231 - 15*sin(pi*unit((t-i*.16)/.75))
        c.dot(210+42*i, y, 11*k, ORANGE)
    if result > 0:
        c.label(175, 241-10*result, 'Hello, SSMCP!', 67, mix(PAPER, BG, result), 'mb', 'lm')
        r = 38*result
        c.dot(964, 231, r, ORANGE)
        c.check(964, 231, r)
    return c.frame(offset=42)


SCENES = {'transfer': (transfer, 90), 'packages': (packages, 82),
          'mount': (mount, 81), 'read': (read, 90)}


def palette():
    rgb = []
    pairs = [(BG, PAPER, 38), (BG, ORANGE, 30), (PAPER, ORANGE, 30),
             (PAPER, MUTE, 8), (BG, MUTE, 12), (MUTE, ORANGE, 15),
             (DIM, ORANGE, 14), (ORANGE, PEACH, 10), (BG, PEACH, 12),
             (PAPER, WHITE, 3), (BG, '#000000', 4)]
    for low, high, count in pairs:
        for i in range(count):
            color = mix(low, high, i/(count-1))
            if color not in rgb:
                rgb.append(color)
    pal = Image.new('P', (1, 1))
    pal.putpalette([v for col in rgb for v in col])
    return pal


def render(name, output):
    scene, length = SCENES[name]
    pal = palette()
    frames = [scene(i*.06).quantize(palette=pal, dither=Image.Dither.NONE) for i in range(length)]
    target = output / f'ssmcp-{name}.gif'
    frames[0].save(target, save_all=True, append_images=frames[1:], duration=60,
                   disposal=1, loop=0, optimize=False)
    print(f'{target}   {target.stat().st_size:,} bytes')


if __name__ == '__main__':
    out = Path(sys.argv[1])
    out.mkdir(exist_ok=True, parents=True)
    for scene_name in sys.argv[2:] or SCENES:
        render(scene_name, out)
