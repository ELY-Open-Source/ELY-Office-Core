# EOC 与 ELY Office 验收记录

EOC 1.0 内核发布与 ELY Office 默认切换独立验收并分别记录。内核单独发布不代表宿主完成替换，也不能推断已超过 Microsoft Office。

## EOC 1.0 内核发布验收

须通过 G02 内核性能、G03 内核兼容性、G04、G05、§3，覆盖 Windows x86_64、macOS arm64、Linux x86_64、Linux arm64 的库、工作进程、SDK、CLI、测试宿主及独立报告，Linux arm64 按三类编辑独立验收。

[core.json](../acceptance/core.json) · [PRD §1.1](../PRD.md#L28-L35) · [§15.3](../PRD.md#L972-L977)

## ELY Office 默认切换验收

ElyDoc、ElyTable、ElyShow 须通过 G01、G02 桌面性能、G03 桌面兼容性、G04、§14 宿主验收，覆盖 Windows x86_64、macOS arm64、Linux x86_64、Linux arm64。须复用已验收的同一 EOC 二进制，记录宿主提交、发行包、平台和全部对照版本，缺测为未验证。

基线 b5ba82aa 与 v0.1.23 发行资产确认 Linux arm64 已发 AppImage、deb、rpm、Arch 桌面包，触发 §1.3 同步纳入四目标，独立内核包不可充当桌面发行包。

[PRD §1.3](../PRD.md#L51) · [b5ba82aa](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/docs/releases/0.1.23.md#L11) · [v0.1.23](https://github.com/ELY-Open-Source/ElyOffice/releases/tag/v0.1.23)

[desktop.json](../acceptance/desktop.json) · [PRD §12.1](../PRD.md#L521-L536) · [§15.4](../PRD.md#L979-L984)

宿主或其他应用故障影响 §14 联测、安装升级或用户数据时，阻止默认切换。若故障归因于 EOC，须先通过对应内核回归测试方可恢复切换验收。

[faults.json](../acceptance/faults.json) · [PRD §14](../PRD.md#L873-L934)

## 产品边界与替换范围

EOC 无窗口且不依赖 GPUI，不创建菜单、对话框、文件选择器或系统窗口。内核负责内容、行为、几何、命中测试、放映时序、媒体控制与可访问语义。宿主负责界面、系统剪贴板、文件与设备授权、打印队列、媒体解码、音视频设备及无障碍平台桥接。

替换覆盖 ELY Office 全部 LOK 路径及跨应用 Office 预览、转换与缩略图。静态核对入口含三款应用文件加载、图块绘制和远程导出，ElyShow 动画预览、幻灯片与母版缩略图，ElyDoc 邮件合并读工作簿，ElyShow 取 ElyTable 计分板数据。

[Lok::load](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-office/src/lok.rs#L37-L55) · [paint_tile](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-lok/src/view/lane.rs#L106-L110) · [ElyDoc](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-doc/src/remote.rs#L269-L297) · [ElyTable](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-table/src/remote.rs#L136-L158) · [ElyShow](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-show/src/remote.rs#L298-L317)

[slide_layers](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-show/src/preview.rs#L108-L170) · [paint_part](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-show/src/slides.rs#L105-L136) · [read_sheet](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-doc/src/merge/run.rs#L46-L68) · [score.read](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-show/src/slideshow/scoreboard.rs#L218-L221) · [ElyTable](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-table/src/score.rs#L174-L193)

ElyMail、ElyMark 转交附件打开仅属路由。已有 PDF 的 Windows 打印预览由宿主绘制，上游生成打印 PDF 的 Office 路径仍在替换范围内。静态核对仅界定入口，不代表运行验收通过。

[ElyMail](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-mail/src/files.rs#L169-L210) · [ElyMark](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-mark/src/attach.rs#L23-L42) · [open_file](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-platform/src/apps.rs#L142-L160) · [Windows](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-platform/src/print/win/preview.rs#L21-L38)

ElyPDF 独立 PDF 编辑内核、邮件传输、Git、Markdown 编辑器、云服务、数据库应用与宏运行环境不属于本产品范围。对外不承诺兼容任意第三方 UNO 插件或原版 LOK 二进制接口。

## 构建与实测环境约束

工作环境统一使用 huacnlee/cargo。Windows 所有编译产物及中间文件须置于 Z:\Documents\Github\Rust 下。macOS 与 Linux 系统盘至少保留 100 GB 可用空间，清理时仅删除本项目旧产物。

须严格区分原生实机、虚拟机与跨目标编译。跨目标编译结果不得作为原生实机通过证据，缺少实测一律标未验证。四个目标须独立构建，性能对照环境与来源相似度审查须物理或环境隔离。

按 §12.1，各平台桌面均须测 A/B、A/C1、A/C2。Windows x86_64 与 macOS arm64 必测 A/M365、A/M24。Linux 不得以网页、虚拟机或转译结果代表本机 Microsoft Office。

[huacnlee/cargo](https://huacnlee.github.io/cargo/) · [PRD §12.1](../PRD.md#L521-L536) · [§15.1](../PRD.md#L938-L947)

## §14 流程的内核证据

下表登记 [PRD §14.1](../PRD.md#L875-L924) 各流程在内核一侧的用例。文件名带流程编号的用例按该行步骤编写，其余为检查同一条件的既有用例。路径省略 `crates/`。这些是开发期测试，不代替正式验收。桌面部分均未验证。

| 流程 | 内核证据 | 未覆盖 |
| --- | --- | --- |
| A01 | `eoc/tests/a01_first_use.rs`：18 种版本新建、编辑、输出 PDF、经存储层保存、重开、再改 | 干净系统上的发行包，宿主应用，安装目录读取轨迹 |
| A02 | `eoc/tests/a02_ime.rs` | 真实输入法与窗口 |
| A03 | `eoc/tests/a03_contract.rs`。非目标部件逐字节相同 | 用 Word 重开 |
| A04 | `eoc-table/tests/a04_dependencies.rs`，含先于数组计算的溢出引用。受阻、单格与出错结果经 `X#` 读取的取值取自 Excel 16.0.20625。`eoc/tests/inputs/xlsx_arrays.rs`：引用受阻数组的普通公式可以保存 | 整份工作簿与参考应用逐格对照。`@X#` 读取受阻数组的结果未在 Excel 中实测 |
| A05 | `eoc/tests/a05_two_screens.rs` | 真实双屏、拔线与音画设备 |
| A06 | `eoc-worker/tests/custody.rs` 中 `a06_*`：保存途中替换源文件并继续编辑 | 由 o11 编写和运行，本任务未重跑 |
| A07 | `eoc-worker/tests/custody.rs` 中 `a07_*`：在保存、恢复和任意时刻结束工作进程或宿主，损坏的恢复点，不可写目录 | 同上。磁盘写满与断电未列入本表核对 |
| A08 | `eoc/tests/simd.rs`：可用指令路径与逐项结果一致 | 最低指令集机器与同一发行包，GPU，共享表面 |
| A09 | `eoc-worker/tests/a09_rounds.rs`：默认 6 轮，`EOC_A09_ROUNDS=100` 在 Linux arm64 上通过一次，每轮后不静置，内存中位数增长不超过 5%，已关闭的文档句柄被拒绝，交替编辑 200 次后历史不串文档 | 每轮静置 30 秒与 8 小时编辑未运行。工作进程拒绝外部读取完整内存，Linux 上只计匿名、共享内存与交换。活动文档对象数无法从外部读取 |
| A10 | 桌面项 | 全部 |
| A11 | `eoc-cli/tests/cli/entries.rs`、`eoc-ffi/tests/clients.rs`、`tests/run_cli.py` 共用 `tests/fixtures/entries` 清单 | 本分支未重跑三入口对照 |
| A12 | `eoc/tests/inputs/a12_every_condition.rs`：加密信函同时含缺失字体、指向本机监听端口的链接和未知部件。加宏后只读，含未知部件时拒绝生成去宏副本。`external.rs`、`signature.rs`，`eoc/tests/show_paths.rs`（未知效果定位） | 只监听了该链接的地址，没有系统调用轨迹。普通打开时未知部件不产生诊断 |
| A13 | `eoc-worker/tests/protocol.rs`、`eoc-table/tests/a29_arrays.rs`（同修订重算）、`eoc/tests/input/typing.rs`（跨视图撤销）、`eoc-ffi/tests/clients.rs`（关闭后回调） | 宿主窗口的迟到回调 |
| A14 | `eoc-worker/tests/custody.rs` 中 `a14_*` 与 `a07_*`：响应丢失后按记录判定，旧保存不得晚于新保存 | 同 A06 |
| A15 | `eoc-table/tests/a15_recalculation.rs` | 真实脚本进程 |
| A16 | `eoc/tests/inputs/a16_clean_range.rs`：三类文件各含两层嵌套宏文档，去宏后再导出单页、单区域、单张幻灯片，不经 EOC 读取器逐部件检索。`document_range.rs`、`sheet_range.rs`、`slide_range.rs`、`package_range.rs`、`static_range.rs` | 第三方工具复查输出部件 |
| A17 | 桌面项 | 全部 |
| A18 | `eoc-ffi/tests/clients.rs`、`layout.rs`，`eoc-worker/tests/protocol.rs` 旧协议拒绝 | 尚无已发行的旧版，旧客户端由旧头文件模拟。旧恢复件迁移未测 |
| A19 | `eoc/tests/accessibility.rs`、`slide_access.rs`、`pointer.rs`，回放 `sdk.accessibility` | 系统读屏、高对比度与焦点跨窗 |
| A20 | 桌面项 | 全部 |
| A21 | `eoc/tests/robust`：外部输入入口清单、分格式语料与变异。`eoc/tests/memory.rs` 与 `eoc-io` 的截断、超限、取消用例 | 本任务未运行长时模糊测试、Miri、AddressSanitizer 或 ThreadSanitizer |
| A22 | `eoc-worker/tests/custody.rs` 中 `a22_*`：一个工作进程持有 100 份混合状态文档时被结束 | 同 A06 |
| A23 | `eoc/tests/a23_five_rounds.rs`：18 种版本五轮编辑往返，含 BMP、双页 TIFF、文字批注、单元格备注和幻灯片批注。`eoc-table/tests/cell_comments.rs`（线程批注只读） | 参考应用重开。幻灯片批注只能写入 ODP 1.4，文字批注回复只能写入 DOCX 与 ODT 1.4 Extended，其余版本拒绝保存 |
| A24 | `eoc-doc/tests/spelling_regional.rs`、`spelling_document.rs`，来源见 `specs/spelling.toml` | `tests/check_spelling_offline.py` 本次未运行 |
| A25 | `eoc/tests/a25_official_letter.rs`：兼容模式 11、12、14、15，改字号、网格、编号、间距，移除再恢复字体，保存重开后行页一致。`eoc-doc/tests/paginate/metrics.rs`（缩放与换屏不改变分页） | 没有按 §13.3 对照 Word 的行尾与页界 |
| A26 | `eoc/tests/a26_notes_and_tables.rs`：连续分节两侧脚注、移动浮动图片、跨页合并表格、900 行的超高行，增量与全量逐页相同，撤销和重开后不变 | 超高行只有 60 秒的宽松上限。参考应用分页未对照 |
| A27 | `eoc/tests/a27_hundred_pages.rs`：增量、全量、预览、打印与 PDF 页数一致 | 参考应用分页 |
| A28 | `eoc/tests/a28_pricing.rs`：1,000 行，四种缓存副本，用 XML 解析器独立核对写盘值 | `EOC_T2_ROWS=1000000` 全量未运行，未在 Excel 重开 |
| A29 | `eoc-table/tests/a29_arrays.rs`：300 行 | T3 全量 |
| A30 | `eoc/tests/a30_two_books.rs` | 宿主窗口 |
| A31 | `eoc/tests/a31_two_masters.rs`：两套母版、同类正文占位符次序相反，换主题、换版式、重置，五轮增删一字并重开，字号和缩放不累积。放映取样、讲义、备注与 PDF 页数 | 参考应用重开 |
| A32 | `eoc/tests/a32_nested_groups.rs`：PPTX 与 ODP 四个方向，四角偏差不超过 0.25 pt | 参考应用重开 |
| A33 | `eoc/tests/a33_timing.rs`、`slide_effects.rs` | S1 实录轨迹 |
| A34 | `eoc-show/tests/a34_branches.rs` | 真实指针与解码器 |
| A35 | `eoc/tests/a35_running_show.rs`、`eoc-show/tests/morph_session.rs`、`navigation.rs` | 观众端画面实测 |
| A36 | `eoc/tests/a36_media.rs` | 真实解码与音频输出 |
| A37 | 桌面项 | 全部 |
| A38 | `eoc/tests/a38_timer_and_scores.rs`：PPTX 与 ODP 六个版本，移页、删页、撤销、保存期间改时长、重开、导出范围。`inputs/slide_tail.rs`（第三方尾部注释）、`show_session.rs`（比分显示） | 记分工作簿的授权由宿主完成。范围导出一律去掉倒计时与计分板，并在计划中列出 |
| A39 | `eoc/tests/recovery/a39_contention.rs`：并发额度 1、2 和默认值下，连续输入、循环强制全算与时间轴取样同时进行，途中额度降为 1，保存与恢复点照常完成。`eoc-model/tests/tasks.rs`、`eoc-table/tests/scheduled.rs`、`eoc/tests/operations/schedule.rs` | 默认 3,000 行、60 次输入，`EOC_A39_ROWS` 与 `EOC_A39_INPUTS` 可放大。D2、T2、T3、S2 原始规模和第 12.7 节时限未测 |
| A40 | `eoc/tests/a40_under_pressure.rs`：重算、编辑与旧修订导出同时进行，超额预留按配额名拒绝，额满时仍可保存，释放后归零。`eoc/tests/memory.rs`、`operations/memory.rs` | 工作簿为 2,000 行，`EOC_A40_ROWS` 可放大。临时盘限额与系统可用内存下降未测 |
| A41 | `eoc-worker/tests/a41_slow_receiver.rs`（26 轮）、`protocol.rs` | 真实显示设备的完成通知 |
| A42 | `eoc/tests/tiles.rs`、`eoc-render/tests/graphics.rs`、`eoc-render/tests/gpu.rs`（两种像素格式与 CPU 一致，设备失效后退回 CPU 图块） | GPU 用例需要真实适配器，本任务未运行。带行填充的接收缓冲和跨图块滤镜未单独确认 |
| A43 | `eoc/tests/a43_changing_source.rs`：分批读取期间截断、改写、替换来源，拒绝覆盖，并行提交一份副本并取消另一份，关闭后校验输出 | 网络盘未测 |
| A44 | `eoc-ffi/tests/clients.rs`、`eoc-worker/tests/protocol.rs` | 回调内请求关闭的顺序只由该 C++ 用例覆盖 |

## 验收记录检查命令

各项记录须按平台和应用登记实际构建、对照版本与可复查报告路径。缺少实测证据时一律标记未验证，不得用空记录、占位路径或自报通过代替实测结果。

```sh
python -B scripts/check_acceptance.py core
python -B scripts/check_acceptance.py desktop
```

两条检查命令独立返回退出码。0 表示对应验收记录检查通过，1 表示未验证或未通过，2 表示命令参数或记录格式错误。脚本仅核验记录，不执行产品测试也不触发发布。

[check_acceptance.py](../scripts/check_acceptance.py) · [test_acceptance.py](../tests/test_acceptance.py)
