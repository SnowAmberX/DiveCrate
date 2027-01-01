# DiveCrate UI 实时预览

预览使用桌面项目的 WPF 界面和 Node.js 内存模拟数据。安装 .NET 10 SDK 和 Node.js 22 或更高版本后，在项目根目录双击「预览界面.cmd」，也可以从终端启动。预览工具没有 npm 包依赖。

```powershell
pnpm --dir tools/ui-preview start
pnpm --dir tools/ui-preview start --compact
pnpm --dir tools/ui-preview start --loader-team
pnpm --dir tools/ui-preview start --loader-detail
```

默认窗口尺寸为 1152×688。使用 `--compact` 检查 760×500 布局。窗口底部的「界面示例」可打开空库、导入、版本管理、迁移、部署进度和首页异常状态。在「MOD 设置」打开「全息作战界面」可编辑示例设置。「切换预览场景」提供 14 种读取、保存和恢复情形。

示例数据仅保存在进程内。导入、部署、保存、恢复和目录选择均使用模拟结果。拖入本地压缩包只打开示例包的检查流程，路径和文件内容不会用于导入。重启预览会还原示例数据。

## 开发与截图

```powershell
pnpm --dir tools/ui-preview start --watch
pnpm --dir tools/ui-preview start --screenshot .codex-tmp/ui-preview.png
pnpm --dir tools/ui-preview start --check
pnpm --dir tools/ui-preview test
```

`--watch` 用 .NET 文件监视器跟踪桌面项目。可热重载的修改沿用当前示例数据，应用重启时会还原数据。修改 Node.js 模拟脚本后重新打开预览。截图由 WPF 界面生成，启动器把截图路径解析为相对于仓库根目录的绝对路径。`--check` 验证模拟交互，`test` 验证设置场景和跨进程协议。

需要直接启动桌面项目时，可将模拟脚本的绝对路径传给 `--preview`。

```powershell
dotnet run --project desktop-wpf/DiveCrate.csproj -- --preview (Resolve-Path tools/ui-preview/preview.mjs).Path
```

可将 `DIVECRATE_PREVIEW_NODE` 设置成 Node.js 可执行文件的绝对路径。用 Node.js 启动预览工具时，启动器会让桌面项目使用同一个 Node.js 可执行文件。
