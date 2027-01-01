<p align="center">
  <img src="desktop-wpf/Assets/crate.png" alt="潜兵整备箱应用图标" width="100" height="100">
</p>

<h1 align="center">DiveCrate · 潜兵整备箱</h1>

<p align="center">
  <a href="#支持范围"><img src="https://img.shields.io/badge/platform-Windows_x64-007ec6?style=flat-square" alt="Windows x64"></a>
  <a href="#本地构建"><img src="https://img.shields.io/badge/Rust-1.96-b7410e?style=flat-square" alt="使用 Rust 1.96 构建"></a>
  <a href="#本地构建"><img src="https://img.shields.io/badge/WPF-.NET_10-7955db?style=flat-square" alt="WPF 和 .NET 10"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-2ea44f?style=flat-square" alt="GPL-3.0-only"></a>
</p>

<p align="center"><strong>为《绝地潜兵 2》设计的本地 MOD 管理器。</strong></p>

<p align="center">
  <a href="#本地构建">本地构建</a> |
  <a href="#第一次部署">快速上手</a> |
  <a href="docs/guide.md#从-arsenal-搬过来">从 Arsenal 迁入</a> |
  <a href="docs/guide.md">使用指南</a>
</p>

<p align="center">
  <a href="docs/screenshots/library.png"><img src="docs/screenshots/library.png" alt="潜兵整备箱模组库，显示预设、MOD 加载顺序和选中 MOD 的详情" width="960"></a>
</p>

<p align="center"><sub>模组库界面预览，展示预设、加载顺序和详情。</sub></p>

---

日常作战用一套界面，夜间任务再加上照明，截图时关掉准星。把这几套搭配存成预设，下次选中对应的名字就能切换。

**切换预设不会立即改动游戏文件。** DiveCrate 会记住你的选择。等你点「仅部署」或「部署并启动」，看过变更清单并确认，才会改动游戏目录。

> DiveCrate 是独立社区工具。便携包不附带游戏文件、MOD 或加载器。第三方 MOD 可能在游戏更新后失效，运行脚本也有风险。首次部署前请保留原包和设置备份，只使用可信来源。

## 支持范围

| 项目 | 当前支持 |
| --- | --- |
| 桌面系统 | Windows x64，需要 [.NET 10 桌面运行时（Windows x64）](https://dotnet.microsoft.com/zh-cn/download/dotnet/10.0)。 |
| MOD 导入 | 拖入 ZIP、7z、RAR5 压缩包，或选择解压后的文件夹。 |
| 预设 | 每套分别保存 MOD、开关和加载顺序。版本、可选内容和主加载器由所有预设共用。 |
| 主加载器 | 已核验 MDL3 `3.6.0-dev.1` 和随包的 Data Hub `0.7.5`。Windows 可检查运行组件。 |
| 更新检查 | 普通 MOD 和 MDL 支持 GitHub、Nexus Mods。DiveCrate 自身检查 GitHub Releases。 |

## 第一次部署

1. 按[构建说明](docs/implementation.md#从源码运行)生成 `DiveCrate.exe`。将它放在可写的本地文件夹，双击后按提示创建或打开资料库。已经用 Arsenal 部署过 MOD 的玩家，先看[迁入和接续管理](docs/guide.md#从-arsenal-搬过来)。
2. 把 MOD 拖进窗口，勾选要导入的内容并确认入库。点名称看详情，用左边的开关启用，右边的箭头调整顺序。
3. 打开「兼容性检查」。两个 MOD 改到同一处资源时，可以在 MOD 详情里点「查看重叠」，核对双方的可选内容和优先级。排在后面的 MOD 通常优先。
4. 退出游戏，点**「仅部署」**。首次使用时核对游戏目录，核对部署清单后确认。想接着玩，可以选「部署并启动」。

想先看看部署后的目录结构？点「预览导出」，可以把整套搭配导出到单独的文件夹。

## 只想关掉一个效果？

点开 MOD 详情，在右侧取消勾选要关闭的可选内容，再部署一次。这个选择会影响所有使用该 MOD 的预设。

如果要改的是快捷键、提示位置或显示时长，打开「MOD 设置」搜索对应选项。Windows 可以在关闭游戏后保存已核实的本机设置，手动选择的目录可以另存副本。修改设置无需重新部署。

## 检查更新

- **MOD 和 MDL**　点详情里的「检查更新」，填入 GitHub 仓库或 Nexus 作品地址，也可以两个都填。点「保存来源」可供下次使用。更新来源跟随 MOD，本地版本号跟随当前选中的版本。
- **DiveCrate**　启动后默认检查更新。有正式版更新包时，可在「关于 → 检查更新」下载，也可拖入已取得的官方签名 ZIP，确认后重启安装。可在「管理器设置」关闭检查或开启后台下载。[查看具体步骤](docs/guide.md#检查管理器更新)

日常管理可以离线完成。手动检查时，两个平台会分别显示查询结果，你可以打开发布页自行下载。DiveCrate 不会自动替换已安装的文件。

## 本地构建

当前分支使用 WPF、.NET 10 SDK 和 Rust 1.96。应用内嵌 Rust 控制器，后台程序放在 `Data/Runtime`，更新和备份放在 `Data/Updates`。新库默认使用 `Data/Library`，旧库保留在原位置。

~~~powershell
cd desktop-host
cargo build --locked --target x86_64-pc-windows-msvc
cd ..
dotnet restore desktop-wpf/DiveCrate.csproj --locked-mode
dotnet run --no-restore --project desktop-wpf/DiveCrate.csproj -p:HostPath="$((Resolve-Path desktop-host/target/x86_64-pc-windows-msvc/debug/divecrate-host.exe).Path)"
~~~

Windows 使用带 MSVC 和 Windows SDK 的 x64 开发者终端。详见[构建与测试说明](docs/implementation.md#从源码运行)及[界面预览](tools/ui-preview/README.md)。

## 许可

DiveCrate 采用 [GNU GPL 第 3 版](LICENSE)（`GPL-3.0-only`），允许商业使用和收费分发。分发受 GPL 约束的修改版时，须使用相同许可，并按 GPL 提供完整对应源码。个人或组织内部的私人修改无需主动公开。

第三方组件仍按各自许可使用，详见[第三方声明](docs/THIRD-PARTY.txt)。与 DiveCrate 完全独立的普通 MOD 保留各自许可，单纯导入或部署不会改变它们的许可。
