"""clean_package.py <in> <out>: copy a package written by Office without the save folder and the names of people."""
import re
import sys
import zipfile

src, dst = sys.argv[1:]
with zipfile.ZipFile(src) as a, zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as b:
    for i in a.infolist():
        data = a.read(i)
        if i.filename.endswith(".xml"):
            text = data.decode("utf-8")
            text = re.sub(r'<mc:AlternateContent[^>]*><mc:Choice Requires="x15"><x15ac:absPath.*?</mc:AlternateContent>', "", text, flags=re.S)
            if i.filename == "docProps/core.xml":
                text = re.sub(r"<(dc:creator|cp:lastModifiedBy)>.*?</\1>", r"<\1></\1>", text)
            text = re.sub(r"<author>(?!tc=).*?</author>", "<author>EOC</author>", text, flags=re.S)
            text = re.sub(r'(<person [^>]*?displayName=")[^"]*', r"\1EOC", text)
            text = re.sub(r'(<person [^>]*?userId=")[^"]*', r"\g<1>0123456789abcdef", text)
            text = re.sub(r'(<pivotCacheDefinition [^>]*?refreshedBy=")[^"]*', r"\1EOC", text)
            data = text.encode("utf-8")
        info = zipfile.ZipInfo(i.filename, (1980, 1, 1, 0, 0, 0))
        info.compress_type = zipfile.ZIP_DEFLATED
        b.writestr(info, data)
