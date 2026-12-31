from gen.wire import escape

NAMESPACES = {
    "office": "office:1.0", "style": "style:1.0", "text": "text:1.0", "table": "table:1.0", "draw": "drawing:1.0",
    "fo": "xsl-fo-compatible:1.0", "svg": "svg-compatible:1.0", "number": "datastyle:1.0", "chart": "chart:1.0",
    "presentation": "presentation:1.0", "smil": "smil-compatible:1.0", "anim": "animation:1.0",
}
EXTENDED = 'xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"'
NS = " ".join(f'xmlns:{k}="urn:oasis:names:tc:opendocument:xmlns:{v}"' for k, v in NAMESPACES.items())
NS += ' xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:dc="http://purl.org/dc/elements/1.1/"'
NS += ' xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2"'
HEAD = '<?xml version="1.0" encoding="UTF-8"?>\n'
MEDIA = {"jpg": "image/jpeg", "png": "image/png", "mp4": "video/mp4", "m4a": "audio/mp4", "xml": "text/xml"}


def root(name, version, extended=False):
    return f'{HEAD}<office:{name} {NS}{" " + EXTENDED if extended else ""} office:version="{version}">'


def save(archive, kind, version, extended, parts, stored=(), objects=()):
    """`parts` holds XML members. The media type comes first and uncompressed, as ODF part 2 requires."""
    mime = f"application/vnd.oasis.opendocument.{kind}"
    archive.add("mimetype", mime, stored=True)
    space = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"
    rows = [f'<manifest:file-entry manifest:full-path="/" manifest:version="{version}" manifest:media-type="{mime}"/>']
    rows += [f'<manifest:file-entry manifest:full-path="{folder}/" manifest:version="{version}" '
             f'manifest:media-type="application/vnd.oasis.opendocument.{what}"/>' for folder, what in objects]
    stored = dict(stored)
    for name in [*parts, *stored]:
        rows.append(f'<manifest:file-entry manifest:full-path="{escape(name)}" '
                    f'manifest:media-type="{MEDIA[name.rsplit(".", 1)[1]]}"/>')
    for name, content in parts.items():
        archive.add(name, content)
    for name, content in stored.items():
        archive.add(name, content, stored=True)
    archive.add("META-INF/manifest.xml", f'{HEAD}<manifest:manifest xmlns:manifest="{space}" '
                                         f'manifest:version="{version}">{"".join(rows)}</manifest:manifest>')


def meta(version, extended):
    return root("document-meta", version, extended) + "<office:meta/></office:document-meta>"
