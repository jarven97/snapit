<p align="center">
  <img src="assets/snapit-icon.png" width="112" alt="SnapIt">
</p>

<h1 align="center">SnapIt</h1>

<p align="center">
  English | <a href="README.md">简体中文</a>
</p>

<p align="center">
  <a href="https://github.com/jarven97/snapit/releases/latest"><img src="https://img.shields.io/github/v/release/jarven97/snapit?sort=semver" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" alt="License"></a>
</p>

SnapIt is a lightweight native screenshot tool for macOS and Windows, built in Rust with [gpui-kit](https://github.com/longbridge/gpui-kit) (Zed GPUI) — no Electron or WebView. It lives quietly in the system tray with no main window: press a global shortcut to freeze every display for region capture, annotation, scrolling capture, OCR & QR recognition, pins, or GIF / APNG / MP4 recording.

<p align="center">
  <img src="assets/screenshots/en/capture.png" width="820" alt="SnapIt selection overlay and toolbar">
</p>
<p align="center"><sub>Selection overlay and toolbar (all demo data in the previews is fictional)</sub></p>

## Features

- **Multi-monitor & smart selection**: freezes all displays and highlights windows or UI elements under the cursor (scroll wheel cycles containers); press `F` for full current display, `C` to copy pixel color (`Tab` switches HEX / RGB / HSL / OKLCH), or hold `Shift` for multi-region capture (same-display PNG composite or cross-display vertical stitch).
- **Annotations & free edit**: 9 annotation tools — rectangle, arrow, line, pen, mosaic/blur, text, numbered step, spotlight, and loupe — plus `E` to open the free-crop & zoom editor, PNG / JPEG / WebP save formats, and drag-and-drop toolbar customization in **Settings → Capture**.
- **Bidirectional scrolling capture**: manual wheel stitching up or down plus adaptive auto-scroll, automatically deduplicating sticky headers/footers and extending static sidebars; annotate mid-capture, toggle live preview, or crop in the long-image editor.
- **Region recording (GIF / APNG / MP4)**: captures only the selected region while excluding SnapIt's own windows (no audio or webcam); supports pause/resume, `Esc` discard, 22 mouse click effects, and hardware-encoded MP4 with HDR10 (HEVC Main10).
- **HDR stills & always-on-top pins**: preserves 16-bit PQ PNGs with cICP metadata on HDR displays; pin multiple zoomable, translucent captures on screen with right-click OCR and Edit & Annotate (long captures open as scrollable tiled pins).
- **OCR & QR recognition**: in-place OCR across selection, editor, and pins plus a results panel, powered by Apple Vision (macOS), Windows.Media.Ocr (Windows), or downloadable RapidOCRLite (PP-OCRv6); decodes QR codes during OCR with hover-only Copy/Link pills (confirming external `http(s)` links) and guided RapidOCRLite fallback recovery.
- **Templated watermarks**: 3-pane visual designer mixing multi-line dynamic text (`{date}` / `{time}` / `{datetime}` / `{year}`) and images; assign templates independently to screenshots, animations, and videos (all off by default).
- **History & native polish**: auto-saves outputs with full-text search across OCR text, filenames, and dates plus count-based pruning; follows system light/dark themes in English and Simplified Chinese, with a SHA-256 verified built-in updater.

## Screenshots

| | |
| :---: | :---: |
| <img src="assets/screenshots/en/annotations.png" width="400" alt="Annotations"><br><sub>Annotation tools, colors, and stroke widths</sub> | <img src="assets/screenshots/en/scrolling.png" width="400" alt="Scrolling capture"><br><sub>Bidirectional scrolling stitch and live preview</sub> |
| <img src="assets/screenshots/en/recording-demo.gif" width="400" alt="GIF recording demo"><br><sub>Region GIF recording demo</sub> | <img src="assets/screenshots/en/ocr.png" width="400" alt="OCR panel"><br><sub>OCR results panel with auto-copy</sub> |
| <img src="assets/screenshots/en/watermark-designer.png" width="400" alt="Watermark designer"><br><sub>Three-pane templated watermark designer</sub> | <img src="assets/screenshots/en/pin.png" width="400" alt="Pinned capture"><br><sub>Zoomable, translucent always-on-top pins</sub> |

<details>
<summary>More screenshots (multi-region, editor, recording bar, click effects, history & settings)</summary>

| | |
| :---: | :---: |
| <img src="assets/screenshots/en/multi-region.png" width="400" alt="Shift multi-region"><br><sub>Collect and merge regions by holding Shift</sub> | <img src="assets/screenshots/en/editor.png" width="400" alt="Image editor"><br><sub>Free-crop and annotation editor</sub> |
| <img src="assets/screenshots/en/recording.png" width="400" alt="Recording bar"><br><sub>Click-through outline and floating recording bar</sub> | <img src="assets/screenshots/en/click-effects-settings.png" width="400" alt="Click effect settings"><br><sub>22 click effects with one-shot preview</sub> |
| <img src="assets/screenshots/en/watermark-settings.png" width="400" alt="Watermark scope"><br><sub>Per-output watermark template selection</sub> | <img src="assets/screenshots/en/history.png" width="400" alt="History"><br><sub>History filter and quick actions</sub> |
| <img src="assets/screenshots/en/settings.png" width="400" alt="Settings"><br><sub>Settings window</sub> | |

</details>

## Download & Install

Grab the package for your platform from [GitHub Releases](https://github.com/jarven97/snapit/releases/latest) (each release includes `SHA256SUMS.txt`, and the built-in updater checks both stable and pre-release builds):

| Platform | File |
| --- | --- |
| macOS Apple Silicon | `SnapIt-<version>-macos-aarch64.dmg` / `.zip` |
| macOS Intel | `SnapIt-<version>-macos-x86_64.dmg` / `.zip` |
| Windows x64 | `SnapIt-<version>-windows-x86_64-setup.exe` |
| Windows ARM64 | `SnapIt-<version>-windows-aarch64-setup.exe` |

### macOS

- Requires macOS 13+ (HDR stills and HDR10 recording require macOS 15+ on Apple Silicon).
- Move the app to **Applications** before running. Release builds are ad-hoc signed: on first launch, right-click → **Open** or run `xattr -dr com.apple.quarantine "/Applications/SnapIt.app"`.
- Grant **Screen & System Audio Recording** before the first capture; **Accessibility** is also needed for element snapping and auto-scroll.

### Windows

- Run `setup.exe` to install into `Program Files\SnapIt` (preserves config and history across upgrades and uninstalls; supports silent in-app updates).
- Builds are unsigned: if SmartScreen prompts, click **More info → Run anyway**.
- Capture, recording, and element snapping work out of the box with no extra OS permissions.

## Shortcuts

### Global Shortcuts (rebindable in **Settings → Shortcuts**)

| Action | macOS | Windows |
| --- | --- | --- |
| Capture region | `⌥⇧A` | `Alt+Shift+A` |
| Scrolling screenshot | `⌥⇧S` | `Alt+Shift+S` |
| Recognize text | `⌥⇧O` | `Alt+Shift+O` |
| Record animation (GIF / APNG) | `⌥⇧G` | `Alt+Shift+G` |
| Record video (MP4) | `⌥⇧V` | `Alt+Shift+V` |

### In-Window Shortcuts

| Context | Action | Shortcut |
| --- | --- | --- |
| Capture overlay | Fullscreen / Pick color / Cycle format / Multi-region | `F` / `C` / `Tab` / Hold `Shift` + click or drag |
| Capture overlay | Copy / Save / Open editor / Undo / Cancel | `Enter` or `⌘C` (`Ctrl+C`) / `⌘S` (`Ctrl+S`) / `E` / `⌘Z` (`Ctrl+Z`) / `Esc` |
| Scrolling capture | Toggle auto-scroll / Finish & copy / Save / Edit / Discard | `Space` / `Enter` / `⌘S` (`Ctrl+S`) / `E` / `Esc` |
| Recording | Pause or resume / Stop & save / Cancel & discard | `Space` / `Enter` / `Esc` |
| Pin & Editor | Zoom / Actual size / Opacity (Pin) / Close | `⌘=` `⌘-` `⌘0` (`Ctrl+...`) / `⌥` (`Alt`) + wheel / `Esc` or `⌘W` (`Ctrl+W`) |
| App panels | Open Settings / History / Quit | `⌘,` (`Ctrl+,`) / `⌘Y` (`Ctrl+Y`) / `⌘Q` (`Ctrl+Q`) |

## Config, Data & Logs

Files live in standard per-platform directories; set `SNAPIT_HOME` to consolidate everything under one root:

| Purpose | macOS | Windows |
| --- | --- | --- |
| Settings | `~/Library/Application Support/dev.SnapIt.SnapIt/config.toml` | `%APPDATA%\SnapIt\SnapIt\config\config.toml` |
| History | `~/Library/Application Support/dev.SnapIt.SnapIt/history/` | `%APPDATA%\SnapIt\SnapIt\data\history\` |
| Watermarks | `~/Library/Application Support/dev.SnapIt.SnapIt/watermarks/` | `%APPDATA%\SnapIt\SnapIt\data\watermarks\` |
| Logs | `~/Library/Application Support/dev.SnapIt.SnapIt/logs/snapit.log` | `%APPDATA%\SnapIt\SnapIt\data\logs\snapit.log` |

> RapidOCRLite models can be downloaded in one click under **Settings → OCR** and default to `~/.snapit/models/rapidocr` (override with `SNAPIT_RAPIDOCR_MODELS`).

## Building from Source

### Prerequisites

- **Clone repository**: `git clone https://github.com/jarven97/snapit.git`.
- **Rust toolchain**: install [rustup](https://rustup.rs/); `rust-toolchain.toml` pins Rust `1.99.1`.
- **Platform SDKs**: Xcode Command Line Tools on macOS; Visual Studio C++ Build Tools + Windows SDK on Windows (plus [NSIS](https://nsis.sourceforge.io/) for `.exe` installers).

### Common Commands & Workspace Layout

```bash
cargo check --workspace --all-targets                   # Type-check all crates
cargo test --workspace                                  # Run unit tests
cargo clippy --workspace --all-targets -- -D warnings   # Lint with zero warnings
cargo run -p snapit                                     # Start tray app (--capture / --settings / --history)
./scripts/bundle-macos.sh                               # Build local target/macos/SnapIt.app
./scripts/bundle.sh macos                               # Build release bundle (macos / windows / all)
```

```
crates/
├── capture   # Multi-monitor capture, window/element enumeration, crop & PNG/JPEG/WebP/HDR encoding
├── recorder  # Live region capture, GIF / APNG / H.264 / HEVC Main10 encoding & click effects
├── scroll    # Bidirectional stitcher, sticky bar detection, wheel injection & tiled preview
├── ocr       # Apple Vision / Windows.Media.Ocr / RapidOCRLite + pure-Rust QR decoder
├── store     # TOML config, toolbar layout, watermark templates & history index
└── app       # gpui-kit shell, selection overlay, annotations, editor, pins, tray & updater
```

## Credits & License

Built with [gpui](https://www.gpui.rs/) and [gpui-kit](https://github.com/longbridge/gpui-kit), [xcap](https://github.com/nashaofu/xcap), [RapidOCRLite](vendor/rapidocrlite/LICENSE), `rqrr`, `tiny-skia`, `fontdue`, `global-hotkey`, `tray-icon`, `auto-launch`, and [Lucide](https://lucide.dev/) icons.

Licensed under the [Apache-2.0](LICENSE) License.
