use tauri::{AppHandle, Runtime, State};

use crate::actions::qr::{convert_latest_and_notify, QrCommandErrorDto, QrConversionDto};
use crate::infrastructure::application::ApplicationRuntime;

#[tauri::command(async)]
pub fn convert_latest_clipboard_qr<R: Runtime>(
    app: AppHandle<R>,
    runtime: State<'_, ApplicationRuntime>,
) -> Result<QrConversionDto, QrCommandErrorDto> {
    convert_latest_and_notify(&app, &runtime)
}
