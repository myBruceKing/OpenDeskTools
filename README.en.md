<p align="right">
  <a href="./README.md">简体中文</a> · <strong>English</strong>
</p>

# OpenDeskTools

A local-first desktop productivity toolbox for Windows. It brings frequent actions into the current workflow through a consistent set of global hotkeys, clipboard history, and a quick-launch surface.

> OpenDeskTools is already used for daily local tasks, remains in early development, and does not provide an official installer yet. Its modules are connected to real runtime flows, with ongoing reliability, compatibility, and real-device interaction validation. “Implemented” does not mean every system and scenario has been verified.

## What we are building

Clipboard history, application launching, region capture, image pinning, and QR conversion are often spread across several Windows utilities. OpenDeskTools aims to combine them into one lightweight, composable, keyboard-first toolbox:

- **Available on demand**: open a temporary surface with a global hotkey without leaving the active window or losing the current input context.
- **Local-first**: clipboard history, preferences, and icon caches stay on the device; core workflows do not depend on a cloud service.
- **One consistent experience**: the main window manages features while independent surfaces handle quick actions, both backed by the same data and domain rules.
- **Native Windows capabilities**: Rust, Tauri, and Windows APIs handle hotkeys, clipboard access, windows, the tray, screen capture, and pinning.
- **Built to remain maintainable**: shared services, components, and design tokens keep behavior and styling from diverging between entry points.

## Current status

| Area | Status | Available today |
| --- | --- | --- |
| Clipboard | Implemented, validation ongoing | Text, image, and file history; search and filters; favorites, deletion, editing, source icons; quick surface; copy and paste-to-target flows |
| Quick launch | Implemented, refinement ongoing | Application discovery and manual add; pinning, ordering, visibility, and removal; wheel/horizontal/vertical surfaces; real application icons |
| Global hotkeys | Implemented, compatibility testing ongoing | Visual rebinding, native key capture, conflict states, Windows shortcut handling, and runtime routing |
| QR conversion | Implemented, under continuous validation | Use the F4 global shortcut to generate a QR image from the latest internal text or decode one from an image; the result is saved to internal history, system clipboard sync is attempted, and a non-activating top-right toast reports the outcome |
| Theme and general settings | Implemented, validation ongoing | Light/dark themes, preset and color-picker custom accents, motion/transparency preferences; main-window local PNG/JPEG/WebP image skins with fit, dim, blur, and panel-opacity controls; tray behavior, autostart, data-directory migration, and local diagnostics preference |
| F1 region capture | Implemented, validation ongoing | In-house multi-monitor capture, smart candidates, selection movement and resizing; rectangle, arrow, pen, text, mosaic, undo/redo; copy, save, pin, and QR decoding from the selection |
| F3 image and text pinning | Implemented, validation ongoing | Read the latest available image or text from internal history; borderless always-on-top windows, multiple instances, dragging, proportional resizing, opacity controls, copy, and save |
| Remote and voice | Local experiment, partial real-device acceptance | Connect a paired Xiaomi BLE remote, map tool/backspace/volume/desktop actions and configurable hold-to-shut-down, decode ATVV audio, and output to a virtual audio device; WeType voice input shares the existing tray and lifecycle |

Native capture and pinning continue to require validation across multiple monitors, mixed DPI, Windows versions, and focus/privilege boundaries. OCR, scrolling capture, and a Windows 7 compatibility build remain planned work.

Remote voice requires a working virtual playback/recording route, WeType active in the target window, and its matching recording endpoint selected. The app does not install drivers or change default audio devices automatically. Basic-channel mappings add tool actions. While full-button takeover is active, native behavior is the default, mapped keys execute toolbox actions and explicitly disabled keys do not trigger their original Windows actions. Device connection, received audio, and text appearing in the target editor are validated separately.

Remote voice uses a fixed Ctrl+Win hold-to-talk shortcut: hold the remote's voice key to speak and release it to finish. Configure WeType's hold-to-talk shortcut accordingly. The RC001 firmware stops sending audio on release. The hands-free tap feature has been withdrawn, including its options and runtime branches. The obsolete voice-mode field is removed only after validating the remaining settings; existing button bindings and audio parameters are preserved.

The basic channels receive standard Windows keys and additional RC001 vendor keys. On the tested RC001-MS, back and volume up/down remain undetected through those channels, while the other physical buttons arrive. Optional full-button support is off by default: it loads the embedded Rust native DLL into the selected device host with administrator privileges to take over all known remote-button reports, including voice, then Rust handles mappings and actions. Handshake and stop behavior have been verified in the actual host. On this RC001-MS setup, the user has verified reception of all 11 ordinary physical keys and the voice key, voice transcription, and held backspace/volume actions. The prior all-key takeover version also passed testing on this setup: explicitly disabled directional keys have no original effect, disabling takeover restores that effect, and bindings, hold repeat, microphone hold, and transcription work. In selective mode, Native preserves the original Windows report, while Disable blocks it; in basic mode, power can still trigger its native Windows behavior. The component may remain loaded after reception stops, until the host exits. Detected buttons can be assigned backspace, volume, mute, or show-desktop actions. Backspace can be assigned to the back button; short-press deletion has passed user testing on this setup. Backspace and volume up/down repeat while held and stop on release; this behavior has passed user testing on this setup. Matching native Windows keys in the basic channel use system repeat; takeover mode uses Rust repeat without duplicate injection. Mute remains an available action; a physical mute key absent from the verified remote is not listed. Button listening runs independently when voice is disabled or its connection fails. The UI separates action errors from each voice session's input-method response: an unconfirmed response is not a confirmed failure, and an observed response does not prove transcription. The user has verified that RC001-MS with the current Windows and WeType setup keeps the microphone active while held and produces text after release with the toolbox in the foreground, in the background, and hidden to the tray. Other systems and input tools require separate acceptance.

Button actions also include "Switch window (Alt+Tab)", which users can assign to a detected button such as TV. A click leaves the system window picker open. With full takeover active, remote arrow keys select, OK switches, and Back cancels; mouse selection also works. Closing the picker restores the saved bindings. Each hold opens once. Local device testing confirmed persistence, directional selection, confirm/cancel and restored bindings after closing. Mouse interaction and other system environments remain under ongoing acceptance.

Monitor movement provides a separate "Move window (then Left/Right)" action. Enable full-button support and assign it to a key such as Home. Select a target window, tap the assigned key, then tap Left or Right within 10 seconds to move once and exit. Tap the assigned key again or use a captured Back key to cancel. Timeout, disconnection, or disabling support releases the modifiers. The arrows resume their usual bindings afterward, and existing move-window bindings remain valid. The user confirmed monitor movement on this setup after restarting full-button support. Automatic takeover recovery after replacing the executable and other system environments remain under ongoing acceptance.

Enter and the four arrow keys are also explicit actions. With full takeover active, Enter fires once per hold and arrows repeat while held; matching native keys in the basic channel are not injected twice. Select the corresponding action to retain everyday navigation; "Disable this key" explicitly stops it, while "Native (default)" passes its original report to Windows. Enter/arrows and their restoration after window switching have passed local device testing; the native-default policy has passed local Home/Menu and disable/restore testing, with existing button and voice regressions also passed. Power behavior and other system environments remain under ongoing acceptance.

Voice GATT and full-button support recover independently. Temporary Bluetooth unreachability, timeouts, closed device objects, report-connection resets such as 10054, closed connections, and a host that is not yet ready trigger retries after 2, 5, then 10 seconds, capped at 10 seconds. Voice setup rebuilds its connection probe each time and uses a Windows GATT session to request connection when the device becomes available. Report setup rechecks the host, authentication, and lease without reusing stale takeover state. Disabling the module or explicitly disconnecting cancels retries; permission, isolation, and protocol errors remain visible. Automated regressions cover reconnection, cancellation, current settings, and old-state cleanup. Actual Bluetooth disconnects and waking a device after boot remain under ongoing acceptance.

In full takeover mode, the user has verified the first voice hold and transcription after interacting with the toolbox and returning to an editor on this setup. The basic channel retains the known issue where the first voice attempt may be rejected by the filtering check; it remains a separate acceptance item.

Remote voice audio is processed locally in Rust without a model. After decoding and smoothing, the app filters low-frequency rumble, attenuates background noise by frequency band and emphasizes speech. It then applies the configured gain, compression and peak limiting. Listening quality and WeType transcription accuracy still need testing on the device.

Audio sampling is off by default. Arm the next session, hold the voice key to speak and release it to finish. The app keeps up to 60 seconds of the same processed 16 kHz mono PCM used for virtual audio output. Capture remains available if the input method fails to start. Only an explicit WAV save through the native dialog writes a file. You can retry a cancelled or failed save.

Hold-to-shut-down defaults to 3 seconds and accepts 2–10 seconds. Releasing early, disconnecting, disabling the module, or changing the relevant mapping/duration cancels the hold. Hold-to-shut-down is not offered for the power key; bind it to another key. In basic mode, power may still trigger its native Windows behavior. System actions and final voice input require real-device acceptance.

## Product structure

OpenDeskTools has two complementary interaction layers:

1. **Main window**: manages hotkeys, quick launch, clipboard, capture and pinning, QR conversion, remote and voice, themes, and general preferences.
2. **Quick surfaces**: open clipboard history or the tool menu near the current pointer/input context, then dismiss with a short transition without pulling the user away from the active task.

React pages call Tauri commands through clients/controllers. `ApplicationRuntime` organizes shared services/managers, which access SQLite, the filesystem, and Windows APIs. Global hotkeys, tray actions, and page buttons reuse the same business implementation; capture, pinning, and QR conversion share clipboard and image capabilities.

## Technology

- Rust + Tauri 2
- React + TypeScript + Vite
- Windows API / Win32
- Local SQLite persistence
- Vitest + Rust tests + GitHub Actions

Windows 10 and 11 are the primary development and validation environments today. A dedicated Windows 7 compatibility build is a future validation goal and is not supported by the current version.

## Local development

### Prerequisites

- Windows 10 or Windows 11
- Node.js 20 or newer
- pnpm 11.1.3 (the version used in CI)
- Rust stable with the MSVC toolchain
- The WebView2 and C++ build environment required by Tauri 2 on Windows

### Start the development app

```powershell
corepack enable
corepack prepare pnpm@11.1.3 --activate
pnpm install --frozen-lockfile
pnpm tauri dev
```

### Build the debug executable

Debug builds are the default artifact for development validation:

```powershell
pnpm tauri build --debug
```

The output is written to `src-tauri/target/debug/`. Tauri bundling is currently disabled, so this command produces the executable but not an official installer.

Windows x64 builds automatically compile `native/remote-input-agent` and embed the native DLL in the application, with runtime verification against the embedded SHA-256. Frida downloads and JavaScript agents are no longer used. The user enables full-button support in button settings; the native component pins MinHook and retains its original licenses under the crate's `licenses/` directory.

## Quality checks

Run these checks before submitting a change:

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

CI runs equivalent checks on a Windows runner. UI changes also require real-window, real-interaction, and multi-size screenshot validation from the same debug build.

## Local logs

When local diagnostics are enabled, logs are stored in `diagnostics/` under the active application data directory. The default Windows path is `%APPDATA%\com.opendesktools.app\diagnostics\`. After data-directory migration or when using `--data-dir`, use the selected data directory instead.

- `clipboard-runtime.log`: runtime diagnostics for clipboard reads, writes, target restoration, and key injection.
- `clipboard-runtime.previous.log`: the previous rotated file; rotation occurs at approximately 1 MiB, retaining one previous file.
- `startup-latest.log`: the latest startup process ID, stage, and health status.
- `crash-*.log`: Rust panic reports, created only when a panic occurs; these do not cover every native Windows crash.

Clipboard runtime diagnostics record only timestamps, stages, results, retry counts, durations, and available process IDs. They do not record clipboard content, file paths, or window titles. A recovered read, startup ready status, or injected keys each confirms only its own stage; whether the target application actually pasted requires separate verification.

## Repository layout

```text
src/app/                     Frontend entry points, Tauri clients, models, and controllers
src/pages/, src/surfaces/    Settings pages and standalone window views
src/components/              Components and interactions shared across windows
src-tauri/src/lib.rs         Desktop entry point wiring startup, window events, and IPC
src-tauri/src/commands/      IPC entry points for React callers
src-tauri/src/actions/       Shared screenshot, pinning, and QR operations
src-tauri/src/infrastructure/  Domain services, SQLite storage, and Windows implementations
tests/                       Frontend regression tests and visual test data
scripts/                     Node checks, window capture, and development utilities
.github/workflows/           Windows CI quality checks
```

For example, the settings page starts a screenshot through `commands/capture.rs`, and the global shortcut reaches it through `hotkey_action_controller.rs`. Both call the same workflow in `actions/capture.rs`, so cancellation, clipboard success, history write failures, and usage counts have the same meaning from either entry point. To change window startup order, see `startup.rs`. For close and destruction events, see `window_events.rs`. These Rust paths are relative to `src-tauri/src/`.

## Roadmap

Near-term work follows this order:

1. Finish clipboard and quick-launch validation across dark mode, high DPI, Windows versions, and exceptional focus scenarios.
2. Refine F1 capture fallback, smart candidates, annotations, and multi-monitor validation.
3. Refine F3 image/text pinning, including resizing, opacity, focus preservation, and multi-instance lifecycle validation.
4. Complete installer, upgrade, compatibility, performance, and privacy checks before release.

Visual references, internal development plans, and validation records are maintained locally; internal Markdown files are excluded from the public repository. This README directly documents feature status, architecture, development commands, and the public roadmap.

## Contributing

Issues that describe the use case, reproduction steps, and expected experience are welcome, as are focused and verifiable pull requests. For UI changes, include the affected entry points, states, window sizes, and real-runtime validation results.

## License

This project is licensed under the [PolyForm Noncommercial License 1.0.0](./LICENSE). The current license permits noncommercial use; commercial use is not licensed.

The local remote experiment includes third-party ATVV code under GPL-3.0-only, with its separate license and provenance preserved in `vendor/sayall-atvv/`. This integration has not been published.
