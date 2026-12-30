<p align="right">
  <strong>简体中文</strong> · <a href="./README.en.md">English</a>
</p>

<p align="center">
  <img src="./src-tauri/icons/128x128.png" width="76" height="76" alt="">
</p>

# OpenDeskTools

OpenDeskTools 是一款面向 Windows 10 / 11 的桌面工具箱。你可以把一段文字或一张截图固定在屏幕上，一边对照一边工作，也可以在当前输入框里调出复制历史，或从鼠标旁的工具盘启动常用程序。

**[下载 Windows x64 版（OpenDeskTools.exe）](https://github.com/myBruceKing/OpenDeskTools/releases/latest/download/OpenDeskTools.exe)** · [最新发布说明](https://github.com/myBruceKing/OpenDeskTools/releases/latest) · [反馈问题](https://github.com/myBruceKing/OpenDeskTools/issues)

项目已用于日常工作，仍处于早期开发阶段。剪贴板、截图、贴图、二维码和快速启动均已实现，持续进行兼容性和实机验收。遥控器与语音输入为可选实验功能。

## 第一次使用

1. 将 `OpenDeskTools.exe` 保存到固定目录，双击运行。当前提供独立可执行文件，尚未提供安装包。界面依赖 Microsoft Edge WebView2 运行时。
2. 按 `F1` 框选一块屏幕，点工具栏的贴图按钮，把选区置顶。拖动可移动，滚轮可缩放，按 `Esc` 关闭贴图。
3. 在「快速启动」中固定常用程序，按住 `Ctrl+Shift+Space` 呼出工具盘。可以选择圆形、横向或纵向布局，也可以设置松开按键后保持显示。

**从旧版升级**时，先从托盘退出程序，备份当前数据目录并保留旧 EXE，再用下载的文件替换原路径下的程序并重新启动。启用了开机启动的用户请保留原来的文件名和路径。

## 默认快捷键

| 按键 | 用途 | 怎么用 |
| --- | --- | --- |
| `F1` | 区域截图 | 框选后用矩形、箭头、画笔、文字或马赛克标注。可撤销、重做、复制、保存、贴图或识别选区二维码。 |
| `F3` | 屏幕贴图 | 从内部历史取最近可用的图片或文字，跳过文件记录。可同时置顶多张，右键调整透明度、复制或保存。 |
| `F4` | 二维码转换 | 根据最新一条内部历史记录，将文字生成二维码，或读取图片中二维码包含的文字。结果写入历史并尝试同步到系统剪贴板。 |
| `Ctrl+Shift+Space` | 工具盘 | 在鼠标附近打开已固定的程序列表。可在快速启动页扫描、添加、排序或隐藏程序。 |
| `Win+V` | 剪贴板面板 | 在目标输入框中打开面板，用方向键浏览，按回车或双击输入。没有可用输入目标时仍可浏览和复制。 |

**按 Win+V 仍然出现 Windows 自带的面板？** 这个组合键由系统保留，OpenDeskTools 默认不开启强制覆盖。进入快捷键设置，编辑「剪贴板面板」，明确开启「强制覆盖系统热键」并保存，或改用其他未占用的组合键。其他快捷键也能在这里改绑和检查冲突。

主窗口可以搜索、筛选、收藏和删除历史，编辑文本记录，设置保留时长、数量上限和忽略的进程。主题支持明暗模式、自定义强调色和本地 PNG、JPEG、WebP 背景。常规设置提供托盘、开机启动、数据目录迁移和本地诊断选项。

## 近期更新

| 版本 | 主要变化 |
| --- | --- |
| [v0.1.5](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.5) | 遥控器可自选按键熄屏，设置页的详细说明收进圆形问号。自有代码改用 MITNC-1.0，第三方组件保留各自许可。 |
| [v0.1.4](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.4) | Win+V 面板切换选中项时复用未变化的行内容。快速启动在内存中缓存最多 48 个图标，剪贴板历史的来源图标仍单独保存。 |
| [v0.1.3](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.3) | 贴图直接写入 Windows 位图。以 3840 × 2160 原尺寸重绘为例，省去约 31.6 MiB 的临时像素缓冲。 |
| [v0.1.2](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.2) | 减少剪贴板主页面的重复渲染，逐行校验 PNG 预览，加快常见 Windows 位图解码。复制和保存贴图时共享原图。 |
| [v0.1.1](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.1) | 遥控器语音加入本地实时降噪、人声增强和限幅。减少截图、二维码和长文本处理中的重复工作。 |

## 遥控器与语音输入（实验功能）

已在小米 RC001-MS 蓝牙遥控器与微信输入法的组合上验证按住说话、松开出字，包括工具箱在后台或隐藏到托盘的场景。其他设备、驱动和输入法组合仍需验证。日常截图、贴图和剪贴板功能无需配置遥控器。

### 语音怎么接入

1. 在 Windows 配对兼容的蓝牙低功耗遥控器，再在工具箱中选择设备并连接。
2. 准备一对可用的虚拟音频端点。例如，工具箱输出到 `CABLE Input`，微信输入法的麦克风选择 `CABLE Output`。工具箱不会安装音频驱动或修改系统默认设备。
3. 在目标编辑框切换到微信输入法，将「按住说话」设为 `Ctrl+Win`。按住遥控器语音键说话，松开结束。RC001 松开后停止发送音频。

工具箱在本机解码 ATVV 音频，过滤低频杂音、分频降噪、增强人声并控制音量峰值，无需下载降噪模型。**语音转文字由输入法完成**，数据处理和联网行为取决于所用输入法。收到音频或检测到输入法响应，都不能保证目标编辑框已经出现正确文字。

<details>
<summary>按键映射、权限、断线恢复与录音留样</summary>

- **基本按键**可以独立于语音连接工作。基础通道可能保留 Windows 的原始动作，在已测试的 RC001-MS 上无法识别返回和音量加减，首次语音也可能被过滤。电源键仍可能触发系统行为。
- **完整按键支持**默认关闭。启用时需要管理员权限，程序将随 Windows x64 构建内置的原生 DLL 加载到所选设备宿主中。停止接收后，组件可能驻留至宿主退出。按键默认保持原生，可逐键改绑或禁用。
- **常用映射**包括退格、音量、静音、回车、方向键、显示桌面和切换窗口。完整接管时，方向键可在窗口选择器中导航，确认切换，返回取消。绑定移屏动作后，10 秒内按左或右移动当前窗口一次。
- **熄屏**可自行绑定到遥控器按键。松开按键时请求 Windows 关闭显示器，电脑继续运行。此动作不改变自动熄屏时间。基本模式下电源键仍可能触发休眠，建议选用其他按键。
- **长按关机**默认需要按住 3 秒，可调整为 2–10 秒。提前松开或断连会取消，电源键不提供此绑定。
- **连接恢复**分别处理语音和完整按键通道，遇到暂时断连时按 2、5、10 秒间隔重试，主动断开或停用后停止重试。
- **录音留样**默认关闭。点击「录制下一段」后最多保留 60 秒，使用与虚拟声卡相同的 16 kHz 单声道处理结果。即使输入法未启动也可留样，只有在保存对话框中确认才会写入 WAV。

</details>

## 本地数据与诊断

默认数据目录为 `%APPDATA%\com.opendesktools.app\`。迁移目录或使用 `--data-dir` 后，请以实际生效的目录为准。设置和历史记录保存在 `opendesktools.sqlite3`，历史图片与来源图标保存在 `files/`。备份时请保留整个数据目录，里面可能含有你复制过的敏感内容。

启用本地诊断后，日志位于数据目录的 `diagnostics/` 下。

| 文件 | 记录内容 |
| --- | --- |
| `clipboard-runtime.log` | 剪贴板读写、目标窗口恢复和按键发送的阶段、结果、重试、耗时和可获取的进程号。该日志不记录剪贴板内容、文件路径或窗口标题。 |
| `clipboard-runtime.previous.log` | 当前日志达到约 1 MiB 后轮转，仅保留上一份。 |
| `startup-latest.log` | 最近一次启动的进程号、启动阶段和健康状态。 |
| `crash-*.log` | Rust panic 报告，无法覆盖所有 Windows 原生崩溃。 |

## 构建与开发

推荐使用与 [Windows CI](./.github/workflows/ci.yml) 一致的 Node.js 22 和 pnpm 11.1.3。仓库的 [Node 版本检查](./scripts/check-node.mjs) 下限为 20.0.0。还需要 Rust stable（MSVC）、Visual Studio C++ 构建工具和 WebView2。

```powershell
corepack enable
corepack prepare pnpm@11.1.3 --activate
pnpm install --frozen-lockfile
pnpm tauri dev
```

默认用 `pnpm tauri build --debug` 构建调试版，使用 `pnpm tauri build` 构建发布版。可执行文件分别位于 `src-tauri/target/debug/` 和 `src-tauri/target/release/`。[Tauri 配置](./src-tauri/tauri.conf.json) 关闭了安装包生成。Windows x64 构建会编译并嵌入 [遥控器原生组件](./native/remote-input-agent/)。

<details>
<summary>代码入口与质量检查</summary>

- [React 与 TypeScript 应用](./src/app/) 通过 Tauri 命令与 Rust 通信。主窗口的[设置页面](./src/pages/)和[独立浮窗](./src/surfaces/)复用[界面组件](./src/components/)。前端由 Vite 构建。
- [桌面入口](./src-tauri/src/lib.rs) 注册命令，[启动流程](./src-tauri/src/startup.rs) 与[窗口事件](./src-tauri/src/window_events.rs) 分开维护。
- [命令层](./src-tauri/src/commands/)和全局快捷键调用[共享操作](./src-tauri/src/actions/)。例如，点击截图按钮和按 F1 都进入[同一截图流程](./src-tauri/src/actions/capture.rs)。
- [基础服务](./src-tauri/src/infrastructure/)负责 Windows API、SQLite、剪贴板、图片与设备访问。

```powershell
pnpm check:node
pnpm check:source
pnpm typecheck
pnpm test
pnpm build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --all-targets --locked --manifest-path src-tauri/Cargo.toml -- -D warnings
cargo check --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --release --all-targets --locked --manifest-path src-tauri/Cargo.toml -- -D warnings
```

</details>

## 路线图与反馈

当前重点是多显示器与混合 DPI、管理员窗口的焦点与快捷键、蓝牙断线恢复和不同 Windows 版本上的兼容性。OCR、滚动截图和 Windows 7 兼容构建仍在规划中。

欢迎提交 [Issue](https://github.com/myBruceKing/OpenDeskTools/issues) 或 Pull Request。反馈问题时请写明应用版本、Windows 版本、操作步骤、预期和实际结果。遇到多屏问题请附显示器布局与缩放比例。公开分享日志或截图前，请检查是否包含私人信息。

## 许可证与第三方组件

OpenDeskTools 自有代码（包括[遥控器原生组件](./native/remote-input-agent/LICENSE)）采用 [MIT + NO CLAUDE License（MITNC-1.0）](./LICENSE)。我们希望大家能自由学习、修改、分享这份代码，也欢迎把它用在商业产品中。

授权对象不包括 Anthropic、其关联方及第 2 条定义的其他被排除方。独立用户仍可自行选择开发工具。分发副本、实质性部分或衍生作品时，请保留版权和许可声明，并将第 2 条的限制传递下去。完整条件见[许可正文](./LICENSE)。这是一份[自定义许可](https://github.com/the-shop/mitnc)，因限制了授权对象，不符合 [OSI 的开源定义](https://opensource.org/osd)。

**分发完整程序前请注意**，Windows 版直接依赖 [SayAll ATVV](./vendor/sayall-atvv/)，该模块保留 [GPL-3.0-only](./vendor/sayall-atvv/LICENSE) 和[上游署名](./vendor/sayall-atvv/UPSTREAM.txt)。如果组合程序受 GPLv3 整体授权要求约束，MITNC-1.0 的排除条款与该要求存在冲突。仅凭项目自有代码的许可，无法确认可以分发包含该模块的完整程序。MinHook 等依赖的许可见[第三方许可目录](./native/remote-input-agent/licenses/)。
