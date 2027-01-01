"""word_compare.py <word-dir> <eoc-dir>: agreement of physical pages and line starts, file by file.

Word's records come from word_read.ps1 -Lines, EOC's from the eoc-word example."""
import json
import re
import sys
from bisect import bisect_left, bisect_right
from pathlib import Path

# Note marks, drawing anchors, field marks and comment marks have no counterpart in EOC's paragraph text.
MARKS = re.compile("[\x01\x02\x05\x07\x08\x13\x14\x15\r]")


def plain(text):
    # A section break ends its paragraph with a form feed instead of a carriage return.
    return MARKS.sub("", text.removesuffix("\x0c")).replace("\x0b", "\n").replace("\x0c", "\n").replace("\x0e", "\n")


def word(record):
    """Paragraphs as (text, {character offset: page}, whether the offsets are exact). Row ends are left out."""
    layout = record["layout"]
    starts = [p[0] for p in layout["paragraphs"]]
    lines = [{} for _ in starts]
    spans = [(begin, end, page) for page, story, _, stop, _, _, _, _, _, begins, *_ in layout["fragments"] if story == 1
             for begin, end in zip(begins, [*begins[1:], stop])]
    for at, _, page in spans:
        index = bisect_right(starts, at) - 1
        lines[index].setdefault(at - starts[index], page)
    # A table row is one line under its first cell. The other cells of the row lie inside its range.
    for at, end, page in spans:
        for index in range(bisect_right(starts, at), bisect_left(starts, end)):
            lines[index].setdefault(0, page)
    found = []
    for (start, end, text, *row), own in zip(layout["paragraphs"], lines):
        if text == "\r\x07" and (not row or row[0]):
            continue
        exact = end - start == len(text) - text.count("\r\x07") and not MARKS.search(text.rstrip("\r\x07"))
        found.append((plain(text), own, exact))
    return found


def unproven(record):
    """Samples of Range.Information that disagree with the pages derived from the rectangles."""
    layout = record["layout"]
    kept = [i for i, p in enumerate(layout["paragraphs"]) if not (p[2] == "\r\x07" and (len(p) < 4 or p[3]))]
    pages = {layout["paragraphs"][i][0]: set(p[1].values()) for i, p in zip(kept, word(record))}
    return sum(i in pages and {first, last} != {min(pages[i], default=0), max(pages[i], default=0)}
               for i, first, last, *_ in layout["checks"])


def eoc(record):
    found = []
    for item in record["paragraphs"]:
        text, base = item["text"], 0
        data = text.encode()
        parts = text.split("\n") if item["cell"] else [text]
        for part in parts:
            size = len(part.encode())
            own = {}
            for page, byte, _ in item["lines"]:
                if base <= byte <= base + size and (byte < base + size or not size or len(parts) == 1):
                    own.setdefault(len(data[base:byte].decode()), page)
            found.append((part, own, True))
            base += size + 1
    return found


def first_lines(paragraphs):
    starts = {}
    for index, (_, lines, _) in enumerate(paragraphs):
        for at, page in lines.items():
            starts.setdefault(page, (index, at))
    return starts


def compare(reference, ours):
    left, right = word(reference), eoc(ours)
    if [p[0] for p in left] != [p[0] for p in right]:
        at = next((i for i, (a, b) in enumerate(zip(left, right)) if a[0] != b[0]), min(len(left), len(right)))
        return {"texts": (len(left), len(right)), "first": at, "word": left[at:at + 1], "eoc": right[at:at + 1]}
    ends = [(set(a[1].values()), set(b[1].values())) for a, b in zip(left, right)]
    same = [bool(a) and bool(b) and min(a) == min(b) and max(a) == max(b) for a, b in ends]
    pages = first_lines(left), first_lines(right)
    exact = [i for i, a in enumerate(left) if a[2]] if reference["layout"].get("lines", True) else []
    breaks = [(i, at) for i in exact for at in left[i][1] if at], [(i, at) for i in exact for at in right[i][1] if at]
    both = len(set(breaks[0]) & set(breaks[1]))
    result = {"pages": (reference["layout"]["pages"], ours["pages"]), "paragraphs": len(same), "same_page": sum(same),
              "page_starts": sum(pages[1].get(n) == at for n, at in pages[0].items()), "breaks": tuple(map(len, breaks)),
              "same_breaks": both, "unproven": unproven(reference)}
    if False in same:
        at = same.index(False)
        result["first"] = {"paragraph": at, "text": left[at][0][:40], "word": left[at][1], "eoc": right[at][1]}
    return result


def main():
    reference, ours = map(Path, sys.argv[1:3])
    total = [0] * 6
    for path in sorted(reference.glob("*.docx.json")):
        record = json.loads(path.read_text("utf-8-sig"))
        other = ours / path.name
        if record.get("error") or not other.is_file():
            print(path.name, "word:", record.get("error") or "read", "eoc:", "read" if other.is_file() else "refused")
            if not record.get("error"):
                total[0] += len(word(record))
                total[2] += record["layout"]["pages"]
            continue
        result = compare(record, json.loads(other.read_text("utf8")))
        print(path.name, json.dumps(result, ensure_ascii=False))
        total[0] += result.get("paragraphs") or result["texts"][0]
        total[1] += result.get("same_page", 0)
        total[2] += record["layout"]["pages"]
        total[3] += result.get("page_starts", 0)
        total[4] += sum(result.get("breaks", (0, 0)))
        total[5] += 2 * result.get("same_breaks", 0)
    for name, count, of in (("paragraphs on the same pages", 1, 0), ("pages with the same first text", 3, 2), ("line breaks", 5, 4)):
        print(f"{name}: {total[count]}/{total[of]} = {100 * total[count] / max(total[of], 1):.2f}%")


if __name__ == "__main__":
    main()
