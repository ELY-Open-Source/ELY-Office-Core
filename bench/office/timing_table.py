"""Writes docs/bench-office.md from the records of timing_run.py. All statistics come from the driver.

python -B bench/office/timing_table.py [--out FILE] [--replay RECORD ...]

A replay record of eoc-bench names the scenarios that EOC cannot complete. They were not timed and count as losses.
"""
import argparse
import json
import sys
from collections import Counter
from hashlib import sha256
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from timing_run import BUILDS, OUT, digest, scenarios  # noqa: E402

DOC = HERE.parents[1] / "docs" / "bench-office.md"
UNCERTAINTY = 1.03
SAME, NEAR, APART = "可比", "有差别", "不可比"
DRAWN = "Office 绘制自己的窗口，EOC 交付同一位置的绘制数据或像素"
UNSEEN = "Office 的重绘没有可等待的终点，未计入。EOC 计入 1920×1080 画面"
# Each operation with how far both sides do the same work, and what differs.
WORK = {
    ("doc", "new open reopen fully_available"): (NEAR, DRAWN),
    ("doc", "type local_reflow edit_reflow command_reflow replace_all page_numbers rebuild_contents paste select undo redo"): (NEAR, DRAWN),
    ("table", "new open reopen fully_available"): (NEAR, "Excel 打开时已建依赖，窗口重绘未等待。EOC 计入视口画面或首次建依赖"),
    ("table", "calculate_edit calculate_pending calculate_full calculate_rebuild"): (SAME, "首次轮次中 EOC 要建依赖，Excel 打开时已建"),
    ("table", "calculate_unchanged"): (APART, "无变化的调用不代表重算"),
    ("table", "type select paste sort filter pivot_refresh"): (NEAR, UNSEEN),
    ("show", "new open reopen"): (NEAR, UNSEEN),
    ("show", "fully_available"): (NEAR, "PowerPoint 接口不能全稿查找，只到达并读取末页。EOC 查找全稿并绘制末页"),
    ("show", "type drag"): (APART, UNSEEN),
    ("show", "export_image"): (SAME, "同一页的 1920×1080 PNG"),
    ("*", "save save_as"): (SAME, "完整文件写出后停止。EOC 另计落盘同步"),
    ("*", "export_pdf"): (NEAR, "页数相同。图片压缩和字体嵌入按各自默认设置"),
    ("*", "close"): (NEAR, "EOC 只释放会话，Office 另关闭窗口"),
}
UNSERVED = (APART, "Office 适配器没有等价的操作")
NAMES = {
    "new": "新建并输入", "open": "打开并编辑", "reopen": "重开并编辑", "fully_available": "全文可用", "type": "输入", "select": "选择",
    "paste": "粘贴", "undo": "撤销", "redo": "重做", "drag": "移动对象", "local_reflow": "局部编辑", "edit_reflow": "跨页编辑后全文重排",
    "command_reflow": "全文重排", "page_numbers": "更新目录页码", "rebuild_contents": "重建目录", "calculate_edit": "修改后重算",
    "calculate_pending": "手动重算", "calculate_full": "强制全算", "calculate_rebuild": "重建依赖后全算", "calculate_unchanged": "无变化重算",
    "sort": "排序", "filter": "筛选", "pivot_refresh": "刷新透视表", "save": "保存", "save_as": "另存", "export_pdf": "导出 PDF",
    "export_image": "导出 1080p 图片", "close": "关闭", "replace_all": "全文替换",
    "print_layout": "打印排版", "start_show": "开始放映", "turn_page": "翻页", "jump_page": "跳页", "transition_turn": "带切换翻页",
    "animate": "动画", "play_media": "播放媒体", "seek_media": "定位媒体", "array_formula": "数组公式", "split_text": "分列",
    "update_field": "更新域", "cancel_calculation": "取消计算", "batch_save": "批量保存",
}
APPS = {"doc": "Word", "table": "Excel", "show": "PowerPoint"}


def work(app, operation):
    return next((v for (a, names), v in WORK.items() if a in (app, "*") and operation in names.split()), UNSERVED)


def records():
    """The newest result of every scenario and window setting, with the driver's own quantiles and bounds."""
    found = {}
    for path in sorted(OUT.glob("*.jsonl"), key=lambda p: p.stat().st_mtime):
        rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
        head = rows[0]
        screen = head["label"].rpartition("-")[2]
        tries, failures, builds = Counter(), {}, {}
        for row in rows:
            if row.get("kind") == "attempt":
                key = row["scenario"], row["side"]
                tries[key] += 1
                if row["status"] != "ok":
                    failures.setdefault(key, Counter())[f"{row['status']} {row['detail']}".strip()] += 1
                elif row["side"] == "baseline":
                    builds[row["scenario"]] = row["path"]
        load = path.with_suffix(".load.json")
        for row in rows:
            if row.get("kind") != "scenario" or not tries[row["scenario"], "candidate"]:
                continue
            name = row["scenario"].removeprefix("kernel/")
            found[name, screen] = {
                **row, "pairs": row["original_valid"], "failed": {s: dict(failures.get((row["scenario"], s), {})) for s in ("candidate", "baseline")},
                "office": builds.get(row["scenario"], {}), "driver": head["candidate_sha256"], "file": path,
                "busy": json.loads(load.read_text(encoding="utf-8")) if load.exists() else {},
            }
    return found


def grade(row, special):
    """The rule of PRD 12.5, read as a direction because too few pairs cannot decide it."""
    if row is None:
        return "未测"
    if row["failed"]["candidate"]:
        return "落后，EOC 未完成"
    if not row["p95"]:
        return "Office 未完成" if row["failed"]["baseline"] else "证据不足"
    bounds = [row["p95"]] if special else [row["p50"], row["p95"]]
    if row["p50"]["ratio"] > 1 or row["p95"]["ratio"] >= (1 if special else 1.0000001):
        return "落后"
    if all(b["ratio"] < 1 and b["upper"] < 1 for b in bounds):
        return "领先"
    return "不劣" if not special and all(b["upper"] <= UNCERTAINTY for b in bounds) else "区间过宽"


def number(value):
    return f"{value:.3g}" if value < 100 else f"{value:,.0f}"


def pair(row, side, scale):
    q = row and row[side]
    return f"{number(q['p50'] / scale)} / {number(q['p95'] / scale)}" if q else "—"


def ratio(bound):
    return f"{number(bound['ratio'])}（≤ {number(bound['upper'])}）" if bound else "—"


def lines(found, known):
    names = list(dict.fromkeys(n for n, _ in found if not n.endswith(".memory")))
    for name in names:
        s = known[name]
        special = s["rule"] == "special"
        shown, still = (found.get((name, k)) for k in ("default", "still"))
        main = shown or still
        memory = found.get((f"{name}.memory", "default")) or found.get((f"{name}.memory", "still"))
        budget = "—"
        if s.get("budget") and main["candidate"]:
            within = main["candidate"]["p95"] <= s["budget"] * 1e6
            budget = f"{'≤' if within else '超出'} {number(s['budget'])}"
        level, _ = work(s["app"], s["operation"])
        yield {
            "name": name, "app": s["app"], "operation": s["operation"], "level": level, "main": main, "still": still if shown else None,
            "memory": memory, "budget": budget, "verdict": APART if level == APART else grade(main, special),
            "loss": 0 if level == APART else float("inf") if main["failed"]["candidate"] else main["p95"]["ratio"] if main["p95"] else 0,
        }


def refused(paths, known, timed):
    """Scenarios that a replay could not complete with EOC, unless a timed run has them."""
    found = {}
    for path in paths:
        for line in path.read_text(encoding="utf-8").splitlines():
            row = json.loads(line)
            name = row["scenario"].removeprefix("kernel/")
            if name in known and name not in timed and row["status"] not in ("ok", "same_path", "unavailable", "missing_input"):
                found[name] = f"{row['status']} {row.get('detail', '')}".strip()
    return found


def render(found, known, replays=()):
    rows = sorted(lines(found, known), key=lambda r: -r["loss"])
    offices = {f"{APPS[known[n]['app']]} {r['office']['build']}" for (n, _), r in found.items() if r["office"]}
    builds = json.loads(BUILDS.read_text(encoding="utf-8")) if BUILDS.exists() else {}
    drivers = sorted({r["driver"] for r in found.values()})
    out = [
        "# 与 Microsoft Office 的耗时和内存对照", "",
        "由 [timing_table.py](../bench/office/timing_table.py) 生成，不手工修改。方法见 [性能测试负载](bench.md#与-microsoft-office-对照)。", "",
        "开发运行，不是 [PRD §12](../PRD.md#L517-L761) 的正式验收。每项少于 100 对，EOC 是内核加驱动，Office 是桌面应用。"
        "结果只说明本机、所列版本和所列文件。", "",
        f"- 对照：{'、'.join(sorted(offices))}，x64，{sorted({r['office'].get('threads') for r in found.values() if r['office'].get('threads')})} 个计算线程。",
        f"- EOC 驱动：{'、'.join(f'提交 {builds.get(d, '未登记')}（SHA-256 {d[:16]}）' for d in drivers)}。", "",
        "时间单位毫秒，内存单位 MiB，均为 P50 / P95。比值是 EOC 除以 Office 的 P95，括号内是单侧 95% 上界。小于 1 表示 EOC 较快。"
        "静止列在关闭 Office 屏幕更新后另测。Office 各轮共用一次启动，内存含前面各轮的残留，EOC 每轮用新进程。按差距从大到小排列。", "",
        "| 操作 | 场景 | 对数 | EOC | Office | 比值 | 静止时比值 | 内存 EOC | 内存 Office | 内存比值 | 可比性 | §12.4 预算 | §12.5 方向 |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for r in rows:
        main, memory = r["main"], r["memory"]
        out.append("| " + " | ".join([
            NAMES[r["operation"]], f"`{r['name']}`", str(main["pairs"]), pair(main, "candidate", 1e6), pair(main, "baseline", 1e6), ratio(main["p95"]),
            ratio(r["still"]["p95"]) if r["still"] else "—", pair(memory, "candidate", 1 << 20), pair(memory, "baseline", 1 << 20),
            ratio(memory["p95"]) if memory else "—", r["level"], r["budget"], r["verdict"]]) + " |")
    lost = refused(replays, known, {n for n, _ in found})
    if lost:
        out += ["", "## EOC 尚不能完成", "", "以下场景在 EOC 单独重放时未完成，因此未计时，均按落后计。", "",
                "| 操作 | 场景 | 原因 |", "| --- | --- | --- |"]
        for name, reason in sorted(lost.items()):
            text = reason[:120].replace("|", "\\|")
            out.append(f"| {NAMES[known[name]['operation']]} | `{name}` | {text} |")
    out += ["", "## 差别", "", "| 应用 | 操作 | 可比性 | 说明 |", "| --- | --- | --- | --- |"]
    for (app, names), (level, note) in WORK.items():
        used = [NAMES[n] for n in names.split() if any(r["operation"] == n and app in (r["app"], "*") for r in rows)]
        if used:
            out.append(f"| {APPS.get(app, '全部')} | {'、'.join(used)} | {level} | {note} |")
    unserved = {NAMES[r["operation"]]: None for r in rows if work(r["app"], r["operation"]) is UNSERVED}
    if unserved:
        out.append(f"| 全部 | {'、'.join(unserved)} | {UNSERVED[0]} | {UNSERVED[1]} |")
    failed = [(n, k, side, reasons) for (n, k), r in found.items() for side, reasons in r["failed"].items() if reasons]
    if failed:
        out += ["", "## 失败轮次", "", "| 场景 | 屏幕 | 一方 | 原因 |", "| --- | --- | --- | --- |"]
        for name, kind, side, reasons in failed:
            text = "、".join(f"{k} × {v}" for k, v in reasons.items()).replace("|", "\\|")
            out.append(f"| `{name}` | {kind} | {'EOC' if side == 'candidate' else 'Office'} | {text} |")
    calls = OUT / "overhead.json"
    if calls.exists():
        out += ["", "## 单次调用开销", "", "空闲应用中一次调用的微秒数，P50 / P95。每个 Office 结果都包含若干次这样的调用。", "",
                "| 应用 | 读属性 | 读内容 | 写内容 |", "| --- | --- | --- | --- |"]
        for row in json.loads(calls.read_text(encoding="utf-8")):
            cells = [f"{row[k]['p50'] / 1e3:.0f} / {row[k]['p95'] / 1e3:.0f}" for k in ("property", "content", "write")]
            out.append(f"| {row['app']} | {' | '.join(cells)} |")
    files = sorted({r["file"] for r in found.values()})
    out += ["", "## 原始记录", "", "记录在不提交的 `bench/out/office`。运行前后的全机处理器占用说明其他程序的干扰。", "",
            "| 记录 | SHA-256 | 占用前 / 后 |", "| --- | --- | --- |"]
    for path in files:
        busy = next(r["busy"] for r in found.values() if r["file"] == path)
        out.append(f"| {path.name} | {digest(path)[:16]} | {busy.get('busy_before', 0):.0%} / {busy.get('busy_after', 0):.0%} |")
    return "\n".join(out) + "\n", rows


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", type=Path, default=DOC)
    parser.add_argument("--replay", type=Path, nargs="*", default=[])
    args = parser.parse_args()
    found = records()
    if not found:
        sys.exit("no records in bench/out/office")
    text, _ = render(found, scenarios(), args.replay)
    args.out.write_text(text, encoding="utf-8", newline="\n")
    print(sha256(text.encode()).hexdigest(), args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
