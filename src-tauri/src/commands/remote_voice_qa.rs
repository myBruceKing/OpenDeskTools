use std::sync::{Mutex, OnceLock};

use crate::infrastructure::application::ApplicationRuntime;
use crate::infrastructure::remote_voice::{
    AudioOutput, RemoteDevice, RemoteVoiceSettings, RemoteVoiceSnapshot,
};

static STATE: OnceLock<Mutex<Option<RemoteVoiceSnapshot>>> = OnceLock::new();

pub(super) enum Operation<'a> {
    Snapshot,
    Refresh,
    Update(&'a RemoteVoiceSettings),
    Connect,
    Disconnect,
}

// The CLI mode is debug-only. Fixture operations never touch BLE, audio, or saved settings.
pub(super) fn intercept(
    runtime: &ApplicationRuntime,
    operation: Operation<'_>,
) -> Option<Result<RemoteVoiceSnapshot, String>> {
    let mode = std::env::args().find_map(|arg| {
        arg.strip_prefix("--qa-remote-voice-fixture=")
            .map(str::to_owned)
    })?;
    if matches!(operation, Operation::Snapshot | Operation::Refresh) {
        if mode == "read-error" {
            return Some(Err(
                "QA 读取失败：遥控器设置暂不可用；请重试，原配置保持不变。".to_owned(),
            ));
        }
        if mode == "loading" {
            std::thread::sleep(std::time::Duration::from_secs(15));
        }
    }
    Some(with_fixture(runtime, &mode, operation))
}

fn with_fixture(
    runtime: &ApplicationRuntime,
    mode: &str,
    operation: Operation<'_>,
) -> Result<RemoteVoiceSnapshot, String> {
    let mut state = STATE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map_err(|_| "遥控器 QA 状态锁不可用。".to_owned())?;
    if state.is_none() {
        *state = Some(build_fixture(runtime.remote_voice().snapshot()?, mode));
    }
    let snapshot = state.as_mut().expect("fixture initialized above");
    apply_operation(snapshot, mode, operation);
    Ok(snapshot.clone())
}

fn build_fixture(mut snapshot: RemoteVoiceSnapshot, mode: &str) -> RemoteVoiceSnapshot {
    snapshot.settings = RemoteVoiceSettings::default();
    snapshot.runtime.last_error = None;
    snapshot.runtime.action_error = None;
    snapshot.runtime.input_state = "idle";
    snapshot.runtime.connection_state = "disabled";
    snapshot.runtime.voice_state = "idle";
    snapshot.runtime.audio_samples = 0;
    snapshot.runtime.shutdown_state = "idle";
    snapshot.runtime.device_name = None;
    snapshot.devices.clear();
    snapshot.audio_outputs.clear();
    snapshot.audio_route_message = "QA 场景：未选择虚拟音频线路，实际设备不会被操作。".to_owned();
    if matches!(mode, "empty" | "loading") {
        return snapshot;
    }

    let name = if mode == "long-text" {
        "QA 小米蓝牙语音遥控器：用于默认、最小与最大窗口布局验收的最长合理设备名称（测试设备）"
    } else {
        "QA 小米蓝牙语音遥控器"
    };
    snapshot.devices.push(RemoteDevice {
        id: "112233445566".to_owned(),
        name: name.to_owned(),
        address: "11:22:33:44:55:66".to_owned(),
    });
    snapshot.settings.enabled = true;
    snapshot.settings.device_id = Some("112233445566".to_owned());
    snapshot.runtime.connection_state = "disconnected";
    if matches!(mode, "long-text" | "receiving") {
        snapshot.audio_outputs.push(AudioOutput {
            id: "qa-virtual-output".to_owned(),
            name: "QA 虚拟音频播放端点：多通道设备与非常长的驱动说明（只用于界面压力验收）"
                .to_owned(),
            is_virtual_cable: true,
        });
        snapshot.settings.audio_output_id = Some("qa-virtual-output".to_owned());
        snapshot.audio_route_message = "QA 场景：虚拟线路已选；请先切换到微信输入法并选择相应录音端，采样计数不能代替目标窗口输入验证。".to_owned();
    }
    if matches!(mode, "long-text" | "connect-error") {
        snapshot.runtime.connection_state = "error";
        snapshot.runtime.last_error = Some("QA 连接错误：设备当前不可用，可能处于休眠或已离开蓝牙范围。请唤醒遥控器后刷新并重新连接；原设置已保留。此长文用于检查窄窗口换行、卡片边界与下方操作是否完整可读。".to_owned());
    }
    if mode == "receiving" {
        snapshot.runtime.connection_state = "connected";
        snapshot.runtime.voice_state = "receiving";
        snapshot.runtime.device_name = Some(name.to_owned());
        snapshot.runtime.audio_samples = 160_000;
        snapshot.runtime.input_state = "unconfirmed";
        snapshot.runtime.last_button = Some("volume_down".to_owned());
    }
    snapshot
}

fn apply_operation(snapshot: &mut RemoteVoiceSnapshot, mode: &str, operation: Operation<'_>) {
    match operation {
        Operation::Snapshot | Operation::Refresh => {}
        Operation::Update(settings) => {
            snapshot.settings = settings.clone();
            if !settings.voice_enabled {
                snapshot.runtime.voice_state = "idle";
                snapshot.runtime.input_state = "idle";
            }
            if !settings.enabled {
                snapshot.runtime.connection_state = "disabled";
                snapshot.runtime.voice_state = "idle";
                snapshot.runtime.input_state = "idle";
                snapshot.runtime.shutdown_state = "cancelled";
            } else if snapshot.runtime.connection_state == "disabled" {
                snapshot.runtime.connection_state = "disconnected";
            }
        }
        Operation::Connect => {
            snapshot.runtime.connection_state = if mode == "connect-error" {
                "error"
            } else if !snapshot.settings.voice_enabled {
                "listening"
            } else {
                "connected"
            };
            if mode != "connect-error" {
                snapshot.runtime.last_error = None;
            }
        }
        Operation::Disconnect => {
            snapshot.runtime.connection_state = if snapshot.settings.enabled {
                "disconnected"
            } else {
                "disabled"
            };
            snapshot.runtime.voice_state = "idle";
            snapshot.runtime.input_state = "idle";
            snapshot.runtime.shutdown_state = "cancelled";
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::remote_voice::RemoteAction;

    #[test]
    fn fixture_settings_and_disconnect_preserve_user_selections() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = ApplicationRuntime::from_app_data_dir(dir.path().to_path_buf()).unwrap();
        let mut snapshot = build_fixture(runtime.remote_voice().snapshot().unwrap(), "receiving");
        let mut settings = snapshot.settings.clone();
        settings.gain_db = 12.0;
        settings.button_mappings[0].action = RemoteAction::Screenshot;
        apply_operation(&mut snapshot, "receiving", Operation::Update(&settings));
        assert_eq!(snapshot.runtime.connection_state, "connected");
        assert_eq!(snapshot.settings, settings);
        apply_operation(&mut snapshot, "receiving", Operation::Disconnect);
        assert_eq!(snapshot.runtime.voice_state, "idle");
        assert_eq!(snapshot.settings, settings);
    }
}
