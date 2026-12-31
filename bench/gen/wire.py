import random
import re
import struct
import zlib
from hashlib import sha256

PIECES = re.compile(rb'\d+|(?:"/?>)?(?:<[^>\d]*>?)+|[^\d<]+')
WINDOW = 32768
CHUNK = 1 << 20


def escape(text):
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")


class Rng:
    """Python only promises that Random.random() repeats across versions, so every draw uses it."""

    def __init__(self, *key):
        digest = sha256("/".join(map(str, key)).encode()).digest()
        self.draw = random.Random(int.from_bytes(digest[:8], "big")).random

    def below(self, n):
        return int(self.draw() * n)

    def between(self, low, high):
        return low + int(self.draw() * (high - low + 1))

    def pick(self, items):
        return items[int(self.draw() * len(items))]

    def shuffle(self, items):
        draw = self.draw
        for i in range(len(items) - 1, 0, -1):
            j = int(draw() * (i + 1))
            items[i], items[j] = items[j], items[i]
        return items


def _low_first(value, width):
    return format(value, f"0{width}b")[::-1] if width else ""


def _length_codes():
    codes = {}
    base = 3
    for symbol in range(257, 285):
        extra = 0 if symbol < 265 else (symbol - 261) // 4
        code = format(symbol - 256, "07b") if symbol < 280 else format(symbol - 88, "08b")
        for offset in range(1 << extra):
            codes[base + offset] = code + _low_first(offset, extra)
        base += 1 << extra
    codes[258] = "11000101"
    return codes


def _distance_code(distance):
    value = distance - 1
    if value < 4:
        return format(value, "05b")
    extra = value.bit_length() - 2
    symbol = 2 * extra + (value >> extra)
    return format(symbol, "05b") + _low_first(value & ((1 << extra) - 1), extra)


LITERALS = [format(48 + b, "08b") if b < 144 else format(256 + b, "09b") for b in range(256)]
LENGTHS = _length_codes()


class Deflate:
    """RFC 1951 with one fixed-Huffman block. zlib and zlib-ng disagree on output, this cannot."""

    def __init__(self):
        self.bits = "110"
        self.position = 0
        self.seen = {}
        self.literals = {}
        self.distances = {}

    def feed(self, data):
        return self.feed_pieces(PIECES.findall(data))

    def feed_pieces(self, pieces):
        out = [self.bits]
        put = out.append
        position = self.position
        seen, literals, distances = self.seen, self.literals, self.distances
        for piece in pieces:
            size = len(piece)
            if size > 3:
                distance = position - seen.get(piece, -WINDOW - 1)
                seen[piece] = position
                if distance <= WINDOW:
                    code = distances.get(distance)
                    if code is None:
                        code = distances[distance] = _distance_code(distance)
                    position += size
                    while size > 258:
                        step = 258 if size > 260 else size - 3
                        put(LENGTHS[step] + code)
                        size -= step
                    put(LENGTHS[size] + code)
                    continue
                put("".join([LITERALS[b] for b in piece]))
            else:
                code = literals.get(piece)
                if code is None:
                    code = literals[piece] = "".join([LITERALS[b] for b in piece])
                put(code)
            position += size
        self.position = position
        if len(seen) > 1 << 17:
            self.seen = {p: at for p, at in seen.items() if position - at <= WINDOW}
        bits = "".join(out)
        whole = len(bits) & ~7
        self.bits = bits[whole:]
        return pack_low_first(bits[:whole])

    def finish(self):
        bits = self.bits + "0000000"
        return pack_low_first(bits + "0" * (-len(bits) % 8))


def pack_low_first(bits):
    return int(bits[::-1], 2).to_bytes(len(bits) // 8, "little") if bits else b""


def pack_high_first(bits, pad="0"):
    bits += pad * (-len(bits) % 8)
    return int(bits, 2).to_bytes(len(bits) // 8, "big") if bits else b""


def zlib_stream(pieces):
    coder = Deflate()
    check = struct.pack(">I", zlib.adler32(b"".join(pieces)))
    return b"\x78\x01" + coder.feed_pieces(pieces) + coder.finish() + check


class Zip:
    """A ZIP writer with fixed metadata, for a new path or an open buffer. Sizes are patched in after each member."""

    def __init__(self, path):
        self.file = path if hasattr(path, "write") else open(path, "xb")
        self.owned = self.file is not path
        self.entries = []

    def __enter__(self):
        return self

    def __exit__(self, kind, *_):
        if kind is None:
            self._directory()
        if self.owned:
            self.file.close()

    def add(self, name, chunks, stored=False):
        if isinstance(chunks, str):
            chunks = chunks.encode()
        if isinstance(chunks, bytes):
            chunks = (chunks,)
        file = self.file
        start = file.tell()
        raw = name.encode("ascii")
        file.write(bytes(30) + raw)
        coder = None if stored else Deflate()
        crc = size = 0
        for data in _batches(chunks):
            crc = zlib.crc32(data, crc)
            size += len(data)
            file.write(data if stored else coder.feed(data))
        if coder:
            file.write(coder.finish())
        end = file.tell()
        packed = end - start - 30 - len(raw)
        fields = struct.pack("<5H3I2H", 20, 0, 0 if stored else 8, 0, 0x21, crc, packed, size, len(raw), 0)
        file.seek(start)
        file.write(b"PK\x03\x04" + fields)
        file.seek(end)
        self.entries.append((raw, fields, start))

    def _directory(self):
        start = self.file.tell()
        for raw, fields, offset in self.entries:
            self.file.write(b"PK\x01\x02" + struct.pack("<H", 20) + fields
                            + struct.pack("<3H2I", 0, 0, 0, 0, offset) + raw)
        size = self.file.tell() - start
        count = len(self.entries)
        self.file.write(b"PK\x05\x06" + struct.pack("<4H2IH", 0, 0, count, count, size, start, 0))


def _batches(chunks):
    batch, size = [], 0
    for chunk in chunks:
        batch.append(chunk.encode() if isinstance(chunk, str) else chunk)
        size += len(batch[-1])
        if size >= CHUNK:
            yield b"".join(batch)
            batch, size = [], 0
    if batch:
        yield b"".join(batch)
