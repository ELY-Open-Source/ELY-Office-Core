"""Compare EOC's slides with what PowerPoint answered: powerpoint_compare.py <powerpoint-dir> <eoc-dir> [name...]

Both directories hold <name>.json and <name>/NNN.png, written by powerpoint_read.ps1 and by the
eoc-slides example. Distances are slide points. Prints one JSON object per deck.
"""
import json
import sys
from pathlib import Path


def leaves(shapes):
    for shape in shapes:
        yield shape
        yield from leaves(shape.get("members", []))


def box(corners):
    xs, ys = zip(*corners)
    return min(xs), min(ys), max(xs) - min(xs), max(ys) - min(ys)


def breaks(lines):
    """Text offsets at which a line ends, without the last one."""
    ends, at = [], 0
    for text in lines[:-1]:
        # Only PowerPoint returns the mark that ends a paragraph.
        text = text.rstrip("\r\n\v")
        ends.append(at + len(text.rstrip(" ")))
        at += len(text)
    return ends


def spread(values):
    if not values:
        return None
    ordered = sorted(abs(v) for v in values)
    pick = lambda q: round(ordered[min(len(ordered) - 1, int(q * len(ordered)))], 3)
    return {"count": len(ordered), "p50": pick(0.5), "p95": pick(0.95), "max": round(ordered[-1], 3),
            "within_half_point": round(sum(v <= 0.5 for v in ordered) / len(ordered), 4)}


def texts(answer, own):
    found = {"shapes": [], "left": [], "top": [], "width": [], "height": []}
    same = wanted = got = 0
    missing = []
    for number, (theirs, ours) in enumerate(zip(answer["slides"], own["slides"], strict=True), 1):
        named = {}
        for shape in ours["shapes"]:
            named.setdefault(shape["name"], []).append(shape)
        for shape in leaves(theirs["shapes"]):
            queue = named.get(shape["Name"])
            if not queue:
                missing.append([number, shape["Name"]])
                continue
            mine = queue.pop(0)
            if shape["Rotation"] == 0 and "members" not in shape:
                target = [shape[k] for k in ("Left", "Top", "Width", "Height")]
                found["shapes"] += [a - b for a, b in zip(box(mine["corners"]), target)]
            frame = shape.get("textFrame")
            if not frame or not mine["text"]:
                continue
            a = breaks([line["Text"] for line in frame["lines"]])
            b = breaks([line["text"] for line in mine["text"]["lines"]])
            same, wanted, got = same + len(set(a) & set(b)), wanted + len(a), got + len(b)
            if a != b or shape["Rotation"]:
                continue
            for line, own_line in zip(frame["lines"], mine["text"]["lines"]):
                target = [line[k] for k in ("BoundLeft", "BoundTop", "BoundWidth", "BoundHeight")]
                for key, x, y in zip(("left", "top", "width", "height"), box(own_line["corners"]), target):
                    found[key].append(x - y)
    score = round(2 * same / (wanted + got), 4) if wanted + got else None
    return {"missing": missing, "line_break_score": score, "line_breaks": [same, wanted, got]} | {
        key: spread(values) for key, values in found.items()}


def pixels(theirs, ours):
    import numpy as np
    from PIL import Image
    from skimage.metrics import structural_similarity

    rows, absent = [], []
    for path in sorted(theirs.glob("*.png")):
        if not (ours / path.name).is_file():
            absent.append(path.stem)
            continue
        a, b = (np.asarray(Image.open(p).convert("RGB")) for p in (path, ours / path.name))
        if a.shape != b.shape:
            sys.exit(f"{path.name}: {a.shape} and {b.shape}")
        off = np.abs(a.astype(int) - b).max(2)
        rows.append((path.stem, float(structural_similarity(a, b, channel_axis=2)), float((off > 32).mean())))
    if not rows:
        sys.exit(f"{ours}: no page to compare")
    ssim, share = [r[1] for r in rows], [r[2] for r in rows]
    worst = sorted(rows, key=lambda r: r[1])[:3]
    return {"pages": len(rows), "not_compared": absent,
            "ssim_mean": round(sum(ssim) / len(ssim), 5), "ssim_min": round(min(ssim), 5),
            "pages_from_0.995": sum(v >= 0.995 for v in ssim),
            "pixels_off_by_32": round(sum(share) / len(share), 5),
            "worst": [[n, round(s, 5), round(p, 5)] for n, s, p in worst]}


def main():
    answers, owns = Path(sys.argv[1]), Path(sys.argv[2])
    names = sys.argv[3:] or sorted(p.stem for p in answers.glob("*.json"))
    for name in names:
        answer, own = (json.loads((folder / f"{name}.json").read_text("utf-8")) for folder in (answers, owns))
        result = {"deck": name, "judge": answer["application"], **texts(answer, own)}
        if (answers / name).is_dir():
            result["pixels"] = pixels(answers / name, owns / name)
        print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
