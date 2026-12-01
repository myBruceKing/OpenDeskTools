//! Operations shared by desktop entry points and their success notifications.

pub(crate) mod capture;
pub(crate) mod qr;

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Runtime};

use crate::infrastructure::application::ApplicationRuntime;
use crate::infrastructure::clipboard_events::ClipboardHistoryEvent;
use crate::infrastructure::clipboard_listener::ClipboardHistoryEventSink;
use crate::infrastructure::clipboard_surface_window::{
    CLIPBOARD_PREVIEW_SURFACE_LABEL, CLIPBOARD_SURFACE_LABEL,
};
use crate::infrastructure::usage_statistics::UsageAction;
use crate::infrastructure::windowing::MAIN_WEBVIEW_LABEL;

const USAGE_STATISTICS_CHANGED_EVENT: &str = "usage://statistics-changed";

pub(crate) fn clipboard_history_event_sink<R: Runtime>(
    app: &AppHandle<R>,
) -> ClipboardHistoryEventSink {
    let app = app.clone();
    Arc::new(move || notify_clipboard_recorded(&app))
}

fn notify_clipboard_recorded<R: Runtime>(app: &AppHandle<R>) {
    for label in [
        MAIN_WEBVIEW_LABEL,
        CLIPBOARD_SURFACE_LABEL,
        CLIPBOARD_PREVIEW_SURFACE_LABEL,
    ] {
        ClipboardHistoryEvent::Recorded.emit_to(app, label);
    }
}

pub(crate) fn record_usage_success<R: Runtime>(
    app: &AppHandle<R>,
    runtime: &ApplicationRuntime,
    action: UsageAction,
) {
    match runtime.usage_statistics().record_success(action) {
        Ok(()) => {
            if let Err(error) = app.emit_to(MAIN_WEBVIEW_LABEL, USAGE_STATISTICS_CHANGED_EVENT, ())
            {
                eprintln!("failed to publish usage statistics change: {error}");
            }
        }
        Err(error) => {
            eprintln!("failed to record successful tool usage: {error}");
        }
    }
}
