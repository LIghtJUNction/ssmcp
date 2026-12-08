"""SSMCP product-specific native Blender scene; no external model assets.

Export: blender -b --python scene.py -- --export
The released film timeline is motion.mjs; native --stills are geometry diagnostics.
The physical set is an authored explanation of software roles, not hardware.
"""
from pathlib import Path
import argparse
import json
import math
import os
import sys
import time

import bpy
from mathutils import Vector

ROOT = Path(__file__).resolve().parent
PLAN = json.loads((ROOT / 'plan.json').read_text())
EVENTS = {item['id']: item['at'] for item in PLAN['events']}
FPS = PLAN['video']['fps']
PI = math.pi


def clamp(value, lo=0.0, hi=1.0):
    return max(lo, min(hi, value))


def smooth(value):
    value = clamp(value)
    return value * value * (3 - 2 * value)


def out(value):
    return 1 - (1 - clamp(value)) ** 4


def mix(a, b, value):
    return a + (b - a) * value


def lerp(a, b, value):
    return Vector(a).lerp(Vector(b), value)


def rgb(hex_color):
    text = hex_color.lstrip('#')
    srgb = [int(text[i:i+2], 16) / 255 for i in (0, 2, 4)]
    return tuple(v / 12.92 if v <= .04045 else ((v + .055) / 1.055) ** 2.4 for v in srgb)


def material(name, color, metallic=0, roughness=.4, emission=0):
    mat = bpy.data.materials.new(name)
    mat.diffuse_color = (*rgb(color), 1)
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes.get('Principled BSDF')
    bsdf.inputs['Base Color'].default_value = (*rgb(color), 1)
    bsdf.inputs['Metallic'].default_value = metallic
    bsdf.inputs['Roughness'].default_value = roughness
    if emission:
        bsdf.inputs['Emission Color'].default_value = (*rgb(color), 1)
        bsdf.inputs['Emission Strength'].default_value = emission
    return mat


bpy.ops.object.select_all(action='SELECT')
bpy.ops.object.delete(use_global=False)
for data in list(bpy.data.materials):
    bpy.data.materials.remove(data)

SCENE = bpy.context.scene
SCENE.render.engine = 'BLENDER_EEVEE_NEXT'
SCENE.eevee.taa_render_samples = 12
SCENE.render.resolution_x = PLAN['video']['width']
SCENE.render.resolution_y = PLAN['video']['height']
SCENE.render.resolution_percentage = 100
SCENE.render.fps = FPS
SCENE.render.image_settings.file_format = 'PNG'
SCENE.render.image_settings.color_mode = 'RGB'
SCENE.render.film_transparent = False
SCENE.render.use_file_extension = True
SCENE.world.use_nodes = True
SCENE.world.node_tree.nodes['Background'].inputs[0].default_value = (*rgb('#eff0ec'), 1)
SCENE.world.node_tree.nodes['Background'].inputs[1].default_value = .45
SCENE.view_settings.view_transform = 'AgX'
SCENE.view_settings.look = 'AgX - Medium High Contrast'
SCENE.view_settings.exposure = .45
SCENE.render.image_settings.color_depth = '8'
SCENE.render.threads_mode = 'FIXED'
SCENE.render.threads = int(os.environ.get('BLENDER_THREADS', '8'))

M = {
    'paper': material('Warm ceramic white', '#e9eae6', .18, .29),
    'white': material('Type white', '#fcfcf8', .02, .38),
    'ink': material('Graphite', '#11151b', .28, .26),
    'screen': material('Inactive black screen', '#070b12', .08, .42),
    'silver': material('Satin aluminium', '#aeb7c0', .82, .22),
    'blue': material('Signal blue', '#245aff', .38, .23, .3),
    'blue_text': material('Legible signal blue', '#1d46e8', .04, .4),
    'line': material('Quiet circuit', '#a7aeb3', .5, .34),
    'dim': material('Muted UI type', '#8595a9', .03, .4),
    'floor': material('Continuous neutral stage', '#dfe2df', .08, .55),
}
FONT_MONO = bpy.data.fonts.load('/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf')
FONT_BOLD = bpy.data.fonts.load('/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf')


def empty(name, parent=None, loc=(0, 0, 0)):
    obj = bpy.data.objects.new(name, None)
    SCENE.collection.objects.link(obj)
    obj.location = loc
    obj.parent = parent
    return obj


def box(name, dims, loc, mat, parent=None, bevel=.06):
    bpy.ops.mesh.primitive_cube_add(size=1)
    obj = bpy.context.object
    obj.name = name
    obj.dimensions = dims
    bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
    obj.location = loc
    obj.parent = parent
    obj.data.materials.append(mat)
    if bevel:
        modifier = obj.modifiers.new('Machined edge', 'BEVEL')
        modifier.width = min(bevel, min(dims) * .45)
        modifier.segments = 3
        obj.modifiers.new('Stable surface normals', 'WEIGHTED_NORMAL')
    return obj


def text(name, body, size, loc, mat, parent=None, align='LEFT', bold=False, extrude=.004):
    curve = bpy.data.curves.new(name, 'FONT')
    curve.body = body
    curve.font = FONT_BOLD if bold else FONT_MONO
    curve.size = size
    curve.align_x = align
    curve.align_y = 'CENTER'
    curve.extrude = extrude
    curve.bevel_depth = min(.003, extrude * .25)
    curve.bevel_resolution = 1
    curve.resolution_u = 6
    obj = bpy.data.objects.new(name, curve)
    SCENE.collection.objects.link(obj)
    obj.parent = parent
    obj.location = loc
    obj.rotation_euler = (PI / 2, 0, 0)
    obj.data.materials.append(mat)
    return obj


def curve(name, points, mat, radius=.045, parent=None):
    data = bpy.data.curves.new(name, 'CURVE')
    data.dimensions = '3D'
    data.resolution_u = 16
    spline = data.splines.new('BEZIER')
    spline.bezier_points.add(len(points) - 1)
    for point, coords in zip(spline.bezier_points, points):
        point.co = coords
        point.handle_left_type = 'AUTO'
        point.handle_right_type = 'AUTO'
    data.bevel_depth = radius
    data.bevel_resolution = 3
    data.resolution_u = 24
    data.use_fill_caps = True
    obj = bpy.data.objects.new(name, data)
    SCENE.collection.objects.link(obj)
    obj.parent = parent
    obj.data.materials.append(mat)
    return obj


def children(root):
    return [root] + [c for child in root.children for c in children(child)]


def visible(root, enabled):
    for obj in children(root):
        obj.hide_render = not enabled


def area(name, loc, energy, size, target, color=(1, 1, 1)):
    data = bpy.data.lights.new(name, 'AREA')
    data.energy = energy
    data.shape = 'DISK'
    data.size = size
    data.color = color
    obj = bpy.data.objects.new(name, data)
    SCENE.collection.objects.link(obj)
    obj.location = loc
    obj.rotation_euler = (Vector(target) - obj.location).to_track_quat('-Z', 'Y').to_euler()
    return obj


box('Stage', (200, 200, .15), (0, 0, -.16), M['floor'], bevel=0)
area('Broad key', (0, -8, 15), 2300, 10, (0, 1, 2))
area('Long rim', (6, 9, 11), 2700, 8, (0, 0, 2))
area('Soft fill', (-12, -1, 7), 1100, 8, (-3, 1, 2))

camera_data = bpy.data.cameras.new('Single semantic camera')
CAM = bpy.data.objects.new('Single semantic camera', camera_data)
SCENE.collection.objects.link(CAM)
SCENE.camera = CAM
camera_data.lens = 48
camera_data.clip_end = 300
camera_data.dof.use_dof = False


def camera(pos, target, lens=48):
    CAM.location = pos
    CAM.rotation_euler = (Vector(target) - Vector(pos)).to_track_quat('-Z', 'Y').to_euler()
    CAM.data.lens = lens


SYSTEM = empty('Actual role relationships')
LAPTOP = empty('Publisher light laptop', SYSTEM, (-7.0, -2.6, .12))
PHONE = empty('Publisher phone', SYSTEM, (-4.5, 4.1, .12))
SERVER = empty('Publisher server', SYSTEM, (-9.4, 5.7, .12))
GATEWAY = empty('Receiver ssmcpd gateway', SYSTEM, (1.4, .4, .08))
CLIENT = empty('MCP client', SYSTEM, (8.5, -.1, .12))

# Devices differ in silhouette and local resource, and retain their own ssmcp.
box('Laptop lower case', (5, 3.1, .22), (0, 0, .12), M['silver'], LAPTOP, .09)
box('Laptop keyboard inset', (4.4, 1.3, .035), (0, .35, .247), M['ink'], LAPTOP, .04)
for row in range(3):
    for col in range(12):
        box(f'Key {row} {col}', (.29, .27, .028), (-1.93 + col * .35, .03 + row * .37, .274), M['paper'], LAPTOP, .018)
box('Laptop trackpad', (1.5, .66, .025), (0, -.93, .252), M['paper'], LAPTOP, .055)
box('Laptop display housing', (5.02, .2, 3.2), (0, 1.36, 1.87), M['silver'], LAPTOP, .11)
box('Laptop display', (4.72, .028, 2.85), (0, 1.244, 1.88), M['screen'], LAPTOP, .045)
text('Laptop ssmcp', 'ssmcp', .73, (-2.12, 1.208, 2.83), M['white'], LAPTOP, bold=True)
text('Laptop owner', 'publisher_name = "light"', .205, (-2.10, 1.207, 2.21), M['dim'], LAPTOP)
text('Laptop mounts', '[mounts]', .23, (-2.10, 1.206, 1.78), M['dim'], LAPTOP)
LAPTOP_CONFIG = text('Local bash mapping', '"/bash" = "!bash"', .29, (-2.10, 1.205, 1.34), M['white'], LAPTOP)
COMMAND = text('Observed command on laptop', '$ printf SSMCP', .29, (-2.10, 1.204, 2.02), M['white'], LAPTOP)
OUTPUT = text('Observed stdout on laptop', 'SSMCP', .45, (-2.10, 1.203, 1.25), M['blue'], LAPTOP, bold=True)
SHELL_LABEL = text('Laptop shell identity', 'bash', .24, (1.15, 1.204, 2.83), M['dim'], LAPTOP)
text('Laptop chassis ID', 'light', .25, (0, -1.56, .11), M['ink'], LAPTOP, align='CENTER')

box('Phone body', (2.2, .31, 4.2), (0, 0, 2.13), M['ink'], PHONE, .15)
box('Phone screen', (1.96, .025, 3.87), (0, -.17, 2.14), M['paper'], PHONE, .12)
box('Phone camera slot', (.49, .025, .085), (0, -.19, 3.91), M['ink'], PHONE, .035)
text('Phone ssmcp', 'ssmcp', .5, (-.83, -.20, 3.34), M['ink'], PHONE, bold=True)
text('Phone identity', 'phone', .27, (-.83, -.201, 2.76), M['dim'], PHONE)
text('Phone mounts', '[mounts]', .21, (-.83, -.201, 2.18), M['ink'], PHONE)
text('Phone files', '"/files" =', .23, (-.83, -.201, 1.75), M['blue_text'], PHONE)
text('Phone dir', '"dir:/sdcard/', .16, (-.83, -.201, 1.36), M['ink'], PHONE)
text('Phone dir continuation', 'Download/SSMCP"', .16, (-.83, -.201, 1.08), M['ink'], PHONE)
box('Phone home indicator', (.62, .025, .04), (0, -.193, .42), M['ink'], PHONE, .018)
box('Phone HTTPS socket', (.12, .34, .3), (1.09, 0, 1.68), M['blue'], PHONE, .04)
box('Phone plinth', (2.7, 1.4, .19), (0, .12, .12), M['silver'], PHONE, .09)

box('Server tower', (2.85, 2.1, 4.65), (0, 0, 2.38), M['silver'], SERVER, .12)
box('Server fascia', (2.57, .05, 4.39), (0, -1.08, 2.38), M['ink'], SERVER, .07)
text('Server ssmcp', 'ssmcp', .63, (-1.1, -1.12, 4.07), M['white'], SERVER, bold=True)
text('Server ID', 'server', .26, (-1.1, -1.12, 3.46), M['dim'], SERVER)
for row in range(4):
    box(f'Server drive {row}', (2.17, .08, .38), (0, -1.14, 2.75 - row * .54), M['paper'], SERVER, .025)
    box(f'Server LED {row}', (.12, .04, .10), (-.87, -1.2, 2.75 - row * .54), M['blue'], SERVER, .03)
box('Server HTTPS socket', (.12, .4, .3), (1.43, 0, 3.38), M['blue'], SERVER, .04)
text('Server resource label', '/notes', .3, (-.7, -1.202, 2.76), M['ink'], SERVER)

# A freestanding route aperture is an explicitly illustrative receiver.
box('Gateway base', (4.75, 2.8, .32), (0, 0, .18), M['silver'], GATEWAY, .13)
box('Gateway left pillar', (.38, 1.1, 6.0), (-2.08, .1, 3.23), M['paper'], GATEWAY, .1)
box('Gateway right pillar', (.38, 1.1, 6.0), (2.08, .1, 3.23), M['paper'], GATEWAY, .1)
box('Gateway lintel', (4.52, 1.1, 1.03), (0, .1, 5.77), M['paper'], GATEWAY, .1)
text('Receiver executable', 'ssmcpd', .75, (0, -.479, 5.8), M['ink'], GATEWAY, align='CENTER', bold=True)
box('Gateway role face', (4.14, .18, .45), (0, -.36, 5.01), M['paper'], GATEWAY, .03)
text('Receiver function', 'MCP GATEWAY', .26, (0, -.480, 5.01), M['blue_text'], GATEWAY, align='CENTER')
PORTS = []
PORT_LABELS = []
for i, name in enumerate(['server/notes', 'phone/files', 'light/bash']):
    z = 4.35 - i * 1.1
    port = box('Mounted route ' + name, (3.72, .3, .81), (0, .08, z), M['ink'], GATEWAY, .04)
    PORTS.append(port)
    box('Mounted interface ' + name, (.15, .20, .81), (-1.78, -.50, z), M['blue'], GATEWAY, .035)
    PORT_LABELS.append(text('Route label ' + name, name, .34, (0, -.089, z), M['white'], GATEWAY, align='CENTER'))
text('Shared endpoint', '/mcp', .53, (0, -.60, .64), M['blue_text'], GATEWAY, align='CENTER', bold=True)

box('MCP client pedestal', (4.4, 2.0, .25), (0, .0, .14), M['silver'], CLIENT, .1)
box('MCP client screen housing', (4.5, .25, 3.7), (0, .1, 2.26), M['ink'], CLIENT, .16)
box('MCP client screen', (4.14, .03, 3.28), (0, -.05, 2.26), M['paper'], CLIENT, .08)
text('MCP client role', 'MCP', 1.07, (0, -.08, 2.88), M['ink'], CLIENT, align='CENTER', bold=True)
text('MCP client endpoint', '/mcp', .43, (0, -.082, 1.94), M['blue_text'], CLIENT, align='CENTER')
CLIENT_RETURN = text('Returned value at client', 'SSMCP', .64, (0, -.084, 1.04), M['ink'], CLIENT, align='CENTER', bold=True)

ROUTES = []
PATHS = [
    [(-5.1, -2.6, .45), (-3.8, -2.6, .45), (-1.5, -1.9, .45), (-1.4, -.9, 2.23), (-.38, -.15, 2.23)],
    [(-3.4, 4.1, 1.8), (-2.6, 4.1, 2.2), (-1.6, 2, 2.8), (-1.4, -.9, 3.33), (-.38, -.15, 3.33)],
    [(-8, 5.7, 3.5), (-6.8, 5.7, 4.2), (-3.2, 3.4, 4.5), (-1.5, -.9, 4.43), (-.38, -.15, 4.43)],
]
for i, points in enumerate(PATHS):
    ROUTES.append(curve(f'Publisher {i} HTTPS stream', points, M['blue'], .07, SYSTEM))
OUT_PATH = [(3.65, .43, 3.33), (4.8, .43, 3.33), (5.55, .25, 2.3), (6.35, -.1, 2.3)]
UPLINK = curve('One MCP endpoint stream', OUT_PATH, M['blue'], .10, SYSTEM)


def path_position(points, p):
    # A smooth Catmull-Rom carrier path sharing the route's stable endpoints.
    p = clamp(p)
    pos = p * (len(points) - 1)
    index = min(len(points) - 2, int(pos))
    u = pos - index
    p0 = Vector(points[max(0, index - 1)])
    p1 = Vector(points[index])
    p2 = Vector(points[index + 1])
    p3 = Vector(points[min(len(points) - 1, index + 2)])
    return .5 * ((2 * p1) + (-p0 + p2) * u + (2*p0 - 5*p1 + 4*p2 - p3) * u*u + (-p0 + 3*p1 - 3*p2 + p3)*u*u*u)


PACKET = box('Selected request carrier', (.28, .28, .28), (0, 0, 0), M['white'], SYSTEM, .07)
SELECTION = box('Selected route sweep', (3.60, .06, .73), (0, -.11, 2.15), M['blue'], GATEWAY, .02)
SELECT_LABEL = text('Selected complete path', '/_hosts/light/bash', .31, (0, -.16, 2.15), M['white'], GATEWAY, align='CENTER', bold=False)

# One explicit publisher owns the resource-to-mount relationship.
CONFIG = empty('Configuration becomes routes')
box('Configuration sheet', (18.4, .22, 10.7), (0, .1, 5.6), M['paper'], CONFIG, .14)
text('Configuration publisher', 'publisher_name = "server"', .62, (-8.1, -.04, 9.8), M['blue_text'], CONFIG)
text('Resource declaration', '[resources."/local/notes"]', .60, (-8.1, -.04, 7.9), M['ink'], CONFIG)
text('Resource URL key', 'url', .56, (-8.1, -.04, 6.8), M['blue_text'], CONFIG)
text('Resource URL value', '= "http://127.0.0.1:4100/mcp"', .56, (-6.5, -.04, 6.8), M['ink'], CONFIG)
text('Mount table header', '[mounts]', .78, (-8.1, -.04, 4.7), M['blue_text'], CONFIG)
ROWS = []
row = empty('Config row notes', CONFIG)
key_obj = text('Mount key notes', '"/notes"', .78, (-8.1, -.04, 3.1), M['ink'], row)
eq_obj = text('Mount assignment', '=', .74, (-3.7, -.04, 3.1), M['dim'], row)
value_obj = text('Resource reference value', '"resource:/local/notes"', .61, (-2.7, -.04, 3.1), M['ink'], row)
stripe = box('Correspondence underline notes', (15.4, .032, .035), (-.4, -.065, 2.53), M['line'], row, .01)
ROWS.append((row, key_obj, eq_obj, value_obj, stripe))
CONFIG_RAILS = [box('Port carries source key notes', (4.7, .28, 1.15), (-6.25, -.20, 3.1), M['ink'], CONFIG, .04)]
LOGICAL_BINDING = curve('Reference resolves named resource', [(.6, -.12, 7.9), (7.1, -.12, 7.9), (7.1, -.12, 3.1), (5.4, -.12, 3.1)], M['blue'], .055, CONFIG)
CONFIG_CONNECTION = curve('Mount becomes an interface', [(-4.0, -.08, 3.1), (-3.4, -.08, 3.1), (-3.0, -.08, 3.1)], M['blue'], .055, CONFIG)
HTTPS_LABEL = text('HTTPS transport identity', 'HTTPS', .43, (-3.6, -2.1, .025), M['blue_text'], SYSTEM, bold=True)
HTTPS_LABEL.rotation_euler = (0,0,0)


def hide(obj, value=True):
    obj.hide_render = value


def update(t):
    t = clamp(t, 0, PLAN['video']['duration'] - 1 / FPS)
    visible(SYSTEM, True)
    visible(CONFIG, False)
    for obj in (COMMAND, OUTPUT, CLIENT_RETURN, SELECTION, SELECT_LABEL, PACKET):
        hide(obj)
    hide(LAPTOP_CONFIG, False)
    GATEWAY.location = (1.4, .4, .08)
    LAPTOP.location = (-7, -2.6, .12)
    PHONE.location = (-4.5, 4.1, .12)
    SERVER.location = (-9.4, 5.7, .12)
    CLIENT.location = (8.5, -.1, .12)
    SYSTEM.rotation_euler = (0, 0, 0)
    SYSTEM.location = (0, 0, 0)
    for p in PORTS:
        p.data.materials[0] = M['ink']
    for p in PORT_LABELS:
        hide(p, False)
    for i, route in enumerate(ROUTES):
        route.data.bevel_factor_end = 1
    UPLINK.data.bevel_factor_end = 1
    CONFIG.location = (0, 0, 0)
    CONFIG.rotation_euler = (0, 0, 0)
    for row, key, eq, value, stripe in ROWS:
        row.location = (0, 0, 0)
        key.location.x = -8.1
        key.location.y = -.04
        key.rotation_euler = (PI / 2, 0, 0)
        key.data.materials[0] = M['ink']
        eq.scale = (1, 1, 1)
        value.location.y = -.04
        stripe.scale.x = 1
        hide(stripe)
    for port in CONFIG_RAILS:
        hide(port)
        port.location.x = -6.25
    LOGICAL_BINDING.data.bevel_factor_end = 0

    if t < 6.8:
        # The code line begins on its actual publisher's display.
        p = smooth((t - .25) / 2.7)
        camera(lerp((-6.7, -8.2, 3.3), (12.5, -29.0, 18.5), p), lerp((-7, -1.32, 1.9), (-.4, 1.1, 2.0), p), mix(56, 45, p))
        GATEWAY.location.z = .08 - 7 * (1 - out((t-.55)/1.1))
        PHONE.location.z = .12 - 5 * (1 - out((t-.9)/1.2))
        SERVER.location.z = .12 - 5 * (1 - out((t-1.25)/1.2))
        CLIENT.location.z = .12 - 5 * (1 - out((t-1.6)/1.2))
        for i, route in enumerate(ROUTES):
            route.data.bevel_factor_end = out((t-EVENTS[['laptop-connect','phone-connect','server-connect'][i]]+.25)/.65)
        UPLINK.data.bevel_factor_end = out((t-EVENTS['endpoint-ready']+.2)/.65)
    elif t < 14.8:
        visible(SYSTEM, False)
        visible(CONFIG, True)
        for port in CONFIG_RAILS:
            hide(port)
        p = smooth((t-6.8)/.7)
        camera(lerp((0, -19.5, 8.8), (0, -23.3, 6.0), p), (0, 0, 5.8), 44)
        CONFIG.rotation_euler.z = mix(-.025, 0, p)
        LOGICAL_BINDING.data.bevel_factor_end = out((t-EVENTS['resource-focus'])/1.25)
        if t > EVENTS['mounts-focus']:
            q = smooth((t-EVENTS['mounts-focus'])/2.8)
            camera(lerp((0, -23.3, 6), (9.2, -23.1, 9.5), q), (0, 0, 5.2), 44)
            for i, (row, key, eq, value, stripe) in enumerate(ROWS):
                r = out((t-10.6-i*.24)/1.1)
                key.data.materials[0] = M['white'] if r > .3 else M['ink']
                key.location.y = -.04 - r*1.0
                key.location.x = -8.1 + r*.25
                CONFIG_RAILS[i].location.y = -.20 - r*.55
                hide(CONFIG_RAILS[i], r < .15)
                value.location.y = -.04
                eq.scale = (1, 1, 1+r*.8)
                stripe.scale.x = 1-r*.25
            LOGICAL_BINDING.data.bevel_factor_end = 1
        if t > 13.75:
            q = smooth((t-13.75)/1.05)
            CONFIG.location.x = -q*21
    elif t < 21:
        p = smooth((t-14.8)/6.2)
        camera(lerp((-15.2, -22.2, 14.1), (16.5, -24.6, 17.8), p), (.2, 1.5, 2), 45)
        for i, route in enumerate(ROUTES):
            route.data.bevel_factor_end = out((t-14.8-i*.25)/.7)
        if t < 15.5:
            GATEWAY.location.z = mix(-1.4,.08,out((t-14.8)/.7))
    elif t < 28.5:
        hide(PORT_LABELS[2])
        hide(SELECTION, False)
        hide(SELECT_LABEL, False)
        q = out((t-EVENTS['gateway-select'])/.5)
        SELECTION.scale.x = max(.001, q)
        SELECT_LABEL.scale = (1,1,1)
        SELECT_LABEL.location.z = 2.15
        if t < 24.8:
            p = smooth((t-21)/1.1)
            camera(lerp((16.5,-24.6,17.8), (2.0,-14.2,6.4),p), lerp((.2,1.5,2),(1.4,.4,3.4),p), mix(45,51,p))
            if t >= EVENTS['request-depart']:
                hide(PACKET, False)
                u = clamp((t-EVENTS['request-depart'])/1.4)
                PACKET.location = path_position(OUT_PATH, 1-u)
        else:
            p = smooth((t-24.8)/.7)
            camera(lerp((2,-14.2,6.4),(-7.0,-8.0,3.1),p), lerp((1.4,.4,3.4),(-7,-1.3,1.95),p), mix(51,52,p))
            hide(LAPTOP_CONFIG)
            hide(COMMAND, t < EVENTS['command'])
            hide(OUTPUT, t < EVENTS['stdout'])
            if t < 25.5:
                hide(PACKET, False)
                PACKET.location = path_position(PATHS[0], 1-clamp((t-24.8)/.7))
    else:
        hide(LAPTOP_CONFIG)
        hide(COMMAND, False)
        hide(OUTPUT, False)
        p = smooth((t-28.5)/4.0)
        camera(lerp((-7,-8,3.1),(17,-25,17.6),p),lerp((-7,-1.3,1.95),(.4,1.4,2.3),p),mix(52,45,p))
        if t < 31.4:
            hide(PACKET, False)
            if t < 30.3:
                PACKET.location = path_position(PATHS[0], clamp((t-28.5)/1.8))
            else:
                PACKET.location = path_position(OUT_PATH, clamp((t-30.3)/1.1))
        hide(CLIENT_RETURN, t < EVENTS['response-arrive'])
        if t > 34.4:
            q = smooth((t-34.4)/4.3)
            camera(lerp((17,-25,17.6),(13.8,-26.2,16.7),q),(.3,1.4,2.2),45)
        if t > 39.1:
            # Hold the resolved product relationship; finish sound into this frame.
            camera((13.8,-26.2,16.7),(.3,1.4,2.2),45)

    SCENE.frame_set(round(t * FPS) + 1)
    bpy.context.view_layer.update()


def main():
    args = sys.argv[sys.argv.index('--') + 1:] if '--' in sys.argv else []
    parser = argparse.ArgumentParser()
    parser.add_argument('--stills')
    parser.add_argument('--start', type=int, default=0)
    parser.add_argument('--end', type=int, default=round(PLAN['video']['duration'] * FPS))
    parser.add_argument('--width', type=int, default=1920)
    parser.add_argument('--samples', type=int, default=12)
    parser.add_argument('--output', default='output/frames')
    parser.add_argument('--save-scene', action='store_true')
    parser.add_argument('--export', action='store_true')
    options = parser.parse_args(args)
    SCENE.render.resolution_x = options.width
    SCENE.render.resolution_y = round(options.width * 9 / 16)
    SCENE.eevee.taa_render_samples = options.samples
    outdir = ROOT / options.output
    outdir.mkdir(parents=True, exist_ok=True)
    if options.export:
        update(6.0)
        (ROOT/'output/stage-metadata.json').write_text(json.dumps({'paths':PATHS,'out_path':OUT_PATH,'source':'scene.py','coordinate_system':'Blender Z-up'},indent=2)+'\n')
        for obj in SCENE.objects:
            obj.hide_render = False
            obj.hide_viewport = False
        bpy.ops.object.select_all(action='DESELECT')
        for obj in SCENE.objects:
            if obj.type in {'FONT', 'CURVE'}:
                obj.select_set(True)
        bpy.context.view_layer.objects.active = next(o for o in SCENE.objects if o.select_get())
        bpy.ops.object.convert(target='MESH')
        bpy.ops.export_scene.gltf(filepath=str(ROOT/'output/ssmcp-stage.glb'), export_format='GLB', export_apply=True, export_cameras=False, export_lights=False, export_extras=True)
        print('Exported native geometry to output/ssmcp-stage.glb', flush=True)
        return
    if options.save_scene:
        update(5.8)
        bpy.ops.wm.save_as_mainfile(filepath=str(ROOT/'output/configuration-stage.blend'))
    moments = [(float(t), f'still-{float(t):05.2f}.png') for t in options.stills.split(',')] if options.stills else [(f/FPS, f'{f:05d}.png') for f in range(options.start, options.end)]
    begin = time.monotonic()
    for i, (at, name) in enumerate(moments):
        update(at)
        SCENE.render.filepath = str(outdir / name)
        bpy.ops.render.render(write_still=True)
        print(json.dumps({'time':at,'frame':i,'total':len(moments),'path':str(outdir/name),'elapsed':round(time.monotonic()-begin,2)}),flush=True)


if __name__ == '__main__':
    main()
