<p align="center">
  <img src="assets/snapit-icon.png" width="112" alt="SnapIt">
</p>

<h1 align="center">SnapIt</h1>

<p align="center">
  简体中文 | <a href="README.en.md">English</a>
</p>

<p align="center">
  <a href="https://github.com/jarven97/snapit/releases/latest"><img src="https://img.shields.io/github/v/release/jarven97/snapit?sort=semver" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" alt="License"></a>
</p>

SnapIt 是一款面向 macOS 和 Windows 的轻量原生截图工具，基于 Rust 与 [gpui-kit](https://github.com/longbridge/gpui-kit)（Zed GPUI）构建，无 Electron 或 WebView。常驻系统托盘，无主窗口干扰，按下全局快捷键即可冻结全部显示器，完成截图、标注、滚动长图、文字与二维码识别、贴图以及 GIF / APNG / MP4 录制。

<p align="center">
  <img src="assets/screenshots/zh-CN/capture.png" width="820" alt="SnapIt 选区浮层与工具栏">
</p>
<p align="center"><sub>选区浮层与工具栏（预览中的演示数据均为虚构）</sub></p>

## 核心功能

- **多显示器与智能选区**：瞬间冻结全屏并高亮光标下的窗口与界面控件（滚轮切换层级）；支持 `F` 选中当前显示器全屏、`C` 取色（`Tab` 在 HEX / RGB / HSL / OKLCH 间切换），以及按住 `Shift` 收集多选区（同屏合成为透明底 PNG，跨屏纵向拼接）。
- **标注与自由编辑**：提供矩形、箭头、直线、画笔、马赛克 / 模糊、文字、序号、聚光灯与放大镜共 9 种标注工具；支持 `E` 打开自由裁剪与缩放编辑窗，保存支持 PNG / JPEG / WebP，并在 **设置 → 截图** 中拖拽自定义工具栏布局。
- **双向滚动长图**：支持手动滚轮向上 / 向下拼接及自适应自动滚动，自动剔除吸顶 / 吸底栏并平滑延展固定侧边栏；可在滚动途中直接使用标注、开关实时预览或进入长图编辑器裁剪缩放。
- **选区录制（GIF / APNG / MP4）**：只录选区并自动排除 SnapIt 自身窗口（无摄像头与麦克风）；支持暂停 / 继续与 `Esc` 取消丢弃，内置 22 种鼠标点击特效，MP4 使用硬件编码并支持 HDR10（HEVC Main10）。
- **HDR 原色与置顶贴图**：HDR 显示器下支持保存与复制带 cICP 标签的 16-bit PQ PNG；支持多张始终置顶、可缩放与调节透明度的贴图（右键支持就地文字识别与打开编辑标注），长截图自动以可滚动贴图打开。
- **文字识别与二维码**：支持选区、编辑窗与贴图内就地识别和独立结果面板（macOS 使用 Apple Vision，Windows 使用 Windows.Media.Ocr，另支持应用内一键下载的 RapidOCRLite PP-OCRv6）；识别期间自动解码二维码，悬停时就地浮出复制与链接按钮（打开 `http(s)` 链接前二次确认），失败时引导切换或下载 RapidOCRLite。
- **模板化水印**：内置独立三栏可视化设计器，支持多行动态文字（`{date}` / `{time}` / `{datetime}` / `{year}`）与多图混排；截图、动图、视频可各自独立选择模板（默认全部关闭）。
- **历史记录与原生体验**：自动归档截取与录制产物，支持全文搜索 OCR 文字 / 文件名 / 日期并按上限清理；支持浅色 / 深色主题、简体中文与 English，以及带 SHA-256 校验的内置更新器。

## 界面预览

| | |
| :---: | :---: |
| <img src="assets/screenshots/zh-CN/annotations.png" width="400" alt="标注工具"><br><sub>标注工具与颜色 / 线宽样式</sub> | <img src="assets/screenshots/zh-CN/scrolling.png" width="400" alt="滚动截图"><br><sub>双向滚动拼接与实时预览</sub> |
| <img src="assets/screenshots/zh-CN/recording-demo.gif" width="400" alt="GIF 录制演示"><br><sub>选区录制 GIF 效果演示</sub> | <img src="assets/screenshots/zh-CN/ocr.png" width="400" alt="文字识别"><br><sub>文字识别结果面板与自动复制</sub> |
| <img src="assets/screenshots/zh-CN/watermark-designer.png" width="400" alt="水印设计器"><br><sub>三栏模板化水印设计器</sub> | <img src="assets/screenshots/zh-CN/pin.png" width="400" alt="置顶贴图"><br><sub>可缩放、调透明度的置顶贴图</sub> |

<details>
<summary>更多界面截图（多选区、编辑器、录制设置、历史记录与设置面板）</summary>

| | |
| :---: | :---: |
| <img src="assets/screenshots/zh-CN/multi-region.png" width="400" alt="Shift 多选区"><br><sub>按住 Shift 收集与合并多选区</sub> | <img src="assets/screenshots/zh-CN/editor.png" width="400" alt="编辑窗"><br><sub>自由裁剪与标注编辑窗</sub> |
| <img src="assets/screenshots/zh-CN/recording.png" width="400" alt="录制控制条"><br><sub>穿透边框与悬浮录制控制条</sub> | <img src="assets/screenshots/zh-CN/click-effects-settings.png" width="400" alt="点击特效设置"><br><sub>22 种点击特效与单次预览</sub> |
| <img src="assets/screenshots/zh-CN/watermark-settings.png" width="400" alt="水印应用范围"><br><sub>按输出类型独立配置水印模板</sub> | <img src="assets/screenshots/zh-CN/history.png" width="400" alt="历史记录"><br><sub>历史记录筛选与快捷操作</sub> |
| <img src="assets/screenshots/zh-CN/settings.png" width="400" alt="设置面板"><br><sub>偏好设置面板</sub> | |

</details>

## 下载与安装

从 [GitHub Releases](https://github.com/jarven97/snapit/releases/latest) 下载对应安装包（随版本附带 `SHA256SUMS.txt`；内置更新器会自动检查正式版与预发布版本）：

| 平台 | 文件 |
| --- | --- |
| macOS Apple Silicon | `SnapIt-<版本>-macos-aarch64.dmg` / `.zip` |
| macOS Intel | `SnapIt-<版本>-macos-x86_64.dmg` / `.zip` |
| Windows x64 | `SnapIt-<版本>-windows-x86_64-setup.exe` |
| Windows ARM64 | `SnapIt-<版本>-windows-aarch64-setup.exe` |

### macOS

- 需要 macOS 13+（HDR 截图与 HDR 录制需 macOS 15+ 且为 Apple Silicon）。
- 安装后请先拖入 **应用程序** 再打开；发行版默认采用 ad-hoc 签名，首次打开请右键「打开」或执行 `xattr -dr com.apple.quarantine "/Applications/SnapIt.app"`。
- 首次截图需授权 **屏幕与系统音频录制**；元素框选与自动滚动还需开启 **辅助功能** 权限。

### Windows

- 运行 `setup.exe` 安装到 `Program Files\SnapIt`（升级与卸载均保留配置和历史记录；支持应用内静默更新）。
- 安装包未做代码签名，若 SmartScreen 拦截，点击 **更多信息 → 仍要运行** 即可。
- 截图、录制与元素框选均开箱即用，无需额外系统权限。

## 快捷键

### 全局快捷键（可在 **设置 → 快捷键** 修改）

| 操作 | macOS | Windows |
| --- | --- | --- |
| 区域截图 | `⌥⇧A` | `Alt+Shift+A` |
| 滚动截图 | `⌥⇧S` | `Alt+Shift+S` |
| 识别文字 | `⌥⇧O` | `Alt+Shift+O` |
| 录制动图（GIF / APNG） | `⌥⇧G` | `Alt+Shift+G` |
| 录制视频（MP4） | `⌥⇧V` | `Alt+Shift+V` |

### 浮层与窗口内快捷键

| 场景 | 操作 | 快捷键 |
| --- | --- | --- |
| 截图浮层 | 全屏选区 / 取色 / 切换取色格式 / 多选区 | `F` / `C` / `Tab` / 按住 `Shift` 单击或拖动 |
| 截图浮层 | 复制 / 保存 / 打开编辑窗 / 撤销 / 取消 | `Enter` 或 `⌘C`（`Ctrl+C`）/ `⌘S`（`Ctrl+S`）/ `E` / `⌘Z`（`Ctrl+Z`）/ `Esc` |
| 滚动截图 | 开关自动滚动 / 完成并复制 / 保存 / 编辑 / 丢弃 | `Space` / `Enter` / `⌘S`（`Ctrl+S`）/ `E` / `Esc` |
| 选区录制 | 暂停或继续 / 停止并保存 / 取消并丢弃 | `Space` / `Enter` / `Esc` |
| 贴图与编辑窗 | 缩放 / 原始大小 / 调整透明度（贴图）/ 关闭 | `⌘=` `⌘-` `⌘0`（`Ctrl+...`）/ `⌥`（`Alt`）+ 滚轮 / `Esc` 或 `⌘W`（`Ctrl+W`） |
| 应用面板 | 打开设置 / 历史记录 / 退出 | `⌘,`（`Ctrl+,`）/ `⌘Y`（`Ctrl+Y`）/ `⌘Q`（`Ctrl+Q`） |

## 配置、数据与日志

默认按平台存放于应用目录；设置环境变量 `SNAPIT_HOME` 可统一重定向到指定根目录：

| 用途 | macOS | Windows |
| --- | --- | --- |
| 配置文件 | `~/Library/Application Support/dev.SnapIt.SnapIt/config.toml` | `%APPDATA%\SnapIt\SnapIt\config\config.toml` |
| 历史归档 | `~/Library/Application Support/dev.SnapIt.SnapIt/history/` | `%APPDATA%\SnapIt\SnapIt\data\history\` |
| 水印图片 | `~/Library/Application Support/dev.SnapIt.SnapIt/watermarks/` | `%APPDATA%\SnapIt\SnapIt\data\watermarks\` |
| 诊断日志 | `~/Library/Application Support/dev.SnapIt.SnapIt/logs/snapit.log` | `%APPDATA%\SnapIt\SnapIt\data\logs\snapit.log` |

> RapidOCRLite 模型可在 **设置 → 文字识别** 中一键下载，默认存放于 `~/.snapit/models/rapidocr`（支持通过 `SNAPIT_RAPIDOCR_MODELS` 覆盖）。

## 从源码构建

### 环境准备

- **克隆仓库**：`git clone https://github.com/jarven97/snapit.git`。
- **Rust 工具链**：安装 [rustup](https://rustup.rs/)，构建时会自动读取 `rust-toolchain.toml`（固定为 `1.99.1`）。
- **平台依赖**：macOS 需 Xcode Command Line Tools；Windows 需 Visual Studio C++ 构建工具与 Windows SDK（打安装包另需 [NSIS](https://nsis.sourceforge.io/)）。

### 常用命令与工作区结构

```bash
cargo check --workspace --all-targets                   # 类型检查
cargo test --workspace                                  # 运行全部单元测试
cargo clippy --workspace --all-targets -- -D warnings   # 静态检查（零警告）
cargo run -p snapit                                     # 启动托盘（支持 --capture / --settings / --history）
./scripts/bundle-macos.sh                               # 生成本地 target/macos/SnapIt.app
./scripts/bundle.sh macos                               # 打包发布产物（支持 macos / windows / all）
```

```
crates/
├── capture   # 多显示器截屏、窗口/元素枚举、裁剪与 PNG/JPEG/WebP/HDR 编码
├── recorder  # 区域实时采集、GIF / APNG / H.264 / HEVC Main10 编码与点击特效
├── scroll    # 双向滚动拼接、固定栏识别、自动滚轮注入与分块预览
├── ocr       # Apple Vision / Windows.Media.Ocr / RapidOCRLite 与纯 Rust 二维码解码
├── store     # TOML 配置、工具栏布局、水印模板与历史索引管理
└── app       # gpui-kit 桌面壳、选区浮层、标注、编辑器、贴图、托盘与更新器
```

## 致谢与许可

界面基于 [gpui](https://www.gpui.rs/) 与 [gpui-kit](https://github.com/longbridge/gpui-kit)，截屏与区域录制基于 [xcap](https://github.com/nashaofu/xcap)，跨平台离线 OCR 与二维码识别分别使用 [RapidOCRLite](vendor/rapidocrlite/LICENSE) 与 `rqrr`，标注渲染、全局快捷键与托盘使用 `tiny-skia`、`fontdue`、`global-hotkey`、`tray-icon`、`auto-launch` 与 [Lucide](https://lucide.dev/) 图标。

本项目采用 [Apache-2.0](LICENSE) 许可证发布。
