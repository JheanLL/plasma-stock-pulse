"""Pure-Python MIT synthesized pleasant loopable alarm tones (zero binary assets or external deps)."""

from __future__ import annotations

import math
import os
import struct
import wave
from pathlib import Path

SAMPLE_RATE = 44100

TONE_PRESETS = ("pulse", "chime", "beacon", "classic")


def _cache_dir() -> Path:
    xdg_cache = os.environ.get("XDG_CACHE_HOME", "").strip()
    base = Path(xdg_cache).expanduser() if xdg_cache else (Path.home() / ".cache")
    return base / "plasma-stock-pulse" / "tones"


def _add_note(
    buf: list[float],
    start_sec: float,
    dur_sec: float,
    freq: float,
    amp: float = 0.45,
    overtone: float = 0.20,
    attack_sec: float = 0.012,
) -> None:
    start_idx = int(start_sec * SAMPLE_RATE)
    n_samples = int(dur_sec * SAMPLE_RATE)
    attack_n = max(1, int(attack_sec * SAMPLE_RATE))

    for i in range(n_samples):
        idx = start_idx + i
        if idx >= len(buf):
            break
        t = i / SAMPLE_RATE
        # Smooth attack + natural exponential decay (marimba/chime feel, zero harsh clicks)
        env_in = min(1.0, i / attack_n)
        env_out = math.exp(-4.8 * (i / max(1, n_samples)))
        env = env_in * env_out
        sig = (
            math.sin(2.0 * math.pi * freq * t)
            + overtone * math.sin(2.0 * math.pi * (freq * 2.0) * t)
            + (overtone * 0.35) * math.sin(2.0 * math.pi * (freq * 3.0) * t)
        )
        buf[idx] += amp * env * sig


def _render_preset_samples(preset: str) -> list[float]:
    name = preset.lower().strip()
    if name == "chime":
        # Warm marimba-like ascending triad (E5 -> G#5 -> B5), 1.0s cycle
        buf = [0.0] * int(1.0 * SAMPLE_RATE)
        _add_note(buf, 0.00, 0.34, 659.25, amp=0.42, overtone=0.22)
        _add_note(buf, 0.16, 0.36, 830.61, amp=0.38, overtone=0.18)
        _add_note(buf, 0.32, 0.48, 987.77, amp=0.42, overtone=0.15)
        return buf

    if name == "beacon":
        # Clean modern fintech double-ping (A5 + A5), 0.9s cycle
        buf = [0.0] * int(0.90 * SAMPLE_RATE)
        _add_note(buf, 0.00, 0.24, 880.0, amp=0.42, overtone=0.12)
        _add_note(buf, 0.22, 0.34, 1108.73, amp=0.36, overtone=0.10)
        return buf

    if name == "classic":
        # Crisp two-tone alert (G5 -> C6), 0.78s cycle
        buf = [0.0] * int(0.78 * SAMPLE_RATE)
        _add_note(buf, 0.00, 0.22, 783.99, amp=0.44, overtone=0.26)
        _add_note(buf, 0.24, 0.32, 1046.50, amp=0.44, overtone=0.22)
        return buf

    # Default "pulse": warm modern Apple/TradingView-style soft rhythmic chime (C5 -> G5), 0.85s cycle
    buf = [0.0] * int(0.85 * SAMPLE_RATE)
    _add_note(buf, 0.00, 0.32, 523.25, amp=0.42, overtone=0.16)
    _add_note(buf, 0.18, 0.44, 783.99, amp=0.44, overtone=0.14)
    return buf


def ensure_tone_wav(preset: str = "pulse") -> Path:
    """Generate (if needed) and return path to a cached 1-cycle WAV for continuous looping."""
    name = preset.lower().strip()
    if name not in TONE_PRESETS:
        name = "pulse"

    out_dir = _cache_dir()
    out_dir.mkdir(parents=True, exist_ok=True)
    wav_path = out_dir / f"{name}_v1.wav"
    if wav_path.is_file() and wav_path.stat().st_size > 1000:
        return wav_path

    samples = _render_preset_samples(name)
    peak = max((abs(s) for s in samples), default=1.0)
    scale = 0.82 / peak if peak > 0.82 else 1.0

    pcm = bytearray()
    for s in samples:
        val = max(-1.0, min(1.0, s * scale))
        pcm.extend(struct.pack("<h", int(val * 32767)))

    with wave.open(str(wav_path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(SAMPLE_RATE)
        wf.writeframes(bytes(pcm))

    return wav_path
