# DiveCrate 桌面控制器

WPF 桌面程序从内嵌资源中取出 Rust 控制器，核对内容摘要后启动 `Data/Runtime/DiveCrate.Core-<SHA256>.exe`。重定向标准输入和标准输出，标准错误用于诊断。控制器从 Runtime 识别便携根目录，新库默认在 Data/Library，旧库留在 Data。`manager-catalog` 在后台查询发布记录，下载、验签和重启由 WPF 管理。

## 本地协议

标准输入和标准输出均使用 UTF-8，每行一个 JSON 对象。诊断从标准错误输出。前端请求为 `{"event":"action","args":["page","library"]}`。所有事件和参数见 `src/protocol.rs` 中的 `Input`。

- `{"type":"state","data":{...}}` 提供状态变更。合并顶层属性，整组替换收到的列表。用户正在编辑的搜索框由前端维护，控制器仅在明确重置时发送相应值。表单以 `dialog:"form"` 和正整数 `form-id` 打开，以空字符串关闭。所有 `form-*` 请求需把该表单编号放在 `args` 首项。提交示例为 `{"event":"form-finish","args":[1,true]}`。含 `form-rows` 的包还带有 `form-edits`，表示该表单已处理的 `form-change` 次数，打开时为零。前端可将它与已发送次数比较，避免较早的行覆盖后续编辑。完成表单后需等到 `loading:false` 才可发起下一项操作。
- `{"type":"pick","kind":"packages","title":"选择 MOD 压缩包"}` 请求本机选择器。 `packages` 多选 `.zip`、`.7z` 或 `.rar` 文件，`folder` 单选目录，`arsenal` 单选 `.json` 文件。使用 `picked` 回复，`args` 的首项为绝对路径数组。取消时提交空数组，选择器报错时在 `args` 第二项附带错误信息。
- 将一次拖放的路径作为一个 `import-files` 请求发送，`args` 的首项为路径数组。只有在已绑定资料库且未忙时才导入。
- 部署进度通过 `deployment-progress` 和 `deployment-count` 更新，部署结束后清空两个字段。部署结束和空闲分别发消息，前端依据 `loading` 解锁。
- 用 `{"event":"shutdown","args":[]}` 请求关闭。控制器在资料库关闭并释放锁后发送 `{"type":"shutdown"}`。正在处理或有弹窗时返回状态提示，窗口保留。标准输入关闭也会唤醒等待表单或选择器的工作线程。

## 本地检查

在 `desktop-host` 下运行 `cargo test --locked --target x86_64-pc-windows-msvc` 和 `cargo build --locked --target x86_64-pc-windows-msvc`。该目录的 Cargo 配置启用 Windows 静态 CRT。界面构建与独立验证见[构建说明](../docs/implementation.md#从源码运行)。
