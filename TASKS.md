# ELY Office Core 任务清单

依据 [PRD.md](PRD.md) 原始 SHA-256 `3C696FF996CD7A0B530602DF72622D44C316BA194E773F100E651DC69E44637B`。2026-12-30 修订后为 `9192406E07CFE4685E6F1C61984B3E0C12ED4B8FE4053194E959DEBE89B77C21`。2026-12-31 修订后为 `2DDA940BD995D4D6218707351387CC09157CF77CC308CE24DBF6526C00B73A94`。按编号顺序执行。每项链接覆盖该段全部要求、表格行和失败条件。标题只概括交付。跨节约束从首次涉及起执行。后文专项在对应编号验证。

## 执行与证据

- 续跑从首个 `[ ]` 开始，`[~]` 待统一验证。每项核对规范、代码与实际输入输出，测成功、失败和状态保持，记录命令、环境、结果及差异。并行只拆当前项。测试、日志、公开材料均去除私人数据与凭据。
- 新增面向用户的文字先一次交 writer。按最新要求先实现功能，逐项测试。`[x]` 表示完成本项实现和已列的验证。`[~]` 表示已实现并提交，四端全量验证未完成。2026-12-30 起按用户要求并行实现 08.05 起的各项，全部实现后统一做四端验证，通过后改为 `[x]`。全部功能完成后再按编号将每项完整 diff 交 reviewer。第二次退回先咨询 advisor。第三次仍未通过记 `[!]` 并在条目下记录原因。未实测写“未验证”，缺证据不计通过。
- 审查已通过 01.01–04.03。04.04 首轮退回，修复后待复审。04.05 起待首审。以各项提交和后续修复作为审查范围。
- 只写本仓库。宿主固定基线 `b5ba82aaec06cf998e4731b5cd3c209e4f0bc005`。首次只读检查的 HEAD 为 `6d106578f45b837af39cccac0dcea697802e8ed3`，相差 18 个提交。候选版本再核增量。只查宿主接口和行为，不导入上游源码或补丁。
- §1 和 §3 先落实仓库、范围、行为断言与通用机制。各格式、编辑器和输出按 §4–11 接入真实实现。未接入的行为保留未验证状态，不用空包、空实现、固定成功值或跳过测试充数。§12–15 按冻结条件复验。
- 跨节复验指定后续编号，复验前相应能力仍未验证。12.01–13.07 先实现并检验驱动、测量和判定，用开发集演练。12.13、12.14、13.01、13.03 和 13.08 预登记完成后，在 13.08 冻结候选并执行正式测量。演练不计入成绩。
- 12.11、12.12、14.11、14.18、14.21、14.38、14.46–14.48、15.11–15.14 的桌面部分及全部共同项的桌面部分只核对宿主证据。可勾选已审查的核证工作，单列缺口与“未验证”。缺少证据时宿主切换条件未达成。内核实现与测试仍须实做。
- 12、13 章对照与 15.03 相似度检查只在获授权的独立环境执行。没有环境、许可证或样本时记录未验证，阻止相应验收结论。
- 2026-12-31 用户允许在Windows 开发机 上使用已安装的 Microsoft 365（16.0.20625.20254，x64）做性能和兼容测试。所得数据为开发演练，用于定位差距，不替代冻结环境下的正式验收。
- 2026-12-31 用户定序：先使各种复杂度的文件与 Microsoft Office 完全一致，再做性能优化。Excel 的公式、图表和可交互对象优先，新增 07.12–07.16。性能测量暂停，恢复须用户同意。
- 2026-12-31 第 5–9 批合入 main。Linux arm64 全工作区 3,984 项、Windows x64 工作进程 312 项通过，Linux x64 发行版工作进程 149 项、脚本 251 项通过。回放 524 项中 268 项通过、256 项未验证。macOS 由 CI 首次运行。
- 2027-01-01 `4cb36ca2` 的 CI。Linux arm64 两个工具链共 8,021 项通过。Windows 3,928 项通过，3 项因运行器环境失败。macOS 3,910 项通过，隔离测试的程序路径有误，两组 GPU 测试在线程结束时中止，原因待查。Linux x64 的运行器磁盘写满，未完成。第 10 批首部分修正除 macOS 中止外的各项，Linux arm64 全工作区 3,979 项通过。
- 2027-01-01 `8a8ef33a` 的 CI。Windows、Linux x64 与 Linux arm64 全部通过。macOS 3,956 项通过，显卡失效后未转 CPU 绘制，两组 GPU 测试在线程结束时中止，一项内存采样受并行测试干扰，均已修正待 CI 确认。第 10 批第二部分在 Linux arm64 通过 4,060 项，唯一失败的采样测试修正后连续五次通过。
- 2027-01-01 `5e13758d` 的 CI。Windows 与 Linux x64 通过。macOS 因着色器保留字失败 25 项，已在 `ec75d0e5` 改正。Linux arm64 失败 1 项，保存冲突检查误报文件正在使用，原因待复现。第 11 批在 Linux arm64 全工作区 4185 项、Windows 显卡、字体与命令行 534 项、脚本 253 项通过。
- 2027-01-01 `ec75d0e5` 与 `970e5367` 的 CI。Linux x64 与 arm64 均通过。macOS 的 16 项 GPU 测试首次全部通过，两次都在 `a_host_that_reads_nothing_reaches_a_limit_instead_of_growing_queues` 卡住并被两小时上限取消，此前 3,862 项无失败。`970e5367` 在 Windows 失败 1 项，恢复期间再次丢失工作进程时，文档被记为恢复被拒，未自动重试。均已派工。
- 2027-01-01 第 12、13 批在 Linux arm64 全工作区 4205 项、Windows 显卡、字体、文件与命令行 2031 项、Linux x64 发行版 150 项、脚本 253 项通过。
- 2027-01-01 `e7d2a4a7` 的 CI。Linux arm64 的测试与回放全部通过，程序扫描把相邻字面量 `elements` 与 `Office…` 误认为 `soffice`，规则已改正。第 14 至 16 批在 Linux arm64 全工作区 4249 项、Windows 工作进程、文件、图表与函数 2412 项、Linux x64 发行版 180 项、脚本 253 项通过。
- 2027-01-01 用相同编辑对照 Excel 与 Word。Excel 104 例中 51 例一致，原为 29 例，其中 4 例来自对照程序改正。切片器与控件 19 例未比较。Word 97 例中 44 例一致，36 例拒绝保存，测于 `250175e1`。
- 已知缺口，均已派工。Word 写出的表格因识别编号和“自动”边框色而不读入，输出现在停止并列出位置。中文等编号格式的列表丢失编号且不提示。文本框、公式与注音未读入，首字下沉与分栏溢出。DOCX 正文含图表时不能排版。Excel 写出的工作簿改表名、增删工作表后不能保存，含图表工作表的不能打开，一个未实现的函数使整簿不能重算或保存。插删行列时表单控件与链接单元格不移动。文字缺下划线、删除线、大小写和上下标的绘制。Windows 上会读入未注册的旧版字体，缺字体时的替代与 Office 不同。Excel 单元格字体标注主题时丢失字体名，涉及全部工作簿。PPTX 图形不读 `p:style`，并误画母版的日期与页码。Word 中日韩字体行高偏低 14% 至 23%。
- 2026-12-31 用 Office 自身写出 363 份文件逐份核对，为 241 份工作簿、73 份文档和 49 份演示文稿。测于 `f90df4ec`。完全一致 2 份。打开后内容一致 129 份，保存并由 Office 重开后一致 326 份，28 份拒绝保存。513 个工作表函数中 81 个结果一致，其余未计算，无错误值。文件所用的 Aptos 未安装，外观未定论。此后每合入一批重跑一次，以完全一致的份数计进度。读写测试以 Office 写出的文件为准。
- 2027-01-01 在 `250175e1` 重跑同一组文件。完全一致为 3 份，原记 2 份有误，`L1/iteration` 由对照脚本关闭了迭代计算。函数 191 个结果一致，无错误值。演示文稿 45 份可导出。改用已安装的字体后结果几乎不变，外观差异出自内核。最差页相似度的中位数，Excel 0.958，PowerPoint 0.903，Word 0.854。

## 范围判断与假设

| 依据 | 判断 | 执行边界 |
| --- | --- | --- |
| PRD 表头、宿主 origin | Keep | 本地目录 ElyOfficeCore。公开库用 PRD 明定名称 ELY-Open-Source/ELY-Office-Core。 |
| §1.1、§1.3、§14、§15 | Keep | 分列四个内核目标和四个桌面目标。自 2026-12-30 起不支持 macOS x86_64。Linux arm64 发行证据见 01.04。宿主只读。桌面适配、宿主清单、安装及切换只核对现有证据。缺失时登记外部缺口，不代改、不代签。 |
| §2、§5 | Merge | 同一文档共用模型、历史和共享对象定义。保留独立视图、会话授权、进程故障边界。按实际功能引入指定 crate。 |
| §3.1、§11 | Replace | 按可观察行为替换旧调用。旧命令只在测试核对。保留参数、权限、单位与错误区别。 |
| §10、§12、§13 | Prove first | 硬件、授权对照、语料、盲测与性能收益未知。先查实机和来源。缺测不推断。汇编达标后才默认启用。 |
| §15.1 | Keep | 运行依赖和资源先登记来源与许可。独立对照与源码相似度审查隔离。未经授权的样本不公开。 |

本次只核对任务边界和依赖，未审计实现与实测值。保留 PRD 全部产品要求。无结构变更，判断直接记在此表。

所有 Rust 项目按 [huacnlee Cargo 指南](https://huacnlee.github.io/cargo/) 配置。Windows 编译输出使用 `Z:\Documents\Github\Rust` 下的项目专用目录。只清理本项目可确认的旧产物。工具链缓存除外。

## 1. 产品目标

- [x] 01.01 [L1–27](PRD.md#L1-L27) 建立独立公开仓库和本地 main，核对组织、可见性、远端、原始 PRD、MIT 许可及首批提交范围。登记 G01–G05。
  - 2026-12-29，Windows x64。用 `gh repo view ELY-Open-Source/ELY-Office-Core --json nameWithOwner,visibility,url` 核实组织公开库。用 `git remote get-url origin` 核实 HTTPS 远端。首次提交只含 `.gitattributes`、`LICENSE`、`PRD.md`、`TASKS.md`。
  - PRD 未单列版权署名。采用基线仓库的标准 MIT 许可及同一署名，原文见 [LICENSE](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/LICENSE)。用 `git hash-object LICENSE` 核对对象 `f43f70aa796b7b327b29e4442e0c84b812d8d97a`。
  - [G01](PRD.md#L22) 验证全部宿主路径替换 LOK。对应 §3、§14 和 §15.4。
  - [G02](PRD.md#L23) 逐应用验证内核与桌面性能对照。对应 §10、§12。
  - [G03](PRD.md#L24) 验证格式保真、计算、版式、放映及参考软件重开。对应 §4–8、§13。
  - [G04](PRD.md#L25) 验证原件保护、事务、恢复和错误可见性。对应 §4、§7、§9、§11、§14。
  - [G05](PRD.md#L26) 验证 MIT 开源、独立构建、测试与复现。对应 §2、§15.1–15.3。
- [x] 01.02 [L28–36](PRD.md#L28-L36) 建立两套验收记录，关联目标、应用、平台、版本和证据。检查缺测与阻断条件。
  - [验收记录](docs/acceptance.md)分内核与桌面。PRD 未指定记录格式。沿用宿主独立 Python 检查脚本的做法。仅用标准库，检查脚本不进入发行包。
  - 约定 `eoc_version` 记录目标版本。提交用完整 Git 对象名。制品与发行包用 SHA-256。每平台 `eoc_sha256` 标识实际接入的已验收库或工作进程。对照填实装版本号，C 系列也可用锁定提交。版本冻结与官方来源明细在 12.01 核证。
  - 报告和原始证据路径相对 `acceptance/`，限 `evidence/` 下的脱敏文件。各应用报告绑定验收范围、平台、应用、构建、制品、对照和逐目标结果。检查路径、非空内容和校验值。原始测量及其结论仍由对应章节实测核验。
  - `faults.json` 只登记已知故障。归因 EOC 的故障须核对编号、提交、二进制和回归证据。没有故障登记不能证明已通过验收。
  - 2026-12-29，Windows x64，Python 3.14.8。`python -B -m unittest discover -s tests -v` 通过 27 项。测试数据只写入项目内临时副本，测后清理。两条检查命令均返回 1，内核和桌面均未验证。尚无候选二进制、发行包或实测报告。
- [x] 01.03 [L37–44](PRD.md#L37-L44) 为合同、分析、演讲、无头调用和断网恢复五条流程定义输入、可观察结果与失败断言。
  - [五项场景](docs/scenarios.md)采用自制虚构数据。按 [ECMA-376](https://ecma-international.org/publications-and-standards/standards/ecma-376/)、[公式](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/working-with-formulas)、[透视表](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/working-with-pivottables)和基线 [ElyShow](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-show/src/keep.rs) 的可观察格式编写。样本和生成脚本按仓库 MIT 许可公开，仅用于开发测试。独立对照、正式样本和产品实测均未验证。
  - PRD 未指定样本内容。合同只改 Payment，工作簿有缓存和无缓存两版，外链目标 rates.xlsx 不提供。计分板用单独打开的原始 analysis.xlsx 的 Pivot 表，须由用户授权。示例中的工作簿名不授予访问权限。
  - [无头清单](tests/fixtures/headless.json)与[中断位置](tests/fixtures/recovery.json)只定义测试输入和预期结果。r 表示读取时的修订，r+1 表示提交前已出现新修订。恢复用例中 41、42、43 和外部文件只改 OrderNo。对照文件用于识别内容，实际核对提交时取本次写入的指纹。目标未知时 41 是上次已确认的保存点，不能据此断言当前磁盘内容。§4–11 接入后重放，§14 按各项条件复验。
  - 2026-12-29，Windows x64，Python 3.14.8。运行 `python -B tests/make_scenarios.py`，生成 8 份文件到新目录 `tests/scenario-inputs/`。重复运行拒绝覆盖，内容和修改时间均未变。用 NuGet 的 [Open XML SDK](https://github.com/dotnet/Open-XML-SDK) 3.5.1（MIT）按 Office 2019 检查，8 份均无结构错误。已清理生成目录和临时校验包。
  - [sync.mp4](tests/fixtures/sync.mp4) 为自制色条、闪帧和脉冲，原始生成物，7,842 字节，SHA-256 `70e2d9552f8000fcd0cfa43db65aeb7c2c6aabbcb2d5b3e7768e83758d6d4c9c`。本机 FFmpeg 9.1-full_build-www.gyan.dev，`ffmpeg -L` 显示 GPL-3.0-or-later。用 libx264、AAC 编码。工具仅供测试，不链接、不随包分发。独立解码核对 60 帧、96,000 个单声道采样点与 4 组同步标记。
  - 动态生成曾有一次字节差异。第二份文件未保留，串行 26 次和并行 60 次未复现。根因信息不足。固定已核验的样本。手动运行 `python -B tests/fixtures/show_input.py` 记录版本、长度和摘要，差异时返回 1，保留候选供排查。不能据此认定编码器可逐字节复现。
  - `python -B -m unittest discover -s tests -v` 通过 49 项，其中 22 项检查场景数据。验收状态不变。
- [x] 01.04 [L45–52](PRD.md#L45-L52) 核对四目标工具链、主机架构、磁盘、构建目录与安装依赖。Windows 产物只放 Z 盘指定目录。Unix 系统盘保留至少 100 GB。记录无头边界、预览和转换入口及排除项。区分原生硬件与虚拟机。查 macOS arm64、Linux arm64、独立对照与来源审查环境。缺项列明，12.01 复核商业软件授权。
  - 按 [L51](PRD.md#L51) 末句更新桌面范围。核对[宿主基线](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/docs/acceptance.md#L1165-L1170)与 [v0.1.23 的四种 Linux arm64 桌面发行包](https://github.com/ELY-Open-Source/ElyOffice/releases/tag/v0.1.23)。旧检查器漏掉该平台仍返回 0。现核对其包、内核指纹、三款应用和 B/C1/C2。两种 Linux 均拒绝本机微软对照记录。无头职责、宿主入口与排除项见[验收记录](docs/acceptance.md)。
  - 2026-12-29。按 [agents.md](agents.md) 核对 `cargo --version`、`rustc -vV`、链接器、实际产物与运行架构。四个目标均以 Rust 1.100.1 和 huacnlee/cargo 实测独立临时工程，未构建 EOC 产品。未指定最低版本，02.01 按宿主工具链及实际依赖核定。探针和临时包已清理。没有可清除的本项目旧编译目录。
  - Windows 11 x86_64 原生。指定端口与本机相同。MSVC 14.52、Windows SDK 10.0.26100.0、Cargo 0.103.0-6。Z 盘可用约 3857 GB。网络盘创建 [junction](https://github.com/huacnlee/cargo/blob/v0.103.0-6/src/compiler/shared_units.rs#L128-L157) 返回系统错误 5，设 `CARGO_SHARE_WORKSPACE_UNITS=0`。核对 `cargo metadata --locked --offline --no-deps --format-version 1` 与 `cargo build --offline --locked -v`，EXE 与 DLL 运行通过，静态库已生成。已验证仓库 target 链接和缓存、临时目录都指向 Z 盘项目目录。另查 Windows 虚拟机无 Z 盘，未编译。
  - macOS 27.2.1，Mac16,10，24 GiB，Xcode 27.3、Apple Clang 21、Cargo 0.103.0-6，系统卷可用超过 213 GB。使用 `1.100.1-aarch64-apple-darwin`。核对 Mach-O 架构。arm64 原生。
  - Linux x86_64 用 Proxmox 的 Debian 12 虚拟机，glibc 2.36、GCC 12.2、GNU ld 2.40、Cargo 提交 `15a936eac`。系统盘实测最低约 223 GB 可用。`cargo build --release --frozen`、运行、格式检查和 Clippy 通过。项目内单独放置[测试用 FFmpeg 与 FFprobe 8.1.3](https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/tag/autobuild-2026-11-30-12-45)，linux64-lgpl-8.1 归档 SHA-256 `254dbd9798cfd2248168239121a3385f06c6d41919051ebe11a5317c2ac2af5e`，不随产品分发。
  - Linux arm64 用原生 Omarchy，glibc 2.43、GCC 16.1、GNU ld 2.46。预装 Cargo 为 Arch 版。在项目 `.tools/bin` 安装[指定版 0.103.0-6](https://github.com/huacnlee/cargo/releases/tag/v0.103.0-6)，aarch64-unknown-linux-gnu 归档 SHA-256 `2b3d75ad820ff5968b0a817e7973ab2d94338662b6231d1746abf0edb4d53766`。根分区总量约 42 GB，检查前已仅余 25 GB，无法满足 100 GB。未改分区或清理其他项目。用 Bubblewrap 只读挂载系统，断网编译和测试。仅项目目录可写，位于独立的 /home 分区，可用约 417 GB。保留主机磁盘缺口。
  - macOS arm64 和 Linux arm64 运行 `cargo fmt --check`、`cargo clippy --all-targets --frozen -- -D warnings` 和 `cargo build --frozen --release --target <目标>`。两个目标均运行 Rust 可执行文件，分别用 C 链接并调用动态库、静态库，三条路径均返回 42。
  - FFmpeg 8.1.3 解码固定片段返回 96,256 个采样点，9.1 返回 96,000 个。两者前 96,000 个采样点对应的 192,000 字节一致，8.1.3 末帧另有 256 个零采样。按 FFprobe 轨道时长和 AAC 帧界检查。注入截断、超长、填充区非零及脉冲偏移，均遭拒绝。
  - 四个目标进程运行 `python -B -m unittest discover -s tests` 各通过 52 项。Windows 用 Python 3.14.8，macOS 3.14.6，Linux x86_64 用 3.11.2，arm64 用 3.14.10。检查命令均返回 1，内核缺 61 项，桌面连同内核缺 109 项。
  - 未找到经确认的独立对照镜像、商业软件授权记录或隔离来源审查环境。仓库自托管运行器数为 0。当前构建机不能证明主参考机、真实双屏与 GPU 通过。以上未验证，12.01、13.08、15.03 复核。

## 2. 内核结构与运行约束

- [x] 02.01 [L53–70](PRD.md#L53-L70) 建立稳定 Rust workspace、工具链和锁文件。按指定包边界实现共享对象、稳定 ID、样式与关系。检查命名和依赖方向。固定最低 Rust 版本并建立四目标 CI，15.02 复核。
  - PRD 未指定首个开发版本和最低 Rust 小版本。EOC 从 0.1.0 开始。沿用宿主基线的 [resolver 3、Rust 2024、MSRV 1.100](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/Cargo.toml#L1-L12) 和 [1.100.1 工具链](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/rust-toolchain.toml)。当前仅有自研 MIT 包 `eoc-model`，只用标准库。后续包随实际功能加入。
  - [共享模型](crates/eoc-model/src/lib.rs)按进程分配互不复用的 64 位对象 ID 和样式 ID。重排与原位编辑保留 ID。新建或复制对象分配新 ID。跨模型、已删除、悬空和错误类型的引用均拒绝。格式持久化和跨稿重映射分别在 §4 和 §8 验证。样式逐属性继承，区分未声明与显式关闭，拒绝环和删除仍在使用的样式。
  - 各应用共用零起点的稀疏表格与合并锚点、图表系列和源范围、数学表达式树、以 EMU 保存的绘图与连接线。关系取自系列和端点，反向索引按来源对象去重。更新前检查传入和传出引用。此处验证数据与关系，05.05、05.06 继续实现绘制、公式结构、编解码和数据同步。工作簿计算归 §7。
  - [包检查](tests/test_workspace.py)读取锁定的全特性 Cargo 解析图。核对包名、库名、程序名、MIT、版本与依赖方向，覆盖重命名、条件、构建与传递依赖。另在独立临时目录实测锁文件缺失和过期，`cargo metadata --locked --offline --format-version 1 --all-features` 均返回 101，未创建或改写锁文件。错误库名使检查返回 1。
  - 2026-12-29。按 [agents.md](agents.md) 使用 `--frozen` 实测格式、Clippy、全特性测试和发行构建。Windows x86_64、macOS arm64、Linux x86_64、Linux arm64 的 Rust 1.100.1 各通过 22 项 Rust 与 56 项 Python 测试。四个目标从 Cargo 记录核得的 `.rlib` 依次为 504272、367056、452544、434424 字节。Windows 另用 1.100.0 通过 22 项 Rust 测试。
  - Windows 产物与临时构建均在 Z 盘。Mac 核对 Mach-O 架构。Linux x86_64 用 Proxmox 虚拟机。Mac 和该虚拟机系统盘实测均余 200 GB 以上。Linux arm64 仍有 01.04 所记根分区缺口。只读挂载系统，在独立数据盘断网测试。已清理临时验证目录。
  - [四目标 CI](.github/workflows/rust.yml)固定 [huacnlee/cargo 0.103.0-6](https://github.com/huacnlee/cargo/releases/tag/v0.103.0-6) 及四份 SHA-256。实测四份归档校验和提取，摘要不符时拒绝。actionlint 1.7.12 通过。Windows 干净目录实跑 [CI 脚本](scripts/ci_rust.py) 的两版编译器、包检查、格式、Clippy、测试和发行构建。GitHub 仅用[托管临时运行器](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)，Windows 在作业内映射 Z 盘，不访问开发机网络盘。托管运行器标称 14 GB 磁盘，不能证明开发机余量。推送前远端 CI 未验证。15.02 复核发行条件。
  - 推送后核对 [535236c 的 GitHub Actions](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52481277444)。四个目标作业均成功。该结果只覆盖 02.01。
- [x] 02.02 [L71–72](PRD.md#L71-L72) 实现单文档串行写、不可变分块快照、版本预检、原子变更集、撤销与重做。验证内容标识、计算轮次及局部失效。
  - 按 §10.1、§15.1 使用 [perennial 0.1.0](https://crates.io/crates/perennial/0.1.0) 的分块有序树和持久化向量。直接静态依赖，仅启用默认 std。原包不修改。双许可选 MIT。归档 SHA-256 `e09fd81ccf8d85facf4e1c5f391c7286246b39a51050d205b7d4aaba1eea07e4`。按 [发布提交](https://github.com/Avarok-Cybersecurity/perennial/tree/24965dc6ce5fa2db85ff1fd249dc63b9cbd61980) 保留许可和来源声明，随包含该库的产物分发。
  - [文档事务](crates/eoc-model/src/document.rs)按文档独立加锁。准备前和发布时检查文档、修订、计算轮次与外链版本。草稿、回调、差异和结果在锁外处理。提交点串行替换快照。并发草稿中只有前置版本仍匹配的写入能提交。快照记录前后版本、变更类别和[变更集](crates/eoc-model/src/changes.rs)。
  - 首轮审查后在 Windows 复现跨文档 ID 复用。回调曾可用 `mem::take` 移走整个草稿，失败后注册为第二份文档，选区、剪贴板和样式查询都误接受原 ID。现回调只借用 `Transaction`。模型只读，写操作复用模型校验。原复现代码编译返回 E0308。替换、交换、取出私有字段及跨文档交换嵌套事务均被编译器拒绝。已清理临时探针。保留[复制值后的 ID 隔离](crates/eoc/tests/session.rs)和[样式历史](crates/eoc-model/tests/transactions.rs)测试。
  - PRD 未指定零净变更的历史规则。每次成功提交递增修订号。内容不变时沿用内容标识，不加撤销项，保留重做分支。有效编辑创建新分支。撤销和重做恢复历史内容标识。保存点可落后于当前修订。复现过旧保存完成前重输同值仍报修改。原判断只比较代次，现标识不同时在锁外核对对象、样式和顺序，覆盖保存后撤销与重做。
  - [计算发布](crates/eoc-model/src/document/calculation.rs)只接受最新发起且前置版本有效的一轮。只改结果与轮次，不改用户修订。按变化位置、数据范围和反向关系标记失效。复现过同时修改表格样式与单元格时残留旧值。现分别检测样式和单元格差异。外链整体换版时清除绑定旧版本的结果。公式求值和依赖图归 §7。
  - [SDK](crates/eoc/src/lib.rs)用当前会话持有文档和剪贴板源，按文档借用已授权文件与凭据。关闭文档后移除访问和对应剪贴板源。每个视图单独持有选区、焦点、输入法预编辑及布局。读取同时绑定文档版本、资源版本及以 EMU 计的内容宽高。只验证进程内模型与绑定。跨进程授权、排版、真实读写及输出在后续条目验证。
  - 2026-12-29。按 [agents.md](agents.md) 用 huacnlee/cargo、Rust 1.100.1 和 `--frozen` 运行格式检查、Clippy、全特性测试与发行构建。修复后四个目标各通过 65 项 Rust 测试和 56 项 Python 测试。Windows 另用 1.100.0 通过 65 项。用 8 个测试线程重复运行事务测试 20 轮，每轮 8 项均通过。对 1,048,576 行、4,096 个已填单元格的表改单格，核对远处数据块地址、唯一变更坐标、旧快照和撤销结果。
  - 按 Cargo 实际产物记录，`eoc` 和 `eoc_model` 两个发行库的字节数分别为 Windows x86_64 56858 与 1773308、macOS arm64 49368 与 1175512、Linux x86_64 54902 与 1443368、Linux arm64 54894 与 1471596。只记录开发构建，不计发行验收。
  - Windows 产物在 Z 盘。macOS 核对 Mach-O 架构。Linux x86_64 用 Proxmox Debian 12。Mac 与该虚拟机测试后系统盘分别余 212 GB 和 197 GB 以上。Linux arm64 根分区仍余约 25 GB，保持只读，在独立数据盘断网测试。Unix 临时验证目录均已清除。
  - 推送后核对 [dac08dc 的 GitHub Actions](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52487705536)。02.02 四个目标均成功。
- [x] 02.03 [L73–75](PRD.md#L73-L75) 验证按需启动、文档与会话隔离、独立进程成本记录和发行依赖边界。后续入口复用同一检查。实现可启动的 eoc-worker、本地授权握手、自检和退出，覆盖同版本与冲突。
  - 依赖按 §15.1 选 MIT。对照[宿主锁文件](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/Cargo.lock)核对原包和摘要。系统随机源用 [getrandom 0.4.3](https://crates.io/crates/getrandom/0.4.3)，传递依赖 [cfg-if 1.0.5](https://crates.io/crates/cfg-if/1.0.5)。Unix 直接用 [libc 0.2.191](https://crates.io/crates/libc/0.2.191) 校验父进程，随机源也依赖它。[r-efi 6.0.0](https://crates.io/crates/r-efi/6.0.0) 仅供 UEFI，四目标均不链接。Windows 本地管道接口用 [windows-sys 0.61.2](https://crates.io/crates/windows-sys/0.61.2) 和传递依赖 [windows-link 0.2.1](https://crates.io/crates/windows-link/0.2.1)。不启用可选随机源。保留原始声明，静态依赖随包含它的二进制附带许可。操作系统接口不打包。
  - [进程内 SDK](crates/eoc/src/lib.rs)直接创建会话。需要进程隔离时由调用者提供可执行文件，显式[启动与关闭](crates/eoc-worker/src/client.rs)。启动参数和环境不带令牌。通过继承的匿名输入管道交付父进程编号和[系统随机数](https://docs.rs/getrandom/0.4.3/getrandom/fn.fill.html)。双向通道由父进程建好后[传给子进程](https://doc.rust-lang.org/std/process/struct.Stdio.html)。Unix 校验父进程和[匿名套接字对](https://doc.rust-lang.org/std/os/unix/net/struct.UnixStream.html#method.pair)。Windows [命名管道](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew)限单实例，仅限本机。按[当前用户 SID 授权](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)，核对两端进程编号。
  - PRD 未指定协议编码。按 [§11.1](PRD.md#L492) 从协议 1 开始。握手固定 93 字节，后续控制帧 54 字节，含 4 字节小端长度前缀。一次只允许一个在途请求，响应限时 10 秒。版本和[构建 ID](crates/eoc-worker/build.rs)须相同，冲突返回两侧参数。ID 取本工作区运行源码、清单、锁文件、工具链文件、目标、构建配置与目标特性的摘要，只判兼容性。功能和像素格式取交集，额度取较小值，当前未启用共享内存或像素传输。
  - [工作进程](crates/eoc-worker/src/server.rs)先验通道和启动令牌。用临时空文档插入公式，检查快照、撤销、修改状态，关闭后再报就绪。空闲态须先接管。按进程代次和随机会话令牌核对文档归属，关闭即撤销对应访问。正常退出等待应答和进程结束。没有服务、登录项或联网要求。
  - [帧测试](crates/eoc-worker/src/wire.rs)覆盖两种布局、147 处截断、非法长度、阶段、状态和布尔值。服务端测试核对未授权、错误代次、重复编号和失败后文档状态。[真实进程测试](crates/eoc-worker/tests/process.rs)核对无授权启动、协议和构建冲突、额度、能力、单次接管、会话及进程隔离、关闭和失效句柄。
  - Windows 管道缓冲为零时，同线程先写再读会阻塞。两方向均按完整握手帧设置缓冲，整帧收发测试通过。用 `CREATE_NO_WINDOW` 启动时发现一个系统 `conhost.exe`。改用 [DETACHED_PROCESS](https://learn.microsoft.com/en-us/windows/console/creation-of-a-console)，复测子进程数为 0。标准输入和双向管道仍可用。
  - Z 盘上 [Cargo 回收旧单元](https://github.com/huacnlee/cargo/blob/v0.103.0-6/src/compiler/build_dir_gc.rs#L1295-L1344)曾报目录非空，系统错误 145。对照实验中持有 `.lock` 句柄时删除目录连续失败，关闭后成功，符合 [Windows 延迟删除规则](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-deletefilew)。核对 `cargo clean --dry-run --workspace --frozen --target x86_64-pc-windows-msvc -v` 仅涉及该项目三个包，检查无嵌套链接后清理 459.9 MiB。重新构建通过。未改 Cargo，网络盘再次回收时仍可能出现警告。
  - 2026-12-29。按 [agents.md](agents.md) 使用 huacnlee/cargo 和 Rust 1.100.1。7 个依赖归档与锁文件 SHA-256 一致。四个目标用 `--frozen` 通过格式检查、Clippy、全特性测试、发行构建和直接导入检查。Windows x86_64 通过 81 项 Rust 测试，含本机管道测试。其余目标各通过 80 项。四个目标各通过 62 项 Python 测试。Windows 另用 1.100.0 通过 81 项。构建文件在 Z 盘。Linux x86_64 用 Proxmox Debian 12。两台系统盘测试后各余 200 GB 以上。Linux arm64 根分区仍余约 25 GB，只读挂载，断网写独立数据盘。已清除 Unix 临时目录。
  - [工作区检查](tests/test_workspace.py)沿全部目标和功能的依赖图核对包、别名、库、系统链接和构建依赖。[发行导入检查](scripts/release_imports.py)读取 Cargo 实际产物。Windows、macOS arm64、两种 Linux 分别查得 12、2、3、3 条直接导入，均未命中禁用项。接管后打开两个会话，各建一份空文档，跨会话关闭被拒绝。按同次发行程序摘要核对进程，分别用 Windows 模块列表、macOS `lsof -d txt`、Linux `/proc` 取样。均未见禁用映像或子进程。原文档和进程正常关闭。取样不覆盖全时轨迹或 macOS 共享缓存内的全部库。
  - 发行程序大小按 Windows x86_64、macOS arm64、Linux x86_64、Linux arm64 依次为 344576、683568、743856、790664 字节。不同临时目录重建曾出现摘要差异。macOS arm64 制品含 15 处临时目录路径，两个 Linux 制品各含 12 处。仅作开发验证，未发布二进制。15.02 核对正式构建路径和制品。
  - 单线程运行 8 项发行进程测试。曾见子进程就绪日志与计时行交错，现保留原测量端点，等进程退出后打印。复测四目标整行校验通过，Windows 重复 3 轮。下表取各自复测首轮，单位为纳秒。启动从创建进程前至自检握手完成。接管从发起到应答。补充总耗时从调用入口起，包含建通道与启动。单次测量不计 §12 成绩。

  | 目标 | 按需启动 | 空闲启动 | 空闲接管 | 补充启动 | 补充总耗时 | 补充后接管 |
  | --- | ---: | ---: | ---: | ---: | ---: | ---: |
  | Windows x86_64 | 20446200 | 18346000 | 53600 | 18640100 | 20657300 | 48700 |
  | macOS arm64 | 1652834 | 3730667 | 6042 | 2136667 | 2177125 | 8250 |
  | Linux x86_64 | 1155088 | 1110795 | 58479 | 1210134 | 1278203 | 57675 |
  | Linux arm64 | 347904 | 394569 | 51717 | 395559 | 427693 | 24166 |

  - Windows 在 Z 盘独立目录复跑 [CI 脚本](scripts/ci_rust.py)。工作区检查通过 10 项，两版 Rust 各通过 81 项，发行导入检查通过。其后只改计时测试，四个目标重跑对应发行测试。提交 `97b4bbf` 的[远端 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52493213138) 四个目标均通过。
  - 本项只验证空文档生命周期和控制通道。空闲调度、并发和逐份恢复见 03.05–03.06。分队列、重连、CLI 与操作系统权限限制见 11.03–11.06。发行包与离线运行轨迹见 14.47 和 §15。内核 61 项、桌面含内核 109 项仍未验证。

## 3. ELY Office 替换契约

- [x] 03.01 [L76–93](PRD.md#L76-L93) 从锁定提交核对 59 条宿主需求、47 个 WIRE 18 标签、25 个文档方法、350 个操作与 300 个名称、374 个源码名称和 268 个补丁索引。分别查交集、动态行为、分类依据和增量。查宿主 `compat/ely-office.json`，记录缺口。按公开文档或隔离观测列出基线已支持函数及出处，交 07.06 逐项验证。
  - 2026-12-29。只读[宿主基线](https://github.com/ELY-Open-Source/ElyOffice/tree/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005)及[观测提交](https://github.com/ELY-Open-Source/ElyOffice/tree/6d106578f45b837af39cccac0dcea697802e8ed3)。两次宿主 MIT 许可与本库相同。自编[提取与核对程序](tests/audit_baseline.py)只读宿主接口、公开记录及 Git 元数据。清单仅进测试。旧协议名、参数与命令名不进入内核。基线和增量分开固定摘要。观测提交未定为切换候选。
  - [需求](tests/baseline/requirements.csv)逐项关联两份 PRD 和宿主 `docs/test-map.md`。LOK 12、DOC 16、TABLE 17、SHOW 14。宿主表中 18 项未列测试名，TABLE-17 未列任务，DOC-02 至 DOC-04 的 C08.2 带原表标记。未列名不能推断没有测试。
  - [WIRE 18](tests/baseline/wire.csv) 有 43 个请求、2 个通知、2 个响应。3 个开发专用请求同时要求开发模式和调试断言。SAVE_AS 仅快照探针参数受该限制。[Doc](tests/baseline/methods.csv) 有 20 个工作进程调用、3 个本地判断、2 个测试方法。记录发送、接收、调用链和条件。03.03 查发行拒绝。
  - [注册表](tests/baseline/commands.csv)的 350 个操作保留参数顺序、取值、固定值、读状态、页与效果序号条件。按[九种判定](tests/baseline/checks.csv)区分完成、成功、状态与历史。显示和隐藏批注先查可用性。上下文禁用保留该操作。无证据的条目不按永久禁用剔除。
  - [源码名称](tests/baseline/names.csv)按 §3.1 范围查到 1000 行、1016 处。代码 611 处、测试 357 处、注释 48 处。记录测试编译条件。去重后 374 个，含全部 300 个注册名。Save 只见于测试，X 只见于注释。[读取列表](tests/baseline/lists.csv)的 45 个固定项与 12 个带参项重合 2 个。固定项与注册名重合 6 个。带参项与注册名无交集。按字面引用归类，56 个菜单名称和 54 个状态名称分别与注册名重合 47 个和 46 个。
  - [动态路径](tests/baseline/dynamic.csv)覆盖 13 种带参读法、4 个内部查询和 2 个菜单载荷分支。UndoCount、RedoCount 由历史操作拼接，未计入 374 个字面名称。[回调](tests/baseline/callbacks.csv)按 36 个编号分别查过滤与处理分支。宿主公开文档、测试与映射路径未找到可归并的实际运行轨迹。信息不足，运行覆盖仍未验证。
  - [268 个补丁索引](tests/baseline/patches.csv)只核文件名、模式、对象摘要、首次进入第一父链的提交及宿主记录。未读补丁正文。关联项按文件名、提交与记录判断，作为回归范围，效果待实测。行为 178 项、格式 43 项、运行条件 34 项、诊断 8 项、纯构建 5 项。纯构建 0042、0061、0093、0104、0137 不计功能。0039 影响首屏耗时。0092 影响小数输出。
  - [18 个后续提交](tests/baseline/revisions.csv)按各自第一父提交核路径。主线 6 个普通提交和 6 个合并提交，另列 6 个分支提交。仅 `04decd649` 只改任务记录。其余 17 个都改了测试路径。是否覆盖行为仍待验证。锁定提交、18 个后续提交及当前宿主工作区均无 `compat/ely-office.json`。缺少宿主映射与增量证据，阻止默认切换。候选变更须重查。
  - 观测提交的 [376 个操作](tests/baseline/delta_commands.csv)较基线新增 26 个，另有 7 个改变判定、1 个改变编辑标记。去重注册名 325 个。[源码名称](tests/baseline/delta_names.csv)新增 39 个，另有 10 个名称的关联或引用分布变化。共 413 个。新增[补丁索引](tests/baseline/delta_patches.csv) 13 项。WIRE 标签、Doc 方法、读取列表与回调集合未变。
  - [函数证据](tests/baseline/functions.csv)按函数、场景、类型和出处列 190 条。66 个名称中 31 个有公开计算记录，20 个另有计算或分步断言，15 个只有其他证据。三项跨会话 XLSX 记录与二十项 Windows 重算保存记录有交集。宿主 PRD 的 18 个目标中 SUMIF 只有输入提示，COUNTIF 与 IFS 只有断言。LAMBDA 有 Err:509 记录。仅保留缓存不计计算支持。完整可计算集合未知。07.06 必须逐项验证，并补充隔离观测。
  - 首轮审查发现宿主 `tasks/TASKS.md` 第 1663 和 1839 行含竖向制表符。原提取和核对均将其误计为换行。现按 Git 原始字节解码，仅按 LF 计行。修正 15 条函数记录和 5 条补丁依据。用 `git grep -n -F` 独立复核涉及的 11 个位置。新增两项回归测试，修复前失败，修复后通过。
  - Windows x86_64 运行 `python -B -X utf8 -m unittest discover -s tests` 通过 94 项。Proxmox Linux x86_64 只传 28 个测试文件，Python 3.11 隔离运行 32 项基线测试通过，临时目录已删除。[四目标 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52499352748) 在 `8190b6a` 全部通过。Windows 运行 `python -B tests/audit_baseline.py ../ElyOffice` 核对 16 张表，缺宿主映射，退出 1。内核 61 项、桌面含内核 109 项仍未验证。
- [x] 03.02 [L94–109](PRD.md#L94-L109) 建立带基线编号的独立行为用例。覆盖握手、导航、局部绘制、放映层、输入、类型化命令、剪贴板、结构化查询、三种另存、恢复导出、只读与脚本。逐项写前态、输入、结果和失败断言。建立独立测试宿主并实际重放已接入操作。其他操作随 §4–11 逐项实现和重放，14.01 汇总缺口。
  - 2026-12-29。沿用 03.01 固定提交、观测提交和只读清单。新增 [72 条行为用例](tests/replay/behaviors.tsv)，对应本节第 97 至 108 行。覆盖 44 个非开发专用 WIRE 18 标签和 25 个 Doc 方法。两个快照探针保留开发和测试条件。余下 3 个开发专用请求的发行拒绝归 03.03。
  - [文字与通用操作](tests/replay/document.tsv)含 158 条基线及 34 条增量。[表格与演示操作](tests/replay/sheets_slides.tsv)含 192 条基线。以操作 ID 区分 350 项，不按 300 个命令名合并。26 个新增操作和 8 个修订另设编号。按注册顺序核对参数、类型、取值、前置版本及失败时保留的状态。动态拼写规则和媒体引用须在重放时取自前态和样本。
  - 基线操作和行为用例共关联 59 个宿主需求编号。编号表示追溯来源，不表示完整功能通过。按宿主 `apps/ely-doc/src/format.rs`、`minibar.rs`、`menu.rs` 核对菜单、快捷键、工具栏和上下文操作。状态含可用、禁用、混合、只读与失败。剪切操作的混合项指选区粗体属性，剪切本身可用。三种另存分别记录编辑缓冲、文件值、焦点、历史、保存点和路径归属。
  - PRD 未规定用例格式。采用 UTF-8 TSV，前置、输入、观察和失败条件各用一个 JSON 对象。按 `process.` 和 `sdk.` 标识已接入的局部断言，`host.`、`op.`、`delta.` 保持各自的完整行为断言。用例数据均为自编预期或取自 01.03 自制样本，适用仓库 MIT。接口和样本尚未具备的状态按条件描述，须在对应功能接入后实测，不能推断宿主当前实现或正式轨迹。
  - [独立测试宿主](crates/eoc-worker/examples/eoc-test-host/)编入清单，运行时只需程序，不读取宿主源码、清单文件或安装目录。[运行说明](docs/replay.md)列出构建、筛选与退出码。按用例输出基线编号、断言、状态、阶段和错误码。参数错误、编号不存在和无效清单返回 2。实测失败或尚未接入返回 1。仅所选项目全部实测通过时返回 0。
  - [16 条实测用例](tests/replay/active.tsv)中，5 条启动本次构建的独立进程，验证协商、版本与额度拒绝、接管、会话和进程代次隔离。11 条调用进程内 SDK，验证对象顺序、视图绑定、输入法预编辑与历史、选区、样式、剪贴板源、图表数据关系、保存点、快照、计算发布与条件批量写入。只测已实现的模型行为。原生输入法、系统剪贴板、真实导航与绘制、文件读写、脚本执行及桌面入口等仍未验证。完整应用行为 456 条待 §4–11 接入，14.01 汇总。
  - 复用锁定宿主的 [serde_json 1.0.157](https://crates.io/crates/serde_json/1.0.157)，归档摘要与宿主一致。仅作测试宿主的静态开发依赖。四目标传递依赖为 itoa、memchr、serde_core 和 zmij。解析锁文件还含 serde、serde_derive、proc-macro2、quote、syn、unicode-ident，四目标当前未链接。版本和归档 SHA-256 见 [Cargo.lock](Cargo.lock)，原包未改。选 MIT，unicode-ident 还保留 Unicode-3.0。随包含相应库的产物分发[原声明](licenses/)。产品正常依赖和构建依赖未引入 serde_json。
  - [测试脚本](tests/run_replay.py)独立校验结果与清单逐字对应。缺进程时验证 5 条实测失败，SDK 和未接入行为各自记录。修改预期和输入均能触发错误。检查脚本成功只表示回放及状态分类符合预期。两条总验收命令仍各返回 1，内核 61 项、桌面含内核 109 项未验证。
  - Windows 网络盘自动回收旧构建时再次报告 02.03 所记的系统错误 145。按 `cargo clean --dry-run` 核对本项目和链接，只清理本项目对应调试缓存 433.0 MiB、发行缓存 19.5 MiB。重新构建通过。未修改 Cargo，不能排除再次出现。
  - 四目标均用 huacnlee/cargo、Rust 1.100.1 和锁定依赖，格式、Clippy、全特性测试、发行构建、两程序直接导入检查通过。Windows x86_64 为本机，81 项 Rust 工作区测试通过，另用 1.100.0 复测。Proxmox Linux x86_64、Omarchy Linux arm64 和 macOS arm64 各通过 80 项。每个目标另通过 3 项测试宿主单元测试、117 项 Python 测试。全量回放各输出 472 条，16 条通过、456 条未验证，退出 1。已加入四目标 CI，待推送后核对。
  - Windows 输出及临时构建在指定 Z 盘目录。远端按暂存内容及锁文件 SHA-256 校验归档，传输包摘要 `23ac4617738c3080f12744a147111884d0c81df5752d9d30a04b80cbbe02e302`，不含宿主源码。远端只在项目内解包、离线构建并清理。复测后 Mac 和 Proxmox 系统盘分别约余 209 GB 和 185 GB。Omarchy 根分区约余 25 GB，仍未达 100 GB。测试进程挂载系统只读，构建写入独立数据盘，清理后约余 412 GB。
  - 提交 `b94123f` 的[远端 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52505951949) 四个目标均通过。
- [x] 03.03 [L110–115](PRD.md#L110-L115) 核对 LOK-01 至 LOK-12 和独立创作边界。验证三项开发或危险命令的发行拒绝路径。检查旧指令与隐式外部依赖。
  - 2026-12-29。按 [宿主 PRD 的 12 个条款](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/PRD.md#L205-L216)和宿主测试映射第 31 至 42 行编制[五组核对表](tests/replay/lok.tsv)。逐项列义务、局部证据、待接入用例、缺口与桌面检查。关联 15 个局部回放和 37 个待接入用例。12 条桌面验证均未完成。宿主仍缺 `compat/ely-office.json` 和运行轨迹。阻止默认切换。
  - [核对 §5–8](tests/test_replay_authoring.py) 的 44 个产品编号。直接对应 50 个宿主需求编号，含第 199 行共享能力后为 51 个。T13 取注册操作 `comment.insert`。正文、单元格和幻灯片上的批注须分别验证，现有正文用例不能抵扣另外两项。
  - 宿主 SHOW-09 对应 [14 个动画预设](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-lok/src/show/motion.rs#L26-L42)。核对宿主 `apps/ely-show/src/motion.rs` 的添加、修改、排序和删除入口。按 PRD 第 114、333 行将路径、缓动和触发器列为 [6 条独立用例](tests/replay/authoring.tsv)。分别查 SDK 创作与桌面显示、预览、播放、保存、重开及输出。无新增宿主菜单要求。用例均未接入。08.06 核对预设，08.07 复验路径、缓动和触发器。复用 01.03 自制演示与原文案。
  - [发行拒绝回放](crates/eoc-worker/examples/eoc-test-host/refusal.rs)依据锁定宿主 `crates/ely-ipc/src/lib.rs` 第 25 至 46、112 至 125 行和 [WIRE 18 接口表](tests/baseline/wire.csv)。按客户端操作构造 10、44、45 三个请求。只用未安装的宏地址、测试查询名和空载荷。旧指令只进入测试。复用私有启动、传输和帧代码，未新增产品接口。测试代码自主编写，沿用 MIT。
  - PRD 未指定异构帧的错误码。沿用 EOC 协议对非法长度或未知操作号的 `Corrupt` 处理。每项在有效握手、创建会话和空文档之后各发一次完整旧协议帧和一次仅替换操作号的 EOC 控制帧，使用独立进程。检查零回复、诊断和显式退出码 8。带 `--dev` 的启动须在就绪前以 `Unauthorized` 退出。另一个进程保留原文档，继续创建并正常释放。未将超时、崩溃、版本不匹配或缺失程序计为拒绝成功。这里只验证进程协议。文件中宏、外链、缓存、授权与打开后状态归 04.02、04.08 和桌面复验。
  - [源码检查](tests/test_workspace_boundary.py)排除测试模块，检查旧指令、加载入口、进程、服务与测试输入。[Cargo 检查](tests/test_workspace.py)沿实际解析图查别名、构建依赖和开发依赖。[发行检查](scripts/release_imports.py)核验产物类型、调试断言和直接导入。[回放检查](tests/run_replay.py)查工作进程中 ASCII 和 UTF-16LE 特征，在空环境变量下运行两个发行程序。检查范围限于可识别的名称、入口与实际样本。CI 同步执行。
  - huacnlee/cargo、Rust 1.100.1、锁定依赖。四目标格式、Clippy、工作区测试、发行构建、直接导入、回放检查通过。每个目标通过 136 项 Python 测试。Windows x86_64 通过 81 项 Rust 工作区测试和 11 项示例测试。其余目标各 80 和 10 项。示例各含 5 项自身测试，另含复用帧的 5 项，Windows 另复用管道 1 项。Windows 用 1.100.0 复测通过。另测 3 次调试宿主和 3 次发行宿主配调试进程，均正确判失败。
  - 四目标全量回放各 481 条。8 条进程、11 条 SDK 局部断言通过。456 条应用行为及 6 条独立用例未验证，返回 1。两条验收命令分别返回 1，内核 61 项、桌面含内核 109 项未验证。不能按拒绝用例推断完整宿主行为通过。
  - 双会话各建文档并拒绝跨会话关闭后，核对运行映像与回放时工作进程的 SHA-256。按下表用 Windows 模块列表、macOS `lsof -d txt`、Linux `/proc` 取样。每次均未见禁用映像与子进程。未覆盖全时轨迹和 macOS 共享缓存的全部库。正式包与离线轨迹归 14.47 和 §15。

  | 取样目标 | 直接导入 | 取样映像 | 工作进程 SHA-256 |
  | --- | ---: | ---: | --- |
  | Windows x86_64 | 12 | 7 | `419bdb54dec0a321583d2c42312adc2370f09aad5386f974639bef89bbee4b9f` |
  | macOS arm64 | 2 | 2 | `9e2c9363c0aca237eb068d6474328d3fa916842aed8c7d4d7d940439aa144213` |
  | Linux x86_64（Proxmox） | 3 | 4 | `2274eca963e8939024c76ebb73cb24450c861fd1e334596e6921e520df586a83` |
  | Linux arm64（Omarchy） | 2 | 4 | `a89f453e91dd1290e1ff2e3c67b605582c5c451660664f2505ae7917eb083c32` |

  - Windows 构建产物只写 Z 盘。移除临时取样示例和产物，按包核对并用 Cargo 清理 16.9 MiB 发行缓存。重建后工作进程摘要为 `ac5535e087741f3e4e6074fff5b9776d4e2464255b2ae78769017674933a3f5f`，直接导入与回放复测通过。两份制品字节不同，取样只对应表中版本。构建复现归 15.02。Mac、Proxmox 系统盘清理后各余约 206、185 GB。Omarchy 根分区约余 25 GB，未达 100 GB。保持只读，独立数据盘余约 412 GB。远端临时目录已清理。
  - 推送后核对 [8b78a98 的 GitHub Actions](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52510196610)。03.03 四个目标作业均成功。
- [x] 03.04 [L116–121](PRD.md#L116-L121) 实现高精度单位和坐标变换。覆盖全部缩放、旋转、滚动、RTL、冻结、隐藏合并、竖排、图块与命中。往返偏差至多 1 设备像素。实现带版本绘制指令、CPU 基础图块和几何命中。05.04 复验竖排，07.01 复验冻结、隐藏和合并。
  - 固定宿主 [换算](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-lok/src/view/geom.rs#L12-L30)、[镜像窗格](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-lok/src/view/tests/mirror.rs#L33-L80)及[相邻图块对照](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-lok/src/client/tests/seam.rs#L30-L55)作只读行为依据。按 [MS-ODRAWXML](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-odrawxml/f1ca887b-11d5-4cf6-acb1-acc0b4fb5dca) 和 [ST_Angle](https://c-rex.net/samples/ooxml/e1/Part4/OOXML_P4_DOCX_ST_Angle_topic_ID0EXLLNB.html) 独立实现，MIT。无新增第三方依赖。
  - PRD 未指定跨窗格旋转顺序和边界归属。按文档左上闭、右下开。先绕对象中心旋转，再按冻结分界和滚动量投影，RTL 从视口右边起算，最后绕视口中心顺时针旋转。冻结线归滚动区。竖排按实际停靠点定位，等距选书写方向的后一处。字形塑形由 05.04 复验。
  - 文档保留原始整数 EMU。连续投影用双精度，文档坐标绝对值上限 2^52 EMU。兼容接口转整数 twip 时取最近值，半数远离零。默认图块在视口设备原点起算，逐条边取整，末块裁到视口。只在绘制边界采样设备像素，不把取整值写回模型。
  - [视口](crates/eoc-render/src/viewport.rs)同时处理非整数缩放、滚动、旋转、镜像和冻结。兼容 [1,440 twip/英寸、15 twip/逻辑像素和 3,840 twip 默认图块](crates/eoc-render/tests/units.rs)。保留宿主低于 25% 的适页缩放。图块在设备上至少占一像素。兼容坐标落在冻结遮挡区时取同一可见窗格内最近的整数 twip。
  - Windows 复现 35% 缩放时冻结交点从 D3 误落到 D1。逆换算把 228600 EMU 算成 228599.99999999997。现先按设备坐标划分窗格，未旋转时验证分界与两侧相邻浮点值。另复现 37° 逆旋转使交点跨列，以及非有限输入被边界钳制接收。旋转按矩阵运算误差界归属分界，非有限值进入变换前拒绝。[回归](crates/eoc-render/tests/viewport.rs)覆盖 376 档缩放、四档系统比例、双向及旋转交点与两侧。
  - 03.04 首审后在 Windows 复现普通共边错误。300% 缩放、125% 系统比例下，`(80.5, 10.5)` 逆算为 `204469.99999999997` EMU，误选 A1 和左侧矩形。三项回归先失败。正逆换算改为先乘后除。将邻近整数 EMU 边界正投影到同一设备轴，按原设备点所在侧校正逆算结果。网格、矩形和 CPU 共用此变换。覆盖 400 个半像素位置、双向两轴共边与相邻浮点值、分数滚动、冻结、旋转和共边像素颜色。
  - [网格](crates/eoc-render/src/grid.rs)按整数前缀查行列。隐藏行列不占宽高。合并范围命中归锚点，含隐藏锚点和跨四窗格的合并区。不展开覆盖面积。[横竖排](crates/eoc-render/src/caret.rs)使用已排好的非等距边界。重合、逆序和不匹配的边界报错。
  - [指令](crates/eoc-render/src/display.rs)绑定文档版本、计算轮次、外链、布局、资源、视口和独立请求代次。按指定顺序绘制矩形、椭圆与交互层，逆序命中。几何来自快照对象或显式交互范围。越界、外来对象与不支持的对象不替换当前帧。[过期帧](crates/eoc/tests/frame_versions.rs)禁止发布和当前视图命中。旧版图块和快照仍可读。
  - [CPU](crates/eoc-render/src/cpu.rs)检查有效矩形、分配和字节上限。按全局像素中心采样并合成预乘 sRGB RGBA8，返回有效范围、步幅和版本。[九块拼接](crates/eoc/tests/tiles.rs)与整幅逐行逐字节比对。[指针测试](crates/eoc/tests/pointer.rs)核对光标、批注、手柄和旋转图形的命中、颜色、接缝以及不变的模型和布局。
  - [独立测试宿主](crates/eoc-worker/examples/eoc-test-host/)新增 `sdk.cpu_tiles` 和 `sdk.frozen_rtl`。四档比例比较两片与整幅共 4,620,288 字节。检查跨缝命中、移动后旧修订拒绝、B2 冻结滚动后 D3 选区与同修订旧图块拒绝。仅验证进程内 SDK。文档读入、字体塑形、表格编辑、宿主失效轨迹与实际跨屏未验证。GPU、缓存失效和跨进程图块队列见 10.04、10.05、11.03。
  - 远端测试使用 143 份暂存文件与锁定依赖。归档 SHA-256 `79c8c1baec4e73cfd2d75f294a361b7e96bbd85f0bb79e1d7f7e4f122aebae35`。核对 22 个测试程序及两个发行程序的架构。macOS arm64 原生。Linux x86_64 用 Proxmox 虚拟机。远端项目内临时目录已清理。Mac、Proxmox 系统盘各余约 202、185 GB。Omarchy 根分区仍余约 25 GB，未达 100 GB。测试时系统只读，独立数据盘约余 412 GB。
  - 2026-12-29。按 [agents.md](agents.md) 用 huacnlee/cargo 和 Rust 1.100.1 离线执行格式、Clippy、全特性测试、发行构建与直接导入检查。Windows x86_64 工作区 135 项、测试宿主 15 项通过。另用 1.100.0 复测同样通过。四个 Unix 目标各 134 项、14 项通过。宿主测试数含共享帧测试，Windows 另含管道测试。
  - 四个目标各通过 138 项 Python 测试。另用发行配置测试 `eoc` 与 `eoc-render`，各 59 项通过。每个目标 84,224 次设备点往返，含整数 twip 兼容转换的最大欧氏偏差均为 0.348699541 设备像素。四档系统比例为 100%、125%、150%、200%。文档缩放从 25% 到 400%，步长一个百分点。测试使用数值视口，未进行实体多屏验收。
  - 四个目标各回放 483 项，21 项通过、462 项未验证，退出 1。两项新增局部回放均通过。宿主行为 `host.paint.seams`、`host.paint.frozen_rtl` 仍保留未验证。Windows 验收记录检查均退出 1，内核 61 项、桌面含内核 109 项未验证。
  - Windows 产物和临时构建均在 Z 盘。调试构建再次出现 02.03 记录的网络盘清理错误 145。确认对应目录清空后仍存在。用 `cargo clean --dry-run` 核对路径并排除链接，先清理本项目 SDK 调试缓存 74.6 MiB，工作进程旧缓存再报错后清理工作区四包调试缓存 581.5 MiB。重建复测未再报错。未改工具链，后续回收仍可能复现。
  - [388ffec 的 GitHub Actions](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52516782510) 首次有三个目标成功。macOS arm64 未分配到运行器，作业被取消。重跑该作业后四个目标均成功。
- [x] 03.05 [L122–127](PRD.md#L122-L127) 实现空闲进程自检、接管、按需启动和回收。用独立宿主验证内存档、版本冲突、并发、补充与退出。独立包不写登录项。
  - 以 [PRD §3.3](PRD.md#L122-L127)、固定宿主 [PERF-01](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/PRD.md#L736) 和[最近使用记录](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-office/src/resident.rs#L139-L172)为依据。沿用宿主 [1 GiB = 2^30 字节](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-office/src/resident.rs#L14)。宿主代码用小于 8 GiB 作判断，恰好 8 GiB 时按两份 PRD 只保留最近使用的一款。此档无历史或记录指向未装应用时不预留。成功打开后更新最近使用的应用。
  - 约定同一宿主会话共享一个 [IdlePool](crates/eoc-worker/src/resident.rs)。宿主给出物理内存、已装应用和上次使用记录，提交登录、首屏和回收事件。低于 4 GiB 不常驻，超过 8 GiB 每款已装应用至多一个。登录和补充由宿主后台执行。独立启动不建池，不改系统登录项。
  - 每款应用至多保留一个有效的空闲进程启动请求，后台启动按应用串行。一次首屏通知至多预约一次补充。未调度的登录请求可由首屏请求取代。运行中的同版自检可继续。过期请求不能发布就绪、覆盖新请求或删除新请求。打开不取启动锁。只有一次打开能取走同一就绪进程。
  - [子进程](crates/eoc-worker/src/server.rs)核验专用通道与握手后降低空闲线程优先级，执行临时空文档自检并释放，再报告就绪。接管前不开放会话，不建图形设备、计算线程或文档缓存。激活前恢复原调度。空闲进程均为新进程，活动进程退出清除会话，不回到空闲池。
  - [调度实现](crates/eoc-worker/src/priority.rs)复用已有系统依赖。Windows 用 [THREAD_PRIORITY_LOWEST](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setthreadpriority)，macOS 用 [QOS_CLASS_BACKGROUND](https://github.com/apple-oss-distributions/libpthread/blob/main/include/pthread/qos.h)。Linux 用 [SCHED_BATCH](https://man7.org/linux/man-pages/man7/sched.7.html) 降低唤醒优先级，保留 nice 值。此策略不限制 CPU 配额。测试回读进入前、空闲时和恢复后的实际调度。
  - 进程缺失、未就绪、已退出或协商结果不匹配时按需启动。新启动仍须通过版本与能力检查。协议和构建冲突用同一发行文件改变握手字段复现。回收时撤销预约，释放就绪进程并等已开始的自检丢弃结果。内存压力下只按需打开。升级、卸载只撤销对应应用，升级后用新构建初始化。注销回收全部空闲进程。
  - [进程回归](crates/eoc-worker/tests/resident.rs)覆盖三档内存、首屏并发、应用切换、退出、强制结束本次测试子进程、失效会话与回收。Windows 先复现登录预约占住补充位置。修正后旧请求执行返回空，新请求能发布。另定位不匹配进程回收时的 `UnexpectedEof`，原先先关控制通道，现先终止并等待进程再收回通信线程。Windows 发行测试连跑三轮，无传输错误。
  - 03.05 首审后复现登录进程在首屏前退出。9 GiB、仅安装 Doc，先按需打开，再运行登录预约并结束其子进程。直接调用 `first_screen` 原先返回空。预约和就绪查询现共用 [存活检查](crates/eoc-worker/src/resident.rs)。同一次加锁内移除已退出的进程并预约补充，解锁后释放旧进程。两项[回归](crates/eoc-worker/tests/resident.rs)核对未查询 PID 时仍能补充和接管，存活的登录进程继续保留。补充进程退出后，两个首屏同时到达只创建一个任务。四个目标分别用对应的发行测试程序并行运行这两项 100 轮，共 800 次通过，传输错误为 0。重复次数不计入回放条数。
  - 在 Linux x86_64 临时测试中持有标准错误锁，令 Doc 首屏处理已退出的进程。原退出日志在池锁内同步写入，Table 的就绪查询超时 2 秒。[客户端](crates/eoc-worker/src/client.rs)在池锁内用 [try_wait](https://doc.rust-lang.org/std/process/struct.Child.html#method.try_wait) 检查退出状态。退出日志移到锁外回收通信线程后。用 `--nocapture` 重测，标准错误仍被占用时 Table 已返回原 PID。未将临时测试计入下列项数。
  - 2026-12-29。按 [agents.md](agents.md) 用 huacnlee/cargo 和 Rust 1.100.1 离线运行格式、Clippy、全特性测试、发行构建和两个发行程序的直接导入检查。Windows x86_64 工作区 145 项、测试宿主 17 项通过。另用 1.100.0 复测同样通过。macOS arm64、Linux arm64、Proxmox Linux x86_64 各 144 项、16 项通过。工作进程库和两组进程测试用发行配置执行，Windows 每轮 26 项，其余各 25 项通过。四个目标各通过 139 项 Python 测试。
  - 远端核对 147 份暂存文件、18 个锁定依赖及 23 个测试程序架构。复测归档 SHA-256 `132fb318b526f8b6236dec6b0b1f20c8a1818fc9efb57a701079d13c08c247e6`。Windows 构建与缓存只写 Z 盘。远端测试目录已清理。Mac 和 Proxmox 系统盘分别余约 197、185 GB。Omarchy 根分区约余 25 GB，仍未达 100 GB。构建时系统只读，独立数据盘约余 407 GB。
  - Windows 网络盘回收旧构建时再次出现 02.03 所记的错误 145。报错的两个目录检查时均已清空。用 `cargo clean --dry-run` 限定本项目 `eoc-worker`，排除链接后清理 36.2 MiB 发行缓存和 444.7 MiB 调试缓存。重建复测未再报错。未修改工具链，网络盘清理警告可能再次出现。
  - 首审前另用当时的源码按发行配置临时构建取样。父进程先独占样本文件并核对第二次独占失败。登录预启动与首屏补充后，父进程释放文件时均可立即重新独占。Windows 用不共享方式打开，Unix 用独占锁。核对接管前后 PID、补充 PID 和两个进程退出状态。取样程序、文件及远端构建目录用后删除。
  - Windows 用 `Get-Process` 核对握手前、空闲、补充、接管后均为四线程，各次取样均在等待。主线程从 Normal 降到 Lowest，接管恢复 Normal。Linux 两种架构从 `/proc` 查得各一个线程，调度从 BATCH 恢复 OTHER。macOS 用 `ps -M` 查得一个线程。空闲时主线程阻塞读取控制帧。模块、映射和 `lsof` 取样未见所查图形库。取样不覆盖全时轨迹。
  - [独立测试宿主](crates/eoc-worker/examples/eoc-test-host/resident.rs)新增 `process.resident_policy`、`process.resident_adoption` 和 `process.resident_retirement`。四目标各回放 486 项，24 项通过，462 项未验证，退出 1。取各自一次接管回放的纳秒数。启动计至自检握手完成，接管计至应答，补充包含建通道与启动。未计入 §12 成绩。

  | 目标 | 空闲启动 | 接管 | 补充总耗时 | 登录未完成时按需启动 |
  | --- | ---: | ---: | ---: | ---: |
  | Windows x86_64 | 89375200 | 119400 | 70912400 | 137873000 |
  | macOS arm64 | 1805417 | 26125 | 2046750 | 1652584 |
  | Linux x86_64 | 1121487 | 91260 | 1798610 | 1144813 |
  | Linux arm64 | 930749 | 137026 | 431339 | 585135 |

  - 桌面登录任务、跨应用进程交接、实体首屏、系统通知和安装器未联测。保留 `host.start.takeover` 未验证，14.18 按 A17 复验。Windows 验收记录检查均退出 1，内核 61 项、桌面含内核 109 项未验证。
- [x] 03.06 [L128–133](PRD.md#L128-L133) 实现每实例单活动进程、多文档独立队列、受限批处理、代次失效及进程外索引。验证逐份恢复和连续失败隔离。先实测故障隔离与逐份重建队列，09.06 再以持久化恢复点重放。
  - [03.05 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52526598785) 对应 `63ef298`，四目标均通过。固定宿主的 `crates/ely-office/src/stopped.rs:283` 按标签取恢复记录。`src/recover/reopen.rs:16` 和 `src/recover/index.rs:10` 分开处理恢复和索引。只读核对，未改宿主。
  - [Instance](crates/eoc-worker/src/instance.rs) 每实例从同一宿主会话的空闲池接管或按需启动一个活动进程。每份文档独占会话和队列。以宿主键保存最后确认的写入、内存快照、历史位置和待恢复次序。工作进程内的 `Document` 是权威模型。关闭一份只释放对应会话并返回其未发请求。进程退出撤销该代次的所有绑定，列出受影响会话和作废的票据。未确认写入返回 `CommitUnknown`，不自动重发。
  - [模型恢复](crates/eoc-model/src/document.rs) 用已确认的有序对象、当前长度和修订生成共享前缀，原子发布当前内容与撤销、重做历史。校验总数、游标、最小修订和奇偶性。仅允许恢复至全新空文档。分叉时移除原重做分支。恢复失败不发布部分内容。每次只取一份恢复，其他已恢复的文档可以编辑。
  - 假设。PRD 和固定宿主未规定连续次数和本通道额度。两次归因于同一份文档的连续退出触发隔离。工作进程在请求交换或该份恢复期间退出时，先排其他会话。无在途操作时退出不归因。恢复成功中断连续恢复失败。普通请求成功清除该份的失败记录。隔离后须显式重试。
  - 当前命令使用已有公式原子插入、撤销、重做和查询。每份文档至多排队 32 项，按文档轮转。一项原子 1 至 256 字节 UTF-8，最多 256 个。握手和控制帧分别为 93、54 字节，最大快照帧 66,114 字节。独立批处理在进程内限制为一个会话、一份文档、16 个原子和 64 次成功修改。关闭不重置额度，不接受接管或恢复。其他格式和对象随 §4–8 接入。系统权限与资源总额按 §10–11 验证。
  - [进程实测](crates/eoc-worker/tests/instance.rs)覆盖接管后打开 100 份文档、排队 99 项未发修改、终止进程、另一实例继续编辑和逐份恢复。另测满队列、空历史、过期修订、跨会话拒绝、最大快照、撤销后分叉、连续和间隔退出、手动恢复及批处理上限。
  - [独立测试宿主](crates/eoc-worker/examples/eoc-test-host/instance.rs)新增 `process.instance_queues`、`process.instance_recovery`、`process.instance_isolation`、`process.instance_batch`。四目标各 490 项，28 项通过、462 项未验证，整批退出 1。恢复场景在进程退出后逐份核对 100 个会话，取消 100 条待发撤销，恢复 100 份已确认内容。损坏修订不影响同一进程中另一份恢复。实测范围为自建空文档和公式原子。未实测完整 X1、磁盘保存、旧恢复点、文件指纹和桌面进程接入。09.06、14.23 再核对。
  - 2026-12-29。按 [agents.md](agents.md) 用 huacnlee/cargo 0.103.0-6 和 Rust 1.100.1。四目标通过格式、Clippy、全特性测试、发行构建、直接导入检查和 Python 各 140 项。Windows x86_64 用 1.100.1 和 1.100.0 分别通过工作区 167 项、测试宿主 19 项。发行配置连续三轮各通过 45 项。macOS arm64、Linux arm64 和 Proxmox Linux x86_64 各通过工作区 166 项、测试宿主 18 项、发行配置 44 项。发行测试为工作进程库、通信、预启动及应用实例。
  - 远端核对 152 份暂存文件、18 个锁定依赖、每个目标 24 个测试程序架构。传输包 SHA-256 `4c920227ef4c6988240d5b7c0040fb0afe144081b6bd1eea6fd796e4210db4f3`。远端临时目录已清除。Mac、Proxmox 系统盘各余约 201、185 GB。Omarchy 根分区仍余约 25 GB，未达 100 GB。测试时系统只读，写独立数据盘，清理后余约 403 GB。Windows 构建输出在指定 Z 盘。验收记录检查退出 1，内核 61 项、桌面含内核 109 项未验证。
  - 上述通过数均取自首次 Clippy 失败后的完整运行。代码和测试树 `b35dbf63`，记录树 `19259b68` 仅增加本项的 TASKS.md 和 agents.md 变更。此后只补充本条核查记录。Windows 各组多出的 1 项均为 [private_pair_is_duplex_and_exclusive](crates/eoc-worker/src/windows.rs#L162)。发布测试与工作区共用该测试，独立测试宿主也编译同一文件。
  - Windows 网络盘上本项运行 Clippy 3 次，首次 `cargo clippy --workspace --frozen --all-features --all-targets --target x86_64-pc-windows-msvc -- -D warnings` 报 `failed to write .../eoc-model/ad19ac24d9cf08ed/out/libeoc_model-ad19ac24d9cf08ed.rmeta: Access is denied. (os error 5)`，退出 101。该次未运行后续测试。Z 盘余约 3.8 TB。进程检查未见其他本项目构建。现场仅见 .d，未核实报错前目标是否存在。未改权限、清理缓存或切换路径。加 `-v` 重跑在原位生成 204945 字节的 .rmeta。全量复测也通过。
  - [rustc 元数据写入](https://github.com/rust-lang/rust/blob/20ddd01716a87c0fcf06ae4752d85a4abc15bcdf/compiler/rustc_metadata/src/fs.rs#L83-L89)定位到[改名](https://github.com/rust-lang/rust/blob/20ddd01716a87c0fcf06ae4752d85a4abc15bcdf/library/std/src/sys/fs/windows.rs#L1305-L1375)。用同盘独立目录内的副本做 `os.replace` 对照。目标不存在、已有且关闭、关闭后删除各成功 10 次。只读占用、允许共享删除但仍打开、删除后句柄未释放各返回错误 5 共 30 次。关闭句柄后均成功。目录已清除，原件字节不变。未捕获首次失败时的共享端句柄，根因信息不足。未在 EOC 中加入重试。CI 的 Z 盘映射到运行器本地工作区，不能排除网络盘再次发生此错误。
  - 另记 Python 3.14.8 诊断目录问题。Z 盘下 `TemporaryDirectory` 调用 `mkdir(0o700)` 报 WinError 5，未遗留目录。默认权限建目录成功。原因未确定，不能据此推断编译失败的原因。[Python 验收测试](tests/test_acceptance.py#L20)在项目 tests 下创建临时目录，未覆盖网络盘默认临时目录。

## 4. 文件格式与保真要求

- [x] 04.01 [L134–144](PRD.md#L134-L144) 建立 specs/coverage.toml（含 L149 规范依据）。核对 23 种输入、输出、对象与动作。记录规范版本、扩展、行为差异及用例。
  - [03.06 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52531921256) 对应 `bf1e9f1`，四目标均通过。只读核对固定宿主的 `PRD.md:226,245–253,261,278–280,289,299,317`、`apps/ely-show/src/keep.rs:46,343,347` 与 `keep/package.rs:14`。宿主默认新建 DOCX、XLSX、PPTX。只在 PPTX、ODP 登记 ElyShow 版本 1 的 ZIP 尾注释。
  - [格式矩阵](specs/coverage.toml)登记 23 种输入、12 组配置、48 个输入与配置组合。完整读写 6 种，导入另存 14 种，含宏只读 3 种。8 类输出对应 14 个应用与输出组合。含宏格式的确认去宏另记在 `case.macro`、`clean` 和 `recursive`。35 组输入规则覆盖 96 类对象、62 种动作、2,568 个不重复的格式、对象和动作组合。四级分别为可编辑 1,344、保留 155、只读 148、拒绝 921。输入和输出关联 60 个 PRD 编号和 13 个 §3 回放编号。
  - 矩阵记录最低要求。原格式往返保留 OOXML 一致性类别、ODF 版本与扩展。对象规则适用于实际存在、语义可识别的内容。未知对象、未支持的线程操作、依赖未明和权限限制另查。按受影响对象取最严格的限制。输出的 `editable` 表示能编码选定内容，不授权原件回写，也不承诺反向导入。导入后在新文档编辑。模板无目标路径。PPSX 先放映，显式进入编辑。假设 `new_native` 可选同应用两种主格式。去宏副本未指定目标，先取对应的不含宏 OOXML 新文件，无法证明清理完整时拒绝。04.08 核实各格式签名、触发和嵌套关系。
  - 45 项来源、103 组条款。记录 [ECMA-376 第五版](https://ecma-international.org/publications-and-standards/standards/ecma-376/)、ISO/IEC 29500 各分册及微软扩展。区分 2026 年版[第 1 册](https://www.iso.org/standard/85626.html)、[第 4 册](https://www.iso.org/standard/85627.html)和 [MS-OI29500](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/) 25.0 采用的 2016 年条号。按原文核对 MS-DOCX 兼容模式、[MS-XLSX 31.0](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/2c5dee00-eff2-4b22-92b6-0738acd4475e)的线程批注和动态数组、[MS-PPTX 25.0](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-pptx/efd8bb2d-d888-4e2e-af25-cad476730c9f)的媒体。另列旧二进制、RTF、宏、文本和输出规范。IANA 的 TSV 注册无版号，按原文摘要锁定。导入选项另按 T10、T11 核对。
  - 按 [OASIS ODF](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html) 分列容器、文档和 OpenFormula。1.2 分别为第 3、1、2 册，1.3 和 1.4 分别为第 2、3、4 册。新建 ODF 默认 1.4 标准版。[1.4 Extended](https://help.libreoffice.org/latest/en-US/text/shared/00/00000021.html) 不能单凭 `office:version="1.4"` 判断。公开样本 `MG262-MathGuide.odt` 的内容和清单均为 1.4，记录实际使用的 `loext` 元素与属性。完整扩展集合信息不足。未引入样本或上游源码。
  - [三组差异](tests/test_format_differences.py)按 MS-OI29500 记录 LTSC 2024 的应用、模式、来源及复现文件。Word 模式 15 比较 31,680 和 31,681 twip 页宽，Excel 比较 31 和 32 字符表名，PowerPoint 比较显式 9,144,000 × 6,858,000 EMU 和缺省页尺寸。每组只有一个 XML 部件的一个变量不同。[生成器](tests/make_scenarios.py)实写 14 份并核对摘要。原 8 份与 `bf1e9f1` 逐字节相同。第二次运行拒绝已有目录，字节和修改时间未变。已删除生成件。
  - 另用 .NET XmlSchemaSet 在内存编译 29 份 XSD，关闭 DTD 和外部解析。取 ECMA-376 第 4 册 Transitional 的 26 份、第 2 册的内容类型与关系两份及 [W3C xml.xsd](https://www.w3.org/2009/01/xml.xsd)。新增 6 个包的 18 份内容、18 份关系和 6 份内容类型均通过。分别插入无效子元素，42 份均被拒绝。另对矩阵注入 23 处独立错误，均触发预期断言。样本结构检查不计 Office 实测。格式读写、往返和应用对照仍未验证，分别按 04.02–04.09、§5–9 和 §13 复验。
  - [离线测试](tests/test_format_coverage.py)使用 Python 3.11 及以上版本的 `tomllib`。CI 加入 24 个格式用例和 [OPC 部件可达性检查](tests/test_scenario_inputs.py)。
  - Windows 首轮在 Z 盘回收旧发行缓存时出现 02.03 的错误 145。工作区通过，发行进程测试返回 0，计数为 17、7、12、9。检查脚本因清理警告退出 1。核对 SDK 六个报错目录已消失，渲染包报错目录为空。首次清理预检只允许目标三元组下的目录，发现工作进程宿主构建脚本的缓存后停止，未删除。第二次用 `cargo clean --release --dry-run --workspace --frozen --target x86_64-pc-windows-msvc -v` 核对本项目四包的目标缓存和工作进程的宿主构建缓存。排除链接和并发构建后仅清理该项目发行缓存 245 个文件、54.1 MiB。未修改 Cargo。
  - 复测时自动回收调试缓存又报错误 145。45 项发行进程测试通过，检查脚本仍因警告退出 1。只读核对 [huacnlee/cargo 0.103.0-6 配置](https://github.com/huacnlee/cargo/blob/v0.103.0-6/crates/cargo-util-config/src/schema.rs#L658-L695)和[容量回收](https://github.com/huacnlee/cargo/blob/v0.103.0-6/src/compiler/build_dir_gc.rs#L614-L653)。默认上限是最近一天最大单次构建的两倍。本项目记录的最大值为 354,102,473 字节，上限 708,204,946 字节。两版编译器与 Clippy 的调试构建目录合计 809,491,885 字节，超过默认上限。保留自动回收和过期规则，只在 Windows 项目构建进程设置 `CARGO_BUILD_GC_MAX_SIZE=1GiB`。
  - 以 `CARGO_BUILD_GC_FREQUENCY=always` 和 `CARGO_LOG=cargo::compiler::build_dir_gc=debug` 核查主动回收。Cargo 清除最后一个报错的空目录，计得 837,148,706 字节，上限 1,073,741,824 字节。回收时间更新，无警告。未改系统和网络盘配置。该设置解决当前构建集合超出默认上限的问题。过期回收仍可能触发 02.03 的持锁删除问题。
  - Mac、Omarchy 和 Proxmox 使用同一传输包。核对 158 份暂存文件及 18 个锁定依赖，归档 SHA-256 `73e747de406c79b757f78c355e2beae4167568ee16198f862fe4cbb4b1762e42`。每个目标核对 24 个 Rust 测试程序的架构。远端临时目录已清理。Mac 和 Proxmox 系统盘分别余约 197、185 GB。Omarchy 根分区仍余约 25 GB，未达 100 GB。测试时根分区只读，只写独立数据盘的项目目录。清理后数据盘余约 397 GB。
  - 2026-12-29。测试树 `3241a731`。用 [agents.md](agents.md) 中的 huacnlee/cargo 0.103.0-6 和 Rust 1.100.1。四个目标均通过格式、Clippy、全特性测试、发行构建、直接导入检查和 164 项 Python 测试。macOS arm64、Linux arm64 和 Proxmox Linux x86_64 各通过工作区 166 项、测试宿主 18 项、发行进程测试 44 项。Windows x86_64 在调整项目容量后用 1.100.1 和 1.100.0 各通过工作区 167 项、测试宿主 19 项。发行进程测试三轮各通过 45 项，通信错误为 0。再次主动回收后项目占用 842,191,113 字节。上述 Windows 复测和回收无警告。四目标各回放 490 项，28 项通过、462 项未验证。Windows 验收记录检查退出 1，内核 61 项、桌面含内核 109 项未验证。
- [x] 04.02 [L145–150](PRD.md#L145-L150) 按六主格式逐一实现空白新建、模型读入、最小内容编辑、重新编码与重开。覆盖 Strict、Transitional、ODF 四版本组，验证模板无路径和含宏只读。每类对象随 §5–8 同步交付编解码与往返。06.01、07.01、07.04、08.01 分别交付导入另存与文本交换，04.08 验证去宏。
  - [`eoc-io`](crates/eoc-io/) 复用 `eoc-model` 的事务、对象 ID、稀疏表格和绘图。增加正文段落。统一模型、编解码和渲染用的 EMU 换算。按根关系读主部件，按工作簿和演示文稿中的关系 ID 定位工作表及幻灯片。按原 XML 范围修改文本。空白演示文稿包含空白页、母版和布局。首个文本框记录位置与尺寸。
  - [SDK](crates/eoc/src/files.rs) 用 `create`、`open`、`open_bytes` 和 `encode` 新建、读取和编码。默认新建 DOCX、XLSX、PPTX。PRD 未指定新建 OOXML 的类别，沿用现有样本的 Transitional。可显式选择 Strict。ODF 默认 1.4 标准版。1.2、1.3、1.4 按正文和清单核对。1.4 在正文或样式中声明 [loext](specs/coverage.toml#L806) 时按 Extended 记录。检测命名空间 URI，不依赖前缀。未声明该命名空间的 1.4 缺少 Extended 证据。空白 Extended 文件显式声明该命名空间。
  - [文件测试](crates/eoc/tests/inputs.rs) 覆盖 18 组主格式与配置。每组新建、空白重开、首次写入、撤销重做、从文件再编辑、按原件和新文件编码、重开核对模型。快照可独立编码。错误输入保持原文件字节、文件位置和已开文档版本。模板打开不绑定原件，另存时更新主文档类型或两处 ODF 媒体类型。6 组 OOXML 和 9 组标准 ODF 模板另存并重开。另测三个 ODF 模板各自只在正文或样式含扩展属性，重开仍为 Extended，属性原文不变。
  - DOCM、XLSM、PPTM 仅声明含宏主类型也只读。模型在执行编辑闭包前拒绝写入。测试拒绝历史操作、恢复插入、标记保存和两个编码目标。无法表达的样式、公式单元格覆盖及跨越书签的整段替换返回错误。SDK 不接收任意写入路径。编码成功只产生字节，不改保存点。04.03 做版本绑定和按需加载，04.04–04.09 做操作判定、完整保真、转换及权限。各类对象在 §5–8 实现，§9 验证宿主或 CLI 存储层的落盘提交。
  - 复用宿主锁定版本 `zip` 9.8.2 和 `roxmltree` 0.21.1。ZIP 启用 Stored 和 Deflate，拒绝符号链接和不合法部件路径。XML 禁用 DTD。当前内存路径按压缩包及解压后各 256 MiB、65,535 个条目、单份 XML 200 万节点和 ODF 段落内嵌深度 128 限制。超限返回错误。后续按 §10 和 §12–13 复验资源预算。新增 25 个锁定包，核对归档摘要。26 份[许可与声明](licenses/)均与对应归档逐字节一致。仅 `zlib-rs` 许可首行原有一个尾空格。按原件保留，Git 仅对该文件关闭行末空格检查。
  - Windows 使用 SDK 实写 87 个包。18 组各含空白、首次编辑、再次编辑、含空白符和 Unicode 的输入，另含 15 个模板另存结果。按 [ECMA-376](https://ecma-international.org/publications-and-standards/standards/ecma-376/) 第 1、2、4 册核对 Strict、OPC、Transitional。按 [OASIS ODF](https://docs.oasis-open.org/office/) 各版本 RNG 核对文档和清单。lxml 6.2.1 编译第 1 册 `wml.xsd` 时拒绝 `beforeAutospacing` 等默认值。保留原规范，用同册 RELAX NG Compact 和 Jing 20241231 核对 5 份 Strict 正文。其余 330 份用 XSD 或 RNG 验证。
  - 首次校验 6 个 XLSX 失败。两类 SpreadsheetML 的 `t` 用简单类型 `ST_Xstring`。[Excel 的 xml:space](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/82ad64a7-401b-4f34-9319-3600b16b2791) 是应用扩展。新建文本不添加该属性。保留已有空白指令，在有首尾空白时将已有 default 改为 preserve。按 [MS-OI29500 §2.1.1747](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/d34ae755-c53f-4a44-a363-c6dd3ee018a4) 区分制表、换行、回车与字面转义序列。复验 196 个 OOXML 和 139 个 ODF 部件均通过。各插入一个非法元素，335 份均被拒绝。Excel 实际空白显示仍未验证。
  - 另读 [14 份已有样本](tests/make_scenarios.py)，做局部修改后重开，核对每个模型对象。7 份 DOCX、4 份 XLSX、3 份 PPTX 各只改动一个预期部件。107 个其余部件含 3 个二进制部件逐字节不变。ZIP 尾注释不变。含书签样本先验证破坏性替换被拒绝，再撤销并修改单个文本片段。独立模式校验和样本往返不计应用对照。
  - Windows 初次增量测试 32 项通过，退出 0，但 [rustc 完成增量编译时](https://github.com/rust-lang/rust/blob/20ddd01716a87c0fcf06ae4752d85a4abc15bcdf/compiler/rustc_incremental/src/persist/fs.rs#L317-L358) 在 Z 盘目录改名报错误 5。工作目录有 256 个对象文件和 3 个缓存文件，无 rmeta。独立目录用 259 个文件复测改名。不主动持有文件时 5 次有 2 次失败，打开子文件时 5 次均失败，关闭后 5 次均成功。服务端持有者信息不足。未证明与 03.06 的 rmeta 改名失败或 Cargo 回收有关。
  - 仅在 Windows Z 盘项目构建设置 `CARGO_INCREMENTAL=0` 规避目录改名，未修复共享盘问题。核对 `cargo test -vv` 中 `eoc_io` 无增量参数，新测试产物旁无增量目录。增加编解码依赖后项目已用 1,009,396,120 字节。两版编译器和发行构建共用上限改为 2 GiB，仍保留自动回收。
  - 2026-12-29。测试树 `23f61496`。用 [agents.md](agents.md) 中的 huacnlee/cargo 0.103.0-6 和 Rust 1.100.1。远端归档含 205 份暂存文件、43 个锁定依赖及对应索引，SHA-256 `6d7ad63d8537f3bd4cdfd45712e4ede7a7abfa2c7d0ee9ed985b0ce1b9c10a6b`。四个目标各核对 26 个 Rust 测试程序的架构。格式、Clippy、全特性测试、发行构建、直接导入检查和 164 项 Python 测试均通过。
  - Windows x86_64 用 1.100.1 和 1.100.0 各通过 210 项工作区测试、19 项测试宿主测试。发行进程测试三轮各 45 项通过，通信错误为 0。主动回收后项目占用 1,561,745,489 字节，低于 2 GiB。上述复测无警告和增量目录改名提示。macOS arm64、Omarchy Linux arm64、Proxmox Linux x86_64 各通过工作区 209 项、测试宿主 18 项、发行进程测试 44 项。四个目标各回放 490 项，28 项通过、462 项未验证。Windows 验收记录检查退出 1，内核 61 项、桌面含内核 109 项未验证。
  - 远端测试目录已清理。Mac、Proxmox 系统盘分别余约 213、185 GB。Omarchy 根分区余约 25 GB，仍未达 100 GB。测试期间根分区只读，独立数据盘余约 389 GB。Windows 递归清理被拒，按路径和 SHA-256 核对后逐文件清理 394 份本次验证临时文件及其空目录。
  - 04.02 首轮退回。先在 Windows 用 `cargo test --frozen --target x86_64-pc-windows-msvc -p eoc --test inputs -- xlsx_escape_boundary odf_local_extension` 复现两项失败。XLSX 的 `_x0041` 后接回车，编码回车时生成的下划线补齐前一个转义，重开读到 `Ax000D_`。ODT 的唯一扩展声明在 `text:s` 上，替换段落后空格元素重建，1.4 Extended 降为标准 1.4。
  - [XLSX 字符编码](crates/eoc-io/src/sheet/strings.rs) 检查下一个字符编码后是否产生前导下划线。在此边界转义原字面量的首个下划线。分 256 组核对 65,536 个四位十六进制前缀接回车的编码及读回结果。另核对 32 个控制字符、U+FFFE、U+FFFF、未完成序列和 32,767 字符边界。Strict、Transitional 均复测含代理项字面量的工作簿。
  - [ODF 编码](crates/eoc-io/src/odf.rs) 在局部编辑移除正文最后一处 `loext` 声明时保留其 URI。将声明放到根元素，优先沿用原前缀，已有绑定保持不变。ODT、ODS、ODP 均验证空格替换、无空格替换和清空。另测删除整个段落、默认命名空间、前缀冲突和存在其他扩展声明的情形。两项原例及新增回归均通过。
  - Proxmox 另用 Python 3.11.2 和种子 402 生成 4,096 条含转义文本、XML 特殊字符、控制字符和 Unicode 的记录。SDK 写入两类 XLSX，重开并反序替换。用 Python ZipFile、ElementTree 和独立的单遍转义解码检查首写及再写，16,384 个单元格地址及原文全部相符。另核对三类 ODF 的扩展声明从局部空格元素移到正文根元素。版本均为 1.4，其他部件不变。临时输入、程序及产物已清理。
  - 复测树 `66ae469e`，远端归档 SHA-256 `4b5a85e99692886aa16009acb58273d4a09efd12d4b48d4fe1cbc25b494633e5`。四个目标各通过 35 项编解码单测、12 项 SDK 文件测试、164 项 Python 测试、格式、Clippy、发行构建及直接导入检查。Windows 1.100.1 和 1.100.0 各通过工作区 214 项、测试宿主 19 项。三轮发行进程测试各 45 项通过，通信错误为 0。回收后项目占用 1,564,300,715 字节。Mac arm64、Omarchy、Proxmox 各通过工作区 213 项、测试宿主 18 项、发行进程 44 项。远端临时目录已清理，Omarchy 根分区仍余约 25 GB。各目标回放 28 项通过、462 项未验证。Windows 内核 61 项、桌面含内核 109 项验收记录仍未验证。
- [x] 04.03 [L151–154](PRD.md#L151-L154) 实现容器和根关系探测、显式修复副本、版本绑定索引、按需加载与进度。验证源替换和迟到加载。
  - 前项 `a8f8a507` 的 [CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52552422411) 首次有三个目标通过。macOS arm64 因托管运行器容量不足取消，未执行步骤。仅重跑该任务后四个目标均通过。
  - [探测](crates/eoc-io/src/probe.rs)和完整、分批打开共用类型判断。按 [ECMA-376 第 2 部分](https://ecma-international.org/publications-and-standards/standards/ecma-376/) 核对包级关系、主部件类型、命名空间和类别。按 [ODF 1.4 第 2 部分](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part2-packages/OpenDocument-v1.4-os-part2-packages.html) 核对首个未压缩的 `mimetype`、清单、正文与版本。检测到混合容器、相互矛盾的标识或无效根关系时失败。可选扩展名只影响冲突标记。探测不证明所有部件可读。
  - PRD 未列可修复的损坏类型。[显式修复](crates/eoc-io/src/repair.rs)只重建有唯一依据的缺项。OOXML 用唯一主类型及正文命名空间恢复包级 `officeDocument` 关系，保留已有关系。ODF 从清单根条目恢复 `mimetype`。副本完整重开后才返回新字节和逐项清单。拒绝推断多候选、覆盖已有目标或修复检测到的含宏、签名包。普通打开不触发修复。仅传入原件字节，不传入写入路径。
  - [部件索引](crates/eoc-io/src/parts.rs)持有不可变压缩包快照。沿用 256 MiB 包大小与累计展开限制。先核对 ZIP 头、条目路径和声明长度。按需解压，核对实际长度与 CRC。并发请求共享同一部件的结果。失败保留错误。`check_source` 比较调用方重新取得的授权句柄与快照。原件编码还核对初始借用句柄。两者均恢复文件位置。路径替换后旧句柄可能仍有效，§9 提交前还须核验当前目标身份。
  - [分批加载](crates/eoc-io/src/loading.rs)由调用方指定首批和后续批次的正文数量。当前单位为顶层段落、整张工作表或一页幻灯片。一个 XML 部件需解析整棵树，仅将选中范围读入模型。关系索引、主 XML 与类型判断所需样式先读。按选择范围读取共享字符串、工作表绘图、版式、母版、主题及本地图片。视频和嵌入包可单独请求。未请求的部件在编码时也须通过校验。完整打开保留逐部件检查。
  - `load_progress` 分列已发布正文和已读部件。演示页数按页序列确定。正文未齐时搜索、适用的公式和未完成的页数计算报告进度。兼容性另计未读部件。依赖读完仍待检查的项目标 `Pending`。本项不以加载完成代替 §5–8 排版、搜索、计算、完整对象和兼容性验收。首屏指已选正文及所需部件可交互，尚未验证桌面首帧时延。
  - [发布](crates/eoc-model/src/document/loader.rs)只合并新到对象。原始模型、当前内容、保存点、撤销和重做历史保持同一批新 ID。推进资源版本，清除过期计算结果。保留用户修订、已提交编辑和修改状态。关闭后、跨文档和重复发布均失败。正文未齐或快照早于最后一批时拒绝编码。04.04 继续核验操作影响范围与传递依赖。
  - [文件测试](crates/eoc/tests/inputs.rs)覆盖改写同长文件、截断、改名替换、竞争批次、迟到损坏、首屏图片和延迟读取媒体。[分批重开](crates/eoc/tests/progressive.rs)覆盖空段、空页、文件顺序与页序不同、提前编辑和撤销重做。首测 PPTX 样本生成器替换 `y` 时误改 `cy`，高度从 360000 变为 1080000 EMU。限定属性名后按原高度断言复测通过。
  - Proxmox 独立生成 14 份既有场景包。首批取 1 个单位，后续每批最多 7 个。逐对象核对分批与完整打开。合同首批读取 5/9 个部件，分析表 11/19，演示 15/20。删除每份包的 `_rels/.rels` 后，普通打开均失败，显式修复各返回 1 条记录。用 Python `zipfile` 和 `ElementTree` 独立核对未编辑另存的 121 个部件、修复保留的 107 个部件、14 个主目标和 28 份 ZIP 注释，全部相符。
  - 另用两类 DOCX、四类 ODT 各 128 段，首批 1 段，后续 19 批。每批先准备数据，再编辑当前末段并撤销，发布后重做。最后逐次全撤销、全重做并重开。每份用户修订为 95，资源版本为 19。独立解析 ZIP 和 XML，768 段原文与预期相符，含 114 段提前编辑。临时程序、样本和构建目录已清理。
  - 补测同一文档并发读源。Proxmox 三个线程同时核对原件、编码原件和读取未加载部件。原件未变，两次核对因移动同一游标误报 `SourceChanged`。仓库回归用例修复前报 `UnexpectedEof`。[Windows 的带偏移读取也会移动游标](https://doc.rust-lang.org/std/os/windows/fs/trait.FileExt.html#tymethod.seek_read)。按文档串行核对借用句柄，快照解压和编码不持锁。修复后并发回归连续 32 轮通过。原例重测读回 1,500,000 字节，原件不变，文件位置仍为 11。不同文档和独立探测不共用此锁。
  - 实测树 `aebc32a5`。远端归档 SHA-256 `106c05e7d948c1eee29435e69bd0cd4efa61831897faf5300f8c33f708ad1cc9`。四目标均用 huacnlee/cargo 离线复核 30 个测试程序的架构。格式与 Clippy 通过。Windows x86_64 的 Rust 1.100.1 和 1.100.0 各通过工作区 257 项、测试宿主 19 项。macOS arm64、Omarchy arm64 和 Proxmox x86_64 的 1.100.1 各通过工作区 256 项、测试宿主 18 项。新增 Rust 测试 43 项。
  - 四目标各通过 164 项 Python 测试、发行构建与直接导入检查。发行进程测试在 macOS 和 Linux 各目标通过 44 项。Windows 三轮各通过 45 项，通信错误为 0。Windows Z 盘项目构建目录经 Cargo 检查占用 1,752,485,066 字节。沿用禁用增量编译的设置，未认定共享盘改名故障已修复。远端临时目录已清理。Mac 余约 212 GB，Proxmox 余约 185 GB。Omarchy 独立数据盘余约 376 GB，根分区仍余约 25 GB。四个目标各回放 490 项，28 项通过，462 项未验证。Windows 内核 61 项、桌面含内核 109 项验收记录仍未验证。
  - 首轮退回两处。回归树 `d11469a6` 上 4 个新测试全部复现。根关系以 `/.`、`/x/..` 结束时，原实现删掉末尾目录语义。按 [RFC 3986 §5.2.4](https://www.rfc-editor.org/rfc/rfc3986.html#section-5.2.4) 区分文件和目录。[内部关系](crates/eoc-io/src/opc/relationship.rs)与本地图片拒绝目录目标。中间的 `.` 和合法的 `..` 仍可解析。
  - ODP 首屏原先将缺失的 `styles.xml` 当成已加载。按 [ODF 包清单](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part2-packages/OpenDocument-v1.4-os-part2-packages.html) 核对样式部件是否存在、唯一登记和媒体类型。按 [§19.390](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html) 核对加载的样式根元素和 `office:version`。按 [ODF 模式](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/schemas/OpenDocument-v1.4-schema-rng.html) 解析本批页面的母版与页面布局引用。只读取本批母版引用的图片。正文自带自动样式且不引用母版时无需外部样式文件。
  - Proxmox 用 Python `zipfile` 独立制作 240 份 DOCX 和 80 份 ODP。对照 `urllib.parse.urljoin` 判定 Strict 和 Transitional 根关系。216 份在探测时拒绝，另有 40 份验证首批和完整打开均失败。16 份在第二页缺母版、布局或图片等情况下拒绝加载。正文进度不变，首屏编辑仍可撤销、重做，禁止编码未加载完的文档。另 48 份按批与完整打开的对象相符，重开后逐字节核对 152 个部件。
  - 修订实测树 `82db263e`。远端归档 SHA-256 `314feaa45c3ca8617dc397f796bdba95c4ebb16f7f39597e1f688452ce0949ac`。新增 7 项 Rust 测试。Proxmox 重跑前述 14 份场景包、6 种分批编辑、读源并发原例和 32 轮回归，结果相符。
  - 四个目标各核验 30 个测试程序的架构，格式、Clippy、164 项 Python 测试、发行构建和直接导入检查均通过。Windows 的 Rust 1.100.1、1.100.0 各通过工作区 264 项、宿主 19 项。macOS arm64、Linux arm64 和 Linux x86_64 各通过工作区 263 项、宿主 18 项。发行进程在 Windows 三轮各通过 45 项，其他目标各通过 44 项。各目标回放 28 项通过、462 项未验证。Windows 内核 61 项、桌面含内核 109 项验收记录仍未验证。
  - Windows 构建使用 Z 盘。Cargo 检查项目构建目录占用 1,765,147,454 字节。远端测试临时目录已清理。Mac 余约 204 GB，Proxmox 余约 194 GB。Omarchy 独立数据盘余约 376 GB，根分区仍余约 25 GB，构建时系统挂载只读。
- [x] 04.04 [L155–164](PRD.md#L155-L164) 实现传递依赖约束、四级能力和并存诊断。验证未知范围禁写、定位、可用操作和保存限制。
  - [模型权限](crates/eoc-model/src/capability.rs)按可编辑、保留、只读、拒绝递增。对象查询检查整体。单元格查询检查局部。事务按实际差异取前后两份模型中最严格的约束。先沿反向引用计算受影响对象，再查它们依赖的目标。按对象 ID 去重，连接线成环时也终止。图表按系列范围核对，合并区按修改前后覆盖的地址核对。样式变更核对受继承影响的对象和单元格。
  - 提交编辑、撤销、重做和计算结果时先校验。拒绝时保留原修订和历史。[分批加载](crates/eoc-model/src/document/loader.rs)把诊断和字体范围并入原始模型、当前快照、保存点和历史。只解除本次已完成的加载限制。提前受理的局部编辑保持不变。加载中禁止改变文档结构、文本框几何、单元格样式和合并范围。整篇检查、计算、编码和确认保存点分别核验条件。
  - [诊断](crates/eoc-model/src/diagnostics.rs)同时记录类型、位置、影响、级别、可执行操作和保存限制。按文档、对象 ID、单元格范围、当前文字或原始部件定位。字节范围左闭右开。可按返回项定位、读取原部件、检查依赖、核对字体覆盖或请求后续正文。宿主按 PRD L498 本地化。日志只记录阶段、修订和结构化错误。
  - PRD 未逐项指定保存策略。缺字、缺字体、失效链接本身不阻止保存。保留项禁止修改其内容或依赖。只读区域允许已验证的无关局部编辑，禁止原格式覆盖和确认保存点。没有明确有损导出请求时，另存也不解除限制。依赖不明时拒绝受影响操作。影响范围无法定位到对象时，拒绝所有编辑。签名与宏分别记录。破损和超限输入沿用明确错误，不生成空白替代文档。
  - [DOCX](crates/eoc-io/src/word/diagnostics.rs)核对[内容锁](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.lockingvalues?view=openxml-3.0.1)、文档设置、整段例外、书签及[超链接关系](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oe376/54a4ddbd-7262-47f3-8c94-56d2a7fd5e55)。[PPTX](crates/eoc-io/src/slides.rs)核对[形状锁](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.shapelocks?view=openxml-3.0.1)、[演示动作](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oe376/7ff3db24-b7b9-4ffe-aa78-3ec47cab2489)与目标。外部目标不联网探测。
  - [XLSX](crates/eoc-io/src/sheet/constraints.rs)按[工作表保护区间](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.protectedrange?view=openxml-3.0.1)和显式解锁样式计算可写范围。按[目标位置](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.hyperlink?view=openxml-3.0.1)核对表名、地址和[工作簿及局部名称](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.definedname?view=openxml-3.0.1)。按[单元格格式](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/68362a4b-5589-4504-b566-e8154dce1de3)和[富文本字体](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.runfont?view=openxml-3.0.1)记录字符范围。
  - 按 [ODF 1.4 第 3 部分](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)核对节、受保护单元格、重复区域、图层、样式和链接。按 [OpenFormula](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part4-formula/OpenDocument-v1.4-os-part4-formula.html) 和 OOXML 表格引用检查已知局部输入。公式输出和可确定的引用范围按保留处理。动态引用、跨表或无法判定的依赖阻止编辑和保存。公式求值留在 §7。
  - 字体按实际声明和宿主提供的字符覆盖核对。文字改动按 UTF-8 边界调整范围。撤销重做恢复相应位置。未解析的主题字体不猜测。系统字体发现、匹配与塑形在 05.04 验证。未完成 04.05 的全部未知部件合并、04.09 的权限和签名专项，未计 A12、A43 或宿主验收通过。
  - [模型测试](crates/eoc-model/tests/capability.rs)核验传递引用、循环、换目标、合并单元格、继承样式、局部计算、历史和末批为空。[SDK 文件测试](crates/eoc/tests/inputs.rs)在同一文件核对五类并存诊断、定位、可用操作、原件与保存点不变、局部编辑和重开。两类 OOXML 均验证保留项不妨碍无关文字编辑。签名和含宏原因可并存。
  - 开发中用 Windows 回归复现四处遗漏。加载期间曾接受文本框位置变更。XLSX 五个无效内部链接未报告。ODS 重复区域和 XLSX 共享字符串未计字体范围开销。改为核对几何、样式、合并跨度和名称作用域，展开时按单元格计入字体范围和名称字节。四项复测通过。
  - 另有四个用例复现对象能力高于编码能力。DOCX 域、图形与表格，ODT 不可重写的段落和表格，PPTX 含多个文字片段的文本框及 ODP 多段文本框均标记保留。编码时仍校验实际差异。DOCX 普通链接可单独改写显示文字，核对目标和其余 XML 未变。四个用例复测通过。
  - Proxmox 用 Python 计算 128 组各 48 个节点的引用传递闭包。逐条比对权限与实际编辑。可编辑 1,055，保留 314，只读 931，拒绝 3,844，全部相符。另做 4,096 组 Unicode 编辑。文字范围首尾相接，边界合法。撤销后字体诊断与编辑前相同。
  - 用 Python 按 96 组区间生成 96 份 XLSX 和 96 份 ODS。前者用可写区间，后者用重复保护单元格。对照逐格展开结果检查 12,288 次查询和事务。允许 9,068 次，拒绝 3,220 次。拒绝时版本不变。允许的编辑均可撤销。
  - 14 份场景文件按首批 1 个单位、后续每批至多 7 个单位打开。对照完整打开，26 个对象的内容和权限、33 条诊断的全部字段相符。12 份编码字节一致，重开诊断一致。`analysis.xlsx` 和 `analysis-no-cache.xlsx` 均因跨表和外部工作簿引用拒绝编码。独立核对 `xl/worksheets/sheet2.xml` 共四个字节范围，均指向对应公式。自制临时程序、样本和构建目录已删除。
  - 实测树 `96d112a0`。远端归档 SHA-256 `45ade667c62f446d499ef801fe0a3dd46f40b653aece6a7296b5849fc43ac2f8`。新增 39 项 Rust 测试。四个目标各用 huacnlee/cargo 离线核对 31 个测试程序的架构，格式、Clippy、164 项 Python 测试、发行构建和直接导入检查均通过。Windows x86_64 的 Rust 1.100.1 和 1.100.0 各通过工作区 303 项、测试宿主 19 项。macOS arm64、Linux arm64 和 Linux x86_64 各通过工作区 302 项、宿主 18 项。发行进程测试 Windows 三轮各通过 45 项，通信错误为 0。其他目标各通过 44 项。
  - 四个目标各回放 490 项，28 项通过、462 项未验证。Windows 内核 61 项、桌面含内核 109 项验收记录仍未验证。远端临时目录已清理。Mac 余约 204 GB，Proxmox 余约 183 GB。Omarchy 数据盘余约 376 GB，根分区仍余约 25 GB。构建期间系统挂载只读。
  - Windows 构建和缓存使用 Z 盘。关闭增量编译。Cargo 检查项目构建目录占用 1,984,663,593 字节，上限 2 GiB。未认定共享盘改名问题已解决。
  - 前项 `006dd00e` 的 [GitHub CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52565729752) 三个目标通过。macOS arm64 两次因托管运行器容量不足取消。仅重跑该作业，送审前仍排队。上述 Mac 结果来自独立机器。
  - 首轮审查发现四项待复现。图表系列引用未纳入合并区。DOCX 的整篇保护未限制例外段外的新增段落。修订文字允许提交但无法编码。跨文字系统替换后，已声明的字体与重开结果不同。
  - 04.04 首轮四项已修复并加回归。[图表](crates/eoc-model/src/changes.rs)按合并跨度核对系列引用、保护区和实际编辑，检查改入改出、覆盖地址、相邻合并及失败回滚。副本与原件的引用、样式、诊断和继承约束分别检查。
  - [DOCX](crates/eoc-io/src/word/diagnostics.rs)把整篇结构保护与可编辑例外分开。覆盖空正文、段尾追加、删除、例外编辑和重开。活动修订文字按段保留。未受影响的链接段可以编辑。[字体](crates/eoc-io/src/word/fonts.rs)保留声明区间，按当前文字的文字系统重新选择。两类 OOXML 均验证跨文字系统替换、局部混排、清空重填、撤销重做与重开。四项等待集中复审。
  - 04.03 的 [CI 第三次运行](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52565729752)已查到四个目标全部通过。
- [x] 04.05 [L165–168](PRD.md#L165-L168) 合并未知 XML、扩展与备用表示。保留包关系、隐藏对象和二进制。验证编辑、重排、复制、删除及锚点丢失。
  - [模型](crates/eoc-model/src/lib.rs)为副本分配独立对象 ID，保留最初来源。复制后分别编辑、重排、删除原件与中间副本，撤销和重做均按各自 ID。已删除的根来源只用于查询和写回锚点。
  - [OOXML 兼容分支](crates/eoc-io/src/xml/mce.rs)按声明选择首个可处理的 Choice，否则取 Fallback 或空。只呈现活动内容。检查未绑定前缀、分支位置、顺序、嵌套和 MustUnderstand。参考 [MC 处理](https://learn.microsoft.com/en-us/office/open-xml/general/introduction-to-markup-compatibility)及 [Choice](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.alternatecontentchoice?view=openxml-3.0.1)。
  - [同步](crates/eoc-io/src/xml/alternate.rs)先重放已修改的活动分支，核对原始字节和祖先锚点，再按结构、旧值、形状标识、关系、单元格地址与类型同步备用分支的文字、数值和必要的空格标记。不能证明两者对应时拒绝编码。未涉及的非同构分支原样保留。
  - [OPC](crates/eoc-io/src/opc/verify.rs)核对内容类型、关系、目标、未涉及的部件和既有断链状态。DOCX 和 ODT 按段落 ID 保留可定位扩展。跨越域、书签、批注、无稳定边界或不能确定复制安全时停止结构写入。独立编辑核对原始引用和标识。
  - XLSX 和 ODS 按表 ID 保留名称、路径、可见性和关系。复制表分配新名称与标识。检查图表、定义名称、透视来源、公式与隐藏表。不能证明入边和出边仍有效则拒绝。依据 [MS-OI29500 §2.1.578](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/ebf12ea5-2bb4-4af5-ab26-563f22d3f895)、[工作表来源](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.worksheetsource?view=openxml-3.0.1)和 [ODF 1.4 第三部分](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)。
  - PPTX 和 ODP 同页文本框按稳定 ID 编辑、重排、复制和删除。保留隐藏属性、样式和无关图层。核对连接线、动画、批注、跨页链接和扩展锚点。结构写入不跨页、不跨不明确的兼容分支。参考 [MS-ODRAWXML](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-odrawxml/145d263b-da8a-4cad-b076-1e51a9d149bf)和 [MS-PPTX](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-pptx/161bc2c9-98fc-46b7-852b-ba7ee77e2e54)。
  - 集成测试发现文本框复制增加链接使用次数会被全页计数拒绝。现按目标文本框与原件或副本来源逐条比对，复制前查目标。测试覆盖复制带外链的隐藏对象、缺少关系、缺少目标、删除最后一次使用和撤销。关系部件不随形状删除。
  - [实际包测试](crates/eoc/tests/inputs/opaque_parts.rs)对六种格式共 18 种原生组合加入二进制和自定义属性。编辑、编码和重开后逐项比对未触及部件的解包字节。支持范围为已接入的段落、工作表和同页文本框。各专项对象随 §5–8 接入后复验。
  - 2026-12-29。04.04 修订和 04.05 合并实测树 `48de3108`。远端包 SHA-256 `5df4ef2e4f1bcd7abdaf3ca8d011e9adc51b1e051d96e8c592e82825a7920928`。四目标均使用 huacnlee/cargo，格式、Clippy、32 个测试程序架构、164 项 Python 测试、发行构建和直接导入检查通过。Windows x86_64 两版 Rust 1.100.1、1.100.0 各通过工作区 376 项、宿主 19 项。发行进程三轮各 45 项通过，通信错误为 0。macOS arm64、Linux arm64、Linux x86_64 各通过工作区 375 项、宿主 18 项、发行进程 44 项。
  - 四目标各回放 490 项，28 项通过、462 项未接入。验收记录未验证，内核缺 61 项、桌面含内核缺 109 项。临时包及远端构建目录已清理。Mac 余约 201 GB，Proxmox 约 181 GB。Omarchy 数据盘约 376 GB，原根分区约 25 GB，构建时系统挂载只读。未执行桌面替换。
- [x] 04.06 [L169–169](PRD.md#L169-L169) 读写 ElyShow ZIP 尾注释，按稳定页 ID 绑定。验证重排撤销、第三方注释、损坏、冲突和容量。08.01 复验真实页面变更与撤销。
  - 依据固定宿主 [keep.rs](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-show/src/keep.rs)、[keep/package.rs](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/apps/ely-show/src/keep/package.rs) 和放映计时模块。标记后为版本 1 的 UTF-8 JSON。页序从 0 开始。配置只存计时设置和计分板来源，运行时工作簿句柄、授权和实时分值不入包。
  - 宿主没有为重复页、重复时钟标识或损坏记录的无损写回定义优先级。采用保守策略。允许打开正文并返回独立检查错误，阻止编码。不得覆盖第三方尾注释。页序和设置不变时保留原字节。未知配置无法安全还原时禁止静默替换。原格式输出仍只产生内存字节，存储提交在 §9 验证。
  - 沿用锁定的 serde_json 1.0.157、serde 1.0.230 及已有许可，启用 derive。用途从测试宿主扩至 eoc-io 的 ElyShow 记录。按包、依赖种类和源码路径核对。未向工作进程增加测试入口或向模型引入序列化依赖。
  - [分页模型](crates/eoc-model/src/slide.rs)给空白页和有对象的页面分配独立 ID。复制对象仍属原页。移动、删除、改配置、分批加载、撤销和重做同时更新对象、计时器索引、历史与保存点。页内修改仍检查受保护对象、结构和依赖。删除最后一页失败。分批加载中禁止改页序或配置。
  - [配置](crates/eoc-io/src/keep.rs)按宿主计时输入限制接收 1 至 86400 秒。时钟 ID 保留 0 和 u64::MAX。重复记录、未知字段或版本、错误类型、非法坐标和无效页序均返回错误。ZIP 上限 65535 字节，含标记及转义。普通尾注释原样保留，新增配置遇到第三方注释会拒绝。目录外多余字节和二次尾记录不允许静默丢弃。正常 ZIP64 和带伪标记的二进制注释单独验证。
  - [PPTX](crates/eoc-io/src/opc/pages.rs)按原始关系和标识移动或删除幻灯片。删除同步清除页的主关系、专属部件、关系文件与声明。保留共享图像、媒体、母版和备注。分节或未处理的入边会阻止不安全的删除。[ODP](crates/eoc-io/src/odf/pages.rs)移动整页 XML，核对书签、链接、动画、放映顺序和其他 XML、RDF 引用。不能证明序号和引用仍有效时拒绝写出。
  - 真实视频样本暴露整页移动误触页内结构限制。按稳定页 ID 比较保留页内的对象顺序，区分源对象和整页。删除页移除所属诊断，撤销时恢复。附带插入、删除或交换页内对象时仍执行原限制。签名或含宏的演示文稿先解析配置再锁定文档，允许预览。仅验证声明与只读约束，未验证签名有效性。
  - [实包](crates/eoc/tests/inputs/slide_settings.rs)覆盖两类 PPTX 与四组 ODP。源句柄原位等长修改、旧快照、配置冲突、损坏尾标记及显式修复均有回归。另独立用场景生成器、Rust SDK、Python ZipFile 和 ElementTree 核对带视频、动画及备注的 20 部件 PPTX。分批加载、移动第二页至首位、撤销、重做和重开通过。页序 256、257 改为 257、256，计时和计分来源随页，余下 19 个部件字节一致。撤销恢复全部部件及原始尾注释。未测试真实放映或联网计分。
  - 2026-12-29。实测树 `ea2c6f43`，新增 46 项 Rust 回归。四目标离线归档 SHA-256 `5f0bb407c85fcd63cd8b7e6e73af47d30f53d90d5d7a6290a6637ba643a05b52`。Linux x86_64 与 arm64 各通过 Rust 工作区 421 项、测试宿主 18 项、发行进程 44 项、Python 166 项。核对 33 个测试程序架构、格式、Clippy、发行导入和依赖树。回放各 490 项，28 项通过，462 项未接入。Windows 和 Mac 其余验证另记。Windows 验收脚本均按预期返回 1，内核缺 61 项，桌面含内核缺 109 项，仍未验证。
  - 前项 `939920d9` 的 [CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52583421294) 三个目标通过，macOS arm64 未分配到托管运行器，已请求重跑该作业。
  - Mac arm64 通过工作区 421 项、测试宿主 18 项、发行进程 44 项、Python 166 项。Windows x86_64 的 Rust 1.100.1、1.100.0 各通过工作区 422 项、宿主 19 项，Python 166 项通过。发行进程三轮各通过 45 项，通信错误为 0。两目标各回放 490 项，通过 28 项，462 项未接入。远端构建目录已清理，Mac 余约 197 GB。上述 [04.04–05 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52583421294) 和 [04.06 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52587039958) 的 macOS arm64 运行器重试后均四项通过。
  - 全部 Windows 功能测试通过后，单独触发 Z 盘 Cargo 缓存回收，再次报 02.03 所记错误 145。失败目录随后为空。用 Cargo 预演核对路径、排除链接后，清理本项目五个包旧调试缓存 10567 个文件，共 2.5 GiB。未改 Cargo，未断定共享盘问题已解决。
- [x] 04.07 [L170–171](PRD.md#L170-L171) 验证无修改原路径免写、另存新文件及逐部件比对。跨格式生成差异，拒绝未确认的有损输出。09.02、09.03 复验真实文件提交。
  - 先区分原路径保存决策与显式序列化。SDK 只返回免写或待写字节，不接受任意输出路径。原件比较存储快照、内容、计算结果与重算状态，仍核对源句柄。另存须重编码。宿主或 CLI 负责排他新建及提交。按 §9 分开复验文件身份、写入中断和保存点。
  - 04.07 的跨格式目标限同应用原生格式及其配置。转换计划绑定不可变快照、源包和目标格式。格式重写本身不计有损。不能保留的对象、样式、部件、隐藏性、公式或类型变化均作为风险逐项报告。默认拒绝有损输出，确认只适用于所查计划。跨格式不提供原件覆盖入口。不推断宏清理、签名或加密降级许可。
  - [SDK](crates/eoc/src/files.rs) 的 prepare_save 只在原路径、完整、授权且源句柄字节一致时考虑免写。编辑、撤销及保存回执比较内容标识和模型内容。另存强制重新组包。[流式校验](crates/eoc-io/src/parts/fidelity.rs)按名称检查 ZIP 本地头、大小、尾注释及解压字节，读至 EOF 校验 CRC。覆盖同长度有效 CRC 替换、坏流、重复项和二进制视频。
  - [模型](crates/eoc-model/src/document/calculation.rs)单列源缓存、计算结果和显式重算标记。计算轮次递增不等于待写入。同修订较晚的结果不被旧回执清除。普通公式的缓存只能经计算发布更新，不能用此权限编辑公式、输入或受保护范围。结果由调用方提交，本项不替代 §7 的求值器或依赖调度。
  - [XLSX](crates/eoc-io/src/sheet/cache.rs) 和 [ODS](crates/eoc-io/src/odf/sheet/cache.rs) 原位更新普通公式的有限数字、布尔、字符串和必要类型，保留原式。XLSX 支持 fullCalcOnLoad。无法表达的空结果、非公式、未知依赖、无法安全定位的共享、矩阵、重复和合并目标及 ODS 的对应标记拒绝写回。
  - [转换计划](crates/eoc-io/src/conversion.rs)按部件、源 XML 字节范围、对象或单元格区域列差异。逐项区分格式改写、丢弃、展平与失去编辑能力。只要存在风险，默认编码返回 ConfirmationRequired。确认编码重开检查类别、版本、对象顺序、文字、工作表名和可见性、合并范围、幻灯片与计时计分绑定。已发布的新缓存按目标快照投影，不读后续结果。当前保留普通段落、稀疏单元格文本与简单文本框，公式转文本、富内容、扩展或媒体等损失显式报告。
  - 2026-12-29 在 Proxmox 上以独立宿主调用 SDK 加载 01.03 的合同、无界面文档、分析工作簿及带视频演示稿。Python 复核原件字节和修改时间。两份 DOCX、PPTX 的原路径免写，强制副本的 9、3、20 个部件和 ZIP 注释逐字节一致。默认有损转换均拒绝，确认后两份 ODT 和一份 ODP 可重开，ODP 两页与 ElyShow 原注释一致。分析工作簿报 UnresolvedDependency，原格式和转换均停止，无输出。仅验证内核，不计桌面浏览、搜索或打印验收。
  - [实际输入](crates/eoc/tests/inputs/save_plan.rs)用纯存储的 ZIP 原件对比强制副本 Deflate 和新文件。[五轮往返](crates/eoc/tests/inputs/opaque_parts.rs)每轮从上一份输出重开、追加内容、另存，对初始包逐件核非正文部件，18 种配置共 90 轮。另测工作表复制重排删除原件后的名称、合并锚点限制、veryHidden 降为隐藏。PPTX 和 ODP 双向 16 组、80 次转换，核页序和记录绑定。
  - 实测树 `b3056f3a`。归档 SHA-256 `b3e5624408aca4d3db2cac7820d010090acbc1a74806d3a0326e1814f97105a3`。Rust 1.100.1，Windows x86_64 工作区 504 项、测试宿主 19 项，Linux x86_64 与 arm64 各通过工作区 503 项、测试宿主 18 项。三目标格式、Clippy 与 Python 166 项通过。两个 Linux 目标各通过发行进程 44 项、制品导入校验通过，回放 28 项通过、462 项未验证。Windows 验收命令返回 1，内核 61 项、桌面含内核 109 项未验证。
  - 首轮远端临时核对脚本沿用上一项的 421 项预期，Linux 两目标与 macOS arm64 实测 503 项后统计报错。已核对 33 个测试程序、新增 82 项，更新临时统计后重新执行。项目测试断言未改。
  - Mac arm64 通过工作区 503 项、测试宿主 18 项、发行进程 44 项、Python 166 项，格式、Clippy、依赖树和直接导入检查通过。回放 28 项通过、462 项未验证。Mac 清理后可用 194839388160 字节。Linux arm64 测试在数据盘，系统盘前后均为 25101127680 字节，仍未达到 100 GB。
  - [04.07 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52593130288) 重排未分配到运行器的 macOS arm64 作业后，四目标通过。
- [x] 04.08 [L172–173](PRD.md#L172-L173) 隔离主动内容与外部链接。验证缓存、授权更新、撤销、递归去宏副本及无法证明完整时拒绝。
  - 按来源授权。宿主在用户确认后为本次打开的文档和外部引用取得授权，授权不能跨文档或跨会话。内核只接收宿主提供的值，从不按 URI 读文件或联网。缓存为空和没有缓存分开。变更通知只返回来源编号和当前版本。内容变更、撤销、重做更新外链版本，拒绝过期写入。分批打开时整篇来源索引待正文完整后提供。
  - PRD 未指定清理预算。暂取嵌套最多 16 层，共享已有 256 MiB 解包预算和 65535 个 ZIP 项限额。逐层核对应用、清单、关系、宏工程、触发、签名、输出和重开。既有脚本仅作数据。遇到不明二进制、不可解析嵌件、活跃引用无法定位和依赖不明均拒绝。清理计划绑定已加载的内容和新文件目标。确认仅对这份清单有效，不授予写原件权限。
  - 首轮临时验证发现 ODF 1.2 探测提前读取未引用的 styles.xml，版本识别改为按原有范围加载。为避免仅存在于母版的事件漏报，公开探测与打开在返回写权限前解析 styles.xml 中的触发。按页引用的资源仍按需加载。宏工程是唯一关系时须删除空关系文件，修正原测试对该文件存在的错误假设。Linux x86_64 复跑 533 项与 Clippy 通过。
  - [外部链接](crates/eoc-io/src/external.rs)使用快照中的缓存层。宿主按引用展示来源、缓存与未解析状态。授权限定到同一来源的单次引用，避免同地址读写串联。用户授权由宿主提供。通知不取回数据。正文对象保留解码基底，以免缓存写回改变源锚点。转换前在内存重读已改的外链值。授权更新会清除计算结果，保存前校验来源、锚点和全部缓存。
  - [工作簿](crates/eoc-io/src/external/sheet.rs)使用带默认命名空间的规范 sheetDataSet，行列有界，保留数值、布尔、字符串、错误及日期类型。ODF 使用 UTF-8 文本节与 TSV 表数据，空值和缺失分开。DOCX 支持单段文字字段、可定位的图片字段，DDE、锁定、动态嵌套和不明结果拒绝刷新。预览更新不会启动链接对象。格式或图像部件共享时分配新关系。SVG 活动元素和外部引用拒绝写入。
  - [清理](crates/eoc-io/src/clean.rs)检查宏部件及声明、签名、触发和嵌套关系。受影响的签名列入变更，未变的独立签名嵌件保留原文。无法解析、不能隔离的公式触发、类型冲突和超限均拒绝。输出后重新拆包复查。只验证内存字节与新文件计划，09.02、09.03 再测真实文件提交和覆盖限制。
  - 01.03 分析工作簿的含缓存与缺缓存样本都定位到 rates.xlsx。前者为 7，后者未解析。通知前后修订均为 0。两份文件均因既有 UnresolvedDependency 拒绝写出，输入字节与修改时间不变。合同、无界面样本及演示副本分别 9、3、20 个部件和尾注释一致。此处未计公式计算或桌面验收。
  - 实测树 `b2d5786b`，含依赖的归档 SHA-256 `a418bb80b9aa59167e2ea319c580231f6462ed1b140749b62b3f02720140ef36`。以 01.03 合同、分析、放映和内嵌分析表的合同构造四份输入。各加一份宏类型声明、工程关系及无执行内容的三字节部件。确认前拒绝，确认后分列 3、3、3、7 项变更。Python 独立拆包核对，合同、表和演示各 9、19、20 个原部件逐字节一致，嵌套表 19 个原部件一致，外层 7 个非索引部件不变，另外两项仅增清理后的嵌件声明和关系。尾注释、原件字节和修改时间不变。未运行宏或访问外部地址。
  - Rust 1.100.1 的格式、Clippy 与工作区实测通过。Windows x86_64 为 594 项、宿主 19 项。Linux x86_64、Linux arm64、Mac arm64 各 593 项、宿主 18 项。两个 Linux 目标各通过发行进程 44 项、依赖树、直接导入检查，回放 28 项通过、462 项未验证。Windows 和两个 Linux 目标各通过 Python 166 项。Windows 验收命令返回 1，内核 61 项、桌面含内核 109 项未验证。Linux arm64 只在数据盘构建，清理前后系统盘均余 25101037568 字节，未达到 100 GB。Windows 最低版本与发行测试、Mac 发行结果另记。
  - 补充实测。Windows x86_64 使用最低 Rust 1.100.0 通过工作区 594 项与测试宿主 19 项，发行进程三轮各 45 项，通信错误 0。Mac arm64 通过发行进程 44 项和 Python 166 项。Windows 与 Mac arm64 直接导入检查通过，回放各 28 项通过、462 项未验证。Mac 清理后余 196058968064 字节。
  - [04.08 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52599339939) 重新安排未分配到运行器的 macOS arm64 作业后，四目标通过。
- [x] 04.09 [L174–175](PRD.md#L174-L175) 落实文档权限、成熟库加密读写、凭据隔离和签名只读。验证保护不降级、失效签名与原件不变。
  - [读写入口](crates/eoc-io/src/encryption.rs)接受宿主提供的 UTF-8 凭据，按会话和来源隔离。缺失、空值、编码错误、验证失败或不支持的封装均拒绝。凭据不进入文档快照、视图、诊断或日志。为加密输出持有的副本随最后一个共享包释放时清零。文件源按密文字节核对，同一正文另行加密也视为外部更改。测试不记录正文或凭据。
  - PRD 未指定可写算法组合。按 [msoffice-crypto 0.1.1](https://docs.rs/msoffice-crypto/0.1.1/msoffice_crypto/) 与 [odf-crypto 0.1.2](https://docs.rs/odf-crypto/0.1.2/odf_crypto/) 已有接口处理。OOXML 采用单密码收件人的 Agile 4.4，要求完整性验证、标准 StrongEncryption 数据空间、AES-CBC 和一致的 SHA-256、384 或 512。ODF 写整包 AES-256-GCM 与 Argon2id，保留相同成本参数。保存重新生成盐值，核对配置并解密复查内包字节。传统 ODF 逐项加密只允许读取，不能复写保护时拒绝编码、转换、去宏和签名副本。算法不支持时不输出明文。
  - 解包与展开沿用 256 MiB 上限。ODF 外层额外部件、非空注释和无法保留的元数据拒绝。加密清单上限 8 MiB、4096 条加密记录，Argon2 内存至多 256 MiB、迭代至多 10 次、并行度至多 16，逐项 PBKDF2 迭代合计至多 1000 万。拒绝跨保护体系转换。模板只在内外 MIME 一起转为同一应用的主格式时允许改变类型，保留文档加密，禁止覆盖模板。
  - 依照 [Word 写入保护](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.writeprotection)、[工作簿共享](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.filesharing)和[演示修改权限](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.presentation.modificationverifier)。打开密码不授予修改权限。建议只读为真时暂按只读打开。强制写入保留和修改验证器按只读处理。工作簿结构锁拒绝增删、复制和移表。单元格权限按[允许区域](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.protectedrange)及合并跨度核验。
  - 修正 04.04 对局部锁定的保存判定。已定位的受保护对象和单元格仍只读，事务核对变更及关联对象。允许未受限内容原格式保存。无归属保护仍阻止保存，外链写入先验权限，转换拒绝移除限定。对照六类文件中未改的所有部件和目标部件中锁定内容，检查混合事务回滚、保存点、撤销重做与重开权限。
  - [签名副本](crates/eoc-io/src/signature.rs)按部件、声明和引用识别，原件只读。存在签名不代表签名有效。未实现证书信任或密码学验签。宿主使用变更清单说明签名移除及索引改写，确认后创建无原路径副本。重新核对文档版本和原件，保留加密、结构锁及未变的嵌件。残缺、冲突、未知归属或无法证明清理完整均拒绝。真实另存提交和桌面提示由 §9、§14 复验。
  - 独立互操作使用两个已锁定库自带的五份公开测试输入及配套合成凭据，仅在本机读取，未复制入库。Windows x86_64 实测 Agile DOCX 与 ODF 1.4 Extended 整包加密 ODT 可重新加密、拒绝无凭据输入并成功重开。两份 ODF 1.2 AES-CBC ODT（含图片及无图片）读取成功且编码返回 `ProtectionRequired`。首轮误将第五份列作受支持版本。独立解密后核得该文件声明 ODF 1.1。明文与密文均返回 `Unsupported`，按 L145 复测通过。该样本不计作 ODF 1.2 以上 Blowfish 成功读取证据。
  - 新增的 71 个依赖使用 Cargo.lock 指定的 crates.io 发布归档。逐项复核归档校验值。74 份许可或声明与发布包逐字节相同，保留原换行和空格。除 subtle 2.6.1 使用 BSD-3-Clause，其他 70 个选用 MIT。当前锁文件含 114 个注册表包。库只启用文档读写和现有功能，不调用办公软件或命令行工具。
  - 首轮依赖检查将 msoffice-crypto 的包名误判为 Office 应用。首轮 Linux 制品检查同时命中 soffice 子串。在 Linux x86_64 独立重建，16 处均为 msoffice_crypto 的 Rust 编译单元名。依赖图核对 crates.io 来源、直接调用包、版本、校验值、库名、链接和功能。制品检查只识别以零分隔的完整编译单元记录，保留命令、动态库和 UTF-16 检查。新增别名、同名库、附加命令和伪造记录的反例。
  - 实测树 `1e22dd48`，含依赖的归档 SHA-256 `a57ac9e188420c257931b9d6b89a81b6835a34cb3e2d676c1a9bcdd9a0a5957b`。Linux x86_64 和 arm64 用 huacnlee/cargo、Rust 1.100.1 运行 `cargo fmt --all --check`、全特性全目标 Clippy 拒绝警告、`cargo test --workspace --frozen --all-features`。两端各 35 个测试程序、633 项通过。独立宿主各 18 项、发行进程各 44 项、Python 各 168 项通过。发行依赖和直接导入核对通过。回放 490 项，28 项通过，462 项未验证。Linux arm64 只在数据盘构建，清理后该盘余 376.2 GB，系统盘仍只有 25.1 GB。
  - Windows x86_64 上 `python -B -X utf8 -m unittest discover -s tests` 通过 168 项。`scripts/check_acceptance.py` 的 core、desktop 分别返回 1，61 和 109 项未验证。Windows 两版编译器及 macOS arm64 在本次提交时仍在运行，另记结果。
  - [公开提交 c020d27 的 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52605472613) 四个目标全部通过。指定 Mac 上 arm64 通过 633 项工作区、18 项宿主、44 项发行进程、168 项 Python、Clippy、格式、制品和回放检查。清理后磁盘余 166.9 GB。Windows x86_64 的 1.100.1 与 1.100.0 各通过 634 项工作区和 19 项独立宿主。发行制品检查通过。两端回放各 28 项通过、462 项未验证。
  - Windows 发行进程前两次各 45 项通过，Cargo 回收旧发行缓存时两次报告 Z 盘错误 145，验证脚本均按警告退出 1。日志核得工作区构建缓存 2,337,308,402 字节，超过 2 GiB。两个报错目录经核对均为空，排除链接与并发项目构建后仅删除对应空目录。将本项目该盘构建进程的自动回收上限改为 3 GiB，保留过期规则。共享盘延迟删除的原因仍信息不足。
  - 仅在 Windows Z 盘构建进程设 `CARGO_BUILD_GC_MAX_SIZE=3GiB` 后，连续三次发行进程测试各通过 45 项。均无回收警告和传输错误。日志显示工作区缓存 2,333,091,812 字节，低于新上限，未执行超限回收。未证实共享盘删除异常已修复。

## 5. 共享编辑能力

- [x] 05.01 [L176–184](PRD.md#L176-L184) ED01–ED03 实现字素锚点、位置单位、按视图输入法、键鼠选择、拖放与格式刷。验证混排、取消及单次提交。05.04 复验塑形后的指针命中。
  - [eoc-text](crates/eoc-text/src/lib.rs) 用 [unicode-segmentation 1.14.0](https://docs.rs/unicode-segmentation/1.14.0/unicode_segmentation/trait.UnicodeSegmentation.html) 实现 [UAX #29](https://www.unicode.org/reports/tr29/) 扩展字素边界与词首。PRD 未指定词移动方式。按逻辑顺序找前后词首，越过标点及空白，无词首时停在对应端点。只接受完整字素的 UTF-8 字节位置、UTF-16 码元位置及零起点字素索引。预排版时横竖排点选使用同一行的实际停靠点。空行一个停靠点，候选光标厚度为一个逻辑像素。塑形后双向视觉顺序与停靠点在 05.04 复验。
  - [模型](crates/eoc-model/src/document/text.rs)以对象或单元格标识、字节位置和插入亲和性跟踪锚点。按实际编辑区间记录变更，不保存第二份正文。共享未变路径。跨撤销或分支时先逆向回到共同编辑，再正向映射。只传整对象替换时按既有最长公共前后缀确定一个替换区间。重复内容要给出精确位置时用 `replace_utf8`。对话框、系统剪贴板及宿主窗口事件仍归宿主。
  - Linux x86_64 用独立临时测试读 [Unicode 18.0.0 字素边界样本](https://www.unicode.org/Public/18.0.0/ucd/auxiliary/GraphemeBreakTest.txt)，SHA-256 `b0cf047ee94485bbdc846de2b902f5f8a815f6b674f9d04223cddadd91c9df31`。853 组通过，逐一核对 2,400 个边界、6,163 个 UTF-8 位置、3,174 个 UTF-16 位置的接受和拒绝、双向移动、左右吸附及模型锚点。临时程序和数据已清理。
  - [选区](crates/eoc/src/selection.rs)区分同目标内连续文本、多个文本区、连续对象和单元格矩形。多区按选择顺序逐项粘贴或广播同一文本。反向扩展、重叠收缩和删除相邻字素都保留活动目标。合并区仅取锚点。PRD 未规定一次展开单元格数量，单个矩形按 1,048,576 个位置限制内存，超限报 ResourceLimit，07.01 复验稀疏大范围操作。
  - [组合输入](crates/eoc/src/ime.rs)校验焦点、视图所持组合编号和文档版本。预编辑只留在视图。失焦、切换选区或释放视图时取消。版本变化后拒绝迟到提交，仍可显式取消。六主格式测试在组合时编码并重开，确认只见已提交正文。
  - [键盘](crates/eoc/src/keys.rs)合并相邻删除并检查边界光标的权限。文本拖放检查同一选区内落点。图形拖动只在松开时提交，预览保留原图层顺序。格式刷复制源样式引用，保留继承关系和目标内容，多个目标共用一步历史。混合值按属性报告。单元格仅修改样式时保留计算结果。
  - 回归先复现 `aa` 两个相邻字素分别替换为 `aa` 与空串后修订从 0 变成 1。按原文逐段核对组合结果，正文相同时只移动本视图光标，不发新修订。构建标识纳入 eoc-text 的清单与源码。
  - 暂存树 `649a0a1b` 的 Linux arm64 运行 `cargo fmt --all --check`、全特性全目标 Clippy、`cargo test --workspace --all-features --frozen`、独立宿主、发行进程、依赖树、制品导入、回放和 Python 测试。38 个测试程序 698 项、宿主 19 项、发行进程 44 项及 Python 168 项通过。工作进程 SHA-256 `1d5a888d51944da62d9c4fece76f42387c2353b300ba40a75a17b8a2b0d6abfd`。清理后项目盘 376.2 GB，根盘原有 25.1 GB，未达 100 GB。
  - [独立宿主回放](crates/eoc-worker/examples/eoc-test-host/editing.rs)新增字素粘贴、指针组词、格式刷拖动。493 项中 31 项实测通过、462 项未验证。未将 SDK 测试计作桌面实测。Windows Python 168 项通过，core、desktop 验收分别返回 1，61、109 项未验证。Windows 两版 Rust、Mac arm64 及 Proxmox x86_64 的最终树验证另记结果。
  - 同树四平台归档 SHA-256 `36039e4169e7a6895e2d6bd7fd5d84ef70bee2eeaa98951b367f2a3fb7114a6b`。Proxmox x86_64 与 macOS arm64 各通过 698 项工作区、19 项宿主、44 项发行进程、168 项 Python、格式、Clippy、制品导入和同组回放。Proxmox 清理后余 182.4 GB。Windows x86_64 的 1.100.1、1.100.0 各通过 699 项工作区与 20 项宿主，38 个测试程序均为 x64。发行制品导入和回放通过。
  - Mac 初次按文本读取编译器进程列表时出错，末段日志缺失，改成按原始字节匹配进程名，不记录无关进程。
  - Windows 发行进程再跑三轮，各通过 45 项，无警告和传输错误。[05.01 公开 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52611408518) 的 Windows 和 Linux 两架构通过。macOS arm64 作业未取得运行器，平台报告容量不足。单独重派该作业后通过，四目标齐全。
- [x] 05.02 [L185–186](PRD.md#L185-L186) ED04–ED05 实现原子批量、输入合并、历史分支与保存点。第 999 项失败时整批不变。
  - [批量编辑](crates/eoc-model/src/document/batch.rs)按一个完整 Version 校验。按原快照对象或单元格分组。先检查样式及权限，包含值相同的目标，再按原文范围排序和校验字素。允许相接的不同起点。同一目标可改文字和样式，禁止重叠、同起点和重复样式目标。调用同一个事务发布。沿用空变更不占历史的约定。表格脚本只读副本、公式保护、授权和列宽在 07.05 验证。
  - [键入](crates/eoc-model/src/document/typing.rs)每次发布独立修订。PRD 未给时间阈值，按输入连续性合并。单视图、同目标、版本连续、原光标接上次吸附后的插入末尾才合并。移动、重选、焦点变化、组合开始、粘贴、选区替换、多光标输入、撤销重做或其他修订分隔历史。失败不发布。用 `can_undo` 和 `can_redo` 按指定版本查询。
  - 保存回执迟到时，在当前、撤销或重做链的输入修订区间拆出保存点。分支丢弃后不重建历史。先复现旧分支的保存内容等于重输内容时再键入并撤销错误回到第 0 代。修正后在锁外核对同内容，在锁内复核版本，下一次撤销回到第 3 代。回执和撤销竞争时重新核对保存修订。
  - Proxmox 草稿回归 723 项，独立宿主 20 项，Python 168 项，Clippy 通过。第 999 项覆盖九种拒绝，核对前 998 项、快照、锚点、修改标记与待重做。并发输入、保存与撤销竞争、保存与键入竞争、分批加载四项再各跑 16 次。发行程序回放 495 项中 33 项通过、462 项未验证。新增 `sdk.typing_history` 和 `sdk.atomic_batch` 不计作宿主 R 脚本实测。
  - 实测树 `ad06c69c`。核对全部 22 份变更文件与格式化后输入逐字节相同。Linux arm64 及 Proxmox x86_64 同一离线归档 SHA-256 `7a67510542eb3c7368ce04ff9aa6564691c96edad69e4079938e5e800e44d7ce`。arm64 通过 40 个程序的 723 项工作区、20 项宿主、44 项发行进程、168 项 Python、格式、Clippy、依赖、制品及 33 项回放。工作进程 SHA-256 `bbf587bf74b44b74725e68294f650619bb6a5e19dcbb579dd9ed03044e2a4093`。清理后数据盘 376.2 GB。x86_64 最终树、Windows 选择性测试与公开 CI 另记。
  - 最终 Proxmox x86_64 核验 723 项工作区、20 项宿主、44 项发行进程、168 项 Python 和 33 项回放。Windows x86_64 复测 45 项 Rust 和 168 项 Python。[05.02 公开 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52614575516) 四目标通过，macOS arm64 首次未取得运行器，重派取消项后通过。
- [x] 05.03 [L187–190](PRD.md#L187-L190) ED06–ED08 实现跨样式查找替换、取消、零长终止、可访问语义及图片和属性编辑。核对未选对象。05.05 复验 ED08。06.01、07.01、08.01 分别复验 ED07。
  - [查找](crates/eoc-text/src/search.rs)用 [regex 1.13.2](https://docs.rs/regex/1.13.2/regex/)，匹配字面量或正则。按完整文本的 Unicode 单词边界筛选。锚点按指定范围计算。字面替换保留美元符号，正则替换展开捕获组。正向确定不重叠的命中，反向倒序返回同一批。零长命中按字素前进一次，在范围末尾结束。禁止截断组合字符。
  - [SDK](crates/eoc/src/find.rs)按文档顺序查段落、文本框、稀疏表格已有单元格。也可指定单一目标或选区。跨格式片段保留未选文本的来源与格式。按同一快照提交一次。取消在范围解析、分词、逐次匹配、预检、应用与发布前检查，单次正则库调用中途不能打断。16 次命中的用例逐个检查点取消，核对原文版本、修改标记和重做链。
  - [无障碍语义](crates/eoc/src/accessibility.rs)按当前帧的阅读顺序输出父子标识、标题级别、名称、选区、焦点、文本位置、可见矩形与可用动作。稀疏表另含选中或指定布局的空格。图片名称取替代文本。当前公式结果优先，缓存单列。XLSX 按普通错误类型读写七种错误。[扩展错误](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/7a27b5fb-48a8-4a1c-b67a-2ca5edc07514)不当作普通错误。[OpenFormula §4.6](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part4-formula/OpenDocument-v1.4-os-part4-formula.html) 的字符串缓存保留为字符串。未重算不推断错误。布局矩形仍由调用方提供，真实屏幕阅读器和三应用集成未验证。
  - [图片](crates/eoc-model/src/picture.rs)和绘图共用对象、顺序和历史。保留原字节与像素尺寸，单独设置十万分比裁剪。换图保持裁剪、位置、替代文本与层序。05.05 解码校验、绘制与回写。文字支持选区字体、字号、粗体、斜体和颜色。段落支持显式标题级别与对齐。DOCX 保留未改运行片段，按 [Word 字号范围](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/2d0bf5fa-cdf4-4e5f-9a49-d3b3e0a2a35c)校验半点值。ODT 使用局部自动样式，复用属性一致的纯文字样式。不能保留的结构或目标格式显式拒绝。继承、主题与完整段落格式在 06.01 验证。
  - 实测树 `b86aa18f`。Proxmox x86_64 通过工作区 790 项、宿主 23 项和 Clippy。Linux arm64 以归档 SHA-256 `bb6e17cd0e3e17efc7f8db9239517b572ff433167b887a524429f1aad246ef21` 核对全部 45 个测试程序，工作区 790 项、宿主 23 项、发行进程 44 项、Python 168 项通过。发行工作进程 SHA-256 `042032d846353994e98ee8c8025707a4400340517d81b5d0e766a1286a4ffb73`。临时构建清理后数据盘剩余 376.2 GB，根分区仍低于 100 GB。
  - 独立回放 498 项中通过 36 项，未验证 462 项。新增 `sdk.regex_batch`、`sdk.accessibility` 和 `sdk.picture_crop`，逐项篡改预期可检出差异。Windows 运行 168 项 Python 通过。内核及桌面验收命令均返回 1，分别 61、109 项未验证。Windows 的 Clippy 通过。1.100.1 的 45 个测试程序共通过 791 项，独立宿主通过 24 项。1.100.0 的 Cargo 返回 0，因 Z 盘清理警告，验证脚本拒收。后续回收两份旧缓存无警告，不计作该轮测试通过。[公开 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52620102496) 另外完成四目标验证，均通过。
  - 同一归档在 Proxmox x86_64 和 Mac arm64 各通过 45 个程序的 790 项工作区、23 项宿主、44 项发行进程、168 项 Python 与 36 项独立回放。工作进程 SHA-256 依次为 `b7a9528472c9cba8ab772642b077c378addb9df7772ac7754c52dbe18e54cb08`、`9ff1e48ad079713907a7fdb906bf880117fa1b714011156de3eb1ec76152208f`。清理后 Proxmox 余 181.2 GB，Mac 余 154.8 GB。
- [x] 05.04 [L191–194](PRD.md#L191-L194) 实现字体发现、匹配、上下文回退、复杂文字塑形、双向和纵排。验证缓存失效和原字体声明。复验 03.04 的竖排命中和 05.01 的指针选择。
  - 2027-01-01 起 Windows 只读取注册表列出的字体，同名字体取较新版本，命令行报告列出字体文件与版本。macOS 与 Linux 仍扫描字体目录，可能找到系统未提供给应用的字体。
  - [字体发现](crates/eoc-text/src/fonts.rs)按系统与指定目录读取 TTF、OTF、TTC 和 OTC。按内容 SHA-256、集合序号和来源区分字面。加载前核对懒读文件的摘要。按[家族、宽度、字形与字重](https://www.w3.org/TR/css-fonts-4/#font-matching-algorithm)排序，匹配本地化名称和别名，拒绝循环。可变轴取实际范围内的设计坐标。逐文件返回读取或格式错误，不写系统字体目录。
  - `Session::document_fonts` 按文档隔离。[OOXML](https://c-rex.net/samples/ooxml/e1/Part1/OOXML_P1_Fundamentals_Font_topic_ID0E1RDO.html) 校验文字字体表、演示四种字形槽、类型、内部关系与原始字体。按 [MS-OI29500 §15.2.13](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/ea097c57-5794-4624-b08e-017b47051b1d) 区分未混淆字体与专用封装。只使用未保护的 SFNT。非零键、混淆字体、位图字体与 EOT 不解析，显式返回 Unsupported，保留源字节。[ODF](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html) 合并内容及样式声明，核对字体清单和本地路径，不访问外部 URI。
  - [文字塑形](crates/eoc-text/src/shape.rs)用 [rustybuzz](https://docs.rs/rustybuzz/0.20.1/rustybuzz/)。先按同文字系统、双向层级、样式和词选字体，再按完整字素回退。保留缺字体、缺字形和实际替代字面。缓存按文本、前后各五个 Unicode 标量、字面、有效轴、方向、语言、文字系统、特性和字号分开。按估算字节控制 8 MiB 容量。移除字面只清理其对应条目。
  - [排版](crates/eoc-text/src/layout/compose.rs)按 [UAX #9](https://www.unicode.org/reports/tr9/) 处理双向段落、隔离及逐行重排。按 [UAX #50](https://www.unicode.org/reports/tr50/) 和字体纵排替代区分直立与旋转。用 Unicode 断行候选和 [JLREQ](https://www.w3.org/TR/jlreq/) 禁则处理标点、挤压、制表、注音、软连字符和显式断词点。语言词典断词不在本项推断。先复现替代字体下 `ab` 被分成两行，再让同样式软连字符沿用前一段实际字体和方向，核对宽度 1498 EMU 时 `ab` 同行。
  - [SDK](crates/eoc/src/typeset.rs)读取按字素生效的段落、文本框和单元格格式。替代字体不回写原声明。DOCX、ODT 实包编辑后重开，核对原字体与未改部件。连字内部按其字素数等分停靠区。竖排列与混排分别跑 4 档系统缩放 × 376 档文档缩放，核对指针选择、跨列共边、光标、组词候选与过期帧。桌面真机切屏、Word 兼容网格与分页另验。
  - [八组测试字体](tests/fixtures/fonts)来自[锁定的 Google Fonts](https://github.com/google/fonts/tree/d50d12f162efc7bde4ce60f64b03949c56c9f317/ofl)，保留各自 [OFL 1.1](https://openfontlicense.org/open-font-license-official-text/)。按 [生成程序](tests/make_font_samples.py) 用 fontTools 4.66.1 截取、改名，复跑核对字节一致。简中、繁中、日文、韩文、拉丁、阿拉伯、希伯来与天城文均用真实字形和度量。测试不依赖本机安装这些字体。
  - 第一轮实测树 `8ba03a33`。Proxmox 与 Omarchy 各 48 个测试程序 880 项、宿主 25 项、发行进程 44 项、Python 168 项通过。新增 `sdk.font_pick` 和 `sdk.vertical_hit`。独立回放 500 项中 38 项通过，462 项未验证。Windows 跑 `python -B -X utf8 -m unittest discover -s tests` 通过 168 项。内核与桌面验收命令各返回 1，分别 61、109 项未验证。
  - Windows 首次扫描识别 716 个字面，报告 11 个无效文件。独立解析查到 10 个 [Windows Symbol](https://learn.microsoft.com/en-us/typography/opentype/spec/cmap#windows-platform-platform-id--3) 编码和 1 个非 SFNT 文件。覆盖判定与塑形统一选用同一张字符表，显式选择符号字体时支持低字节映射。未指定符号字体时不能替换普通文本。Mac 有一份 192120460 字节的系统字体集合超过初设 128 MiB。按文档展开总量将单个字体文件上限设为 256 MiB，限制集合不超过 1024 个字面。
  - Z 盘在构建与独立扫描中再次出现 02.03 记录的缓存清理错误 145。两个目录复查时已消失或为空。未定位本次占用者，信息不足。验证脚本拒收带警告的轮次。按 `cargo clean --dry-run --workspace --frozen --target x86_64-pc-windows-msvc -v` 和对应的 `--release` 核对路径，排除链接后清理项目六个包的 584 个发行文件 155.9 MiB 与 5601 个调试文件 4.5 GiB。未更改 Cargo。
  - 加入符号回归后，脚本仍预期 880 项，在 ARM 的 881 项工作区全部通过后中断。更新计数并复跑。最终实测树 `793f94a4`，离线归档 SHA-256 `a98ca04696f3bdcf531502f6a26272688ce8baf661466d1d4dbe4842f66c72c8`。Linux 两架构各通过格式、全目标全特性 Clippy、48 个程序 881 项工作区和 25 项独立宿主。Omarchy 通过 44 项发行进程、制品导入、38 项回放与 168 项 Python。工作进程 SHA-256 `1a420019466549155df1ae777d2bd6fc64f93913c3d76b7f10b15b98b89fac26`。系统读到 664 个字面，七组文字塑形均成功。数据盘清理后余 376.2 GB，根分区原有可用约 25.1 GB，仍低于 100 GB。
  - Windows 复测 Python 168 项、格式和全目标 Clippy 通过。两个验收命令分别返回 1，仍有 61、109 项未验证。Mac arm64 的首轮树通过工作区 880 项、宿主 25 项、发行进程 44 项、独立回放 38 项和 Python 168 项。最终树各平台补测结果另记。
  - 补记最终树。Proxmox Linux x64 发行工作进程 SHA-256 `0db1d2e1fb23bb63f190ebcc3425b8f06a88ffaa2db9cef91f7938ccb4b07756`，44 项发行进程、导入检查和 Python 168 项通过。独立回放 38 项通过、462 项未验证。75 个系统字面，六组文字通过。本机缺天城文系统字面，固定样本验证该文字。清理后余 181.75 GB。
  - Windows x64 用 1.100.1 通过格式、Clippy、文字/模型/格式/SDK 796 项和独立宿主 26 项。发现 726 个系统字面，含 10 个符号字面，另有一个文件的头部不符合 SFNT，报 InvalidFont。七组文字通过。Mac arm64 通过 81 项文字测试及实机字体验证，读取 825 个字面，另有一份报 InvalidFont。七组文字通过。192120460 字节的 Apple Color Emoji 集合将 U+1F600 映射到 2096 号字形。Mac 清理后余 143.16 GB。
- [x] 05.05 [L195–195](PRD.md#L195-L195) 实现几何、图层、连接线、矢量与位图支持。验证 BMP、完整多页 TIFF、EMF/WMF 和外部加载限制。完成 CPU 软件栅格化，核对局部与整幅输出及 ED08 原图回写。
  - [共享绘图](crates/eoc-model/src/graphic.rs)用 EMU、对象 ID 和页 ID。路径支持直线、二次和三次贝塞尔。组合校验同页、重复成员和环。插入指定页、移动、删除、改变样式、撤销和重做沿用事务。连接线取旋转后矩形和椭圆与连心线的交点。成员修改使祖先组合和关联线失效。
  - [CPU 绘制](crates/eoc-render/src/graphic.rs)支持实色、线性与径向渐变、图案、透明度、轮廓、阴影、蒙版、翻转、旋转和组内层序。文本框使用 05.04 塑形结果和字体轮廓。图片先裁剪，再按目标尺寸采样。SVG 按目标比例重绘。透明区域不拦截底层命中，阴影不扩大命中区。核对局部和整幅的每个像素，含旋转、分数滚动、冻结和双向视口。
  - [图片](crates/eoc-render/src/image.rs)识别 PNG、JPEG、GIF、WebP、BMP、TIFF、SVG、EMF、WMF。动图取首帧。BMP 测核心头、调色板、行序、行填充和 RLE。[TIFF](crates/eoc-render/src/image/tiff.rs)读取标准和 BigTIFF 目录，按页解码。测八种方向、位深、调色板、灰度、RGB、CMYK、YCbCr、透明度、平面通道和压缩。CMYK 用基础换算，未验证 ICC。选页用零起点。多页预览按对象报告 `PageSubset`，当前页从 1 起。桌面显示提示待宿主核证。
  - [SVG](crates/eoc-render/src/image/svg.rs)拒绝脚本、事件属性、外部资源、嵌套矢量和 DTD。只向渲染器传文档字体及核过类型的内嵌位图。[EMF/WMF](crates/eoc-render/src/image/metafile.rs)读取坐标映射、画笔和画刷、几何、路径、裁剪及 DIB。未知绘制记录显式报错。只读查固定宿主的样本和 Windows 新建模板，69 份可读包内没有以 EMF 或 WMF 为扩展名的部件。用[自制图元和 PPTX 包](crates/eoc/tests/vector_media.rs)核对两种 OOXML、图元像素和裁剪前后部件。未测第三方 Office 样本。
  - ED08 在 DOCX、PPTX 两种类别和 ODT、ODP 四组版本读写。保留原字节、尺寸、替代文字、文字锚点和未选图层。换图分配独立资源，原关系保留供其他引用复用。核对裁剪单位、共享资源和[两页 TIFF](crates/eoc/tests/tiff_media.rs)的第二页更换与坏目录拒绝。多种替代表示和外链保留原文，禁止直接改写。未接入目标格式的绘图样式显式拒绝输出。各应用复杂图形映射按 §6–8 验证。
  - 首轮定位到图片裁剪被模型当作结构修改。保留位置和尺寸时按对象核对，几何与样式变更仍受结构保护。ODT 首批按带尺寸的图框读取默认图形样式，核对裁剪和锁定。只含缺尺寸图片的段落仍按需加载。纯图片段落和空文字锚点分开，反复裁剪不增加空文字节点。
  - 新增 60 个锁定依赖，逐包校验 SHA-256。67 份[许可和声明](licenses/)与发布包内原件逐字节一致。五份原件带末尾空行，仅对对应路径保留。实测树 `35afadaf`，离线核验归档 SHA-256 `9a218fed493d57434238ca750638fade07a337b5bd443730c4cdf70b86192cec`。Proxmox Linux x64 在 1.100.1 通过工作区 975 项、独立宿主 27 项和全目标全特性 Clippy。
  - 同一归档在 Linux x64、arm64 各核对 52 个测试程序的目标架构，工作区 975 项、独立宿主 27 项、格式和 Clippy 均通过。Windows 本机用 Z 盘，Python 168 项和格式通过。内核与桌面验收各返回 1，仍有 61 和 109 项未验证。其余平台与发行结果另记。
  - 05.05 的 [四目标 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52631650402) 均通过。Windows x64 工作区 976 项、独立宿主 28 项和 Clippy 通过。Mac arm64 核对 52 个程序、975 项工作区和 27 项宿主。
  - 两组 Linux 和 Mac arm64 各通过 44 项发行进程测试、168 项 Python 测试。宿主 500 项中实测通过 38 项，462 项仍未验证。发行 worker 的 SHA-256 为 Linux x64 `5c5b405842d9089dc78b56f4b37e380f35cc4aac7c0712c6d28475a79a6ce9b0`、arm64 `6cdf490fde364f5b0ac5b47e1ff39180c5a4d09f6cd49228ed34d274ee7467fd`，Mac arm64 `848e796a880bd3ecf05ffb130550f822ecdfed96ac5ee1ac6031b69052f97122`。清理后 Proxmox、Omarchy 数据盘、Mac 分别余 180.89、376.21、138.11 GB。Omarchy 根盘仍低于 100 GB，构建时只读。
- [x] 05.06 [L196–200](PRD.md#L196-L200) 共用可编辑图表、嵌入簿和数学树。同步数据缓存，验证 OMML 与 ODF 往返及三应用语义。先验证共享数据及编解码。06.01、07.01、07.02、08.01 各自验证实际调用。
  - [共享图表](crates/eoc-model/src/chart.rs)按快照解析名称、分类和值。支持柱、条、线、面积、散点、饼、环及组合。主次轴独立，有标题、方向、可见性、图例和数据标签。[绘制和命中](crates/eoc-render/src/chart.rs)复用点和范围，趋势线有线性、指数、对数、幂、多项式和移动平均。空点与零值分开，散点两轴核对数值。
  - [部件读写](crates/eoc-io/src/chart.rs)按 [ECMA-376](https://ecma-international.org/publications-and-standards/standards/ecma-376/) 第一部分 §21.2、第四部分和 [ODF](https://docs.oasis-open.org/office/OpenDocument/v1.3/OpenDocument-v1.3-part3-schema.html) §§11、19、20 处理。绑定源表名与 ID，区分两类 OOXML 和四组 ODF。受限组合按目标版本拒绝。嵌入工作簿与 XML 取同一快照，核对关系、部件、源数据、公式和缓存。公式的结果只有经当轮确认才供图表使用。图表读结果不等于修改公式。公式单元格直接改写、受保护源和不支持的对象仍受限制。
  - [数学树](crates/eoc-model/src/equation.rs)用子项路径编辑分式、根式、上下标、矩阵、积分、求和与定界符。核对基线、伸缩、字体、局部命中、撤销和重做。部件采用 OMML §22.1 和 [MathML 2.0](https://www.w3.org/TR/MathML2/)。无法表达的结构返回错误。树限 64 层、65536 个节点。
  - XML 深度实测发现 `roxmltree` 0.21.1 的 `parse_element` 和 `parse_content` 递归进入下一层。Linux 调试测试在 256 层嵌套样本的 DOM 解析期间栈溢出。132 层上限仍会拒绝合法的深层矩阵。先用现有锁定的 `quick-xml` 0.41.0 非递归预检，拒绝 DTD 和超过 256 层的 XML。只对超过 64 层的树分配 8 MiB 解析线程栈，等待完成并上报启动错误。常规输入仍在原线程解析。
  - [同一 SDK 批注命令](crates/eoc/tests/comments.rs)按应用区分同段正文范围、合并区锚点的单元格备注和幻灯片坐标。用稳定 ID 保持绑定，校验作者、时间、版本、保护和重排。不能保留批注的输出显式拒绝。批注持久化待 §6–8。上述图表和公式验证的是共享层及独立部件。正文、工作簿和演示包接入按后续条目核对，尚未验证第三方应用。
  - Linux x64 在 `3f13e61d` 通过 1060 项工作区、27 项独立宿主和全目标 Clippy。加入公式手工覆盖、保护和复制断言后，模型 172 项通过。最终实测树 `50deebd0`，归档 SHA-256 `1fbeb67a910f56bf2c4976defe08d940aea798a9d9590ed040a86e493d15bae8`。Linux x64、arm64 和 Mac arm64 各通过 1063 项 Rust 测试和全目标 Clippy。首轮归档脚本预期 59 个含测试的程序，Cargo 另含 1 个零测试的二进制入口。计数校验返回 1。按 6 个库、1 个入口、53 个集成测试程序修正为 60，再核架构和发行程序。
  - Windows 上 Python 168 项通过，两个验收命令返回 1，内核 61 项、桌面含内核 109 项未验证。固定提交 `9f40f69a` 的 [四个 CI 目标](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52637459515) 均成功。Linux x64、arm64 及 Mac arm64 分别核对 60 个程序、1063 项 Rust、独立宿主 27 项、发行进程 44 项、Python 168 项。回放 500 项中通过 38 项，462 项未接入。Mac 清理后余 130.4 GB，Linux x64 余 178.5 GB，Omarchy 数据盘余 376.2 GB。Omarchy 系统分区原先不足 100 GB，仍只读隔离。
  - Windows 工作区切换期间一轮退出 1，截断日志信息不足。归档复测时 huacnlee/cargo 忽略 CARGO_TARGET_DIR，首次 Clippy 曾在项目内 `.verify-fnaz2och/target` 写入 C 盘，已删除该临时目录。改为先校验归档 target 链接与 Z 盘目录一致，再运行 1.100.1。固定提交复测 60 个程序、1064 项工作区测试和 28 项独立宿主测试通过。临时归档和链接已清理。

## 6. 文字处理内核

- [x] 06.01 [L201–208](PRD.md#L201-L208) D01–D04 实现文档、模板、内容控件、样式、列表、页面与页眉页脚。测试样式环和编号冲突。实现 DOC、RTF、TXT、DOTX、OTT 导入。复验 05.03、05.06。06.04–06.07 复验分页、目录与域。
  - [文档模型](crates/eoc-model/src/paragraph.rs)把节放在第一段。分页符、分栏符、字符样式和内容控件按 UTF-8 字节位置记录。先解析分隔符，再施加控件锁。输入、批改、粘贴及历史共用权限和位置重算。未知绑定和不能保真的结构限制编辑。
  - [模板](crates/eoc-doc/src/template.rs)由调用者传入题名、作者、章节或信函字段。模板内容先写出再重开，初始保存点无编辑历史，DOTX、OTT 本地源不授予写回权。[样式表](crates/eoc-model/src/style/named.rs)按父级及主题解析。段落和字符样式分开校验，拒绝环路和错误父类。分批加载时按键复用，保留已改定义。直接字体覆盖分文字系统声明。源声明明确留空时不替它推断字体，原格式有统一命名字体时按样式继承。
  - [段落](crates/eoc-io/src/word/flow.rs)处理缩进、行距、段距、制表位、项目符号、九级编号和分页约束。[粘贴](crates/eoc-doc/src/paste.rs)按定义复用同名样式，冲突时重命名并改连依赖。主题不同时固定实际字体和颜色。编号实例与原文档隔离，区分续编、重启及深层重置。
  - [页面和域](crates/eoc-doc/src/pages.rs)分开物理页、节内页和显示页码。PRD 未指定缺省纸张，采用 A4 纵向 11906 × 16838 twip、四边 1440 twip、页眉页脚距边缘 720 twip。显式值优先。区分空白与链接前节。页码、总页数、日期和引用按给出的节起点、总页数、日期及书签值求值。这里只验证给定上下文，自动分页与域更新见 06.04–06.07。
  - [导入](crates/eoc-io/src/legacy.rs)检查实际字节。DOC 按 MS-DOC 12.5 读取 Word 97 起的五档 FIB、表流、文本块、样式和格式。加密 DOC 返回凭据需求，未接入旧格式解密。RTF 1.9.1 按组、目标、代码页和 Unicode 跳过计数提取可见正文。TXT 支持 UTF-8 及带 BOM 的双字节序 UTF-16。无 BOM 不猜系统代码页。导入统一另存。不能表达的转换列入差异或拒绝，未经确认不生成有损输出。新增 encoding_rs 0.8.42，锁定并附五项依赖的许可。
  - [文档图表](crates/eoc-io/src/chart/word.rs)沿实际正文锚点打开 DOCX 图表与嵌入 XLSX，或 ODT 的本地图表子文档。ODF 按 [§11 和 §19.916.3](https://docs.oasis-open.org/office/OpenDocument/v1.3/os/part3-schema/OpenDocument-v1.3-os-part3-schema.html)区分本地表与外部来源。每张图按同一子快照写出数据和缓存。重复目标、保护区域、跨文档提交和未加载完整的正文拒绝写入。未提交的图表保留原件。ODF 子表改变大小、增减系列及不能无损更新的样式不作静默替换。
  - [数学对象](crates/eoc/tests/word_math.rs)验证正文 OMML 与 [ODT 子文档](crates/eoc/tests/odt_math.rs)中的 MathML 原位编辑、保护及重开。[可访问语义](crates/eoc/tests/document_access.rs)复验继承标题、正文、公式聚焦与段落动作。SDK 回放只计已实测行为。真实桌面和第三方 Office 互开仍待验。
  - [06.01 四目标 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52651832135) 通过，提交 `55e60e2`。
  - 06.01 实测代码树 `5e09ec94`。Linux 和 macOS 归档 SHA-256 `c3e2542d7567b443f4d0cf261649c1aeef95a051b3379a9f484c68341420b130`。首次脚本预期 80 个测试程序。Cargo 实际生成 81 个，含 73 个集成测试程序、7 个库和 1 个二进制入口。Rust 1201 项通过后脚本退出 1。按实际清单修正程序数并重跑。Linux x64、Linux arm64、Mac arm64 各通过 1201 项工作区、28 项独立宿主、44 项发行进程、168 项 Python、格式和 Clippy。回放 501 项中 39 项通过，462 项未接入。Linux x64 清理后余 174.2 GB。Omarchy 数据盘余 376.2 GB，系统盘原有约 25.1 GB，保持只读隔离。
  - Windows Z 盘两次 Clippy 编译退出 0，但共享目录清理报错 145。验证脚本均判失败。第二次日志记录缓存 6,708,119,754 字节，超过 6 GiB 限制。目录删除时仍有占用的原因信息不足。仅将本项目构建缓存上限调至 12 GiB，保留自动回收，未改编译或测试选项。
  - Windows x64 使用 Z 盘重跑，1202 项工作区、29 项独立宿主、168 项 Python 通过，发行进程三轮各 45 项通过，格式、Clippy 和发行导入检查也通过。回放 501 项，通过 39 项，462 项未接入。以上 Rust 测试使用 1.100.1。验收命令仍返回 1，内核 61 项、含桌面 109 项未验证。按最新要求先做功能，审查后置。
- [x] 06.02 [L209–212](PRD.md#L209-L212) D05–D08 实现嵌套表格、浮动环绕、长文档导航、修订和批注。验证逐项接受拒绝和审阅视图。
  - [共享表格](crates/eoc-model/src/table/document.rs)记录固定和自动列宽、重复表头、定高与最小行高、整行同页、边框、底纹、方向、对齐及单元格内嵌表。稀疏行列增删和合并拆分通过同一事务更新。嵌套上限暂定 16 层。按锚点保存合并跨度。已有命名 ODT 表的删除和复制在不能验证外部引用时拒绝。跨页分片在 06.05 验证。
  - DOCX 纵向合并的续行曾将内部边框带到表格外缘。末行和末列现在按实际外边赋值，缺边也会清除内部值。[回归](crates/eoc-io/src/word/table/tests.rs)覆盖内横边、内竖边和末行末列。四版 ODT 与两类 DOCX 使用实际包核对[表格](crates/eoc/tests/document_tables.rs)和[图片](crates/eoc/tests/document_wrap.rs)。
  - [图片定位](crates/eoc-doc/src/wrap.rs)读取锚点、节、物理页、栏、段落和字符坐标。七种环绕模式保留图像字节、图层、四边距离与轮廓。逐行按轮廓边求可用区间，单行累计边数暂限 262144。实际分页、旋转、跨页重排和截断检查在 06.05 验证。
  - [引用索引](crates/eoc-doc/src/references.rs)从快照提取大纲、书签、题注、脚注、尾注、索引项、链接和交叉引用。选择性更新读取已确认页码。区分[目录重建](https://support.microsoft.com/en-us/word/field-codes-toc-table-of-contents-field)、只更新页码和[序列编号](https://support.microsoft.com/en-us/word/field-codes-seq-sequence-field)。锁定域不更新。DOCX 目录及索引先覆盖单段结果。ODT 不改写不能表达的目录块。嵌套域及版面变化后的重新计算在 06.06 复验。
  - [跳转与返回](crates/eoc/tests/document_navigation.rs)按视图存储锚点和对象选区。验证书签、大纲、搜索结果、同段显式分页、旧版本、撤销和独立视图。自然流分页和估算页定位在 06.05、06.07 复验。
  - [修订](crates/eoc-model/src/review.rs)按终稿 UTF-8 范围存储插入、删除、移动和格式。配对移动共用编号。删除保留文字和旧格式。逐项或整批接受、拒绝、撤销和重做走原事务。范围不明或可能丢失结构时拒绝。原文、终稿和带标记[视图](crates/eoc-doc/src/review.rs)保留来源位置。文档批注持有作者、时间、父回复和解决状态。时间写入 UTC 毫秒。输入未注明时区时假定 UTC，非零亚毫秒拒绝无损改写。
  - DOCX 按原生运行段写格式修订。保存后按连续区间、作者、时间和旧格式核对拆分结果。回复和解决依据 [commentsExtended](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-docx/9660dacc-2ceb-4352-87d2-42ba1184f522) 与 [paraId](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-docx/a0e7d2e2-2246-44c6-96e8-1cf009823615)。[ODT](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)支持插删修订和范围批注。1.4 Extended 另读写 loext:parent-name 与 loext:resolved。标准版含回复或解决、旧格式修订和配对移动不能完整表达时拒绝编码。未作办公应用对照。
  - 测试发现旧版将所有 DOCX 插入修订一律保留。现在缺作者和残缺格式修订提前阻止覆盖，完整插入允许显式审阅。保留拒绝直接覆盖和独立链接可编辑断言。批注两个边界插字按模型选区写出。按 [Payment 样本](crates/eoc-worker/examples/eoc-test-host/word/review.rs)验证带书签的替换、回复归属、解决状态、作者时间、无关修订及错误后历史。真实宿主回放和桌面验收仍未验证。
  - Windows Z 盘出现一次 Cargo 工作区缓存清理警告。测试进程退出 0，校验脚本仍判失败。当时缓存 16,598,473,193 字节，超过 12 GiB。未捕获完整操作系统错误，归因信息不足。确认无编译进程、目录链接或外部项目后，仅移除七个 EOC 包在专用 debug/build 中的旧产物。关掉本项目开发与测试构建的调试符号。复跑 1,340 项 Rust 及 30 项宿主用例未见同一警告，未认定共享盘问题已修复。
  - 06.02 实测代码树 `eafafc5d`。Linux 和 macOS 归档 SHA-256 `cab2c5c2692f67182ea1401e6a0e046b147390374c9bec5fdcc93edbaf147d9a`。四目标 Rust 1.100.1 格式、Clippy、发行导入检查通过。Linux x64、Linux arm64、Mac arm64 各通过 1,339 项工作区、29 项宿主、44 项发行进程、168 项 Python。清理后各余 169.58、376.21、111.31 GB。Omarchy 系统盘原有 25.09 GB，使用只读隔离，余量记录指数据盘。Windows x64 另通过 168 项 Python，发行进程连续三轮各 45 项通过。各目标回放 502 项，通过 40 项，462 项未接入。验收命令返回 1，内核 61 项、含桌面 109 项未验证。按最新要求后置审查。
- [x] 06.03 [L213–216](PRD.md#L213-L216) D09–D11 实现统计、校对、快照比较、可见数据邮件合并与范围输出。核对预览和打印分页。06.08 复验 D09，07.01 和 07.04 复验 D10 数据源，09.08 复验 D11 输出。
  - [统计与比较](crates/eoc-doc/src/compare.rs)按快照定位文字、对象、结构和格式差异。页数来自同次分页。[拼写](crates/eoc-doc/src/spelling.rs)按语言载入离线词表，支持 en-US、en-GB、en-CA、en-AU、en-ZA。核对建议、按次和全局忽略、用户词典增删。06.08 复验打包词典与语言范围。
  - [数据源](crates/eoc-io/src/merge.rs)读取 UTF-8 CSV、两类 XLSX、BIFF8 XLS 和四种 ODS。工作表按名称选取。使用可见首行表头，拒绝表头重复、隐藏目标表、选区内合并和无可信结果的公式。07.04 复验重算。未实现的加密数据源返回错误。
  - [邮件合并](crates/eoc/src/merge.rs)冻结来源，按字段映射、从 1 开始的记录号及闭区间生成预览、文档和 PDF。DOCX 支持简单域与复合域，ODT 支持数据库显示域。核对原包、未选记录、取消、撤销和输出上限。每条记录从同一底稿独立生成。不发邮件。
  - [分页与选择](crates/eoc-export/src/lib.rs)共用同一快照、字体和物理页。范围去重后按奇偶页筛选，拒绝空选择和越界。核对批注、修订策略、文字跨行、连字、图片、页眉页脚、书签和链接。[PDF](crates/eoc-export/src/pdf.rs)保留可选文字、字形轮廓、目标页和实际源字符。06.04 至 06.08 复验复杂排版与缺字；09.08 复验最终输出和实机打印。超出分页支持范围时返回类型错误。
  - Linux x64 在代码树 `d952beb0` 用 PyMuPDF 1.28.2 独立重读 23,299 字节三页和 11,708 字节偶数页输出。无需修复，文本、外链和第二页转第一页的目标正确。首字位置实测 (72, 83.5200195) pt，预期 (72, 83.52) pt。后续仅调整测试与 Clippy 发现的两处写法。独立宿主用例 `sdk.word_merge` 核对合并、重开、比较、取消、预览和 PDF。
  - 06.03 实测代码树 `808ca793`，归档 SHA-256 `16d5e2e89c459a08e8ec0e6b7d4f5a16e6c2ab8f01769cce803c33d1ab2e7cab`。Linux x64、Linux arm64、Mac arm64 各通过 Rust 1.100.1 工作区 1,409 项、独立宿主 30 项、发行进程 44 项、Python 168 项。Windows x64 工作区 1,410 项、宿主 31 项、Python 168 项，发行进程连续三轮各 45 项通过。四目标通过格式、Clippy 和发行导入检查。工作区 98 个测试程序含两个零用例程序。独立回放 503 项，41 项通过，462 项未接入。验收命令返回 1，内核 61 项和含桌面 109 项未验证。
  - 清理后 Linux x64 余 169.11 GB，Omarchy 数据盘 376.21 GB、系统盘原有 25.09 GB 只读。Mac arm64 结束时余 105.64 GB。[06.02 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52661256687) 四目标通过。审查后置。
- [x] 06.04 [L217–228](PRD.md#L217-L228) 解析 Word 兼容模式、样式、编号和字体槽。实现行高、网格、禁则与断行。验证缩放不改分页和打印度量缺失诊断。
  - 行高、基线、段距、页首段前距、两端对齐与项目符号字体改按 Word 实测。45 份对照文件的 1,372 行中 988 行与 Word 基线相差不超过 0.5 pt，原为 26 行，页数全部相同。列表支持 44 种编号，2,684 个标签逐一核对。ODT 沿用旧规则，兼容模式 14 未测。
  - 未完成。段落边框与底纹、图文框与首字下沉、右到左句号、悬挂标点与图片旁间距未绘制或与 Word 不同，前三项目前多数文件未列入报告。
  - [设置与段落](crates/eoc-io/src/word/sections/settings.rs)保留原兼容模式、显式关闭与未指定。按模式 11、12、14、15 和无声明测试。无声明按 12 的度量规则，14、15 仅在定义的开关上取差异。未识别选项保留来源与 XML。解析主题语言、四槽字体、样式翻转、条件表格样式、列表级别、段落标记与直接格式。补测仅改变空段标记、未知子项共存及重开。未解析的字体不猜替代名称。
  - 出处见 [rFonts](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/aef3c9a6-5d6c-434b-90b7-85e761fd8e62)、[主题语言](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.themefontlanguages?view=openxml-3.0.1)、[切换值](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/f7130225-2368-48f3-acae-a9d278d0fb25)、[表格覆盖次序](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/14452bbe-be4d-4dbb-90e6-3d23ae9361bc)及[断词区域](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/678b19e3-2442-48e8-968a-61d46a51d2e0)。没有系统语言证据时用 ISO 缺省距离 360 twip。宿主按 UTF-8 原文位置给断词点。缺词典时记录影响行，保留软连字符。表格内不同字符格式不能保真时拒绝改写。
  - [分页](crates/eoc-doc/src/paginate.rs)按节、行度量、段落标记、网格、上下文段距、缩进与编号位置排版。文字整形处理字形特征、字偶距、基线、升降、缩放、亚洲间距与禁则、悬挂压缩、制表符及双向对齐。保留文字映射、字体问题、页码、缺断词数据与固定行的裁剪范围。打印度量按宿主版本与字形使用。整簇缺值用文档度量并登记受影响页面。无设备调用。用独立宿主 `sdk.word_layout` 核对两种视口、图块接缝、打印度量和 PDF。LOK-03 仅记局部接入。
  - Linux x64 独立用 PyMuPDF 1.28.2 重读 23,375 字节三页与 11,708 字节偶数页，复核文字、链接、书签跳转及页序，无修复。首字 (72, 84.828064) pt，预期 (72, 84.828031) pt。9,510 字节公式样本有 6 条红色矢量路径，无图片或解析告警，216 dpi 有 401 个红色像素，图形边界与预览差小于 0.001 pt。未计作实机 Word、GPU、桌面或打印机验收。
  - 测试树 `04030cce`，Linux 归档 SHA-256 `556c69db25677e6043fe53822055bf4d38b4a438057ffc459a76cd8bd3da5abd`。Linux x64 与 arm64 各通过 Rust 1.100.1 工作区 1,487 项、宿主 31 项、发行进程 44 项和 Python 168 项。99 个测试程序含两个零用例。独立回放 504 项，42 项通过，462 未接入。Windows Python 168 项通过，内核 61 项和含桌面 109 项未验证。验收命令各返回 1。
  - Linux x64 清理后余 170.82 GB。Omarchy 系统盘原有 25.09 GB 只读，数据盘清理后余 376.21 GB。Mac 远端项目仅余 67 MiB 工具链，系统盘余 100.73 GB，未在该盘运行本次构建。[06.03 四目标 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52665948208)全过。06.04 的 macOS 原生结果以推送后 CI 为准。审查后置。
  - Windows x64 同树通过 Rust 1.100.1 工作区 1,488 项、独立宿主 32 项、Clippy、发行导入和回放。发行进程三轮各 45 项，无传输错误。Z 盘编译缓存达 14,658,309,082 字节时，Cargo 自动清理再次在删除目录时返回错误 145。共享端原因信息不足。停止构建后仅清理本项目 debug 产物，Cargo 收回 12,415 个文件共 13.5 GiB。只统计清理后的完整运行。
- [x] 06.05 [L229–236](PRD.md#L229-L236) 区分页、节、栏与显示页码。联合布局脚注、孤行、跨页表格、浮动对象和超高行。验证推进、归属和截断保护。
  - [节与分栏](crates/eoc-doc/src/paginate/paper.rs)区分物理页、节内页、显示页码和奇偶补白。按纸型、剩余高度、脚注和下一栏判断同页续排。页眉页脚按变体独立继承。处理镜像边距、装订线、不等宽栏和垂直对齐。在 EMU 高度内试排末页均衡，遵守 [noColumnBalance](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.nocolumnbalance?view=openxml-3.0.1)。
  - [正文](crates/eoc-doc/src/paginate/body.rs)联合检查[孤行](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.widowcontrol?view=openxml-3.0.1)、[段中不分页](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.keeplines?view=openxml-3.0.1)和[与下段同页](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.keepnext?view=openxml-3.0.1)。断点回退后超长组继续推进。Word 文档按缺省启用孤行控制。无 Word 设置的模型沿用显式设置。
  - [脚注与尾注](crates/eoc-doc/src/paginate/notes.rs)按引用预留空间。回退还原编号。处理每页或每节重启、自定义引注、跨栏续注、节末和文末归集。依据 [FootnoteProperties](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.footnoteproperties?view=openxml-3.0.1) 和 [footnoteColumns](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-docx/3b729d9f-9d6b-422c-862d-ec98184a3038)。当前模型保留注释正文文本和自定义引注。普通分隔线暂用可用宽度的三分之一，续注用全宽。自定义分隔段落未验证。
  - [表格](crates/eoc-doc/src/paginate/tables/)按[首选宽度与实际宽度](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/d9b4a6f6-8b07-43c5-87f2-34c1238911a4)、网格、跨列、边距和内容求宽。处理行高约束、续行、纵向合并、嵌套、浮动和重复表头。重复表头在 PDF 用矢量 Form 复绘，无二次标签、链接或可编辑位置。嵌套浮动表及不支持的格内竖排显式报错。
  - [图片锚点](crates/eoc-model/src/placement.rs)跟随段落及原文 UTF-8 位置。执行锁定、层级、重叠、单元格和[相对定位](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/4175e818-958f-4b4f-b6f7-17003f1721b5)约束。按 [DrawingML 变换](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.transform2d?view=openxml-3.0.1)区分旋转前原点、可见边界和绕排区域。跨复杂容器或层级无法可靠重写时拒绝。行内图按实测宽高及四边距离参与断行、基线、双向重排和制表位，不生成代用字形。
  - [输出](crates/eoc-export/src/lib.rs)记录正文截断原因、物理页、对象、嵌套格及原文区间。选中含截断的页时默认阻止输出。单独核验显式裁剪和完整正文预览。独立宿主新增 `sdk.word_pagination`，覆盖分栏、奇偶补白、表头、引注和截断。
  - Linux x64 用 PyMuPDF 1.28.2 独立复读 `dd5038ba` 的八种图像变换，64 个采样一致。两页 4,786 字节表格提取 H、A 后为 B。4 倍光栅化时表头 Form 与 Type 3 文字有 363 个通道不同。24 倍边界相同，墨量归一化绝对差 0.3254%，重心差 0.0054 pt。无修复提示。此后仅改注释、测试与宿主构造。没有桌面 Word 和实物打印对照。
  - 实测树 `8ab72552`。跨机归档 SHA-256 `a97f2a79f854da5157f30f16e692ef2d40abe1e1ab97fa75acc20baf5326f32b`。Rust 1.100.1 工作区 99 个测试程序。Linux x64、arm64 和 Mac arm64 各 1,601 项，独立宿主各 32 项，发行进程各 44 项。Windows x64 为 1,602、33 和三轮各 45 项，无传输错误。四端格式、Clippy、发行检查和 Python 168 项通过。回放 505 项，43 通过，462 未接入。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。
  - 清理后 Linux x64 余 180.76 GB。Omarchy 根分区原有 25.08 GB 只读，数据盘余 376.21 GB。Mac arm64 清理后余 106.16 GB。审查后置。
- [x] 06.06 [L237–239](PRD.md#L237-L239) 实现域更新、锁定、目录和审阅输出。验证总页数变化、视图切换和重开。
  - 格式修订独立成条，可与插入、删除重叠，并逐条接受或拒绝。段落格式与段落标记的修订可读取、列出、决定和保存。Word 在关闭修复时打开全部 104 份保存结果，修订的种类、位置与作者一致，时间未比较。
  - 未完成。段落标记已删除的段落仍锁定，涉及 18 份文件。不能在未决修订上继续编辑。与 Word 接受、拒绝结果的对照只覆盖 18 份中的 3 份。粘贴时修订可能丢失且不提示，待测试确认。
  - [域求值](crates/eoc-doc/src/references/refresh.rs)分开普通分页、更新目录页码、重建目录、选择更新和打印私有副本。先排当前缓存，再按每行源区间和节起点得到真实物理页。更新后重排，逐轮核对原文和目标。稳定后正式更新只发布一个事务。打印私有副本不改保存点或历史。循环或超过 16 轮按冲突段和域号返回 Unstable，阻止生成输出。阈值是本项假设。
  - [正文](crates/eoc-doc/src/references/update.rs)区分页号、总页数、节页数、书签原文、书签页码、序列与目录。更新目录保留嵌套页码引用的书签、链接、锁定与待更新标志。目录收缩后重定位后续选中域。审阅和隐藏投影同样应用于书签和标题。报错定位断开的引用。外部指令不联网。
  - [DOCX](crates/eoc-io/src/word/references/)对照[域字符](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.fieldchar)和[数字开关](https://support.microsoft.com/en-us/word/format-field-results)。单段简单域、嵌套结果、指令、样式和锁定状态经 Strict、Transitional 保存重开。嵌套深度上限 64。跨段结构和不能解释的嵌套指令按原文保护，不宣称支持重写。页眉页脚按域出现次序保持空结果和独立缓存。
  - ODT 读写按 [1.2 §19.501](https://docs.oasis-open.org/office/v1.2/os/OpenDocument-v1.2-os-part1.html#attribute-style_num-letter-sync)、[1.3 §19.505](https://docs.oasis-open.org/office/OpenDocument/v1.3/os/part3-schema/OpenDocument-v1.3-os-part3-schema.html#attribute-style_num-letter-sync)、[1.4 §19.505](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html#attribute-style_num-letter-sync)区别字母计数。Z、AA、BB 在前两版用 false，在 1.4 和扩展版用 true。非对应序列原样保护。无法无损表示的复杂页眉和域状态拒绝编码。
  - [审阅投影](crates/eoc-doc/src/paginate/review.rs)处理原文、终稿、标记、打印修订及隐藏文字。批注占外侧页边，随镜像页翻转，长回复续页，绘制修订条。切换不接受或拒绝修订。PDF 和打印使用同版页与快照，验证 99→100 页、目录和引用、批注续页、隐藏链接和错误输出拒绝。没有桌面 Word 或物理打印机对照。
  - 实测树 `30a94204`。跨机归档 SHA-256 `33537e41d6a99c669730173b7de8401e9c63cac35588a0bb7b67eee445ae2680`。Rust 1.100.1 工作区 102 个测试程序。Linux x64、arm64 各 1,659 项，独立宿主 33 项，发行进程 44 项。Windows x64 为 1,660、34 和三轮各 45 项。三端格式、Clippy、发行检查和 Python 168 项通过。独立宿主增加 `sdk.word_fields`。回放 506 项，44 通过，462 未接入。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。
  - Linux x64 清理后余 179.75 GB。Omarchy 根分区原有 25.08 GB 只读，数据盘清理后余 376.21 GB。Mac 系统盘余 102.83 GB，项目内仅余 67 MiB 工具链。原生 Mac 留给推送后的 CI 验证。审查后置。 上一项 06.05 的[四架构原生 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52675188533)均已通过。
- [x] 06.07 [L240–247](PRD.md#L240-L247) 建立分页检查点、跨页失效与收敛判断。验证估算位置禁编辑、冲突可定位及增量与清缓存全排一致。
  - [分页](crates/eoc-doc/src/paginate/incremental.rs)用同一排版器续排。先排到指定物理页及后一页。记录版本、字体注册与别名、字体内容和集合索引、审阅视图、打印与断词输入。总页数域、节页数域和批注需要全局结果时先完成依赖。长段先塑形并准备行队列，表格先测量。脚注续页与同页组可一次排出多页。上轮总页数仅供进度提示。
  - [检查点](crates/eoc-doc/src/paginate/incremental/checkpoints.rs)保留节栏、行队列、列表、跨页表行、注释及续排、浮动排除区、间距和末栏平衡状态。追踪正文、前一同页组、样式、页眉、图片、书签和断词失效。只有封闭页、后续输入和跨页状态一致才复用。重新生成页眉页脚和审阅标记。浮动排除重复或超过 64 轮返回带段落和字节的错误，日志同时记录页栏。64 为本项上限假设。
  - [SDK](crates/eoc/src/selection.rs)按字形簇和字素命中，区分连字、双向文本、隐藏投影、跨行亲和性。恢复选区两端。拒绝估算页、过时修订与旧布局。两类 DOCX 和四版 ODT 测编辑、撤销、重做、保存重开和清缓存对照。[预览与打印](crates/eoc-export/tests/fields.rs)核对 99→100 页、域刷新、审阅视图和 PDF。仅完整且版本及环境一致的结果可供最终输出。未验证桌面窗口、实机打印或微软对照。
  - 实测代码树 `0951daca`。首次 Python 发现新增 `sdk.word_incremental` 缺 LOK-04、LOK-05 关联。补齐后树 `fd7ca1e3` 仅差 [lok.tsv](tests/replay/lok.tsv)，跨机归档 SHA-256 `8d5e1720623cdc59a1940f67333927efc263060935222f61b690088c1ed1a80d`。Rust 1.100.1 工作区 102 个测试程序。Linux x64、arm64 各 1,705 项、独立宿主 34 项、发行进程 44 项。Windows x64 为 1,706、35 和三轮各 45 项。三端格式、Clippy、发行检查通过。补表后三端 Python 各 168 项通过，arm64 全套重跑。回放 507 项，45 通过，462 未接入。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。
  - Linux x64 补表复测后余 160.41 GB。Omarchy 根分区原有 25.08 GB 只读，数据盘清理后余 376.21 GB。Mac 本机系统盘余 104.13 GB，项目仅余工具链 67 MiB。原生 Mac 走推送后 CI。[06.06 的 Mac ARM64 作业](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52679321495/job/163029322342)因 GitHub 未分配运行器取消，未计通过。审查后置。
- [x] 06.08 [L248–253](PRD.md#L248-L253) 实现离线拼写、建议、忽略与用户词典。验证五种英语变体、18 个区域标识、局部更新和无网络请求。引入前执行 15.04 的词表许可和来源检查。
  - [内置词表](specs/spelling.toml)锁定 ESDB 的提交、来源、命令和校验值。按 15.04 先查[许可原文](licenses/esdb-92f7c7b/Copyright)。仅分发生成的普通词形和自制补充词。两次生成的 6 个文件摘要一致。共同词表 105,888 词。美、英、加、澳、南非分别 109,145、108,782、108,776、109,300、108,820 词。南非以英式拼法和非地区限定词为基础，另核对当地词和地名。未验证与商业词典的召回率。
  - [拼写](crates/eoc-doc/src/spelling.rs)按 PRD 固定版本的 18 个语言标识选择。保留显式文字系统。无地区的 en 不猜地区。缺词表返回语言、段落、字节和可用语言。内置表延迟共享，支持卸载和本地替换。用户词典由宿主保存。按修订忽略当前词，按文档忽略同词。建议先按字符筛选，再按含相邻换位的距离排序。检查正文段落。宿主覆盖、文字直设、字符样式、段落继承和默认值按层取值。记录重新检查的段落和字节位置。
  - DOCX 两类读写 w:lang 的 val，保留 eastAsia 和 bidi。ODT 四版读写语言、地区、文字系统和 RFC 标签。冲突拒绝。变更段落标记测试原先重建格式时清空语言又要求保留原 XML。显式保留该字段，增加原始语言断言。测试混排、局部编辑、撤销重做和两轮重开。
  - [离线实测](tests/check_spelling_offline.py)在 Linux x64 隔离网络下跟踪发行宿主及子进程。对照捕获 socket(AF_INET)，sdk.word_spelling 的网络系统调用为 0。宿主 SHA-256 `d591a0b1c6f7caf1c8a18291df7966d988bd64bed61a599d70aa54b1a38b48c8`。仅此用例。第一次跨机临时脚本在核对测试程序时因 Path 重复导入报错。移除局部导入后从头重跑。
  - 实测树 `155508dc`，跨机归档 SHA-256 `518fcff9399976fc7b37b04d602b333125dc6018c1c5cfa25d9b54a79027a732`。Rust 1.100.1 工作区 105 个测试程序。Linux x64 和 arm64 各 1,741 项、独立宿主 35 项、发行进程 44 项。Windows x64 为 1,742、36 和三轮各 45 项。三端格式、Clippy、发行检查通过。Python 各 171 项通过。回放 508 项，46 通过，462 未接入。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。
  - Windows 首次跑到独立宿主时 Z 盘项目缓存为 24,344,045,421 字节，超过 12 GiB。Cargo 回收旧发行目录出现警告，验证中止。核对指向及 dry-run 后清理本项目 17,219 个调试文件，共 22.1 GiB。仅计从头重跑结果。06.06 四项原生 CI 重跑通过。06.07 的 ARM Mac 首次无可用运行器，已单独重跑。
  - Linux x64 清理后余 177.96 GB。Omarchy 根分区原有 25.08 GB 只读，数据盘清理后余 376.21 GB。Mac 系统盘余 100.54 GB，项目内仅余 67 MiB 工具链。原生 Mac 交给推送后的 CI。审查后置。

## 7. 电子表格内核

- [x] 07.01 [L254–263](PRD.md#L254-L263) T01–T04 实现工作簿、名称、稀疏块、可见网格和公式输入。验证 XFD1048576 存储及保护。实现 XLS、XLTX、OTS 导入。复验 03.04、05.03、05.06、D10 表格数据源。07.06 复验 T04 输入。
  - [工作簿](crates/eoc-table/src/workbook.rs)按表 ID 维护名称、次序、可见性、作用域和外部链接。模板无原件写回路径。删除前返回所涉公式、名称和引用对象，提交时核对版本。删去三维边表时收缩区间。无法保留的交叉引用阻止写回。链接授权不随目标变更继承。
  - [稀疏单元格](crates/eoc-model/src/table/values.rs)按 64 行分块，值类别和格式分索引。按单元格核对改动，区分文本零、数值零和空值。写 XFD1048576 不展开空行。保留锁定源和手动保护的区别。合并区任一部分锁定即拒绝写入。
  - [网格](crates/eoc-table/src/grid.rs)按独立窗格计算可见区、预取、隐藏行列、合并锚点和文字布局。覆盖缩放共边、隐藏锚点、反向排列、大跨度和 8,192 组。复验图表、辅助读屏、已确认与未确认缓存。公式栏支持 UTF-8 位置、区域、数组、结构化、名称和跨表引用，保留表达式中的绝对与相对轴。
  - [工作表往返](crates/eoc/tests/inputs/sheet_edit.rs)覆盖两类 XLSX、四版 ODS，含合并、样式空白、名称、保护与多表变更。按 [MS-OI29500](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/3c420ebb-6ef1-4b0d-959d-76e88c841c3e)处理位置链接。按 [列宽](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.column)换算，缺字体实测时假设 96 dpi 下最大数字宽 7 px。无法安全投影的源格式拒绝覆盖。
  - [ODF 1.4 第三部分](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html) §9.4、§19.639、§19.646、§19.680–684 约束命名范围、合并和重复项。无基址的新名称用 A1。矩阵与带独立数据的被覆盖单元格拒绝改写。1.2、1.3 无法表达独立错误值时停止转换。按 [表格视图](https://wiki.oasis-open.org/office/Spreadsheet_View_Data)区分横纵。未查明通用拆分距离单位，settings.xml 另存 EOC 的 EMU 距离和默认行列尺寸，保留与显式等值尺寸的区别。其他应用读取这些设置未验证。
  - XLS 导入复用 BIFF8 记录解析。旧格式另存核对损失确认。D10 复验 XLS、XLSX 和 ODS，按已保存的可见行列和继承保护取值，拒绝错误与未确认的公式。此处未重跑筛选或自动计算。独立宿主新增 sdk.table_workbook。桌面宿主交互、完整函数和微软应用对照未验证。
  - 实测树 `63f4cf06`，跨机归档 SHA-256 `f85ee9ffc23d8dcc0cd74f9dd5190bce99ed2905cb63aded5bcb58cb41a723d0`。Rust 1.100.1 工作区 113 个测试程序。Linux x64 和 arm64 各 1,845 项、独立宿主 36 项、发行进程 44 项。Windows x64 为 1,846、37 和三轮各 45 项。三端格式、Clippy、发行检查通过。 三端 Python 各 171 项通过。回放 509 项，47 项通过，462 项未接入。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。
  - Linux x64 清理后余 172.86 GB。Omarchy 根分区原有 25.07 GB 只读，数据盘清理后余 376.21 GB。Mac 系统盘降到 81.19 GB，本项目只占 67 MiB 工具链，无旧产物。仅用原生 CI。06.07 ARM Mac 两次未分配到运行器，第三次已排队。06.08 ARM Mac 等待运行器。 审查后置。
- [x] 07.02 [L264–266](PRD.md#L264-L266) T05–T07 实现引用重映射、依赖图、六种计算操作、循环与迭代、地区数值格式。区分空值、空串、零与错误。复验图表引用与缓存。07.08 复验动态溢出。
  - [引用重映射](crates/eoc-table/src/remap.rs)复用单次文档事务。按行列插删、表名、跨表复制、移动和稳定排序投影公式、名称、图表系列、合并区、验证、条件规则和迷你图。公式键排序必须绑定原快照。拒绝拆散合并区、重复标识、引用冲突和受保护的目标。
  - [计算器](crates/eoc-table/src/calculation.rs)按工作簿维护前向引用和逆向范围索引。按短轴分解范围，整列无需逐格登记。显式栈处理长链。动态引用按实际读取修订依赖，未选分支不求值。用宿主给定的日期序号和种子复现易失计算。支持[自动、排除模拟表、手动、区域、全量和重建](https://learn.microsoft.com/en-us/office/vba/excel/concepts/excel-performance/excel-improving-calculation-performance)。循环按[迭代阈值和次数](https://support.microsoft.com/en-us/excel/change-formula-recalculation-iteration-or-precision-in-excel)停止。停用和未收敛不发布确认值。
  - [模拟运算](crates/eoc-table/src/calculation/scenario.rs)按[单变量和双变量](https://support.microsoft.com/en-us/excel/calculate-multiple-results-by-using-a-data-table)在私有试算中替换输入。调用方用 `register_table` 登记区域。嵌套和循环试算显式失败。数组由锚点占用输出范围，覆盖、越界与重叠返回 [#SPILL!](https://support.microsoft.com/en-us/excel/dynamic-array-formulas-and-spilled-array-behavior)。重算撤销旧成员。缓存按修订、计算轮次和外链版本发布，过期轮次不能覆盖。复验图表失效、间接引用、4,096 层依赖及并发发布。
  - [数值格式](crates/eoc-model/src/format.rs)按 29 个地区标签、24 个专用 LCID、Excel 1900/1904 和 ODF 日期系统显示，空值、空串、零和错误独立。XLSX 复用 XF，按 [numFmt](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.numberingformat) 和[实现限制](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/17d11129-219b-4e2c-88db-45844d21e528)写回。XLS 读取按 [MS-XLS IFmt](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/9017e247-7995-4a9c-96e8-950df24735a2)和行列默认 XF 解析。ODF 按[第三部分 §16.29、§19](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)读写日期、时长及数字样式，无设定时用 1899-12-30。1.2 无法表达的 1.3 属性拒绝降级。
  - 只写已确认结果。未确认时 XLSX 请求重算，ODS 清除旧缓存。未绑定的 ODF 验证和条件样式遇到无法安全改写的引用时拒绝。独立宿主 `sdk.table_calculation` 回放两类 XLSX 手动模式、区域重算、过期拒绝、保存重开和德语格式。07.06、07.07、07.08 分别继续核对函数、计算设置和数组及模拟表文件绑定。未计入大表压测、微软应用或桌面验收。
  - 实测树 `163cc66f`。Linux 归档 SHA-256 `781c74fe8688f9fc03936d1c5bdc3c769e9fc3f3388fdf35ad82d0c3ea86f66d`。Rust 1.100.1 工作区 118 个测试程序。Linux x64 和 arm64 各 1,930 项、独立宿主 37 项、发行进程 44 项。Windows x64 工作区 1,931 项对应 `0a72bea2`，随后只为回放行补齐 SHEETS 标签。最终树 Windows 重跑宿主 38 项及三轮发行进程各 45 项，传输错误 0。三端格式、Clippy、发行依赖、Python 各 171 项通过。回放 510 项中 48 项通过、462 项未接入。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。
  - Linux x64 清理后余 168.99 GB。Omarchy 根分区原有 25.07 GB 只读，数据盘清理后余 376.21 GB。Mac 系统盘低于 100 GB，本机无项目旧产物可清，原生构建留给 CI。06.07、06.08 四项 CI 均通过。审查后置。
- [x] 07.03 [L267–268](PRD.md#L267-L268) T08–T09 实现结构化表、排序筛选、验证规则、条件格式与透视表。验证缓存刷新和源变更。
  - [结构化表](crates/eoc-table/src/structured.rs)按表和列标识绑定标题、数据区、计算列、例外值、汇总和外观。复用公式解析、依赖和 SUBTOTAL。编辑相邻数据时扩表。删除、插入、排序和撤销同步更新公式与筛选边界。[整理操作](crates/eoc-table/src/organize.rs)按原快照执行多键稳定排序、去重、分列、查找替换及选择性粘贴。先核对保护、合并、范围和公式确认状态。整批发布一次。
  - [筛选](crates/eoc-table/src/organize/filter.rs)分别记录手工隐藏和条件排除。按表头计算列偏移，多列取交集。支持集合、空值和[至多两个自定义条件](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.customfilter)。核对 XLSX 隐藏的局部 `_xlnm._FilterDatabase` 和 ODS `table:database-ranges`。转 ODS 时合格的内置名由筛选范围表达。其他隐藏名不转成公开名称。外部查询不执行。
  - [规则](crates/eoc-table/src/rules.rs)按候选值和相对引用试算验证。返回下拉值、输入提示、无效提示和错误级别。条件按优先级叠加文字与填充，处理停止、公式和两到三点色阶。按[数据验证](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.datavalidations)和[条件格式](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/working-with-conditional-formatting)写回两类 XLSX。四版 ODS 和模板按 [ODF 第三部分 §9.4、§9.5、§16.3](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)绑定验证和条件样式。重开时按稀疏区域核对公式和顺序。排序列表、富文本提示、宏及无法重定位的规则保留并拒绝不安全修改。
  - [透视表](crates/eoc-table/src/pivot.rs)绑定源区和结果锚点。行、列、筛选字段和值字段可调序。按数值区间、年月季度日或手工成员分组。支持[十一种汇总](https://support.microsoft.com/en-us/excel/calculate-values-in-a-pivottable)、筛选、小计和总计。区分数据未变、源值改变、公式未确认和缓存不可用。XLSX 读写[透视表、共享缓存和记录](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/working-with-pivottables)。ODS 写数据透视布局和结果。重开后需显式刷新才能生成记录。XLSX 转 ODS 逐锚点报告丢弃缓存，确认后才转换。公式重算和刷新透视表分别验证。无法表达的分组、结构化表转 ODS 和无法保真的对象明确拒绝。
  - 独立宿主 `sdk.table_organization` 读取[合成工作簿](tests/fixtures/analysis.xlsx)，SHA-256 `f860d9960414a7098497c52ce265ba901229c2d81b90349324e0c8dbbee84299`。场景核对源值更改、重新计算、旧透视结果 33,000 和刷新后 45,500、筛选、保存与重开。未计入真实 Excel、桌面拖放或发布验收。
  - 1.4 Extended 的色阶按 [calcext 模式](https://github.com/LibreOffice/core/blob/libreoffice-26-2/schema/libreoffice/OpenDocument-v1.4%2Blibreoffice-schema.rng#L1517-L1579)和[格式示例](https://help.libreoffice.org/latest/en-US/text/scalc/01/05120400.html)保存最小值、最大值、百分比、百分位、值及公式。标准 ODS 拒绝写扩展色阶。无法重定位的扩展保留并限制修改。XLSX 单一隐藏位不能无损区分手工隐藏与同时被筛掉的行，遇到歧义拒绝。核对筛选行在删行后相邻合并。1.3 前 ODF 不写无法表达的分组。BIFF8 导入复用已有值读取能力，不执行外部查询或宏。
  - 实测树 `c8c72fef`。两台 Linux 复核源文件 1,181 份，含依赖 1,571 份。SHA-256 `ef6f9ebb67a8599d36b987cadda57423819daf3b7af1ad780bb109c95fd5542a`。Rust 1.100.1 工作区 124 个测试程序。Linux x64 和 arm64 各 2,052 项，独立宿主各 38 项，发行进程各 44 项。两端通过格式、Clippy、依赖和发行制品检查。回放 511 项中 49 项通过、462 项未接入。Linux 两端及 Windows x64 各通过 172 项 Python 检查。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。
  - Windows 首次构建测试退出 0，Cargo 清理发行缓存时报告删除失败，未给出系统错误，复查目录为空。信息不足。仅清理本项目 Z 盘调试缓存 17.6 GiB。Linux x64 清理后余 166.64 GB。Omarchy 根分区原有 25.07 GB 未写入，数据盘余 376.21 GB。Mac 系统盘不足 100 GB，项目无旧缓存可清。07.02 的四项 [CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52699631773) 均通过。正式审查后置。
  - Windows x64 在同一源树完成 2,053 项工作区测试和 39 项独立宿主测试。发行进程每轮 45 项，连续三轮通过。
- [x] 07.04 [L269–270](PRD.md#L269-L270) T10–T11 实现 CSV/TSV 预览、类型与编码、文本安全输出及打印。保留长编号和前导零。复验 D10 文本数据源。09.08 复验 T11 打印。
  - [文本输入](crates/eoc-io/src/delimited.rs)把编码、分隔、引号、换行和列解释绑定到一次预览。确认时 `Session::import_delimited` 接管已预览的数据，不重读路径。显式 .csv 和 .tsv 在探测中区分，无扩展名的普通文本仍按 TXT 处理。按 BOM 识别 UTF-16 和 UTF-8。可选 GB18030、Big5、Shift_JIS、Windows 949、1252、1251、1258 和 Latin-1。不能解码、不能无损写回、空字符、未闭合引号和闭引号后的多余字符均返回错误。
  - 按 [RFC 4180 §2](https://www.rfc-editor.org/rfc/rfc4180#section-2)处理双写引号、空字段和引号内换行。分列及 D10 邮件合并复用同一记录解析。默认扫描整列。保留前导零、[超过十五位有效数字的标识](https://support.microsoft.com/en-us/office/keeping-leading-zeros-and-large-numbers-1bf7b935-36e1-4985-842f-5dfa51f85fe7)及以公式符号开头的文本。可指定标准、文本、数字、三种日期顺序和跳过。指定数字时报告无效行列。按地区解析数值。用六主格式复验合并数据源。
  - [文本导出](crates/eoc-export/src/sheet/text.rs)绑定单张工作表和快照。可选公式源码、确认值或格式化结果。逐项报告合并、样式、公式和危险前缀。默认拒绝[危险前缀](https://owasp.org/www-community/attacks/CSV_Injection)，显式选用单引号保护或保留。按行合并稀疏单元格与溢出结果，分块编码。取消和失败不更新原件、归属与保存点。
  - [分页](crates/eoc-table/src/print.rs)按 EMU 计算[打印区域](https://support.microsoft.com/en-us/excel/set-or-clear-a-print-area-on-a-worksheet)、重复标题、隐藏、缩放、纸张、方向、边距、分页符与[页顺序](https://support.microsoft.com/en-us/excel/set-the-printing-order-of-worksheet-pages)。[打印输出](crates/eoc-export/src/sheet.rs)核对工作表、版本、确认结果、条件样式、范围与奇偶页。两类 XLSX 绑定内置名称和 [pageSetup](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.pagesetup)。四版 ODS 绑定[打印范围、母版及版面](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html#attribute-table_print-ranges)。ODF 1.2 以总页数 1 表达 1×1。未能解释的版面设置阻止输出和有损转换，不阻止无关单元格编辑。
  - 假设采用严格引号校验。保留横向空白，拒绝无法判断边界的记录。复核样本发现两张表均继承 25 × 19 厘米母版，修正预期并重跑全量。独立宿主 `sdk.table_exchange` 验证预览、分页、安全输出和取消。09.08 继续核对最终 PDF 和打印机结果。
  - 实测树 `d58b7dd1`。两台 Linux 校验源文件 1,207 份，含依赖 1,597 份。SHA-256 `6832568ae338143c70cb60a85f153d1ea28b050a9a0ae0c182814a0da1ab192b`。Rust 1.100.1 工作区 126 个测试程序。Linux x64 和 arm64 各 2,119 项，独立宿主各 39 项，发行进程各 44 项。两端通过格式、Clippy、依赖及制品检查。独立回放 512 项，50 项通过、462 项未接入。Linux 两端及 Windows x64 各 172 项 Python 测试通过。内核 61 项、含桌面 109 项未验证，验收命令各返回 1。Linux x64 清理后余 168.39 GB。Omarchy 根分区原有 25.07 GB，构建及清理在独立数据盘，清理后余 376.21 GB。
  - Windows x64 工作区 2,120 项，独立宿主 40 项，发行进程每轮 45 项，连续三轮通过。07.03 的 [CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52709937255) 在 Windows、两类 Linux 和 Mac arm64 通过。正式审查后置。
- [x] 07.05 [L271–273](PRD.md#L271-L273) T12–T13 实现脚本选区快照与条件批写，核对宿主授权及限时边界。区分传统备注与线程批注。验证一步撤销和锚点迁移。
  - [脚本快照](crates/eoc-table/src/script.rs)绑定文档、选区方向、工作表、修订、计算轮次和外链版本。只交付已确认值及公式。保留文本类型和溢出归属。拒绝合并区。限制选区 10,000 格、单段 UTF-8 文本 32,767 字节、值及公式共 4 MiB。宿主另按整个协议消息限长。
  - 批写按行列定位。检查重复坐标、类型、非有限数、空字符、公式、溢出区及保护。预演整批写入，按试算结果复核有效性与显示格式。按列测量实际字形，计入选区外有值的行。列宽向上取整，按目标格式限制上界。预演不发布计算轮次。提交前再核对版本，一次撤销恢复值、表头字重和列宽。稀疏字重贯穿网格、粘贴、打印及两类 XLSX 与四版 ODS 存储。
  - 只读宿主 `b5ba82aa` 的 `docs/r-macros.md`、`apps/ely-table/src/book.rs` 与 `macros/{mod,files,rscript,runner,contain}.rs` 确认每次启动及成功载入外部脚本后首跑均确认。拒绝不消耗确认，用户点击后用本机 `Rscript --vanilla`。禁止自动安装。运行限时 30 秒，取消或关闭按进程组或 Windows Job 终止。完整协议由宿主校验。未启动用户脚本，未实测桌面授权或停止。宿主测试带跳过条件，不能计入内核实测。
  - 备注和线程共用单元格锚点。`cell_note_visible` 区分传统备注的显隐和只读线程。插入、编辑、隐藏、删除、撤销、排序、移动、增删行列及副本均核对作者、时间和锚点。两类 XLSX 读写[传统备注](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/e9edd17d-6abd-4eb4-8099-26c53991de54)，保留[线程批注](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/)人员、父子回复和解决状态。四版 ODS 对照 [office:annotation](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html#element-office_annotation)。拒绝不能无损表示的线程转换。六配置间 30 个方向核验传统备注。
  - 假设 Strict 的备注显隐、传统备注非零毫秒时间使用可忽略扩展保留。第三方显示未验证。首轮全量触发旧测试拒绝表格备注，改以保存、重开、属性及目标验证，保留演示文稿拒绝断言。独立回放 `sdk.table_comments` 和 `sdk.table_script`。实测树 `22b3ac6c`，Linux 校验 1,227 份源文件，含依赖 1,617 份，SHA-256 `5a97a9fd756cb9888201df873ad0c0592bc791187a3db5e0a0c38bea9fed3279`。Linux x64 与 arm64 各 2,170 项，独立宿主各 41 项，发行进程各 44 项。两端通过格式、Clippy、依赖和制品检查。回放 514 项中 52 项通过、462 项未接入。Linux 两端及 Windows x64 各通过 Python 172 项。Windows 内核 61 项、含桌面 109 项仍未验证，两条验收命令各返回 1。Linux x64 清理后余 171.07 GB。Omarchy 根分区原有 25.07 GB，独立数据盘清理后余 376.21 GB。07.03 四项 CI 已通过。
  - Windows x64 在 Z 盘通过 2,171 项、独立宿主 42 项、发行进程连续三轮各 45 项，传输错误 0。回放 52 项通过、462 项未接入。格式、Clippy 和导入检查通过。首次测试进程返回 0，但 Cargo 清理旧发行缓存目录告警，未采用该轮结果。共享盘拒绝原因信息不足。按项目边界清理 Z 盘本工作区旧调试产物 10,561 个、14.7 GiB 后完整重跑通过。07.04 四项 CI 已通过。审查后置。
- [x] 07.06 [L274–277](PRD.md#L274-L277) 建立函数清单。实现基线和必测函数全部类别、别名、参数、数组广播、错误顺序与真实求值。逐函数核对参考值。按 03.01 清单逐项记录实现、格式和断言。分组核对算术与逻辑、文本与日期、统计与财务、工程与数据库、查找与引用、数组与矩阵。
  - [函数清单](specs/functions.tsv)登记 99 个可求值名称（含 STDEV 与 STDEV.S）及 4 个明确拒绝的名称 DDE、CUBEVALUE、WEBSERVICE、TRANSLATE。按[函数索引](https://support.microsoft.com/en-us/excel/excel-functions-alphabetical)及单项来源核对参数、空值、强制转换、错误顺序、数组形状、单位、误差和实际类型。执行每行的公式。参数提示覆盖 96 个有参数的名称，另 7 个无参。清单与实际调度及 PRD 必测集合交叉验证。
  - [基线对应表](tests/functions/baseline.tsv)按原始编号关联 190 项、66 个名称与 31 个测试入口。181 项求值、3 项缓存、3 项提示、2 项限制、1 项不支持。75 项无其它待验条件，115 项仍涉及宿主操作、样本、步骤、规模、保存或外部环境。缓存和提示均不计真实求值。独立测试宿主 `sdk.table_functions` 在六种工作簿配置核对输入、编辑、重算、保存重开、分支和错误。
  - 求值用有界任务栈，LET、LAMBDA 绑定局部名称，条件、查找和空数组分支按需执行。核对数据库筛选、统计、财务、工程单位、矩阵、引用与数组。按 [OpenFormula](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part4-formula/OpenDocument-v1.4-os-part4-formula.html) §6.16.18 表 24 的天文单位及角度计算秒差距，约为 30,856,775,812,815,532 米，与 IAU 2015 定义相差约 6.8×10⁻¹¹。Excel 使用的精确常量信息不足，保留差异，未据此放宽验收容差。
  - [MS-XLSX §2.2.3](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/5d1b6d44-6fc1-4ecd-8fef-0b27406cc2bf)及 [XMATCH 存储名](https://xlsxwriter.readthedocs.io/working_with_formulas.html#formulas-added-in-excel-2010-and-later)核对 Excel 扩展前缀、工作表函数和局部变量。ODS 读写标准名与 [COM.MICROSOFT 扩展](https://help.libreoffice.org/latest/en-US/text/scalc/01/func_xlookup.html)，无法表示 LAMBDA 时拒绝。授权刷新后按快照读取外部工作簿的类型值、工作表范围及 INDIRECT。重开不恢复授权，不能据内置缓存确认外部结果。重排前核对间接引用，无法证明定位稳定则拒绝。
  - 保存时按原包模型计算跨事务差集，沿依赖淘汰旧缓存。ODS 核对 6 个受影响及 3 个无关缓存，XLSX 标明需要全算。两类 XLSX 各核对 500 行三次编辑、保存、重开。Transitional 大样本按第三次输入核对 20,000 行、40,017 个标量缓存及两个待算锚点，重开全算核对 40,019 个公式和溢出值。多格溢出写出在本项仍明确拒绝，交 07.08。未完成桌面性能验收。
  - 实测树 `691a807c`，Linux 校验 1,267 份源文件，含依赖 1,657 份，SHA-256 `b9d09611fddde30865e7f669dd0f9f2d95691f6f5e53f19bda04442cca5c0fa1`。Linux x64 与 arm64 各通过 2,269 项、独立宿主 42 项、发行进程 44 项及格式、Clippy、依赖和制品检查。回放 515 项中 53 项通过、462 项未接入。Linux 两端与 Windows x64 各通过 Python 175 项。Windows 验收两命令返回 1，内核 61 项、含桌面 109 项未验证。Linux x64 清理后余 170.09 GB。Omarchy 根分区原有 25.07 GB，独立数据盘余 376.21 GB。
  - Windows x64 在 Z 盘通过 2,270 项、独立宿主 43 项，发行进程连续三轮各 45 项，传输错误 0。格式、Clippy、制品及回放检查通过。临时副本已清理。07.05 的 Windows 及 Linux 两架构 CI 通过，macOS arm64 作业仍在运行。审查后置。
- [x] 07.07 [L278–279](PRD.md#L278-L279) 实现日期制、序号 60、精度选项、计算属性和地区转换。验证 15 位边界、显示精度确认及存储值。
  - [日期制](https://support.microsoft.com/en-us/excel/date-systems-in-excel)由工作簿提供。网格、文本输出、公式、数字格式和外部引用读取同一设置。Excel 1900 制单独保留序号 60，拒绝将不存在的 1900-02-29 当作 ISO 日期。XLSX 支持数值和 `t="d"`，未支持带时区偏移的转换。ODS 保留自定义原点，改原点时重写日期文本并保持数值。按 [OpenFormula §6.10.9](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part4-formula/OpenDocument-v1.4-os-part4-formula.html)截断 EDATE 的月份。核对跨闰年、金融函数、日期条件、外部授权数据失效和地区显示。
  - XLSX 按[计算属性](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/9a86ba92-3c7d-4538-a7ae-4c262aab614d)读写模式、保存与打开策略、强制全算、计算版本、精度和迭代，区分版本缺省与 0。ODS 按[第三部分 §9.4、§19.670](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)处理空日期、显示精度、迭代。迭代缺省采用 100 次和 0.001。转换时逐项报告无法表示的设置及重算需求。非对应原点、已知会改变日期的早期序号拒绝转换。任意公式内部常数的日期含义信息不足，未证明跨应用等价。
  - [以显示精度为准](https://support.microsoft.com/en-us/excel/change-formula-recalculation-iteration-or-precision-in-excel)先用快照列出受影响单元格、变更前后值和公式数，再按版本提交确认。未确认或版本过期拒绝。宿主确认界面未验证。小数、百分比、分数、科学计数法、日期与缩放共用[格式解释](crates/eoc-model/src/format.rs)。已启用时，值或相应格式改变才更新存储值。公式结果先按本格格式舍入再传给依赖。独立宿主 `sdk.table_precision` 在六种配置核对 7.3125、7.2、7.32 及保存重开。
  - 按[微软浮点说明](https://learn.microsoft.com/en-us/troubleshoot/microsoft-365-apps/excel/floating-point-arithmetic-inaccurate-result)区分 15 位输入与原 XML 数值。验证 20 位文本标识、16–17 位序列化值、正负零、极小值及近零相减。末层加减的抵消判定按[独立测量](https://docs.grid.is/apiary/explain/excel-floating-point-arithmetic/)取 50 位指数差，尚无本机 Excel 对照。首轮三平台复现合并区变化清空 ODS 公式缓存。修正公式自身失效依据，保留依赖传播。Windows 首轮另见 18,197,993,528 字节缓存触发旧构建目录清理警告。核对目录与预演结果后，清理本项目 Z 盘调试产物 11,211 个、15.4 GiB。
  - 实测树 `fcb2dd68`，Linux 校验 1,285 份源文件，含依赖 1,675 份，SHA-256 `dad0f3aaeab04fd858af893a76d9a9b4438f1e3e71dcaf99e346f5557aa4c1fc`。Linux x64 与 arm64 各通过 2,324 项、独立宿主 43 项、发行进程 44 项及格式、Clippy、依赖和制品检查。回放 516 项中 54 项通过、462 项未接入。Linux 两端与 Windows x64 各通过 Python 175 项。Windows 验收两命令返回 1，内核 61 项、含桌面 109 项未验证。Linux x64 清理后余 166.11 GB，另有并行验证。Omarchy 根分区原有 25.07 GB，独立数据盘余 376.21 GB。
  - Windows x64 在 Z 盘通过 2,325 项、独立宿主 44 项，发行进程连续三轮各 45 项，传输错误 0。格式、Clippy、制品及回放检查通过。临时副本已清理。07.05 与 07.06 的四个 CI 目标均通过。审查后置。
- [x] 07.08 [L280–283](PRD.md#L280-L283) 实现六类公式、引用调整、动态溢出和模拟运算表。核对阻挡、清理、数值容差和精确断言。
  - 移动、覆盖与转置单元格时按 Excel 的 460 例实测调整引用，被覆盖的引用变为 `#REF!`。单元格文字首尾空格在 XLSX 中逐处保留，Excel 打开 8 份工作簿核对 16 处文字。
  - [共享公式与数组](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.cellformula?view=openxml-3.0.1)按工作表、锚点、范围和实际成员登记。普通覆盖格保持独立，共享成员变化按展开公式保留其余格，写出前逐项校验相对平移。固定数组拒绝局部改写，按声明尺寸裁切、广播或补 `#N/A`。结构化表和计算列参与复制、填充、调整与扩展。跨格式无共享组时展开，报告结构差异。
  - [动态数组](https://support.microsoft.com/en-us/excel/dynamic-array-formulas-and-spilled-array-behavior)保留锚点，越界、相互阻挡、合并和表内限制均在发布前校验。收缩仅清理原来的计算结果。XLSX 按 [cm 基数](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/2fd4e47f-0965-4c60-95bd-cff980b6c325)关联 [XLDAPR](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/3dd44d53-847b-402f-a8c7-41a85024caf7)，保留 `_xlfn.SINGLE` 与 `_xlfn.ANCHORARRAY`。未支持的[扩展错误缓存](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/7a27b5fb-48a8-4a1c-b67a-2ca5edc07514)清除后请求全算。ODS 按[矩阵属性](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)登记固定范围。标准中动态与固定的完整区分信息不足。按已识别的数组根函数和溢出引用判定动态，扩展运算符沿用 COM.MICROSOFT，第三方应用未验证。
  - 模拟运算表绑定模板、行列标题和输入格。XLSX 双变量 r1 为行输入、r2 为列输入。ODS 按 [OpenFormula §6.14.10](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part4-formula/OpenDocument-v1.4-os-part4-formula.html)处理本表相邻矩形的 MULTIPLE.OPERATIONS，左列替换在前。无法还原的布局拒绝。分别核对单变量、双变量、自动、手动和排除模拟表模式。
  - [数值回归](crates/eoc-table/tests/numeric_contract.rs)先判符号、零、极值、整数、文本、布尔值、错误及数组形状，再核有限数容差。额外核对容差内不同键的分支、匹配、排序和正负半分两侧的金额与显示。未代替 Excel 对照。独立宿主 `sdk.table_arrays` 在六种配置实测两级溢出、阻挡、恢复与保存重开，三次求和为 52、90、22。20,000 行样本验证多格溢出及重开重算。
  - 验证中修正共享范围内普通覆盖格误锁、ODS 空从格残留及引用矩阵错误值的转换。按 ODF 1.4 第三部分 §19.389 读写带类型的普通错误缓存。较早版本保留公式，无法证明可表示的错误缓存不写。
  - 实测树 `82e7c95c`。Linux 校验 1,309 份源文件，含依赖 1,699 份，SHA-256 `dc74a217a2991f1edac836f0ac0edfea521f29b054a8143d3fded4275f9a265d`。Linux x64、arm64 各通过 2,395 项、独立宿主 44 项、发行进程 44 项。Windows x64 在 Z 盘通过 2,396 项、独立宿主 45 项、发行进程三轮各 45 项，传输错误 0。三端格式、Clippy、制品检查与 Python 175 项通过。回放 517 项通过 55 项，462 项未接入。Windows 验收命令返回 1，内核 61 项、含桌面 109 项未验证。临时构建副本已清理。Linux x64 余 166.69 GB，Omarchy 根分区原有 25.07 GB，独立数据盘余 376.21 GB。审查后置。
- [x] 07.09 [L284–290](PRD.md#L284-L290) 分块流式读写，复用公式和范围索引。重建依赖，按实际影响失效。验证计算链缺失、错误与共享扫描。
  - 复用每 64 行的稀疏块。XLSX [共享字符串](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/working-with-the-shared-string-table)、单元格格式及对应字体按引用解码。ODS 按名称解析数字格式。保留同文不同字体、上标和下标。整列格式按区域写出，清除一个单元格后保留例外。两类 XLSX 与四类 ODS 双向转换，重开核对末行、末列、整列格式及中间例外。
  - `Package` 与 `Session` 的工作簿打开、按需加载及编码接受进度回调。ZIP 读写每 64 KiB 检查取消，XML 和物理行列按批检查。取消不提交加载批次，恢复文件游标。记录包索引、已解码部件、稀疏模型及临时文件的逻辑字节峰值。内存路径未创建临时文件。统计不含分配器开销、XML 树、压缩缓冲区或进程总占用。
  - [计算链](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/working-with-the-calculation-chain)按实际工作表 ID 解析。缺失、错误顺序、过期及重复记录不决定依赖。编辑后安全移除失效的链、专属关系和类型声明。不能确认独占时拒绝破坏原包。填充时按位置校验相对引用，共用表达式。120 格用例解析一次、复用 119 次。单改第 41 格，其他公式保留。
  - [增量依赖](crates/eoc-table/tests/incremental_dependencies.rs)与保存前过期检查共用绑定规则。复验名称、插删、三维引用、可见性、动态范围、整行整列、溢出、手动模式及合并。无法证明局部范围时记录扩大原因及公式数。修正 ODS 合并普通公式格时误清未变缓存的问题。
  - [同轮扫描](crates/eoc-table/tests/shared_scans.rs)按取值范围与匹配规则共用索引。重复键、首末匹配、近似、通配符、隐藏、错误和类型变化与逐项求值对照。4,096 行、153 条整列公式，全算和重建各读取 12,288 个源值。独立宿主 `sdk.table_sparse` 在六种配置写入末行、末列，核对重算范围、取消和重开。未计入桌面或外部应用实测。
  - 实测代码树 `4ba864c7`。Windows x64 和 Linux x64、ARM64 运行 Rust 1.100.1。148 个测试程序，Windows 2,448 项、Linux 各 2,447 项。独立宿主 Windows 46 项、Linux 各 45 项，发行进程 Windows 三轮各 45 项、Linux 各 44 项。三端格式、Clippy、发行导入检查、175 项 Python 测试通过。回放 518 项中 56 通过、462 未接入。内核 61 项、含桌面 109 项未验证。审查后置。
  - 两台 Linux 校验 1,330 个项目文件及 390 个依赖文件，传输 SHA-256 `39a5238fb49ae3efe724803ea7a0362fe7396c1803a80174a5b754a85833c1d8`。清理后 x64 系统分区余 167.70 GB，ARM64 独立数据盘余 376.21 GB，根分区余 25.06 GB。未向根分区放入构建。
  - Windows 首轮调试测试及宿主通过。Z 盘项目缓存达 19,633,647,974 字节。Cargo 回收旧发行目录时报警，脚本中止。现场仅余空目录，原因信息不足。先核对清单与路径，限定本项目 x64 调试产物，清理 11,824 个文件共 16.4 GiB 后完整重跑通过，无清理警告。
- [x] 07.10 [L291–294](PRD.md#L291-L294) 实现确定性并行、固定上下文、取消和按轮次发布。验证深链、迭代、编辑竞争及过期结果丢弃。
  - [独立计算块](crates/eoc-table/src/calculation/parallel.rs)按脏公式依赖分层。每块最多 64 个同形公式。连续读取稀疏输入，区分空格、文字、逻辑、数值和错误。分片独占结果区，层间按地址发布。四则、比较及短范围归约复用标量操作、归约顺序和错误选择。数组、动态引用、条件分支与不能证明独立的表达式由求值器按实际访问调度。记录层数、块数、公式数、参与线程数、读取段、空格及错误数。
  - [依赖调度](crates/eoc-table/src/calculation/schedule.rs)用显式栈处理长链和环，只处理实际命中的依赖。按工作表、行、列顺序迭代，初值依次取上轮数值、文件数值和零。固定数组每轮更新整块并核对每格类型与最大变化。分别记录禁用、收敛、达上限，估计值不计确认。动态数组环无法证明输出尺寸时不确认。1 MiB 栈运行 16,384 格深链和 2,048 格环。
  - [固定上下文](crates/eoc-table/tests/fixed_context.rs)核对时钟、日期制、地区转换、函数嵌套位置及随机源。先用显式地区，再取文档语言。缺省或 `und` 沿用 EnUs，无法识别的标签报错。固定种子结合工作表、格位和调用路径分配序列。地区或迭代参数改变则重建。未与外部应用比较独立随机数列。
  - [按轮发布](crates/eoc-model/src/document/calculation.rs)分批检查取消，持锁复核文档修订、外部版本和票据。已提交输入保留。核对数组、归约、写回途中取消、并发编辑、旧票据及外链失效。图表、透视、脚本、打印与 TSV 独立读取同一轮。独立宿主 `sdk.table_parallel` 对比 1 和 4 线程，384 行、1,542 条公式，其中 1,536 条经过 3 层、24 块，复核编辑前后总数、空格、错误位置和取消。
  - 实测代码树 `aec48e93`。Windows x64 和 Linux x64、ARM64 运行 Rust 1.100.1。154 个测试程序，Windows 2,486 项、Linux 各 2,485 项。独立宿主 Windows 47 项、Linux 各 46 项，发行进程 Windows 三轮各 45 项、Linux 各 44 项。三端格式、Clippy、发行导入检查、175 项 Python 测试通过。回放 519 项中 57 通过、462 未接入。内核 61 项、含桌面 109 项未验证。审查后置。
- [x] 07.11 [L295–301](PRD.md#L295-L301) 区分计算状态、公式与缓存。验证手动及自动保存、未知函数、缺失外链、分支、跨簿隔离和重开。
  - [计算状态](crates/eoc-model/src/document/calculation.rs)按位置保留已计算、文件缓存、过期、计算中、未计算和失败。合法错误仍是本轮结果。活动票据失效、取消或释放后清除计算中状态。未获确认的数组范围按区域拦截，禁止把从属格当空白。排序、筛选、图表、透视、脚本、打印和 TSV 读取同一结果，保留显式打印原式。
  - [保存前计算](crates/eoc/src/files.rs)按文档模式与保存前重算设置调度，核对修订、外链、目标和源文件变化。自动重算失败不生成覆盖计划。手动和排除模拟运算表时分别核对冷缓存、已变依赖及实际分支。保留未知原式，未选分支不制造失败。准备成功后由写入结果确认保存点，旧快照仅能显式另存。
  - 依据 [公式与缓存](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/working-with-formulas) 和 [单元格公式](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.cellformula?view=openxml-3.0.1)。XLSX 在公式上标记 `ca`，工作簿记录 `calcCompleted=0` 和 `fullCalcOnLoad`，保留可辨来源的旧值。只设置加载时全算或单独的易失标志不证明过期。ODS 保存未确认公式时清除旧显示和缓存，原格式不能表达延后计算时返回重算或另存。日期制转换保留旧值来源并重新计算。
  - [保存回归](crates/eoc/tests/inputs/workbook_save.rs)覆盖两种 XLSX 和四种 ODS，比较增量、全算、重建、撤销重做与重开。独立宿主 `sdk.table_save` 交替保存自动与手动工作簿，核对公式、值、来源、模式隔离与拒绝覆盖。
  - 实测代码树 `20f63d41`。Windows x64 和 Linux x64、ARM64 运行 Rust 1.100.1。158 个测试程序，Windows 2,530 项、Linux 各 2,529 项。独立宿主 Windows 48 项、Linux 各 47 项，发行进程 Windows 三轮各 45 项、Linux 各 44 项。三端格式、Clippy、发行导入检查、175 项 Python 测试通过。回放 520 项中 58 通过、462 未接入。内核 61 项、含桌面 109 项未验证。审查后置。
  - Windows 首轮缓存 21,377,378,506 字节，Cargo 在回收旧发行目录时报告系统错误 145，脚本中止。现场该目录已不存在。共享盘拒绝原因信息不足。按清单核对本项目调试产物并清理 12,574 份共 17.7 GiB，完整重跑通过。07.08、07.09 和 07.10 的四项 CI 已通过。
- [ ] 07.12 [L277](PRD.md#L277) 补齐全部 Excel 工作表函数。现有 99 个可求值名称，DDE、CUBEVALUE、WEBSERVICE、TRANSLATE 明确拒绝。按 Excel 实测冻结答案，逐函数核对类型转换、数组、错误顺序和显示结果。
  - 513 个工作表函数各试一例，380 个与 Excel 一致，1 个不同，为依赖系统代码页的 `CODE("中")`，132 个未求值，其中财务 50 个、工程 49 个、服务 10 个。受保护工作表中的公式随输入重算，与 Excel 一致。公式停止溢出后不再残留旧值。
  - 已求值 292 个函数。新增 193 个数学、统计与兼容函数，冻结的 147,045 项对照中 17 项不同，全部 261,612 项中 131 项不同，逐项列于[差异表](tests/functions/excel-differences.tsv)和[测试](crates/eoc/tests/excel_answers.rs)。`FORECAST.ETS` 四个函数未求值。文本、日期、查找、财务、工程与新数组函数未完成。
- [ ] 07.13 [L196](PRD.md#L196) 补齐传统图表：堆积、百分比堆积、三维、气泡、雷达、股价、曲面、复合饼图、误差线、涨跌柱和图表样式。现有七种，XLSX 遇到堆积图时不读入。三应用共用并与 Office 核对。
  - 数据透视图、多级分类标签与字段按钮按 Excel 保存的数据点绘制，刷新透视表时同步。89 份对照文件中 45 份各项一致，3 份不同，41 份未绘制。按钮尚不能点击。含不支持对象的工作表不再丢失图表。位置、字体与图像未比较。
  - 与 Excel 写出的 89 份图表文件核对系列、数值、标签、坐标轴与标题。42 份全部一致，2 份有差异，45 份不能绘制，即传统 34 种、新式 7 种与数据透视图 4 份。764 条自动坐标轴全部一致。位置、字体与图像未比较。
  - 不认识的选项不再隐藏图表，图表引用随单元格移动，工作表 PDF 中的图表为矢量与文字。首次与 Excel 核对 40 份，系列、数值、名称和标签无差异，自动坐标轴不同。
  - 柱、条、线、面积支持堆积与百分比堆积，另支持对数与日期轴、逐点标签、渐变和主题色。外观未与 Excel 核对。
- [ ] 07.14 [L196](PRD.md#L196) 实现新式图表：瀑布、树状、旭日、直方、排列、箱形、漏斗和地图。读写 `cx:chart`，与 Excel 核对数值和外观。
  - 地图按用户 2027-01-01 的决定使用中国官方地图数据。先核实来源、审图号和随开源代码分发的条款，核实前不加入数据，文件中的地图保留原样并具名报告。
- [ ] 07.15 [L267](PRD.md#L267) 补齐 XLSX 条件格式的全部规则、色阶、数据条和图标集。现只编辑单元格比较和公式两类规则。与 Excel 核对命中、优先级和外观。
  - 不能求值的规则只略去自身外观，并按区域、类别和原因列出。Excel 写出的 241 份工作簿中 239 份可完整显示。
- [ ] 07.16 [L268](PRD.md#L268) 实现数据透视图、切片器、日程表、表单控件和单元格复选框。操作后同步数据、筛选和图表，与 Excel 核对行为和保存重开。

## 8. 演示文稿内核

- [x] 08.01 [L302–312](PRD.md#L302-L312) S01–S05 实现页面、母版、文字、对象和可编辑结构。验证稳定页 ID、嵌入工作簿和原件保留。实现 PPT、POTX、OTP、PPSX 导入。复验 04.06、05.03、05.06。
  - [页面模型](crates/eoc-model/src/slide/pages.rs)按稳定页 ID 插入、隐藏、复制、移动和删除。页面复制重映射内部对象、组、连接线、图表数据源、批注、自链接、计时器。独立对象和副本各自保存。按 ID 维护分节起点、重复页自定义顺序和超链接。覆盖整稿及分批打开、旧快照、撤销、重做、重开。尺寸使用 EMU，宽高确定方向。
  - [母版与版式](crates/eoc-model/src/slide/design.rs)逐属性合并主题、色板、母版、版式、占位符与页面覆盖，保留局部直接格式。按段落处理列表、缩进、制表位、分栏、旋转、边距、垂直对齐、自动缩小、适配形状及溢出。[文字绘制](crates/eoc-render/src/graphic/text/slide.rs)复用字形、编号和制表位。组合内连接点按投影绘制。08.04 复验备注、讲义和尺寸适配。
  - [对象编辑](crates/eoc-model/src/slide/arrange.rs)覆盖多选、位置与尺寸锁、层序、分组、拆组、对齐、匹配尺寸、分布、旋转、裁剪、连接线、吸附和参考线。[辅助技术](crates/eoc/tests/slide_access.rs)按真实层序返回标题、名称、替代文字、组内隐藏与锁定、聚焦、成员投影边界及可见表格。图表隐藏底表不进入读序。首轮实测发现 ODP 复制将未引用组名 R1 改成 eoc4。现仅重绑页名、锚点和引用名，保留未引用的显示名。
  - [原生结构](crates/eoc-io/src/slides/structured.rs)与 [ODP](crates/eoc-io/src/odf/slides/structured.rs) 共用表格、图表、嵌入数据源和图框。修改表格与系列后验证实际部件、显示缓存与重开数据。复杂图示不降为可编辑预览图片。两次修改相邻表格后，核对原始关系、图示与替代图字节。
  - [二进制 PPT](crates/eoc-io/src/legacy/ppt.rs)沿当前编辑记录和持久对象目录读页、对象、文字、图像和几何。复用 CFB，压缩对象使用已有 flate2 的 zlib-rs 后端。导入另存及跨格式转换先列差异。验证 POTX、OTP 无目标新稿，PPSX 只读放映用 `edit_slideshow` 生成无路径 PPTX，原稿保持只读。独立宿主 `sdk.show_structure` 覆盖两种 PPTX 和四种 ODP，复验 04.06、05.03、05.06 的演示调用。
  - 依据 [MS-PPTX 页面参考线](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-pptx/8337099d-6e28-412e-a45d-4c9710931d70)、[扩展参考线](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-pptx/9ca7eff3-ea78-4547-9aaf-c18ca5e8319a)、[ECMA-376](https://ecma-international.org/publications-and-standards/standards/ecma-376/) 和 [ODF 1.4 第 3 部分](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)。PPTX 保留参考线编号和颜色，按每英寸 576 单位换算。ODP 的 `SnapLinesDrawing` 按百分之一毫米换算，参考 [Apache OpenOffice](https://github.com/apache/openoffice/blob/trunk/main/sd/source/ui/view/frmview.cxx#L413-L442) 及 [Calligra](https://github.com/KDE/calligra/blob/master/libs/flake/KoGuidesData.cpp#L142-L179)。ODP 未找到原生章节定义。对章节、冲突的共享参考线、不能无损表达的透明度或变换、未知依赖明确拒写。08.03 继续处理备注和批注，08.05 复验跨稿及复合变换。
  - 实测代码树 `8a198ce6`。Windows x64 和 Linux x64、ARM64 运行 Rust 1.100.1。162 个测试程序，Windows 2,612 项、Linux 各 2,611 项。独立宿主 Windows 49 项、Linux 各 48 项，发行进程 Windows 三轮各 45 项、Linux 各 44 项。三端格式、Clippy、发行导入检查、175 项 Python 测试通过。回放 521 项中 59 通过、462 未接入。内核 61 项、含桌面 109 项未验证。审查后置。
- [x] 08.02 [L313–315](PRD.md#L313-L315) S06–S08 实现动画、切换、媒体编辑与预览。验证参数、撤销和未知效果保留。
  - [动画编辑](crates/eoc-model/src/slide/animation.rs)按页保存目标、触发器、文字分步、方向、时长、延时、缓动、重复、自动反向及结束行为。事务校验目标和书签。复制页重绑对象、媒体和触发器。对照 [宿主 14 项预设](https://github.com/ELY-Open-Source/ElyOffice/blob/b5ba82aaec06cf998e4731b5cd3c209e4f0bc005/crates/ely-lok/src/show/motion.rs)、[MS-OI29500](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/498c3cfa-652c-49b3-a82c-33fd94468af8) 和 [动作路径](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.presentation.animatemotion?view=openxml-3.0.1)。PPTX、PPSX 及 ODP 分别按时间节点和 SMIL 解析，未知依赖不作为独立已知效果执行。
  - [时间轴](crates/eoc-show/src/timeline.rs)绑定快照。按单击、对象、书签或入页组计算，沿分段路径按长度采样。字素、单词、段落及结构对象分开返回。使用相同投影处理点选和预览。按层序合成 CPU 预乘 RGBA8 图块，过期帧、取消、无效几何或超限明确失败。复杂时间树及交互次序由 08.06、08.07 继续复验。
  - [切换](crates/eoc-model/src/slide/transition.rs)覆盖十个预设、逐页及全部应用、定时、一步撤销、未知效果保留和实际像素预览。显式时长优先，只有相对速度时以 500、1000、1500 毫秒预览，不回写假定值。[ODF 1.4 第 3 部分](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html) §20.237–245 区分页面展示时间和转场时长。ODP 全局单击设置不能无损表达逐页矛盾配置，拒绝该写出。Morph、自动翻页与返回语义在 08.08。
  - [媒体](crates/eoc-model/src/slide/media.rs)区分嵌入、绝对、相对、在线和失效地址。海报复用图形裁剪。按单个实例替换、重新绑定、撤销并保留其他媒体。PPTX 末尾裁剪按原片尾偏移处理，原生字幕保留轨道 ID。参照 [MS-PPTX 裁剪](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-pptx/c835eea3-fd6f-4055-8a57-92b193b7b2e3)和[字幕轨](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-pptx/d6e01ce6-91b3-4065-88d4-257fca7eb817)。ODP 采用 draw:plugin 和 draw:param。额外播放参数、字幕和书签使用 EOC.* 参数，其他阅读器对这些字段的支持未知。[SMIL 媒体标记](https://www.w3.org/TR/SMIL2/smil-timing.html)关联已知媒体。转换后重开逐项比对对象、动画触发源、切换和媒体。
  - [播放控制](crates/eoc-show/src/media.rs)仅接收嵌入字节或与快照及对象匹配的本地授权。播放器按时间戳对齐裁剪区间，支持暂停、定位、循环、回卷、音量、淡入淡出、[WebVTT](https://www.w3.org/TR/webvtt1/) 和书签。迟到回调作废。失败返回页、对象和原因。以两秒自制 MP4 测试控制时钟。平台解码、出声和硬件同步待 08.09 验证。
  - 独立宿主 `sdk.show_motion` 在两种 PPTX 和四种 ODP 中建稿并保存，重开后比较预览和放映的三处透明度、转场计时、媒体字节、书签及定位后旧回调。
  - 首轮实测发现同页复制、海报替换、ODP 段落锚点和未解析书签的从属效果问题。现保留原件关系，为副本新建媒体关系。修改普通段内文字保留其 XML ID。无法绑定的后续同时或之后播放效果跟随未知前项保留。ODP 未找到列表级别、图表系列和分类动画的等价写法，保留输入或拒绝不等价写出。
  - 三端首轮 2 项首屏回归定位到读取媒体时提前解压了视频。改为分批打开时保留 MIME 和包内路径，按快照和对象读取。海报即时校验。损坏视频在读取、转换或编码时报错。实测 Z 盘构建缓存超过 23 GB，共享盘清理目录失败。核对本项目范围后执行 agents.md 的调试清理，移除 13,341 文件共 19.3 GiB。
  - 实测代码树 `b6d7ee53`。Windows x64 和 Linux x64、ARM64 运行 Rust 1.100.1。170 个测试程序，Windows 2,680 项、Linux 各 2,679 项。独立宿主 Windows 50 项、Linux 各 49 项，发行进程 Windows 三轮各 45 项、Linux 各 44 项。三端格式、Clippy、发行导入检查、175 项 Python 测试通过。回放 522 项中 60 通过、462 未接入。内核 61 项、含桌面 109 项未验证。[07.11 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52756168093) 与 [08.01 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52760034269) 各四目标通过。审查后置。
- [x] 08.03 [L316–320](PRD.md#L316-L320) S09–S12 实现放映控制、审阅、双屏、范围输出和预检。验证对象定位与私密信息隔离。09.08、09.09 复验 S11 全量与范围输出。
  - [放映会话](crates/eoc-show/src/session.rs)锁定已提交的只读快照。支持窗口、全屏、首张、当前页、自定义顺序、重复页、隐藏页直达、上一步、上一页、下一步、下一页、跳页、黑屏、指针、独立倒计时和退出。转场与主序列结束后才起算等待。同一时刻的按键与定时合并一次，延后 1 毫秒的独立按键仍生效。绑定与断屏先撤销旧表面，目标不明时暂停，镜像时只显示观众画面。演讲者读取备注、批注、回复、当前和下一页及计时。宿主绘制窗口和控件。08.08、08.10 继续验证导航、完整重建与授权计分板。
  - [审阅](crates/eoc-model/src/comments.rs)跟随页 ID。新增、修改、解决、回复和删除更新所属页。复制页后两份独立。覆盖原生 [PPTX](crates/eoc-io/src/slides/review.rs) 备注、传统及现代批注和 [ODP](crates/eoc-io/src/odf/slides/review.rs) 备注与注解。PPTX 嵌套回复的上级索引用 EOC 扩展，其他阅读器可能只显示平级回复。ODP 1.4 支持根批注，1.4 Extended 支持回复与解决。1.2、1.3 不写入新增批注。无法表示的线程拒绝写出。
  - [预检](crates/eoc-show/src/preflight.rs)按页序输出字族、缺字区间、缺失媒体、外部引用、无效动作、未知对象及播放失败。区分未测与失败。载入母版按继承、覆盖和显示状态标明受影响的页面。SDK 拒绝过期版本及异稿对象。外部引用只读取地址信息，不打开文件和网络。损坏的必需包部件仍在打开时拒绝。
  - [可编辑范围](crates/eoc-io/src/conversion/range.rs)先判定所选页及额外依赖。沿用快照和原有保护。一次保留所选页，清理未选回复和备注、共享设计中未用的条目、分节、放映设置、倒计时、计分板和 ZIP 注释。隐藏页、备注、批注、字幕默认不带入。检查页间链接、跨页音轨、裁剪、容器附加信息与嵌入表格数据。含不可分割的额外内容时返回页、对象和原因。重新生成 PPTX 或 ODP，重开核验页面、对象、关联、格式与审阅内容。
  - [静态输出](crates/eoc-export/src/show.rs)按选页排版，支持 PDF、RGBA、PNG、备注页与讲义。指定纸张、页眉页脚、每版页数、排布和手动分页。长备注续页。保留可见表格与图表。视频取海报裁剪后的像素。09.08、09.09 继续核对静态输出、打印与范围依赖。
  - 独立宿主 `sdk.show_session` 在两种 PPTX 和四种 ODP 复演断屏重绑、表面作废、缺失媒体定位和选页输出。首轮发现新增幻灯片批注时旧断言未含所属页面。现按完整变更集核对页与批注。
  - 实测代码树 `6ba6e23b`。Windows x64 和 Linux x64、ARM64 运行 Rust 1.100.1。177 个测试程序，Windows 2,761 项、Linux 各 2,760 项。独立宿主 Windows 51 项、Linux 各 50 项，发行进程 Windows 三轮各 45 项、Linux 各 44 项。三端格式、Clippy、发行导入检查、175 项 Python 测试通过。回放 523 项中 61 通过、462 未接入。内核 61 项、含桌面 109 项未验证。审查后置。
- [x] 08.04 [L321–326](PRD.md#L321-L326) 解析尺寸、多母版、版式与占位符继承。验证局部覆盖、三种文字适配和重复保存。
  - [页面设置](crates/eoc-model/src/slide/paper.rs)区分原页宽高、起始页码和备注纸张。[尺寸预览](crates/eoc-model/src/slide/resize.rs)使用源快照，按页和对象或继承字段报告原有、新增越界。适应与填充按页中心等比变换。共边先算边界再取整，保留至少 1 EMU。屏幕适配单独投影，保留原稿换行。
  - [继承求值](crates/eoc-model/src/slide/design/inheritance.rs)按主题、母版、版式、页面和对象取值。保留色板、字体覆盖、背景、母版图形、占位符动画开关和字段可见性。按 [MS-OI29500](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/3ec954b2-37a6-41da-8973-04a592c91fb2)以 idx 匹配幻灯片占位符，以类型匹配备注。无对应槽位时保留原编号和几何。重新应用版式与重置局部格式分别记录历史。编辑提示不进入放映和静态输出。
  - [文本适配](crates/eoc-render/src/graphic/text/slide.rs)保留设计字号，分别处理固定框、缩字与行距、扩框。分开核对主题字体、脚本、语言、段落级别、编号、缩进、制表、竖排、文字旋转、双向文字、分栏与手动换行。放映和编辑共用物理段落范围，手动换行不增加动画步骤。保留不支持样式的原文和保护诊断。
  - [PPTX](crates/eoc-io/src/opc/pages/navigation.rs)按 [MS-OE376](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oe376/76016a6d-35f9-47cc-8fc3-8d47ba713bbb)核对起始编号。[ODP](crates/eoc-io/src/odf/pages/author/layout.rs)按首张母版读取编号。换页只在需要时复制相关版式。[ODF 1.4 §19.203](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part3-schema/OpenDocument-v1.4-os-part3-schema.html)区分随页更新的备注缩略图与讲义预览顺序。核对 1.2、1.3、1.4 的 [Relax NG](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/schemas/OpenDocument-v1.4-schema.rng)，编号可省略。混合时未查到缺号排序规则，暂按 XML 顺序填入未占用位置，拒绝重复显式编号。
  - 6 项选页回归失败，定位到生成 ODP 时遗漏 PPTX 备注母版的正文及缩略图位置。两端写出母版和局部框，保留重开校验。[选页实包](crates/eoc/tests/slide_range/notes.rs)改变两轮页序，检查未选页内容隔离、纸张、正文、备注和链接。跨格式无法保留的纸张或字段拒绝输出。新增测试读取 ZIP 时发现文件名仍借用条目，现先取得独立文件名。
  - 独立宿主 `sdk.show_design` 覆盖两种 PPTX 和四种 ODP 的设置、适应、填充、页码、留边及失败历史。主参考应用、桌面接管和实际双屏未验证。
  - 实测代码树 `4b97a316`，Rust 1.100.1。Linux x64、Linux arm64 和 macOS arm64 各通过 193 个测试程序 2,850 项、独立宿主 51 项、发行进程 44 项、175 项 Python 测试、格式、Clippy 和发行导入检查，无警告。Windows x64 由提交 `d92b934` 的 [公开 CI](https://github.com/ELY-Open-Source/ELY-Office-Core/actions/runs/52862697795) 验证，1.100.1 和 1.100.0 各通过 2,851 项和独立宿主 52 项，代码与实测树相同，只差 TASKS.md。各端回放 524 项中 62 通过、462 未接入。
  - Windows 发行进程连续三轮未跑，留待统一验证。该 CI 的 macOS arm64 作业首次未分配到运行器，已重跑。审查后置。
- [ ] 08.05 [L327–330](PRD.md#L327-L330) 合成嵌套变换，跨稿复制并重映射引用。验证层序、命中、实例隔离和截断分类。
  - [截断检查](crates/eoc-show/src/preflight)分开记录源文件裁剪、参考应用原有溢出和 EOC 引入的截断，另报越界与遮挡，定位到页、对象与文字范围。参考溢出只取外部记录，缺记录时为未知。检查不改字号、位置和动画。
  - 截断检查未完成。表格单元格与图表标签无文字范围。多个对象共同遮挡、路径与半透明遮挡未判断。图片裁剪与对象裁剪路径未归入源裁剪。省略号未绘制。原预检入口未调用此检查，宿主须分别调用。
  - [统一变换](crates/eoc-model/src/slide/arrange/outline.rs)逐层合成子坐标、缩放、旋转和翻转，编辑、绘制、命中、放映和输出共用。分开返回轮廓、文字四角、图片原框、连接点、阴影和可见边界。描边与超出组框的成员不再被裁掉，镜像文字保持可读。动画边界改用可见边界，视频与平滑切换同步修正。
  - [命中](crates/eoc-render/src/graphic/hit.rs)按绘制轮廓、描边和裁剪由上到下判断，放映时跟随动画位置，阴影不响应。
  - Linux arm64 合并后 1,100 余项相关测试与全工作区 Clippy 通过。
  - [跨稿粘贴](crates/eoc-model/src/slide/transfer)在一次事务中复制页或对象，重映射编号、母版、媒体、声音、动作、批注和动画。PPTX 与 ODP 写回保留源标记。[测试](crates/eoc/tests/slide_transfer.rs)核对预览差异、撤销和重开。
  - 未完成。剪贴板一次只容纳一个对象。每次粘贴重写整个文件。粘贴结果未用 PowerPoint 打开核对。连接线未读取 `idx`，仍接到面向对方的边。预览合成未叠加组与成员的姿态，两者同时有动画时与命中不一致。放映中已隐藏的图表系列仍响应点击。PDF 拒绝切变成员、组内表格与图表、阴影。嵌套变换无新增文件往返用例。镜像文字方向、组内字号与连接点次序未对照规范，未与 PowerPoint 核对。
- [ ] 08.06 [L331–337](PRD.md#L331-L337) 实现 14 项动画预设、时间树、并行和分步目标。逐项编辑、预览、放映、撤销并往返。
  - 遮罩对象边缘外的墨迹按 PowerPoint 的方式显示。
  - 按 PowerPoint 导出的视频核对滤镜、切换与路径。PowerPoint 自带的 197 种效果经编辑保存后逐项不变。颜色与字体类 25 种尚不能播放。
  - [分步目标](crates/eoc-show/src/timeline/targets.rs)可指向段落、词、字、图表框架、系列、类别和数据点，绘制、命中、平滑切换与恢复记录共用。[测试](crates/eoc-show/tests/parts.rs)核对可见部分。PPTX 拒绝写入新的或改动的多段范围，返回 `UnsupportedAnimation` 和页。
  - [时间树](crates/eoc-io/src/slides/animation/tree.rs)读取嵌套串行与并行节点，PPTX 与 ODP 共用。[起点](crates/eoc-model/src/slide/animation/schedule.rs)按单击、同时、之后计算，入页组不消耗点击。同一属性由后项接替，退出效果结束后不残留。提前点击完成当前步骤，无限重复和未触发分支不阻塞翻页。恢复记录含每步起点、提前结束和下一次点击。
  - [14 项预设](crates/eoc/tests/slide_effects.rs)在两种 PPTX 和四种 ODP 逐方向验证添加、撤销、预览、放映和重开，另测次序、修改、删除和重做。Linux 合并后相关测试与全工作区 Clippy 通过。
  - 未完成。媒体播放、暂停与停止未进入时间树，点击媒体仍排在全部点击组之后，自动媒体未计延时。`additive`、`accumulate`、自定义 `p:anim`、`p:excl`、`spd`、重复或反向的容器及非 150% 的放大缩小保留不执行。保存会将交互分支排到主序列之后，此时旧恢复记录是否被拒未测。未用 PowerPoint 核对。
- [ ] 08.07 [L338–341](PRD.md#L338-L341) 实现路径、缓动、对象与书签触发。验证输入消费、静音缩略图和统一时间轴回放。
  - 交互序列按文件的 `restart` 与 `nextAc` 处理再次点击和多步前进。`Turn::passed` 返回暂停与翻页前已越过的书签，交 `pass_bookmarks` 启动后续效果。
  - [输入](crates/eoc-show/src/session/input.rs)依次处理媒体控件、链接与动作、触发器、普通前进，键盘与翻页器共用导航规则，已消费的输入不推进点击组。点击按当前动画位置的可见轮廓命中。[书签](crates/eoc-show/src/session/input.rs)按实际越过时刻启动效果，跳过的书签不触发。[路径](crates/eoc-model/src/slide/animation/path.rs)保存父级或页面原点、固定或相对放置、角度、中心和点类型，可反向。[预览任务](crates/eoc-show/src/preview/picture.rs)在独立线程生成，丢弃即取消，不发声。
  - 未完成。点击媒体对象时其触发效果不启动。公式路径与 PowerPoint 弹跳仅保留并报告。文字、悬停、网页与程序链接在放映中不执行。父级原点和组内路径方向依据自行解读，未与 PowerPoint 核对。六条 `authoring.*` 回放未接入。
- [ ] 08.08 [L342–351](PRD.md#L342-L351) 实现 10 项切换与 Morph。验证时序、竞争、导航、返回和隐藏页。分别核对 PPTX、PPSX、ODP、旧 PPT。
  - [导航](crates/eoc-show/src/session/navigation.rs)实现下一步、下一页、上一步、上一页、跳转、首尾页、最近页、隐藏页、重复页、范围、循环、展台和可返回的自定义放映。定时与单击同时到期只翻一页，切换中的单击在切换结束后生效。会话提供平滑切换所需的末帧与首帧，断点恢复含返回栈。
  - [跨格式差异](crates/eoc-io/src/conversion/show.rs)按页和对象列出不能保存的切换、动画、媒体、动作和放映选项。ODP 转换确认后将平滑切换写成淡化。PPTX、PPSX、ODP 读写放映选项与动作，旧 PPT 导入。
  - 导航未完成。旧 PPT 的切换声、文字与悬停链接、动画只列为丢弃。PPTX 文字与悬停的放映链接保留不执行。未知 PPTX 切换使转换计划返回只读。等待点击的媒体不阻止自动换页。返回自定义放映与上一页不播放切换，未查到规范。旧 PPT 样本为自制，未与 PowerPoint 或 Impress 核对。
  - [平滑切换](crates/eoc-show/src/morph.rs)支持对象、词和字符模式。依次按唯一同名 `!!` 标记、复制来源、同名且内容相关、相同文字或图片匹配。重名、缺目标和类型不符的对象各自淡出淡入并返回原因，图表交叉淡化。位置、尺寸、旋转、翻转、裁剪、颜色、轮廓、文字和层序按进度插值。
  - PPTX 和 PPSX 按 [MS-PPTX](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-pptx/) 读写 `p159:morph` 及淡化兼容分支，保留声音和未知扩展。ODF 1.4 无对应定义，ODP 拒绝并返回页面。
  - 未完成。放映会话尚未提供离开页末帧与目标页首帧，A35 未测。ODP 转换只报首处，未逐项列出。表格只移动和交叉淡化。渐变与图案插值、连接线、竖排文字和缩放组合内文字已写未测。
  - Microsoft 未公布默认匹配、缓动与层序规则，现用自定规则和线性进度。未与 PowerPoint 成品对照，性能未测。
- [ ] 08.09 [L352–364](PRD.md#L352-L364) 实现授权媒体源、控制、音轨、字幕、书签和故障定位。验证离线解码契约、时钟、定位及回调代次。
  - [音轨](crates/eoc-show/src/media/tracks.rs)区分页内媒体、旁白、跨页音频与切换声。离页停止页内媒体，跨页音频按页数、停止动作或放映结束终止。暂停、定位、换设备后旧请求作废。书签区分越过、跳过和回放。故障返回页、对象或切换声与原因。
  - [切换声](crates/eoc-model/src/slide/media/sound.rs)在两种 PPTX 和四种 ODP 往返。[视频画面](crates/eoc-show/src/media/video.rs)按对象层级、裁剪和姿态合成。[恢复](crates/eoc-show/src/media/recall.rs)保存音量、静音、书签、剩余页数和已启动的点击媒体。ODP 相对链接按 [ODF 1.4 第 2 部分](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/part2-packages/OpenDocument-v1.4-os-part2-packages.html) §3.7 解析。
  - 未完成。自动媒体在翻页时起播，未计延时和切换时长。点击媒体排在全部动画点击之后，未按文件次序交错。PPTX 的暂停与停止效果只保留不执行。动画和链接附带的声音未建模。另存未调用 `moved_slide_media`，且不含切换声链接。`format::inspect` 未接入打开和预检。恢复不含切换声。
  - 真实解码、出声、音画同步、非关键帧定位、各平台编码清单、PowerPoint 与其他 ODF 应用互通未验证。
- [ ] 08.10 [L365–372](PRD.md#L365-L372) 实现放映快照、会话恢复、双屏重绑和分层输出。验证黑屏、暂停、退出、倒计时与授权计分板。
  - [恢复记录](crates/eoc-show/src/session/record.rs)保存放映路径、页、点击组、触发分支、时钟、媒体位置和返回栈，不含正文、路径和计分值。恢复后保持暂停，无输出目标和计分授权，不补响过期铃声。[输出](crates/eoc-show/src/session/screen.rs)按绑定、目标、代次和版本拒绝旧画面，含光标、选区、批注或手柄的图块不能进入观众画面。
  - [计分板](crates/eoc-table/src/score.rs)只读一张已授权的可见工作表，跳过隐藏行列，上限 20 行 8 列，超出则拒绝。返回等待、实时、已变化或失联。两份文档均不变。
  - Windows 实测放映与表格 59 项、SDK 与渲染 24 项、独立宿主 4 项、工作区检查 20 项和 Clippy 通过。其他平台未验证。
  - 未完成。08.06 至 08.09 新增的时间轴与播放器状态须写入恢复记录。演讲者预览不产生第二条音轨无测试。记录只核对页序、文字、备注、计时、触发和媒体起点，仅改几何、图片、图表、颜色或效果类型的文稿仍会被接受。保存后重开只测两种 PPTX、ODP 1.3 和 1.4 的单次点击淡入。
  - 镜像、换屏、拔屏、休眠和音频设备变化只用命令模拟。实机双屏、窗口、焦点、解码器、出声、加密文稿有无明文临时文件和宿主接入未验证。

## 9. 保存、恢复与输出

- [ ] 09.01 [L373–380](PRD.md#L373-L380) 实现文件状态、内容标识、待持久化计算、输入缓冲与放映配置的版本绑定。验证保存期间编辑及实时计分不改文档。
  - [文件状态](crates/eoc/src/file_state.rs)按内容标识和未提交输入判定修改，返回加载、就绪、保存中、提交未知、冲突、失败和关闭。[保存点](crates/eoc-model/src/document/save.rs)单列待写的计算结果、待算公式和重算标记。保存期间的编辑和放映配置变更仍显示未保存。放映计时、翻页和黑屏不改文件状态。
  - 未完成。目标身份与指纹待 09.02、09.03 测量并写入。实时计分待 08.10 接入后验证。包内容与尾注释同批提交待 09.02 核对。
- [ ] 09.02 [L381–385](PRD.md#L381-L385) 区分保存、接管、副本、导出与恢复点。串行授权和预检，固定源与目标身份，校验同目录独占临时文件并刷新。
  - Unix 上刚关闭的句柄可能仍由正在启动的进程持有。保存最多等待 500 ms 再判定文件正在使用，真正的写入者仍报告占用。macOS 未运行。
  - [保存管线](crates/eoc/src/storage.rs)区分保存、接管、副本、导出与恢复点。先 `plan_write` 或 `plan_output`，再 `begin_write`、`commit`、`finish_write`。
  - 未完成。保存前提交单元格中的待定输入由宿主负责。同一文件已打开时 `open` 不提示。磁盘写满、断电、FAT 与 exFAT 未测。
- [ ] 09.03 [L386–391](PRD.md#L386-L391) 实现条件提交、排他新建、意图记录、替换与同步。核对响应丢失、CommitUnknown、取消边界、网络盘、别名路径和冲突保全。
  - 提交按指纹校验目标，保留操作记录。中断或响应丢失后用 `resolve` 与 `query` 核实。冲突时保留外部文件和待写字节。[测试](crates/eoc/tests/storage.rs)在各步注入故障并结束真实进程。
  - 未完成。macOS 未运行。Windows 在最后一次核对与改名之间，他方新建的文件会被覆盖。网络盘拒绝原地保存，只写新文件。Linux 原地保存需要读租约。云盘占位文件只用模拟属性测试。批量项的多个文件逐个出现。
- [ ] 09.04 [L392–395](PRD.md#L392-L395) 实现自动保存暂停、10 秒恢复请求合并及 30 秒升级。测试到期、失败和进度。
  - [调度](crates/eoc/src/autosave.rs)由宿主传入单调时钟。首笔未覆盖修改后 10 秒请求恢复点，运行期间的请求合并并保留最早到期时刻，30 秒升级一次。自动保存默认关闭，遇外部变化、权限变化、保真风险或提交未知时暂停。
  - Windows 实测 Clippy、`eoc-model` 314 项、`eoc` 状态与会话 88 项、保存与加载相关 70 项通过。其他平台未验证。
  - 提交后重新绑定源文件，自动保存可继续。恢复点由 09.05 写入。
  - 未完成。未提交的输入不写入恢复点，只记录曾有输入。
- [ ] 09.05 [L396–397](PRD.md#L396-L397) 实现独立基础块与增量清单、原子发布、保留期、容量与加密保护。验证旧代清理和手动计算缓存还原。
  - [恢复库](crates/eoc/src/recovery.rs)写基础块与增量清单，原子发布，按保留期和容量清理，支持加密。临时磁盘占用计入内存账本。
  - 未完成。T2 超出包大小上限，不能生成恢复点，待 10.01 合入。未修改的演示稿不保存放映进度。断电与磁盘写满未测。
- [ ] 09.06 [L398–400](PRD.md#L398-L400) 按提交记录、分支和指纹恢复。验证损坏回退、显式放弃、关闭、迟到事件与最后读者释放。重放 03.06 多文档进程退出及单份损坏。
  - 加密文档在工作进程中写加密恢复点，光标、选区与放映位置可恢复。Linux 上实测磁盘写满与拔除，41 轮中 37 轮提交、4 轮保留原件，无未知结果。T2 首个恢复点 72.8 MB，用时远超预算。
  - 工作进程文档的文件、保存和恢复点由 [Custody](crates/eoc-worker/src/instance/custody.rs) 保管。Linux 上用真实进程强制结束验证 A06、A07、A14、A22。
  - 用 `Store::branches` 列出分支，`inspect` 核对，再以 `Storage::resolution` 比对提交记录。损坏时退回上一有效点。[测试](crates/eoc/tests/recovery.rs)覆盖放弃、关闭、迟到事件和多文档进程退出。
  - 未完成。macOS 未运行。
- [ ] 09.07 [L401–402](PRD.md#L401-L402) 记录增量到期、排队、写入、持久化时间和字节。验证移走原件、删旧代与截断最新写入后的重建。正式 D2、T2 预算归 12.10。
  - 记录到期、排队、写入、持久化时间和字节。受控时钟下首笔修改在 11.7 秒内落盘。十万行与两万段样本的采集加写入 P95 不超过 192 毫秒。
  - 未完成。D2 与 T2 预算未测。
- [ ] 09.08 [L403–408](PRD.md#L403-L408) 实现可访问 PDF、逐页图片、文本、打印预览与批量输出。验证字体许可、布局一致、设备参数和独立失败。复核 D11、T11 与 S11。
  - 未完成。文档使用禁止嵌入的字体时，PDF 导出整份拒绝。应改用替代字体并报告。
  - 工作表底色、边框、图形、页眉页脚与网格线已输出。图形随插删行列移动。图案填充、形状文字、效果和变形按位置报告。
  - 三类文档输出[带标签的 PDF](crates/eoc-export/src/pdf)，含语言、标题、列表、表格、替代文字和链接。`with_embeddable_fonts` 替换禁止嵌入的字体并列入报告。`PrintJob::text` 按同一页集导出文本。
  - 未完成。未用 PDF/UA 校验器核对。模型无文档属性与单元格链接。字形以 Type 3 写入，内容流未压缩。
  - [页面集](crates/eoc-export/src/image.rs)供三类文档的逐页图片、打印和批量输出共用。[打印计划](crates/eoc-export/src/print.rs)处理纸张、纸盘、不可打印边、缩放、双面、旋转、颜色、份数与逐份，预览与作业同源，返回被裁内容。[批量输出](crates/eoc-export/src/batch.rs)逐项发布、取消和报告，失败项不留文件。
  - 未完成。工作表静态底色、边框、图形、页眉页脚、网格线与居中尚未读取，输出不忠实，已另派实现。迷你图、注音、横排旋转文字和带效果的图片按位置拒绝。工作表 PDF 待接入。打印为位图。批量逐项执行，PDF 驻留内存。落盘待 09.02 接入。未用真实打印机与 Word、Excel 核对。
- [ ] 09.09 [L409–412](PRD.md#L409-L412) 实现范围依赖分析和泄露检查。分测静态页、海报、备注页、讲义、附件、媒体和尾注释。
  - [范围输出](crates/eoc-io/src/conversion/range)覆盖幻灯片、工作表和文档页。先列依赖与差异，确认后写新文件，可扩大范围或转为静态内容。测试逐部件查找未选内容。
  - 未完成。工作表范围不写图表与图形。转静态内容时丢弃迷你图和讨论串，并列入差异。未用 Office 打开核对。

## 10. 性能架构

- [ ] 10.01 [L413–425](PRD.md#L413-L425) 核对稳定 Rust 的块所有权、流式解析、索引、布局与缓存复用。验证每处 unsafe 约束及跨线程安全。
  - T2 曾完整打开、重算、保存并重开，总额正确。打开约 37 秒，单改后重算 64 秒，远未达标，按用户要求最后优化。
- [ ] 10.02 [L426–437](PRD.md#L426-L437) 建立标量与可移植发行对照。通过对应内容断言后实现 SSE2、AVX2、AVX-512 子集和 NEON 运行分派。验证边界、错误位置与确定性。在对应硬件 CI 强制分派。13.04 与 13.05 复核参考结果。
  - [运行分派](crates/eoc-render/src/simd)提供 SSE2、AVX2、AVX-512 与 NEON 路径，逐一与标量结果比对边界、错误位置和输出。AVX-512 默认关闭。
  - 未完成。未测收益。macOS arm64 未运行。对应硬件 CI 的强制分派未接入。
- [ ] 10.03 [L438–441](PRD.md#L438-L441) 按实测热点实现局部汇编，核验 ABI、边界及对应硬件的强制选路。12.15 收益通过前默认关闭。
  - 扫描汇编已实现并与标量比对，默认关闭。收益待 12.15。
- [ ] 10.04 [L442–447](PRD.md#L442-L447) 在已有 CPU 图块上接入宿主进程 wgpu。校验指令、像素格式、共享表面与同步。分平台测 D3D12/D3D11、Metal、Vulkan、Wayland 和 X11。
  - [GPU 绘制](crates/eoc-render/src/gpu)用宿主设备合成图块与放映图层，并与 CPU 画面比对。Morph 仍用 CPU 逐帧绘制。Metal、Wayland、X11 未运行。
- [ ] 10.05 [L448–455](PRD.md#L448-L455) 实现局部失效、批量上传、分层合成、在途限制及设备恢复。验证纯 CPU、远程桌面、放映与不可呈现错误。
  - 设备拒绝工作即视为失效，立即改由 CPU 绘制。此前会交付未绘制的画面。
  - 5e13758d 的着色器用了 WGSL 保留字 `new`，所有 GPU 绘制失败，CPU 路径不受影响。Linux 无显卡，只打印 NOT RUN，合入时未发现。CI 53113863629 在 macOS 上有 25 项因此失败。现已改名，并用[着色器检查](crates/eoc-render/src/gpu/shader.rs)在无显卡机器上解析和校验。
  - 放映时显卡 1 秒未完成即改由 CPU 绘制，工作完成后恢复。
  - Windows 本机实测 `eoc-render` 196 项、`eoc-show` 173 项通过，0 失败。其中 GPU 19 项。翻页切换一项在高负载下耗时约 10 分钟。macOS 待本次推送后的 CI 确认。
- [ ] 10.06 [L456–463](PRD.md#L456-L463) 计量进程、文档、任务与共享块。验证预留、映射、压力回收、限额、资源归还及未保存内容保护。
  - [内存账本](crates/eoc-model/src/memory)按进程、文档、任务和共享块记账，先预留再分配，按次序回收，超限返回上限与需求量。引擎、图块、页图、打印面和工作进程缓冲共用一个账本。
  - 未完成。临时磁盘溢写、GPU、分页与拼写缓存未计入。工作进程只回传错误码，不含数值。
- [ ] 10.07 [L464–471](PRD.md#L464-L471) 实现会话并发上限 N、依赖调度、I/O、公平性、取消与发布。验证单线程、动态降额、无自等待及界面线程约束。
  - [调度器](crates/eoc-model/src/tasks)统管会话、C 接口与工作进程的任务。查找替换、透视、比较、统计和拼写可中途取消。
  - 未完成。C 宿主与其工作进程的线程上限尚未合并计算。

## 11. SDK 与宿主协议

- [ ] 11.01 [L472–488](PRD.md#L472-L488) 完成十组 Rust 公共操作。核对同步查询、异步任务、能力、返回字段和可观察状态。
  - 剪贴板 RTF 写入全部 44 种编号，代码与 Word 保存的文件一致。HTML 采用最接近的 CSS 名称，计数不同者报告损失。
  - 剪贴板读写 HTML 与 RTF，覆盖文字、单元格与幻灯片，按 Office 保存的文件核对。单元格内的列表、链接、图片与多段文字待 Word 表格完成后接入。
  - [Desk](crates/eoc/src/desk)提供编辑、绘制、组词和剪贴板的同一组操作，进程内外共用。复制、剪切确认与粘贴各为一步撤销。
  - 未完成。粘贴时丢失的修订只报告数量。粘贴的外部链接在 ODS 中变为数值。移动单元格到其他工作表后不能保存。
  - [Engine](crates/eoc/src/engine.rs)管理能力、限额、字体和后台任务。[任务](crates/eoc/src/tasks.rs)提供进度、取消、等待、订阅和用量，结果绑定修订。[命令状态](crates/eoc/src/actions.rs)区分可用、禁用、混合、只读和失败。查询返回版本，[事件](crates/eoc/src/events.rs)按序拉取，漏步时返回完整快照。每组操作至少一项公开接口测试。
  - Linux 合并后 `eoc`、放映、渲染、表格、文字和工作进程共 1,464 项通过，全工作区 Clippy 无警告。Windows 与 macOS 待统一验证。
  - 未完成。线程上限未统管表格重算，待 10.07。打开与编码只在前后检查取消。内存只计输入、图块和输出，待 10.06。GPU 图块与共享表面返回未实现，待 10.04。落盘、恢复、打印、表格 PDF、跨稿粘贴待 09.02、09.05、09.08、08.05 接入。查找替换、分批加载、放映与媒体仍为同步调用。事件不含选区、组词、分页、播放与进程。查询不阻塞只测了编辑与计算占用。
- [ ] 11.02 [L489–491](PRD.md#L489-L491) 交付 eoc.h 和静态、动态库。验证版本、布局、句柄、借用、配对释放、回调重入、关闭及异常隔离。
  - [C 接口](crates/eoc-ffi/include/eoc.h)提供静态库、动态库和 55 个函数。用 MSVC 与 GCC 编译的 C 客户端验证版本、布局、句柄、借用、释放、回调重入、关闭与异常隔离。
  - 未完成。剪贴板、查找、输入法、放映、媒体、输出、打印与恢复未公开到 C。macOS 未运行。
- [ ] 11.03 [L492–494](PRD.md#L492-L494) 复核 02.03 的本地 IPC 授权握手。补齐分队列、流控、共享资源与基帧。验证所有权、慢读者和断连。
  - 剪贴内容可在工作进程之间传递，原文档关闭或进程结束后仍可粘贴。工作进程的文档一律由 `Custody` 保管，只有一条路径。
  - 协议 2 双向收发。[发送队列](crates/eoc-worker/src/outbox.rs)依次发送额度与确认、应答、事件和批量数据，批量按 32 KiB 分块，每流 128 KiB 窗口。慢读者不阻塞其他会话。[资源](crates/eoc-worker/src/resources.rs)按编号、代次和范围引用并校验。[画面](crates/eoc-worker/src/frames.rs)注明基帧，未释放的内存不复用。断线可重连而不重启进程。
  - 发行程序检查改为只放行加密库的符号与源码路径，以及编译器拼接的 OOXML 和 ODF 名称，其他 `soffice` 仍拒绝。
  - 未完成。共享内存协商为不可用，数据经管道复制。工作进程只绘制公式行，未绘制页面、单元格和幻灯片。
- [ ] 11.04 [L495–498](PRD.md#L495-L498) 实现写入有序且至多一次、确认与过期、断线核对、事件补同步、播放代次及 18 种结构化错误。
  - [写入登记](crates/eoc-worker/src/ledger.rs)按会话递增编号，至多一次执行，相同重发返回原结果，参数不同返回冲突，过期或重启返回未知。事件丢序后返回完整状态。播放按页面实例、媒体实例和代次区分。18 种错误附位置、可否重试、提交状态和操作。
  - Windows x64、Linux x64、Linux arm64 的协议与进程测试通过，macOS 未运行。
  - 未完成。选区、组词、分页、计算、外部变化与已保存事件只有消息格式。七种错误未跨进程触发。文件提交未知时的存储核对待 09.03 接入。只播放嵌入媒体。无响应进程未测。
- [ ] 11.05 [L499–501](PRD.md#L499-L501) 交付 eoc 八个子命令。核对输入流、JSON、退出码、轨迹和 edit 版本清单。验证三入口一致且整批失败无残留。
  - [命令行](crates/eoc-cli/src/main.rs)提供八个子命令、JSON 结果、固定退出码和带版本的 edit 清单，整批失败不留文件。[入口用例](tests/run_cli.py)比对命令行、Rust 与工作进程的结果。
  - 未完成。提示与错误文字待 writer。
- [ ] 11.06 [L502–509](PRD.md#L502-L509) 限制工作进程网络、子进程与路径权限。验证隔离、匿名日志、八类额度前后边界和已受理提交。
  - [受限启动](crates/eoc-worker/src/sandbox.rs)去除网络、子进程与路径权限，文件只经句柄传入。[额度](crates/eoc-model/src/quota.rs)共八类，超限返回类别与数值。
  - 未完成。macOS 沙盒待 CI 验证。
- [ ] 11.07 [L510–513](PRD.md#L510-L513) 覆盖 23 格式和全部解析入口的往返属性、模糊测试、提交回归、夜间生成和跨路径差异。记录未覆盖项。
  - [解析测试](crates/eoc/tests/robust)登记全部 261 个外部输入入口，缺登记即失败。[脚本](scripts/robust.py)提供回归、生成和路径差异。
  - 未完成。夜间流程未运行。
- [ ] 11.08 [L514–516](PRD.md#L514-L516) 锁定检测工具链。执行 Miri、ASan、TSan 和原生边界测试。按合法提交顺序核对并发、撤销、取消与重连。
  - 协议出错时只断开连接，文档与已受理的写入保留。
  - 未完成。ThreadSanitizer 与 Miri 未跑完。macOS 上一项慢读者测试偶发卡住，原因待查。

## 12. 性能验收

- [ ] 12.01 [L517–537](PRD.md#L517-L537) 冻结 B、C、C1、C2、M365、M24 对照版本与环境，核对 A 的构建和平台清单。按 01.04 分别登记四目标内核与四目标桌面。按 13.08 冻结最终 A 后核对实装指纹。
- [ ] 12.02 [L538–569](PRD.md#L538-L569) 校准内核和桌面计时。固定相同工作量、17 类操作端点、五种启动状态和内部完全就绪条件。
  - [性能驱动](crates/eoc-worker/examples/eoc-bench/main.rs)先登记清单与计划摘要，再写新记录。40 项操作覆盖 17 类端点，首次、重复和改键后的轮次分列，计时后逐项核对结果。时钟分辨率与读取开销计入测量误差。驱动不进入发行包。Windows x64、Linux x64、Linux arm64 自检通过。
  - 未完成。未做正式测量，无 B、C 适配器和参考机。安装后与重启后两种启动状态需人工重置，现拒绝。桌面计时、双屏与音频校准未覆盖。
- [ ] 12.03 [L570–581](PRD.md#L570-L581) 区分计算操作、缓存、首算与重复轮。校准双屏、音频、触发与真实呈现。
- [ ] 12.04 [L582–588](PRD.md#L582-L588) 分平台同步采集进程组内存与峰值，报告显存、缓存、临时盘、CPU 和能耗。验证共享资源口径。
  - [内存采样](crates/eoc-worker/examples/eoc-bench/memory.rs)同次扫描驱动及全部子进程，Windows 按共享次数分摊，Linux 取 PSS，macOS 取 `phys_footprint`。macOS 采样只编译未运行。解码缓冲、显存、文件缓存、临时盘与能耗未采集。
- [ ] 12.05 [L589–610](PRD.md#L589-L610) 固定 bench/manifest.json。生成 E0、D1、D2、T1–T3、S1、S2、O1、R1、X1 输入和预期轨迹。核对样本数、首开镜像、操作覆盖与保留集。
  - [生成器](bench/make.py)按 [bench/manifest.json](bench/manifest.json) 生成合成负载、操作轨迹和预期结果，用法见[说明](docs/bench.md)。12.06–12.09 的负载由同一生成器产生。
  - 未完成。R1 缺真实文件。12.05–12.09 的输入未用 Office 打开核对，12.09 未在固定设备实测。
- [ ] 12.06 [L611–617](PRD.md#L611-L617) 冻结 Word 长文档页界、同页和跨页编辑、目录、99/100 与 999/1000 双向边界。
- [ ] 12.07 [L618–645](PRD.md#L618-L645) 按八列规则生成 T2 百万行。独立核对分组与两总额、改价改组、全局参数、排序筛选、末行跳转、缓存和计算链变体。
- [ ] 12.08 [L646–657](PRD.md#L646-L657) 生成 T3 查找、长链与独立链、范围、数组及透视负载。按 T1–T3 核对实际计算量。
- [ ] 12.09 [L658–678](PRD.md#L658-L678) 固定 S1/S2 文稿、媒体和设备。重放定时、抢先点击、触发分支、双轨定位。测动画和滚动最大稳定负载。
- [ ] 12.10 [L679–699](PRD.md#L679-L699) 分开主机、8 GB、4K、CPU、无头及实际刷新率。逐行核对内核启动、编辑、重算、放映、恢复、内存和包体预算。纳入 09.07。D2、T2 各操作分别采集 100 个独立增量，核对 2 秒、12 秒、4 MiB 三项 P95 上限。
- [ ] 12.11 [L700–726](PRD.md#L700-L726) 逐行登记桌面启动、交互、保存、内存和放映预算。核对首开轮次、帧时间与低内存状态。
- [ ] 12.12 [L727–733](PRD.md#L727-L733) 逐帧核对双屏、丢帧、停画、私密信息和音画漂移。单列 4K。
- [ ] 12.13 [L734–751](PRD.md#L734-L751) 实现等权分布、比值与置信界判定。分应用、对照、类别和专项核对耗时、内存、反向吞吐与各项领先要求。
  - [统计](crates/eoc-worker/examples/eoc-bench/stats.rs)按文件等权，按家族、文件、配对三级重采样一万次，种子固定。平局、缺样和未决差异均为未验证，未冻结的计划不能判通过。
- [ ] 12.14 [L752–761](PRD.md#L752-L761) 冻结采样、超时与停止规则。执行随机交错配对、分层重采样和失败留档。核对 P95、P50 样本、长时放映和有效覆盖率。
- [ ] 12.15 [L762–778](PRD.md#L762-L778) 同包单变量验证分块、并行、局部绘制、GPU、竞争及取消回收。分测 N 为 1、2、默认及降额。保留原始轨迹。按 12.14 同包配对核验 10.03 最佳 Rust 对照，算子与实际任务 P50 分别降至少 10% 和 2%，两项单侧 95% 上界均小于 1，任务 P95 无退化。
  - 驱动可在同一构建中只改一项设置，两侧须记录到不同路径才计收益，含汇编 10% 与 2% 规则。GPU、SIMD、汇编和图块缓存缺公开开关，运行中降额、多任务竞争轨迹与分页取消未实现。

## 13. 兼容性验收

- [ ] 13.01 [L779–791](PRD.md#L779-L791) 按格式和来源登记至少 12,000 份去重文件。隔离校准、开发与盲测。核对版本、家族留出、授权和异常样本。分项查 OOXML 三种各 2,500、ODF 三种各 1,000 和版本配额，其余 17 种各至少 50 且合计至少 1,500。逐格式按来源家族盲留至少 20%。
- [ ] 13.02 [L792–798](PRD.md#L792-L798) 建立 OOXML 双产品线与 ODF 独立真值。按平台执行原件不写、强制序列化、真实修改和连续五轮往返。保留最差轮及复验依据。
- [ ] 13.03 [L799–806](PRD.md#L799-L806) 逐项核对 DOCX、XLSX、PPTX 专项配额、家族盲留至少 20% 和去重分母。
  - 逐一删去三份文件的 75 个部件，均可打开并列出缺失部件，未编辑时其余部件逐字节不变。Office 能打开的文件中，EOC 内容相同的为 Excel 16 份中 12 份、PowerPoint 5 份全部、Word 23 份中 0 份，Word 因正文图表未绘制。缺关系部件与 ODF 缺部件未测。
- [ ] 13.04 [L807–821](PRD.md#L807-L821) 核验读取、编辑、计算、演示、重开、降级。六主格式全量及盲测逐种至少 99%。每平台至少十万独立公式断言且至少 99.99%。单列零容忍项。
- [ ] 13.05 [L822–828](PRD.md#L822-L828) 先独立读取 Excel 写盘公式、缓存与属性，再重开和全算。逐值核对 T2/T3 并留存该轮结果。
  - Excel 写出的 74 份透视表工作簿，刷新并保存后 30 份一致，44 份原样保留并具名报告，无错误结果。分组合计的末一至两位数字可能不同。
  - 用 Excel 16.0.20625 取得公式答案，按原值冻结于 `tests/excel`。只测英语区域。EOC 写出的工作簿未由 Excel 核对。
- [ ] 13.06 [L829–837](PRD.md#L829-L837) 冻结 Word 两产品线、字体与度量。按物理页、字素、对象与显示页码比对原始、本机编辑、导出和重开。
  - 更正。D1 与 D2 的全部段落使用固定行高，上项只证明固定行高下的分页与折行，不涉及字体高度。`tests/word` 中九个中文用例的行位置出自标准解读，并非 Word 实测，将按实测规则改正。
  - Word 打开 EOC 保存的 21 份脚注、索引与修订文件，均不提示修复，内容相符。
  - 用 Word 16.0.20625 核对 D1 三份共 525 页、18,112 行，页界与折行全部一致。六份 D2 边界文件 595 页一致。日常文档未核对。
- [ ] 13.07 [L838–845](PRD.md#L838-L845) 冻结 PowerPoint 对象映射、样式、输入轨迹、时间与几何。分开本机、重开、参考机与无原生平台。
  - 多段格式的幻灯片文字可编辑。形状按主题样式取填充、线条与文字颜色，日期、页脚与页码按占位符显示。最差页相似度不低于 0.95 的页，由 156 页中 92 页增至 104 页，Calibri 组由 107 页中 70 页增至 84 页。`shapes-025` 由 0.84 降至 0.79，带文字的形状仍画成矩形。
  - 混排字体的行按 PowerPoint 的 23 个实测基线排布，误差不超过字号的 0.3%。
  - 未完成。`kumimoji` 与 `normalizeH` 影响画面但未列入报告。未读取与前一段文字字体不同的段末标记，ODP 丢弃纯中文文字的西文字体时不报告，两者只影响该行基线。
  - 文字格式增加下划线、删除线、大写、小型大写、升降与第二语言。目标格式不能保存的属性逐项具名报告，不再拒绝转换。
  - PowerPoint 写出的 49 份文稿可导出 47 份，原为 15 份。S1/01 的 120 个文字位置与 PowerPoint 相差不超过 0.5 pt。画面未逐页核对。
- [ ] 13.08 [L846–866](PRD.md#L846-L866) 固定 specs/layout-thresholds.toml。核对七类指标、关键样本、144 DPI 视觉复核、全量与盲测阈值及未裁定差异。先锁阈值、断言和裁定规则，再固定最终候选、准备干净镜像、解封盲样，正式重放 12.01–13.08，逐项存证。
  - 阈值已写入 [layout-thresholds.toml](specs/layout-thresholds.toml)。需校准集得出的数值列为未定，不得据此判定通过。
- [ ] 13.09 [L867–872](PRD.md#L867-L872) 六主格式、17 种其他输入及 23 格式等权对照。三组按来源家族配对重采样至少一万次，核对不退化和单侧 97.5% 下界。

## 14. 系统验收与迁移

- [ ] 14.01 [L873–880](PRD.md#L873-L880) 按 SDK、CLI、独立宿主与桌面分别固定 A01–A44 验收环境、输入与证据归属。共同项分开记录。
- [ ] 14.02 [L881–881](PRD.md#L881-L881) A01（共同）在无外部 Office 的干净系统上按第 1.3 节新建、打开、编辑、打印、保存并重开三类文件。逐项核对该行通过条件。
- [ ] 14.03 [L882–882](PRD.md#L882-L882) A02（共同）中文输入法组词期间切换窗口、缩放、取消、提交和撤销。逐项核对该行通过条件。
- [ ] 14.04 [L883–883](PRD.md#L883-L883) A03（共同）修改含页眉、修订、批注、浮动图、脚注和跨页表格的合同中的金额。逐项核对该行通过条件。
- [ ] 14.05 [L884–884](PRD.md#L884-L884) A04（共同）修改跨表依赖、插行、重命名、触发溢出冲突、撤销后强制重算。逐项核对该行通过条件。
- [ ] 14.06 [L885–885](PRD.md#L885-L885) A05（共同）双屏播放中跳页、暂停视频、拔除外屏、重建设备。逐项核对该行通过条件。
- [ ] 14.07 [L886–886](PRD.md#L886-L886) A06（共同）保存过程中继续编辑，同时由另一进程替换源文件。逐项核对该行通过条件。
- [ ] 14.08 [L887–887](PRD.md#L887-L887) A07（共同）临时文件写入、校验、替换前后分别强制结束进程，模拟磁盘满、只读目录、断盘和损坏恢复点。逐项核对该行通过条件。
- [ ] 14.09 [L888–888](PRD.md#L888-L888) A08（共同）在最低指令集目标和扩展硬件上运行相同发行包。逐项关闭显式 SIMD、汇编或 GPU，切换共享表面和 CPU 图块。逐项核对该行通过条件。
- [ ] 14.10 [L889–889](PRD.md#L889-L889) A09（共同）同一活动进程、同一预启动策略下开关同批文档 100 轮。每轮关闭后静置 30 秒。100 轮后持续编辑和切换 8 小时。逐项核对该行通过条件。
- [ ] 14.11 [L890–890](PRD.md#L890-L890) A10（桌面）主参考机上按 X1 逐份编辑和保存，混合组再加入 ElyPDF、ElyMark 各 20 份。另测前台输入时 CLI 修改同一文件。逐项核对该行通过条件。
- [ ] 14.12 [L891–891](PRD.md#L891-L891) A11（内核）无头环境通过 Rust、C 和 CLI 执行转换、区域修改、失败回滚与 PDF 输出。逐项核对该行通过条件。
- [ ] 14.13 [L892–892](PRD.md#L892-L892) A12（共同）在缺字体、离线、链接失效、未知对象、宏和密码保护条件下执行普通打开与另存。逐项核对该行通过条件。
- [ ] 14.14 [L893–893](PRD.md#L893-L893) A13（共同）断线后重复提交、进程重启、同修订重算、跨视图撤销和关闭后迟到回调。逐项核对该行通过条件。
- [ ] 14.15 [L894–894](PRD.md#L894-L894) A14（共同）并发保存、接管新路径、提交后响应丢失、最新快照损坏和版本回退。逐项核对该行通过条件。
- [ ] 14.16 [L895–895](PRD.md#L895-L895) A15（共同）受保护合并区域、迷你图移动、缺失外链、未知函数、脚本执行期间手动重算。逐项核对该行通过条件。
- [ ] 14.17 [L896–896](PRD.md#L896-L896) A16（共同）含嵌套对象的去宏副本及仅选定页面、工作表区域的导出。逐项核对该行通过条件。
- [ ] 14.18 [L897–897](PRD.md#L897-L897) A17（桌面）登录任务未完成时打开、并发接管、低内存、无常驻冷启、升级和卸载。逐项核对该行通过条件。
- [ ] 14.19 [L898–898](PRD.md#L898-L898) A18（内核）用新旧 C 客户端分别链接静态库和动态库，检查字段偏移、大小、对齐、回调与释放。验证新旧工作进程协议、恢复件迁移和未安装字体。逐项核对该行通过条件。
- [ ] 14.20 [L899–899](PRD.md#L899-L899) A19（共同）系统读屏、纯键盘导航、高对比度、焦点跨窗与中日韩及双向输入。逐项核对该行通过条件。
- [ ] 14.21 [L900–900](PRD.md#L900-L900) A20（桌面）自动化回放旧宿主全量入口，检查安装、离线启动、更新、修复和卸载。逐项核对该行通过条件。
- [ ] 14.22 [L901–901](PRD.md#L901-L901) A21（内核）每个解析入口执行第 11.3 节测试，按后端重放相同输入。逐项核对该行通过条件。
- [ ] 14.23 [L902–902](PRD.md#L902-L902) A22（共同）同一应用实例打开 X1 的 100 份文档，混合已保存、旧恢复点、新修改、分叉副本及提交结果未知的状态，终止工作进程。逐项核对该行通过条件。
- [ ] 14.24 [L903–903](PRD.md#L903-L903) A23（共同）对六种主格式及各 ODF 版本执行编辑与五轮往返，另测单元格备注、线程批注、BMP 和多页 TIFF。逐项核对该行通过条件。
- [ ] 14.25 [L904–904](PRD.md#L904-L904) A24（共同）断网运行拼写检查并切换英语区域。逐项核对该行通过条件。
- [ ] 14.26 [L905–905](PRD.md#L905-L905) A25（共同）在不同兼容模式的中英文公文中修改字号、网格、编号和段距，移除再恢复原字体。逐项核对该行通过条件。
- [ ] 14.27 [L906–906](PRD.md#L906-L906) A26（共同）在连续分节前后增删脚注，移动浮图，修改含纵向合并及重复表头的跨页表格，撤销后重开。逐项核对该行通过条件。
- [ ] 14.28 [L907–907](PRD.md#L907-L907) A27（共同）在第 99 页附近插入内容使总页数变为 100，切换审阅视图，分别更新目录页码、完整目录及引用域。逐项核对该行通过条件。
- [ ] 14.29 [L908–908](PRD.md#L908-L908) A28（共同）使用 T2 的不同缓存和计算链副本，逐一改价、改组、改全局参数，排序、保存并在 Excel 重开。逐项核对该行通过条件。
- [ ] 14.30 [L909–909](PRD.md#L909-L909) A29（共同）对 T3 连续改键、插删、扩缩溢出范围和刷新透视表。重算中输入、取消、撤销，切换工作簿再保存。逐项核对该行通过条件。
- [ ] 14.31 [L910–910](PRD.md#L910-L910) A30（共同）以不同计算模式同时打开两个工作簿，分别修改金额格式与循环引用，重算模拟运算表并检查缺失外链。逐项核对该行通过条件。
- [ ] 14.32 [L911–911](PRD.md#L911-L911) A31（共同）在双母版、同名版式和同类占位符换序的文稿中改主题、重新应用版式、重置，再增删一个触发折行的汉字。逐项核对该行通过条件。
- [ ] 14.33 [L912–912](PRD.md#L912-L912) A32（共同）跨稿复制带旋转、翻转、遮挡、裁剪、连接线、图表和动画的嵌套组，取消组合并撤销。逐项核对该行通过条件。
- [ ] 14.34 [L913–913](PRD.md#L913-L913) A33（共同）逐项编辑 14 个动画预设和 10 个切换选项，应用到全部后撤销，执行 S1 定时与抢先点击轨迹。逐项核对该行通过条件。
- [ ] 14.35 [L914–914](PRD.md#L914-L914) A34（共同）同页使用并行动画、分段文字、对象触发器、媒体书签及路径，途中连续点击、返回、暂停和跳转。逐项核对该行通过条件。
- [ ] 14.36 [L915–915](PRD.md#L915-L915) A35（共同）放映平滑切换、隐藏页链接、自定义放映并返回。放映期间编辑源文稿，随后退出再开。逐项核对该行通过条件。
- [ ] 14.37 [L916–916](PRD.md#L916-L916) A36（共同）播放嵌入与链接视频、字幕和旁白，设跨页音频连续播放三页，第四页停止。定位、循环、回跳并模拟链接丢失。逐项核对该行通过条件。
- [ ] 14.38 [L917–917](PRD.md#L917-L917) A37（桌面）在双屏播放 S2，切换镜像、交换屏幕、断开音频设备、休眠再恢复，连续进入退出 100 次。逐项核对该行通过条件。
- [ ] 14.39 [L918–918](PRD.md#L918-L918) A38（共同）打开含倒计时与计分板的 PPTX、ODP，重排、删除并撤销，保存中改配置，恢复后范围导出。另测第三方尾注释。逐项核对该行通过条件。
- [ ] 14.40 [L919–919](PRD.md#L919-L919) A39（共同）按第 12.7 节重放 D2、T2、T3 和 S2 的增量、并行与多任务竞争轨迹，运行中降低并发额度。逐项核对该行通过条件。
- [ ] 14.41 [L920–920](PRD.md#L920-L920) A40（共同）T2 重算、D2 编辑和旧修订导出并发，触发内存压力及临时盘限额，释放旧快照后恢复正常额度。逐项核对该行通过条件。
- [ ] 14.42 [L921–921](PRD.md#L921-L921) A41（共同）放慢图块接收与设备完成通知，耗尽在途额度，丢弃基帧，随后取消、断线、重连和关闭视图。逐项核对该行通过条件。
- [ ] 14.43 [L922–922](PRD.md#L922-L922) A42（共同）用黑白底、半透明红、全透明边缘、字形和跨图块滤镜测试带行填充的两种像素格式。切换绘制后端并使设备失效。逐项核对该行通过条件。
- [ ] 14.44 [L923–923](PRD.md#L923-L923) A43（内核）在源部件尚未读完时替换、截断或改写文件，另测读取期间并发保存或导出并在提交前取消，关闭后再释放借用数据。逐项核对该行通过条件。
- [ ] 14.45 [L924–925](PRD.md#L924-L925) A44（内核）C 回调中取消、退订、请求关闭，另测可展开异常和工作进程中止。重试已确认及过期的写请求。逐项核对该行通过条件。
- [ ] 14.46 [L926–929](PRD.md#L926-L929) 隔离各方输入和输出。核对恢复件、会话、模板、升级、混装、修复和整包回退。保护旧数据。
- [ ] 14.47 [L930–931](PRD.md#L930-L931) 只读核对宿主适配、构建、登录、安装及第三方声明。查依赖树、包、动态加载和进程轨迹，列出残余 LOK。
- [ ] 14.48 [L932–935](PRD.md#L932-L935) 验证分发停止条件、旧版恢复件保护和离线提取到新路径。核对桌面性能声明证据。由 EOC 实现离线兼容恢复提取工具。记录无法验证的版本与宿主接入缺口。

## 15. 独立开源与交付

- [ ] 15.01 [L936–942](PRD.md#L936-L942) 核对独立治理、贡献和发布流程。审计 MIT、宽松许可、传递依赖、生成物、系统接口和资源分发范围。
  - [许可审计](scripts/licenses.py)离线核对锁文件中 199 个外部包的声明、许可原文、归档摘要，以及标准库声明、词表、字体和媒体。允许范围与例外见 [licenses.toml](specs/licenses.toml)。未发现只能按 copyleft 许可使用的包。
  - 未完成。贡献指南（含来源与许可记录）、发布流程、安全报告、依赖与资源准入、版本与迁移政策待 writer 撰写。问题跟踪与发布流水线未核对。
- [ ] 15.02 [L943–944](PRD.md#L943-L944) 复核 02.01 的 MSRV 与四目标 CI。固定发行配置和目标矩阵，独立构建并核对 CPU 基线、可选功能、优化、SPDX、符号、校验与清单。
  - Linux arm64 与 x64 的发行包已生成并验证，为 65.2 MB 与 81.0 MB。Windows 为 89.0 MB，超过 83.9 MB 上限，将把命令行与工作进程合为一个程序。
  - 按目标生成 SPDX 2.3 文档和第三方声明，可附发行程序摘要与系统库。官方 `spdx-tools` 校验五份文档无错误。macOS 与 Linux 的系统库清单待首次 CI 核对。`eoc-worker.exe` 依赖 `VCRUNTIME140.dll`，随包或要求安装待发行时确定。
  - 未完成。最低系统、CPU 基线、图形后端与构建参数未公布。发行配置、构建记录、符号、校验值、发行清单和独立构建未做。
- [ ] 15.03 [L945–948](PRD.md#L945-L948) 核对语义版本、稳定 C ABI、迁移与旧客户端。独立版本化 IPC 和恢复格式。隔离审查代码来源与相似度。
  - `msoffice-crypto` 0.1.1 的 NOTICE 称只引用 LibreOffice 文件与行号作行为参考，未复制代码。该说法未核实，列入相似度审查。
- [ ] 15.04 [L949–958](PRD.md#L949-L958) 核查独立拼写引擎和五地区词表。记录 ESDB 版本、生成命令、原始声明、澳洲附加许可、独立南非增补和校验值。
  - 从固定 ESDB 归档重新生成，全部校验值一致。澳洲附加许可与独立南非增补已核对，未发现 Hunspell 或词缀文件。
  - 未完成。61 个南非增补词中 13 个无来源记录，即 Ndebele、Proteas、Sowetan、Sowetans、Springboks、amaZulu、bakkie、bakkies、boeries、braaied、braaiing、veldfire、veldfires。
- [ ] 15.05 [L959–965](PRD.md#L959-L965) 汇集源码、构建、架构、四平台二进制、调试符号和 Rust/C 开发者示例。实际编译与执行示例。
- [ ] 15.06 [L966–971](PRD.md#L966-L971) 分列宿主接入、文件兼容、性能对照、架构与质量报告。附失败、缺测、原始数据和复测指令。
- [ ] 15.07 [L972–974](PRD.md#L972-L974) 核验内核发布条件 1。四个目标组合均能从公开仓库独立构建和运行。所有自研代码、SDK、示例、文档、许可清单与二进制版本一致。
- [ ] 15.08 [L975–975](PRD.md#L975-L975) 核验内核发布条件 2。第 3 节基线所需的内核能力与第 4 至 11 节的内核要求全部通过。独立测试宿主可重放行为，不需要 ELY Office 图形界面或安装包。
- [ ] 15.09 [L976–976](PRD.md#L976-L976) 核验内核发布条件 3。第 12 节内核预算、架构专项的内核项与两套 LOK 对照全部通过。长文档排版、大工作簿计算和演示放映的内核专项通过。第 13 节内容、计算、版式和放映行为验收通过。独立对照环境出具参考应用重开结果。
- [ ] 15.10 [L977–978](PRD.md#L977-L978) 核验内核发布条件 4。第 14 节所有内核项及共同项的内核部分通过。无未解决的数据损失、误覆盖、错误计算、权限失效、隐私泄露、崩溃或阻断编辑的问题。
- [ ] 15.11 [L979–981](PRD.md#L979-L981) 核验宿主切换条件 1。集成已验收的 EOC 构建。基线与增量清单均无缺失。三款应用的菜单、快捷键、输入法、打印、导出、恢复与关闭均通过。
- [ ] 15.12 [L982–982](PRD.md#L982-L982) 核验宿主切换条件 2。第 12 节桌面预算、架构专项的桌面项与各应用对照通过。Word、Excel、PowerPoint 分开出具 Microsoft 365 与 Office 2024 结果。长文档排版、大工作簿计算与演示放映专项分别达到第 12.5 节要求。第 13 节桌面兼容性通过。
- [ ] 15.13 [L983–983](PRD.md#L983-L983) 核验宿主切换条件 3。第 14 节全部桌面项和共同项的桌面部分通过，包含多应用混合负载、安装、升级、离线运行和回退。安装及运行均不需要 LibreOffice 或 Microsoft Office。
- [ ] 15.14 [L984–984](PRD.md#L984-L984) 核验宿主切换条件 4。默认安装包无 LOK 绑定、二进制、下载任务或隐藏回退。发布报告可追溯到实际安装包、宿主提交、EOC 版本和测试数据。

交付前由 advisor 终审。按 §15.3、§15.4 分组输出核对表，列出各项证据、未验证原因及所有 `[!]`。
