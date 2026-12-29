# EOC 与 ELY Office 验收记录

EOC 1.0 内核发布与 ELY Office 默认切换独立验收并分别记录。内核单独发布不代表宿主完成替换，也不能推断已超过 Microsoft Office。

## EOC 1.0 内核发布验收

须通过 G02 内核性能、G03 内核兼容性、G04、G05、§3，覆盖 Windows x86_64、macOS arm64、macOS x86_64、Linux x86_64、Linux arm64 的库、工作进程、SDK、CLI、测试宿主及独立报告，Linux arm64 按三类编辑独立验收。

[core.json](../acceptance/core.json) · [PRD §1.1](../PRD.md#L28-L35) · [§15.3](../PRD.md#L972-L977)

## ELY Office 默认切换验收

ElyDoc、ElyTable、ElyShow 须通过 G01、G02 桌面性能、G03 桌面兼容性、G04、§14 宿主验收，覆盖 Windows x86_64、macOS arm64、macOS x86_64、Linux x86_64、Linux arm64。须复用已验收的同一 EOC 二进制，记录宿主提交、发行包、平台和全部对照版本，缺测为未验证。

基线 b5ba82aa 与 v0.1.23 发行资产确认 Linux arm64 已发 AppImage、deb、rpm、Arch 桌面包，触发 §1.3 同步纳入五目标，独立内核包不可充当桌面发行包。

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

须严格区分原生实机、虚拟机、跨目标编译与 Rosetta 转译。跨目标编译或转译结果不得作为原生实机通过证据，缺少实测一律标未验证。五个目标须独立构建，性能对照环境与来源相似度审查须物理或环境隔离。

按 §12.1，各平台桌面均须测 A/B、A/C1、A/C2。Windows x86_64 与 macOS arm64 必测 A/M365、A/M24。macOS x86_64 具备受支持原生对照时同测。Linux 不得以网页、虚拟机或转译结果代表本机 Microsoft Office。

[huacnlee/cargo](https://huacnlee.github.io/cargo/) · [PRD §12.1](../PRD.md#L521-L536) · [§15.1](../PRD.md#L938-L947)

## 验收记录检查命令

各项记录须按平台和应用登记实际构建、对照版本与可复查报告路径。缺少实测证据时一律标记未验证，不得用空记录、占位路径或自报通过代替实测结果。

```sh
python -B scripts/check_acceptance.py core
python -B scripts/check_acceptance.py desktop
```

两条检查命令独立返回退出码。0 表示对应验收记录检查通过，1 表示未验证或未通过，2 表示命令参数或记录格式错误。脚本仅核验记录，不执行产品测试也不触发发布。

[check_acceptance.py](../scripts/check_acceptance.py) · [test_acceptance.py](../tests/test_acceptance.py)
