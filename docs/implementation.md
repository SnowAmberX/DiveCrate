# DiveCrate 构建与运行

DiveCrate 面向 Windows x64，采用 Rust 核心与 WPF 桌面界面。

[使用指南](guide.md) · [验证指南](agent-workflow-verification.md)

## 运行条件

- **Windows x64**　打开便携目录里的 `DiveCrate.exe`。程序从 Windows 系统目录加载 `archiveint.dll` 读 ZIP、7z、RAR5。系统没有该组件或文件不受支持时，先使用外部工具解压，再在界面选择文件夹。不要把网上下载的 DLL 放进管理器或游戏目录。
- **桌面运行时**　请安装 .NET 10 Windows Desktop Runtime x64。发行程序仅包含一个应用 EXE，首次运行会在程序旁生成并校验 Rust 后台文件。
- **资料位置**　请将应用放在可写的本地文件夹。新资料库默认位于 `Data/Library`，旧 `Data` 库原地打开。建议使用非 C 盘目录。系统管理的运行时缓存、字体和文件选择器最近记录由 Windows 控制。

## 做了什么，为什么

| 使用场景 | 已实现的处理 | 原因或限制 |
|---|---|---|
| 第一次打开 | 默认在可写且位于 C 盘以外的程序目录下使用 Data。选中其他目录时，新建要求空目录，打开要求已有资料库 | 让资料能整体搬走。不会静默另建一套空资料来掩盖打不开的旧库 |
| 导入下载包 | 支持文件夹、ZIP、7z、RAR5，能列出多包候选。检查 manifest、patch 主文件、stream、gpu_resources 和资源表 | 原包保持原状，忽略包里的安装程序。不支持的格式或不安全的路径会拦截。不支持分卷和密码包 |
| 改变搭配 | 每个预设保存成员、顺序和开关。可复制、改名和删除其他预设。按名称、搜索和筛选不改加载顺序 | 切换预设时不会顺便换掉版本、可选内容和主加载器 |
| 同一 MOD 的多个版本 | 分别收藏版本，切换前列出内容变化、相关预设和可复用效果的建议 | 同名文件夹未必代表同一效果。建议项由玩家决定是否勾选 |
| 主加载器 | 已核验的 MDL3 3.6.0-dev.1 和内置 Data Hub 0.7.5 按包标识、选项结构、相对路径及五个文件的 SHA-256 识别。可能是其他版本或内容有变的包会显示核对提示 | 只有完整匹配的包进入主加载器侧栏。多个不同作品争用启动入口时阻止导出。已知主加载器按对应归档的覆盖规则放在后面 |
| 冲突检查 | 按资源类型、名字和可验证的数据范围比较。能追溯的重叠标出两边 MOD、可选内容和顺序 | 可以从结果里定位并预览调整。重叠不等于游戏一定出错，调整顺序也不会让两份资源消失 |
| 从 Arsenal 迁移 | 找到来源，选择预设和必要的共同选择。逐项保留原始选择、顺序和差别，包文件验证后复制进自己的库 | 迁入不替换已有选择，也不自动设为所有搭配共用的加载器。确认切换是单独一步 |
| 可选内容与磁盘 | 详情说明跟随实际文字宽度换行，内容多时可滚动。资料库显示本库 MOD、其他已用和可用空间 | 本库只计目前登记的去重文件大小。磁盘容量和用户可用空间来自所在卷。条形按比例估算，非零小段保留最小可见宽度，无法取得可靠容量时不画比例 |
| MOD 设置 | 查找和搜索本机面板、查看当前版本附带的默认选项。支持开关、单选、多选、数值和部分键位 | 只对自动发现且经核对的 Windows 本机面板开放直接保存。手选目录 可另存副本。未知或由游戏管理的值保留 |
| 接续 Arsenal 部署 | 从现有文件的提示或资料库进入。核对上次部署的预设、原来的文件和已迁入的记录。完整匹配且玩家单独确认后才登记 | 只登记原件，部署时再核对改动。切回 Arsenal 前可先还原，再让出管理权 |
| 部署和启动 | 首页按计划与上次部署记录比较。点击部署先核对 Steam 安装和现场文件，再按 MOD 确认。可在成功后启动游戏 | 同名预设、切换版本和改动次数本身都不能证明游戏安装一致。启动会复核目标、程序和补丁，部分安装需手动在 Steam 启动 |
| 输出文件 | 核对导出清单后，向一个全新文件夹输出独立副本和清单。设置副本也要求新文件名 | 输出可自行移动或修改。不会把库里的硬链接交给外部编辑 |
| 上次操作中断 | 资料库显示未决输出。重新选择原上级目录，只核对文件、目录身份及内容后补记完整结果。也可停止核对并保留现场 | 不猜测未知文件的归属。没有完整清单或写到一半的临时文件需要人工确认，管理器不自动续写、不递归清空 |

文件与目录选择使用 Windows 原生对话框。

### MDL3 版本和运行组件

兼容性检查根据当前选择核对 HolographicHUD 主项所需的 MDL3.6 和 Data Hub 0.7.5。只启用 HUD 的静态光效或标记时，不要求这组依赖。

选用已核验的 MDL3 后，在兼容性检查中点「重新检查」可核对运行组件。Windows 按已选版本的文件大小和 SHA-256 分别检查 `%ProgramData%\MDL3\mdl_core.dll` 与 `%LocalAppData%\MDL3\mdl_core.dll`。两处结果冲突时请逐项核对，旧版桥接文件会单独显示。检查只读取本机文件，匹配结果仅表示文件与已知组件一致。

### 硬链接和独立导出

把 MOD 放到游戏里时，同一分区可以多一个文件名指向库里同一份文件，这就是硬链接。清除游戏端文件名不会删掉库里的那一份。两边实际共享内容，直接改写游戏端的链接会连带影响库。跨分区要复制。同卷硬链接不受支持时，先核对复制方案和空间，再决定是否继续。独立导出始终创建副本。

计划优先按预设中的普通成员顺序，在同一个 MOD 内按声明的可选目录顺序展开，再排目录中的补丁编号。已核实的主加载器启动组放在对应归档的末位，主文件与伴随文件共用编号。变更预设不会直接写游戏。部署前复查游戏已关闭，预览里能展开文件详情。成功后记录预设标识和部署时的名字。老版本没有这两项的记录不会被猜成当前预设。

桌面只请求 Steam 启动固定的 App ID 553850。Windows 通过本机安装记录与客户端的离线签名、路径、身份校验。用户提供的包、文件路径和链接都不会成为启动命令。请求发出不表示进入游戏。启动失败会与部署结果分开提示。

### 如何清理与换库

资料库保存安装记录。首次写入或确认接续时，会在已确认的游戏根目录建立 `.divecrate-deploy`。里面的标记、锁和临时目录用于核对归属。只看预览不会创建这个目录。清除会移走核对无误的已管理补丁，留下工作目录，便于下次部署。普通关联仅在没有已部署文件和未处理操作时才能解除。控制目录出现陌生文件时，应先查明来源。解除过程被中断可以回「资料库」继续。

接续 Arsenal 时，用最初迁入的来源记录重建安装清单。用户后来改动可选内容，不会改变用于核对的旧清单。每个补丁组包括主文件及其伴随文件。只接受顺序可以唯一对应的完整内容。已知主加载器两个完整文件组的位置不同，可以按原编号记录。多余、缺失、内容不符、出现外部硬链接或匹配不唯一时停止。点「确认接续管理」后只记归属和原清单，这时取消下一次部署，管理记录仍然保留。

接续后换回原管理器，先按需在「资料库」点「还原原文件」。还原使用最初记录的名称和内容，生成独立副本，不撤销你改过的预设和 MOD 设置。然后单独「交还管理」。交还时还会核对游戏里的文件。交还完整结束后原补丁留在游戏里，管理关联解除。操作步骤见[还原并交还 Arsenal](guide.md#想换回-arsenal)。

游戏装在其他盘时，可自动查找 Steam 列出的其他本地库，也可手动选择实际游戏安装目录、它的 `bin` 或 `data`。读取 Steam 清单以核对 553850 和安装文件夹，检查游戏程序及基础数据。预览和确认都会检查运行状态。程序没有锁住 Steam 或其他管理器，执行期间请保持游戏关闭，暂停更新和其他管理器。

### 自动读取 MOD 设置

Windows 从当前用户系统登记的漫游目录查找 `Arrowhead\Helldivers2`。遇到多处结果先选目录。路径缺失、受限或含不安全的跳转时可以手动选本地实际位置，以查看或另存。

以训练示例为例，`training_options.json` 说明有哪些选项，`training_settings.txt` 记录本机保存的选择。导入时还能读取和 `manifest.json` 同目录的选项说明，用于游戏首次运行前的预览。默认值不代表玩家正在使用的值。设置文件不会加入游戏补丁清单，也不会在部署时被写回。

Windows 直存由 Rust 控制器取得针对一份既有配对的编辑许可。先展示写入位置，拒绝重复键、多个说明共用一份值文件、重解析点、非预期硬链接及失效的版本。游戏须已退出。保留已编辑的草稿，搜索只改变显示，不能把隐藏的勾选项清空。确认写入不会增加预设修订或改变部署记录。

原地保存需要私有备份。核心用受保护的文件句柄核对描述、数值和所在目录，在资料库里暂存两份仅当前用户可读写的副本，登记写前阶段再写出并回读。改写本身存在中断窗口。下次打开可核对原值、预期值和现值，完整一致才收尾，内容不明时保留现场和副本。未结束的写入会阻止从 DiveCrate 启动游戏。仅清理备份未完成与写入中断分开处理。不同面板和操作不能抢用同一个请求键。不支持持久私有权限的资料卷应使用另存或换库。

参考了 [HD2 Mod CLI 调用的设置工具](https://github.com/pat-pat-patrick/hd2-mod-setting-gui#readme)的[目录规则](https://github.com/pat-pat-patrick/hd2-mod-setting-gui/blob/04c514396cfd5ec3b323b8e229dc93ed8722cc70/src/Hd2ModSettingGui/Core/Environs.cs#L14)与[设置读取约定](https://github.com/pat-pat-patrick/hd2-mod-setting-gui/blob/04c514396cfd5ec3b323b8e229dc93ed8722cc70/src/Hd2ModSettingGui/Core/Protocol.cs#L459-L487)，以及 [CLI 显示磁盘空间的方式](https://github.com/pat-pat-patrick/hd2-mod-cli/blob/v0.29.0-dev/gui/QuickDeploy/MainWindow.xaml.cs#L5604-L5627)。DiveCrate 自己在 Rust 和 WPF 中实现这些流程，无需安装外部工具。

## 检查更新

在 MOD 详情中打开「检查更新」。可以填 GitHub 仓库、绝地潜兵 2 的 Nexus 作品页或编号，并补充当前构建的版本号。保存后，来源会随这个 MOD 保存在资料库，填写的版本号只关联当时选中的构建。已有 Nexus 迁入记录和已核验的 MDL 构建会提供默认值。

MOD 和 MDL 按下「检查更新」才会联网。GitHub 和 Nexus 分别显示结果，版本号无法比较时可打开发布页核对。MDL 的 GitHub 版本取发布包名里的程序版本。客户端查询使用系统的 curl。

「关于 → 检查更新」只查询 [DiveCrate GitHub Releases](https://github.com/SnowAmberX/DiveCrate/releases)。仓库为私有时，可使用系统已安装的 GitHub CLI 和有访问权限的已登录账号。应用不会要求输入令牌或保存令牌。

「管理器设置」中的「检查更新时包含测试版」默认开启，旧库没有该字段时也开启。偏好随资料库保存，所有预设共用。桌面只在保存新值时提交请求，不改预设成员或 MOD 来源。手动检查时，从 GitHub 返回的前 30 条发布记录中分别选出版本号最高的正式版和测试版。忽略草稿，GitHub 标为预发布或版本号带预发布后缀的条目归入测试版。关闭开关后只展示正式版。此规则不改变普通 MOD、MDL 和 Nexus 的版本选择。

默认在资料库打开约 12 秒后匿名检查。自动下载默认关闭。内置下载仅接受固定仓库的正式版 Windows x64 包和限定的 GitHub HTTPS 重定向，最大 64 MiB。手动更新可导入已取得的官方签名 ZIP。

新版本标签通过测试和包检查后，`tools/sign-update.ps1` 只在标签工作流内读取 Actions Secret `DIVECRATE_OTA_PRIVATE_KEY`，核对内置公钥，向 ZIP 加入 UTF-8 清单 `update.json` 和 Base64 签名 `update.sig`，再生成包的 SHA-256。签名使用 ECDSA P-256、SHA-256 和 IEEE P1363 格式，覆盖清单原始字节。只创建未公开草稿，由维护者手动发布。手动演练不使用正式密钥，不能作为 OTA 包。请保护有写入权限的账户和发布标签。更换或遗失私钥前需安排信任迁移，旧客户端不会自动接受新公钥。

客户端只取清单指定的 `DiveCrate.exe`，复核平台、版本、长度和内容摘要。更新器临时副本在 `Data/Updates` 内等待旧进程退出，保留旧 EXE，再启动新版。窗口、内嵌后台版本和资料库就绪后才确认成功。中断恢复记录受 Windows DPAPI 保护，更新中不要切换账户或搬家。程序回退不包含资料库回退，改动数据库格式前须另行验证向后兼容。

## 代码入口

| 位置 | 负责的工作 |
|---|---|
| [desktop-wpf](../desktop-wpf/DiveCrate.csproj) | .NET 10 Windows Desktop，C# 编写 WPF 控件与布局，依赖锁定在 packages.lock.json |
| [窗口与控件](../desktop-wpf/) | 桌面缩放、原生选择器、导航、模组和预设、工具页及弹窗 |
| [desktop-host](../desktop-host/README.md) | 从便携目录的 `Data/Runtime` 启动的 Rust 控制器。通过标准流交换逐行 UTF-8 JSON，处理状态、进度、拖放、选择器和关闭保护 |
| `desktop-host/src/core.rs`、`app.rs` | 后台线程持有同进程的 `Session`，顺序处理命令。沿用请求编号、修订号、预览和提交校验，界面不直接改 SQLite |
| `desktop-host/src/import.rs`、`migration.rs`、`tools.rs` | 入库、选择共用版本与主加载器、Arsenal 迁入、兼容性、导出、搜索、编辑和另存设置 |
| `desktop-host/src/deployment.rs`、`settings_discovery.rs`、`conflicts.rs` | 安装位置、部署和启动、还原与交还、清除与中断核对、查找本机设置、处理重叠 |
| `desktop-host/src/form.rs`、`screen.rs`、`presentation.rs` | 生成表单、列表及可读提示。用户确认内容后才把选择传给工作线程 |
| `src/api.rs` | 处理当前会话、资源引用和操作分派。桌面控制器直接调用 Rust 核心 |
| `src/model.rs`、`src/store.rs` | 两套预设可以共享同一组文件和选择。SQLite 保存状态、版本、资产、请求结果和迁移凭据。库内 objects 按内容摘要去重，staging 用于暂存 |
| `src/fsx.rs`、`src/package/`、`src/plan.rs` | 路径和身份核验、归档读取、清单及资源解析、加载顺序、覆盖分析和导出计划 |
| `src/arsenal/`、`src/settings/` | 来源映射、冲突决策、来源对照和设置字段验证 |
| `src/publication.rs` | 写入前记录目标身份、临时名和任务编号。完整核对后无覆盖发布，完成回执和请求结果在同一数据库事务中确认 |
| `src/deploy/` | 本地 Steam 库、安装身份、运行状态、预览与确认、差异与来源、文件操作、中断恢复和 Steam 启动。真实部署与合成测试目标分开 |
| `src/settings/live.rs`、`live_windows.rs`、`live/journal.rs` | 限时授权、已核实的系统根、私有备份、原地保存、核对和中断清理 |

预览只在当前会话和相同资料库修订中有效。释放父来源会使关联候选与预览失效。提交时重新检查来源和目标身份。重复请求编号只允许重放同一操作。失联后可按原请求键查询结果。正在保存时禁用其他写操作，失败可重试或明确放弃。实际部署、清除、还原及中断核对可以显示当前阶段。

`Session::handle_with_deployment_progress` 沿用原请求处理和鉴权。桌面用 `DeploymentProgress` 只读观察本次提交或恢复。准备与放入各计新增和替换数，移开原文件计移除和替换数。计数在相应步骤完成后增加。核对、撤回和收尾只报阶段。UI 约每 100 毫秒取样，可能看不到持续时间很短的阶段，不能以进度代替最终回执。没有观察者时仍走相同的进程检查与事务。

### 迁移预设

桌面先调用 `discoverArsenal` 检查固定位置。玩家选择后，向 `inspectMigration` 传入所选文件的 `dataRef`。返回的 `profiles` 提供每套预设的键、名称和 MOD 数量，`deployedProfile`、`selectedProfile` 与 `suggestedModsRoot` 用来辅助选择。此时还没扫描 MOD 文件。

确认后调用 `previewMigration`，将名单的 `previewRef`、`digest` 分别作为 `inventoryRef`、`inventoryDigest`，连同 `profileKeys` 和已确认目录的 `modsRef` 一起传入。缺少源排序方向时补充 `top`。旧调用方式仍可直接传 `dataRef` 与 `modsRef` 全选。两种方式不能混用。随后按提示核对目录映射和可选内容，最后才由 `commitMigration` 将文件复制到自有库并保存结果。离线对照使用 `listMigrationRows`。当普通 MOD 能证明与原来同一构建时，`matchingSourceChoices` 给出来源选项，界面直接显示这次开关或更换了什么。不同构建的选项序号不能直接比较，仍展示两份说明。迁入、接续和交还的操作见[使用指南](guide.md#从-arsenal-搬过来)。

## 从源码运行

在 Windows x64 上安装 .NET 10 SDK、Rust 1.96、MSVC 与 Windows SDK。请在仓库根目录启动 PowerShell。进入 `desktop-host` 后运行 Cargo，确保采用项目的静态 CRT 设置。

~~~powershell
Push-Location desktop-host
cargo build --locked --release --target x86_64-pc-windows-msvc
Pop-Location
$hostPath = (Resolve-Path desktop-host/target/x86_64-pc-windows-msvc/release/divecrate-host.exe).Path
dotnet restore desktop-wpf/DiveCrate.csproj --locked-mode
dotnet publish desktop-wpf/DiveCrate.csproj -c Release -r win-x64 --self-contained false --no-restore "-p:HostPath=$hostPath" -o dist/Windows-WPF-x64
~~~

`HostPath` 指向本次编译的 Windows 控制器。分发时只需一个应用程序，首次打开时会生成 `Data/Runtime/DiveCrate.Core-<SHA256>.exe`，再次打开会校验复用。出现同名未知文件时请使用可信程序和新的空目录。发布时会重新构建，不能加 `--no-build`。测试构建与发布分开，详见[验证指南](agent-workflow-verification.md)。只看界面可用[合成预览](../tools/ui-preview/README.md)。

## GitHub Actions 构建

[CI](../.github/workflows/ci.yml) 在 Windows x64 执行 Rust 核心和控制器测试、格式与静态检查、WPF 自检。纯文档改动可以跳过编译，包内说明和第三方声明仍触发检查。

[Release Windows x64](../.github/workflows/release.yml) 只构建 Windows 客户端。手动演练从 main 选择包含 WPF 工程的版本标签。只有同一提交已经完成 Windows 和汇总检查才复用 CI，否则并行执行独立测试。构建从标签取得锁文件和应用源码，打包时核对版本、单文件输出、ZIP 内容、窗口启停、资料库创建和后台文件摘要。

全部必需检查通过后，汇总任务从同次运行下载制品，核对 GitHub 制品摘要、Windows ZIP 及其 SHA-256 校验文件。手动演练只保留这个 Actions 制品。只有推送指向 `main` 历史中提交的正式版本标签，才会为新版本创建未公开草稿并附上这两个文件。同次运行重试时校验已上传的附件并补齐缺失项，异内容或其他发布会令任务停止。发布由维护者确认。

## 发行与许可

DiveCrate 按 [GPL-3.0-only](../LICENSE) 分发。便携包随附 `LICENSE` 和 `THIRD-PARTY.txt`。分发二进制时，需按 GPL 第 3 版向接收者提供该构建的完整对应源码，包括构建所需的脚本与相关材料。仅能由已授权账号访问的仓库链接不能替代向接收者提供源码。

Windows 版未做代码签名。
