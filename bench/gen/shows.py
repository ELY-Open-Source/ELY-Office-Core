"""S1 and S2 decks, their timed traces, and the media, trigger and load samples that go with them."""
from hashlib import sha256
from io import BytesIO

from gen import media as codec
from gen import odp, pptx, show_kernel
from gen.deck import Chart, Effect, Media, Shape, Slide
from gen.images import jpeg, png
from gen.kernel import run
from gen.steps import common, ladder, step
from gen.timeline import schedule, show
from gen.wire import Rng, Zip

QUARTERS = ("一季度", "二季度", "三季度", "四季度")
TURNS = ("fade", "push", "wipe")
PATHS = ((250, 0), (-250, 0), (0, 250), (0, -250), (200, 150), (-200, 150), (200, -150), (-200, -150))
CLIP_MS = 12_000
SEEKS = (8500, 2500)
PRIVATE = "仅演讲者可见"


def _title(number, topic):
    return Shape("标题", "text", (0, 0, 0, 0), f"第 {number:03d} 页 {topic}", role="title")


def _body(text, box):
    """Small type in a wide box, so that the 1,000 keys of one input round fit without overflow."""
    return Shape("正文", "text", box, text, size=900)


def _view(count):
    return {"first": {"slide": 1}, "last": {"slide": count}}


def _batch(slides):
    last = len(slides)
    texts = [[f"批量条目 {n}"] for n in range(200)]
    topics = sum(s.text.count("项目进展") for slide in slides for s in slide.shapes)
    return {
        "paste": [step("paste", {"paragraphs": 200}, at={"slide": last, "object": slides[-1].shapes[1].name}, rows=texts)],
        "replace": [step("replace_all", {"count": topics}, find="项目进展", text="工作进展")],
        "typing": [step("type", {"length": 1000}, at={"slide": last, "object": slides[-1].shapes[1].name}, events=1000,
                        rate_hz=0, keys="连续编辑")],
    }


def _common(slides, part):
    first, last = slides[0].shapes[1], slides[-1].shapes[0]
    probe = {"at": {"slide": 1, "object": first.name}, "before": first.text, "after": "首屏已编辑"}
    end = {"at": {"slide": len(slides), "object": last.name}, "text": last.text}
    traces = common(probe, end, len(slides), [part], _batch(slides), _view(len(slides)))
    traces["input.stream"] = [step("type", {"events": 1000, "length": 1000}, at={"slide": 1, "object": "正文"}, events=1000,
                                   rate_hz=15, keys="i")]
    return traces


def _facts(slides):
    shapes = [s for slide in slides for s in slide.shapes]
    return {
        "slides": len(slides), "layouts": 3, "masters": 1, "text_boxes": sum(s.kind == "text" for s in shapes),
        "pictures": sum(s.kind == "picture" and not s.media for s in shapes), "charts": sum(s.kind == "chart" for s in shapes),
        "media": sum(bool(s.media) for s in shapes), "effects": sum(len(s.effects) for s in slides),
        "titles": [s.shapes[0].text for s in slides], "notes": [s.notes for s in slides],
        "transitions": [s.transition or None for s in slides],
    }


def regular(key):
    rng = Rng(key)
    slides = []
    for n in range(1, 31):
        left = 20 if n % 3 != 2 else 170
        texts = [Shape(name, "text", (left + 75 * (i % 2), 45 + 20 * (i // 2), 70, 16), f"项目进展 {n:02d}-{i + 1} {rng.between(1000, 9999)}")
                 for i, name in enumerate(("甲", "丙"))]
        texts.append(_body(f"项目进展 {n:02d}-3 {rng.between(1000, 9999)}", (left, 65, 98, 40)))
        shapes = [_title(n, rng.pick(("经营概览", "交付安排", "质量复盘"))), *texts,
                  Shape("照片", "picture", (left, 108, 128, 72), data=jpeg(Rng(key, "photo", n), 1920, 1080, 7)),
                  Shape("乙", "picture", (left + 100, 45, 40, 40), data=png(Rng(key, "badge", n), 512))]
        if n % 5 == 0:
            values = [rng.between(10, 99) for _ in QUARTERS]
            shapes.append(Shape("图表", "chart", (left - 150 if left > 150 else 170, 45, 140, 120),
                                data=Chart(f"第 {n} 页销量", QUARTERS, values)))
        slide = Slide((n - 1) % 3, shapes, f"{PRIVATE} S1-{n:03d}-{rng.between(100000, 999999)}")
        if n % 3 == 1:
            slide.effects = [Effect("甲", "fade"), Effect("乙", "path", "with", vector=(250, 0)),
                             Effect("丙", "fade", "after", delay=200)]
            slide.wait = 1500
        elif n % 3 == 2:
            slide.transition = "fade"
        slides.append(slide)
    return slides


def _edits(slides, open_document):
    charted = next(i for i, s in enumerate(slides, 1) if any(x.kind == "chart" for x in s.shapes))
    data = next(x for x in slides[charted - 1].shapes if x.kind == "chart").data
    names = ["甲", "丙", "正文", "照片"]
    boxes = {s.name: [s.box[0] + 5, s.box[1] + 3, *s.box[2:]] for s in slides[14].shapes if s.name in names}
    return {
        "master.color": [step("set_theme" if not open_document else "set_master_style",
                              {"slides": len(slides), "titles": [s.shapes[0].text for s in slides]}, title_color="#204F84"),
                         step("undo", {"slides": len(slides)})],
        "objects.move": [step("move_objects", {"boxes_mm": boxes}, slide=15, objects=names, by_mm=[5, 3])],
        "chart.edit": [step("set_chart_value", {"values": [data.values[0] + 10, *data.values[1:]], "labels": data.labels,
                                                "workbook": {"Data!B2": data.values[0] + 10}},
                            slide=charted, object="图表", point=0, value=data.values[0] + 10)],
    }


def _two_screens(slides):
    return step("show_start", {
        "audience": {"slide": 1, "never_contains": PRIVATE},
        "presenter": {"slide": 1, "next": 2, "notes": slides[0].notes, "controls": True}}, start=1, screens=2)


def _show_traces(slides):
    page = slides[0]
    timed = {name: show(1, page.effects, page.wait, pptx.TURN_MS, advance, extra=extra) for name, advance, extra in (
        ("show.automatic", None, (2600,)), ("show.early", 1700, (2500, 2600, 2700)), ("show.coincide", 2500, (2499, 2501)))}
    traces = {}
    for name, result in timed.items():
        inputs = [{"at": 0, "do": "advance"}]
        if name != "show.automatic":
            inputs.append({"at": result["turn_starts"], "do": "advance"})
        traces[name] = [step("show", result, start=1, clock="logical", inputs=inputs,
                             surfaces=["preview", "show", "saved_and_reopened"])]
    whole = [{"slide": n, "turn": s.transition or None, "clicks": 1 if s.effects else 0, "notes": s.notes}
             for n, s in enumerate(slides, 1)]
    traces |= {
        "show.first": [step("show_start", {"slide": 1}, start=1)],
        "show.again": [step("show_start", {"slide": 1}, start=1), step("show_end"), step("show_start", {"slide": 1}, start=1)],
        "show.click": [step("show_start", {"slide": 1}, start=1), step("advance", {"slide": 1, "object": "甲", "changed": True})],
        "show.turn": [step("show_start", {"slide": 1}, start=1), step("advance", {"slide": 1}),
                      step("advance", {"slide": 2, "transition": "fade"})],
        "show.two_screens": [_two_screens(slides)],
        "show.back": [step("show_start", {"slide": 3}, start=3), step("advance", {"slide": 4}), step("back", {"slide": 3}),
                      step("back", {"slide": 2, "built": True})],
        "show.jump": [step("show_start", {"slide": 1}, start=1), step("jump", {"slide": 20}, to=20)],
        "show.whole": [step("show", {"pages": whole}, start=1, clock="logical", inputs="advance_each_step")],
    }
    return traces


def s1(path, key, *, open_document=False, version="1.4", extended=False):
    slides = regular(key)
    with Zip(path) as archive:
        if open_document:
            odp.write(archive, slides, version, extended)
        else:
            pptx.write(archive, slides)
    traces = _common(slides, "content.xml" if open_document else "ppt/slides/slide1.xml")
    kernel = show_kernel.runs(slides)
    kernel |= {
        # Slide 3 is the first page without a transition or an entrance effect.
        "show.first": run("start_show", {"start_slide": 2}, show_kernel.state(slides[2], 2)),
        "show.transition": run("transition_turn", {"start_slide": 0}, show_kernel.state(slides[1], 1, moving=True)),
        "show.click": run("animate", {"start_slide": 0, "sample_ms": 1}, show_kernel.state(slides[0], 0, hidden=1)),
        "show.settled": run("animate", {"start_slide": 0, "sample_ms": 1000}, show_kernel.state(slides[0], 0)),
        "show.next": run("turn_page", {"start_slide": 1}, show_kernel.state(slides[2], 2)),
        "show.jump": run("jump_page", {"start_slide": 0, "slide": 20}, show_kernel.state(slides[20], 20)),
    }
    return {"facts": _facts(slides), "traces": traces | _edits(slides, open_document) | _show_traces(slides), "kernel": kernel}


def _clip(key, number):
    file = BytesIO()
    codec.clip(file, f"{key}/{number}", number)
    return file.getvalue()


def _film(name, data, box=(20, 40, 256, 144), **more):
    return Shape("视频", "picture", box, data=data, media=Media(name, **more))


def _large(key, poster, linked):
    rng = Rng(key)
    slides, turned = [], 0
    for group in range(20):
        for spot in range(1, 11):
            n = group * 10 + spot
            topic = "项目进展" if spot < 7 else "媒体演示" if spot == 7 else "数据图表" if spot == 8 else "阶段小结"
            slide = Slide((n - 1) % 3, [_title(n, topic), _body(f"页标 S2-{n:03d}-{rng.between(1000, 9999)}", (20, 168, 298, 20))],
                          f"{PRIVATE} S2-{n:03d}-{rng.between(100000, 999999)}")
            if spot < 7:
                for i in range(24):
                    slide.shapes.append(Shape(f"对象{i + 1:02d}", "block", (24 + 36 * (i % 8), 48 + 38 * (i // 8), 44, 34),
                                              color=rng.pick(("00756B", "D56442", "204F84", "765CBA", "D1A629")), alpha=50))
                slide.effects = [Effect(f"对象{i * 3 + 1:02d}", "path", "click" if i == 0 else "with", 2000, vector=v)
                                 for i, v in enumerate(PATHS)]
            elif spot == 7:
                slide.shapes.append(_film(f"{linked}clip{group + 1:02d}.mp4", poster, linked=bool(linked)))
                slide.effects = [Effect("视频", "play", duration=CLIP_MS)]
            elif spot == 8:
                slide.shapes.append(Shape("图表", "chart", (40, 42, 250, 120), data=Chart(
                    f"第 {n} 页销量", QUARTERS, [rng.between(10, 99) for _ in QUARTERS])))
            if n == 9:
                slide.shapes.append(Shape("旁白", "picture", (322, 160, 12, 12), data=poster,
                                          media=Media(f"{linked}voice.m4a", "audio", bool(linked), pages=3)))
                slide.effects = [Effect("旁白", "play", duration=60_000)]
            if spot < 9 and n > 1:
                slide.transition = TURNS[turned % 3]
                turned += 1
            slides.append(slide)
    return slides


def _frames(at):
    """The frame on screen at a millisecond offset and whether it is a keyframe or carries a flash and pulse."""
    frame = at * codec.FPS // 1000
    return {"frame": frame, "pts_ms": frame * 1000 // codec.FPS, "keyframe": frame % codec.FPS == 0,
            "marker": frame % 15 == 0, "tolerance_frames": 1}


def _media_traces(slides):
    video = {"slide": 7, "object": "视频"}
    play = step("media_play", {"tracks": ["video", "audio"], **_frames(0)}, **video)
    seek = [step("media_seek", {"tracks": ["video", "audio"], **_frames(at), "continues": True}, **video, to_ms=at) for at in SEEKS]
    enter = step("show_start", {"slide": 7}, start=7)
    films = [{"slide": 10 * g + 7, "frames": 360, "duration_ms": CLIP_MS} for g in range(5)]
    return {
        "media.first": [enter, play], "media.again": [enter, play, step("media_wait_end"), play],
        "media.seek": [enter, play, *seek],
        "media.pause": [enter, play, step("wait", ms=1000), step("media_pause", {"tracks": ["video", "audio"], "silent": True}, **video),
                        step("wait", ms=1000), step("media_resume", {"tracks": ["video", "audio"], "drift_frames": 1}, **video)],
        "media.exit": [enter, play, step("show_end", {"tracks": 0, "decoders": 0, "surfaces": 0})],
        "media.minute": [step("play_films", {"frames": 1800, "duration_ms": 60_000, "gaps": "reported"}, films=films)],
        "media.across": [step("show_start", {"slide": 9}, start=9), step("advance", {"slide": 9, "audio": "playing"}),
                         step("advance", {"slide": 10, "audio": "playing"}), step("advance", {"slide": 11, "audio": "playing"}),
                         step("advance", {"slide": 11, "audio": "playing"}), step("advance", {"slide": 12, "audio": "stopped"})],
    }


def _library(key, folder=None):
    """Twenty distinct clips and one minute of narration, either in memory or written beside the deck."""
    files = {f"clip{n:02d}.mp4": _clip(key, n) for n in range(1, 21)}
    voice = BytesIO()
    codec.write_mp4(voice, 60, pulses=range(0, 60 * codec.RATE, codec.RATE // 2))
    files["voice.m4a"] = voice.getvalue()
    if folder:
        folder.mkdir()
        for name, data in files.items():
            (folder / name).write_bytes(data)
    return files


def _devices():
    """Device changes during a two-screen show. The slide, its build state and the privacy rule must survive each."""
    begin = step("show_start", {"slide": 7}, start=7, screens=2)
    kept = {"slide": 7, "object": "视频", "audience_never_contains": PRIVATE}
    changes = {"move_screen": {}, "unplug_audience": {"show": "paused"}, "mirror": {}, "sleep_and_wake": {},
               "change_audio_output": {"audio": "new_output"}, "lose_graphics_device": {}}
    return {f"device.{name}": [begin, step("media_play", slide=7, object="视频"), step("device", {**kept, **more}, change=name),
                               step("media_seek", {"tracks": ["video", "audio"], **_frames(SEEKS[0])}, slide=7, object="视频",
                                    to_ms=SEEKS[0])] for name, more in changes.items()}


def _large_kernel(slides, files, jumps):
    def still(number, entered=False):
        """A jump enters the page through its transition."""
        return show_kernel.state(slides[number - 1], number - 1, moving=entered and bool(slides[number - 1].transition))

    moving = {"start_slide": 1, "sample_ms": 1000}
    film = {"slide": 6, "object": show_kernel.place(slides, 7, "视频"), "duration_ms": CLIP_MS}
    size = len(files["clip01.mp4"])
    out = show_kernel.runs(slides) | {
        "show.first": run("start_show", {}, still(1), rule="special"),
        "show.next": run("turn_page", {"start_slide": 198}, still(200)),
        "show.far": run("jump_page", {"start_slide": 0, "slide": 198}, still(199), rule="special"),
        "show.motion": run("animate", moving, still(2)),
        "show.transition": run("transition_turn", {"start_slide": 0}, still(2, entered=True)),
        "media.play": run("play_media", film, {"playing": True, "position_ms": 0, "media_bytes": size}),
    }
    for number in jumps[:3]:
        out[f"show.random.{number:03d}"] = run("jump_page", {"start_slide": 0, "slide": number - 1}, still(number, entered=True), rule="special")
    for at in SEEKS:
        out[f"media.seek.{at}"] = run("seek_media", {**film, "position_ms": at}, {"playing": True, "position_ms": at, "media_bytes": size})
    return out


def s2(path, key, linked=False):
    folder = path.parent / f"{path.stem}-media" if linked else None
    files = _library(key, folder)
    poster = jpeg(Rng(key, "poster"), 1920, 1080, 2)
    slides = _large(key, poster, f"{folder.name}/" if linked else "")
    with Zip(path) as archive:
        pptx.write(archive, slides, {} if linked else files)
    traces = _common(slides, "ppt/slides/slide1.xml") | _media_traces(slides)
    rng = Rng("S2", "jumps")
    jumps, group = [], 0
    for _ in range(20):
        group = (group + rng.between(1, 19)) % 20
        jumps.append(group * 10 + rng.between(1, 10))
    begin = step("show_start", {"slide": 1}, start=1)
    moving = slides[1]
    rows = schedule(moving.effects)
    far = [begin, step("jump", {"slide": 199, "title": slides[198].shapes[0].text}, to=199)]
    traces |= {
        "show.first": [begin], "show.far": far,
        "show.neighbours": [*far, step("advance", {"slide": 200}), step("back", {"slide": 199}), step("advance", {"slide": 200})],
        "show.random": [begin, *(step("jump", {"slide": n, "title": slides[n - 1].shapes[0].text}, to=n) for n in jumps)],
        "show.two_screens": [_two_screens(slides)],
        "show.motion": [step("show_start", {"slide": 2}, start=2), step("advance", {
            "objects": {e.name: {"moves_by_permille_of_slide": e.vector, "from": r["from"], "to": r["to"]}
                        for e, r in zip(moving.effects, rows)}, "samples_ms": [0, 500, 1000, 1500, 2000]})],
        "show.whole": [step("show", {"slides": 200, "private": "never_on_audience",
                                     "turns": [s.transition or None for s in slides]}, start=1, clock="logical",
                            inputs="advance_each_step"), step("show_end"), step("show_start", {"slide": 1}, start=1)],
        "handout": [step("export", {"pages": 34}, format="pdf", layout="handout", slides_per_page=6)],
        "object.move": [step("move_objects", {"other_slides": "unchanged"}, slide=3, objects=["对象02"], by_mm=[4, 4])],
        "scroll.ladder": ladder("thumbnails", {"slide": 1}),
        "whole": [step("show_start", {"slide": 1}, start=1, screens=2),
                  *(step("jump", {"slide": n}, to=n) for n in jumps), step("show_end", {"tracks": 0, "decoders": 0, "surfaces": 0}),
                  step("wait", ms=30_000), step("read_memory")],
    }
    clip = {"count": 20, "frames": 360, "fps": 30, "size": [1920, 1080], "keyframe_every": 30, "duration_ms": CLIP_MS,
            "video_bitrate": 8_000_000, "audio": {"codec": "aac", "channels": 2, "rate": codec.RATE},
            "flash_and_pulse_every_ms": 500, "pulse_tolerance_samples": 128}
    hashes = {name: {"bytes": len(d), "sha256": sha256(d).hexdigest()} for name, d in files.items()}
    facts = {**_facts(slides), "jumps": jumps, "clips": clip, "media_files": hashes, "linked": linked,
             "assets": [f"{folder.name}/{n}" for n in files] if linked else []}
    return {"facts": facts, "traces": traces | _devices(), "kernel": {} if linked else _large_kernel(slides, files, jumps)}


def triggers(path, key):
    """An object trigger and a media bookmark trigger, each off the main click path."""
    film = _clip(key, 1)
    poster = jpeg(Rng(key, "poster"), 1920, 1080, 2)
    names = ("按钮", "提示")
    first = Slide(0, [_title(1, "对象触发"), Shape(names[0], "block", (30, 60, 60, 30), "显示提示"),
                      Shape(names[1], "block", (120, 60, 60, 30), "提示内容")], f"{PRIVATE} T-1",
                  effects=[Effect(names[1], "fade", trigger=names[0])])
    second = Slide(0, [_title(2, "书签触发"), _film("clip.mp4", poster, bookmark=("要点", 4000)),
                       Shape(names[1], "block", (280, 60, 50, 30), "书签内容")], f"{PRIVATE} T-2",
                   effects=[Effect("视频", "play", duration=CLIP_MS), Effect(names[1], "fade", trigger="视频", bookmark="要点")])
    slides = [first, second, Slide(0, [_title(3, "结束")], f"{PRIVATE} T-3")]
    with Zip(path) as archive:
        pptx.write(archive, slides, {"clip.mp4": film})
    surfaces = ["preview", "show", "saved_and_reopened"]
    shown = {"visible_before": [names[0]], "visible_after": list(names), "fired": 1}
    return {"facts": _facts(slides), "traces": {
        "trigger.object": [step("show_start", {"slide": 1, "hidden": [names[1]]}, start=1, surfaces=surfaces),
                           step("click_object", {**shown, "ends_ms": 400, "slide": 1}, object=names[0]),
                           step("advance", {"slide": 2, "fired": 0})],
        "trigger.unused": [step("show_start", {"slide": 1}, start=1, surfaces=surfaces), step("advance", {"slide": 2, "fired": 0})],
        "trigger.bookmark": [step("show_start", {"slide": 2, "hidden": [names[1]]}, start=2, surfaces=surfaces),
                             step("advance", {"slide": 2, "media": "playing"}),
                             step("wait", {"fired": 0}, ms=3900), step("wait", {"fired": 1, "at_ms": 4000}, ms=600),
                             step("advance", {"slide": 3})],
    }}


def _captions():
    return "WEBVTT\n\n" + "\n\n".join(
        f"00:00:{s:02d}.000 --> 00:00:{s + 1:02d}.500\n字幕 {s // 2 + 1}" for s in range(0, 12, 2)) + "\n"


def media_samples(path, key):
    """Standalone audio, captions, variable frame rate, and a trimmed clip."""
    poster = jpeg(Rng(key, "poster"), 1920, 1080, 2)
    voice, changing = BytesIO(), BytesIO()
    pulses = range(0, 12 * codec.RATE, codec.RATE // 2)
    codec.write_mp4(voice, 12, pulses=pulses)
    spans = [(1000, 2000, 1250, 1000)[i // 60 % 4] for i in range(276)]
    clocks = [sum(spans[:i]) for i in range(len(spans))]
    total = sum(spans)
    seconds = -(-total // 30000)
    frames = codec.video(f"{key}/vfr", len(spans), clip=2, millis=lambda n: clocks[n] // 30, bitrate=8_000_000)
    codec.write_mp4(changing, seconds, frames, spans, range(0, seconds * codec.RATE, codec.RATE // 2))
    plain = _clip(key, 1)
    files = {"voice.m4a": voice.getvalue(), "captioned.mp4": plain, "variable.mp4": changing.getvalue(), "trimmed.mp4": _clip(key, 3)}
    shapes = [
        Shape("音频", "picture", (40, 60, 20, 20), data=poster, media=Media("voice.m4a", "audio")),
        _film("captioned.mp4", poster, captions=_captions().encode()), _film("variable.mp4", poster),
        _film("trimmed.mp4", poster, trim=(2000, 3000)),
    ]
    spoken = (12_000, 12_000, total // 30, 7000)
    slides = [Slide(0, [_title(n, topic), shape], f"{PRIVATE} M-{n}", effects=[Effect(shape.name, "play", duration=length)])
              for n, (topic, shape, length) in enumerate(zip(("独立音频", "字幕", "可变帧率", "剪裁"), shapes, spoken), 1)]
    with Zip(path) as archive:
        pptx.write(archive, slides, files)

    def play(slide, expect):
        return [step("show_start", {"slide": slide}, start=slide), step("advance", expect)]

    cues = [{"from_ms": 1000 * s, "to_ms": 1000 * s + 1500, "text": f"字幕 {s // 2 + 1}"} for s in range(0, 12, 2)]
    return {"facts": {**_facts(slides), "media_files": {n: {"bytes": len(d), "sha256": sha256(d).hexdigest()} for n, d in files.items()},
                      "variable": {"timescale": 30000, "durations": spans}},
            "traces": {"media.audio": play(1, {"tracks": ["audio"], "duration_ms": 12_000}),
                       "media.captions": play(2, {"cues": cues}),
                       "media.variable": play(3, {"frames": len(spans), "timescale": 30000, "duration": total}),
                       "media.trimmed": play(4, {"first_frame": 60, "last_frame": 269, "duration_ms": 7000})}}


def sync(path, key):
    """Thirty continuous minutes with one flash and one pulse per second."""
    seconds = 1800
    folder = path.parent / f"{path.stem}-media"
    folder.mkdir()
    name = "sync-30min.mp4"
    with (folder / name).open("xb") as file:
        codec.write_mp4(file, seconds, codec.video(key, seconds * codec.FPS, markers=codec.FPS),
                        pulses=range(0, seconds * codec.RATE, codec.RATE))
    slides = [Slide(0, [_title(1, "同步测试"), _film(f"{folder.name}/{name}", jpeg(Rng(key, "poster"), 1920, 1080, 2), linked=True)],
                    f"{PRIVATE} Y-1", effects=[Effect("视频", "play", duration=seconds * 1000)])]
    with Zip(path) as archive:
        pptx.write(archive, slides)
    return {"facts": {**_facts(slides), "assets": [f"{folder.name}/{name}"], "pairs": seconds, "frames": seconds * codec.FPS},
            "traces": {"media.sync": [step("show_start", {"slide": 1}, start=1, screens=2),
                                      step("advance", {"pairs": seconds, "interval_ms": 1000, "max_offset_ms": 50,
                                                       "report": ["signed", "absolute_p95", "maximum", "first_to_last_drift"]})]}}


LADDER = 512


def motion(path, key):
    """One slide per load level from 8 to 512 objects in steps of 8, with equal paths, areas and opacity."""
    rng = Rng(key)
    slides = []
    for level in range(8, LADDER + 1, 8):
        shapes = [_title(level // 8, f"{level} 个对象")]
        effects = []
        for i in range(level):
            name = f"对象{i + 1:03d}"
            shapes.append(Shape(name, "block", (10 + i % 32 * 9, 40 + i // 32 * 8, 12, 10),
                                color=rng.pick(("00756B", "D56442", "204F84")), alpha=50))
            effects.append(Effect(name, "path", "with" if i else "click", 2000, vector=(100, 50), until=60_000))
        slides.append(Slide(0, shapes, f"{PRIVATE} L-{level}", effects=effects))
    with Zip(path) as archive:
        pptx.write(archive, slides)
    levels = [8 << i for i in range(7)]
    rule = step("motion_ladder", {"max_missed_permille": 10, "max_freeze_ms": 100, "refresh_error": 1}, levels=levels, refine=8,
                limit=LADDER, hold_ms=60_000, rounds=3, period_ms=4000, slide_of_level="level / 8")
    return {"facts": {**_facts(slides), "levels": list(range(8, LADDER + 1, 8))}, "traces": {"motion.ladder": [rule]}}
