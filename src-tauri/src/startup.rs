//! Ordered setup after the primary process owns the Tauri event loop.

use std::sync::Arc;

use tauri::{App, AppHandle, Emitter, Manager, Runtime};

use crate::actions::clipboard_history_event_sink;
use crate::hotkey_action_controller;
use crate::infrastructure::application::ApplicationRuntime;
use crate::infrastructure::hotkey::{HotkeyActionId, HotkeyError, TauriHotkeyRegistrar};
use crate::infrastructure::single_instance::PrimaryInstance;
use crate::infrastructure::startup_watchdog::StartupWatchdog;
use crate::infrastructure::tray::TrayLifecycle;
use crate::infrastructure::windowing::{configure_main_window, MAIN_WEBVIEW_LABEL};
use crate::infrastructure::{
    self, clipboard_surface_window, debug_qa, qr_toast_surface_window, tool_menu_surface_window,
};

pub(super) fn initialize<R: Runtime>(
    app: &mut App<R>,
    primary_instance: Option<PrimaryInstance>,
    elevated_wake_requested: bool,
    startup_watchdog: Arc<StartupWatchdog>,
) -> Result<(), Box<dyn std::error::Error>> {
    startup_watchdog.enter("application_runtime");
    let qa_options = debug_qa::parse(std::env::args_os())?;
    let runtime = ApplicationRuntime::initialize(app.handle())?;
    app.manage(runtime);
    let runtime_state = app.state::<ApplicationRuntime>();
    startup_watchdog.enter("clipboard_listener");
    if runtime_state.clipboard_monitoring_enabled() {
        if let Err(error) =
            runtime_state.start_clipboard_listener(clipboard_history_event_sink(app.handle()))
        {
            eprintln!("clipboard listener unavailable during startup: {error}");
        }
    }
    register_available_hotkeys(app.handle(), &runtime_state, &startup_watchdog)?;
    startup_watchdog.enter("autostart_reconcile");
    reconcile_autostart(&runtime_state);
    runtime_state.mark_startup_ready();
    let autostart_launch = infrastructure::autostart::is_autostart_launch(std::env::args_os())
        && !elevated_wake_requested;
    let start_minimized = runtime_state.start_minimized();
    startup_watchdog.enter("main_window");
    let window = app.get_webview_window(MAIN_WEBVIEW_LABEL).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "the configured main WebView window was not created",
        )
    })?;
    configure_main_window(&window)?;
    #[cfg(debug_assertions)]
    if qa_options.minimum_main_window {
        window.set_size(tauri::LogicalSize::new(
            infrastructure::windowing::MIN_WIDTH as f64,
            infrastructure::windowing::MIN_HEIGHT as f64,
        ))?;
    }
    // The main window ships hidden (`visible: false`) so a login
    // autostart launch stays silent in the tray. A normal launch
    // reveals it explicitly unless the user asked to start
    // minimized, avoiding a startup flash either way.
    let show_main_window = !autostart_launch && !start_minimized;
    #[cfg(debug_assertions)]
    let show_main_window = show_main_window || qa_options.show_main_window;
    if show_main_window {
        if let Err(error) = window.show() {
            eprintln!("failed to reveal the main window on launch: {error}");
        }
    }
    startup_watchdog.enter("tray");
    app.manage(TrayLifecycle::default());
    infrastructure::tray::install(app.handle(), runtime_state.tray_icon_visible())?;
    startup_watchdog.enter("single_instance_listener");
    if let Some(primary_instance) = primary_instance {
        let single_instance = primary_instance.start_listener(app.handle())?;
        app.manage(single_instance);
    }
    #[cfg(debug_assertions)]
    schedule_debug_qa(app.handle(), qa_options);
    #[cfg(not(debug_assertions))]
    let _ = qa_options;
    let remote_app = app.handle().clone();
    if let Err(error) =
        runtime_state
            .remote_voice()
            .initialize(Arc::new(move |event| match event {
                infrastructure::remote_voice::RemoteEvent::Changed => remote_app
                    .emit("remote-voice://changed", ())
                    .map_err(|error| error.to_string()),
                infrastructure::remote_voice::RemoteEvent::Action(action) => {
                    hotkey_action_controller::queue_remote_action(&remote_app, action)
                }
            }))
    {
        eprintln!("remote voice module unavailable; the toolbox will continue: {error}");
    }
    startup_watchdog.complete();
    Ok(())
}

fn register_available_hotkeys<R: Runtime>(
    app: &AppHandle<R>,
    runtime: &ApplicationRuntime,
    watchdog: &StartupWatchdog,
) -> Result<(), HotkeyError> {
    // Prepare the backing services before registering shortcuts. A failed probe
    // leaves its action unavailable while the rest of the toolbox can start.
    watchdog.enter("clipboard_surface_group");
    let clipboard = available(
        clipboard_surface_window::prepare_group(app),
        "clipboard surface window group unavailable; the main toolbox will continue",
    );
    watchdog.enter("quick_launch_state");
    let quick_launch = available(
        runtime.quick_launch().snapshot(),
        "quick launch state unavailable during startup",
    );
    watchdog.enter("tool_menu_surface");
    let tool_menu = quick_launch
        && available(
            tool_menu_surface_window::prepare(app),
            "tool menu surface unavailable",
        );
    watchdog.enter("qr_toast_surface");
    let qr_toast = available(
        qr_toast_surface_window::prepare(app),
        "QR feedback surface unavailable",
    );
    watchdog.enter("screenshot_capability");
    let screenshot = available(
        runtime.screenshot().probe_startup(),
        "screenshot service unavailable",
    );
    watchdog.enter("pin_image_capability");
    let pin_image = available(runtime.pin_image().probe(), "pin image service unavailable");

    watchdog.enter("hotkey_reconcile");
    let hotkeys = runtime.hotkeys();
    for (action, ready) in [
        (HotkeyActionId::ScreenshotCapture, screenshot),
        (HotkeyActionId::ClipboardPinImage, pin_image),
        (HotkeyActionId::ClipboardOpenPanel, clipboard),
        (HotkeyActionId::LauncherOpen, tool_menu),
        (HotkeyActionId::ClipboardQrConvert, qr_toast),
    ] {
        hotkeys.set_initial_action_available(action, ready)?;
    }
    let forced_app = app.clone();
    let registrar = TauriHotkeyRegistrar::new(app, runtime.keyboard_hook(), move |event| {
        hotkey_action_controller::queue_forced(&forced_app, event)
    });
    let snapshot = hotkeys.reconcile(&registrar)?;
    runtime.sync_system_hotkey_disable(&snapshot);
    Ok(())
}

fn available<T, E: std::fmt::Display>(probe: Result<T, E>, failure: &str) -> bool {
    match probe {
        Ok(_) => true,
        Err(error) => {
            eprintln!("{failure}: {error}");
            false
        }
    }
}

fn reconcile_autostart(runtime: &ApplicationRuntime) {
    // Elevated autostart owns the login launch when present. Remove a
    // stale ordinary Run entry so the two mechanisms cannot race into
    // separate normal/elevated instances. Otherwise keep the ordinary
    // command aligned with the current executable path.
    if runtime.elevated_autostart().is_enabled() {
        if let Err(error) = runtime.elevated_autostart().reconcile_current_task() {
            eprintln!("failed to reconcile elevated autostart recovery settings: {error}");
        }
        if let Err(error) = runtime.autostart().set(false) {
            eprintln!("failed to remove duplicate ordinary autostart: {error}");
        }
    } else if let Err(error) = runtime.autostart().sync_if_enabled() {
        eprintln!("failed to reconcile the autostart command: {error}");
    }
}

#[cfg(debug_assertions)]
fn schedule_debug_qa<R: Runtime>(app: &AppHandle<R>, options: debug_qa::DebugQaOptions) {
    if let Some(delay) = options.open_clipboard_surface_after {
        debug_qa::trace!(format!(
            "scheduled deterministic open delay_ms={} trace_path={}",
            delay.as_millis(),
            debug_qa::trace_path().display()
        ));
        let qa_app = app.clone();
        let spawn_result = std::thread::Builder::new()
            .name("clipboard-surface-qa-delay".to_owned())
            .spawn(move || {
                std::thread::sleep(delay);
                let request_app = qa_app.clone();
                if let Err(error) = qa_app.run_on_main_thread(move || {
                    debug_qa::trace!("deterministic open timer fired");
                    let Some(runtime) = request_app.try_state::<ApplicationRuntime>() else {
                        debug_qa::trace!("deterministic open failed: runtime state unavailable");
                        return;
                    };
                    if let Err(error) =
                        infrastructure::clipboard_surface_controller::open_from_foreground(
                            &request_app,
                            &runtime,
                        )
                    {
                        debug_qa::trace!(format!("deterministic open failed: {error}"));
                    }
                }) {
                    debug_qa::trace!(format!("deterministic open dispatch failed: {error}"));
                }
            });
        if let Err(error) = spawn_result {
            debug_qa::trace!(format!("deterministic open timer thread failed: {error}"));
        }
    }

    if options.screenshot_probe {
        let spawn_result = std::thread::Builder::new()
            .name("screenshot-qa-probe".to_owned())
            .spawn(|| match crate::write_debug_screenshot_probe_report() {
                Ok(path) => eprintln!("[screenshot-probe] report={}", path.display()),
                Err(error) => eprintln!("[screenshot-probe] failed: {error}"),
            });
        if let Err(error) = spawn_result {
            eprintln!("[screenshot-probe] failed to start: {error}");
        }
    }
}
