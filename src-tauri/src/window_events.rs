use tauri::{webview::PageLoadPayload, Manager, Runtime, Webview, Window, WindowEvent};

use crate::infrastructure::application::ApplicationRuntime;
use crate::infrastructure::clipboard_surface_foreground;
use crate::infrastructure::clipboard_surface_window::{
    self, ClipboardPreviewCloseReason, ClipboardSurfaceCloseReason,
    CLIPBOARD_PREVIEW_SURFACE_LABEL, CLIPBOARD_SURFACE_LABEL,
};
use crate::infrastructure::surface_pointer_monitor::{self, PointerMonitorOwner};
use crate::infrastructure::tool_menu_surface_window::{self, TOOL_MENU_SURFACE_LABEL};
use crate::infrastructure::tray::{
    self, route_window_lifecycle, TrayLifecycle, WindowLifecycleInput, WindowLifecycleRoute,
};
use crate::infrastructure::windowing::MAIN_WEBVIEW_LABEL;

pub(super) fn on_page_load<R: Runtime>(webview: &Webview<R>, payload: &PageLoadPayload<'_>) {
    if should_stop_capture_on_page_load(webview.label(), payload.event()) {
        if let Some(runtime) = webview.app_handle().try_state::<ApplicationRuntime>() {
            let _ = runtime.hotkey_capture().stop_active();
        }
    }
}

pub(super) fn on_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    match window.label() {
        MAIN_WEBVIEW_LABEL => handle_main_window_event(window, event),
        CLIPBOARD_SURFACE_LABEL => handle_clipboard_surface_window_event(window, event),
        CLIPBOARD_PREVIEW_SURFACE_LABEL => {
            handle_clipboard_preview_surface_window_event(window, event)
        }
        TOOL_MENU_SURFACE_LABEL => handle_tool_menu_surface_window_event(window, event),
        _ => {}
    }
}

fn handle_clipboard_preview_surface_window_event<R: Runtime>(
    window: &Window<R>,
    event: &WindowEvent,
) {
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Err(error) = clipboard_surface_window::close_preview(
                window.app_handle(),
                ClipboardPreviewCloseReason::WindowRequest,
            ) {
                eprintln!("failed to close clipboard preview from window request: {error}");
            }
        }
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
            if let Some(webview) = window
                .app_handle()
                .get_webview_window(CLIPBOARD_PREVIEW_SURFACE_LABEL)
            {
                clipboard_surface_window::refresh_native_shape_or_log(&webview);
            }
        }
        WindowEvent::Destroyed => {
            if let Err(error) = clipboard_surface_window::forget_preview_state() {
                eprintln!("failed to clear destroyed clipboard preview state: {error}");
            }
            if let Some(runtime) = window.app_handle().try_state::<ApplicationRuntime>() {
                if clipboard_surface_window::is_visible(window.app_handle()) {
                    if let Err(error) = clipboard_surface_window::close(
                        window.app_handle(),
                        runtime.surface(),
                        ClipboardSurfaceCloseReason::PreviewDestroyed,
                    ) {
                        eprintln!(
                            "failed to close clipboard surface after preview destruction: {error}"
                        );
                    }
                }
            }
        }
        _ => {}
    }
}

fn handle_tool_menu_surface_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Err(error) = tool_menu_surface_window::request_hide(window.app_handle()) {
                eprintln!("failed to hide tool menu surface: {error}");
            }
        }
        // A retained menu is intentionally still dismissed by clicking any
        // other application or surface, rather than remaining above it.
        WindowEvent::Focused(false) if tool_menu_surface_window::lost_foreground(window) => {
            if let Err(error) = tool_menu_surface_window::request_hide(window.app_handle()) {
                eprintln!("failed to hide tool menu after confirmed foreground change: {error}");
            }
        }
        WindowEvent::Destroyed => tool_menu_surface_window::forget_destroyed(),
        _ => {}
    }
}

fn should_stop_capture_on_page_load(
    webview_label: &str,
    event: tauri::webview::PageLoadEvent,
) -> bool {
    webview_label == MAIN_WEBVIEW_LABEL && event == tauri::webview::PageLoadEvent::Started
}

fn handle_main_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    let input = match event {
        WindowEvent::CloseRequested { .. } => WindowLifecycleInput::CloseRequested,
        WindowEvent::Focused(false) => WindowLifecycleInput::FocusLost,
        WindowEvent::Destroyed => WindowLifecycleInput::Destroyed,
        _ => WindowLifecycleInput::Other,
    };
    let exit_requested = window
        .app_handle()
        .try_state::<TrayLifecycle>()
        .is_some_and(|lifecycle| lifecycle.is_exit_requested());
    if matches!(event, WindowEvent::Destroyed) && !exit_requested {
        eprintln!("main WebView was destroyed while the background runtime remained active");
        tray::exit_unhealthy_runtime(window.app_handle());
        return;
    }
    let close_to_tray = window
        .app_handle()
        .try_state::<ApplicationRuntime>()
        .is_none_or(|runtime| runtime.close_to_tray());
    let route = route_window_lifecycle(input, exit_requested, close_to_tray);
    execute_main_window_route(window, event, route);
}

fn execute_main_window_route<R: Runtime>(
    window: &Window<R>,
    event: &WindowEvent,
    route: WindowLifecycleRoute,
) {
    if route.stop_capture {
        if let Some(runtime) = window.app_handle().try_state::<ApplicationRuntime>() {
            if let Err(error) = runtime.hotkey_capture().stop_active() {
                eprintln!("failed to stop native hotkey capture on main-window event: {error}");
            }
        }
    }

    if route.prevent_close {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
        }
    }
    if route.hide_main {
        if let Err(error) = window.hide() {
            eprintln!("failed to hide the main window to the tray: {error}");
        }
    }
    if route.exit_app {
        // "Close to tray" is disabled: run the full teardown sequence and quit.
        tray::exit_application(window.app_handle());
    }
}

fn handle_clipboard_surface_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    let Some(runtime) = window.app_handle().try_state::<ApplicationRuntime>() else {
        return;
    };
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Err(error) = clipboard_surface_window::close(
                window.app_handle(),
                runtime.surface(),
                ClipboardSurfaceCloseReason::WindowRequest,
            ) {
                eprintln!("failed to close clipboard surface from window request: {error}");
            }
        }
        WindowEvent::Focused(false) => {
            if runtime.surface().should_close_on_focus_loss() {
                if let Err(error) = clipboard_surface_window::close(
                    window.app_handle(),
                    runtime.surface(),
                    ClipboardSurfaceCloseReason::FocusLost,
                ) {
                    eprintln!("failed to close clipboard surface after focus loss: {error}");
                }
            }
        }
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
            if let Some(webview) = window
                .app_handle()
                .get_webview_window(CLIPBOARD_SURFACE_LABEL)
            {
                clipboard_surface_window::refresh_native_shape_or_log(&webview);
            }
        }
        WindowEvent::Destroyed => {
            if let Err(error) = clipboard_surface_window::stop_navigation_monitor(&runtime) {
                eprintln!("failed to stop destroyed clipboard navigation capture: {error}");
            }
            if let Err(error) = clipboard_surface_window::stop_escape_monitor(&runtime) {
                eprintln!("failed to stop destroyed clipboard Escape capture: {error}");
            }
            if let Err(error) = clipboard_surface_foreground::stop() {
                eprintln!("failed to stop destroyed clipboard surface monitor: {error}");
            }
            if let Err(error) = surface_pointer_monitor::stop(PointerMonitorOwner::Clipboard) {
                eprintln!("failed to stop destroyed clipboard outside-pointer monitor: {error}");
            }
            if let Err(error) = clipboard_surface_window::close_preview(
                window.app_handle(),
                ClipboardPreviewCloseReason::MainSurfaceDestroyed,
            ) {
                eprintln!("failed to close preview after surface destruction: {error}");
            }
            if let Err(error) = clipboard_surface_window::forget_preview_state() {
                eprintln!("failed to clear preview after surface destruction: {error}");
            }
            if let Err(error) = runtime.surface().clear() {
                eprintln!("failed to clear destroyed clipboard surface state: {error}");
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_webview_navigation_start_is_a_capture_cleanup_boundary() {
        assert!(should_stop_capture_on_page_load(
            "main",
            tauri::webview::PageLoadEvent::Started
        ));
        assert!(!should_stop_capture_on_page_load(
            "main",
            tauri::webview::PageLoadEvent::Finished
        ));
        assert!(!should_stop_capture_on_page_load(
            "secondary",
            tauri::webview::PageLoadEvent::Started
        ));
    }

    #[test]
    fn close_reasons_are_stable_debug_trace_contracts() {
        assert_eq!(
            ClipboardSurfaceCloseReason::HotkeyToggle.as_str(),
            "hotkey_toggle"
        );
        assert_eq!(
            ClipboardSurfaceCloseReason::ForcedHotkeyToggle.as_str(),
            "forced_hotkey_toggle"
        );
        #[cfg(debug_assertions)]
        assert_eq!(
            ClipboardSurfaceCloseReason::DebugQaReset.as_str(),
            "debug_qa_reset"
        );
        assert_eq!(
            ClipboardSurfaceCloseReason::WindowRequest.as_str(),
            "window_request"
        );
        assert_eq!(
            ClipboardSurfaceCloseReason::FocusLost.as_str(),
            "focused_false"
        );
        assert_eq!(
            ClipboardSurfaceCloseReason::ForegroundChanged.as_str(),
            "foreground_changed"
        );
        assert_eq!(
            ClipboardSurfaceCloseReason::PointerOutside.as_str(),
            "pointer_outside"
        );
        assert_eq!(ClipboardSurfaceCloseReason::Escape.as_str(), "escape");
        assert_eq!(
            ClipboardSurfaceCloseReason::PreviewDestroyed.as_str(),
            "preview_destroyed"
        );
        assert_eq!(ClipboardSurfaceCloseReason::Command.as_str(), "command");
        assert_eq!(
            ClipboardSurfaceCloseReason::InputSucceeded.as_str(),
            "input_succeeded"
        );
    }
}
