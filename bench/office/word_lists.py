"""Lists that Word saved, cut down to what a reader of list styles needs.

word_lists.py build <folder>   chapters.docx: marks around a number, sublevels, an interruption, a restart and a plain list
word_lists.py cut <folder>     what word_lists.ps1 saved there from it, and from a document that word_numbers.py writes
                               with one list for each number format, as formats.rtf and formats.htm
"""
import re
import sys
import zipfile
from pathlib import Path

from word_cases import parts

ROOT = Path(__file__).resolve().parents[2]
CLIPBOARD = ROOT / "crates/eoc-io/src/clipboard"
CHAPTERS = [("a", 1, 0), ("b", 1, 1), ("c", 1, 2), ("x", 0, 0), ("d", 1, 0), ("e", 2, 0), ("f", 3, 0), ("g", 3, 0)]


def level(index, kind, mark, start=1):
    left = 720 * (index + 1)
    return (f'<w:lvl w:ilvl="{index}"><w:start w:val="{start}"/><w:numFmt w:val="{kind}"/><w:lvlText w:val="{mark}"/>'
            f'<w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>')


def build(folder):
    chapters = (level(0, "chineseCountingThousand", "\u7b2c%1\u7ae0", 3) + level(1, "lowerLetter", "(%1.%2)") +
                level(2, "bullet", "\u2013"))
    numbering = (f'<w:abstractNum w:abstractNumId="0">{chapters}</w:abstractNum>'
                 f'<w:abstractNum w:abstractNumId="1">{level(0, "decimal", "%1.")}</w:abstractNum>'
                 '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="0"/>'
                 '<w:lvlOverride w:ilvl="0"><w:startOverride w:val="9"/></w:lvlOverride></w:num>'
                 '<w:num w:numId="3"><w:abstractNumId w:val="1"/></w:num>')
    body = ""
    for text, number, depth in CHAPTERS:
        listed = f'<w:pPr><w:numPr><w:ilvl w:val="{depth}"/><w:numId w:val="{number}"/></w:numPr></w:pPr>' if number else ""
        body += f"<w:p>{listed}<w:r><w:t>{text}</w:t></w:r></w:p>"
    folder.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(folder / "chapters.docx", "w", zipfile.ZIP_DEFLATED) as archive:
        for name, text in parts({"body": body, "numbering": numbering}):
            archive.writestr(name, text)


def group(text, at):
    """The group that begins at this brace."""
    depth, end = 0, at
    while depth or end == at:
        if text[end] == "\\":
            end += 2
            continue
        depth += {"{": 1, "}": -1}.get(text[end], 0)
        end += 1
    return text[at:end]


def groups(text, word):
    at = text.find(word)
    while at >= 0:
        found = group(text, at)
        yield found
        at = text.find(word, at + len(found))


def cut_html(text, whole):
    rules = re.findall(r"@list l\d+(?::level\d(?: lfo\d+)?)?\n\t\{[^}]*\}" if whole else r"@list l\d+:level1\n\t\{[^}]*\}", text)
    body = text[text.index("<body"):]
    if whole:
        items = [re.search(r"<div class=WordSection1>\n*(.*?)\n*</div>", body, re.S)[1]]
    else:
        items = re.findall(r"<p class=MsoNormal [^>]*mso-list:.*?</p>", body, re.S)
    items = [re.sub(r"(?:&nbsp;){3,}", "&nbsp;&nbsp;&nbsp;", item) for item in items]
    head = ('<html xmlns:w="urn:schemas-microsoft-com:office:word">\n<head><meta http-equiv=Content-Type '
            'content="text/html; charset=utf-8">\n<style>\n<!--\n')
    return head + "\n".join(rules) + "\n-->\n</style></head>\n<body>\n" + "\n\n".join(items) + "\n</body></html>\n"


def cut_rtf(text, whole):
    lists = []
    for found in groups(next(groups(text, "{\\*\\listtable")), "{\\list\\"):
        levels = list(groups(found, "{\\listlevel"))
        levels = "".join(re.sub(r"\\leveltemplateid-?\d+", "", level) for level in (levels if whole else levels[:1]))
        lists.append("{\\list" + levels + "{\\listname ;}" + found[found.rindex("\\listid"):])
    items = text[text.index("{\\listtext"):]
    after = items.rindex("{\\listtext")
    end = re.search(r"\{\\\*\\(?:themedata|latentstyles|datastore|colorschememapping)", items[after:]).start()
    # The space behind a control word is a part of it, and would be text without the word.
    items = re.sub(r"(?<=[ \n])\\(?:insrsid|rsid|pararsid|charrsid)\d+ ", "", items[:after + end])
    items = re.sub(r"\\(?:insrsid|rsid|pararsid|charrsid)\d+", "", items)
    return ("{\\rtf1\\ansi\\ansicpg1252\\uc1\\deff0" + next(groups(text, "{\\fonttbl")) + "\n{\\*\\listtable\n" +
            "\n".join(lists) + "}\n" + next(groups(text, "{\\*\\listoverridetable")) + "\n" + items.strip() + "}\n")


def cut(folder):
    for source, encoding, take, target in (
        ("formats.htm", "utf-8", cut_html, "html/word-lists.html"), ("formats.rtf", "latin-1", cut_rtf, "rtf/word-lists.rtf"),
        ("chapters.htm", "utf-8", cut_html, "html/word-chapters.html"), ("chapters.rtf", "latin-1", cut_rtf, "rtf/word-chapters.rtf"),
    ):
        if (folder / source).is_file():
            text = (folder / source).read_bytes().decode(encoding).replace("\r\n", "\n")
            (CLIPBOARD / target).write_bytes(take(text, source.startswith("chapters")).encode(encoding))


if __name__ == "__main__":
    {"build": build, "cut": cut}[sys.argv[1]](Path(sys.argv[2]))
