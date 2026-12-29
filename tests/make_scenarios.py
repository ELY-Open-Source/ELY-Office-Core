from hashlib import sha256
from pathlib import Path

from fixtures.presentation import presentation, slide_size
from fixtures.show_input import overlays, video
from fixtures.word import contract, headless, page_width
from fixtures.workbook import analysis, sheet_name


def samples():
    return {
        "contract.docx": contract(),
        "analysis.xlsx": analysis(),
        "analysis-no-cache.xlsx": analysis(cached=False),
        "show.pptx": presentation(video(), overlays()),
        "headless.docx": headless(),
        "revision-42.docx": headless("R-18"),
        "revision-43.docx": headless("R-19"),
        "external.docx": headless("R-99"),
        "width-31680.docx": page_width(31680),
        "width-31681.docx": page_width(31681),
        "name-31.xlsx": sheet_name(31),
        "name-32.xlsx": sheet_name(32),
        "size-explicit.pptx": slide_size(explicit=True),
        "size-omitted.pptx": slide_size(explicit=False),
    }


if __name__ == "__main__":
    folder = Path(__file__).resolve().parent / "scenario-inputs"
    folder.mkdir()
    for name, content in samples().items():
        with (folder / name).open("xb") as file:
            file.write(content)
        print(f"{sha256(content).hexdigest()}  {name}")
