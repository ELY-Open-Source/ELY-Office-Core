# 核心使用场景与验收断言

本文档定义五个核心场景的输入、操作与断言，采用虚构合成样本。样本检查仅验证基线准备，不能替代后续内核、桌面及参考软件实测。

[PRD §1.2](../PRD.md#L37-L44) · [make_scenarios.py](../tests/make_scenarios.py) · [test_scenario_inputs.py](../tests/test_scenario_inputs.py)

```sh
python -B tests/make_scenarios.py
ffmpeg -version
ffprobe -version
python -B -m unittest discover -s tests -v
```

`tests/scenario-inputs/`

## 合同修订与 Word 重开审阅

[L39](../PRD.md#L39) · [A03](../PRD.md#L883) · `contract.docx`

- **输入与操作**　准备含分节、既有修订、批注、页眉、浮图、脚注与跨页表格的 DOCX，内含两处相同金额。开启修订仅将书签 Payment 的 1250.00 改为 1380.50，保存后在 Word 中重新打开。
- **预期结果**　Word 中可正常继续审阅，另一处对照金额、既有修订及非目标对象均保持不变。接受与拒绝本次修订时，可分别核对到新值与旧值。
- **失败断言**　在只读视图中尝试修改内容须直接拒绝，不得改动撤销历史、磁盘文件或既有保存点。

[word.py](../tests/fixtures/word.py) · [test_word_scenarios.py](../tests/test_word_scenarios.py)

## 工作簿重算与外链缓存控制

[L40](../PRD.md#L40) · [A04](../PRD.md#L884) · [A12](../PRD.md#L892) · `analysis.xlsx` · `analysis-no-cache.xlsx`

- **输入与操作**　断网打开含外部引用缓存的自动计算 XLSX，将 Data!B2 数量从 2 改为 3。先观察明细、合计与图表更新，再手动刷新透视表。
- **预期结果**　金额以分计，明细由 25000 变为 37500，合计由 45000 变为 57500，图表同步更新。透视表先标记过期，手动刷新后 A 组由 33000 变为 45500。外链缓存标明来源且不联网。
- **失败断言**　外部引用缺少缓存时保持未解析状态，不得冒充零或已算结果。该路径自动重算失败时禁止覆盖原文件。

[workbook.py](../tests/fixtures/workbook.py) · [test_analysis_scenario.py](../tests/test_analysis_scenario.py)

## 双屏放映与外屏热插拔

[L41](../PRD.md#L41) · [A05](../PRD.md#L885) · [A38](../PRD.md#L918) · `show.pptx` · `analysis.xlsx › Pivot!A1:B3`

- **输入与操作**　双屏放映 PPTX，第一页点击触发动画并播放本地视频，第二页由用户启用 60 秒倒计时与计分板，随后切页并拔掉外接屏幕再重新连接。
- **预期结果**　动画与视频无重复播放，离页即停止页内媒体。第二页观众屏仅接收授权叠加数据，备注、私密计时与控制面板仅在演讲者屏显示。
- **失败断言**　输出归属不明时先隐藏私密内容并暂停放映，保留黑屏或安全帧。待确认目标屏幕后再恢复，不得重复播放音轨或动画动作。

[presentation.py](../tests/fixtures/presentation.py) · [show_input.py](../tests/fixtures/show_input.py) · [sync.mp4](../tests/fixtures/sync.mp4) · [test_show_scenario.py](../tests/test_show_scenario.py)

## 无头编辑、导出与对象定位

[L42](../PRD.md#L42) · [A11](../PRD.md#L891) · [A12](../PRD.md#L892) · `headless.docx`

- **输入与操作**　在无窗口进程中，分别通过 Rust、C 与 CLI 按同一清单读取 DOCX，定位书签 OrderNo 将 R-17 改为 R-18，写入新副本并导出 PDF。
- **预期结果**　三个入口输出结果一致，导出 PDF 文字可选，缺字体警告可按书签 FontProbe 精确定位，且源文件保持不变。
- **失败断言**　使用过期修订提交时须按对象报告 StaleRevision 及失败操作，且不写出部分文档结果或 PDF 文件。

[headless.json](../tests/fixtures/headless.json) · [word.py](../tests/fixtures/word.py) · [test_word_scenarios.py](../tests/test_word_scenarios.py)

## 断网保存中断与版本恢复

[L43](../PRD.md#L43) · [A06](../PRD.md#L886) · [A07](../PRD.md#L887) · [A14](../PRD.md#L894) · `headless.docx` · `revision-42.docx` · `revision-43.docx` · `external.docx`

- **输入与操作**　断网状态下从已保存修订 41 开始，经历切窗与休眠唤醒，在保存修订 42 期间继续编辑至 43，并分别于原件替换前后终止工作进程。
- **预期结果**　依据提交记录与目标指纹可准确确认已落盘版本为 41 或 42，有效恢复点中的未保存内容还原为无路径副本，并显示未覆盖的变更区间。
- **失败断言**　提交结果不明时报告 CommitUnknown，不得自动重试覆盖，也不清除修改标记与恢复件。若目标文件已被外部替换则保留双方版本。

[recovery.json](../tests/fixtures/recovery.json) · [test_word_scenarios.py](../tests/test_word_scenarios.py)
