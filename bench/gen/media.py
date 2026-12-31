import struct
from hashlib import shake_256

from gen.wire import pack_high_first

WIDTH, HEIGHT = 120, 68
FPS, RATE = 30, 48000
GREY = 128
FONT = {
    "0": "0e11131519110e", "1": "040c040404040e", "2": "0e11010204081f", "3": "1f02040201110e",
    "4": "02060a121f0202", "5": "1f101e0101110e", "6": "0608101e11110e", "7": "1f010204080808",
    "8": "0e11110e11110e", "9": "0e11110f01020c", ".": "00000000000c0c", "C": "0e11101010110e",
    "F": "1f10101e101010", "T": "1f040404040404", " ": "00000000000000",
}
SAFE = bytes(16 + b * 219 // 255 for b in range(256))
LABEL_AT, CODE_AT, FLASH_AT, NOISE_AT = (2, 2), (2, 6), (100, 2), (2, 12)
CODE_BITS = 20
FLASH_FRAMES = 3
NOISE_COLUMNS, NOISE_ROWS = 40, 20
PULSE_LINES = range(16, 36)
LEAD = 1024


def _ue(value):
    text = format(value + 1, "b")
    return "0" * (len(text) - 1) + text


def _se(value):
    return _ue(2 * value - 1 if value > 0 else -2 * value)


def _unit(kind, bits, tail=b""):
    body = pack_high_first(bits) + tail
    out, zeros = bytearray(), 0
    if b"\0\0" not in body:
        return bytes([kind]) + body
    for byte in body:
        if zeros == 2 and byte < 4:
            out.append(3)
            zeros = 0
        out.append(byte)
        zeros = zeros + 1 if byte == 0 else 0
    return bytes([kind]) + bytes(out)


def _parameters(fixed_rate):
    colour = "1" + "101" + "0" + "1" + "00000001" * 3
    timing = "1" + format(1, "032b") + format(2 * FPS, "032b") + str(int(fixed_rate))
    limits = "1" + "1" + _ue(0) * 2 + _ue(16) * 2 + _ue(0) + _ue(1)
    sps = (_ue(0) * 2 + _ue(2) + _ue(1) + "0" + _ue(WIDTH - 1) + _ue(HEIGHT - 1) + "11"
           + "1" + _ue(0) * 3 + _ue(4) + "1" + "00" + colour + "0" + timing + "000" + limits + "1")
    pps = _ue(0) * 2 + "00" + _ue(0) * 3 + "000" + _se(0) * 3 + "100" + "1"
    return _unit(0x67, "01000010" "11000000" "00101000" + sps), _unit(0x68, pps)


def _solid(level):
    luma = bytearray(bytes([level]) * 256)
    luma[15::16] = bytes([GREY]) * 16
    luma[240:] = bytes([GREY]) * 16
    return bytes(luma) + bytes([GREY]) * 128


BLACK, WHITE = _solid(16), _solid(235)


def _glyph(char):
    rows = bytes.fromhex(FONT[char])
    picture = bytearray(bytes([16]) * 512)
    for y in range(28):
        for x in range(15):
            if rows[y // 4] >> (4 - x // 3) & 1:
                picture[(y + 1) * 16 + x] = 235
    picture[15::16] = bytes([GREY]) * 32
    picture[496:] = bytes([GREY]) * 16
    chroma = bytes([GREY]) * 128
    return bytes(picture[:256]) + chroma, bytes(picture[256:]) + chroma


GLYPHS = {char: _glyph(char) for char in FONT}


def _noise(key, frame, count):
    data = shake_256(f"{key}/{frame}".encode()).digest(384 * count).translate(SAFE)
    edge = bytes([GREY])
    for i in range(count):
        block = bytearray(data[384 * i:384 * i + 384])
        block[15:256:16] = edge * 16
        block[240:256] = edge * 16
        block[263:384:8] = edge * 16
        block[312:320] = block[376:384] = edge * 8
        yield bytes(block)


def _markings(frame, millis, clip, marker):
    text = f"C{clip:02d} F{frame:05d} T{millis // 1000:04d}.{millis % 1000:03d}"
    cells = {}
    x, y = LABEL_AT
    for i, char in enumerate(text):
        cells[(y * WIDTH) + x + i], cells[(y + 1) * WIDTH + x + i] = GLYPHS[char]
    x, y = CODE_AT
    for bit in range(CODE_BITS):
        cells[y * WIDTH + x + bit] = WHITE if frame >> (CODE_BITS - 1 - bit) & 1 else BLACK
    x, y = FLASH_AT
    for i in range(32):
        cells[(y + i // 8) * WIDTH + x + i % 8] = WHITE if marker else BLACK
    return cells


def _slice(kind, header, cells):
    """Changed macroblocks are I_PCM. The rest are DC-predicted grey in I slices and skipped in P slices."""
    first = kind == 0x65
    out = []
    bits = header
    skipped = 0
    for index in range(WIDTH * HEIGHT) if first else sorted(cells):
        block = cells.get(index)
        if block is None:
            left = index % WIDTH and (index - 1) in cells
            above = (index - WIDTH) in cells
            bits += "0010011" + ("000011" if left or above else "1")
            continue
        if first:
            bits += _ue(25)
        else:
            bits += _ue(index - skipped) + _ue(30)
            skipped = index + 1
        out.append(pack_high_first(bits))
        out.append(block)
        bits = ""
    if not first and skipped < WIDTH * HEIGHT:
        bits += _ue(WIDTH * HEIGHT - skipped)
    return _unit(kind, "", b"".join(out) + pack_high_first(bits + "1"))


def video(key, frames, *, clip=0, millis=None, markers=15, bitrate=0):
    """Yield one length-prefixed access unit per frame. A keyframe starts every 30 frames."""
    millis = millis or (lambda n: n * 1000 // FPS)
    shown = {}
    budget = spent = cursor = 0
    field = [(NOISE_AT[1] + r) * WIDTH + NOISE_AT[0] + c for r in range(NOISE_ROWS) for c in range(NOISE_COLUMNS)]
    for frame in range(frames):
        first = frame % FPS == 0
        wanted = _markings(frame, millis(frame), clip, frame % markers < FLASH_FRAMES)
        if first:
            shown = {k: v for k, v in shown.items() if k in wanted}
            budget, spent = bitrate // 8, 0
        cells = wanted if first else {k: v for k, v in wanted.items() if shown.get(k) != v}
        cells = dict(cells)
        if bitrate:
            left = budget - spent - 390 * len(cells)
            count = len(field) if first else max(0, left // (FPS - frame % FPS) // 386)
            for block in _noise(key, frame, count):
                cells[field[cursor]] = block
                cursor = (cursor + 1) % len(field)
        shown.update(wanted)
        number = format(frame % FPS % 16, "04b")
        if first:
            header = _ue(0) + _ue(7) + _ue(0) + number + _ue(frame // FPS % 2) + "00" + _se(0) + _ue(1)
        else:
            header = _ue(0) + _ue(5) + _ue(0) + number + "000" + _se(0) + _ue(1)
        unit = _slice(0x65 if first else 0x41, header, cells)
        spent += len(unit) + 4
        yield struct.pack(">I", len(unit)) + unit


def _spectrum(lines, active):
    quads = []
    for window in active:
        for start in range(lines.start, lines.stop, 4):
            quads.append(("10100" if start % 8 == 0 else "10010") if window else "0")
    return "".join(quads)


def _bands(active):
    out = _spectrum(range(16, 20), active) + _spectrum(range(20, 28), active)
    return out + _spectrum(range(28, 36), active)


def _aac_frame(active):
    """AAC-LC, eight short windows in one group, so every pulse starts on a 128-sample grid."""
    pulse = any(active)
    pilot = _spectrum(range(8, 12), [True] * 8)
    sections = "0000" "010" "0001" "001" + ("0000" "001" "0001" "011" if pulse else "")
    channel = (format(168, "08b") + sections + "0" * (4 if pulse else 1) + "000" + pilot
               + (_bands(active) if pulse else ""))
    head = "001" "0000" "1" "0" "10" "0" + format(7 if pulse else 3, "04b") + "1" * 7 + "00"
    return pack_high_first(head + channel * 2 + "111")


def audio(count, pulses):
    """Frames with a quiet pilot tone and a pulse at each listed sample position."""
    windows = {(at + LEAD - 448 - 64) // 128 for at in pulses}
    cache = {}
    for frame in range(count):
        active = tuple(8 * frame + w in windows for w in range(8))
        if active not in cache:
            cache[active] = _aac_frame(active)
        yield cache[active]


def _box(kind, *parts):
    body = b"".join(parts)
    return struct.pack(">I", 8 + len(body)) + kind + body


def _full(kind, *parts, version=0, flags=0):
    return _box(kind, struct.pack(">I", version << 24 | flags), *parts)


MATRIX = struct.pack(">9I", 0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000)


def _descriptor(tag, body):
    return bytes([tag, 0x80, 0x80, 0x80, len(body)]) + body


def _runs(values):
    runs = []
    for value in values:
        if runs and runs[-1][1] == value:
            runs[-1][0] += 1
        else:
            runs.append([1, value])
    return runs


def _track(number, seconds, scale, deltas, sizes, chunks, entry, header, handler, edit, keys=None):
    sound = handler == b"soun"
    span = sum(deltas)
    millis = round(seconds * 1000)
    tkhd = struct.pack(">5I2I4H", 0, 0, number, 0, millis, 0, 0, 0, 0, 0x100 if sound else 0, 0) + MATRIX
    tkhd += struct.pack(">2I", 0 if sound else 1920 << 16, 0 if sound else 1080 << 16)
    runs = _runs(deltas)
    per_chunk = [[i + 1, len(c), 1] for i, c in enumerate(chunks)]
    per_chunk = [row for i, row in enumerate(per_chunk) if i == 0 or row[1] != per_chunk[i - 1][1]]
    table = [
        _full(b"stsd", struct.pack(">I", 1), entry),
        _full(b"stts", struct.pack(">I", len(runs)), *(struct.pack(">2I", *run) for run in runs)),
        _full(b"stsc", struct.pack(">I", len(per_chunk)), *(struct.pack(">3I", *row) for row in per_chunk)),
        _full(b"stsz", struct.pack(">2I", 0, len(sizes)), struct.pack(f">{len(sizes)}I", *sizes)),
        _full(b"stco", struct.pack(">I", len(chunks)), struct.pack(f">{len(chunks)}I", *(c.start for c in chunks))),
    ]
    if keys:
        table.append(_full(b"stss", struct.pack(">I", len(keys)), struct.pack(f">{len(keys)}I", *keys)))
    minf = _box(b"minf", header,
                _box(b"dinf", _full(b"dref", struct.pack(">I", 1), _full(b"url ", flags=1))),
                _box(b"stbl", *table))
    edits = _box(b"edts", _full(b"elst", struct.pack(">3I2H", 1, millis, edit, 1, 0)))
    return _box(b"trak", _full(b"tkhd", tkhd, flags=3), edits, _box(
        b"mdia", _full(b"mdhd", struct.pack(">4I2H", 0, 0, scale, span, 0x55C4, 0)),
        _full(b"hdlr", bytes(4), handler, bytes(12), b"eoc\0"), minf))


class _Chunk:
    def __init__(self, length):
        self.length = length
        self.start = 0

    def __len__(self):
        return self.length


def _avc_entry(fixed_rate):
    sps, pps = _parameters(fixed_rate)
    config = bytes([1]) + sps[1:4] + b"\xff\xe1" + struct.pack(">H", len(sps)) + sps
    config += b"\x01" + struct.pack(">H", len(pps)) + pps
    return _box(b"avc1", bytes(6), struct.pack(">H", 1), bytes(16), struct.pack(">2H", 1920, 1080),
                struct.pack(">3IH", 0x480000, 0x480000, 0, 1), bytes(32), struct.pack(">Hh", 24, -1),
                _box(b"avcC", config))


def _aac_entry():
    config = _descriptor(4, b"\x40\x15" + bytes(3) + struct.pack(">2I", 64000, 64000)
                         + _descriptor(5, b"\x11\x90"))
    esds = _full(b"esds", _descriptor(3, struct.pack(">HB", 1, 0) + config + _descriptor(6, b"\x02")))
    return _box(b"mp4a", bytes(6), struct.pack(">H", 1), bytes(8), struct.pack(">4HI", 2, 16, 0, 0, RATE << 16),
                esds)


def write_mp4(file, seconds, frames=(), durations=None, pulses=()):
    """Mux to a seekable file. Durations are in 1/30000 s and default to constant 30 fps."""
    frames = list(frames)
    durations = durations or [1000] * len(frames)
    samples = RATE * seconds
    sounds = list(audio((samples + LEAD + 1023) // 1024 + 1, pulses))
    order = []
    if frames:
        clock = begin = 0
        for i, span in enumerate(durations):
            clock += span
            if i + 1 == len(frames) or clock // 15000 != (clock - span) // 15000:
                order.append((clock * 8 // 5 - 1, 0, begin, i + 1))
                begin = i + 1
    order += [((n + 23) * 1024, 1, n, min(n + 23, len(sounds))) for n in range(0, len(sounds), 23)]
    order.sort()
    media = (frames, sounds)
    chunks = ([], [])
    for _, kind, begin, end in order:
        chunks[kind].append(_Chunk(end - begin))
    ftyp = _box(b"ftyp", b"isom", struct.pack(">I", 512), b"isomiso2avc1mp41")

    def index():
        tracks = []
        if frames:
            keys = list(range(1, len(frames) + 1, FPS))
            header = _full(b"vmhd", bytes(8), flags=1)
            tracks.append(_track(1, seconds, 30000, durations, [len(f) for f in frames], chunks[0],
                                 _avc_entry(len(set(durations)) == 1), header, b"vide", 0, keys))
        tracks.append(_track(len(tracks) + 1, seconds, RATE, [1024] * len(sounds), [len(s) for s in sounds],
                             chunks[1], _aac_entry(), _full(b"smhd", bytes(4)), b"soun", LEAD))
        mvhd = struct.pack(">4IIH", 0, 0, 1000, round(seconds * 1000), 0x10000, 0x100) + bytes(10) + MATRIX
        return _box(b"moov", _full(b"mvhd", mvhd, bytes(24), struct.pack(">I", len(tracks) + 1)), *tracks)

    offset = len(ftyp) + len(index()) + 8
    taken = [0, 0]
    for _, kind, begin, end in order:
        chunks[kind][taken[kind]].start = offset
        taken[kind] += 1
        offset += sum(map(len, media[kind][begin:end]))
    moov = index()
    file.write(ftyp + moov + struct.pack(">I", offset - len(ftyp) - len(moov)) + b"mdat")
    for _, kind, begin, end in order:
        file.write(b"".join(media[kind][begin:end]))


def clip(file, key, number):
    """Twelve seconds at 8 Mbit/s with a flash and a pulse every half second."""
    write_mp4(file, 12, video(key, 360, clip=number, bitrate=8_000_000), pulses=range(0, 12 * RATE, RATE // 2))
