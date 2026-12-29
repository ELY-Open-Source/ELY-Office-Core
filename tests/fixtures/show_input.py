import json
import subprocess
from hashlib import sha256
from pathlib import Path


def overlays():
    slide = {
        "slide": 1,
        "timer": {
            "id": 1, "seconds": 60, "spot": "corner", "at": None,
            "ahead": False, "ending": "none", "sound": "none",
        },
        "score": {"path": None, "name": "analysis.xlsx", "sheet": "Pivot"},
    }
    return b"ElyShow\n" + json.dumps({"version": 1, "slides": [slide]}, separators=(",", ":")).encode()


def video():
    return Path(__file__).with_name("sync.mp4").read_bytes()


if __name__ == "__main__":
    frames = bytearray()
    for i in range(60):
        color = b"\xff\xff\xff" if i % 15 == 0 else b"\x10\x1e\x30"
        stripe = b"\xf0\x9a\x33" * 12
        row = color * (2 * i) + stripe + color * (148 - 2 * i)
        frames.extend(row * 90)
    path = Path(__file__).resolve().with_name("sync.candidate.mp4")
    version = subprocess.check_output(["ffmpeg", "-version"], timeout=10)
    print(version.splitlines()[0].decode())
    subprocess.run([
        "ffmpeg", "-n", "-nostdin", "-v", "error",
        "-f", "rawvideo", "-pixel_format", "rgb24", "-video_size", "160x90",
        "-framerate", "30", "-i", "pipe:0",
        "-f", "lavfi", "-i", r"aevalsrc=0.45*lt(mod(n\,24000)\,48):s=48000:d=2",
        "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-pix_fmt", "yuv420p",
        "-threads", "1", "-g", "30", "-crf", "16", "-c:a", "aac", "-b:a", "64k",
        "-fflags", "+bitexact", "-flags:v", "+bitexact", "-flags:a", "+bitexact", path,
    ], input=frames, check=True, timeout=30)
    candidate = path.read_bytes()
    print(f"{path.name} bytes={len(candidate)} sha256={sha256(candidate).hexdigest()}")
    if candidate != video():
        raise SystemExit(1)
    path.unlink()
