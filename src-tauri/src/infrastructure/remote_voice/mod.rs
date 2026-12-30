use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};

use super::keyboard_hook::KeyboardHookBroker;
use super::storage::StorageService;

mod audio_capture;
mod button_worker;
mod buttons;
mod input_observation;
pub(crate) mod system_actions;
mod window_move;
mod window_picker;
#[cfg(windows)]
mod windows;

pub use audio_capture::AudioCaptureSnapshot;

const SETTINGS_KEY: &str = "remote_voice.settings";

// Channel messages wake the workers immediately. Only a held action or audio
// stream needs short ticks. Bound the idle wait for stop and settings changes.
fn worker_wait(active: bool) -> std::time::Duration {
    std::time::Duration::from_millis(if active { 5 } else { 40 })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAction {
    Native,
    None,
    ClipboardPanel,
    Screenshot,
    PinImage,
    QrConvert,
    ToolMenu,
    Backspace,
    Enter,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    ShowDesktop,
    ScreenOff,
    SwitchWindow,
    WindowMoveHold,
    ShutdownHold,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ButtonMapping {
    pub button: String,
    pub action: RemoteAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RemoteVoiceSettings {
    pub enabled: bool,
    pub voice_enabled: bool,
    pub enhanced_buttons_enabled: bool,
    pub device_id: Option<String>,
    pub audio_output_id: Option<String>,
    pub gain_db: f32,
    pub button_mappings: Vec<ButtonMapping>,
    pub shutdown_hold_seconds: u8,
}

impl Default for RemoteVoiceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            voice_enabled: true,
            enhanced_buttons_enabled: false,
            device_id: None,
            audio_output_id: None,
            gain_db: 0.0,
            shutdown_hold_seconds: 3,
            button_mappings: BUTTONS
                .iter()
                .map(|(id, _)| ButtonMapping {
                    button: (*id).to_owned(),
                    action: RemoteAction::Native,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioOutput {
    pub id: String,
    pub name: String,
    pub is_virtual_cable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteVoiceRuntime {
    pub connection_state: &'static str,
    pub voice_state: &'static str,
    pub device_name: Option<String>,
    pub last_error: Option<String>,
    pub action_error: Option<String>,
    pub input_state: &'static str,
    pub audio_samples: u64,
    pub last_button: Option<String>,
    pub shutdown_state: &'static str,
    pub window_move_state: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabeledOption {
    pub id: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportCaptureSnapshot {
    pub state: &'static str,
    pub error: Option<String>,
    pub host_pid: Option<u32>,
    pub observed_buttons: Vec<String>,
    pub report_count: u64,
    pub component_loaded: bool,
    pub backend: Option<&'static str>,
    pub capture_mode: Option<&'static str>,
    pub suppressed_report_count: u64,
}

impl Default for ReportCaptureSnapshot {
    fn default() -> Self {
        Self {
            state: "disabled",
            error: None,
            host_pid: None,
            observed_buttons: Vec::new(),
            report_count: 0,
            component_loaded: false,
            backend: None,
            capture_mode: None,
            suppressed_report_count: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteVoiceSnapshot {
    pub settings: RemoteVoiceSettings,
    pub devices: Vec<RemoteDevice>,
    pub audio_outputs: Vec<AudioOutput>,
    pub runtime: RemoteVoiceRuntime,
    pub voice_shortcut: &'static str,
    pub buttons: Vec<LabeledOption>,
    pub actions: Vec<LabeledOption>,
    pub audio_route_message: String,
    pub audio_capture: AudioCaptureSnapshot,
    pub report_capture: ReportCaptureSnapshot,
}

pub enum RemoteEvent {
    Changed,
    Action(RemoteAction),
}

pub type RemoteEventSink = Arc<dyn Fn(RemoteEvent) -> Result<(), String> + Send + Sync>;

struct SharedState {
    settings_load_error: Option<String>,
    settings: RemoteVoiceSettings,
    devices: Vec<RemoteDevice>,
    audio_outputs: Vec<AudioOutput>,
    runtime: RemoteVoiceRuntime,
    audio_capture: audio_capture::AudioCapture,
    report_capture: ReportCaptureSnapshot,
}

struct Worker {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

pub struct RemoteVoiceService {
    keyboard_hook: KeyboardHookBroker,
    storage: Arc<StorageService>,
    shared: Arc<Mutex<SharedState>>,
    worker: Mutex<Option<Worker>>,
    operation: Mutex<()>,
    sink: Mutex<Option<RemoteEventSink>>,
}

impl std::fmt::Debug for RemoteVoiceService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteVoiceService").finish_non_exhaustive()
    }
}

impl RemoteVoiceService {
    pub fn new(storage: Arc<StorageService>, keyboard_hook: KeyboardHookBroker) -> Self {
        let loaded = read_settings(&storage);
        let (settings, last_error) = match loaded {
            Ok(settings) => (settings, None),
            Err(error) => (
                RemoteVoiceSettings::default(),
                Some(format!("遥控器设置读取失败，原配置已保留：{error}")),
            ),
        };
        let connection_state = if settings.enabled {
            "disconnected"
        } else {
            "disabled"
        };
        Self {
            keyboard_hook,
            storage,
            shared: Arc::new(Mutex::new(SharedState {
                settings,
                settings_load_error: last_error.clone(),
                devices: Vec::new(),
                audio_outputs: Vec::new(),
                runtime: RemoteVoiceRuntime {
                    connection_state,
                    voice_state: "idle",
                    device_name: None,
                    last_error,
                    action_error: None,
                    input_state: "idle",
                    audio_samples: 0,
                    last_button: None,
                    shutdown_state: "idle",
                    window_move_state: "idle",
                },
                audio_capture: audio_capture::AudioCapture::default(),
                report_capture: ReportCaptureSnapshot::default(),
            })),
            worker: Mutex::new(None),
            operation: Mutex::new(()),
            sink: Mutex::new(None),
        }
    }

    pub fn initialize(&self, sink: RemoteEventSink) -> Result<(), String> {
        *self.sink.lock().map_err(lock_error)? = Some(sink);
        let settings = self.snapshot()?.settings;
        if settings.enabled && settings.device_id.is_some() {
            self.connect()?;
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Result<RemoteVoiceSnapshot, String> {
        let mut shared = self.shared.lock().map_err(lock_error)?;
        if shared.settings_load_error.is_some() {
            let settings = read_settings(&self.storage).map_err(|error| {
                format!("遥控器配置读取失败，写入已禁用；请修复配置后重试：{error}")
            })?;
            shared.runtime.connection_state = if settings.enabled {
                "disconnected"
            } else {
                "disabled"
            };
            shared.settings = settings;
            shared.settings_load_error = None;
            shared.runtime.last_error = None;
        }
        let selected_output = shared
            .audio_outputs
            .iter()
            .find(|output| Some(&output.id) == shared.settings.audio_output_id.as_ref());
        let audio_route_message = match selected_output {
            Some(output) if output.is_virtual_cable => "已选虚拟播放端点。请先将目标窗口切换到微信输入法，并在输入法中选择该虚拟声卡对应的录音端点；接收音频和发送按键不代表已经识别输入。",
            Some(_) => "当前选择的是物理播放设备，不能作为输入法语音路由；请选择虚拟音频播放端点。",
            None => "尚无可用语音路由。请选择虚拟音频播放端点，并将微信输入法的录音设备设为对应虚拟录音端点；本模块不会安装驱动或更改系统默认设备。",
        }.to_owned();
        Ok(RemoteVoiceSnapshot {
            settings: shared.settings.clone(),
            devices: shared.devices.clone(),
            audio_outputs: shared.audio_outputs.clone(),
            runtime: shared.runtime.clone(),
            voice_shortcut: "Ctrl+Win",
            buttons: BUTTONS
                .iter()
                // Keep the legacy settings schema; the verified remote has no physical mute key.
                .filter(|(id, _)| *id != "volume_mute")
                .map(|(id, label)| LabeledOption { id, label })
                .collect(),
            actions: ACTIONS
                .iter()
                .map(|(id, label)| LabeledOption { id, label })
                .collect(),
            audio_route_message,
            audio_capture: shared.audio_capture.snapshot(),
            report_capture: shared.report_capture.clone(),
        })
    }

    pub fn arm_audio_capture(&self) -> Result<RemoteVoiceSnapshot, String> {
        let _operation = self.operation.lock().map_err(lock_error)?;
        {
            let mut shared = self.shared.lock().map_err(lock_error)?;
            if !shared.settings.enabled || !shared.settings.voice_enabled {
                return Err("请先启用遥控器模块和语音输入。".to_owned());
            }
            if shared.runtime.connection_state != "connected" {
                return Err("请先连接遥控器，再录制下一段语音。".to_owned());
            }
            if shared.runtime.voice_state == "receiving" {
                return Err("请先松开语音键，再开始录制下一段完整语音。".to_owned());
            }
            shared.audio_capture.arm()?;
        }
        self.notify();
        self.snapshot()
    }

    pub fn cancel_audio_capture(&self) -> Result<RemoteVoiceSnapshot, String> {
        let _operation = self.operation.lock().map_err(lock_error)?;
        self.shared
            .lock()
            .map_err(lock_error)?
            .audio_capture
            .cancel();
        self.notify();
        self.snapshot()
    }

    pub fn save_audio_capture(&self) -> Result<RemoteVoiceSnapshot, String> {
        self.save_audio_capture_with(audio_capture::save_with_dialog)
    }

    fn save_audio_capture_with(
        &self,
        save: impl FnOnce(&[i16]) -> Result<Option<std::path::PathBuf>, String>,
    ) -> Result<RemoteVoiceSnapshot, String> {
        let _operation = self.operation.lock().map_err(lock_error)?;
        let samples = self
            .shared
            .lock()
            .map_err(lock_error)?
            .audio_capture
            .samples_to_save()?;
        if let Some(path) = save(&samples)? {
            self.shared
                .lock()
                .map_err(lock_error)?
                .audio_capture
                .mark_saved(&path);
            self.notify();
        }
        self.snapshot()
    }

    pub fn refresh_devices(&self) -> Result<RemoteVoiceSnapshot, String> {
        #[cfg(windows)]
        let (devices, audio_outputs) = windows::enumerate()?;
        #[cfg(not(windows))]
        let (devices, audio_outputs) = (Vec::new(), Vec::new());
        {
            let mut shared = self.shared.lock().map_err(lock_error)?;
            shared.devices = devices;
            shared.audio_outputs = audio_outputs;
        }
        self.notify();
        self.snapshot()
    }

    pub fn update_settings(
        &self,
        settings: RemoteVoiceSettings,
    ) -> Result<RemoteVoiceSnapshot, String> {
        validate_settings(&settings)?;
        let reconnect = {
            let _operation = self.operation.lock().map_err(lock_error)?;
            let previous = {
                let shared = self.shared.lock().map_err(lock_error)?;
                if shared.settings_load_error.is_some() {
                    return Err("配置读取失败，不能覆盖原配置；请先修复并重试读取。".to_owned());
                }
                shared.settings.clone()
            };
            let active = self
                .worker
                .lock()
                .map_err(lock_error)?
                .as_ref()
                .is_some_and(|worker| !worker.thread.is_finished());
            let transition = configuration_transition(&previous, &settings, active);
            let cancel_shutdown = previous.button_mappings != settings.button_mappings
                || previous.shutdown_hold_seconds != settings.shutdown_hold_seconds
                || !settings.enabled;
            let serialized = serde_json::to_string(&settings).map_err(|e| e.to_string())?;
            self.storage
                .write_settings(&[(SETTINGS_KEY, &serialized)])
                .map_err(|e| e.to_string())?;
            if !settings.voice_enabled {
                self.keyboard_hook.disable_remote_voice_f5();
            }
            if transition != ConfigurationTransition::Live {
                self.stop_worker()?;
            }
            let mut shared = self.shared.lock().map_err(lock_error)?;
            shared.settings = settings;
            if !shared.settings.enabled || !shared.settings.voice_enabled {
                shared.audio_capture.interrupt();
            }
            if cancel_shutdown && shared.runtime.shutdown_state == "holding" {
                shared.runtime.shutdown_state = "cancelled";
            }
            if transition != ConfigurationTransition::Live
                || (!active && previous.enabled != shared.settings.enabled)
            {
                shared.runtime.connection_state = if shared.settings.enabled {
                    "disconnected"
                } else {
                    "disabled"
                };
            }
            transition == ConfigurationTransition::Reconnect
        };
        if reconnect {
            if let Err(error) = self.connect() {
                let mut shared = self.shared.lock().map_err(lock_error)?;
                shared.runtime.connection_state = "error";
                shared.runtime.last_error = Some(format!("设置已保存，但连接未能启动：{error}"));
            }
        }
        self.notify();
        self.snapshot()
    }

    pub fn connect(&self) -> Result<RemoteVoiceSnapshot, String> {
        let _operation = self.operation.lock().map_err(lock_error)?;
        let settings = self.shared.lock().map_err(lock_error)?.settings.clone();
        if self
            .shared
            .lock()
            .map_err(lock_error)?
            .settings_load_error
            .is_some()
        {
            return Err("配置读取失败，请先修复并重试读取。".to_owned());
        }
        if !settings.enabled {
            return Err("请先启用遥控器模块。".to_owned());
        }
        if settings.device_id.is_none() {
            return Err("请先选择已经在 Windows 配对的遥控器。".to_owned());
        }
        self.stop_worker()?;
        let sink = self
            .sink
            .lock()
            .map_err(lock_error)?
            .clone()
            .ok_or("遥控器运行时尚未就绪。")?;
        {
            let mut shared = self.shared.lock().map_err(lock_error)?;
            shared.runtime.connection_state = "connecting";
            shared.runtime.last_error = None;
        }
        let shared = Arc::clone(&self.shared);
        let keyboard_hook = self.keyboard_hook.clone();
        #[cfg(windows)]
        let data_root = self.storage.data_root().to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("remote-voice".to_owned())
            .spawn(move || {
                #[cfg(windows)]
                let result = windows::run(
                    settings,
                    Arc::clone(&shared),
                    Arc::clone(&worker_stop),
                    Arc::clone(&sink),
                    keyboard_hook,
                    data_root,
                );
                #[cfg(not(windows))]
                let result: Result<(), String> = {
                    let _ = (settings, &worker_stop, keyboard_hook);
                    Err("仅支持 Windows 蓝牙遥控器。".to_owned())
                };
                if let Ok(mut state) = shared.lock() {
                    state.audio_capture.interrupt();
                    state.runtime.voice_state = "idle";
                    state.runtime.input_state = "idle";
                    if state.runtime.shutdown_state == "holding" {
                        state.runtime.shutdown_state = "cancelled";
                    }
                    state.runtime.connection_state = if state.settings.enabled {
                        "disconnected"
                    } else {
                        "disabled"
                    };
                    if let Err(error) = result {
                        if !worker_stop.load(Ordering::Acquire) {
                            state.runtime.connection_state = "error";
                            state.runtime.last_error = Some(error);
                        }
                    }
                }
                let _ = sink(RemoteEvent::Changed);
            })
            .map_err(|e| format!("无法启动遥控器工作线程：{e}"))?;
        *self.worker.lock().map_err(lock_error)? = Some(Worker { stop, thread });
        self.notify();
        self.snapshot()
    }

    pub fn disconnect(&self) -> Result<RemoteVoiceSnapshot, String> {
        self.shutdown()?;
        self.snapshot()
    }

    pub fn shutdown(&self) -> Result<(), String> {
        let _operation = self.operation.lock().map_err(lock_error)?;
        self.stop_worker()?;
        self.notify();
        Ok(())
    }

    fn stop_worker(&self) -> Result<(), String> {
        self.keyboard_hook.disable_remote_voice_f5();
        self.shared
            .lock()
            .map_err(lock_error)?
            .audio_capture
            .interrupt();
        if let Some(worker) = self.worker.lock().map_err(lock_error)?.take() {
            worker.stop.store(true, Ordering::Release);
            worker
                .thread
                .join()
                .map_err(|_| "遥控器工作线程异常结束。".to_owned())?;
        }
        let mut shared = self.shared.lock().map_err(lock_error)?;
        shared.runtime.voice_state = "idle";
        shared.runtime.input_state = "idle";
        if shared.runtime.shutdown_state == "holding" {
            shared.runtime.shutdown_state = "cancelled";
        }
        shared.runtime.connection_state = if shared.settings.enabled {
            "disconnected"
        } else {
            "disabled"
        };
        Ok(())
    }

    fn notify(&self) {
        if let Ok(sink) = self.sink.lock() {
            if let Some(sink) = sink.as_ref() {
                let _ = sink(RemoteEvent::Changed);
            }
        }
    }
}

impl Drop for RemoteVoiceService {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn lock_error<T>(_: std::sync::PoisonError<T>) -> String {
    "遥控器服务锁不可用。".to_owned()
}

fn read_settings(storage: &StorageService) -> Result<RemoteVoiceSettings, String> {
    let Some(value) = storage
        .read_setting(SETTINGS_KEY)
        .map_err(|error| error.to_string())?
    else {
        return Ok(RemoteVoiceSettings::default());
    };
    let mut value: serde_json::Value =
        serde_json::from_str(&value).map_err(|error| error.to_string())?;
    let obsolete_mode = value
        .as_object_mut()
        .is_some_and(|object| object.remove("voiceMode").is_some());
    let settings: RemoteVoiceSettings =
        serde_json::from_value(value).map_err(|error| error.to_string())?;
    validate_settings(&settings)?;
    if obsolete_mode {
        let serialized = serde_json::to_string(&settings).map_err(|error| error.to_string())?;
        storage
            .write_settings(&[(SETTINGS_KEY, &serialized)])
            .map_err(|error| error.to_string())?;
    }
    Ok(settings)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigurationTransition {
    Live,
    Stop,
    Reconnect,
}

fn configuration_transition(
    previous: &RemoteVoiceSettings,
    next: &RemoteVoiceSettings,
    active: bool,
) -> ConfigurationTransition {
    if !next.enabled {
        ConfigurationTransition::Stop
    } else if active && previous.device_id != next.device_id && next.device_id.is_some() {
        ConfigurationTransition::Reconnect
    } else if active && next.device_id.is_none() {
        ConfigurationTransition::Stop
    } else if active
        && ((!previous.voice_enabled && next.voice_enabled)
            || previous.enhanced_buttons_enabled != next.enhanced_buttons_enabled)
    {
        ConfigurationTransition::Reconnect
    } else {
        ConfigurationTransition::Live
    }
}

fn validate_settings(settings: &RemoteVoiceSettings) -> Result<(), String> {
    if !(2..=10).contains(&settings.shutdown_hold_seconds) {
        return Err("关机长按时长必须为 2 到 10 秒。".to_owned());
    }
    if !settings.gain_db.is_finite() || !(0.0..=24.0).contains(&settings.gain_db) {
        return Err("音频增益应为 0 到 24 dB。".to_owned());
    }
    if let Some(id) = &settings.device_id {
        parse_address(id)?;
    }
    if settings
        .audio_output_id
        .as_ref()
        .is_some_and(|id| id.is_empty() || id.len() > 1024 || id.contains('\0'))
    {
        return Err("音频设备标识无效。".to_owned());
    }
    if settings.button_mappings.len() != BUTTONS.len() {
        return Err("按键配置必须包含完整的遥控器按键列表。".to_owned());
    }
    for (id, _) in BUTTONS {
        if settings
            .button_mappings
            .iter()
            .filter(|mapping| mapping.button == *id)
            .count()
            != 1
        {
            return Err("按键配置包含未知、重复或缺失的按键。".to_owned());
        }
    }
    for mapping in &settings.button_mappings {
        if mapping.button == "power" && mapping.action == RemoteAction::ShutdownHold {
            return Err(
                "电源键长按关机尚未开放；请选择电视、菜单等其他按键。基本通道下电源键仍可能触发系统休眠。"
                    .to_owned(),
            );
        }
        if let Some(native) = buttons::native_volume_button(&mapping.button) {
            if buttons::is_volume_action(mapping.action) && mapping.action != native {
                return Err("音量键保留 Windows 原生音量行为；只能选择同名音量动作，请使用其他按键配置反向或静音动作。".to_owned());
            }
        }
    }
    Ok(())
}

fn parse_address(id: &str) -> Result<u64, String> {
    if id.len() != 12 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("蓝牙设备标识必须是 12 位十六进制地址。".to_owned());
    }
    u64::from_str_radix(id, 16).map_err(|_| "蓝牙地址无效。".to_owned())
}

const BUTTONS: &[(&str, &str)] = &[
    ("back", "返回"),
    ("ok", "确认"),
    ("tv", "电视"),
    ("home", "主页"),
    ("right", "右"),
    ("left", "左"),
    ("down", "下"),
    ("up", "上"),
    ("menu", "菜单"),
    ("power", "电源"),
    ("volume_mute", "静音"),
    ("volume_up", "音量加"),
    ("volume_down", "音量减"),
];

const ACTIONS: &[(&str, &str)] = &[
    ("native", "保持原生（默认）"),
    ("none", "禁用此键"),
    ("clipboard_panel", "剪贴板面板"),
    ("screenshot", "区域截图"),
    ("pin_image", "贴到屏幕"),
    ("qr_convert", "二维码转换"),
    ("tool_menu", "快速启动工具盘"),
    ("backspace", "退格键"),
    ("enter", "回车键"),
    ("arrow_up", "方向键 ↑"),
    ("arrow_down", "方向键 ↓"),
    ("arrow_left", "方向键 ←"),
    ("arrow_right", "方向键 →"),
    ("volume_up", "音量加"),
    ("volume_down", "音量减"),
    ("volume_mute", "静音"),
    ("show_desktop", "返回桌面"),
    ("screen_off", "熄屏"),
    ("switch_window", "切换窗口（Alt+Tab）"),
    ("window_move_hold", "移屏选择（再按左右）"),
    ("shutdown_hold", "长按关机"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn deprecated_voice_mode_is_removed_without_changing_audio_or_window_bindings() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let mut expected = RemoteVoiceSettings {
            gain_db: 10.0,
            ..RemoteVoiceSettings::default()
        };
        for (button, action) in [
            ("home", RemoteAction::WindowMoveHold),
            ("tv", RemoteAction::SwitchWindow),
        ] {
            expected
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == button)
                .unwrap()
                .action = action;
        }
        let mut legacy = serde_json::to_value(&expected).unwrap();
        legacy["voiceMode"] = serde_json::json!("toggle");
        storage
            .write_settings(&[(SETTINGS_KEY, &legacy.to_string()), ("unrelated", "keep")])
            .unwrap();
        let service = RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
        let restored = service.snapshot().unwrap();
        assert_eq!(restored.settings, expected);
        assert_eq!(restored.voice_shortcut, "Ctrl+Win");
        let saved: serde_json::Value =
            serde_json::from_str(&storage.read_setting(SETTINGS_KEY).unwrap().unwrap()).unwrap();
        assert_eq!(saved, serde_json::to_value(&expected).unwrap());
        assert!(saved.get("voiceMode").is_none());
        assert_eq!(
            storage.read_setting("unrelated").unwrap().as_deref(),
            Some("keep")
        );
    }

    #[test]
    fn deprecated_voice_migration_does_not_write_invalid_settings() {
        let directory = tempdir().unwrap();
        let storage = StorageService::initialize(directory.path()).unwrap();
        for invalid in [
            r#"{"voiceMode":"toggle","gainDb":99}"#,
            r#"{"voiceMode":"toggle","unknown":true}"#,
            r#"{"voiceMode":"toggle""#,
        ] {
            storage.write_settings(&[(SETTINGS_KEY, invalid)]).unwrap();
            assert!(read_settings(&storage).is_err());
            assert_eq!(
                storage.read_setting(SETTINGS_KEY).unwrap().as_deref(),
                Some(invalid)
            );
        }
    }

    #[test]
    fn navigation_actions_can_be_persisted_and_are_exposed_for_button_selection() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
        let mut expected = service.snapshot().unwrap().settings;
        for (button, id, label) in [
            ("ok", "enter", "回车键"),
            ("up", "arrow_up", "方向键 ↑"),
            ("down", "arrow_down", "方向键 ↓"),
            ("left", "arrow_left", "方向键 ←"),
            ("right", "arrow_right", "方向键 →"),
        ] {
            let action: RemoteAction = serde_json::from_value(serde_json::json!(id))
                .expect("navigation action must exist");
            expected
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == button)
                .unwrap()
                .action = action;
            let saved = service.update_settings(expected.clone()).unwrap();
            assert!(saved
                .actions
                .iter()
                .any(|entry| entry.id == id && entry.label == label));
        }
        let reloaded = RemoteVoiceService::new(storage, KeyboardHookBroker::default())
            .snapshot()
            .unwrap();
        assert_eq!(reloaded.settings, expected);
        assert_eq!(
            reloaded
                .settings
                .button_mappings
                .iter()
                .filter(|mapping| mapping.action != RemoteAction::Native)
                .count(),
            5
        );
    }

    #[test]
    fn action_mappings_round_trip_without_changing_other_or_default_bindings() {
        for (button, action, id, label) in [
            ("back", RemoteAction::Backspace, "backspace", "退格键"),
            ("menu", RemoteAction::ScreenOff, "screen_off", "熄屏"),
            (
                "tv",
                RemoteAction::SwitchWindow,
                "switch_window",
                "切换窗口（Alt+Tab）",
            ),
            (
                "menu",
                RemoteAction::WindowMoveHold,
                "window_move_hold",
                "移屏选择（再按左右）",
            ),
        ] {
            let directory = tempdir().unwrap();
            let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
            let service =
                RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
            let mut expected = service.snapshot().unwrap().settings;
            assert!(expected
                .button_mappings
                .iter()
                .all(|mapping| mapping.action == RemoteAction::Native));
            expected
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == button)
                .unwrap()
                .action = action;
            let saved = service.update_settings(expected.clone()).unwrap();
            assert!(saved
                .actions
                .iter()
                .any(|entry| entry.id == id && entry.label == label));
            assert_eq!(saved.settings, expected);
            let persisted = storage.read_setting(SETTINGS_KEY).unwrap().unwrap();
            assert!(persisted.contains(&format!("\"action\":\"{id}\"")));
            let reloaded = RemoteVoiceService::new(storage, KeyboardHookBroker::default())
                .snapshot()
                .unwrap();
            assert_eq!(reloaded.settings, expected);
            assert!(reloaded
                .settings
                .button_mappings
                .iter()
                .filter(|mapping| mapping.button != button)
                .all(|mapping| mapping.action == RemoteAction::Native));
        }
    }

    #[test]
    fn audio_capture_arm_validates_live_state_without_discarding_an_existing_segment() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        assert_eq!(service.snapshot().unwrap().audio_capture.state, "idle");
        assert!(service.arm_audio_capture().is_err());
        {
            let mut shared = service.shared.lock().unwrap();
            shared.settings.enabled = true;
        }
        assert!(service.arm_audio_capture().is_err());
        {
            let mut shared = service.shared.lock().unwrap();
            shared.runtime.connection_state = "connected";
            shared.settings.voice_enabled = false;
        }
        assert!(service.arm_audio_capture().is_err());
        service.shared.lock().unwrap().settings.voice_enabled = true;
        assert_eq!(
            service.arm_audio_capture().unwrap().audio_capture.state,
            "armed"
        );
        {
            let mut shared = service.shared.lock().unwrap();
            shared.audio_capture.start(1);
            shared.audio_capture.push(1, &[1, 2]);
            shared.runtime.voice_state = "receiving";
        }
        assert!(service.arm_audio_capture().is_err());
        assert_eq!(service.snapshot().unwrap().audio_capture.sample_count, 2);
        assert!(service
            .save_audio_capture_with(|_| panic!("active capture must not open a save dialog"))
            .is_err());
        service.shared.lock().unwrap().audio_capture.finish(1);
        assert!(service.arm_audio_capture().is_err());
        service.shared.lock().unwrap().runtime.voice_state = "idle";
        let snapshot = service.arm_audio_capture().unwrap();
        assert_eq!(snapshot.audio_capture.state, "armed");
        assert_eq!(snapshot.audio_capture.sample_count, 0);
    }

    #[test]
    fn audio_capture_save_retries_after_cancel_or_file_failure_without_holding_shared_lock() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut shared = service.shared.lock().unwrap();
            shared.audio_capture.arm().unwrap();
            shared.audio_capture.start(1);
            shared.audio_capture.push(1, &[1, -2, 3]);
            shared.audio_capture.finish(1);
        }
        let cancelled = service
            .save_audio_capture_with(|samples| {
                assert!(service.shared.try_lock().is_ok());
                assert_eq!(samples, &[1, -2, 3]);
                Ok(None)
            })
            .unwrap();
        assert_eq!(cancelled.audio_capture.state, "ready");
        assert!(cancelled.audio_capture.saved_path.is_none());
        let invalid_path = directory.path().join("missing").join("audio.wav");
        assert!(service
            .save_audio_capture_with(|samples| {
                audio_capture::save_wav_to_path(&invalid_path, samples)
                    .map_err(|error| error.to_string())?;
                Ok(Some(invalid_path))
            })
            .is_err());
        assert_eq!(service.snapshot().unwrap().audio_capture.sample_count, 3);
        let path = directory.path().join("audio.wav");
        let saved = service
            .save_audio_capture_with(|samples| {
                audio_capture::save_wav_to_path(&path, samples)
                    .map_err(|error| error.to_string())?;
                Ok(Some(path.clone()))
            })
            .unwrap();
        assert_eq!(saved.runtime.connection_state, "disabled");
        assert_eq!(saved.audio_capture.state, "ready");
        assert_eq!(
            saved.audio_capture.saved_path,
            Some(path.to_string_lossy().into_owned())
        );
        assert_eq!(std::fs::read(&path).unwrap().len(), 50);
        let cancelled_again = service.save_audio_capture_with(|_| Ok(None)).unwrap();
        assert_eq!(
            cancelled_again.audio_capture.saved_path,
            saved.audio_capture.saved_path
        );
    }

    #[test]
    fn audio_capture_cancel_disable_and_disconnect_do_not_change_voice_output_or_persist_audio() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
        let mut settings = RemoteVoiceSettings {
            enabled: true,
            ..RemoteVoiceSettings::default()
        };
        service.update_settings(settings.clone()).unwrap();
        {
            let mut shared = service.shared.lock().unwrap();
            shared.runtime.connection_state = "connected";
            shared.runtime.last_error = Some("existing output error".to_owned());
        }
        service.arm_audio_capture().unwrap();
        {
            let mut shared = service.shared.lock().unwrap();
            shared.audio_capture.start(1);
            shared.audio_capture.push(1, &[1]);
            shared.runtime.voice_state = "receiving";
        }
        let cancelled = service.cancel_audio_capture().unwrap();
        assert_eq!(cancelled.audio_capture.state, "idle");
        assert_eq!(cancelled.runtime.voice_state, "receiving");
        assert_eq!(
            cancelled.runtime.last_error.as_deref(),
            Some("existing output error")
        );
        {
            let mut shared = service.shared.lock().unwrap();
            shared.runtime.voice_state = "idle";
        }
        service.arm_audio_capture().unwrap();
        {
            let mut shared = service.shared.lock().unwrap();
            shared.audio_capture.start(2);
            shared.audio_capture.push(2, &[1, 2]);
        }
        settings.voice_enabled = false;
        let disabled = service.update_settings(settings).unwrap();
        assert_eq!(disabled.audio_capture.state, "ready");
        assert_eq!(disabled.audio_capture.end_reason, Some("interrupted"));
        assert_eq!(disabled.audio_capture.sample_count, 2);
        assert_eq!(service.disconnect().unwrap().audio_capture.sample_count, 2);
        service.cancel_audio_capture().unwrap();
        service.shared.lock().unwrap().audio_capture.arm().unwrap();
        assert_eq!(service.disconnect().unwrap().audio_capture.state, "idle");
        assert_eq!(
            RemoteVoiceService::new(storage, KeyboardHookBroker::default())
                .snapshot()
                .unwrap()
                .audio_capture
                .state,
            "idle"
        );
    }

    #[test]
    fn settings_round_trip_and_invalid_updates_preserve_persisted_configuration() {
        let dir = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(dir.path()).unwrap());
        let service = RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
        assert!(!service.snapshot().unwrap().settings.enabled);
        let mut settings = RemoteVoiceSettings {
            device_id: Some("E85540E11A8F".to_owned()),
            ..RemoteVoiceSettings::default()
        };
        settings.button_mappings[0].action = RemoteAction::ClipboardPanel;
        service.update_settings(settings.clone()).unwrap();
        assert_eq!(
            RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default())
                .snapshot()
                .unwrap()
                .settings,
            settings
        );
        let mut invalid = settings.clone();
        invalid.button_mappings[1].button = "back".to_owned();
        assert!(service.update_settings(invalid).is_err());
        assert_eq!(service.snapshot().unwrap().settings, settings);
    }

    #[test]
    fn physical_button_catalog_hides_mute_but_preserves_legacy_mapping_and_mute_action() {
        let dir = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(dir.path()).unwrap());
        let mut settings = RemoteVoiceSettings::default();
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "volume_mute")
            .unwrap()
            .action = RemoteAction::VolumeMute;
        let persisted = serde_json::to_string(&settings).unwrap();
        storage
            .write_settings(&[(SETTINGS_KEY, &persisted)])
            .unwrap();

        let service = RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
        let snapshot = service.snapshot().unwrap();
        assert_eq!(snapshot.buttons.len(), 12);
        assert!(snapshot
            .buttons
            .iter()
            .all(|button| button.id != "volume_mute"));
        assert!(snapshot
            .actions
            .iter()
            .any(|action| action.id == "volume_mute"));
        assert_eq!(snapshot.settings.button_mappings.len(), 13);
        assert_eq!(snapshot.settings, settings);
        assert_eq!(
            storage.read_setting(SETTINGS_KEY).unwrap(),
            Some(persisted.clone())
        );

        assert_eq!(
            service.update_settings(snapshot.settings).unwrap().settings,
            settings
        );
        assert_eq!(storage.read_setting(SETTINGS_KEY).unwrap(), Some(persisted));
        assert_eq!(
            RemoteVoiceService::new(storage, KeyboardHookBroker::default())
                .snapshot()
                .unwrap()
                .settings,
            settings
        );
    }

    #[test]
    fn corrupt_settings_disable_module_without_overwriting_source_or_failing_toolbox() {
        let dir = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(dir.path()).unwrap());
        storage
            .write_settings(&[(SETTINGS_KEY, "{broken")])
            .unwrap();
        let service = RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
        assert!(service.snapshot().is_err());
        assert!(service
            .update_settings(RemoteVoiceSettings::default())
            .is_err());
        assert_eq!(
            storage.read_setting(SETTINGS_KEY).unwrap().as_deref(),
            Some("{broken")
        );
        assert!(service.connect().is_err());
        service.shutdown().unwrap();
        service.shutdown().unwrap();
        storage.write_settings(&[(SETTINGS_KEY, "{}")]).unwrap();
        assert!(service.snapshot().is_ok());
    }

    #[test]
    fn addresses_gain_and_mapping_boundaries_are_validated_at_entry() {
        assert_eq!(parse_address("e85540e11a8f").unwrap(), 0xE85540E11A8F);
        assert!(parse_address("E8:55:40:E1:1A:8F").is_err());
        let mut settings = RemoteVoiceSettings {
            gain_db: f32::NAN,
            ..RemoteVoiceSettings::default()
        };
        assert!(validate_settings(&settings).is_err());
        settings.gain_db = 24.0;
        assert!(validate_settings(&settings).is_ok());
    }

    #[test]
    fn legacy_settings_preserve_mappings_and_default_shutdown_duration_to_three_seconds() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let mut settings = RemoteVoiceSettings::default();
        settings.button_mappings[0].action = RemoteAction::ClipboardPanel;
        let mut legacy = serde_json::to_value(&settings).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("shutdownHoldSeconds");
        legacy
            .as_object_mut()
            .unwrap()
            .remove("enhancedButtonsEnabled");
        storage
            .write_settings(&[(SETTINGS_KEY, &legacy.to_string())])
            .unwrap();
        let loaded = RemoteVoiceService::new(storage, KeyboardHookBroker::default())
            .snapshot()
            .unwrap()
            .settings;
        assert_eq!(loaded.shutdown_hold_seconds, 3);
        assert!(!loaded.enhanced_buttons_enabled);
        assert_eq!(loaded.button_mappings, settings.button_mappings);
    }

    #[test]
    fn shutdown_duration_and_native_button_restrictions_are_validated_before_persistence() {
        let mut settings = RemoteVoiceSettings {
            shutdown_hold_seconds: 1,
            ..RemoteVoiceSettings::default()
        };
        assert!(validate_settings(&settings).is_err());
        settings.shutdown_hold_seconds = 10;
        assert!(validate_settings(&settings).is_ok());
        settings.shutdown_hold_seconds = 11;
        assert!(validate_settings(&settings).is_err());
        settings.shutdown_hold_seconds = 3;
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "power")
            .unwrap()
            .action = RemoteAction::ShutdownHold;
        for enhanced in [false, true] {
            settings.enhanced_buttons_enabled = enhanced;
            assert!(validate_settings(&settings)
                .unwrap_err()
                .contains("尚未开放"));
        }
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "power")
            .unwrap()
            .action = RemoteAction::None;
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "volume_up")
            .unwrap()
            .action = RemoteAction::VolumeDown;
        assert!(validate_settings(&settings).is_err());
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "volume_up")
            .unwrap()
            .action = RemoteAction::VolumeUp;
        assert!(validate_settings(&settings).is_ok());
    }

    #[test]
    fn live_configuration_preserves_connection_and_device_changes_reconnect() {
        let previous = RemoteVoiceSettings {
            enabled: true,
            device_id: Some("E85540E11A8F".to_owned()),
            ..RemoteVoiceSettings::default()
        };
        let mut next = previous.clone();
        next.gain_db = 6.0;
        next.button_mappings[0].action = RemoteAction::Screenshot;
        assert_eq!(
            configuration_transition(&previous, &next, true),
            ConfigurationTransition::Live
        );
        next.device_id = Some("E85540E11A80".to_owned());
        assert_eq!(
            configuration_transition(&previous, &next, true),
            ConfigurationTransition::Reconnect
        );
        next.enabled = false;
        assert_eq!(
            configuration_transition(&previous, &next, true),
            ConfigurationTransition::Stop
        );
    }

    #[test]
    fn enabling_voice_reconnects_an_active_listener_and_disabling_voice_keeps_buttons_live() {
        let mut previous = RemoteVoiceSettings {
            enabled: true,
            voice_enabled: false,
            device_id: Some("E85540E11A8F".to_owned()),
            ..RemoteVoiceSettings::default()
        };
        let mut next = previous.clone();
        next.voice_enabled = true;
        assert_eq!(
            configuration_transition(&previous, &next, true),
            ConfigurationTransition::Reconnect
        );
        assert_eq!(
            configuration_transition(&previous, &next, false),
            ConfigurationTransition::Live
        );
        previous.voice_enabled = true;
        next.voice_enabled = false;
        assert_eq!(
            configuration_transition(&previous, &next, true),
            ConfigurationTransition::Live
        );
    }

    #[test]
    fn enhanced_button_setting_defaults_off_and_restarts_active_button_lifecycle_on_either_change()
    {
        let mut previous = RemoteVoiceSettings {
            enabled: true,
            device_id: Some("E85540E11A8F".to_owned()),
            ..RemoteVoiceSettings::default()
        };
        assert!(!previous.enhanced_buttons_enabled);
        for enabled in [true, false] {
            let mut next = previous.clone();
            next.enhanced_buttons_enabled = enabled;
            assert_eq!(
                configuration_transition(&previous, &next, true),
                ConfigurationTransition::Reconnect
            );
            assert_eq!(
                configuration_transition(&previous, &next, false),
                ConfigurationTransition::Live
            );
            previous = next;
        }
        let snapshot = ReportCaptureSnapshot {
            component_loaded: true,
            ..ReportCaptureSnapshot::default()
        };
        assert_eq!(snapshot.state, "disabled");
        assert!(snapshot.component_loaded);
    }

    #[test]
    fn enabling_idle_remote_module_returns_disconnected_and_persists_the_enabled_setting() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(Arc::clone(&storage), KeyboardHookBroker::default());
        assert_eq!(
            service.snapshot().unwrap().runtime.connection_state,
            "disabled"
        );
        let mut settings = service.snapshot().unwrap().settings;
        settings.enabled = true;
        let enabled = service.update_settings(settings.clone()).unwrap();
        assert!(enabled.settings.enabled);
        assert_eq!(enabled.runtime.connection_state, "disconnected");
        assert!(service.worker.lock().unwrap().is_none());
        assert_eq!(
            RemoteVoiceService::new(storage, KeyboardHookBroker::default())
                .snapshot()
                .unwrap()
                .runtime
                .connection_state,
            "disconnected"
        );
        settings.enabled = false;
        let disabled = service.update_settings(settings).unwrap();
        assert!(!disabled.settings.enabled);
        assert_eq!(disabled.runtime.connection_state, "disabled");
    }

    #[test]
    fn updating_gain_and_buttons_keeps_actual_worker_alive_while_disabling_joins_it() {
        let directory = tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        let mut settings = RemoteVoiceSettings {
            enabled: true,
            device_id: Some("E85540E11A8F".to_owned()),
            ..RemoteVoiceSettings::default()
        };
        service.update_settings(settings.clone()).unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stopped);
        let thread = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        *service.worker.lock().unwrap() = Some(Worker {
            stop: Arc::clone(&stopped),
            thread,
        });
        service.shared.lock().unwrap().runtime.connection_state = "connected";
        service.shared.lock().unwrap().runtime.shutdown_state = "holding";
        settings.gain_db = 12.0;
        settings.button_mappings[0].action = RemoteAction::QrConvert;
        let snapshot = service.update_settings(settings.clone()).unwrap();
        assert_eq!(snapshot.runtime.connection_state, "connected");
        assert!(!stopped.load(Ordering::Acquire));
        assert!(!service
            .worker
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .thread
            .is_finished());
        settings.enabled = false;
        service.update_settings(settings).unwrap();
        assert!(stopped.load(Ordering::Acquire));
        assert!(service.worker.lock().unwrap().is_none());
        assert_eq!(
            service.snapshot().unwrap().runtime.shutdown_state,
            "cancelled"
        );
    }
}
