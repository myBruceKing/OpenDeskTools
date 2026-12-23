use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use super::remote_voice::RemoteVoiceService;
use tauri::{AppHandle, Manager, Runtime};
use thiserror::Error;

use super::autostart::{AutostartError, AutostartManager};
use super::clipboard::{ClipboardError, ClipboardService};
use super::clipboard_input::ClipboardInputCoordinator;
use super::clipboard_listener::{
    ClipboardHistoryEventSink, ClipboardListenerError, ClipboardListenerManager,
    ClipboardListenerStatus,
};
use super::clipboard_settings;
use super::data_directory::{DataDirectoryPreference, DataDirectoryPreferenceError};
use super::debug_qa;
use super::diagnostics;
use super::disabled_hotkeys::{
    self, DisabledHotkeysOutcome, OwnedLettersStore, SystemHotkeyDisabler,
};
use super::elevated_autostart::{ElevatedAutostartError, ElevatedAutostartManager};
use super::general_settings;
use super::hotkey::{HotkeyError, HotkeyManager, HotkeySnapshot, OrdinaryHotkeyLatch};
use super::hotkey_capture::HotkeyCaptureManager;
use super::keyboard_hook::KeyboardHookBroker;
use super::pin_image::PinImageService;
use super::qr::QrService;
use super::quick_launch::{QuickLaunchError, QuickLaunchService};
use super::screenshot::service::ScreenshotService;
use super::storage::{StorageError, StorageService};
use super::surface::SurfaceManager;
use super::theme::{ThemeError, ThemeService};
use super::usage_statistics::UsageStatisticsService;

const DATA_DIR_ARGUMENT: &str = "--data-dir";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationStatus {
    Running,
}

#[derive(Debug)]
pub struct ApplicationRuntime {
    remote_voice: RemoteVoiceService,
    storage: Arc<StorageService>,
    clipboard: Arc<ClipboardService>,
    clipboard_listener: ClipboardListenerManager,
    clipboard_input: ClipboardInputCoordinator,
    screenshot: Arc<ScreenshotService>,
    pin_image: Arc<PinImageService>,
    qr: QrService,
    quick_launch: Arc<QuickLaunchService>,
    surface: Arc<SurfaceManager>,
    hotkeys: HotkeyManager,
    ordinary_hotkey_latch: OrdinaryHotkeyLatch,
    keyboard_hook: Arc<KeyboardHookBroker>,
    hotkey_capture: HotkeyCaptureManager,
    system_hotkeys: SystemHotkeyDisabler,
    autostart: AutostartManager,
    elevated_autostart: ElevatedAutostartManager,
    data_directory: DataDirectoryPreference,
    theme: Arc<ThemeService>,
    usage_statistics: UsageStatisticsService,
    startup_ready: AtomicBool,
}

#[derive(Debug, Error)]
pub enum ApplicationRuntimeError {
    #[error("failed to resolve the application data directory: {0}")]
    AppDataDirectory(#[from] tauri::Error),
    #[error("--data-dir must be followed by a non-empty path")]
    MissingDataDirectoryOverride,
    #[error("--data-dir may only be provided once")]
    DuplicateDataDirectoryOverride,
    #[error("failed to resolve the executable path for a relative --data-dir: {0}")]
    CurrentExecutable(#[source] std::io::Error),
    #[error("the executable path has no parent directory: {0}")]
    ExecutableDirectory(PathBuf),
    #[error(
        "--data-dir must be fully absolute or a plain relative path without a drive or root prefix: {0}"
    )]
    AmbiguousDataDirectoryOverride(PathBuf),
    #[error("failed to initialize application storage: {0}")]
    Storage(#[from] StorageError),
    #[error("failed to read the selected data directory preference: {0}")]
    DataDirectoryPreference(#[from] DataDirectoryPreferenceError),
    #[error("failed to initialize theme service: {0}")]
    Theme(#[from] ThemeError),
    #[error("failed to initialize the autostart manager: {0}")]
    Autostart(#[from] AutostartError),
    #[error("failed to initialize the elevated autostart manager: {0}")]
    ElevatedAutostart(#[from] ElevatedAutostartError),
    #[error("failed to initialize hotkey manager: {0}")]
    Hotkey(#[from] HotkeyError),
    #[error("failed to initialize clipboard service: {0}")]
    Clipboard(#[from] ClipboardError),
    #[error("failed to initialize quick launch service: {0}")]
    QuickLaunch(#[from] QuickLaunchError),
}

#[derive(Debug, Error)]
pub enum ClipboardMonitoringError {
    #[error("clipboard listener operation failed: {0}")]
    Listener(#[from] ClipboardListenerError),
    #[error("clipboard monitoring preference could not be persisted: {0}")]
    Persistence(#[from] StorageError),
    #[error(
        "clipboard monitoring preference failed and runtime rollback also failed: persistence={persistence}; rollback={rollback}"
    )]
    Rollback {
        persistence: StorageError,
        rollback: ClipboardListenerError,
    },
}

#[derive(Debug, Error)]
pub enum DataDirectoryChangeError {
    #[error("failed to copy the current data directory: {0}")]
    Storage(#[from] StorageError),
    #[error("data was copied but the next startup directory could not be saved: {0}")]
    Preference(#[from] DataDirectoryPreferenceError),
}

impl ApplicationRuntime {
    pub(crate) fn remote_voice(&self) -> &RemoteVoiceService {
        &self.remote_voice
    }
    pub fn initialize<R: Runtime>(app: &AppHandle<R>) -> Result<Self, ApplicationRuntimeError> {
        let data_root_override = parse_data_dir_override(std::env::args_os())?;
        let data_directory = DataDirectoryPreference::for_system();
        let default_data_root = app.path().app_data_dir()?;
        let data_root = match data_root_override {
            None => data_directory.read()?.unwrap_or(default_data_root),
            Some(path) if path.is_absolute() => path,
            Some(path) => {
                let executable =
                    std::env::current_exe().map_err(ApplicationRuntimeError::CurrentExecutable)?;
                resolve_relative_data_root(&executable, path)?
            }
        };
        Self::from_app_data_dir_with_preference(data_root, data_directory)
    }

    pub fn status(&self) -> ApplicationStatus {
        ApplicationStatus::Running
    }

    #[allow(dead_code)]
    pub(crate) fn storage(&self) -> &StorageService {
        &self.storage
    }

    pub(crate) fn theme(&self) -> &ThemeService {
        &self.theme
    }

    pub(crate) fn theme_service(&self) -> Arc<ThemeService> {
        Arc::clone(&self.theme)
    }

    pub(crate) fn usage_statistics(&self) -> &UsageStatisticsService {
        &self.usage_statistics
    }

    pub(crate) fn mark_startup_ready(&self) {
        self.startup_ready.store(true, Ordering::Release);
    }

    pub(crate) fn is_startup_ready(&self) -> bool {
        self.startup_ready.load(Ordering::Acquire)
    }

    pub(crate) fn clipboard(&self) -> &ClipboardService {
        &self.clipboard
    }

    pub(crate) fn clipboard_listener(&self) -> &ClipboardListenerManager {
        &self.clipboard_listener
    }

    pub(crate) fn clipboard_input(&self) -> &ClipboardInputCoordinator {
        &self.clipboard_input
    }

    pub(crate) fn screenshot(&self) -> Arc<ScreenshotService> {
        Arc::clone(&self.screenshot)
    }

    pub(crate) fn pin_image(&self) -> Arc<PinImageService> {
        Arc::clone(&self.pin_image)
    }

    pub(crate) fn qr(&self) -> &QrService {
        &self.qr
    }

    pub(crate) fn quick_launch(&self) -> Arc<QuickLaunchService> {
        Arc::clone(&self.quick_launch)
    }

    pub(crate) fn surface(&self) -> &SurfaceManager {
        &self.surface
    }

    pub(crate) fn start_clipboard_listener(
        &self,
        sink: ClipboardHistoryEventSink,
    ) -> Result<(), ClipboardListenerError> {
        self.clipboard_listener
            .start(Arc::clone(&self.clipboard), sink)
    }

    pub(crate) fn clipboard_monitoring_enabled(&self) -> bool {
        self.read_clipboard_monitoring_enabled().unwrap_or(true)
    }

    fn read_clipboard_monitoring_enabled(&self) -> Result<bool, StorageError> {
        clipboard_settings::monitoring_enabled(&self.storage)
    }

    pub(crate) fn set_clipboard_monitoring_enabled(
        &self,
        enabled: bool,
        sink: ClipboardHistoryEventSink,
    ) -> Result<ClipboardListenerStatus, ClipboardMonitoringError> {
        let was_enabled = self.read_clipboard_monitoring_enabled()?;
        if enabled == was_enabled {
            if enabled {
                self.start_clipboard_listener(sink)?;
            } else {
                self.clipboard_listener.stop()?;
            }
            return Ok(self.clipboard_listener.status());
        }

        if enabled {
            self.start_clipboard_listener(sink.clone())?;
            if let Err(persistence) =
                clipboard_settings::set_monitoring_enabled(&self.storage, true)
            {
                return match self.clipboard_listener.stop() {
                    Ok(()) => Err(ClipboardMonitoringError::Persistence(persistence)),
                    Err(rollback) => Err(ClipboardMonitoringError::Rollback {
                        persistence,
                        rollback,
                    }),
                };
            }
        } else {
            self.clipboard_listener.stop()?;
            if let Err(persistence) =
                clipboard_settings::set_monitoring_enabled(&self.storage, false)
            {
                if was_enabled {
                    return match self.start_clipboard_listener(sink) {
                        Ok(()) => Err(ClipboardMonitoringError::Persistence(persistence)),
                        Err(rollback) => Err(ClipboardMonitoringError::Rollback {
                            persistence,
                            rollback,
                        }),
                    };
                }
                return Err(ClipboardMonitoringError::Persistence(persistence));
            }
        }
        Ok(self.clipboard_listener.status())
    }

    pub(crate) fn hotkeys(&self) -> &HotkeyManager {
        &self.hotkeys
    }

    pub(crate) fn hotkey_capture(&self) -> &HotkeyCaptureManager {
        &self.hotkey_capture
    }

    pub(crate) fn keyboard_hook(&self) -> &KeyboardHookBroker {
        &self.keyboard_hook
    }

    pub(crate) fn ordinary_hotkey_latch(&self) -> &OrdinaryHotkeyLatch {
        &self.ordinary_hotkey_latch
    }

    pub(crate) fn system_hotkeys(&self) -> &SystemHotkeyDisabler {
        &self.system_hotkeys
    }

    pub(crate) fn autostart(&self) -> &AutostartManager {
        &self.autostart
    }

    pub(crate) fn elevated_autostart(&self) -> &ElevatedAutostartManager {
        &self.elevated_autostart
    }

    /// Whether a normal (non-autostart) launch should stay hidden in the tray.
    /// Defaults to showing the window when the preference cannot be read.
    pub(crate) fn start_minimized(&self) -> bool {
        general_settings::start_minimized(&self.storage).unwrap_or(false)
    }

    pub(crate) fn set_start_minimized(&self, enabled: bool) -> Result<(), StorageError> {
        general_settings::set_start_minimized(&self.storage, enabled)
    }

    /// Whether closing the main window hides it to the tray (default) instead of
    /// quitting the application. Defaults to hiding so the background services
    /// survive a stray close when the preference cannot be read.
    pub(crate) fn close_to_tray(&self) -> bool {
        general_settings::close_to_tray(&self.storage).unwrap_or(true)
    }

    pub(crate) fn set_close_to_tray(&self, enabled: bool) -> Result<(), StorageError> {
        general_settings::set_close_to_tray(&self.storage, enabled)
    }

    pub(crate) fn tray_icon_visible(&self) -> bool {
        general_settings::tray_icon_visible(&self.storage).unwrap_or(true)
    }

    pub(crate) fn set_tray_icon_visible(&self, enabled: bool) -> Result<(), StorageError> {
        general_settings::set_tray_icon_visible(&self.storage, enabled)
    }

    pub(crate) fn crash_diagnostics_enabled(&self) -> bool {
        general_settings::crash_diagnostics_enabled(&self.storage).unwrap_or(false)
    }

    pub(crate) fn set_crash_diagnostics_enabled(&self, enabled: bool) -> Result<(), StorageError> {
        diagnostics::set_enabled(&self.storage, enabled)
    }

    pub(crate) fn data_directory_migration_context(
        &self,
    ) -> (Arc<StorageService>, DataDirectoryPreference) {
        (Arc::clone(&self.storage), self.data_directory.clone())
    }

    /// Keeps the system `DisabledHotkeys` registry value aligned with the
    /// current hotkey configuration. Registry management is a best-effort
    /// enhancement: failures are logged and yield `None` but never block hotkey
    /// persistence, because the standard/low-level-hook registration paths still
    /// apply. The returned outcome lets callers surface an Explorer-restart
    /// notice only when the registry value actually changed.
    pub(crate) fn sync_system_hotkey_disable(
        &self,
        snapshot: &HotkeySnapshot,
    ) -> Option<DisabledHotkeysOutcome> {
        let desired = disabled_hotkeys::desired_disabled_letters(snapshot);
        match self.system_hotkeys.reconcile(&desired) {
            Ok(outcome) => {
                debug_qa::trace!(format!(
                    "disabled-hotkeys reconciled changed={} value={:?} managed={:?}",
                    outcome.changed, outcome.registry_value, outcome.managed_letters
                ));
                Some(outcome)
            }
            Err(error) => {
                eprintln!("failed to reconcile the DisabledHotkeys registry value: {error}");
                None
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn from_app_data_dir(
        app_data_dir: PathBuf,
    ) -> Result<Self, ApplicationRuntimeError> {
        Self::from_app_data_dir_with_preference(app_data_dir, DataDirectoryPreference::for_system())
    }

    fn from_app_data_dir_with_preference(
        app_data_dir: PathBuf,
        data_directory: DataDirectoryPreference,
    ) -> Result<Self, ApplicationRuntimeError> {
        let storage = Arc::new(StorageService::initialize(app_data_dir)?);
        diagnostics::initialize(&storage)?;
        let clipboard = Arc::new(ClipboardService::try_initialize(Arc::clone(&storage))?);
        clipboard.reconcile_retention_and_capacity()?;
        let theme = Arc::new(ThemeService::initialize(Arc::clone(&storage))?);
        let hotkeys = HotkeyManager::initialize(Arc::clone(&storage))?;
        let keyboard_hook = Arc::new(KeyboardHookBroker::default());
        let surface = Arc::new(SurfaceManager::default());
        let clipboard_listener = ClipboardListenerManager::default();
        let clipboard_input =
            ClipboardInputCoordinator::new(Arc::clone(&clipboard), Arc::clone(&surface));
        let screenshot = Arc::new(ScreenshotService::new(Arc::clone(&clipboard)));
        let pin_image = Arc::new(PinImageService::new(
            Arc::clone(&clipboard),
            Arc::clone(&keyboard_hook),
            clipboard_listener.sequence_suppressor(),
        ));
        let qr = QrService::new(Arc::clone(&clipboard));
        let quick_launch = Arc::new(QuickLaunchService::initialize(Arc::clone(&storage))?);
        let usage_statistics = UsageStatisticsService::new(Arc::clone(&storage));
        let remote_voice =
            RemoteVoiceService::new(Arc::clone(&storage), keyboard_hook.as_ref().clone());
        let system_hotkeys =
            SystemHotkeyDisabler::for_system(Arc::clone(&storage) as Arc<dyn OwnedLettersStore>);
        let autostart = AutostartManager::for_system()?;
        let elevated_autostart = ElevatedAutostartManager::for_system()?;
        Ok(Self {
            remote_voice,
            storage,
            clipboard,
            clipboard_listener,
            clipboard_input,
            screenshot,
            pin_image,
            qr,
            quick_launch,
            surface,
            hotkeys,
            ordinary_hotkey_latch: OrdinaryHotkeyLatch::default(),
            hotkey_capture: HotkeyCaptureManager::new(Arc::clone(&keyboard_hook)),
            keyboard_hook,
            system_hotkeys,
            autostart,
            elevated_autostart,
            data_directory,
            theme,
            usage_statistics,
            startup_ready: AtomicBool::new(false),
        })
    }
}

fn parse_data_dir_override(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<Option<PathBuf>, ApplicationRuntimeError> {
    let mut arguments = arguments.into_iter();
    let _executable = arguments.next();
    let mut override_path = None;

    while let Some(argument) = arguments.next() {
        let candidate = if argument == OsStr::new(DATA_DIR_ARGUMENT) {
            let value = arguments
                .next()
                .ok_or(ApplicationRuntimeError::MissingDataDirectoryOverride)?;
            if value.is_empty() || value.to_string_lossy().starts_with("--") {
                return Err(ApplicationRuntimeError::MissingDataDirectoryOverride);
            }
            Some(PathBuf::from(value))
        } else {
            argument
                .to_str()
                .and_then(|value| value.strip_prefix("--data-dir="))
                .map(|value| {
                    if value.is_empty() {
                        Err(ApplicationRuntimeError::MissingDataDirectoryOverride)
                    } else {
                        Ok(PathBuf::from(value))
                    }
                })
                .transpose()?
        };

        if let Some(candidate) = candidate {
            if override_path.replace(candidate).is_some() {
                return Err(ApplicationRuntimeError::DuplicateDataDirectoryOverride);
            }
        }
    }

    Ok(override_path)
}

fn resolve_relative_data_root(
    executable: &Path,
    relative_path: PathBuf,
) -> Result<PathBuf, ApplicationRuntimeError> {
    if relative_path
        .components()
        .any(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
    {
        return Err(ApplicationRuntimeError::AmbiguousDataDirectoryOverride(
            relative_path,
        ));
    }
    let executable_directory = executable
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .ok_or_else(|| ApplicationRuntimeError::ExecutableDirectory(executable.to_path_buf()))?;
    Ok(executable_directory.join(relative_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::clipboard::ClipboardCaptureMetadata;
    use crate::infrastructure::clipboard_settings::ClipboardSettings;
    use tempfile::tempdir;

    fn arguments(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn clipboard_runtime_error_preserves_typed_source_and_display_text() {
        let error = ApplicationRuntimeError::from(ClipboardError::EmptyText);

        assert_eq!(
            error.to_string(),
            "failed to initialize clipboard service: clipboard text must not be empty"
        );
        assert_eq!(
            std::error::Error::source(&error).map(ToString::to_string),
            Some("clipboard text must not be empty".to_string())
        );
    }

    #[test]
    fn data_directory_override_accepts_separate_and_equals_forms() {
        assert_eq!(
            parse_data_dir_override(arguments(&["OpenDeskTools.exe", "--data-dir", "data"]))
                .unwrap(),
            Some(PathBuf::from("data"))
        );
        assert_eq!(
            parse_data_dir_override(arguments(&["OpenDeskTools.exe", "--data-dir=便携数据"]))
                .unwrap(),
            Some(PathBuf::from("便携数据"))
        );
    }

    #[test]
    fn data_directory_override_ignores_unrelated_arguments_and_preserves_default() {
        assert_eq!(
            parse_data_dir_override(arguments(&["OpenDeskTools.exe", "--unrelated", "value"]))
                .unwrap(),
            None
        );
    }

    #[test]
    fn data_directory_override_rejects_missing_empty_and_duplicate_values() {
        for values in [
            vec!["OpenDeskTools.exe", "--data-dir"],
            vec!["OpenDeskTools.exe", "--data-dir="],
            vec!["OpenDeskTools.exe", "--data-dir", "--other"],
        ] {
            assert!(matches!(
                parse_data_dir_override(arguments(&values)),
                Err(ApplicationRuntimeError::MissingDataDirectoryOverride)
            ));
        }

        assert!(matches!(
            parse_data_dir_override(arguments(&[
                "OpenDeskTools.exe",
                "--data-dir",
                "first",
                "--data-dir=second"
            ])),
            Err(ApplicationRuntimeError::DuplicateDataDirectoryOverride)
        ));
    }

    #[test]
    fn relative_data_directory_is_anchored_to_the_executable_directory() {
        let executable = Path::new("C:/Portable/OpenDeskTools/OpenDeskTools.exe");

        assert_eq!(
            resolve_relative_data_root(executable, PathBuf::from("data")).unwrap(),
            PathBuf::from("C:/Portable/OpenDeskTools/data")
        );
    }

    #[test]
    fn absolute_data_directory_override_does_not_depend_on_the_executable_directory() {
        let temp = tempdir().unwrap();
        let absolute = temp.path().join("portable-data");

        assert!(absolute.is_absolute());
        assert_eq!(
            parse_data_dir_override(vec![
                OsString::from("OpenDeskTools.exe"),
                OsString::from(format!("--data-dir={}", absolute.display()))
            ])
            .unwrap(),
            Some(absolute)
        );
    }

    #[cfg(windows)]
    #[test]
    fn drive_relative_and_root_relative_overrides_are_rejected_as_ambiguous() {
        let executable = Path::new(r"C:\Portable\OpenDeskTools\OpenDeskTools.exe");

        for path in [PathBuf::from(r"\data"), PathBuf::from(r"C:data")] {
            assert!(matches!(
                resolve_relative_data_root(executable, path),
                Err(ApplicationRuntimeError::AmbiguousDataDirectoryOverride(_))
            ));
        }
    }

    #[test]
    fn runtime_initializes_storage_in_the_resolved_application_data_directory() {
        let temp = tempdir().unwrap();
        let app_data_dir = temp.path().join("application-data");
        let runtime = ApplicationRuntime::from_app_data_dir(app_data_dir.clone()).unwrap();

        assert_eq!(
            runtime.storage().data_root(),
            app_data_dir.canonicalize().unwrap()
        );
        assert!(runtime.storage().database_path().is_file());
        assert_eq!(
            runtime.theme().current().unwrap(),
            super::super::theme::ThemeSnapshot::default()
        );
        assert_eq!(runtime.status(), ApplicationStatus::Running);
        // General preferences default before any write (backed by temp storage,
        // deterministic). Autostart state is intentionally not asserted here
        // because it reads the real per-user registry.
        assert!(!runtime.start_minimized());
        assert!(runtime.close_to_tray());
        assert!(runtime.tray_icon_visible());
        assert_eq!(
            runtime.clipboard_listener().status(),
            super::super::clipboard_listener::ClipboardListenerStatus::Stopped
        );
    }

    #[cfg(windows)]
    #[test]
    fn repeated_monitoring_preferences_reconcile_listener_without_state_drift() {
        use super::super::clipboard_listener::ClipboardListenerStatus;

        let temp = tempdir().unwrap();
        let runtime =
            ApplicationRuntime::from_app_data_dir(temp.path().join("application-data")).unwrap();
        let sink: ClipboardHistoryEventSink = Arc::new(|| {});

        assert_eq!(
            runtime
                .set_clipboard_monitoring_enabled(true, Arc::clone(&sink))
                .unwrap(),
            ClipboardListenerStatus::Running
        );
        assert_eq!(
            runtime
                .set_clipboard_monitoring_enabled(true, Arc::clone(&sink))
                .unwrap(),
            ClipboardListenerStatus::Running
        );
        assert_eq!(
            runtime
                .set_clipboard_monitoring_enabled(false, Arc::clone(&sink))
                .unwrap(),
            ClipboardListenerStatus::Stopped
        );
        assert_eq!(
            runtime
                .set_clipboard_monitoring_enabled(false, sink)
                .unwrap(),
            ClipboardListenerStatus::Stopped
        );
    }

    #[test]
    fn corrupt_clipboard_settings_abort_startup_without_pruning_history() {
        let temp = tempdir().unwrap();
        let app_data_dir = temp.path().join("application-data");
        let storage = Arc::new(StorageService::initialize(&app_data_dir).unwrap());
        let clipboard = ClipboardService::initialize(Arc::clone(&storage));
        clipboard
            .update_settings(ClipboardSettings {
                retention_days: None,
                max_items: 1_000,
                ..ClipboardSettings::default()
            })
            .unwrap();
        for index in 0..101 {
            clipboard
                .record_text(
                    format!("retained-{index}"),
                    ClipboardCaptureMetadata {
                        captured_at_ms: 1,
                        source_application: None,
                        source_process: None,
                        source_executable_path: None,
                    },
                )
                .unwrap();
        }
        storage
            .write_settings(&[("clipboard.sensitive_rules", "[")])
            .unwrap();
        drop(clipboard);
        drop(storage);

        let error = ApplicationRuntime::from_app_data_dir(app_data_dir.clone()).unwrap_err();
        assert!(matches!(
            error,
            ApplicationRuntimeError::Clipboard(ClipboardError::Settings(_))
        ));
        let storage = StorageService::initialize(app_data_dir).unwrap();
        assert_eq!(
            storage
                .query_i64("SELECT COUNT(*) FROM clipboard_history", &[])
                .unwrap(),
            101
        );
        assert_eq!(
            storage
                .read_setting("clipboard.sensitive_rules")
                .unwrap()
                .as_deref(),
            Some("[")
        );
    }

    #[test]
    fn runtime_enforces_elapsed_clipboard_retention_on_startup() {
        let temp = tempdir().unwrap();
        let app_data_dir = temp.path().join("application-data");
        let storage = Arc::new(StorageService::initialize(&app_data_dir).unwrap());
        let clipboard = ClipboardService::initialize(Arc::clone(&storage));
        clipboard
            .update_settings(ClipboardSettings {
                retention_days: Some(7),
                ..ClipboardSettings::default()
            })
            .unwrap();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        clipboard
            .record_text(
                "expired".to_owned(),
                ClipboardCaptureMetadata {
                    captured_at_ms: now_ms - 8 * 24 * 60 * 60 * 1_000,
                    source_application: None,
                    source_process: None,
                    source_executable_path: None,
                },
            )
            .unwrap();
        drop(clipboard);
        drop(storage);

        let runtime = ApplicationRuntime::from_app_data_dir(app_data_dir).unwrap();

        assert_eq!(
            runtime
                .clipboard()
                .history(crate::infrastructure::clipboard::ClipboardHistoryQuery {
                    favorites_only: false,
                    search: None,
                    limit: 100,
                })
                .unwrap()
                .total_count,
            0
        );
    }

    #[test]
    fn runtime_does_not_exist_when_storage_initialization_fails() {
        let temp = tempdir().unwrap();
        let blocked_root = temp.path().join("blocked-root");
        std::fs::write(&blocked_root, b"occupied").unwrap();

        let error = ApplicationRuntime::from_app_data_dir(blocked_root).unwrap_err();

        assert!(matches!(error, ApplicationRuntimeError::Storage(_)));
    }
}
