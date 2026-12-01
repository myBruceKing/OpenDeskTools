mod actions;
mod commands;
mod hotkey_action_controller;
mod infrastructure;
mod startup;
mod window_events;

#[cfg(debug_assertions)]
pub fn write_debug_screenshot_probe_report() -> Result<std::path::PathBuf, String> {
    let report = infrastructure::screenshot::probe::run_capture_probe()
        .map_err(|error| error.to_string())?;
    infrastructure::screenshot::probe::write_report(&report).map_err(|error| error.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let startup_arguments = std::env::args_os().collect::<Vec<_>>();
    if let Some(exit_code) =
        infrastructure::elevated_autostart::configuration_exit_code(startup_arguments.clone())
    {
        std::process::exit(exit_code);
    }
    match infrastructure::elevated_autostart::redirect_normal_launch(startup_arguments.clone()) {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            eprintln!("failed to redirect launch through the elevated task: {error}");
        }
    }
    if let Err(error) = infrastructure::elevation::wait_for_restart_parent() {
        eprintln!("administrator restart handshake failed: {error}");
        return;
    }
    let elevated_wake_requested = infrastructure::elevated_autostart::consume_wake_request();
    let primary_instance = match infrastructure::single_instance::claim() {
        Ok(infrastructure::single_instance::InstanceClaim::Primary(primary)) => Some(primary),
        Ok(infrastructure::single_instance::InstanceClaim::SecondaryNotified) => return,
        Err(error) => {
            eprintln!("single-instance coordination unavailable; continuing startup: {error}");
            None
        }
    };
    let startup_watchdog = infrastructure::startup_watchdog::StartupWatchdog::start();
    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(hotkey_action_controller::handle_global_shortcut)
                .build(),
        )
        .setup(move |app| {
            startup::initialize(
                app,
                primary_instance,
                elevated_wake_requested,
                startup_watchdog,
            )
        })
        .on_page_load(window_events::on_page_load)
        .on_window_event(window_events::on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::capture::capture_screenshot,
            commands::capture::pin_latest_image,
            commands::remote_voice::get_remote_voice_snapshot,
            commands::remote_voice::refresh_remote_voice_devices,
            commands::remote_voice::update_remote_voice_settings,
            commands::remote_voice::connect_remote_voice,
            commands::remote_voice::disconnect_remote_voice,
            commands::remote_voice::arm_remote_voice_audio_capture,
            commands::remote_voice::cancel_remote_voice_audio_capture,
            commands::remote_voice::save_remote_voice_audio_capture,
            commands::clipboard::get_clipboard_history,
            commands::clipboard::set_clipboard_monitoring,
            commands::clipboard::update_clipboard_settings,
            commands::clipboard::set_clipboard_history_favorite,
            commands::clipboard::delete_clipboard_history_item,
            commands::clipboard::clear_unfavorite_clipboard_history,
            commands::clipboard::get_clipboard_history_image,
            commands::clipboard::update_clipboard_history_text,
            commands::clipboard::get_clipboard_history_source_icon,
            commands::clipboard::copy_clipboard_history_item,
            commands::clipboard::input_clipboard_history_item,
            commands::clipboard::close_clipboard_surface,
            commands::clipboard::open_clipboard_preview_surface,
            commands::clipboard::close_clipboard_preview_surface,
            commands::clipboard::get_clipboard_preview_surface_state,
            commands::clipboard::trace_clipboard_preview_debug,
            commands::clipboard::set_clipboard_surface_underlay_color,
            commands::hotkey::start_hotkey_capture,
            commands::hotkey::stop_hotkey_capture,
            commands::hotkey::get_hotkey_snapshot,
            commands::hotkey::classify_hotkey_binding,
            commands::hotkey::update_hotkey_binding,
            commands::hotkey::update_hotkey_enabled,
            commands::overview::get_overview_view_model,
            commands::qr::convert_latest_clipboard_qr,
            commands::quick_launch::get_quick_launch_snapshot,
            commands::quick_launch::rescan_quick_launch,
            commands::quick_launch::pin_quick_launch_app,
            commands::quick_launch::unpin_quick_launch_app,
            commands::quick_launch::set_quick_launch_visible,
            commands::quick_launch::reorder_quick_launch_apps,
            commands::quick_launch::swap_quick_launch_apps,
            commands::quick_launch::update_tool_menu_preferences,
            commands::quick_launch::launch_quick_launch_app,
            commands::quick_launch::get_quick_launch_icon,
            commands::quick_launch::select_quick_launch_app,
            commands::quick_launch::close_tool_menu_surface,
            commands::general::get_general_settings,
            commands::general::set_autostart_enabled,
            commands::general::set_elevated_autostart_enabled,
            commands::general::set_start_minimized,
            commands::general::set_close_to_tray,
            commands::general::set_tray_icon_visible,
            commands::general::restart_as_administrator,
            commands::general::set_crash_diagnostics_enabled,
            commands::general::select_and_migrate_data_directory,
            commands::theme::get_theme_preferences,
            commands::theme::update_theme_preferences,
            commands::theme::select_theme_background,
            commands::theme::remove_theme_background,
            commands::theme::get_theme_background_image
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
