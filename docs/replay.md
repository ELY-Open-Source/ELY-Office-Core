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

当前仅实测已接入的进程、会话、视图与共享模型行为，未接入行为均保留未验证。局部回放通过不能据此声明宿主已完成切换或内核已通过完整验收。
