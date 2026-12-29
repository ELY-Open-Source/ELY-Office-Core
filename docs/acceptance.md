# EOC 与 ELY Office 验收记录

EOC 1.0 内核发布与 ELY Office 默认切换独立验收并分别记录。内核单独发布不代表宿主完成替换，也不能推断已超过 Microsoft Office。

## EOC 1.0 内核发布验收

须通过 G02 内核性能、G03 内核兼容性、G04、G05 及 §3 内核能力。证据须包含五个系统与架构组合的库、工作进程、SDK、CLI、测试宿主及独立报告。Linux arm64 以独立 SDK、CLI 和测试宿主验收，不计为桌面发行包。

[core.json](../acceptance/core.json) · [PRD §1.1](../PRD.md#L28-L35) · [§15.3](../PRD.md#L972-L977)

## ELY Office 默认切换验收

ElyDoc、ElyTable、ElyShow 须通过 G01、G02 桌面性能、G03 桌面兼容性、G04、§14 宿主验收，覆盖 Windows x86_64、macOS arm64、macOS x86_64、Linux x86_64。须用同一已验收 EOC 二进制，记录宿主提交、发行包、平台和全部对照版本。

[desktop.json](../acceptance/desktop.json) · [PRD §12.1](../PRD.md#L521-L536) · [§15.4](../PRD.md#L979-L984)

宿主或其他应用故障影响 §14 联测、安装升级或用户数据时，阻止默认切换。若故障归因于 EOC，须先通过对应内核回归测试方可恢复切换验收。

[faults.json](../acceptance/faults.json) · [PRD §14](../PRD.md#L873-L934)

## 验收记录检查命令

各项记录须按平台和应用登记实际构建、对照版本与可复查报告路径。缺少实测证据时一律标记未验证，不得用空记录、占位路径或自报通过代替实测结果。

```sh
python -B scripts/check_acceptance.py core
python -B scripts/check_acceptance.py desktop
```

两条检查命令独立返回退出码。0 表示对应验收记录检查通过，1 表示未验证或未通过，2 表示命令参数或记录格式错误。脚本仅核验记录，不执行产品测试也不触发发布。

[check_acceptance.py](../scripts/check_acceptance.py) · [test_acceptance.py](../tests/test_acceptance.py)
