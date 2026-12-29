from hashlib import sha256
from pathlib import Path

from fixtures.presentation import presentation
from fixtures.show_input import overlays, video
from fixtures.word import contract, headless
from fixtures.workbook import analysis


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
    }


if __name__ == "__main__":
    folder = Path(__file__).resolve().parent / "scenario-inputs"
    folder.mkdir()
    for name, content in samples().items():
        with (folder / name).open("xb") as file:
            file.write(content)
        print(f"{sha256(content).hexdigest()}  {name}")
