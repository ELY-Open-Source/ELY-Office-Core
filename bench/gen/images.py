import struct
import zlib

from gen.wire import pack_high_first, zlib_stream

DC = {0: "00", 1: "01", 2: "100", 3: "101", 4: "110", 5: "1110"}
AC = {0x00: "00", 0x01: "01", 0x02: "100", 0x03: "101", 0x11: "1100", 0x04: "1101", 0x12: "11100", 0x21: "11101"}
ZIGZAG = [n for d in range(15) for n in (
    [(d - c) * 8 + c for c in range(8) if 0 <= d - c < 8] if d % 2 else
    [r * 8 + d - r for r in range(8) if 0 <= d - r < 8])]


def _table(kind, codes):
    order = sorted(codes, key=lambda s: (len(codes[s]), codes[s]))
    counts = bytes(sum(len(c) == n for c in codes.values()) for n in range(1, 17))
    return b"\xff\xc4" + struct.pack(">H", 19 + len(order)) + bytes([kind]) + counts + bytes(order)


def _value(value, size):
    return format(value if value > 0 else value + (1 << size) - 1, f"0{size}b") if size else ""


def _texture(rng, count):
    """One block of AC coefficients whose size falls with frequency, as in a photograph."""
    bits = ""
    for i in range(count):
        size = 4 if i < 3 else 3 if i < 8 else rng.between(1, 2)
        value = rng.between(1 << (size - 1), (1 << size) - 1) * (1 if rng.below(2) else -1)
        run = 0x10 if i >= 8 and rng.below(4) == 0 and size < 3 else 0
        bits += AC[run | size] + _value(value, size)
    return bits + AC[0]


def jpeg(rng, width, height, detail):
    """A baseline 4:2:0 image built from coefficients, so no transform or rounding is involved."""
    textures = [_texture(rng, detail) for _ in range(257)]
    steps = {d: DC[abs(d).bit_length()] + _value(d, abs(d).bit_length()) for d in range(-31, 32)}
    levels = [rng.between(-60, 60) for _ in range(3)]
    previous = [0, 0, 0]
    out = []
    columns, rows = -(-width // 16), -(-height // 16)
    for i in range(columns * rows):
        for plane in (0, 0, 0, 0, 1, 2):
            goal = levels[plane] + rng.below(9) - 4
            step = max(-31, min(31, goal - previous[plane]))
            previous[plane] += step
            out.append(steps[step])
            out.append(textures[rng.below(257)] if plane == 0 or rng.below(3) == 0 else AC[0])
        if i % 97 == 0:
            levels[rng.below(3)] = rng.between(-60, 60)
    scan = pack_high_first("".join(out), "1").replace(b"\xff", b"\xff\0")
    steps = bytes(2 + ZIGZAG[i] // 8 + ZIGZAG[i] % 8 for i in range(64))
    frame = struct.pack(">BHHB", 8, height, width, 3) + bytes([1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0])
    return (b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0"
            + b"\xff\xdb\0\x43\0" + bytes([8]) + steps[1:] + b"\xff\xc0\0\x11" + frame
            + _table(0, DC) + _table(0x10, AC)
            + b"\xff\xda\0\x0c\x03\x01\0\x02\0\x03\0\0\x3f\0" + scan + b"\xff\xd9")


def png(rng, size):
    """An RGBA badge with a transparent surround and a half-transparent ring."""
    color = bytes(rng.between(40, 220) for _ in range(3))
    inner = bytes(255 - c for c in color)
    clear, ring, core = bytes(4), color + b"\x80", inner + b"\xff"
    half = size // 2
    pieces = []
    for y in range(size):
        dy = (y - half) ** 2
        pieces.append(b"\0")
        for x in range(0, size, 8):
            span = (x + 4 - half) ** 2 + dy
            pieces.append((core if span < (half * 5 // 8) ** 2 else ring if span < half ** 2 else clear) * 8)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib_stream(pieces)) + chunk(b"IEND", b"")
