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
- `evaluated` 只在依赖已建好的 `repeated` 轮次或整本重算中固定。T1、T2 单点修改的 `budget` 也只设在 `repeated` 轮次。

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

- 页界由整数缇计算。正文用固定行高，折行文字全为等宽汉字，不依赖字体文件。测试从 DOCX 的 XML 另行分页核对。Microsoft 365 Word 的冻结页界尚未取得。
- 表格结果用整数计算。测试读回文件，用另一种方法逐项重算。T2 总额对照 PRD 原值。
- 视频和音频直接写码流。画面带帧号、二进制帧码与闪光，音轨在同一时刻有脉冲，起点偏差不超过 128 个采样。
- ZIP、Deflate、PNG、JPEG、H.264 和 AAC 均由本目录的代码写出，不受 zlib 或编码器版本影响。

`R1/stand-in` 只供开发与 X1 使用，不计入 R1 的真实文件。
