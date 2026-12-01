#!/usr/bin/env python3
"""Reads a recording made by drm-scanout-record and reports what reached the screen.

    scanout_scan.py <recording.bin> [--scene-height 0.75] [--threshold 0.3]

- Frames presented: every framebuffer the display showed, per second.
- Scene frames: frames whose upper part (the top --scene-height of the
  screen, above a playback bar) differs from the last scene frame by more
  than --threshold on average (0 to 255 per channel). On a page that shows a
  visualizer at a tier's rate, frames presented beyond the scene frames are
  frames something else asked for.
- Flashes: scene frames A, X, B where X differs from both A and B by more
  than 3 times the median change and A and B are close to each other.
- Jumps: single changes larger than 5 times the median change. Camera cuts
  and beats show here too; look at the frames before calling one a fault.
- Other frames: frames presented that are not scene frames, and of those
  the ones whose pixels all match the frame before, with their times.

Needs numpy.
"""

import argparse
import struct

import numpy as np


def read(path):
    data = open(path, "rb").read()
    width, height = struct.unpack_from("<II", data, 0)
    size = width * height * 3
    offset = 8
    times, frames = [], []
    while offset + 12 + size <= len(data):
        time_ns, _ = struct.unpack_from("<QI", data, offset)
        offset += 12
        frames.append(np.frombuffer(data, np.uint8, size, offset).reshape(height, width, 3))
        offset += size
        times.append(time_ns / 1e9)
    return np.array(times), frames


def mean_change(a, b):
    return float(np.mean(np.abs(a.astype(np.float32) - b.astype(np.float32))))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("recording")
    parser.add_argument("--scene-height", type=float, default=0.75)
    parser.add_argument("--threshold", type=float, default=0.3)
    args = parser.parse_args()

    times, frames = read(args.recording)
    if len(frames) < 2:
        print(f"{len(frames)} frames recorded")
        return
    rows = int(frames[0].shape[0] * args.scene_height)
    scene = [f[:rows] for f in frames]
    span = times[-1] - times[0]

    kept = [0]
    unchanged = []
    for i in range(1, len(frames)):
        if mean_change(scene[i], scene[kept[-1]]) > args.threshold:
            kept.append(i)
        elif np.array_equal(frames[i], frames[i - 1]):
            unchanged.append(round(float(times[i] - times[0]), 2))
    seq = [scene[i] for i in kept]
    at = [float(t) for t in times[kept] - times[0]]
    changes = np.array([mean_change(seq[i], seq[i + 1]) for i in range(len(seq) - 1)])
    median = float(np.median(changes)) if len(changes) else 0.0

    flashes = []
    for i in range(1, len(seq) - 1):
        before, after = changes[i - 1], changes[i]
        across = mean_change(seq[i - 1], seq[i + 1])
        if before > 3 * median and after > 3 * median and across < 0.5 * min(before, after):
            flashes.append((round(at[i], 2), round(float(before), 1), round(float(after), 1), round(across, 1)))
    jumps = [(round(at[i + 1], 2), round(float(c), 1)) for i, c in enumerate(changes) if c > 5 * median]

    print(f"frames presented: {len(frames)} ({len(frames) / span:.1f}/s over {span:.1f} s)")
    print(f"scene frames: {len(seq)} ({len(seq) / span:.1f}/s), median change {median:.2f}")
    print(f"flashes: {len(flashes)} {flashes[:8]}")
    print(f"jumps: {len(jumps)} {jumps[:10]}")
    print(f"other frames: {len(frames) - len(seq)}, of which changed nothing: {len(unchanged)} {unchanged[:12]}")


if __name__ == "__main__":
    main()
