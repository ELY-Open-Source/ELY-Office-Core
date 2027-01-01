"""Lay a film of PowerPoint beside the frames of EOC: powerpoint_film.py <film.mp4> <frames.raw> <frames a page> [names.txt]

The film comes from powerpoint_video.ps1, the frames from the show_film example of the eoc crate. Both show the
same deck, whose pages carry a red or blue mark by turns in their upper left corner. For each page this prints
the largest and the mean difference of the ink, in hundredths of the ink that either side shows.
"""
import subprocess
import sys

import numpy as np

WIDTH, HEIGHT = 480, 270


def frames(path):
    scale = f"scale={WIDTH}:{HEIGHT}:flags=area"
    process = subprocess.Popen(["ffmpeg", "-v", "error", "-i", path, "-vf", scale, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
                               stdout=subprocess.PIPE)
    while len(data := process.stdout.read(WIDTH * HEIGHT * 3)) == WIDTH * HEIGHT * 3:
        yield np.frombuffer(data, np.uint8).reshape(HEIGHT, WIDTH, 3)
    if process.wait():
        sys.exit("ffmpeg failed")


def pages(path):
    found, last = [], None
    for image in frames(path):
        red, _, blue = image[3:9, 3:9].reshape(-1, 3).mean(0)
        mark = "red" if red > 200 and blue < 70 else "blue" if blue > 200 and red < 70 else None
        if mark is None:
            continue
        if mark != last:
            found.append([])
            last = mark
        found[-1].append(image)
    return found


def ink(image):
    result = 255 - image.astype(np.int16)
    result[:20, :20] = 0
    # White comes out of the film as 252 to 255.
    result[result < 10] = 0
    return result


def main():
    film, raw, count = sys.argv[1], sys.argv[2], int(sys.argv[3])
    theirs = pages(film)
    ours = np.memmap(raw, np.uint8, "r").reshape(-1, count, HEIGHT, WIDTH, 3)
    names = open(sys.argv[4]).read().split("\n") if len(sys.argv) > 4 else [str(i + 1) for i in range(len(theirs))]
    print(f"film {len(theirs)} pages, EOC {len(ours)} pages")
    for name, film_page, our_page in zip(names, theirs, ours):
        worst = []
        for at, image in enumerate(film_page[:count]):
            a = ink(image)
            # The film shows a moment up to a frame earlier or later.
            near = [ink(our_page[i]) for i in range(max(0, at - 1), min(count, at + 2))]
            # Full ink of a small mark of 40 by 40 pixels keeps empty frames from dividing by nothing.
            parts = [abs(a - b).sum() / max(np.maximum(a, b).sum(), 40 * 40 * 255) for b in near]
            worst.append(min(parts))
        at = int(np.argmax(worst))
        print(f"{name}\t{100 * max(worst):.0f} at frame {at} of {len(film_page)}\t{100 * sum(worst) / len(worst):.0f}")


main()
