from concurrent.futures import ThreadPoolExecutor
from hashlib import sha1, sha256
from io import BytesIO
from pathlib import Path
from urllib.parse import quote
from urllib.request import urlopen

import fontTools
from fontTools import subset
from fontTools.ttLib import TTFont

REVISION = "d50d12f162efc7bde4ce60f64b03949c56c9f317"
FONTS = (
    ("Latn", "ofl/notosans/NotoSans[wdth,wght].ttf",
     "75575046c015ff623a848096a15779867ba71453", "6843f31878c9945e1e71e1baa275546b4eefead8"),
    ("Arab", "ofl/notosansarabic/NotoSansArabic[wdth,wght].ttf",
     "f1d01edce4ebaedcbe9a06fc75fec07b304ec3df", "14c589f6384505ede3f8e52627d397513af3662d"),
    ("Hebr", "ofl/notosanshebrew/NotoSansHebrew[wdth,wght].ttf",
     "f31f73b8be8086692ff0156544f80975640e5a42", "56662b6243717dbe8acee6d87c3f0e795f9c4295"),
    ("Deva", "ofl/notosansdevanagari/NotoSansDevanagari[wdth,wght].ttf",
     "163f04bddc5a96fc523e4080466cac5c588f6594", "cd2cc5c94b4151933eba6ee508e3975274d6fa07"),
    ("Jpan", "ofl/notosansjp/NotoSansJP[wght].ttf",
     "cdd8f083c1f5928ff3361f8cda4d3fc9462cbe89", "1c9f43281b8f216c5461fe9ac729afbade7724e4"),
    ("Kore", "ofl/notosanskr/NotoSansKR[wght].ttf",
     "b386890ba945e1f39448a6b59f20c5d194f58808", "1c9f43281b8f216c5461fe9ac729afbade7724e4"),
    ("Hans", "ofl/notosanssc/NotoSansSC[wght].ttf",
     "fb0637bafbcd804fe32152370a1225990745b4bc", "1c9f43281b8f216c5461fe9ac729afbade7724e4"),
    ("Deck", "ofl/notosanssc/NotoSansSC[wght].ttf",
     "fb0637bafbcd804fe32152370a1225990745b4bc", "1c9f43281b8f216c5461fe9ac729afbade7724e4"),
    ("Hant", "ofl/notosanstc/NotoSansTC[wght].ttf",
     "82943579ad39c281212df8f14ac999824694a6ab", "1c9f43281b8f216c5461fe9ac729afbade7724e4"),
)
DEST = Path(__file__).resolve().parent / "fixtures" / "fonts"
EAST_ASIAN = "初版往返校验文本修订后形式形势示例演示简簡体體中文華汉漢字國国語语注音東東京日月本一二三四五六七八九十。、「」『』《》！？：；（）…ーぁあいうえおかきくけこカタカナアイウエオ한글한국어가각나다라"
COVERAGE = {
    "Latn": set(range(0x20, 0x180)) | set(range(0x300, 0x370)),
    "Arab": set(range(0x600, 0x700)),
    "Hebr": set(range(0x590, 0x600)),
    "Deva": set(range(0x900, 0x980)),
    # Every character of the first slide in the show sample.
    "Deck": set(map(ord, "季度演示概览核心亮点")),
}
PUNCTUATION = {0x20, 0x2D, 0xA0, 0xAD, 0x200C, 0x200D, 0x2010, 0x2011, 0x2014, 0x2026, 0xFFFD}


def fetch(path, blob):
    url = f"https://raw.githubusercontent.com/google/fonts/{REVISION}/{quote(path)}"
    with urlopen(url, timeout=100) as response:
        data = response.read()
    if sha1(f"blob {len(data)}\0".encode() + data).hexdigest() != blob:
        raise ValueError(path)
    return data


def generate(spec):
    script, path, source_id, license_id = spec
    license_text = fetch(path.rsplit("/", 1)[0] + "/OFL.txt", license_id)
    if b"SIL OPEN FONT LICENSE Version 1.1" not in license_text:
        raise ValueError(path)
    data = fetch(path, source_id)
    font = TTFont(BytesIO(data), recalcTimestamp=False)
    version = font["name"].getDebugName(5)
    options = subset.Options()
    options.name_IDs = ["*"]
    options.name_languages = ["*"]
    options.layout_features = ["*"]
    options.notdef_outline = True
    sub = subset.Subsetter(options)
    sub.populate(unicodes=sorted(COVERAGE.get(script, set(map(ord, EAST_ASIAN))) | PUNCTUATION))
    sub.subset(font)
    for record in font["name"].names:
        if record.nameID in {1, 3, 4, 6, 16, 18, 21, 25}:
            name = "EOC-" + script
            if record.platformID == 3 and record.langID not in (0, 0x409) and record.nameID in (1, 16):
                name += f"-{record.langID:04X}"
            record.string = name.encode(record.getEncoding())
    if script == "Hans":
        for key in (1, 16):
            font["name"].setName("EOC-形势", key, 3, 1, 0x0804)
    out = BytesIO()
    font.save(out)
    partial = out.getvalue()
    TTFont(BytesIO(partial), checkChecksums=2, lazy=False).ensureDecompiled()
    print(script, version, len(partial), sha256(data).hexdigest(), sha256(partial).hexdigest(), flush=True)
    return script, license_text, partial


if __name__ == "__main__":
    if fontTools.version != "4.66.1":
        raise RuntimeError(fontTools.version)
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(generate, FONTS))
    for script, license_text, partial in results:
        root = DEST / script
        root.mkdir(parents=True, exist_ok=True)
        for name, data in (("OFL.txt", license_text), ("font.ttf", partial)):
            target = root / name
            if target.exists():
                if target.read_bytes() != data:
                    raise ValueError(target)
            else:
                with target.open("xb") as file:
                    file.write(data)
