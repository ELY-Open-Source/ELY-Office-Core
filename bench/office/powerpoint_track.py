"""Follow solid colours through a video: powerpoint_track.py <video> <width> <height> [left top right bottom]

Prints, for each frame and colour, the box in slide points and the painted area in square points.
"""
import subprocess
import sys

import numpy as np

COLOURS = {"red": (255, 0, 0), "green": (0, 160, 0), "blue": (0, 0, 255), "magenta": (255, 0, 255)}


def frames(path, width, height):
    size = width * height * 3
    process = subprocess.Popen(["ffmpeg", "-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
                               stdout=subprocess.PIPE)
    while len(data := process.stdout.read(size)) == size:
        yield np.frombuffer(data, np.uint8).reshape(height, width, 3).astype(int)
    if process.wait():
        sys.exit("ffmpeg failed")


def main():
    path, width, height = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
    area = [int(v) for v in sys.argv[4:8]] or [0, 0, width, height]
    left, top, right, bottom = area
    last = None
    for number, image in enumerate(frames(path, width, height)):
        part = image[top:bottom, left:right]
        found = []
        for name, colour in COLOURS.items():
            # The hue survives fading to white, so compare it apart from the saturation.
            ink = 255 - part
            wanted = 255 - np.array(colour)
            level = (ink * wanted).sum(2) / (wanted ** 2).sum()
            match = (level > 0.08) & (np.abs(ink - level[..., None] * wanted).max(2) < 40)
            ys, xs = np.nonzero(match)
            if len(xs) > 30:
                x0, x1, y0, y1 = xs.min() + left, xs.max() + left + 1, ys.min() + top, ys.max() + top + 1
                found.append(f"{name}[{x0},{y0},{x1},{y1}]x{level[match].mean():.2f}")
        text = " ".join(found)
        if text != last:
            print(number, text)
            last = text


main()
