use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};

const HISTORY_CHANGED_EVENT: &str = "clipboard://history-changed";

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub(crate) enum ClipboardHistoryEvent {
    Recorded,
    SurfaceOpened,
    SurfaceClosed,
}

impl ClipboardHistoryEvent {
    pub(crate) fn emit_to<R: Runtime>(self, app: &AppHandle<R>, label: &str) {
        if app.get_webview_window(label).is_some() {
            if let Err(error) = app.emit_to(label, HISTORY_CHANGED_EVENT, self) {
                eprintln!("failed to emit clipboard history change {self:?} to {label}: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_events_preserve_the_wire_name_and_content_free_payload() {
        assert_eq!(HISTORY_CHANGED_EVENT, "clipboard://history-changed");
        for (event, change) in [
            (ClipboardHistoryEvent::Recorded, "recorded"),
            (ClipboardHistoryEvent::SurfaceOpened, "surface_opened"),
            (ClipboardHistoryEvent::SurfaceClosed, "surface_closed"),
        ] {
            assert_eq!(
                serde_json::to_value(event).unwrap(),
                serde_json::json!({ "change": change })
            );
        }
    }
}
