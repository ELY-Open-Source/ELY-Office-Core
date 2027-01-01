"""powerpoint_effects.py <authored.pptx> <output.pptx>

Cuts the deck that powerpoint_effects.ps1 let PowerPoint write down to its 197 pages with one preset effect each.
Pages with media and the document properties are left out, so no name of a person gets into the fixture.
"""
import re
import sys
import zipfile

FIRST = 13


def main(source, target):
    with zipfile.ZipFile(source) as package:
        parts = {name: package.read(name) for name in package.namelist()}
    kept = {name: parts[name].decode("utf-8") for name in
            ("[Content_Types].xml", "_rels/.rels", "ppt/presentation.xml", "ppt/_rels/presentation.xml.rels")}

    def drop(part):
        kept["[Content_Types].xml"] = re.sub(
            rf'<Override PartName="/{re.escape(part)}"[^>]*/>', "", kept["[Content_Types].xml"])
        del parts[part]

    for name in [name for name in parts if name.startswith("docProps/")]:
        drop(name)
        kept["_rels/.rels"] = re.sub(
            rf'<Relationship [^>]*Target="{re.escape(name)}"[^>]*/>', "", kept["_rels/.rels"])
    for page in range(1, FIRST):
        links = kept["ppt/_rels/presentation.xml.rels"]
        link = re.search(rf'<Relationship [^>]*Target="slides/slide{page}.xml"[^>]*/>', links)[0]
        key = re.search(r'Id="([^"]+)"', link)[1]
        kept["ppt/_rels/presentation.xml.rels"] = links.replace(link, "")
        kept["ppt/presentation.xml"] = re.sub(
            rf'<p:sldId [^>]*r:id="{key}"[^>]*/>', "", kept["ppt/presentation.xml"])
        drop(f"ppt/slides/slide{page}.xml")
        del parts[f"ppt/slides/_rels/slide{page}.xml.rels"]
    for name in [name for name in parts if name.startswith("ppt/media/")]:
        drop(name)
    parts.update({name: text.encode() for name, text in kept.items()})
    if re.search(rb"creator|lastModifiedBy|Users\\", b"\n".join(parts.values())):
        sys.exit("the deck names a person or a folder")
    with zipfile.ZipFile(target, "w") as package:
        for name in sorted(parts, key=lambda name: name != "[Content_Types].xml"):
            package.writestr(zipfile.ZipInfo(name, (2026, 12, 31, 0, 0, 0)), parts[name], zipfile.ZIP_DEFLATED, 9)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(*sys.argv[1:])
