import json
import posixpath
import struct
import subprocess
import unittest
from fractions import Fraction
from hashlib import sha256
from io import BytesIO
from xml.etree import ElementTree as ET
from zipfile import ZipFile

from fixtures.office import LABELS
from fixtures.presentation import presentation
from fixtures.show_input import overlays, video
from fixtures.workbook import analysis


P = "{http://schemas.openxmlformats.org/presentationml/2006/main}"
A = "{http://schemas.openxmlformats.org/drawingml/2006/main}"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MEDIA = "http://schemas.microsoft.com/office/2007/relationships/media"
FIRST = "ppt/slides/slide1.xml"
SECOND = "ppt/slides/slide2.xml"


class ShowScenario(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.clip = video()
        cls.comment = overlays()
        cls.data = presentation(cls.clip, cls.comment)
        cls.archive = ZipFile(BytesIO(cls.data))
        cls.addClassCleanup(cls.archive.close)
        cls.first = ET.fromstring(cls.archive.read(FIRST))
        cls.second = ET.fromstring(cls.archive.read(SECOND))

    def target(self, source, kind, identifier=None):
        folder, name = posixpath.split(source)
        path = posixpath.join(folder, "_rels", name + ".rels")
        links = ET.fromstring(self.archive.read(path))
        uri = MEDIA if kind == "media" else f"{R}/{kind}"
        link, = [item for item in links if item.get("Type") == uri
                 and (identifier is None or item.get("Id") == identifier)]
        self.assertEqual(link.get("TargetMode", "Internal"), "Internal")
        target = posixpath.normpath(posixpath.join(folder, link.attrib["Target"]))
        self.assertIn(target, self.archive.namelist())
        return target

    def test_deterministic_two_slide_deck_and_master_links(self):
        self.assertEqual(self.data, presentation(self.clip, self.comment))
        self.assertIsNone(self.archive.testzip())
        self.assertEqual(self.archive.comment, self.comment)
        source = self.target("", "officeDocument")
        deck = ET.fromstring(self.archive.read(source))
        self.assertEqual(deck.tag, P + "presentation")
        slides = deck.findall(f"{P}sldIdLst/{P}sldId")
        self.assertEqual([s.attrib["id"] for s in slides], ["256", "257"])
        paths = [self.target(source, "slide", s.attrib[f"{{{R}}}id"]) for s in slides]
        self.assertEqual(paths, [FIRST, SECOND])
        master = self.target(source, "slideMaster")
        self.assertEqual(self.target(master, "theme"), self.target(source, "theme"))
        for slide, path, key in zip((self.first, self.second), paths, ("show_first", "show_second")):
            layout = self.target(path, "slideLayout")
            self.assertEqual(self.target(layout, "slideMaster"), master)
            self.assertEqual(self.target(master, "slideLayout"), layout)
            title, = [shape for shape in slide.iter(P + "sp")
                      if shape.find(f".//{P}ph[@type='title']") is not None]
            self.assertEqual(title.findtext(f".//{A}t"), LABELS[key])

    def test_speaker_note_only_in_first_slide_notes_part(self):
        notes = self.target(FIRST, "notesSlide")
        self.assertEqual(self.target(notes, "slide"), FIRST)
        master = self.target(notes, "notesMaster")
        self.assertEqual(master, self.target("ppt/presentation.xml", "notesMaster"))
        self.target(master, "theme")
        private = LABELS["show_note"]
        note = ET.fromstring(self.archive.read(notes))
        body, = [shape for shape in note.iter(P + "sp")
                 if shape.find(f".//{P}ph[@type='body']") is not None]
        self.assertEqual(body.findtext(f".//{A}t"), private)
        for part in self.archive.namelist():
            if part != notes and part.endswith((".xml", ".rels")):
                self.assertNotIn(private, self.archive.read(part).decode(), part)
        self.assertNotIn(private.encode(), self.archive.comment)
        second_links = ET.fromstring(self.archive.read("ppt/slides/_rels/slide2.xml.rels"))
        self.assertNotIn(R + "/notesSlide", [link.get("Type") for link in second_links])

    def test_audience_overlays_only_target_second_slide(self):
        marker, settings = self.archive.comment.split(b"\n", 1)
        self.assertEqual(marker, b"ElyShow")
        config = json.loads(settings)
        self.assertEqual(config["version"], 1)
        item, = config["slides"]
        deck = ET.fromstring(self.archive.read("ppt/presentation.xml"))
        slides = deck.findall(f"{P}sldIdLst/{P}sldId")
        self.assertEqual(item["slide"], 1)
        self.assertEqual(slides[item["slide"]].attrib["id"], "257")
        self.assertEqual(item["timer"], {
            "id": 1, "seconds": 60, "spot": "corner", "at": None,
            "ahead": False, "ending": "none", "sound": "none",
        })
        self.assertEqual(item["score"], {"path": None, "name": "analysis.xlsx", "sheet": "Pivot"})
        with ZipFile(BytesIO(analysis())) as book:
            workbook = ET.fromstring(book.read("xl/workbook.xml"))
        names = [s.attrib["name"] for s in workbook.findall(".//{*}sheet")]
        self.assertEqual(names.count(item["score"]["sheet"]), 1)

    def test_first_click_reveals_an_editable_text_shape(self):
        shape, = [s for s in self.first.iter(P + "sp") if s.findtext(f".//{A}t") == LABELS["show_effect"]]
        target = shape.find(f".//{P}cNvPr").attrib["id"]
        sequence, = self.first.iter(P + "seq")
        self.assertEqual(sequence.find(P + "cTn").get("nodeType"), "mainSeq")
        advance = sequence.find(f"{P}nextCondLst/{P}cond[@evt='onNext']")
        self.assertIsNotNone(advance.find(f"{P}tgtEl/{P}sldTgt"))
        self.assertEqual(sequence.find(f".//{P}stCondLst/{P}cond").get("delay"), "indefinite")
        click, = sequence.findall(f".//{P}cTn[@nodeType='clickEffect']")
        self.assertEqual(click.get("presetClass"), "entr")
        effect, = click.iter(P + "animEffect")
        self.assertEqual((effect.get("transition"), effect.get("filter")), ("in", "fade"))
        self.assertEqual(effect.find(f"{P}cBhvr/{P}cTn").get("dur"), "500")
        self.assertEqual(click.findtext(f".//{P}attrName"), "style.visibility")
        self.assertEqual(click.find(f".//{P}set/{P}to/{P}strVal").get("val"), "visible")
        self.assertEqual([s.get("spid") for s in click.iter(P + "spTgt")], [target, target])
        build, = self.first.iter(P + "bldP")
        self.assertEqual((build.get("spid"), build.get("grpId")), (target, click.attrib["grpId"]))
        self.assertIsNone(self.second.find(P + "timing"))

    def test_video_click_targets_local_clip_with_separate_poster(self):
        picture, = self.first.iter(P + "pic")
        props = picture.find(f"{P}nvPicPr/{P}cNvPr")
        self.assertEqual(props.find(A + "hlinkClick").get("action"), "ppaction://media")
        node, = self.first.iter(P + "cMediaNode")
        condition, = node.findall(f"{P}cTn/{P}stCondLst/{P}cond")
        self.assertEqual((condition.get("evt"), condition.get("delay")), ("onClick", "0"))
        for source in (condition, node):
            self.assertEqual(source.find(f"{P}tgtEl/{P}spTgt").get("spid"), props.attrib["id"])
        link = picture.find(f".//{A}videoFile").attrib[f"{{{R}}}link"]
        clip = self.target(FIRST, "video", link)
        media = picture.find(".//{http://schemas.microsoft.com/office/powerpoint/2010/main}media")
        self.assertEqual(self.target(FIRST, "media", media.attrib[f"{{{R}}}embed"]), clip)
        self.assertEqual(self.archive.read(clip), self.clip)
        self.assertEqual(sha256(self.clip).hexdigest(),
                         "70e2d9552f8000fcd0cfa43db65aeb7c2c6aabbcb2d5b3e7768e83758d6d4c9c")
        self.assertEqual(node.get("numSld"), "1")
        poster = self.target(FIRST, "image", picture.find(f".//{A}blip").attrib[f"{{{R}}}embed"])
        self.assertTrue(self.archive.read(poster).startswith(b"\x89PNG\r\n\x1a\n"))
        self.assertIsNone(self.second.find(f".//{P}pic"))

    def test_decoded_video_and_audio_have_four_aligned_cues(self):
        def decode(*options):
            return subprocess.check_output([
                "ffmpeg", "-nostdin", "-v", "error", "-xerror", "-i", "pipe:0", *options, "pipe:1",
            ], input=self.clip, timeout=30)

        tracks = json.loads(subprocess.check_output([
            "ffprobe", "-v", "error", "-of", "json", "-show_entries",
            "stream=codec_name,channels,sample_rate,start_pts,time_base,duration_ts,width,height,avg_frame_rate",
            "-i", "pipe:0",
        ], input=self.clip, timeout=30))
        picture, audio = tracks["streams"]
        self.assertEqual((picture["codec_name"], picture["width"], picture["height"]), ("h264", 160, 90))
        self.assertEqual((picture["start_pts"], picture["avg_frame_rate"]), (0, "30/1"))
        self.assertEqual(picture["duration_ts"] * Fraction(picture["time_base"]), 2)
        self.assertEqual((audio["codec_name"], audio["channels"], audio["sample_rate"]), ("aac", 1, "48000"))
        self.assertEqual((audio["start_pts"], audio["time_base"]), (0, "1/48000"))
        length = audio["duration_ts"]
        self.assertEqual(length, 96000)
        pixels = decode("-map", "0:v:0", "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo")
        area = 160 * 90
        self.assertEqual(len(pixels), 60 * area)
        frames = [pixels[i:i + area] for i in range(0, len(pixels), area)]
        self.assertEqual(len(set(frames)), 60)
        flashes = [i for i, frame in enumerate(frames) if sum(frame) > 200 * area]
        self.assertEqual(flashes, [0, 15, 30, 45])
        pcm = decode("-map", "0:a:0", "-f", "s16le")
        padded = ((length + 1023) // 1024) * 1024
        self.assertIn(len(pcm), (length * 2, padded * 2))
        self.assertFalse(any(pcm[length * 2:]))
        samples = struct.unpack_from(f"<{length}h", pcm)
        for frame in flashes:
            start = frame * 48000 // 30
            self.assertGreater(max(map(abs, samples[start:start + 192])), 14000)
            self.assertLess(max(map(abs, samples[start + 192:start + 24000])), 3000)
