# ELY Office Core

按 [TASKS.md](TASKS.md) 首个未完成项执行。只改本项目。ElyOffice 仅作只读参考。产品边界与验收范围见 [PRD §1.3](PRD.md#L45-L52) 和[验收记录](docs/acceptance.md)。

- EOC 是离线 Rust 内核。无窗口，不依赖 GPUI。用公开规范、宿主行为和自制样本核对。开发、构建与发行不引入 LibreOffice 源码、定制补丁或运行依赖。
- 内核与桌面分开验收。宿主 v0.1.23 已增加 Linux arm64 桌面包。两套记录均覆盖 Windows x86_64、macOS arm64 与 x86_64、Linux x86_64 与 arm64。Linux arm64 单独核对三类编辑的测试宿主与真实桌面发行包。
- 记录原生、转译、跨编译、虚拟机与缺测。测试通过不能代替正式验收。只在隔离环境运行对照或来源审查。

## 构建环境

仅用 [huacnlee/cargo](https://huacnlee.github.io/cargo/)。先核对 `cargo --version` 和 `rustc -vV`。按项目设置环境，不修改全局配置。编译前检查并发任务和磁盘。测试运行 `python -B -m unittest discover -s tests -v`，需 FFmpeg 和 FFprobe。

### Windows

在指定开发机的 `Z:\Documents\Github\Rust\ElyOfficeCore` 下使用 `cargo`、`target`、`tmp`。仓库根的 `target` 是指向该网络盘对应目录的符号链接。每个构建进程先从仓库根运行以下检查。链接缺失或不匹配时停止。该版 Cargo 忽略 `CARGO_TARGET_DIR`。网络盘不支持跨检出复用所用的 junction。

```powershell
$ErrorActionPreference='Stop'
$buildRoot='Z:\Documents\Github\Rust\ElyOfficeCore'
$env:CARGO_HOME=Join-Path $buildRoot 'cargo'
$env:TMPDIR=$env:TEMP=$env:TMP=Join-Path $buildRoot 'tmp'
$env:CARGO_SHARE_WORKSPACE_UNITS='0'
$env:CARGO_FORK_AUTO_UPDATE='0'
$share=(Get-PSDrive -Name Z -PSProvider FileSystem).DisplayRoot
$destination=Join-Path $share 'Documents\Github\Rust\ElyOfficeCore\target'
$target=(Get-Item -LiteralPath .\target -Force)
if ($target.LinkType -ne 'SymbolicLink' -or $target.LinkTarget -ne $destination -or -not (Test-Path -LiteralPath $destination -PathType Container)) {throw $target.FullName}
if ((cargo --version) -notmatch 'huacnlee/cargo') {throw (Get-Command cargo).Source}
```

### macOS 与 Linux

项目内的工具放在 `.tools/bin`。使用项目内的 `.tools/cargo` 和 `.tools/tmp`。保留至少 100 GB 可用空间。只清理已确认属于本项目的旧产物。根分区容量不足的 ARM 主机保持系统只读，构建只写独立数据盘上的项目目录。记录主机缺口。

```sh
export PATH="$PWD/.tools/bin:$HOME/.cargo/bin:$PATH"
export CARGO_HOME="$PWD/.tools/cargo" CARGO_FORK_AUTO_UPDATE=0
export TMPDIR="$PWD/.tools/tmp" TMP="$PWD/.tools/tmp" TEMP="$PWD/.tools/tmp"
df -Pk / .
```
