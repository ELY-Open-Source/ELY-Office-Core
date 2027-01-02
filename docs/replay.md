# EOC 独立测试宿主回放说明

独立测试宿主用于单独重放 EOC 行为基线并输出逐项运行记录，无需 ELY Office 源码、图形界面或安装包。

请先按项目构建环境配置使用 huacnlee/cargo，在同一版本下构建 eoc-worker 与 eoc-test-host，确保两端构建标识一致。

```text
cargo build --locked --release -p eoc-worker --bin eoc-worker --example eoc-test-host --target <target>
```

运行时首个参数传入本次构建的 eoc-worker 路径，第二个参数为可选用例 ID，省略时按清单逐项运行全部用例。

```powershell
.\target\x86_64-pc-windows-msvc\release\examples\eoc-test-host.exe .\target\x86_64-pc-windows-msvc\release\eoc-worker.exe process.handshake
```

```sh
target=$(rustc -vV | sed -n 's/^host: //p')
"./target/$target/release/examples/eoc-test-host" "./target/$target/release/eoc-worker"
```

每项用例均按基线编号登记前置状态、输入、可观察结果与失败断言，运行记录按用例分别输出以便逐项核对。

退出码 0 表示所选用例全部通过，1 表示存在失败或未验证项，2 表示命令参数、用例编号或内置清单无效。

当前 524 项中 297 项通过，227 项未验证。未验证项逐条登记在 [unverified.tsv](../tests/replay/unverified.tsv)，只写一项所需条件和一条原因。

| 所需条件 | 含义 |
| --- | --- |
| `kernel` | 内核没有该能力，或取值范围与用例不同 |
| `host` | 状态或步骤由宿主持有 |
| `desktop` | 需要窗口、系统剪贴板或输入法 |
| `argument` | 被拒参数无法传给有类型的接口，由宿主命令表拒绝 |
| `device` | 需要真实设备 |

宿主命令由测试宿主的 `commands` 模块按同一流程重放：建立并回读前置状态，执行，逐键核对结果，核对撤销，再核对拒绝与保留状态。读不出的键按失败处理。拒绝必须来自内核，且与用例改动的条件相符。测试宿主只换算参数，不能替内核算出答案。

`authoring.desktop.*` 只核对内核给出的显示位置、预览与放映取样、保存文件和 PDF，不代表真实窗口。局部回放通过不能据此声明宿主已完成切换或内核已通过完整验收。
