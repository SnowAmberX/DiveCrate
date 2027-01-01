# DiveCrate 验证指南

按实际工作树的 [CI 工作流](../.github/workflows/ci.yml) 与 [构建说明](implementation.md#从源码运行) 验收。只运行能覆盖相应改动的检查。

- Rust 核心与控制器分别在项目根和 `desktop-host` 运行 `cargo test --locked --target x86_64-pc-windows-msvc`。测试目录使用独立的非 C 盘目录，按需指定 `DIVECRATE_TEST_ROOT`。
- Rust 样式和静态检查在两个目录分别运行 `cargo fmt --all --check` 和 `cargo clippy --locked --all-targets`。
- 在 `desktop-wpf` 运行下面的桌面自检，`$hostPath` 取已生成的 Windows 控制器绝对路径。发布构建不传 DesktopTests。仅运行桌面自检不足以验证单 EXE。

~~~powershell
dotnet restore DiveCrate.csproj --locked-mode
dotnet build DiveCrate.csproj -c Release --no-restore -p:DesktopTests=true "-p:HostPath=$hostPath"
dotnet bin/Release/net10.0-windows/win-x64/DiveCrate.dll --self-test
~~~

预览工具在 `tools/ui-preview` 使用 `pnpm test`，核对标准及紧凑布局和受影响的交互。发布程序应在可写空目录确认实际内嵌控制器、首次打开、同目录重开、未知后台文件拒绝与正常关闭。请使用合成资料和独立测试目录，避免影响日常使用的资料库、Steam 和游戏。
