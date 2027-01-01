from pathlib import Path

from fixtures.office import package, relationships
from fixtures.presentation import order
from fixtures.word import MIME, PAGE, ROOT_RELS, _document, headless
from fixtures.workbook import MIME as SHEET_MIME, REL, SHEET


ENTRIES = Path(__file__).resolve().parent / "entries"


def locked():
    body = f"""
    <w:p><w:bookmarkStart w:id="1" w:name="OrderNo"/><w:r><w:t>R-17</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
    <w:p><w:bookmarkStart w:id="2" w:name="Approved"/><w:sdt><w:sdtPr><w:tag w:val="approved"/><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent>
      <w:r><w:t>1250</w:t></w:r></w:sdtContent></w:sdt><w:bookmarkEnd w:id="2"/></w:p>
    <w:sectPr>{PAGE}</w:sectPr>"""
    return package(
        {"_rels/.rels": ROOT_RELS, "word/document.xml": _document(body)},
        {"word/document.xml": MIME + "document.main+xml"},
    )


def region():
    rows = "".join(
        f'<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}"><v>{r * 10}</v></c>'
        f'<c r="C{r}"><f>A{r}*B{r}</f><v>{r * r * 10}</v></c></row>'
        for r in range(1, 4)
    )
    parts = {
        "_rels/.rels": relationships(("rId1", "officeDocument", "xl/workbook.xml")),
        "xl/workbook.xml": f"""<workbook xmlns="{SHEET}" xmlns:r="{REL}">
          <sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>""",
        "xl/_rels/workbook.xml.rels": relationships(("rId1", "worksheet", "worksheets/sheet1.xml")),
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{SHEET}"><sheetData>{rows}</sheetData></worksheet>',
    }
    return package(parts, {
        "xl/workbook.xml": SHEET_MIME + "spreadsheetml.sheet.main+xml",
        "xl/worksheets/sheet1.xml": SHEET_MIME + "spreadsheetml.worksheet+xml",
    })


def files():
    return {"order.docx": headless(), "locked.docx": locked(), "region.xlsx": region(), "order.pptx": order()}


if __name__ == "__main__":
    for name, content in files().items():
        (ENTRIES / name).write_bytes(content)
