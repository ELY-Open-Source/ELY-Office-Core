import json
import struct
import subprocess
import sys
import tempfile
import unittest
from io import BytesIO
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bench"))
from gen import media, shows
sys.path.pop(0)

P = "{http://schemas.openxmlformats.org/presentationml/2006/main}"
A = "{http://schemas.openxmlformats.org/drawingml/2006/main}"
P14 = "{http://schemas.microsoft.com/office/powerpoint/2010/main}"
PRIVATE = "仅演讲者可见"


def slides(path):
    with ZipFile(path) as archive:
        count = sum(n.startswith("ppt/slides/slide") for n in archive.namelist())
        read = lambda kind, n: ET.fromstring(archive.read(f"ppt/{kind}s/{kind}{n}.xml"))
        return [(read("slide", n), read("notesSlide", n)) for n in range(1, count + 1)]


def text(root):
    return "".join(t.text or "" for t in root.iter(A + "t"))


def turn(root):
    found = next(root.iter(P + "transition"), None)
    return (None, None) if found is None else (found[0].tag[len(P):] if len(found) else None, found.get("advTm"))


def boxes(data):
    """The first box of each kind, by its path."""
    found, inner = {}, {b"moov", b"trak", b"mdia", b"minf", b"stbl"}

    def walk(start, end, path):
        while start < end:
            size, kind = struct.unpack(">I4s", data[start:start + 8])
            name = f"{path}/{kind.decode()}"
            found.setdefault(name, []).append(data[start + 8:start + size])
            if kind in inner:
                walk(start + 8, start + size, name)
            start += size
    walk(0, len(data), "")
    return found


class BenchShows(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.path = self.folder / "a.pptx"

    def test_ordinary_deck_content(self):
        result = shows.s1(self.path, "S1/1")
        pages = slides(self.path)
        self.assertEqual(len(pages), 30)
        notes = [text(n) for _, n in pages]
        self.assertEqual(len(set(notes)), 30)
        with ZipFile(self.path) as archive:
            layouts = [archive.read(f"ppt/slides/_rels/slide{n}.xml.rels").decode() for n in range(1, 31)]
            sizes = {struct.unpack(">2I", archive.read(n)[16:24]) for n in archive.namelist() if n.endswith(".png")}
        self.assertEqual(sizes, {(512, 512)})
        for number in (1, 2, 3):
            self.assertEqual(sum(f"slideLayout{number}.xml" in x for x in layouts), 10)
        for n, (root, _) in enumerate(pages, 1):
            self.assertEqual((len(list(root.iter(P + "sp"))), len(list(root.iter(P + "pic")))), (4, 2))
            self.assertEqual(len(list(root.iter(P + "graphicFrame"))), int(n % 5 == 0))
            self.assertEqual(turn(root), {1: (None, "1500"), 2: ("fade", None), 0: (None, None)}[n % 3])
            self.assertEqual(root.find(P + "timing") is not None, n % 3 == 1)
        self.assertEqual(result["facts"]["notes"], notes)

    def test_open_document_deck_declares_its_layers_and_fonts(self):
        shows.s1(self.path, "S1/1", open_document=True)
        draw, style = (f"{{urn:oasis:names:tc:opendocument:xmlns:{n}:1.0}}" for n in ("drawing", "style"))
        with ZipFile(self.path) as archive:
            parts = [ET.fromstring(archive.read(n)) for n in ("styles.xml", "content.xml")]
        layers = {n.get(draw + "name") for n in parts[0].iter(draw + "layer")}
        used = {n.get(draw + "layer") for part in parts for n in part.iter()} - {None}
        self.assertTrue(used and used <= layers)
        for part in parts:
            fonts = {n.get(style + "name") for n in part.iter(style + "font-face")}
            named = {n.get(style + key) for n in part.iter() for key in ("font-name", "font-name-asian")} - {None}
            self.assertTrue(named and named <= fonts)

    def test_timed_early_and_coinciding_advances(self):
        traces = shows.s1(self.path, "S1/1")["traces"]
        automatic, early, same = (traces[f"show.{n}"][0] for n in ("automatic", "early", "coincide"))
        spans = [(e["object"], e["from"], e["to"]) for e in automatic["expect"]["effects"]]
        self.assertEqual(spans, [("甲", 0, 400), ("乙", 0, 400), ("丙", 600, 1000)])
        for trace, begin, inputs in ((automatic, 2500, [0]), (early, 1700, [0, 1700]), (same, 2500, [0, 2500])):
            expect = trace["expect"]
            self.assertEqual((expect["turn_starts"], expect["turn_ends"], expect["turns"]), (begin, begin + 500, 1))
            self.assertEqual([i["at"] for i in trace["inputs"]], inputs)
            self.assertEqual(trace["surfaces"], ["preview", "show", "saved_and_reopened"])
            for sample in expect["samples"]:
                self.assertEqual(sample["page"], 1 if sample["at"] < begin else 2)
        samples = {s["at"]: s for s in automatic["expect"]["samples"]}
        self.assertEqual({k: v["progress"] for k, v in samples[200]["objects"].items()}, {"甲": 500, "乙": 500, "丙": 0})
        self.assertFalse(samples[600]["objects"]["丙"]["visible"])
        self.assertEqual(samples[800]["objects"]["丙"], {"progress": 500, "visible": True})
        self.assertEqual(samples[2750]["transition"], 500)
        later = {s["at"]: s for s in early["expect"]["samples"]}
        self.assertEqual((later[2200]["page"], later[2500]["page"], later[2700]["page"]), (2, 2, 2))
        self.assertNotIn("transition", later[2500])

    def test_large_deck_groups_transitions_and_media(self):
        result = shows.s2(self.path, "S2/1")
        pages, facts, traces = slides(self.path), result["facts"], result["traces"]
        self.assertEqual(len(pages), 200)
        kinds = []
        for n, (root, notes) in enumerate(pages, 1):
            spot = (n - 1) % 10 + 1
            translucent = [a for a in root.iter(A + "alpha") if 0 < int(a.get("val")) < 100_000]
            paths = [m.get("path") for m in root.iter(P + "animMotion")]
            self.assertEqual((len(translucent), len(paths), len(set(paths))), (24, 8, 8) if spot < 7 else (0, 0, 0))
            self.assertEqual(sum(1 for _ in root.iter(P + "video")), int(spot == 7))
            self.assertEqual(sum(1 for _ in root.iter(P + "graphicFrame")), int(spot == 8))
            if spot > 8 or n == 1:
                self.assertEqual(turn(root), (None, None))
            else:
                kinds.append(turn(root)[0])
            self.assertIn(PRIVATE, text(notes))
            self.assertNotIn(PRIVATE, text(root))
        self.assertEqual(kinds, [("fade", "push", "wipe")[i % 3] for i in range(159)])
        self.assertEqual(len({text(n) for _, n in pages}), 200)
        clips = {v["sha256"] for name, v in facts["media_files"].items() if name.endswith(".mp4")}
        self.assertEqual(len(clips), 20)
        self.assertEqual(traces["show.far"][1]["to"], 199)
        self.assertEqual([s["to_ms"] for s in traces["media.seek"][2:]], [8500, 2500])
        for item in traces["media.seek"][2:]:
            self.assertFalse(item["expect"]["keyframe"])
            self.assertEqual(item["expect"]["frame"], item["to_ms"] * 30 // 1000)
        minute = traces["media.minute"][0]
        self.assertEqual((len(minute["films"]), sum(f["frames"] for f in minute["films"])), (5, 1800))
        audio = next(root for root, _ in pages[8:9]).find(f".//{P}audio/{P}cMediaNode")
        self.assertEqual(audio.get("numSld"), "3")
        self.path.unlink()
        linked = shows.s2(self.path, "S2/1", linked=True)["facts"]
        self.assertEqual(linked["media_files"], facts["media_files"])
        with ZipFile(self.path) as archive:
            self.assertFalse(any(n.endswith((".mp4", ".m4a")) for n in archive.namelist()))
        self.assertTrue(all((self.folder / name).is_file() for name in linked["assets"]))

    def test_object_and_bookmark_triggers(self):
        traces = shows.triggers(self.path, "1")["traces"]
        first, second = (root for root, _ in slides(self.path)[:2])
        for root in (first, second):
            self.assertEqual(sum(n.get("nodeType") == "interactiveSeq" for n in root.iter(P + "cTn")), 1)
        target = next(second.iter(P14 + "bmkTgt"))
        mark = next(second.iter(P14 + "bmk"))
        self.assertEqual((target.get("bmkName"), mark.get("time")), (mark.get("name"), "4000"))
        self.assertEqual(traces["trigger.object"][1]["expect"]["fired"], 1)
        self.assertEqual(traces["trigger.object"][2]["expect"], {"slide": 2, "fired": 0})
        self.assertEqual([s["expect"]["fired"] for s in traces["trigger.bookmark"][2:4]], [0, 1])

    def test_clip_decodes_with_its_marks_on_both_tracks(self):
        clip = self.folder / "a.mp4"
        with clip.open("xb") as file:
            media.clip(file, "1", 7)
        data = clip.read_bytes()
        found = boxes(data)
        keys, = found["/moov/trak/mdia/minf/stbl/stss"]
        self.assertEqual(struct.unpack(f">{len(keys) // 4 - 2}I", keys[8:]), tuple(range(1, 361, 30)))
        fields = "stream=codec_name,width,height,r_frame_rate,nb_frames,bit_rate,duration,sample_rate,channels"
        shown = json.loads(subprocess.check_output(
            ["ffprobe", "-v", "error", "-show_entries", fields, "-of", "json", clip], timeout=60))["streams"]
        video, sound = shown
        self.assertEqual((video["codec_name"], video["width"], video["height"], video["r_frame_rate"], video["nb_frames"]),
                         ("h264", 1920, 1080, "30/1", "360"))
        self.assertAlmostEqual(int(video["bit_rate"]) / 8_000_000, 1, delta=0.01)
        self.assertEqual((sound["codec_name"], sound["sample_rate"], sound["channels"]), ("aac", "48000", 2))
        self.assertEqual({float(s["duration"]) for s in shown}, {12.0})

        def decode(*options):
            done = subprocess.run(["ffmpeg", "-v", "error", "-xerror", "-i", clip, *options, "pipe:1"], capture_output=True,
                                  timeout=120, check=True)
            self.assertEqual(done.stderr, b"")
            return done.stdout

        codes = decode("-vf", "crop=320:16:32:96,scale=20:1:flags=area", "-f", "rawvideo", "-pix_fmt", "gray")
        numbers = [int("".join("01"[b > 100] for b in codes[i:i + 20]), 2) for i in range(0, len(codes), 20)]
        self.assertEqual(numbers, list(range(360)))
        flash = decode("-vf", "crop=128:64:1600:32,scale=1:1:flags=area", "-f", "rawvideo", "-pix_fmt", "gray")
        self.assertEqual([i for i, b in enumerate(flash) if b > 100], [i for i in range(360) if i % 15 < 3])
        sound = decode("-f", "s16le", "-ac", "1")
        self.assertIn(len(sound) // 2 - 576000, range(1024), "FFmpeg may keep the padding of the last AAC frame")
        pcm = struct.unpack("<576000h", sound[:1152000])
        starts, quiet = [], 0
        for i, value in enumerate(pcm):
            if abs(value) > 2200:
                if not starts or i - quiet > 4800:
                    starts.append(i)
                quiet = i
        self.assertEqual(len(starts), 24)
        self.assertTrue(all(abs(at - 24000 * i) <= 128 for i, at in enumerate(starts)), starts)

    def test_media_samples_and_load_ladder(self):
        result = shows.media_samples(self.path, "1")
        with ZipFile(self.path) as archive:
            names = archive.namelist()
            caption, = [archive.read(n).decode() for n in names if n.endswith(".vtt")]
            stts, *_ = boxes(archive.read("ppt/media/variable.mp4"))["/moov/trak/mdia/minf/stbl/stts"]
            trim = [t.attrib for n in names if n.startswith("ppt/slides/slide") for t in ET.parse(
                BytesIO(archive.read(n))).iter(P14 + "trim")]
        self.assertEqual(caption.count("-->"), len(result["traces"]["media.captions"][1]["expect"]["cues"]))
        self.assertGreater(len({stts[i + 4:i + 8] for i in range(8, len(stts), 8)}), 1)
        self.assertEqual(trim, [{"st": "2000", "end": "3000"}])
        self.path.unlink()
        ladder = shows.motion(self.path, "1")
        rule = ladder["traces"]["motion.ladder"][0]
        self.assertEqual((rule["levels"], rule["refine"], rule["hold_ms"], rule["rounds"]),
                         ([8, 16, 32, 64, 128, 256, 512], 8, 60_000, 3))
        for level, (root, _) in zip(range(8, 513, 8), slides(self.path), strict=True):
            self.assertEqual(sum(1 for _ in root.iter(P + "animMotion")), level)


if __name__ == "__main__":
    unittest.main()
