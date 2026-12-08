#!/usr/bin/env python3
"""Render the original SSMCP score from the film's shared semantic event clock.

Requires Python 3, NumPy, SciPy and FFmpeg. No downloaded sound samples.
Music, effects and ambience remain separate. The master applies a measured
two-pass loudness adjustment; its settings and encoded AAC measurements are
written alongside the delivery WAV.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess

import numpy as np
from scipy.io import wavfile
from scipy.signal import butter, fftconvolve, sosfilt


def smoothstep(x):
    x = np.clip(x, 0.0, 1.0)
    return x * x * (3.0 - 2.0 * x)


class Score:
    def __init__(self, plan, config):
        self.plan = plan
        self.config = config
        self.sr = int(config["sample_rate"])
        self.duration = float(plan["video"]["duration"])
        self.n = round(self.duration * self.sr)
        self.events = {e["id"]: float(e["at"]) for e in plan["events"]}
        self.shots = {s["id"]: s for s in plan["shots"]}
        self.rng = np.random.default_rng(config["seed"])
        self.buses = {name: np.zeros((self.n, 2), np.float64)
                      for name in ("music", "effects", "ambience")}
        self.cues = []

    def at(self, event):
        return self.events[event]

    def time(self, duration):
        return np.arange(round(duration * self.sr), dtype=np.float64) / self.sr

    def envelope(self, t, attack=0.003, release=0.03):
        return smoothstep(t / attack) * smoothstep((t[-1] - t) / release)

    @staticmethod
    def hz(note):
        return 440.0 * 2 ** ((note - 69) / 12)

    def filter(self, data, cutoff, kind="lowpass", order=2):
        sos = butter(order, cutoff, btype=kind, fs=self.sr, output="sos")
        return sosfilt(sos, data, axis=0)

    def stereo(self, data, pan=0.0):
        # Equal-power panning, limited to the centre 70% by the score.
        a = (np.clip(pan, -1, 1) + 1) * np.pi / 4
        return data[:, None] * np.array([np.cos(a), np.sin(a)])

    def add(self, bus, at, data, gain=1.0, pan=0.0):
        if data.ndim == 1:
            data = self.stereo(data, pan)
        start = round(at * self.sr)
        end = start + len(data)
        if start < 0 or end > self.n:
            raise ValueError(f"Unplanned crop: {bus}, {at:.4f}, {len(data)/self.sr:.4f}s")
        self.buses[bus][start:end] += gain * data

    def mark(self, event, kind, duration, *, offset=0.0, anchor=0.0):
        at = self.at(event) + offset - anchor
        self.cues.append({"event": event, "kind": kind, "start": at,
                          "audible_anchor": self.at(event) + offset,
                          "duration": duration, "asset_anchor": anchor,
                          "evidence": "designed, synthesized"})
        return at

    def pluck(self, note, duration=.85, brightness=1.0):
        t = self.time(duration)
        f = self.hz(note)
        # A decaying FM strike opens into a softer harmonic body.
        mod = (1.5 * brightness) * np.exp(-t * 15) * np.sin(2 * np.pi * f * 2.01 * t)
        signal = np.sin(2 * np.pi * f * t + mod)
        signal += .19 * np.sin(2 * np.pi * f * 2.002 * t) * np.exp(-t * 7)
        signal += .065 * np.sin(2 * np.pi * f * 3.01 * t) * np.exp(-t * 10)
        signal *= np.exp(-t / (.14 + duration * .18))
        return signal * self.envelope(t, .0018, .035)

    def bass(self, note, duration):
        t = self.time(duration)
        f = self.hz(note)
        phase = 2 * np.pi * (f * t + .28 * (1 - np.exp(-t * 30)))
        # Harmonics preserve the bass identity on small speakers.
        signal = np.sin(phase) + .34 * np.sin(2 * phase) + .1 * np.sin(3 * phase)
        signal = np.tanh(signal * 1.15) / 1.15
        signal *= np.exp(-t * 3.8) * self.envelope(t, .006, .06)
        return self.filter(signal, 1200)

    def kick(self):
        t = self.time(.32)
        phase = 2 * np.pi * (47 * t + 1.75 * (1 - np.exp(-t * 44)))
        low = np.sin(phase) * np.exp(-t * 17)
        attack = self.filter(self.rng.normal(0, 1, len(t)), 2100) * np.exp(-t * 250) * .09
        return (low + attack) * self.envelope(t, .001, .025)

    def hat(self, soft=False):
        t = self.time(.075 if soft else .11)
        n = self.rng.normal(0, 1, len(t))
        n = self.filter(n, [4200, 10500], "bandpass")
        n += .2 * np.sin(2 * np.pi * 7321 * t)
        return n * np.exp(-t * (65 if soft else 38)) * self.envelope(t, .001, .015)

    def rim(self):
        t = self.time(.18)
        body = (np.sin(2 * np.pi * 1670 * t) * np.exp(-t * 65)
                + .56 * np.sin(2 * np.pi * 2477 * t) * np.exp(-t * 92))
        noise = self.filter(self.rng.normal(0, 1, len(t)), [800, 6200], "bandpass")
        return (body * .43 + noise * .3 * np.exp(-t * 78)) * self.envelope(t, .0008, .02)

    def latch(self, pitch=1.0, duration=.23):
        t = self.time(duration)
        noise = self.filter(self.rng.normal(0, 1, len(t)), [1200, 7000], "bandpass")
        body = np.zeros_like(t)
        for f, amp, decay in [(410, .6, 24), (1120, .28, 39), (2410, .11, 71)]:
            body += amp * np.sin(2 * np.pi * f * pitch * t) * np.exp(-t * decay)
        dry = noise * np.exp(-t * 180) * .25
        return (body + dry) * self.envelope(t, .0008, .025)

    def texture(self, duration, upward=True):
        t = self.time(duration)
        noise = self.filter(self.rng.normal(0, 1, len(t)), [400, 5300], "bandpass")
        # One narrow spatial preparation, not an impact on every cut.
        env = np.sin(np.pi * t / duration) ** 2
        motion = 0.7 + .3 * np.sin(2 * np.pi * (18 * t + 12 * t * t / duration))
        signal = noise * env * motion
        if not upward:
            signal = signal[::-1].copy()
        return signal * .18

    def pad(self, notes, duration, breadth=.45):
        t = self.time(duration)
        result = np.zeros((len(t), 2), np.float64)
        for i, note in enumerate(notes):
            f = self.hz(note)
            for ch, cents in enumerate([-.75, .75]):
                detune = 2 ** (cents / 1200)
                wave = np.sin(2 * np.pi * f * detune * t + .2 * i)
                wave += .13 * np.sin(2 * np.pi * f * detune * 2 * t + .7)
                result[:, ch] += wave / len(notes)
        # Correlated fundamental content remains audible in mono.
        result *= (0.85 + .15 * np.sin(2 * np.pi * .21 * t))[:, None]
        result *= self.envelope(t, min(.9, duration * .23), min(1.25, duration * .35))[:, None]
        return self.filter(result, 2600)

    def reverb(self, bus, amount, length, seed):
        # Original, deterministic diffuse room impulse with spaced early reflections.
        rng = np.random.default_rng(seed)
        t = self.time(length)
        ir = np.zeros((len(t), 2))
        late = self.filter(rng.normal(0, 1, (len(t), 2)), [450, 6100], "bandpass")
        late *= np.exp(-t * 8.2 / length)[:, None]
        late *= smoothstep((t - .032) / .05)[:, None]
        late *= .0028
        ir += late
        for delay, amp in [(.017, .11), (.029, .081), (.047, .058), (.071, .039), (.109, .024)]:
            for ch in range(2):
                at = round((delay + ch * .0031) * self.sr)
                ir[at, ch] += amp
        dry = self.buses[bus]
        wet = np.column_stack([fftconvolve(dry[:, ch], ir[:, ch])[:self.n] for ch in range(2)])
        self.buses[bus] = dry + amount * wet

    def music(self):
        motifs = self.config["motifs"]
        beat = 60 / self.config["tempo"]
        # Five authored bars: the last two change the register and leave a rest.
        phrase = ["bass_a", "bass_b", "bass_a", "bass_c", "bass_b"]
        first = self.shots["mounts"]["start"]
        for bar, motif in enumerate(phrase):
            start = first + 4 * beat * bar
            for pos, note, dur in motifs[motif]:
                if bar == 4 and pos > 2.5:
                    continue
                self.add("music", start + pos * beat, self.bass(note, dur + .11), .24)
            for pos, amp in [(0, .24), (1.75, .16), (2.5, .21)]:
                self.add("music", start + pos * beat, self.kick(), amp)
            for step in range(8):
                if (bar + step) % 5 == 0:
                    continue
                pan = -.24 if step % 2 else .27
                self.add("music", start + step * beat / 2 + .13,
                         self.hat(step % 2 == 0), .045 if step % 2 else .027, pan)
            for pos in [1, 3]:
                self.add("music", start + pos * beat, self.rim(), .065, .1)

        # A separate response phrase keeps the bass relationship but reverses the upper motif.
        second = self.at("return-depart")
        for bar, motif in enumerate(["bass_c", "bass_a", "bass_b", "bass_c", "bass_a"]):
            start = second + 4 * beat * bar
            for pos, note, dur in motifs[motif]:
                self.add("music", start + pos * beat, self.bass(note, dur + .12), .23)
            for pos, amp in [(0, .22), (1.5, .13), (2.75, .18)]:
                self.add("music", start + pos * beat, self.kick(), amp)
            for step in [1, 3, 4, 6, 7]:
                self.add("music", start + step * beat / 2,
                         self.hat(step % 2 == 0), .038, (-1 if step % 2 else 1) * .25)
            self.add("music", start + 1.5, self.rim(), .052, -.15)

        # Sparse high notes are composed responses, not a constant arpeggiator.
        phrases = [("mount-entry", [64, 71, 66], [0.62, 1.37, 2.12], .071),
                   ("device-select", [67, 74, 71, 66], [.8, 1.55, 2.05, 3.3], .063),
                   ("return-depart", [66, 71, 64], [.7, 1.45, 2.2], .072),
                   ("scope-open", [62, 67, 66], [.9, 1.65, 3.15], .061)]
        for event, notes, offsets, gain in phrases:
            for i, (note, off) in enumerate(zip(notes, offsets)):
                self.add("music", self.at(event) + off, self.pluck(note, 1.2, .4), gain, [-.28, .3, .05, -.15][i])

        # Harmonic continuity extends over cuts but withdraws beneath the actual command.
        pads = [("signal", [40, 52, 59, 66], .8, .072),
                ("mounts", [40, 55, 59, 66], .6, .062),
                ("route", [43, 55, 62, 66], .5, .065),
                ("execute", [40, 59, 66], 0.0, .038),
                ("return", [36, 52, 59, 62], .6, .064),
                ("scope", [43, 55, 59, 66], .6, .067),
                ("resolve", [40, 52, 59, 66], -.2, .08)]
        for shot_id, notes, overlap, gain in pads:
            shot = self.shots[shot_id]
            dur = shot["end"] - shot["start"] + overlap
            self.add("music", shot["start"], self.pad(notes, dur), gain)

    def effects(self):
        latched = [("cursor-open", 1.0, .20), ("brand-lock", .73, .16),
                   ("mount-join", 1.16, .14), ("device-select", 1.31, .14),
                   ("path-arrive", .85, .12), ("command-enter", 1.45, .095),
                   ("scope-settle", .94, .14), ("identity-lock", .67, .18)]
        for event, pitch, gain in latched:
            at = self.mark(event, "damped mechanical contact", .23)
            self.add("effects", at, self.latch(pitch), gain, 0)

        # Four distinct registrations converge into one chord at the shared join.
        for i, note in enumerate(self.config["motifs"]["resource_entries"]):
            at = self.mark("mount-entry", "resource registration", .9, offset=i * .115)
            self.add("effects", at, self.pluck(note, .9, .65), .105, -.48 + i * .32)

        for event, notes, step in [("call-sent", "request", .105),
                                  ("stdout-arrive", "return", .095),
                                  ("return-arrive", "return", .125)]:
            for i, note in enumerate(self.config["motifs"][notes]):
                at = self.mark(event, "request/return pitched identity", .88, offset=i * step)
                self.add("effects", at, self.pluck(note, .88, .5), .105 if i == 0 else .077,
                         [-.2, .05, .26][i] if notes == "request" else [.26, .05, -.2][i])
                # A short, darker return is a deliberate spatial echo.
                self.add("effects", at + .155, self.filter(self.pluck(note, .65, .2), 1800),
                         .024, -.24 if notes == "request" else .24)

        for event, lead, duration in [("return-depart", .32, .64), ("scope-open", .23, .46)]:
            at = self.mark(event, "filtered spatial preparation", duration, anchor=lead)
            self.add("effects", at, self.texture(duration, event == "return-depart"), .10, -.1)

        # A conclusive voicing rests under the settled identity, with the tail intact.
        for i, note in enumerate([52, 59, 66, 76]):
            at = self.mark("identity-build", "resolution voice", 2.1, offset=i * .075)
            self.add("effects", at, self.pluck(note, 2.1, .3), .067, [-.22, .22, -.12, .1][i])
        self.add("effects", self.at("cursor-open"), self.bass(28, .62), .20)
        self.add("effects", self.at("identity-lock"), self.bass(28, 1.25), .13)

    def ambience(self):
        t = self.time(self.duration)
        noise = self.filter(self.rng.normal(0, 1, (self.n, 2)), [900, 4400], "bandpass")
        air = noise * (.7 + .3 * np.sin(2 * np.pi * .087 * t))[:, None]
        air *= self.envelope(t, 1.2, 2.0)[:, None]
        self.buses["ambience"] += air * .003

    def render(self):
        self.music()
        self.effects()
        self.ambience()
        self.reverb("music", .8, .9, 301)
        self.reverb("effects", .6, .52, 723)
        t = self.time(self.duration)
        # The final 60 ms is intentional silence after a completed, smoothly faded tail.
        fade = 1.0 - smoothstep((t - self.at("tail")) / (self.duration - .06 - self.at("tail")))
        for bus in self.buses:
            self.buses[bus] *= fade[:, None]
            self.buses[bus] = self.filter(self.buses[bus], 24, "highpass")
        return self.buses


def measure(path, target=-18, ceiling=-2):
    proc = subprocess.run(["ffmpeg", "-hide_banner", "-nostats", "-i", str(path),
                           "-af", f"loudnorm=I={target}:TP={ceiling}:LRA=9:print_format=json",
                           "-f", "null", "-"], capture_output=True, text=True, check=True)
    m = re.search(r'\{\s*"input_i"[\s\S]*?\}', proc.stderr)
    if not m:
        raise RuntimeError("FFmpeg returned no loudness result")
    return json.loads(m.group())


def main():
    parser = argparse.ArgumentParser()
    root = Path(__file__).resolve().parent
    parser.add_argument("--plan", type=Path, default=root / "plan.json")
    parser.add_argument("--config", type=Path, default=root / "score.json")
    parser.add_argument("--output", type=Path, default=root / "output" / "score.wav")
    args = parser.parse_args()
    plan = json.loads(args.plan.read_text())
    config = json.loads(args.config.read_text())
    if plan["video"]["audio"] == "forbidden":
        raise ValueError("This production explicitly forbids audio")
    score = Score(plan, config)
    buses = score.render()
    out = args.output.parent
    stems = out / "audio"
    stems.mkdir(parents=True, exist_ok=True)
    for name, data in buses.items():
        wavfile.write(stems / f"{name}.wav", score.sr, data.astype(np.float32))
    raw = sum(buses.values())
    raw_path = stems / "mix-unmastered.wav"
    wavfile.write(raw_path, score.sr, raw.astype(np.float32))
    first = measure(raw_path, config["target_lufs"], config["true_peak_ceiling_dbtp"])
    filt = (f"loudnorm=I={config['target_lufs']}:TP={config['true_peak_ceiling_dbtp']}:LRA=9:"
            f"measured_I={first['input_i']}:measured_TP={first['input_tp']}:"
            f"measured_LRA={first['input_lra']}:measured_thresh={first['input_thresh']}:"
            f"offset={first['target_offset']}:linear=true:print_format=json")
    norm = subprocess.run(["ffmpeg", "-hide_banner", "-nostats", "-y", "-i", str(raw_path),
                           "-af", filt, "-ar", str(score.sr), "-ac", "2", "-c:a", "pcm_s24le",
                           str(args.output)], capture_output=True, text=True, check=True)
    master_pass = json.loads(re.search(r'\{\s*"input_i"[\s\S]*?\}', norm.stderr).group())
    final = measure(args.output, config["target_lufs"], config["true_peak_ceiling_dbtp"])
    aac = stems / "score-aac-check.m4a"
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(args.output), "-c:a", "aac",
                    "-b:a", "192k", "-ar", str(score.sr), str(aac)], check=True)
    encoded = measure(aac, config["target_lufs"], config["true_peak_ceiling_dbtp"])
    sr, pcm = wavfile.read(args.output)
    samples = pcm.astype(np.float64) / (2 ** 31)
    rms = math.sqrt(float(np.mean(samples ** 2)))
    active = np.flatnonzero(np.max(np.abs(samples), axis=1) > 10 ** (-65 / 20))
    mono = samples.mean(axis=1)
    ratio = 20 * math.log10(math.sqrt(float(np.mean(mono ** 2))) / rms)
    tail = samples[-round(.05 * sr):]
    report = {
        "title": config["title"], "source": config["provenance"],
        "plan_sha256": hashlib.sha256(args.plan.read_bytes()).hexdigest(),
        "duration_seconds": len(samples) / sr, "sample_rate": sr, "channels": 2,
        "target": {"lufs_integrated": config["target_lufs"], "true_peak_ceiling_dbtp": config["true_peak_ceiling_dbtp"]},
        "normalization_type": master_pass["normalization_type"],
        "wav_measured": {"integrated_lufs": float(final["input_i"]), "true_peak_dbtp": float(final["input_tp"]), "loudness_range_lu": float(final["input_lra"])},
        "aac_192k_measured": {"integrated_lufs": float(encoded["input_i"]), "true_peak_dbtp": float(encoded["input_tp"]), "loudness_range_lu": float(encoded["input_lra"])},
        "signal_checks": {"sample_peak_dbfs": 20 * math.log10(float(np.max(np.abs(samples)))),
                          "first_sample_above_minus65_dbfs": int(active[0]) if len(active) else None,
                          "last_sample_above_minus65_dbfs": int(active[-1]) if len(active) else None,
                          "last_50ms_peak_dbfs": 20 * math.log10(max(float(np.max(np.abs(tail))), 1e-12)),
                          "mono_fold_rms_delta_db": ratio,
                          "stereo_correlation": float(np.corrcoef(samples.T)[0, 1])},
        "review": {"measured": "passed" if float(encoded["input_tp"]) < -1.5 else "failed",
                   "listening": "not reviewed", "normal_speed_film_playback": "not reviewed",
                   "limitation": "No actual listening was performed. Loudness, peaks, tails and fold-down measurements do not establish perceived sound quality."},
        "stems": ["audio/music.wav", "audio/effects.wav", "audio/ambience.wav"],
        "mix": "score.wav", "cues": score.cues,
        "sha256": hashlib.sha256(args.output.read_bytes()).hexdigest()
    }
    (out / "mix-report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({k: report[k] for k in ["duration_seconds", "sample_rate", "channels", "normalization_type", "wav_measured", "aac_192k_measured", "signal_checks", "review", "sha256"]}, indent=2))
    if report["review"]["measured"] != "passed":
        raise SystemExit("Encoded true-peak target failed")


if __name__ == "__main__":
    main()
