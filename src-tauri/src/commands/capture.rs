use tauri::{AppHandle, Manager, Runtime};

use crate::actions::capture::{
    capture_and_notify, internal_command_error, pin_latest_and_record, CaptureCommandErrorDto,
    PinImageDto, ScreenshotCaptureDto,
};
use crate::infrastructure::application::ApplicationRuntime;

#[tauri::command]
pub async fn capture_screenshot<R: Runtime>(
    app: AppHandle<R>,
) -> Result<ScreenshotCaptureDto, CaptureCommandErrorDto> {
    let worker_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = worker_app
            .try_state::<ApplicationRuntime>()
            .ok_or_else(internal_command_error)?;
        capture_and_notify(&worker_app, &runtime)
    })
    .await
    .map_err(|_| internal_command_error())?
}

#[tauri::command]
pub async fn pin_latest_image<R: Runtime>(
    app: AppHandle<R>,
) -> Result<PinImageDto, CaptureCommandErrorDto> {
    let worker_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = worker_app
            .try_state::<ApplicationRuntime>()
            .ok_or_else(internal_command_error)?;
        pin_latest_and_record(&worker_app, &runtime)
    })
    .await
    .map_err(|_| internal_command_error())?
}
