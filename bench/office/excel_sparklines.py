"""excel_sparklines.py <folder>: list what the pictures of excel_sparklines.ps1 show above and below each point.

Excel prints a sparkline as a picture of its cell with 200 pixels per inch. The heights are shares of the room between the
margins, 0 at its lower edge and 1 at its upper one. The color is the one of the longest stretch without another color, and
its place is the middle of it. A line ends in the middle of its first and last place, where a pixel can be half empty, so the
next pixel inside counts as well.

excel_sparklines.py <folder> heights: list the lengths of the columns of excel_spark_heights.ps1 in 1/600 inch.
"""
import sys
from pathlib import Path

import numpy as np
import pymupdf

PER_UNIT = 200 / 600
SIDE, EDGE = 8 * PER_UNIT, 16 * PER_UNIT
POINTS = {1: 6, 2: 6, 3: 4, 4: 1, 5: 5, 6: 3, 7: 4, 8: 3, 9: 40, 10: 3, 11: 5, 12: 5, 13: 3, 14: 3, 15: 4, 16: 4}


def pictures(path):
    document = pymupdf.open(path)
    for page in document:
        masks = {image[0]: image[1] for image in page.get_images(full=True)}
        for image in sorted(page.get_image_info(xrefs=True), key=lambda image: image["bbox"][1]):
            color, mask = (pymupdf.Pixmap(document, xref) for xref in (image["xref"], masks[image["xref"]]))
            shape = (color.height, color.width)
            # The first row of a picture is its lowest one.
            yield np.frombuffer(color.samples, np.uint8).reshape(*shape, color.n)[..., :3], np.frombuffer(mask.samples, np.uint8).reshape(shape) / 255


def main(folder):
    cases = [line.split("\t") for line in (folder / "sparklines.tsv").read_text("utf8").splitlines()[2:]]
    rows = ["row\ttype\tset\tchange\tpoints\tpoint\tcolor\tfrom\tto\tplace"]
    for (row, kind, numbers, change), (color, cover) in zip(cases, pictures(folder / "sparklines.pdf"), strict=True):
        count = (5 if change == "True" else 4) if numbers == "hidden" else 5 if change == "group" else POINTS[int(numbers)]
        height, width = cover.shape
        step = (width - 2 * SIDE) / count
        tones, often = np.unique((color[cover > 0.5] // 8).reshape(-1, 3), axis=0, return_counts=True)
        pure = {tuple(tone) for tone, times in zip(tones, often) if times > 3}
        for point in range(count):
            column = int(SIDE + step * (point + 0.5))
            inner = column + (kind == "1") * ((point == 0) - (point + 1 == count))
            seen = np.maximum(cover[:, column], cover[:, inner])
            if seen.max() < 0.5:
                rows.append(f"{row}\t{kind}\t{numbers}\t{change}\t{count}\t{point}\t-")
                continue
            full = np.nonzero(seen > 0.5 * seen.max())[0]
            # Parts of pixels at both ends count as such.
            low, high = full[0] + 1 - seen[full[0]] / seen.max(), full[-1] + seen[full[-1]] / seen.max()
            shown = np.where((cover[:, column] >= cover[:, inner])[:, None], color[:, column], color[:, inner])
            # Where two colors meet, a pixel shows a mixture that depends on its edges alone.
            clear = [pixel for pixel in full if tuple(shown[pixel] // 8) in pure] or list(full)
            stretches = [[clear[0]]]
            for before, pixel in zip(clear, clear[1:]):
                steps = np.abs(shown[pixel].astype(int) - shown[before])
                if pixel == before + 1 and steps.max() <= 16:
                    stretches[-1].append(pixel)
                else:
                    stretches.append([pixel])
            longest = max(stretches, key=len)
            tone = shown[longest[len(longest) // 2]]
            place = (longest[0] + longest[-1] + 1) / 2
            share = [(edge - EDGE) / (height - 2 * EDGE) for edge in (low, high, place)]
            rows.append(f"{row}\t{kind}\t{numbers}\t{change}\t{count}\t{point}\t{'%02X%02X%02X' % tuple(tone)}\t{share[0]:.3f}\t{share[1]:.3f}\t{share[2]:.3f}")
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


NUMBERS = {
    "1": (3, 7, 2, 9, 5, 6),
    "2": (-3, 4, -1, 6, 0, 2),
    "3": (-5, -2, -9, -4, -7, -3),
    "4": (10, 20, 30, 40, 50, 15),
    "5": (4, 0, 9, 2, 6, 3),
    "6": (3, 7, 2, 9, 5, 6),
    "7": (5, 8, 4, 12, 6, 10),
}


def heights(folder):
    cases = [line.split("\t") for line in (folder / "heights.tsv").read_text("utf8").splitlines()[1:]]
    rows = ["row\tset\theight\tlow\thigh\tpoint\tlength"]
    for (row, kind, numbers, size, low, high), (_, cover) in zip(cases, pictures(folder / "heights.pdf"), strict=True):
        # In lower rows a unit is too large a part of a column.
        if kind != "2" or float(size) < 60:
            continue
        step = (cover.shape[1] - 2 * SIDE) / 6
        # The sum over a column of pixels is its length, whatever part of a pixel its ends fill.
        lengths = [cover[:, int(SIDE + step * (point + 0.5))].sum() for point in range(6)]
        for point, length in enumerate(lengths):
            if NUMBERS[numbers][point]:
                rows.append(f"{row}\t{numbers}\t{size}\t{low}\t{high}\t{point}\t{length / PER_UNIT:.1f}")
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    (heights if sys.argv[2:] == ["heights"] else main)(Path(sys.argv[1]))
