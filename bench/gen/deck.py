from dataclasses import dataclass, field

EMU_MM = 36000
SLIDE = (12192000, 6858000)


@dataclass(slots=True)
class Shape:
    """`box` is x, y, width, height in whole millimetres."""

    name: str
    kind: str
    box: tuple
    text: str = ""
    role: str = ""
    color: str = "00756B"
    alpha: int = 100
    size: int = 1600
    data: object = None
    media: object = None


@dataclass(slots=True)
class Media:
    """`source` is the package name or link target. `content` is None for a linked file."""

    source: str
    kind: str = "video"
    linked: bool = False
    trim: tuple = ()
    bookmark: tuple = ()
    captions: bytes = b""
    pages: int = 1


@dataclass(slots=True)
class Effect:
    name: str
    kind: str
    start: str = "click"
    duration: int = 400
    delay: int = 0
    vector: tuple = (0, 0)
    trigger: str = ""
    bookmark: str = ""
    until: int = 0


@dataclass(slots=True)
class Slide:
    layout: int
    shapes: list
    notes: str = ""
    transition: str = ""
    wait: int = -1
    effects: list = field(default_factory=list)


@dataclass(slots=True)
class Chart:
    title: str
    labels: tuple
    values: list
