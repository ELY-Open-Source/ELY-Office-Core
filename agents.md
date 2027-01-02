# ELY Office Core

按 [TASKS.md](TASKS.md) 首个未完成项执行。只改本项目。ElyOffice 仅作只读参考。产品边界与验收范围见 [PRD §1.3](PRD.md#L45-L52) 和[验收记录](docs/acceptance.md)。

- EOC 是离线 Rust 内核。无窗口，不依赖 GPUI。用公开规范、宿主行为和自制样本核对。开发、构建与发行不引入 LibreOffice 源码、定制补丁或运行依赖。
- 先与 Microsoft Office 完全一致，再做性能优化。以 Office 实测答案为准，不放宽阈值。Excel 的全部函数、图表和可交互对象优先，见 TASKS 07.12–07.16。
- 内核与桌面分开验收。宿主 v0.1.23 已增加 Linux arm64 桌面包。两套记录均覆盖 Windows x86_64、macOS arm64、Linux x86_64 与 arm64。不支持 macOS x86_64。Linux arm64 单独核对三类编辑的测试宿主与真实桌面发行包。
- 记录原生、跨编译、虚拟机与缺测。测试通过不能代替正式验收。正式对照与来源审查只在隔离环境运行。Windows 开发机 的 Microsoft 365 只用于开发演练，经用户允许，只打开本项目生成的文件。

## Rust 工作区

- 采用 Rust 2024、resolver 3。最低 Rust 1.100.0。发行工具链按 `rust-toolchain.toml` 固定 1.100.1。提交 `Cargo.lock`。新包沿用工作区版本和 MIT 许可。
- 按 PRD §2 在 `crates/` 下随实际功能建包。共享表格、图表、数学公式、绘图、样式和对象关系只在 `eoc-model` 定义。其他包导入 `eoc_model`。模型不依赖其他 EOC 包。内核不依赖宿主或 GPUI。
- `eoc-model` 用 `perennial` 0.1.0 共享快照的树和向量。随二进制保留 [MIT 许可与来源声明](licenses/perennial-0.1.0/)。在文档锁外准备变更，按预期版本提交。读取已发布快照中的版本和变更集。
- `eoc-text` 和 `eoc-model` 用 `unicode-segmentation` 1.14.0 的 Unicode 18 扩展字素边界。随产物保留 [MIT 许可及来源声明](licenses/unicode-segmentation-1.14.0/)。公开位置用 `Position::Utf8`、`Position::Utf16` 或 `Position::Grapheme`。按快照保存文本锚点。多区替换按原文顺序传入完整字素的范围。
- 文档加载字体用 `Session::document_fonts`，每份文档独立持有 `Fonts`。再按需调用 `discover_system` 或 `discover`，逐条处理 `Discovery::failures`。用 `alias` 设替代家族，不能修改模型声明。卸载字体用 `remove`。切换资源后调用 `Session::resources_changed`。
- 用 `Session::typeset` 绑定快照、视图帧、文本目标和字体集合。字号、行高、制表位和可用宽度用 EMU。输入格式范围和断词点用 UTF-8 字节。返回逻辑范围和视觉顺序。用同一结果做命中、选区、光标、候选窗和语义边界。
- 字体解析用 `ttf-parser` 0.25.1，塑形用 `rustybuzz` 0.20.1，Excel 打印页字宽的旧式 TrueType 提示用 `skrifa` 0.50.0。脚本、双向、纵排方向、断行依次用 `unicode-script`、`unicode-bidi`、`unicode-vo`、`unicode-linebreak`。随产物保留[许可与来源声明](licenses/)。八组 OFL 字体子集只用于测试。[生成程序](tests/make_font_samples.py)按锁定修订和 Git 对象校验输入，测试不访问网络。
- 会话接收视图和预期版本。视图保存独立选区和组词状态。候选定位与指针选择共用当前帧和行停靠点。失焦或重新选择时取消组合，提交和取消核对当次组合编号。保存只读已提交的快照。多目标移动、粘贴和格式刷各用一次事务。
- 按键写入用 `Session::type_text`。同视图同目标连续插入各自发布修订，共用一个撤销步骤。多光标或替换选区单独记一步。粘贴用 `paste_text`，组合提交用 `commit_composition`。用 `Document::can_undo` 和 `can_redo` 查询当前版本。保存成功只把实际写出的快照交给 `mark_saved`。
- 混合文本和样式批次用 `Document::edit_batch`。传一个预期版本和完整 `BatchEdit` 列表。所有范围以原快照的 UTF-8 字节计。按目标排序后允许相接，拒绝重复起点和重叠。每个目标至多一次样式赋值。读写权限、对象和位置都在发布前核对。
- 查找用 `Search::new` 和 `Session::find_text`。替换用 `Session::replace_all`。传同一版本、范围和取消检查。正则用 `regex` 1.13.2，随产物保留[匹配器及依赖许可](licenses/)。选区决定正则锚点，完整文本决定全词边界。替换使用原快照坐标。来源文字片段与直接格式都要随字素移动。
- 文字直接格式用 `set_text_format`，段落用 `set_paragraph_format`。核对 DOCX 与 ODT 的 XML、重开结果和未选文字。图片用 `Shape::Picture`，`PictureData` 保存源字节与像素尺寸，`Crop` 单独保存四边裁剪比例。用同一对象 ID 替换或裁剪。
- 文本框有两种：幻灯片的动画、版式和自动缩放按一段文字里的位置计算，用 `Shape::TextBox`；文字文档的框里有段落、表格和图片，用 `Shape::StoryBox` 和 `StoryId::Box`。
- 用 `Session::semantics` 读取当前视图的读序、焦点、边界和动作。传本帧的显示列表和布局矩形。按 `SemanticId` 关联父子节点，区分缓存与当前计算结果。用 `focus_target` 聚焦，选择和替换走原有视图接口。
- Rust SDK `eoc` 管理会话、视图和资源版本。选区、焦点和输入法留在视图。宿主文件和凭据按会话借用。加密包为后续加密输出持有独立凭据，最后一个共享包释放时用 `zeroize` 清零该副本。视图、导出与后台任务用同一组快照、资源版本和布局参数。
- [`eoc-doc`](crates/eoc-doc/) 处理文字文档的模板、段落流、列表、节和页眉页脚。编辑走共享事务。文档距离按 twip 表示，自动行距按一行的 240 分之一表示。段内分页与分栏绑定换行符的 UTF-8 起点。
- Word 分页根据文档兼容设置、样式、节和字形度量计算。宿主通过 `PrintOptions.printer` 提供带版本的打印度量，通过 `hyphens` 提供原文 UTF-8 断词点。缺值要检查分页结果的字体、替代度量和断词记录。分页不查系统打印机。
- 图片按段落和 UTF-8 锚点定位，层级与旋转通过 `PictureLayout` 和锚点记录传递。用 `Paragraph.inline_boxes` 登记行内对象。分页保留原文字节范围，重复表头只参与显示。
- 用 `OutputPage.overflow` 定位截断内容。`PrintOptions.show_full_content` 单独生成完整正文预览。只在明确同意裁剪后设置 `PageSelection.allow_clipping`，无人值守保持默认值。
- 正文域按缓存分页。显式修改用 `refresh_fields`。只算打印结果用 `paginate_for_print`，必须将返回的快照与页一起传递。通过 `PrintOptions` 分开控制显示隐藏文字、批注和打印修订。
- 增量分页用 `Pagination::through` 确认物理页和相邻页。`previous_total` 仅供进度提示。用 `Session::point_page` 和 `selection_positions` 核对实际文本落点。最终输出前调 `finish` 和 `DocumentOutput::from_pagination` 核对快照与环境。打印私有域刷新另走打印路径。
- [`eoc-doc`](crates/eoc-doc/src/spelling.rs) 拼写使用 `Spelling::bundled` 和 `SpellingCache::refresh_document`。词表来源与许可见 [清单](specs/spelling.toml)。仅在更新词表时运行 `python -B -X utf8 scripts/make_spelling.py`。宿主保存用户词典。Linux 发行宿主用 `tests/check_spelling_offline.py` 检查网络系统调用。
- [`eoc-table`](crates/eoc-table/) 负责工作簿编辑、公式输入和网格。工作表元数据、名称和链接在 `eoc-model`。公式偏移按 UTF-8 字节。网格坐标从零开始，文件引用从 A1 开始。单元格按 64 行分块。用类型值执行运算，显示文本单独处理。
- 表格整理调用 `eoc_table::organize`、`structured` 和 `rules`。按原快照试算验证，宿主显示提示和错误。手工隐藏与筛选排除分开处理。按 `pivot::status` 显示待刷新状态。重算公式不刷新透视表。转 ODS 时以 `ConversionSubject::PivotCache` 列出会丢弃的缓存。
- 分隔文本用 `delimited::Options::preview` 或 `preview_file`，确认后把同一份 `Preview` 传给 `Session::import_delimited`。用 `eoc_export::sheet::export_text` 选择工作表、公式表示和前缀策略。打印用 `eoc_table::print::paginate` 和 `SheetOutput`，保留相同快照、版面和页序。
- 脚本读取调用 `eoc_table::script::capture`。宿主负责授权、运行与停止，回传前保留原 `Capture`，使用 `apply` 一次发布。传统备注用 `Transaction` 的 `insert_comment`、`edit_note`、`set_note_visible`、`remove_comment`。用 `cell_note_visible` 区分可编辑备注和只读线程。
- [函数清单](specs/functions.tsv)与[宿主函数对应表](tests/functions/baseline.tsv)按测试用例绑定。增改函数时同步求值、参数提示、两种存储表示和逐行实测。使用 `Calculator` 确认结果，缓存只供展示。外部工作簿须经授权刷新，`Snapshot::linked_sheets` 仅返回当前快照已授权的数据。
- 工作簿日期制和计算选项由 `Model::calculation_settings` 提供。显示与计算共用 `eoc_model::format`，表格仍由 `eoc_table::format` 导出。关闭全精度前由 `Snapshot::preview_display_precision` 列出影响，用户确认后在原版本调用 `confirm`，过期时重新预览。
- 数组和共享公式按 `Table` 的公式区域与实际成员校验。固定范围走 `edit::set_array_formula`，连续填充走 `edit::fill`，模拟运算表用 `DataTable::from_sheet`、`insert` 和 `remove`。溢出从格保留计算结果归属，禁止将它们写成用户常量。
- 工作簿分批读写使用 `open_workbook`、`prepare_workbook_load`、`encode_workbook`。进度回调返回 `true` 请求取消。`StreamPeaks` 按有效数据字节统计。整列格式用稀疏范围，显式单格覆盖。在同一个 `Calculator` 上沿用快照和依赖，`Report.expanded` 记录扩大原因与规模，`Report.scans` 记录本轮索引读取。
- `Calculator.parallelism` 缺省取可用并行度，按独立块限制线程，设为 1 可比对单线程。`Report.blocks` 记录本轮分块与读取。`calculate_until` 的取消标志贯穿求值和发布。固定 `Context` 与地区、迭代选项可复现同一工作簿的计算。
- 工作簿保存用 `Session::prepare_workbook_save` 显式传版本、目标、计算器、上下文和取消标志。检查 `WorkbookSaveError` 的失败位置。用 `Document::calculation_state` 查询计算中状态，按快照用 `checked_result` 读取确认结果。保存计划需完成写入后才确认保存点。
- 保存用 `Session::begin_save` 与 `finish_save` 记录实际结果，状态读 `Session::file_state`。自动保存与恢复请求由 `Autosave::poll` 按宿主传入的单调时钟给出，在编辑、保存开始、任务结果和 `next_due_ms` 到时各调用一次。
- 后台操作用 `Engine` 提交，返回 `Task`。结果按版本核对后再发布。释放 `Tile` 和 `EncodedOutput` 后才归还内存额度。事件用 `EventFeed::poll` 读取，收到 `Resynchronize` 时用快照整体替换。自动保存的任务类型导出为 `AutosaveTask`。
- 演示页按 `SlideId` 维护页序、分节、自定义放映和动作。`slide_layers_by_page` 一次取得全稿组层级。用 `effective_box` 与 `layout_slide_text` 处理文字覆盖和版式。嵌入图表底表与可见表格按 `slide_frame` 区分。PPSX 用 `Session::edit_slideshow` 转入新文档。二进制 PPT 导入用 `cfb` 和 `flate2` 1.2.0，压缩后端沿用 `zlib-rs`。
- 放映使用 `eoc-show`，SDK 经 `eoc::show` 导出。`Timeline` 从只读快照按页取样，`preview::compose` 按输入顺序合成图块。`media::Player` 不打开路径或网络。宿主按版本和对象授权本地字节，回送呈现时间戳与原始请求。
- 演示稿用 `SlideSetup` 管理起始页码与备注纸张。用 `Snapshot::preview_slide_resize` 比较原有和新增越界，按页和 `SlideOverflowTarget` 定位对象或继承字段。事务用 `resize_slides` 改稿。放映用 `SlideSize::fit_screen` 投影到屏幕。
- 用 `effective_slide_theme`、`effective_slide_fonts` 与 `slide_display` 读取继承结果。模型复用工作区的 `unicode-script`。重新应用版式调用 `reapply_layout`，清除局部格式调用 `reset_box_format`。用 `presented_box` 和 `slide_fields` 取放映与输出内容。动画段号按物理段落计算，手动换行保留在原段。
- 放映用 `eoc::show::session::Show`。宿主按输出目标取帧并在提交前调用 `accepts`。断开先 `Detach`，确认屏幕后 `Bind` 和 `Resume`。可编辑范围用 `Session::plan_slide_range` 检查依赖。静态输出用 `eoc_export::show::Output`，两者绑定源快照。
- 放映恢复用 `Show::checkpoint` 与 `Show::restore`，恢复后先 `Bind` 再 `Resume`。观众画面经 `Surface::picture` 合成，用 `Show::take` 取出。计分板用 `eoc_table::score::Grant` 读取，经 `allow_scores` 授权后由 `report_scores` 提交。
- 平滑切换用 `eoc::show::morph::Morph`，传离开页末帧与目标页首帧。按 `issues` 显示未能插值的对象和原因，按 `tables` 提供表格图像。`transition::preview` 不接受 Morph。ODP 以 `UnsupportedTransition` 拒绝。
- 放映选项用 `set_show_setup`，动作用 `set_show_action`。跨格式保存前先列出 `show_conflicts`。平滑切换每个 `visit` 用 `transition_frames` 建一次计划。放映前另用 `preflight::inspect_visibility` 检查裁剪、越界与遮挡，参考应用的溢出只经 `ReferenceCheck` 传入。
- 逐页图片、打印与批量输出共用 `eoc_export::image::PageSet`。设备参数由宿主经 `print::Ticket` 传入，预览与作业用同一 `PrintPlan`。批量用 `batch::run`，宿主在 `Sink::commit` 中发布整项文件。
- 工作进程写入用 `submit`、`wait`、`confirm`，断线后先 `reconnect` 再查 `outcome`，不自动重发。画面用 `Surface` 和 `refresh`，只读资源用 `share`，事件用 `next_event`，收到 `Snapshot` 时整体替换状态。
- 幻灯片对象的坐标用 `Model::slide_transform`，点选用 `SlideHitMap`，放映点选用 `timeline::Frame::hit`。动画图块和 `Pose::unproject` 传 `visible_bounds`，无可见内容时传 `bounds`。
- 放映媒体用 `media::tracks::Tracks`。每次 `Show` 命令后调用 `follow`，按 `Turn` 开停解码。输出时间戳经 `report` 回送。断点用 `players` 与 `checkpoint` 保存，重建用 `Tracks::restore` 和 `recall`。另存前用 `moved_slide_media` 核对相对链接。
- 放映输入用 `Show::input`，点击传当前页的 `SlideHitMap`。返回 `Media` 时调用 `Tracks::toggle`。`Tracks` 每次返回的状态交给 `pass_bookmarks` 一次。缩略图与下一页预览用 `preview::Job`。
- 内核性能驱动在 `eoc-worker` 的 `eoc-bench` 示例目标。先用 `freeze` 登记摘要，再用 `run` 写入新记录。未冻结的运行只算演练。
- 动画起点用 `AnimationClock` 计算。文件时间树由 `slides/animation/tree.rs` 换算。新增影响画面的步骤状态须同时写入 `Mark` 和 `record.rs` 的 `digest`。
- 跨稿粘贴用 `Session::paste_slides`，先用 `preview_slide_paste` 逐项展示 `losses`。拆分组合用 `Transaction::split_groups`。粘贴期间保持来源文档打开。
- 暂停或翻页时把 `Turn::passed` 交给 `Show::pass_bookmarks`。
- 分步动画每次翻页或恢复后先调 `Show::measure`，再取帧。
- 恢复点由 `Autosave::poll` 的请求触发，用 `Session::capture_recovery` 和 `RecoveryLog::write` 写入，结果转为 `RecoveryOutcome` 回传。提交前调 `RecoveryLog::begin_write`，提交后调 `finish_write`。进程退出后先取 `Store::branches`，再逐份 `inspect`，用 `Storage::resolution` 核对提交。分批加载完成后调 `restore_recovery`。恢复目录须在本地磁盘。格式变更时递增 `FORMAT_VERSION`。
- 命令行在 `crates/eoc-cli`，只调用公开 SDK。改子命令后运行 `python -B tests/run_cli.py <eoc>`。
- 经套接字传送的描述符须留到对方应答后再关闭。macOS 会销毁传送途中的套接字。
- 可访问 PDF 用 `pdf_with`，宿主展示 `PdfReport`。禁止嵌入的字体用 `with_embeddable_fonts` 替换。
- 范围输出用 `plan_slide_range`、`plan_sheet_range`、`plan_document_range`。先展示依赖与差异，确认后写新文件。
- 像素、扫描和聚合循环走 `eoc_render::simd::Kernels`。测试用 `Kernels::force` 指定路径。`unsafe` 只写在 `simd`。新增路径须与标量逐项比对。
- 内存额度用 `eoc_model::memory` 的 `Ledger`。分配前预留，预留随数据一起释放。新增缓存须登记类别和回收次序。
- C 接口改动须同步 `include/eoc.h` 与 `src/abi.rs`。`tests/c/v1_0/eoc.h` 是冻结的 1.0 头文件，不修改。
- 性能输入用 `python -B bench/make.py` 生成到 `bench/out`，不提交。改生成器后用 `--freeze` 更新清单。
- 每份工作簿复用 `eoc_table::calculation::Calculator`。传快照版本、`Command`、时间和种子。读取 `Snapshot::confirmed_result`，用 `pending_formulas` 区分未确认结果。批量移动和排序用 `remap`。数值输出指定 `Locale` 和 `DateSystem`。
- [`eoc-export`](crates/eoc-export/) 通过 `DocumentOutput` 持有快照、字体和物理页。预览用 `preview`，打印和 PDF 用同一个 `select` 结果。合并使用 `Session::mail_merge`，生成的记录不回写原文档。
- 文档表格复用 `Table` 和 `TableLayout`，行列宽高用 twip。图片位置和轮廓经 `place_picture` 和 `text_intervals` 计算。输入与输出坐标见 `WrapContext`。引用定位用 `reference_index`，跳转与返回用 `Session::jump` 和 `go_back`。域更新传已确认的物理页和字段编号。
- 跟踪修订用 `Document::track_text`、`track_move`、`track_format`。用 `review_text` 获取三种视图。用 `Document::review` 指定修订编号或整批决定。批注回复引用同一条讨论中更早的回复，未给序号表示直接回复根批注。保存前核验重开后的作者、时间、范围和回复关系。
- [`eoc-io`](crates/eoc-io/) 读写 OOXML 和 ODF。导入 DOC、RTF、TXT 和 XLS，旧代码页使用 `encoding_rs` 0.8.42。导入文件没有原路径写回权。使用 `zip` 9.8.2 的 Stored 与 Deflate、`quick-xml` 0.41.0 的深度预检和 `roxmltree` 0.21.1 的原文范围。禁用 DTD。XML 最多嵌套 256 层。超过 64 层时在有界栈中解析，错误直接返回。随产物保留[第三方许可与声明](licenses/)。文档坐标换算常量由 `eoc-model` 统一提供。
- 图表用 `Snapshot::chart_data` 取得同版源数据，未确认的公式不能用于绘制或编码。用 `Session::open_embedded_chart` 绑定 OOXML 图表、关系和工作簿。用 `encode_embedded_chart` 一次生成 XML 与工作簿，不能分开保存。文字文档用 `word_chart_count` 和 `open_word_chart` 按正文锚点取得图表子文档。用 `encode_with_word_charts` 同时提交父快照及要保存的图表快照。未提交的沿用原部件。坐标轴按物理 x、y 排列。横条图的 x 轴是数值轴。
- 批注用 `Session::insert_comment`，正文绑定字节区间，备注绑定单元格，演示绑定页 ID 和 EMU 坐标。各应用按原格式保留锚点，不支持的输出须拒绝。
- 用 `Session::create` 新建，用 `open` 借用文件或 `open_bytes` 读取内存包。用 `input` 查询输入类型和格式。模板不绑定原件。含宏文档只读。用 `encode` 从同一文档的快照生成原格式字节。原件编码要求绑定来源。编码不写文件，不更新保存点。文件提交用 `eoc::storage::Storage`。按 `plan_write` 或 `plan_output`、`begin_write`、`commit`、`finish_write` 顺序调用。启动时先 `resolve`，结果交给宿主后 `acknowledge`。`CommitUnknown` 只能经 `query` 核实，不得重试覆盖。
- 原路径保存用 `Session::prepare_save`。返回 `SavePlan::Unchanged` 时保持原件和时间不变。`SaveTarget::NewFile` 强制编码。跨格式用 `plan_conversion` 核对快照与差异，默认调用 `encode`。仅在用户确认该计划后用 `encode_confirmed` 写到新文件。
- 外链按原始来源、所在部件和引用编号分开。用 `Session::external_links` 读指定快照，`cache=None` 表示未解析。宿主取得用户授权后调用 `authorize_external`。来源变更只调 `notify_changed`。授权更新用 `update` 传预期版本和宿主提供的内容，内核不访问 URI。显示缓存以同一快照的 `ExternalLink` 为准。字段与表格的源对象在重开后反映写回值。
- 图片和链接对象接收预览图字节。DOCX 文本字段和 ODT 文本节接收 UTF-8，XLSX 外部工作簿接收显式默认命名空间的规范 `sheetDataSet`，ODS 表来源接收 UTF-8 TSV。缺少定位依据、变更影响其他来源或写回校验失败时拒绝更新。
- 去宏只用 `plan_macro_free_copy`。宿主逐项核对 `changes`，显示嵌套路径、部件和动作。确认后才能用 `encode(true)` 输出到新文件。内核不回写原件。未知嵌件拒绝输出。
- 加密文件通过 `Source::credential` 或 `Session::open_encrypted_bytes` 接受宿主提供的 UTF-8 凭据。用 `Session::encryption` 查询保护。OOXML 使用 `msoffice-crypto` 0.1.1 和 `cfb` 0.15.0。ODF 使用 `odf-crypto` 0.1.2。保留 [MIT 许可和来源声明](licenses/)，`subtle` 2.6.1 使用 BSD-3-Clause。不得记录凭据、文件路径、内容或密钥材料。
- 原件校验使用原始密文。原格式、转换与去宏副本通过同一保护检查。不能保留保护时拒绝写出。核对写入参数后重新解密并逐字节检查内包。文档解密凭据不授予写保留、锁定区域或工作簿结构的修改权限。
- `SignedDocument` 只表示发现签名。宿主要逐项展示 `plan_unsigned_copy` 返回的变更，确认后才调用 `open_unsigned_copy`。该副本新建文档 ID，不绑定原件。不得把存在签名解释为签名已验证。
- 用 `probe` 或 `probe_file` 传入内容和可选扩展名。按 `Probe.input` 识别格式。`extension_conflict` 只报告冲突。修复须显式调用 `repair_copy`，将返回的字节和修复清单作为新副本处理。
- 放映配置用 `Model::slides` 和 `slide_settings` 按稳定页 ID 查询。事务用 `set_slide_settings`、`move_slide`、`remove_slide`。加载 PPTX 或 ODP 后用 `check_show_comment` 查尾注释。查验失败允许浏览，拒绝写出。计分板来源只记录路径和表名，不提供访问权。
- `open_first` 和 `open_first_bytes` 读取首批正文。数量按段落、工作表或幻灯片计。用 `parts` 看部件索引，`part` 读指定部件。`load_progress` 分开记录正文、部件、页数、搜索、公式与兼容性。`Pending` 表示检查尚未完成。
- 后台用 `prepare_load` 准备下一批。用 `publish_load` 向原文档发布。成功后重新取快照，按资源版本作废旧结果。正文未齐或快照缺少后续正文时禁止编码。原件编码核对借用句柄。提交前另用 `check_source` 核对当前目标的授权句柄，路径替换后旧句柄可能仍指向原内容。
- 用 `snapshot.model().capability(id)` 查整个对象，用 `cell_capability` 查单元格。最终权限由事务按变更前后的引用、样式和受影响范围核验。分批打开期间只接受已验证区域的局部内容变更。整篇操作先用 `check_complete`。编码和更新保存点均核验 `check_save`。
- 用 `Model::diagnostics` 读已加载的诊断。用 `Snapshot::diagnostics` 传入宿主已核验的字体和字符覆盖，合并当前缺字、缺字体结果。源位置按原部件 UTF-8 字节范围定位。文字位置按当前对象或单元格的 UTF-8 字节范围定位。诊断保留结构化字段，由宿主本地化。日志不写入内容、字体名、链接或源路径。
- 用 `Transaction::duplicate` 复制对象，`Model::copy_source` 查询最初来源。写回按对象 ID 保留原始 XML 与包图。OOXML 用 `xml::children`、`xml::parent` 和 `xml::selected` 遍历活动分支。跨备用表示的改动由 `xml::sync` 核对。结构编辑须核对全部关联对象、入边和出边。无法证实锚点、依赖或备用内容一致时拒绝写入。
- 同一文档的 `check_source` 和原件编码串行核对文件内容。读压缩包快照不占用文件游标。独立探测、其他文档和宿主自行读文件时用各自的句柄，避免同时移动同一游标。
- 调整格式时执行 [SDK 文件测试](crates/eoc/tests/inputs.rs)、[分批编辑测试](crates/eoc/tests/progressive.rs) 和 `eoc-io` 的单元与集成测试。对照 [格式矩阵](specs/coverage.toml) 验证类别、版本、重开内容和失败后状态。分开记录结构检查、EOC 往返和应用对照。
- 进程内 SDK 不启动服务。进程隔离用 `eoc_worker::Worker::start` 启动同一构建的 `eoc-worker`。首次握手使用继承的专用通道。禁止把访问令牌写入参数、环境或日志。Windows 用本机命名管道，Unix 用匿名套接字对。系统随机源用 `getrandom`。系统接口分别用 `windows-sys` 和 `libc`。随产物保留[对应许可](licenses/)。
- 需要登录预启动时，同一宿主会话共享一个 `eoc_worker::IdlePool`。宿主提供物理内存字节数、已装应用与最近使用记录。低于 4 GiB 不预留，4 至 8 GiB 只给最近使用的已装应用，超过 8 GiB 每款已装应用至多一个。独立包不写登录项。
- 宿主在后台运行 `login` 和 `first_screen` 返回的 `IdleStart`。打开时直接调用 `open`。首屏可用后通知一次。空闲进程降低调度优先级，自检通过后才可接管。活动进程退出用 `shutdown`，不放回池中。内存压力、注销、升级和卸载调用 `reclaim`。压力解除后调用 `clear_pressure`。升级后按新构建重新初始化。
- 用 `BoundSnapshot::layout_equation` 和 `render::chart::layout` 排版。命中与绘制复用同一结果。数学子树用 `Transaction::replace_equation_part` 按命中路径替换。OMML、MathML 和 OOXML、ODF 图表部件的读写入口在 `eoc_io::math` 与 `eoc_io::chart`。
- 绘图沿用 `Drawing`、`Shape` 和对象 ID。用 `set_drawing_style` 编辑填充、线条、透明度、阴影、翻转和局部裁剪。按模型顺序提交 `Draw`。组合只提交外层对象，子对象按成员顺序绘制。文字框和含文字的 SVG 用 `Session::frame_with_fonts`，显式传入当前文档的字体集合。
- 图片用 `eoc::render::picture_data` 从原字节核对格式和尺寸。`Draw::PicturePage` 按零起点选 TIFF 页。每帧检查 `DisplayList::notices`，宿主按对象显示 `PageSubset` 的当前页和总页数，页号从 1 起。保存时保留原图所有目录。DOCX、ODT、PPTX、ODP 沿用包内关系，换图分离共享资源，不能解引用外部地址。
- CPU 路径和字形轮廓用 `tiny-skia` 0.12.0。SVG 用 `resvg` 0.51.0，禁脚本和外部加载。位图用 `image` 0.25.10、`png` 0.18.1、`gif` 0.14.2 和 `tiff` 0.11.3。单幅 RGBA8 和单帧绘图纹理各限 256 MiB。随产物保留[许可和声明](licenses/)。
- `eoc-render` 定义布局尺寸、文档 EMU 与设备坐标、命中和 CPU 图块。SDK 通过 `eoc::render` 公开。绘制与命中使用同一视口。用 `Session::frame` 为视图生成指令，发布图块前用 `Session::check_frame` 核对版本和请求代次。图块按全局设备像素中心采样，输出预乘 sRGB RGBA8。
- 文档应用用 `Instance::start` 从宿主的 `IdlePool` 接管或启动一个活动进程。同实例的每份文档用 `open` 分配独立会话。用 `enqueue` 和 `run_next` 轮转处理请求。发布前核对 `is_current`，关闭时核对取消的票据。独立批处理用 `Start::Batch`，不进空闲池。
- 实例在进程外保留每份文档最后一次确认的写入和内存快照。退出时用 `take_affected` 取受影响的会话、修订、未发出的票据及结果未知的写入。用 `begin_recovery` 和 `finish_recovery` 逐份恢复。隔离的文档须显式 `retry`。不自动重发写入。进程内存快照不代替持久化恢复点。
- 工作进程与客户端共同使用 [构建 ID](crates/eoc-worker/build.rs)。新增参与运行的包、源文件类型或构建输入时同步核对其覆盖范围。发行制品的 SHA-256 单独登记。
- [独立测试宿主](docs/replay.md)使用 `eoc-worker` 的 Cargo 示例目标。`serde_json` 用于测试宿主及 EOC 的 ElyShow 尾注释编解码。产品中只允许 `eoc-io` 的 `keep.rs` 使用。仅在该包直接引入 `serde` 的派生宏。用例放在 [tests/replay](tests/replay/)。旧标签与载荷只用于测试。测试宿主与 SDK 复用工作进程的启动和帧代码。禁止给产品开放原始命令入口。分别记录局部 SDK 测试、宿主替换行为与独立创作。新增实测能力时同步修改对应断言，禁止将未接入用例计为通过。

- 一个不认识的属性、选项或对象不得使整份文件无法显示、导出、编辑或保存。不认识的标记原样保留并具名报告。无法绘制的对象保留位置，显示文件自带预览或标记框。只有会无痕缺失的正文或单元格才停止输出。读写测试用 Office 写出的文件。
- 新增读取外部输入的函数须在 [entries.rs](crates/eoc/tests/robust/entries.rs) 登记。发现的输入存为 `corpus/<target>/found-*`，未修的列入 `KNOWN`，用 `scripts/robust.py` 运行。
- 改计算或数值格式后运行 `cargo test -p eoc --test inputs`。`tests/excel` 只由 `bench/office/excel_answers.py` 更新。
- 工作进程启动前先受限，文件经 `open_file` 借用句柄。文档的文件、保存与恢复点由 `Instance::start_keeping` 和 `Custody` 保管。结果未知时调 `settle`，不重写。宿主重启后先调 `recover_lost`。
- 放映用 `Surface::scene` 生成观众画面，经 `Show::release` 交给 `Presenter::request`，交付时再用 `Show::admit` 核对。宿主用 `Engine::use_gpu` 登记设备。
- 改动 `eoc-render` 的 `gpu`、`eoc-show` 或切换效果时，在有显卡的机器上运行 `cargo test -p eoc-render --features gpu` 和 `cargo test -p eoc-show --features gpu`。无显卡时测试只打印 `NOT RUN`，不算通过。
- 取消组合只用 `split_groups`。连接线用 `attach_connector` 指定连接点，用 `resolved_connection` 查询实际连接点。Excel 版式的透视表设 `PivotLayout.report`。
- 用 `edit::update_look` 和 `set_borders` 改填充、边框与对齐。页眉页脚所需日期、文件和文件夹由 `SheetOptions.values` 传入。无法绘制的图形查 `GridTile::undrawn` 和 `SheetPages::omissions`。
- 大工作表经 `xml::blocks::Blocks` 读取。行以外的内容用 `frame()`，不对整张工作表调用 `xml::parse`。
- 场景用 `eoc-bench replay` 逐项核对，该命令不记录耗时。Office 对照用 `bench/office` 下的脚本，只在互斥脚本下运行。
- 发行包用 `python -B scripts/package.py build <新目录>` 生成并验证，参数与版本见 [release.toml](specs/release.toml)。改 C ABI、进程协议或恢复格式时同步该文件。
- 整包大小用 `MAX_PACKAGE_BYTES` 检查，`MAX_EXPANDED_BYTES` 只限单个部件或单棵 XML 树。
- 临时文件不存在不等于已删除。先核对目录标识，磁盘不在时保留提交记录。`Instance::poll` 只启动任务，退出前调 `finish_work`。
- 文档输出遇未读入的内容返回 `OutputError::Unread`，调用方设 `PageSelection.allow_omissions` 才继续。幻灯片输出会绘制溢出的文字，发布前读取 `Output::overflowing_text` 和 `font_issues`。
- 写出文件的功能须由 Office 打开且不提示修复，才算完成。
- 装入图片用 `eoc_render::stored_picture`，只量尺寸，绘制时才解码。损坏的图片只影响自身。
- 修订逐条独立决定，规则以 Word 实测为准，见 `tests/fixtures/review`。
- Office 保存的样本不得含用户姓名、账户或路径。登记来源并提交生成脚本。
- 放映的 `Presenter` 由宿主建立，须传 `Limits::show()`，显卡 1 秒未完成即转 CPU。默认值用于编辑视图，等待 5 秒。
- 新增保存文字格式的位置时，同步 `eoc-model` 的 `change_formats`，使一次遍历覆盖全部格式。
- Windows 字体只取系统注册的文件。测试字体显式传入，不依赖字体目录。
- 新增编号格式时，同步剪贴板的 `code` 与 `counter_style`。两处均逐项匹配，不设默认分支。
- Word 的 PDF 不含段落边框的线条。同一 Word 进程沿用首份文件对缺失字体的描述。对照时见 `bench/office`。
- 新增编号格式、文字格式或修订种类时，同步 `eoc-worker` 的 `typed.rs`。逐项匹配，不设默认分支。
- 推送前在 Linux x64 运行 `tests/run_cli.py`，它扫描发行程序并核对命令行，与 CI 相同。
- 缺字体的替换用 `Fonts::follow_office`，传入应用与文件声明的字体。规则以 `eoc-text` 的实测答案为准，不在代码中写字体名单以外的猜测。
- 判断工作进程是否丢失用 `Worker::lost`，不只看进程是否已退出。Windows 与 Unix 上进程结束前都可能先拒绝调用。
- 宿主用 `set_chart_word` 给出图表的五个默认词，未给出时为空。内核不写入任何语言的默认词。
- 剪贴板的 HTML 与 RTF 改动后由 Word 打开核对。只用自己的读取器往返不能发现 Word 读法不同。
- 公式的存储结果属于单元格，不属于地址。过期结果保留并标记，不删除。
- 一个对象不能绘制或转换时，写出其余内容并列出该对象。只有未经许可的文字损失使输出停止。
- Windows 主线程的栈为 1 MB。工作进程与宿主中的文档放在堆上，测试在各平台以 1 MB 栈连续打开 40 份文档。

## 构建环境

仅用 [huacnlee/cargo](https://huacnlee.github.io/cargo/)。按项目设置环境，不修改全局配置。编译和测试前检查并发任务和磁盘。先完成下列对应平台设置，再核对 `cargo --version` 和 `rustc -vV`。

### Windows

编译中间产物放在指定开发机的 `Z:\Documents\Github\Rust\ElyOfficeCore`，使用其中的 `cargo` 和 `tmp`。Cargo 将中间产物写入 `CARGO_HOME\targets`，只将最终程序写入 `target`。仓库根的 `target` 是本地目录 `.tools\run\main` 的符号链接。

禁止从网络盘运行程序。2026-12-31 从共享直接运行 `eoc-worker.exe` 使系统蓝屏。`cargo test` 和 `cargo run` 经 [运行器](scripts/run_local.py) 先拷贝到本地再执行，用完删除。测试须从自身所在目录或 `CARGO_BIN_EXE_*` 启动其他程序，不从 `CARGO_TARGET_TMPDIR` 启动。

每个构建进程先从仓库根运行以下检查。链接缺失或不匹配时停止。该版 Cargo 忽略 `CARGO_TARGET_DIR`。网络盘不支持跨检出复用所用的 junction。

```powershell
$ErrorActionPreference='Stop'
$buildRoot='Z:\Documents\Github\Rust\ElyOfficeCore'
$env:CARGO_HOME=Join-Path $buildRoot 'cargo'
$env:TMPDIR=$env:TEMP=$env:TMP=Join-Path $buildRoot 'tmp'
$env:CARGO_SHARE_WORKSPACE_UNITS='0'
$env:CARGO_BUILD_GC_MAX_SIZE='12GiB'
$env:CARGO_INCREMENTAL='0'
$env:CARGO_PROFILE_DEV_DEBUG='0'
$env:CARGO_PROFILE_TEST_DEBUG='0'
$env:CARGO_FORK_AUTO_UPDATE='0'
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER="python -B $PWD\scripts\run_local.py"
$destination=Join-Path $PWD '.tools\run\main'
$target=Get-Item -LiteralPath .\target -Force
if ($target.LinkType -ne 'SymbolicLink' -or $target.LinkTarget -ne $destination -or -not (Test-Path -LiteralPath $destination -PathType Container)) {throw $target.FullName}
if ((cargo --version) -notmatch 'huacnlee/cargo') {throw (Get-Command cargo).Source}
```

本项目在 Z 盘同时保留两个编译器的测试产物、Clippy 和发行构建。06.01 的工作区构建缓存达到 6,708,119,754 字节。3 GiB 和 6 GiB 两次触发共享盘目录清理错误 145。按两个编译器、Clippy 和发行构建的占用将上限调为 12 GiB。上面的设置只对本次进程生效。保留自动回收和过期时间。06.02 缓存超过 16 GB 后，仅在 Windows 项目测试进程中关闭 dev 与 test 的调试符号，保留调试断言和溢出检查。06.04 达 14.66 GB 时再次触发错误 145。核对 Z 盘目标指向本项目并停止其构建后，用 `cargo clean --workspace --debug --target x86_64-pc-windows-msvc --frozen --dry-run` 确认范围，移除 `--dry-run` 清理。规模变化时用 `CARGO_LOG=cargo::compiler::build_dir_gc=debug` 核对日志中的总量、上限和清理结果。

仅在 Windows 的 Z 盘项目构建中关闭增量编译。共享目录在增量编译结束时曾间歇拒绝改名。该设置规避这次目录改名。不能据此推断文件改名问题已解决。

### macOS 与 Linux

项目内的工具放在 `.tools/bin`。使用项目内的 `.tools/cargo` 和 `.tools/tmp`。保留至少 100 GB 可用空间。只清理已确认属于本项目的旧产物。根分区容量不足的 ARM 主机保持系统只读，构建只写独立数据盘上的项目目录。记录主机缺口。

```sh
export PATH="$PWD/.tools/bin:$HOME/.cargo/bin:$PATH"
export CARGO_HOME="$PWD/.tools/cargo" CARGO_FORK_AUTO_UPDATE=0
export TMPDIR="$PWD/.tools/tmp" TMP="$PWD/.tools/tmp" TEMP="$PWD/.tools/tmp"
df -Pk / .
```

## 验证

在仓库根目录执行。用 `rustc -vV` 的 host 替换 `<target>`。测试使用 Python 3.11 以上版本的标准库 `tomllib`。完整测试还需要 FFmpeg 和 FFprobe，工作区检查会调用 Cargo。

联网准备依赖用 `cargo fetch --locked`。工作区检查要读取所有目标的依赖。断网构建用 `--frozen` 并设 `CARGO_NET_OFFLINE=true`。依赖包须匹配锁文件摘要。

增改依赖或资源后运行 `python -B -X utf8 scripts/licenses.py update`，再运行 `check`。许可政策与例外见 [licenses.toml](specs/licenses.toml)。发行时用 `write` 生成 SPDX 与第三方声明。

```text
cargo fmt --manifest-path crates/<package>/Cargo.toml --check
cargo clippy --workspace --all-targets --all-features --locked --target <target> -- -D warnings
cargo test --workspace --all-features --locked --target <target>
cargo test --workspace --locked --target <target> --example eoc-test-host
cargo build --workspace --release --locked --target <target> --lib --bins --example eoc-test-host --message-format=json
python -B scripts/release_imports.py <executable>
python -B tests/run_replay.py <eoc-test-host> <eoc-worker>
cargo test --release --locked --target <target> -p eoc-worker --lib --test process --test resident --test custody -- --test-threads=1 --nocapture
python -B -m unittest discover -s tests -v
```

从 Cargo 的 `compiler-artifact` 记录读取发行程序的 `executable` 绝对路径。用 [检查脚本](scripts/release_imports.py) 逐个核对直接导入。Windows 需要 `llvm-readobj`，macOS 需要 `otool`，Linux 需要 `readelf`。运行时加载与子进程另查。

CI 仅在 GitHub 临时运行器中执行 `scripts/ci_rust.py`。它核对四目标的工具链、包边界、离线行为基线、格式矩阵和场景包关系，运行 Rust 测试、发行构建、直接导入检查和独立回放，再用最低版本复测。Windows 运行器将本次作业的工作区映射为 Z 盘。开发机沿用上面的网络盘。

[格式矩阵](specs/coverage.toml)登记最低要求。按输入格式查版本、扩展和条款，按格式、对象和动作查处理级别。用例编号关联 PRD 和宿主基线。产品实测另记。用 `python -B -m unittest discover -s tests -p "test_format*.py"` 离线核对。差异样本用 `python -B tests/make_scenarios.py` 与场景样本一起生成到 `tests/scenario-inputs`。已有目录时命令失败。每个 `difference.test_id` 只验证对照文件与复现文件之间的差异。不得在产品代码中用样本名判定行为。

用 `python -B -m unittest discover -s tests -p "test_workspace*.py"` 核对依赖和源码边界。用 `python -B -m unittest discover -s tests -p "test_replay*.py"` 核对清单、基线编号与样本。用 `tests/run_replay.py` 检查工作进程发行文件并在空环境变量下运行同版发行测试宿主。三项开发请求分别检查旧协议帧、控制帧和开发参数。验收取 `eoc-test-host` 的逐项结果，区分通过、失败与未验证。

离线核对用 `python -B -m unittest discover -s tests -p "test_baseline*.py"`。只在另有宿主完整历史时运行 `python -B tests/audit_baseline.py ../ElyOffice`。按固定提交读取 Git 对象，不需要切换宿主分支。宿主补丁只查索引和提交记录。基线只读，后续变化另记增量。检查缺少映射、测试路径或出现未审查的 HEAD 时退出 1。不能用静态核对结果替代运行轨迹。
