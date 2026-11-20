use tauri::{AppHandle, Manager, Runtime};

use crate::infrastructure::application::ApplicationRuntime;
use crate::infrastructure::remote_voice::{RemoteVoiceSettings, RemoteVoiceSnapshot};

#[cfg(debug_assertions)]
#[path = "remote_voice_qa.rs"]
mod qa;

#[tauri::command]
pub async fn get_remote_voice_snapshot<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        #[cfg(debug_assertions)]
        if let Some(result) = qa::intercept(&runtime, qa::Operation::Snapshot) {
            return result;
        }
        runtime.remote_voice().snapshot()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn refresh_remote_voice_devices<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        #[cfg(debug_assertions)]
        if let Some(result) = qa::intercept(&runtime, qa::Operation::Refresh) {
            return result;
        }
        runtime.remote_voice().refresh_devices()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn update_remote_voice_settings<R: Runtime>(
    app: AppHandle<R>,
    input: RemoteVoiceSettings,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        #[cfg(debug_assertions)]
        if let Some(result) = qa::intercept(&runtime, qa::Operation::Update(&input)) {
            return result;
        }
        runtime.remote_voice().update_settings(input)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn connect_remote_voice<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        #[cfg(debug_assertions)]
        if let Some(result) = qa::intercept(&runtime, qa::Operation::Connect) {
            return result;
        }
        runtime.remote_voice().connect()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn disconnect_remote_voice<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        #[cfg(debug_assertions)]
        if let Some(result) = qa::intercept(&runtime, qa::Operation::Disconnect) {
            return result;
        }
        runtime.remote_voice().disconnect()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn arm_remote_voice_audio_capture<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        runtime.remote_voice().arm_audio_capture()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn cancel_remote_voice_audio_capture<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        runtime.remote_voice().cancel_audio_capture()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_remote_voice_audio_capture<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RemoteVoiceSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = app
            .try_state::<ApplicationRuntime>()
            .ok_or("应用运行时尚未就绪。")?;
        runtime.remote_voice().save_audio_capture()
    })
    .await
    .map_err(|e| e.to_string())?
}
