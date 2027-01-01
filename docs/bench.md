# 性能测试负载

[PRD §12.3](../PRD.md#L589-L678) 的合成负载由 [make.py](../bench/make.py) 生成到 `bench/out`。该目录不提交。文件清单、种子、指纹和场景固定在 [manifest.json](../bench/manifest.json)。

```sh
python -B bench/make.py                 # 全部 660 份，约 7.1 GiB，S2 外链素材另占空间
python -B bench/make.py D1 T2/01.xlsx   # 按路径前缀生成
python -B bench/make.py --freeze        # 全部重新生成并改写清单，bench/out 须先清空
python -B -m unittest discover -s tests -p "test_bench*.py"
```

需要 Python 3.11 以上。生成只用标准库，不调用 EOC。测试另需 FFmpeg 与 FFprobe。已有且指纹相符的文件会跳过，不符的文件不会被覆盖。生成结果与清单不同时退出 1。

## 清单

| 字段 | 内容 |
| --- | --- |
| `seed` | 抽样、执行顺序和 X1 顺序的种子 |
| `endpoints` | 17 类操作端点的起止条件 |
| `quality` | 放映质量上限 |
| `missing` | 尚缺的输入或环境，均未验证 |
| `files` | 每份文件的路径、负载、分组、格式、种子、字节数、SHA-256、主要数量，外链素材见 `assets` |
| `sets` | X1 的 7 组文件。`files` 为打开顺序，`front` 为前台轮换，`batch` 为批量提交顺序，另有 `trace` 与时限 |
| `scenarios` | 内核与桌面场景 |

路径相对 `bench/`。每份文件旁有 `<路径>.json`，内含 `facts` 与 `traces`，指纹为 `expected_sha256`。

### 共用场景字段

`id`、`layer`、`app`、`format`、`load`、`endpoint`、`state`、`metric`、`rule`、`against`、`timeout_ms`、`tolerance`。`tolerance` 是数值允许的绝对偏差。`budget` 是 P95 上限，时间用毫秒，内存用字节。`rule` 为 `special` 时按 §12.5 的专项规则单独判定。混合多个 ODF 版本的分组只写格式名，各文件的版本见 `files`。

### 内核场景

由 `eoc-bench` 读取，编号均从零开始。

- `operation`、`pass`、`events`、`interval_ms`、`settle_ms`、`first_screen`、`vary` 与驱动的同名字段一致。
- `inputs[]` 含 `name`、`family`、`path`、`sha256`，以及只属于该文件的 `target` 和 `expect`。两者的键覆盖场景的同名键。各文件的行序由种子决定，编辑位置因此不同。
- 驱动须支持 `inputs[].target`。只读场景级 `target` 会得到空目标。
- 单元格写作 `[表名, 行, 列]`，编辑为 `[表名, 行, 列, 值]`，区域为 `[表名, 行, 列, 行数, 列数]`。
- 正文对象按出现顺序编号。段落与表格各占一个编号，图片另占一个，排在所属段落之后。文字偏移用 UTF-8 字节。
- 放映的 `layers` 只计有动画的对象。
- `export_image` 用 `target.page` 选页，放映用 `target.slide`。
- `vary` 与 `settings` 可用 `parallelism`、`block_size`、`layout_cache` 和 `simd`。`block_size` 是一个线程一次取走的公式数，整列填充按 64 行一段取整，空值按公式数与线程数自动选定。`simd` 取 `portable`、`sse2`、`avx2`、`avx512`、`neon` 或 `assembly`，空值为自动选路。
- 汇编算子用 `scan_text`，任务用 `split_text`。两者的 `target` 均含 `range` 与 `delimiter`，前者另有 `bytes`，后者另有 `to`、`cell` 与 `read`。有 `text` 时，计时前先把它写入 `range` 的每一行。算子场景用 `target.accelerates` 指向任务场景的 `id`。
- `evaluated` 只在依赖已建好的 `repeated` 轮次或整本重算中固定。T1、T2 单点修改的 `budget` 也只设在 `repeated` 轮次。

§12.7 的同包单变量场景由 `gen/plan.py` 的 `SINGLE` 列出，编号在原场景后加后缀。

| 后缀 | 对照 |
| --- | --- |
| `threads`、`two_threads` | 默认并发、2 线程分别对 1 线程 |
| `small_blocks`、`large_blocks` | 自动块大小分别对 64 与 65536 |
| `vectors` | 自动选路对 `portable` |
| `assembly` | 汇编对自动选路 |
| `reuse` | 复用已有版面对每次重排 |

T3 串行链每次只有一个公式就绪，线程数不改变路径，因此以 `parallelism_1` 和 `parallelism_2` 单列结果，不作对照。

用下列命令把每个场景各跑一遍，只核对结果，不记录耗时。末尾可加场景编号前缀。每个场景默认只用第一份存在的输入，`--files N` 改为前 N 份。缺少的输入与驱动无法执行的场景逐条列出原因。

```sh
eoc-bench replay bench/manifest.json <新记录.jsonl> [--files N] [前缀 ...]
```

### 桌面场景

`trace` 指向 `<路径>.json` 中的同名轨迹，`groups` 列出适用分组。首开场景另有 `files`、`rounds_per_file` 与 `reset_each_round`。X1 用 `set` 指向 `sets`，`parts` 列出要分别计时的阶段。`devices` 列出须分别测试的设备配置。

## 轨迹

每步为 `{"do": 动作, 参数…, "expect": 预期}`。块、页和幻灯片从 1 开始，单元格用 A1 引用。文字位置 `{"block", "from", "to"}` 按字符计。`"before": true` 表示在该块之前插入。`starts` 是各页第一行的 `[块, 字符偏移]`，表格的偏移为行号，新插入的块编号为 0，`"original"` 表示与 `facts.starts` 相同。

| 类别 | 动作 |
| --- | --- |
| 文件 | `start_app` `create` `open` `close` `save` `save_as` `export` `preview` `print` |
| 查看 | `read` `read_chart` `read_memory` `read_cpu` `find` `goto` `scroll` `zoom` `wait` |
| 文字 | `type` `replace` `replace_all` `paste` `delete` `insert_paragraph` `insert_heading` `comment` `track` `set_font` `set_header` `undo` `redo` |
| 分页与域 | `clear_layout` `paginate` `update_contents` `update_fields` |
| 表格 | `set_cell` `clear` `fill` `insert_rows` `sort` `filter` `clear_filter` `set_name` `set_calculation` `set_iteration` `calculate` |
| 透视 | `create_pivot` `set_pivot_source` `refresh_pivot` |
| 演示编辑 | `move_objects` `set_chart_value` `set_theme` `set_master_style` |
| 放映 | `show` `show_start` `show_end` `advance` `back` `jump` `click_object` `device` |
| 媒体 | `media_play` `media_pause` `media_resume` `media_seek` `media_wait_end` `play_films` |
| 最大负载 | `scroll_ladder` `motion_ladder` |
| X1 | `open_all` `switch_and_edit` `save_all` `export_all` `close_all` |

- `changed` 只列允许改变的部件与位置。`order_sha256` 等指纹取各值以换行连接后的 UTF-8 文本。
- `work` 为逻辑公式数，分 `invalidated`、`evaluated`、`changed`。
- `show` 的 `samples` 用整数毫秒，进度以千分之一计。

## 预期值的来源

- 页界由整数缇计算。正文用固定行高，折行文字全为等宽汉字，不依赖字体文件。测试从 DOCX 的 XML 另行分页核对。Microsoft 365 Word 对 D1 前三份和六份 99 至 100 页边界样本的页界冻结在 [word_pages.json](../bench/office/word_pages.json)，其余文件尚未取得。
- 表格结果用整数计算。测试读回文件，用另一种方法逐项重算。T2 总额对照 PRD 原值。
- 视频和音频直接写码流。画面带帧号、二进制帧码与闪光，音轨在同一时刻有脉冲，起点偏差不超过 128 个采样。
- ZIP、Deflate、PNG、JPEG、H.264 和 AAC 均由本目录的代码写出，不受 zlib 或编码器版本影响。

`R1/stand-in` 只供开发与 X1 使用，不计入 R1 的真实文件。

## 与 Microsoft Office 对照

[bench/office](../bench/office/) 把本机 Word、Excel 和 PowerPoint 接成 `eoc-bench` 的对照程序。清单、输入、配对、统计和判定都用同一驱动。结果由 `timing_table.py` 写入 `docs/bench-office.md`。

```sh
python -B bench/office/timing_run.py prepare <eoc-bench.exe> <commit>
python -B bench/office/timing_run.py overhead --lock <office.py>
python -B bench/office/timing_run.py run --lock <office.py> --files 10 a1 T1/open.hot T1/sort
python -B bench/office/timing_table.py --replay <replay.jsonl>
```

`--replay` 读取 `eoc-bench replay` 的记录。EOC 不能完成的场景不计时，在表中按落后列出。

`--lock` 指向本机的 Office 互斥脚本。场景编号省去 `kernel/`。一次运行至多占用 15 分钟。计划中的 `trial` 缩小场景、文件和轮数。带 `trial` 的计划不能冻结，结果只描述实测值，不产生结论。

- **会话。** 每次运行中每个应用只启动一次，各轮共用。Office 因此保留前面各轮的缓存，EOC 每轮用新进程。每轮都启动 Office 的场景须加 `--cold`。
- **计时。** 在适配器内用 QueryPerformanceCounter 计同步调用的起止，含跨进程调用和 Office 拒绝调用时的重试。冷启从创建 COM 对象开始，含一次实例核对，不含 PowerShell 启动。EOC 计到驱动收到完整结果。
- **就绪。** 非冷启的操作在打开文档后静置 500 ms 再开始，避免计入 Office 的后台收尾。
- **校验。** 停表后逐项核对清单中的预期值，不符即为失败轮次。Excel 不报告求值公式数。PowerPoint 不报告画面尺寸。两项对 Office 不核对。
- **计算。** 命令重算用手动模式，其余用自动模式。每轮读回模式、线程数和迭代设置并写入记录。
- **屏幕。** `--screen default` 显示窗口。`--screen still` 关闭 `ScreenUpdating`，PowerPoint 改为无窗口打开。
- **内存。** Office 计其进程及子进程，不含适配器，含前面各轮的残留。EOC 计驱动和引擎进程。
- **用户窗口。** 适配器只接管本次启动且命令行带自动化标记的实例，只关闭自己打开的文档。实例中另有文档时不退出。已有实例时拒绝运行。
- **退出。** 适配器只请求退出，最多等两分钟，不强制结束进程。强制结束或反复启停会改变 Office 为用户保留的恢复内容。

## 与 Word 对照页界

仅在装有 Word 的 Windows 上取得参考。`word_read.ps1` 只读打开清单中的文件，约 240 秒后自行关闭 Word，有剩余时退出 10。每 25 页保存一次，重复同一命令即可继续。`-Lines` 另记每行起点，`-Boxes` 另记每行位置，千页文件都不加。`word_sessions.py` 分次运行到读完，每次单独占用 Office 锁。

```sh
python -B bench/office/word_sessions.py <锁脚本> files.txt word -NoText -Lines
cargo run --release -p eoc-worker --example eoc-word -- layout eoc bench/out/D1/01.docx
python -B bench/office/word_compare.py word eoc
```

`schema_check.ps1` 用 ECMA-376 第 4 部分的 XSD 检查文件夹内 DOCX 的主要部件。[schema_inputs.tsv](../bench/office/schema_inputs.tsv) 列出故意写错的测试输入，其余结果按写出缺陷处理。

[tests/word](../tests/word) 每个文件是一种普通文档的版式用例，写明规范条款、设置、正文和每行位置，由 `cargo test -p eoc --test word_reference` 核对。`word_cases.py build` 把用例写成内嵌字体的 DOCX，`word_cases.py freeze` 把 Word 的回答连同构建号存回用例文件。单元格内的横向位置只有 Word 的 PDF 能给出，读取时另加 `-Pdf`。[tests/word/unread](../tests/word/unread) 是模型还放不下的内容：Word 会印出，EOC 的输出必须拒绝并列出位置。[tests/word/aligned](../tests/word/aligned) 比对 Word PDF 中的横向位置，容差取自 `specs/layout-thresholds.toml`。[tests/word/numbers](../tests/word/numbers) 是 Word 对每种编号格式写出的文字，由 `word_numbers.py build`、`word_numbers.ps1` 和 `word_numbers.py freeze` 取得，由 `cargo test -p eoc-model numbers` 核对。

```sh
python -B bench/office/word_cases.py build cases
python -B bench/office/word_sessions.py <锁脚本> cases/list.txt answers -NoText -Points
python -B bench/office/word_cases.py freeze answers
```
