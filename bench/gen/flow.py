"""Page arithmetic in twips. Every line, row and note has a fixed height and every glyph that can wrap is
one em wide, so page boundaries follow from integers and not from font files."""
from dataclasses import dataclass, field

PAGE = (11906, 16838)
MARGIN_X, MARGIN_Y, EDGE = 1800, 1440, 720
SIZE = 210
COLUMNS = (PAGE[0] - 2 * MARGIN_X) // SIZE
LINE, NOTE_RULE, NOTE_LINE = 400, 200, 240
FLOAT_LINES = 10
WORDS = """合同 条款 交付 验收 付款 比例 审计 预算 核对 差异 收入 成本 利润 库存 订单 供应 仓储 运输 质量 检验
标准 规范 记录 归档 权限 审批 流程 节点 责任 部门 岗位 培训 考核 指标 统计 报表 季度 年度 项目 计划 进度 风险
评估 措施 整改 复核 签署 生效 终止 变更 补充 附件 清单 编号 日期 金额 税率 发票 账户 银行 保证 违约 赔偿 争议
仲裁 保密 知识 产权 技术 方案 接口 数据 备份 恢复 监控 告警 日志 部署 测试 上线 运维 服务 支持 响应 时限 客户
需求 设计 开发 评审 文档 版本 发布 说明 安装 配置 参数 环境 网络 设备 机房 电源 温度 湿度 安全 防护 巡检 维护""".split()
LATIN = "EOC Office DOCX XLSX PPTX ODF SDK API PDF ISO QA KPI SLA ERP CRM v2.4 2026-03 A4 GB kWh Rust GPU CPU".split()
DIGITS = "〇一二三四五六七八九"
PROBE, SWAPPED = "基准词甲", "替换词乙"


class Unclear(ValueError):
    """The layout depends on a rule the arithmetic does not cover."""


def serial(number, width=6):
    return "".join(DIGITS[int(d)] for d in str(number).zfill(width))


@dataclass(slots=True, eq=False)
class Block:
    kind: str
    text: str = ""
    key: int = 0
    level: int = 0
    fresh: bool = False
    section_end: bool = False
    note: str = ""
    image: int = 0
    rows: list = field(default_factory=list)
    change: tuple = ()
    target: object = None
    marked: bool = False
    locked: bool = False
    cached: int = 0

    @property
    def lines(self):
        return len(self.rows) if self.kind == "table" else -(-len(self.text) // COLUMNS) or 1


class Layout:
    def __init__(self, top=MARGIN_Y):
        self.room = PAGE[1] - top - MARGIN_Y
        self.used = 0
        self.notes = 0
        self.starts = []
        self.first = {}
        self.rows = {}
        self.sections = []

    @property
    def page(self):
        return len(self.starts)

    def left(self):
        notes = NOTE_RULE + NOTE_LINE * self.notes if self.notes else 0
        return self.room - notes - self.used

    def _turn(self, block, offset):
        self.starts.append((block.key, offset))
        self.used = self.notes = 0

    def place(self, block):
        if not self.starts or block.fresh:
            self._turn(block, 0)
        if block.kind == "table":
            self._table(block)
        elif block.image:
            if self.left() < (FLOAT_LINES + 1) * LINE:
                if self.left() >= LINE:
                    raise Unclear(block.key)
                self._turn(block, 0)
            self.used += (FLOAT_LINES + 1) * LINE
            self.first[block.key] = self.page
        else:
            self._lines(block)
        if block.section_end:
            self.sections.append(self.page)

    def _lines(self, block):
        note = bool(block.note)
        for i in range(block.lines):
            extra = (NOTE_LINE + (0 if self.notes else NOTE_RULE)) if note and i == 0 else 0
            if self.left() < LINE + extra:
                self._turn(block, i * COLUMNS)
            if note and i == 0:
                self.notes += 1
            self.used += LINE
            if i == 0:
                self.first[block.key] = self.page

    def _table(self, block):
        for i in range(len(block.rows)):
            if self.left() < LINE:
                if i == 1:
                    raise Unclear(block.key)
                self._turn(block, i)
                if i:
                    self.used += LINE
            self.used += LINE
            self.rows[block.key, i] = self.page
            if i == 0:
                self.first[block.key] = self.page


def paginate(blocks, top=MARGIN_Y):
    layout = Layout(top)
    for block in blocks:
        layout.place(block)
    return layout


class Writer:
    """Appends random content and keeps every object on a page where its position is certain."""

    def __init__(self, rng):
        self.rng = rng
        self.blocks = []
        self.layout = Layout()
        self.images = 0
        self.probes = 0
        self.pending_fresh = False

    def add(self, kind, text="", **more):
        block = Block(kind, text, len(self.blocks) + 1, fresh=self.pending_fresh, **more)
        self.pending_fresh = False
        self.blocks.append(block)
        self.layout.place(block)
        self.probes += text.count(PROBE)
        return block

    def words(self, count):
        out = ""
        while len(out) < count:
            out += self.rng.pick(WORDS)
        return out[:count]

    def body(self, lines=None):
        lines = lines or self.rng.between(1, 5)
        size = COLUMNS * (lines - 1) + self.rng.between(12, COLUMNS)
        text = serial(len(self.blocks) + 1)
        text += PROBE + self.words(size - 10) if self.rng.below(12) == 0 else self.words(size - 6)
        return self.add("text", text)

    def mixed(self):
        text = serial(len(self.blocks) + 1)
        while True:
            more = f"{self.rng.pick(WORDS)} {self.rng.pick(LATIN)} "
            if len(text) + len(more) > COLUMNS:
                return self.add("text", text.rstrip())
            text += more

    def reserve(self, lines):
        while LINE <= self.layout.left() < lines * LINE:
            self.body(1)

    def picture(self):
        self.reserve(FLOAT_LINES + 1)
        self.images += 1
        return self.add("text", serial(len(self.blocks) + 1) + "图示", image=self.images)

    def table(self, rows):
        self.reserve(2)
        header = ["序号", "事项", "数量", "金额"]
        body = [[str(i), self.rng.pick(WORDS) + self.rng.pick(WORDS), str(self.rng.between(1, 999)),
                 f"{self.rng.between(1, 99999)}.{self.rng.below(100):02d}"] for i in range(1, rows)]
        block = self.add("table", rows=[header, *body])
        self.body(1)
        return block

    def noted(self):
        text = serial(len(self.blocks) + 1) + self.words(self.rng.between(6, 24))
        return self.add("text", text, note=serial(len(self.blocks) + 1) + self.words(12))

    def changed(self):
        text = serial(len(self.blocks) + 1) + self.words(8)
        return self.add("text", text + "原稿修订" + self.words(6), change=(len(text), len(text) + 2, len(text) + 4))

    def end_section(self):
        self.add("text", serial(len(self.blocks) + 1) + "本节结束", section_end=True)
        self.pending_fresh = True

    def until(self, page, lines=0):
        while self.layout.page < page or self.layout.used < lines * LINE:
            self.body(1 if self.layout.page >= page - 1 and self.layout.left() < 8 * LINE else None)


def compare(before, after):
    """Pages are 1-based. `stable_from` is the first new page from which every old boundary recurs, shifted."""
    old, new = before.starts, after.starts
    changed = [i for i in range(min(len(old), len(new))) if old[i] != new[i]]
    if not changed and len(old) == len(new):
        return {"pages": len(new), "first_changed": None, "last_changed": None, "stable_from": 1, "shift": 0}
    first = changed[0] if changed else min(len(old), len(new))
    shift = len(new) - len(old)
    stable = len(new)
    while stable > first and stable - 1 - shift >= 0 and new[stable - 1] == old[stable - 1 - shift]:
        stable -= 1
    last = len(new) if shift else changed[-1] + 1
    return {"pages": len(new), "first_changed": first + 1, "last_changed": last,
            "stable_from": stable + 1 if stable < len(new) else None, "shift": shift}


def moved(blocks, before, after):
    found = {}
    for block in blocks:
        if block.kind == "table":
            for i in range(1, len(block.rows)):
                pair = before.rows[block.key, i], after.rows[block.key, i]
                if pair[0] < pair[1]:
                    found.setdefault("row", {"key": block.key, "row": i, "pages": pair})
        elif block.note or block.image:
            pair = before.first[block.key], after.first[block.key]
            if pair[0] < pair[1]:
                found.setdefault("note" if block.note else "float", {"key": block.key, "pages": pair})
    return found
