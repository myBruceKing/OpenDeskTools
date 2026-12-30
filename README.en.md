<p align="right">
  <a href="./README.md">简体中文</a> · <strong>English</strong>
</p>

<p align="center">
  <img src="./src-tauri/icons/128x128.png" width="76" height="76" alt="">
</p>

# OpenDeskTools

OpenDeskTools is a desktop toolbox for Windows 10 and 11. Pin a screenshot or a snippet of text above your work for reference, bring up clipboard history without leaving a text field, or launch a favorite app from a menu near the pointer.

**[Download for Windows x64 (OpenDeskTools.exe)](https://github.com/myBruceKing/OpenDeskTools/releases/latest/download/OpenDeskTools.exe)** · [Latest release notes](https://github.com/myBruceKing/OpenDeskTools/releases/latest) · [Report an issue](https://github.com/myBruceKing/OpenDeskTools/issues)

The project is in daily use and still in early development. Clipboard history, screen capture, pinning, QR conversion and quick launch are implemented, with compatibility and hands-on testing ongoing. Remote control and voice input are optional experimental features.

## Getting started

1. Save `OpenDeskTools.exe` in a permanent folder and double-click it. Releases currently provide a standalone executable. There is no installer yet. The interface requires the Microsoft Edge WebView2 Runtime.
2. Press `F1`, select a region and click the pin button on the toolbar to keep it on top. Drag to move it, use the mouse wheel to zoom and press `Esc` to close the pin.
3. Pin your favorite apps in Quick Launch. Hold `Ctrl+Shift+Space` to open the launcher. Choose a circular, horizontal or vertical layout and decide whether the menu stays open when you release the keys.

**Upgrading?** Exit the app from the system tray, back up the active data directory and keep a copy of the old executable. Replace the executable and start the app again. If the app starts at sign-in, keep its original filename and location.

## Default shortcuts

| Keys | Action | How it works |
| --- | --- | --- |
| `F1` | Capture a region | Annotate with rectangles, arrows, a brush, text or mosaic. Undo, redo, copy, save, pin or scan a QR code in the selection. |
| `F3` | Pin to screen | Pin the latest usable image or text from the app's history, skipping file entries. Keep multiple pins on top. Right-click to change opacity, copy or save. |
| `F4` | Convert a QR code | Use the latest entry in the app's history. Turn text into a QR code or read the text encoded in a QR image. The app saves the result to history and attempts to update the system clipboard. |
| `Ctrl+Shift+Space` | Open the launcher | Show pinned apps near the pointer. Scan for apps, add them manually, reorder them or hide them in Quick Launch. |
| `Win+V` | Open clipboard history | Open the panel from a text field, browse with the arrow keys and press Enter or double-click to paste. Browsing and copying still work without a valid paste target. |

**Does Win+V still open the Windows clipboard?** Windows reserves this shortcut. OpenDeskTools leaves the system binding alone by default. In hotkey settings, edit the clipboard panel binding, enable the system hotkey override and save, or choose an unused shortcut. You can also rebind the other actions and check for conflicts here.

The main window lets you search, filter, favorite and delete history entries, edit text, set retention and size limits, and exclude processes. Choose light or dark mode, a custom accent and a local PNG, JPEG or WebP background. General settings cover tray behavior, startup at sign-in, data directory migration and local diagnostics.

## Recent releases

| Version | Highlights |
| --- | --- |
| [v0.1.5](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.5) | Bind a remote button to turn off the display. Question marks reveal setup details on demand. Project-owned code now uses MITNC-1.0. Third-party licenses are unchanged. |
| [v0.1.4](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.4) | The Win+V panel reuses unchanged row contents as you move the selection. Quick Launch caches up to 48 icons in memory. Clipboard history still stores its source icons separately. |
| [v0.1.3](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.3) | Pins render directly into Windows bitmaps. Redrawing a 3840 × 2160 pin at its original size avoids a temporary pixel buffer of about 31.6 MiB. |
| [v0.1.2](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.2) | The main clipboard page skips redundant rendering. PNG previews are validated row by row, common Windows bitmaps decode faster, and copying or saving a pin shares its original pixels. |
| [v0.1.1](https://github.com/myBruceKing/OpenDeskTools/releases/tag/v0.1.1) | Remote voice gained local real-time noise reduction, speech enhancement and peak limiting. Screen capture, QR conversion and long-text processing do less redundant work. |

## Remote control and voice input (experimental)

Hold-to-talk and transcription on release have been tested with a Xiaomi RC001-MS Bluetooth remote and WeType, including when the toolbox is in the background or minimized to the tray. Other devices, drivers and input methods still need testing. You can use capture, pinning and clipboard history without configuring a remote.

### Set up voice input

1. Pair a compatible Bluetooth Low Energy remote in Windows, then select and connect it in OpenDeskTools.
2. Set up a pair of virtual audio endpoints. For example, send audio to `CABLE Input` in OpenDeskTools and select `CABLE Output` as the microphone in WeType. OpenDeskTools does not install audio drivers or change the system default devices.
3. Switch to WeType in the target text field and set its hold-to-talk shortcut to `Ctrl+Win`. Hold the remote's voice button while speaking and release it to finish. The RC001 stops sending audio on release.

OpenDeskTools decodes ATVV audio locally, filters low-frequency noise, reduces noise across frequency bands, enhances speech and limits peaks. No noise reduction model download is required. **The input method transcribes the audio** and determines how it processes data and uses the network. Receiving audio or detecting an input method response does not guarantee that the correct text appeared in the target field.

<details>
<summary>Button mappings, permissions, reconnection and audio samples</summary>

- **Basic button handling** works independently of the voice connection. Windows may still perform the original action. The basic channel did not detect Back or Volume Up/Down on the tested RC001-MS, and the first voice attempt may be filtered out. The Power button can still trigger a system action.
- **Full button support** is off by default. It requires administrator privileges to load a native DLL embedded in the Windows x64 build into the selected device host. The component may stay loaded until the host exits. Buttons retain their native behavior by default and can be remapped or disabled individually.
- **Mappings** include Backspace, volume, mute, Enter, arrow keys, Show Desktop and window switching. With full button support active, navigate the window switcher with the arrow keys, confirm to switch or press Back to cancel. After triggering the move-to-monitor action, press Left or Right within 10 seconds to move the current window once.
- **Turn off display (熄屏)** is an optional remote binding. Releasing the button asks Windows to turn off the display while the computer keeps running. The display timeout stays unchanged. Choose a key other than Power in basic mode, since Power may still put the computer to sleep.
- **Hold to shut down** defaults to 3 seconds and can be set to 2–10 seconds. Releasing early or disconnecting cancels the action. This binding is unavailable for the Power button.
- **Reconnection** runs independently for voice and full button support. Transient failures trigger retries at 2, 5 and then 10 second intervals. Disconnecting manually or disabling the feature stops retries.
- **Audio sampling** is off by default. Arm the next recording to retain up to 60 seconds of the same processed 16 kHz mono audio sent to the virtual device. Sampling works even if the input method fails to start. A WAV file is written only when you confirm the save dialog.

</details>

## Local data and diagnostics

The default directory is `%APPDATA%\com.opendesktools.app\`. After migration or when using `--data-dir`, use the active directory instead. Settings and history live in `opendesktools.sqlite3`. The `files/` directory holds history images and source icons. Back up the whole directory and treat it as sensitive because it can contain material you copied.

When local diagnostics are enabled, logs are stored in `diagnostics/` under the active data directory.

| File | Contents |
| --- | --- |
| `clipboard-runtime.log` | Stages, outcomes, retries, timing and available process IDs for clipboard reads and writes, target restoration and keystroke injection. This log excludes clipboard content, file paths and window titles. |
| `clipboard-runtime.previous.log` | The previous log. Rotation occurs at about 1 MiB and keeps one previous file. |
| `startup-latest.log` | Process ID, startup stage and health status for the latest launch. |
| `crash-*.log` | Rust panic reports. These do not cover every native Windows crash. |

## Build and development

For the same setup as [Windows CI](./.github/workflows/ci.yml), use Node.js 22 and pnpm 11.1.3. The repository's [Node version check](./scripts/check-node.mjs) has a minimum of 20.0.0. You also need stable Rust with the MSVC toolchain, Visual Studio C++ build tools and WebView2.

```powershell
corepack enable
corepack prepare pnpm@11.1.3 --activate
pnpm install --frozen-lockfile
pnpm tauri dev
```

Use `pnpm tauri build --debug` for development testing and `pnpm tauri build` for a release build. Executables go to `src-tauri/target/debug/` and `src-tauri/target/release/`, respectively. Installer bundling is disabled in the [Tauri configuration](./src-tauri/tauri.conf.json). Windows x64 builds compile and embed the [native remote component](./native/remote-input-agent/).

<details>
<summary>Code map and quality checks</summary>

- The [React and TypeScript app](./src/app/) calls Rust through Tauri commands. [Settings pages](./src/pages/) and [floating windows](./src/surfaces/) share [UI components](./src/components/). Vite builds the frontend.
- The [desktop entry point](./src-tauri/src/lib.rs) registers commands. [Startup](./src-tauri/src/startup.rs) and [window events](./src-tauri/src/window_events.rs) have separate modules.
- [Commands](./src-tauri/src/commands/) and global hotkeys invoke [shared actions](./src-tauri/src/actions/). For example, the screenshot button and F1 use the [same capture flow](./src-tauri/src/actions/capture.rs).
- [Infrastructure services](./src-tauri/src/infrastructure/) handle Windows APIs, SQLite, the clipboard, images and devices.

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

## Roadmap and feedback

Current priorities include mixed-DPI and multi-monitor setups, focus and shortcuts in elevated windows, Bluetooth reconnection and compatibility across Windows versions. OCR, scrolling screenshots and a Windows 7 compatibility build are planned.

[Issues](https://github.com/myBruceKing/OpenDeskTools/issues) and pull requests are welcome. Include the app and Windows versions, reproduction steps, expected behavior and actual results. For multi-monitor issues, include the display layout and scaling factors. Check logs and screenshots for private information before sharing them publicly.

## License and third-party components

OpenDeskTools' own code, including the [native remote component](./native/remote-input-agent/LICENSE), uses the [MIT + NO CLAUDE License (MITNC-1.0)](./LICENSE). We welcome people learning from, modifying and sharing this code, including in commercial products.

The license excludes Anthropic, its affiliates and the other parties defined in Section 2. Independent users may still choose their own development tools. When distributing copies, substantial portions or derivative works, retain the copyright and permission notices and pass on the Section 2 exclusion. See the [full terms](./LICENSE). This [custom license](https://github.com/the-shop/mitnc) restricts who can receive permission, so it does not meet the [OSI Open Source Definition](https://opensource.org/osd).

**Before distributing the complete application**, note that the Windows build depends directly on [SayAll ATVV](./vendor/sayall-atvv/), which retains its [GPL-3.0-only license](./vendor/sayall-atvv/LICENSE) and [upstream attribution](./vendor/sayall-atvv/UPSTREAM.txt). If GPLv3 requires licensing the combined work as a whole under GPLv3, the MITNC-1.0 exclusion conflicts with that requirement. The license for our own code alone does not establish permission to distribute the combined application. See the [third-party notices](./native/remote-input-agent/licenses/) for MinHook and related components.
