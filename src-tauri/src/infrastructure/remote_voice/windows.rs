use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::infrastructure::keyboard_hook::{
    KeyboardHookBroker, RemoteVendorButtonLease, RemoteVoiceF5Gate,
};
use sayall_atvv::{AtvvCommand, AtvvVoicePipeline, PipelineOutput};
use windows::core::{RuntimeType, GUID, HSTRING, PCWSTR};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue,
    GattCommunicationStatus, GattDeviceService, GattSession, GattValueChangedEventArgs,
};
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows_future::{AsyncStatus, IAsyncOperation};

use super::button_worker::{ButtonInput, ButtonInputSource};
use super::{
    parse_address, AudioOutput, RemoteDevice, RemoteEvent, RemoteEventSink, RemoteVoiceSettings,
    SharedState,
};

mod audio_processing;
mod raw_input;
mod report_capture;

const SERVICE: GUID = GUID::from_u128(0xab5e00015a214f05bc7daf01f617b664);
const TRANSMIT: GUID = GUID::from_u128(0xab5e00025a214f05bc7daf01f617b664);
const AUDIO: GUID = GUID::from_u128(0xab5e00035a214f05bc7daf01f617b664);
const CONTROL: GUID = GUID::from_u128(0xab5e00045a214f05bc7daf01f617b664);
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254edf1c4efd802067d146a850e0),
    pid: 14,
};

struct Apartment;
impl Apartment {
    fn initialize() -> Result<Self, String> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(api)?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub(super) fn enumerate() -> Result<(Vec<RemoteDevice>, Vec<AudioOutput>), String> {
    let _apartment = Apartment::initialize()?;
    let stop = AtomicBool::new(false);
    let selector = BluetoothLEDevice::GetDeviceSelectorFromPairingState(true).map_err(api)?;
    let paired = wait(
        DeviceInformation::FindAllAsyncAqsFilter(&selector).map_err(api)?,
        &stop,
    )?;
    let mut remotes = Vec::new();
    for index in 0..paired.Size().map_err(api)? {
        let entry = paired.GetAt(index).map_err(api)?;
        let name = entry.Name().map_err(api)?.to_string();
        let lower = name.to_ascii_lowercase();
        if !(lower.starts_with("rc00") || lower.contains("xiaomi") || name.contains("小米")) {
            continue;
        }
        let id = entry.Id().map_err(api)?.to_string();
        if let Some(address) = address_from_device_id(&id) {
            remotes.push(RemoteDevice {
                id: address.to_ascii_uppercase(),
                name,
                address: address.to_ascii_uppercase(),
            });
        }
    }
    Ok((remotes, enumerate_audio()?))
}

fn address_from_device_id(id: &str) -> Option<String> {
    let tail = id.rsplit(['-', '_']).next()?.replace(':', "");
    parse_address(&tail).ok()?;
    Some(tail)
}

fn audio_enumerator() -> Result<IMMDeviceEnumerator, String> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(api)
}

fn enumerate_audio() -> Result<Vec<AudioOutput>, String> {
    let enumerator = audio_enumerator()?;
    let devices =
        unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.map_err(api)?;
    let mut outputs = Vec::new();
    for index in 0..unsafe { devices.GetCount() }.map_err(api)? {
        let device = unsafe { devices.Item(index) }.map_err(api)?;
        let id = unsafe { device.GetId() }.map_err(api)?;
        let id_string = unsafe { id.to_string() }.map_err(api);
        unsafe { CoTaskMemFree(Some(id.0.cast())) };
        let store = unsafe { device.OpenPropertyStore(STGM_READ) }.map_err(api)?;
        let mut value = unsafe { store.GetValue(&FRIENDLY_NAME) }.map_err(api)?;
        let name = unsafe { PropVariantToStringAlloc(&value) }.map_err(api);
        let name = match name {
            Ok(name) => {
                let string = unsafe { name.to_string() }.map_err(api);
                unsafe { CoTaskMemFree(Some(name.0.cast())) };
                string
            }
            Err(error) => Err(error),
        };
        let _ = unsafe { PropVariantClear(&mut value) };
        let name = name?;
        let lower = name.to_ascii_lowercase();
        outputs.push(AudioOutput {
            id: id_string?,
            is_virtual_cable: lower.contains("cable")
                || lower.contains("virtual")
                || name.contains("虚拟"),
            name,
        });
    }
    Ok(outputs)
}

#[derive(Debug)]
enum VoiceFailure {
    Retryable(String),
    Permanent(String),
}

impl From<String> for VoiceFailure {
    fn from(error: String) -> Self {
        Self::Permanent(error)
    }
}

impl From<VoiceFailure> for String {
    fn from(error: VoiceFailure) -> Self {
        match error {
            VoiceFailure::Retryable(message) | VoiceFailure::Permanent(message) => message,
        }
    }
}

fn bluetooth_error(error: windows::core::Error) -> VoiceFailure {
    let transient = matches!(
        error.code().0 as u32,
        0x80004003
            | 0x80004004
            | 0x80000013
            | 0x80070015
            | 0x80070079
            | 0x80070102
            | 0x80070422
            | 0x80070426
            | 0x8007048f
            | 0x80070490
            | 0x800705b4
            | 0x800706ba
            | 0x80010108
            | 0x8007139f
    );
    let message = format!("蓝牙操作失败：{error}");
    if transient {
        VoiceFailure::Retryable(message)
    } else {
        VoiceFailure::Permanent(message)
    }
}

fn wait<T: RuntimeType + 'static>(
    operation: IAsyncOperation<T>,
    stop: &AtomicBool,
) -> Result<T, VoiceFailure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match operation.Status().map_err(bluetooth_error)? {
            AsyncStatus::Completed => return operation.GetResults().map_err(bluetooth_error),
            AsyncStatus::Error => {
                return Err(bluetooth_error(windows::core::Error::from_hresult(
                    operation.ErrorCode().map_err(bluetooth_error)?,
                )))
            }
            AsyncStatus::Canceled => {
                return Err(if stop.load(Ordering::Acquire) {
                    VoiceFailure::Permanent("蓝牙操作已取消。".to_owned())
                } else {
                    VoiceFailure::Retryable("Windows 蓝牙操作被取消，等待重新连接。".to_owned())
                })
            }
            _ => {}
        }
        if stop.load(Ordering::Acquire) {
            let _ = operation.Cancel();
            return Err(VoiceFailure::Permanent("蓝牙操作已取消。".to_owned()));
        }
        if Instant::now() >= deadline {
            let _ = operation.Cancel();
            return Err(VoiceFailure::Retryable(
                "蓝牙操作超时，请唤醒遥控器。".to_owned(),
            ));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn require_success(status: GattCommunicationStatus) -> Result<(), VoiceFailure> {
    if status == GattCommunicationStatus::Success {
        Ok(())
    } else {
        let message = format!(
            "蓝牙 GATT 通信未完成（状态 {}），请唤醒设备后重连。",
            status.0
        );
        Err(if status == GattCommunicationStatus::Unreachable {
            VoiceFailure::Retryable(message)
        } else {
            VoiceFailure::Permanent(message)
        })
    }
}

// WinRT COM reference release does not replace the explicit Close required on
// failed service discovery/characteristic setup, before Connection exists.
struct CloseOnDrop<T> {
    value: T,
    close: fn(&T),
}

impl<T> std::ops::Deref for CloseOnDrop<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> Drop for CloseOnDrop<T> {
    fn drop(&mut self) {
        (self.close)(&self.value);
    }
}

enum Message {
    Control(Vec<u8>),
    VoiceFilterError(String),
}

struct Subscription {
    characteristic: GattCharacteristic,
    token: i64,
}
impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.characteristic.RemoveValueChanged(self.token);
    }
}

struct Connection {
    _service: CloseOnDrop<GattDeviceService>,
    _session: CloseOnDrop<GattSession>,
    device: CloseOnDrop<BluetoothLEDevice>,
    transmit: GattCharacteristic,
    subscriptions: Vec<Subscription>,
}

impl Connection {
    fn open(
        settings: &RemoteVoiceSettings,
        stop: &AtomicBool,
        controls: mpsc::Sender<Message>,
        audio: mpsc::SyncSender<Vec<u8>>,
        overflow: Arc<AtomicBool>,
        voice_f5: Arc<RemoteVoiceF5Gate>,
        keyboard_hook: KeyboardHookBroker,
    ) -> Result<Self, VoiceFailure> {
        let address = parse_address(
            settings
                .device_id
                .as_deref()
                .expect("validated connection settings"),
        )?;
        let device = CloseOnDrop {
            value: wait(
                BluetoothLEDevice::FromBluetoothAddressAsync(address).map_err(bluetooth_error)?,
                stop,
            )?,
            close: |device| {
                let _ = device.Close();
            },
        };
        let session = CloseOnDrop {
            value: wait(
                GattSession::FromDeviceIdAsync(
                    &device.BluetoothDeviceId().map_err(bluetooth_error)?,
                )
                .map_err(bluetooth_error)?,
                stop,
            )?,
            close: |session| {
                let _ = session.SetMaintainConnection(false);
                let _ = session.Close();
            },
        };
        if session.CanMaintainConnection().map_err(bluetooth_error)? {
            session
                .SetMaintainConnection(true)
                .map_err(bluetooth_error)?;
        }
        let found = wait(
            device
                .GetGattServicesForUuidWithCacheModeAsync(SERVICE, BluetoothCacheMode::Uncached)
                .map_err(bluetooth_error)?,
            stop,
        )?;
        require_success(found.Status().map_err(bluetooth_error)?)?;
        let services = found.Services().map_err(bluetooth_error)?;
        if services.Size().map_err(bluetooth_error)? == 0 {
            return Err(VoiceFailure::Permanent(
                "此设备没有 ATVV 语音服务。".to_owned(),
            ));
        }
        let service = CloseOnDrop {
            value: services.GetAt(0).map_err(bluetooth_error)?,
            close: |service| {
                let _ = service.Close();
            },
        };
        let transmit = characteristic(&service, TRANSMIT, stop)?;
        let control = characteristic(&service, CONTROL, stop)?;
        let audio_characteristic = characteristic(&service, AUDIO, stop)?;
        let mut connection = Self {
            device,
            _service: service,
            _session: session,
            transmit,
            subscriptions: Vec::new(),
        };
        let control_handler =
            TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(
                move |_, args| {
                    if let Some(args) = args.as_ref() {
                        if let Ok(bytes) = read_notification(args) {
                            if let Some(opcode) = bytes.first() {
                                if voice_f5.observe_atvv_control(*opcode) {
                                    if let Err(error) =
                                        keyboard_hook.request_remote_voice_f5_refresh()
                                    {
                                        voice_f5.set_enabled(false);
                                        let _ = controls.send(Message::VoiceFilterError(format!(
                                            "语音键过滤刷新失败，请重新连接：{error}"
                                        )));
                                    }
                                }
                            }
                            let _ = controls.send(Message::Control(bytes));
                        }
                    }
                    Ok(())
                },
            );
        let audio_handler = TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(
            move |_, args| {
                if let Some(args) = args.as_ref() {
                    if let Ok(bytes) = read_notification(args) {
                        if audio.try_send(bytes).is_err() {
                            overflow.store(true, Ordering::Release);
                        }
                    }
                }
                Ok(())
            },
        );
        connection.subscribe(control, control_handler, stop)?;
        connection.subscribe(audio_characteristic, audio_handler, stop)?;
        connection.write(microphone_capabilities(), stop)?;
        Ok(connection)
    }

    fn subscribe(
        &mut self,
        characteristic: GattCharacteristic,
        handler: TypedEventHandler<GattCharacteristic, GattValueChangedEventArgs>,
        stop: &AtomicBool,
    ) -> Result<(), VoiceFailure> {
        let token = characteristic
            .ValueChanged(&handler)
            .map_err(bluetooth_error)?;
        self.subscriptions.push(Subscription {
            characteristic: characteristic.clone(),
            token,
        });
        let status = wait(
            characteristic
                .WriteClientCharacteristicConfigurationDescriptorAsync(
                    GattClientCharacteristicConfigurationDescriptorValue::Notify,
                )
                .map_err(bluetooth_error)?,
            stop,
        )?;
        require_success(status)
    }

    fn write(&self, command: AtvvCommand, stop: &AtomicBool) -> Result<(), VoiceFailure> {
        let Some(bytes) = command.encode() else {
            return Ok(());
        };
        let writer = DataWriter::new().map_err(bluetooth_error)?;
        writer.WriteBytes(&bytes).map_err(bluetooth_error)?;
        let buffer = writer.DetachBuffer().map_err(bluetooth_error)?;
        require_success(wait(
            self.transmit
                .WriteValueAsync(&buffer)
                .map_err(bluetooth_error)?,
            stop,
        )?)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.subscriptions.clear();
    }
}

fn characteristic(
    service: &GattDeviceService,
    uuid: GUID,
    stop: &AtomicBool,
) -> Result<GattCharacteristic, VoiceFailure> {
    let found = wait(
        service
            .GetCharacteristicsForUuidAsync(uuid)
            .map_err(bluetooth_error)?,
        stop,
    )?;
    require_success(found.Status().map_err(bluetooth_error)?)?;
    found
        .Characteristics()
        .map_err(bluetooth_error)?
        .GetAt(0)
        .map_err(bluetooth_error)
}

fn read_notification(args: &GattValueChangedEventArgs) -> windows::core::Result<Vec<u8>> {
    let reader = DataReader::FromBuffer(&args.CharacteristicValue()?)?;
    let mut bytes = vec![0; reader.UnconsumedBufferLength()? as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

pub(super) fn run(
    settings: RemoteVoiceSettings,
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    sink: RemoteEventSink,
    keyboard_hook: KeyboardHookBroker,
    data_root: std::path::PathBuf,
) -> Result<(), String> {
    let address = parse_address(
        settings
            .device_id
            .as_deref()
            .expect("validated connection settings"),
    )?;
    let (gate, filter_error) = match keyboard_hook.prepare_remote_voice_f5() {
        Ok(gate) => (gate, None),
        Err(error) => (
            Arc::new(RemoteVoiceF5Gate::default()),
            Some(format!("语音键过滤不可用，基础按键可继续使用：{error}")),
        ),
    };
    let _filter = VoiceF5Lease(Arc::clone(&gate));
    gate.set_enabled(
        settings.voice_enabled && settings.audio_output_id.is_some() && filter_error.is_none(),
    );
    let (button_sender, button_receiver) = mpsc::channel();
    let _input = raw_input::Listener::start(address, button_sender.clone(), Arc::clone(&gate))?;
    let vendor_sender = button_sender.clone();
    let vendor_lease = match keyboard_hook.register_remote_vendor_buttons(move |button, pressed| {
        let _ = vendor_sender.send(ButtonInput::Edge {
            source: ButtonInputSource::VendorHook,
            button: button.as_str(),
            pressed,
            native_action: None,
        });
    }) {
        Ok(lease) => Some(lease),
        Err(error) => {
            if let Ok(mut state) = shared.lock() {
                state.runtime.action_error = Some(format!(
                    "厂商按键监听不可用，音量和返回键可能无法响应；其他按键和语音继续运行：{error}"
                ));
            }
            let _ = sink(RemoteEvent::Changed);
            None
        }
    };
    let connection_probe: Arc<Mutex<Result<BluetoothLEDevice, String>>> =
        Arc::new(Mutex::new(Err("连接状态尚未初始化。".to_owned())));
    let probe_for_buttons = Arc::clone(&connection_probe);
    let probe_shared = Arc::clone(&shared);
    let button_shared = Arc::clone(&shared);
    let button_sink = Arc::clone(&sink);
    let buttons_stop = Arc::clone(&stop);
    let thread_stop = Arc::clone(&buttons_stop);
    let button_thread = std::thread::Builder::new()
        .name("remote-button-actions".to_owned())
        .spawn(move || {
            let apartment = Apartment::initialize();
            let mut last_probe_retry: Option<Instant> = None;
            let probe_stop = Arc::clone(&thread_stop);
            super::button_worker::run(
                button_shared,
                thread_stop,
                button_sink,
                button_receiver,
                move || {
                    apartment.as_ref().map_err(|error| error.clone())?;
                    let current = {
                        let probe = probe_for_buttons.lock().map_err(super::lock_error)?;
                        probe
                            .as_ref()
                            .map_err(|error| error.clone())
                            .and_then(|device| {
                                Ok(device.ConnectionStatus().map_err(api)?
                                    == BluetoothConnectionStatus::Connected)
                            })
                    };
                    if current.is_ok() {
                        return current;
                    }
                    // When voice is disabled, run_voice_lifecycle does not
                    // refresh connection_probe. Lazily rebuild the BLE device
                    // probe here so button holds and window-move recover after
                    // a transient startup failure or Bluetooth reconnect.
                    let voice_enabled = probe_shared
                        .lock()
                        .is_ok_and(|state| state.settings.voice_enabled);
                    if voice_enabled
                        || last_probe_retry.is_some_and(|at| at.elapsed() < Duration::from_secs(1))
                    {
                        return current;
                    }
                    last_probe_retry = Some(Instant::now());
                    let refreshed = BluetoothLEDevice::FromBluetoothAddressAsync(address)
                        .map_err(api)
                        .and_then(|operation| wait(operation, &probe_stop).map_err(String::from));
                    let status = refreshed.as_ref().map_err(Clone::clone).and_then(|device| {
                        Ok(device.ConnectionStatus().map_err(api)?
                            == BluetoothConnectionStatus::Connected)
                    });
                    if let Ok(mut probe) = probe_for_buttons.lock() {
                        if let Ok(old) = std::mem::replace(&mut *probe, refreshed) {
                            let _ = old.Close();
                        }
                    }
                    status
                },
            );
        })
        .map_err(|error| format!("遥控器动作线程启动失败：{error}"))?;
    let report_capture = if settings.enhanced_buttons_enabled {
        match report_capture::ReportCapture::start(
            address,
            data_root,
            Arc::clone(&shared),
            Arc::clone(&sink),
            button_sender,
            Arc::clone(&gate),
        ) {
            Ok(capture) => Some(capture),
            Err(error) => {
                if let Ok(mut state) = shared.lock() {
                    state.report_capture.state = "error";
                    state.report_capture.error = Some(error);
                }
                let _ = sink(RemoteEvent::Changed);
                None
            }
        }
    } else {
        if let Ok(mut state) = shared.lock() {
            state.report_capture.state = "disabled";
            state.report_capture.error = None;
        }
        None
    };
    let _buttons = ButtonWorker {
        report_capture,
        vendor_lease,
        stop: buttons_stop,
        thread: Some(button_thread),
    };
    publish_listening(&shared, &sink);
    let apartment = Apartment::initialize();
    if !settings.voice_enabled {
        let probe = apartment.as_ref().map_err(Clone::clone).and_then(|_| {
            BluetoothLEDevice::FromBluetoothAddressAsync(address)
                .map_err(api)
                .and_then(|operation| wait(operation, &stop).map_err(String::from))
        });
        *connection_probe.lock().map_err(super::lock_error)? = probe;
    }
    run_voice_lifecycle(
        &gate,
        &shared,
        &sink,
        &stop,
        |settings| {
            apartment.as_ref().map_err(|error| error.clone())?;
            if let Ok(device) = std::mem::replace(
                &mut *connection_probe.lock().map_err(super::lock_error)?,
                Err("正在重新获取遥控器连接状态。".to_owned()),
            ) {
                let _ = device.Close();
            }
            let probe = BluetoothLEDevice::FromBluetoothAddressAsync(address)
                .map_err(bluetooth_error)
                .and_then(|operation| wait(operation, &stop));
            match probe {
                Ok(device) => *connection_probe.lock().map_err(super::lock_error)? = Ok(device),
                Err(error) => {
                    *connection_probe.lock().map_err(super::lock_error)? =
                        Err(format!("{error:?}"));
                    return Err(error);
                }
            }
            run_voice(
                settings,
                Arc::clone(&shared),
                Arc::clone(&stop),
                Arc::clone(&sink),
                keyboard_hook.clone(),
                Arc::clone(&gate),
                filter_error.clone(),
            )
        },
        |delay| wait_voice_retry(&shared, &stop, delay),
    );
    drop(_buttons);
    if let Ok(mut probe) = connection_probe.lock() {
        if let Ok(device) = std::mem::replace(&mut *probe, Err("连接已停止。".to_owned())) {
            let _ = device.Close();
        }
    }
    Ok(())
}

struct ButtonWorker {
    report_capture: Option<report_capture::ReportCapture>,
    vendor_lease: Option<RemoteVendorButtonLease>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ButtonWorker {
    fn drop(&mut self) {
        drop(self.report_capture.take());
        drop(self.vendor_lease.take());
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn publish_voice_failure(shared: &Mutex<SharedState>, sink: &RemoteEventSink, error: &str) {
    let message = format!("语音连接未完成，按键监听继续运行：{error}");
    let mut changed = false;
    if let Ok(mut state) = shared.lock() {
        changed = state.runtime.connection_state != "listening"
            || state.runtime.voice_state != "idle"
            || state.runtime.input_state != "idle"
            || state.runtime.last_error.as_ref() != Some(&message);
        state.runtime.connection_state = "listening";
        state.runtime.voice_state = "idle";
        state.runtime.input_state = "idle";
        state.runtime.last_error = Some(message);
    }
    if changed {
        let _ = sink(RemoteEvent::Changed);
    }
}

fn publish_listening(shared: &Mutex<SharedState>, sink: &RemoteEventSink) {
    if let Ok(mut state) = shared.lock() {
        state.runtime.connection_state = "listening";
        state.runtime.voice_state = "idle";
        state.runtime.input_state = "idle";
    }
    let _ = sink(RemoteEvent::Changed);
}

fn run_voice_lifecycle(
    gate: &RemoteVoiceF5Gate,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    stop: &AtomicBool,
    mut start_voice: impl FnMut(RemoteVoiceSettings) -> Result<(), VoiceFailure>,
    mut wait_retry: impl FnMut(Duration),
) {
    let mut failures = 0usize;
    while !stop.load(Ordering::Acquire) {
        let settings = match shared.lock() {
            Ok(state) => state.settings.clone(),
            Err(_) => break,
        };
        if !settings.enabled || !settings.voice_enabled {
            if failures > 0 {
                if let Ok(mut state) = shared.lock() {
                    state.runtime.last_error = None;
                }
            }
            publish_listening(shared, sink);
            break;
        }
        let result = start_voice(settings);
        if let Ok(mut state) = shared.lock() {
            state.audio_capture.interrupt();
            if state.runtime.connection_state == "connected" {
                failures = 0;
            }
        }
        gate.set_enabled(false);
        if stop.load(Ordering::Acquire) {
            break;
        }
        if !matches!(&result, Err(VoiceFailure::Permanent(_)))
            && !shared
                .lock()
                .is_ok_and(|state| state.settings.enabled && state.settings.voice_enabled)
        {
            continue;
        }
        match result {
            Err(VoiceFailure::Retryable(error)) => {
                let delay = Duration::from_secs([2, 5, 10][failures.min(2)]);
                failures = (failures + 1).min(2);
                publish_voice_failure(
                    shared,
                    sink,
                    &format!("{error} 将在 {} 秒后自动重试。", delay.as_secs()),
                );
                wait_retry(delay);
            }
            Err(VoiceFailure::Permanent(error)) => {
                publish_voice_failure(shared, sink, &error);
                break;
            }
            Ok(()) => {
                publish_listening(shared, sink);
                break;
            }
        }
    }
    gate.set_enabled(false);
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_voice_retry(shared: &Mutex<SharedState>, stop: &AtomicBool, delay: Duration) {
    let deadline = Instant::now() + delay;
    while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
        if !shared
            .lock()
            .is_ok_and(|state| state.settings.enabled && state.settings.voice_enabled)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl RemoteVoiceSettings {
    // An output change ends the current route. Gain alone is live, and the
    // audio loop never needs to copy the button bindings.
    fn refresh_voice_route(&mut self, latest: &Self) -> bool {
        self.gain_db = latest.gain_db;
        if self.voice_enabled == latest.voice_enabled
            && self.audio_output_id == latest.audio_output_id
        {
            return false;
        }
        self.voice_enabled = latest.voice_enabled;
        self.audio_output_id.clone_from(&latest.audio_output_id);
        true
    }
}

fn run_voice(
    mut settings: RemoteVoiceSettings,
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    sink: RemoteEventSink,
    keyboard_hook: KeyboardHookBroker,
    gate: Arc<RemoteVoiceF5Gate>,
    mut filter_error: Option<String>,
) -> Result<(), VoiceFailure> {
    let mut voice = VoiceOutput::default();
    let result = (|| {
        gate.set_enabled(
            settings.voice_enabled && settings.audio_output_id.is_some() && filter_error.is_none(),
        );
        let (control_sender, control_receiver) = mpsc::channel();
        let (audio_sender, audio_receiver) = mpsc::sync_channel(512);
        let overflow = Arc::new(AtomicBool::new(false));
        let connection = Connection::open(
            &settings,
            &stop,
            control_sender.clone(),
            audio_sender,
            Arc::clone(&overflow),
            Arc::clone(&gate),
            keyboard_hook,
        )?;
        let name = connection.device.Name().map_err(api)?.to_string();
        // Keep the decoder at unity gain. Boosting before noise reduction would clip loud speech.
        let mut pipeline = AtvvVoicePipeline::default();
        let mut ready = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut last_audio = Instant::now();
        let mut last_extend = Instant::now();
        let mut last_status = Instant::now();
        let result = (|| {
            while !stop.load(Ordering::Acquire) {
                let streaming = pipeline.state() == sayall_atvv::VoiceSessionState::Streaming;
                let first_message = control_receiver.recv_timeout(super::worker_wait(streaming));
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let route_changed = {
                    let state = shared.lock().map_err(super::lock_error)?;
                    settings.refresh_voice_route(&state.settings)
                };
                gate.set_enabled(
                    settings.voice_enabled
                        && settings.audio_output_id.is_some()
                        && filter_error.is_none(),
                );
                voice.gain_db = settings.gain_db;
                if route_changed {
                    if let Err(error) = voice.finish(&stop) {
                        voice_error(&mut voice, &shared, &sink, error);
                    }
                    voice.input_observation.reset();
                    if let Ok(mut state) = shared.lock() {
                        state.runtime.input_state = "idle";
                        if !settings.voice_enabled {
                            state.runtime.voice_state = "idle";
                        }
                    }
                    if !settings.voice_enabled
                        && pipeline.state() == sayall_atvv::VoiceSessionState::Streaming
                    {
                        close_microphone(&connection, &pipeline, &stop)?;
                        pipeline.interrupt();
                        if let Ok(mut state) = shared.lock() {
                            state.runtime.voice_state = "idle";
                        }
                        let _ = sink(RemoteEvent::Changed);
                    }
                    if pipeline.state() == sayall_atvv::VoiceSessionState::Streaming {
                        if let Ok(mut state) = shared.lock() {
                            state.runtime.last_error = Some(
                                "语音路由设置已保存，请重新按语音键开始下一次会话。".to_owned(),
                            );
                        }
                        let _ = sink(RemoteEvent::Changed);
                    }
                }
                if !settings.voice_enabled {
                    return Ok(());
                }
                if overflow.swap(false, Ordering::AcqRel) {
                    return Err(VoiceFailure::Permanent(
                        "遥控器音频队列溢出，已停止语音并释放按键，请重连。".to_owned(),
                    ));
                }
                for message in
                    std::iter::once(first_message).chain(control_receiver.try_iter().map(Ok))
                {
                    match message {
                        Ok(Message::Control(bytes)) => {
                            #[cfg(debug_assertions)]
                            if matches!(bytes.first(), Some(0 | 4 | 8 | 0x0b | 0x0c)) {
                                crate::infrastructure::debug_qa::trace!(format!(
                                    "remote-voice control opcode={:?} raw_mode_or_stop_reason={:?} session={:?} pipeline={:?}",
                                    bytes.first(), bytes.get(1), bytes.get(3), pipeline.state()
                                ));
                            }
                            if bytes.first() == Some(&0)
                                && pipeline.state() == sayall_atvv::VoiceSessionState::Idle
                            {
                                continue;
                            }
                            if bytes.first() == Some(&0)
                                && pipeline.state() == sayall_atvv::VoiceSessionState::Streaming
                            {
                                // Audio and control notifications use different callbacks. Finish
                                // already queued tail audio before moving the decoder to Draining.
                                let tail_deadline = Instant::now() + Duration::from_millis(150);
                                while !stop.load(Ordering::Acquire)
                                    && Instant::now() < tail_deadline
                                {
                                    match audio_receiver.recv_timeout(Duration::from_millis(15)) {
                                        Ok(audio) => accept_audio(
                                            &mut pipeline,
                                            &mut voice,
                                            &shared,
                                            &sink,
                                            &audio,
                                        )?,
                                        Err(_) => break,
                                    }
                                }
                            }
                            let output = match pipeline.handle_control(&bytes) {
                                Ok(output) => output,
                                Err(error) => {
                                    voice_error(
                                        &mut voice,
                                        &shared,
                                        &sink,
                                        format!("ATVV 控制数据无效：{error}"),
                                    );
                                    pipeline.interrupt();
                                    if let Ok(mut state) = shared.lock() {
                                        state.audio_capture.interrupt();
                                        state.runtime.voice_state = "idle";
                                    }
                                    continue;
                                }
                            };
                            match output {
                                PipelineOutput::Ready(_) => {
                                    ready = true;
                                    publish_voice_ready(&shared, &sink, &name);
                                }
                                PipelineOutput::MicrophoneOpenRequested => {
                                    if !settings.voice_enabled {
                                        continue;
                                    }
                                    if let Some(command) =
                                        microphone_request(&pipeline, filter_error.is_none())
                                    {
                                        connection.write(command, &stop)?;
                                    }
                                }
                                PipelineOutput::StreamStarted { generation, .. } => {
                                    if !settings.voice_enabled {
                                        close_microphone(&connection, &pipeline, &stop)?;
                                        pipeline.interrupt();
                                        continue;
                                    }
                                    last_audio = Instant::now();
                                    last_extend = Instant::now();
                                    start_voice_session(
                                        generation,
                                        &mut voice,
                                        &shared,
                                        &sink,
                                        |voice| match &filter_error {
                                            Some(error) => Err(error.clone()),
                                            None => voice.start(&settings, &gate),
                                        },
                                    )?;
                                }
                                PipelineOutput::StreamStopped { generation, .. } => {
                                    pipeline
                                        .complete_drain(generation)
                                        .map_err(|e| e.to_string())?;
                                    finish_voice_output(
                                        generation, &mut voice, &shared, &sink, &gate, &stop,
                                    )?;
                                }
                                _ => {}
                            }
                        }
                        Ok(Message::VoiceFilterError(error)) => {
                            gate.set_enabled(false);
                            filter_error = Some(error.clone());
                            voice_error(&mut voice, &shared, &sink, error);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            return Err(VoiceFailure::Retryable("蓝牙通知通道已关闭。".to_owned()))
                        }
                    }
                }
                while let Ok(bytes) = audio_receiver.try_recv() {
                    // Notifications may already be queued when StreamStopped is delivered.
                    if pipeline.state() != sayall_atvv::VoiceSessionState::Streaming {
                        continue;
                    }
                    accept_audio(&mut pipeline, &mut voice, &shared, &sink, &bytes)?;
                    last_audio = Instant::now();
                }
                if let Err(error) = voice.pump() {
                    voice_error(&mut voice, &shared, &sink, error);
                }
                if voice.observe_input(gate.ime_marker_count(), false) {
                    if let Ok(mut state) = shared.lock() {
                        state.runtime.input_state = voice.input_observation.state;
                    }
                    let _ = sink(RemoteEvent::Changed);
                }
                if pipeline.state() == sayall_atvv::VoiceSessionState::Streaming {
                    if last_audio.elapsed() >= Duration::from_secs(8) {
                        return Err(VoiceFailure::Retryable(
                            "遥控器语音流已中断，已释放输入法快捷键。".to_owned(),
                        ));
                    }
                    if last_extend.elapsed() >= Duration::from_millis(2500) {
                        let caps = pipeline
                            .capabilities()
                            .expect("active pipeline has capabilities");
                        connection.write(
                            AtvvCommand::MicrophoneExtend {
                                version: caps.version,
                                session_id: pipeline
                                    .session_id()
                                    .expect("active stream has session"),
                            },
                            &stop,
                        )?;
                        last_extend = Instant::now();
                    }
                }
                if !ready && Instant::now() >= deadline {
                    return Err(VoiceFailure::Retryable(
                        "遥控器没有返回 ATVV 能力，请按一下按键唤醒。".to_owned(),
                    ));
                }
                if last_status.elapsed() >= Duration::from_secs(1) {
                    #[cfg(debug_assertions)]
                    {
                        let counts = gate.debug_snapshot();
                        let samples = shared
                            .lock()
                            .map(|state| state.runtime.audio_samples)
                            .unwrap_or(0);
                        crate::infrastructure::debug_qa::trace!(format!(
                    "remote-voice stage=periodic f5_down_swallowed={} f5_down_passed={} f5_up_swallowed={} f5_up_passed={} raw_f5_observed={} atvv_arms={} atvv_consumed={} ime_markers={} samples={} shortcut_held={} voice_state={:?}",
                    counts.down_swallowed, counts.down_passed, counts.up_swallowed, counts.up_passed, counts.raw_observed,
                    counts.atvv_arms, counts.atvv_consumed, counts.ime_markers,
                    samples, voice.shortcut.held, pipeline.state()
                ));
                    }
                    if connection
                        .device
                        .ConnectionStatus()
                        .map_err(bluetooth_error)?
                        == BluetoothConnectionStatus::Disconnected
                    {
                        return Err(VoiceFailure::Retryable(
                            "遥控器蓝牙连接已断开，请唤醒遥控器。".to_owned(),
                        ));
                    }
                    if shared
                        .lock()
                        .is_ok_and(|state| state.audio_capture.is_recording())
                    {
                        let _ = sink(RemoteEvent::Changed);
                    }
                    last_status = Instant::now();
                }
            }
            Ok(())
        })();
        result
    })();
    finish_voice_attempt(result, voice.finish(&stop))
}

fn finish_voice_attempt(
    result: Result<(), VoiceFailure>,
    cleanup: Result<(), String>,
) -> Result<(), VoiceFailure> {
    match cleanup {
        Ok(()) => result,
        Err(error) => {
            let previous = result
                .err()
                .map(String::from)
                .map(|error| format!("{error}；"))
                .unwrap_or_default();
            Err(VoiceFailure::Permanent(format!(
                "{previous}语音会话清理失败，已停止自动重试：{error}"
            )))
        }
    }
}

fn publish_voice_ready(shared: &Mutex<SharedState>, sink: &RemoteEventSink, name: &str) {
    if let Ok(mut state) = shared.lock() {
        state.runtime.connection_state = "connected";
        state.runtime.device_name = Some(name.to_owned());
        state.runtime.last_error = None;
    }
    let _ = sink(RemoteEvent::Changed);
}

struct VoiceF5Lease(Arc<RemoteVoiceF5Gate>);

fn microphone_capabilities() -> AtvvCommand {
    // RC001 firmware remains hold-to-talk for either IME shortcut mode.
    AtvvCommand::GetCapabilitiesV10 { interaction: 0x03 }
}

fn finish_voice_output(
    generation: u64,
    voice: &mut VoiceOutput,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    gate: &RemoteVoiceF5Gate,
    stop: &AtomicBool,
) -> Result<(), String> {
    shared
        .lock()
        .map_err(super::lock_error)?
        .audio_capture
        .finish(generation);
    if let Err(error) = voice.finish(stop) {
        voice_error(voice, shared, sink, error);
    }
    voice.observe_input(gate.ime_marker_count(), true);
    if let Ok(mut state) = shared.lock() {
        state.runtime.voice_state = "idle";
        state.runtime.input_state = voice.input_observation.state;
    }
    let _ = sink(RemoteEvent::Changed);
    Ok(())
}

fn microphone_request(pipeline: &AtvvVoicePipeline, can_start: bool) -> Option<AtvvCommand> {
    let caps = pipeline.capabilities()?;
    match pipeline.state() {
        sayall_atvv::VoiceSessionState::Idle if can_start => Some(AtvvCommand::MicrophoneOpen {
            version: caps.version,
            codec: caps.selected_codec,
        }),
        _ => None,
    }
}

fn close_microphone(
    connection: &Connection,
    pipeline: &AtvvVoicePipeline,
    stop: &AtomicBool,
) -> Result<(), VoiceFailure> {
    if let (Some(capabilities), Some(session_id)) = (pipeline.capabilities(), pipeline.session_id())
    {
        connection.write(
            AtvvCommand::MicrophoneClose {
                version: capabilities.version,
                session_id,
            },
            stop,
        )?;
    }
    Ok(())
}
impl Drop for VoiceF5Lease {
    fn drop(&mut self) {
        self.0.set_enabled(false);
    }
}

fn accept_audio(
    pipeline: &mut AtvvVoicePipeline,
    voice: &mut VoiceOutput,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    bytes: &[u8],
) -> Result<(), String> {
    if let PipelineOutput::Samples {
        generation,
        mut samples,
    } = pipeline
        .handle_audio(bytes)
        .map_err(|e| format!("遥控器音频解码失败：{e}"))?
    {
        voice.processor.process(&mut samples, voice.gain_db);
        let capture_completed = if let Ok(mut state) = shared.lock() {
            state.runtime.audio_samples = state
                .runtime
                .audio_samples
                .saturating_add(samples.len() as u64);
            state.audio_capture.push(generation, &samples)
        } else {
            false
        };
        if capture_completed {
            let _ = sink(RemoteEvent::Changed);
        }
        if let Err(error) = voice.push(samples) {
            voice_error(voice, shared, sink, error);
        }
    }
    Ok(())
}

fn voice_error(
    voice: &mut VoiceOutput,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    error: String,
) {
    voice.audio = None;
    voice.input_observation.reset();
    let cleanup = voice.release_shortcut();
    store_voice_error(shared, sink, error, cleanup);
}

fn store_voice_error(
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    mut error: String,
    cleanup: Result<(), String>,
) {
    if let Err(release) = cleanup {
        error.push_str(&format!("；快捷键释放失败，请松开 Ctrl/Win：{release}"));
    }
    if let Ok(mut state) = shared.lock() {
        state.runtime.last_error = Some(format!("语音输出已停止，遥控器按键继续可用：{error}"));
        state.runtime.input_state = "idle";
    }
    let _ = sink(RemoteEvent::Changed);
}

fn publish_voice_started(
    voice: &VoiceOutput,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    output_started: bool,
) {
    if let Ok(mut state) = shared.lock() {
        state.runtime.voice_state = "receiving";
        state.runtime.audio_samples = 0;
        state.runtime.input_state = voice.input_observation.state;
        if output_started {
            state.runtime.last_error = None;
        }
    }
    let _ = sink(RemoteEvent::Changed);
}

fn start_voice_session(
    generation: u64,
    voice: &mut VoiceOutput,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    start_output: impl FnOnce(&mut VoiceOutput) -> Result<(), String>,
) -> Result<(), String> {
    voice.processor = audio_processing::VoiceProcessor::default();
    shared
        .lock()
        .map_err(super::lock_error)?
        .audio_capture
        .start(generation);
    let route = start_output(voice);
    if let Err(error) = &route {
        voice_error(voice, shared, sink, error.clone());
    }
    publish_voice_started(voice, shared, sink, route.is_ok());
    Ok(())
}

struct AudioPump {
    client: IAudioClient,
    renderer: IAudioRenderClient,
    buffer_frames: u32,
    queue: VecDeque<i16>,
}

impl AudioPump {
    fn open(id: &str) -> Result<Self, String> {
        let enumerator = audio_enumerator()?;
        let id = HSTRING::from(id);
        let device = unsafe { enumerator.GetDevice(PCWSTR(id.as_ptr())) }.map_err(api)?;
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(api)?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: 16_000,
            nAvgBytesPerSec: 32_000,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                1_000_000,
                0,
                &format,
                None,
            )
        }
        .map_err(api)?;
        let renderer = unsafe { client.GetService::<IAudioRenderClient>() }.map_err(api)?;
        let buffer_frames = unsafe { client.GetBufferSize() }.map_err(api)?;
        unsafe { client.Start() }.map_err(api)?;
        Ok(Self {
            client,
            renderer,
            buffer_frames,
            queue: VecDeque::new(),
        })
    }

    fn push(&mut self, samples: Vec<i16>) -> Result<(), String> {
        if self.queue.len() + samples.len() > 32_000 {
            return Err("音频输出积压超过 2 秒，已停止语音，请检查虚拟音频设备。".to_owned());
        }
        self.queue.extend(samples);
        self.pump()
    }

    fn pump(&mut self) -> Result<(), String> {
        let padding = unsafe { self.client.GetCurrentPadding() }.map_err(api)?;
        let count = (self.buffer_frames.saturating_sub(padding) as usize).min(self.queue.len());
        if count == 0 {
            return Ok(());
        }
        let destination = unsafe { self.renderer.GetBuffer(count as u32) }.map_err(api)?;
        let target = unsafe { std::slice::from_raw_parts_mut(destination.cast::<i16>(), count) };
        for sample in target {
            *sample = self.queue.pop_front().expect("bounded queue length");
        }
        unsafe { self.renderer.ReleaseBuffer(count as u32, 0) }.map_err(api)
    }

    fn drain(&mut self, stop: &AtomicBool) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            self.pump()?;
            if self.queue.is_empty()
                && unsafe { self.client.GetCurrentPadding() }.map_err(api)? == 0
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("音频输出未能及时排空，已结束语音会话。".to_owned());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for AudioPump {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

struct VoiceOutput {
    processor: audio_processing::VoiceProcessor,
    gain_db: f32,
    audio: Option<AudioPump>,
    shortcut: VoiceShortcut,
    input_observation: super::input_observation::InputObservation,
    clock: Instant,
}

impl Default for VoiceOutput {
    fn default() -> Self {
        Self {
            processor: audio_processing::VoiceProcessor::default(),
            gain_db: 0.0,
            audio: None,
            shortcut: VoiceShortcut::default(),
            input_observation: super::input_observation::InputObservation::idle(),
            clock: Instant::now(),
        }
    }
}

impl VoiceOutput {
    fn start(
        &mut self,
        settings: &RemoteVoiceSettings,
        gate: &RemoteVoiceF5Gate,
    ) -> Result<(), String> {
        self.release_shortcut()?;
        self.audio = None;
        self.input_observation.reset();
        if !settings.voice_enabled {
            return Ok(());
        }
        let id = settings
            .audio_output_id
            .as_deref()
            .ok_or("已收到遥控器语音，但尚未选择虚拟音频输出。")?;
        let output = enumerate_audio()?
            .into_iter()
            .find(|output| output.id == id)
            .ok_or("所选音频设备当前不可用。")?;
        if !output.is_virtual_cable {
            return Err("物理扬声器不能接入输入法，请选择虚拟音频输出。".to_owned());
        }
        self.audio = Some(AudioPump::open(id)?);
        ensure_voice_modifiers_released()?;
        gate.ensure_f5_filtered()?;
        let marker_baseline = gate.ime_marker_count();
        self.shortcut.start(inject_voice_shortcut)?;
        self.input_observation
            .begin(marker_baseline, self.clock.elapsed().as_millis() as u64);
        Ok(())
    }

    fn observe_input(&mut self, markers: u64, ended: bool) -> bool {
        self.input_observation
            .observe(markers, self.clock.elapsed().as_millis() as u64, ended)
    }

    fn push(&mut self, samples: Vec<i16>) -> Result<(), String> {
        if let Some(audio) = &mut self.audio {
            audio.push(samples)?;
        }
        Ok(())
    }

    fn pump(&mut self) -> Result<(), String> {
        if let Some(audio) = &mut self.audio {
            audio.pump()?;
        }
        Ok(())
    }

    fn finish(&mut self, stop: &AtomicBool) -> Result<(), String> {
        let result = self
            .audio
            .as_mut()
            .map_or(Ok(()), |audio| audio.drain(stop));
        self.audio = None;
        let release = self.release_shortcut();
        match (result, release) {
            (Err(error), Err(release)) => Err(format!("{error}；输入法快捷键释放失败：{release}")),
            (Err(error), _) | (_, Err(error)) => Err(error),
            _ => Ok(()),
        }
    }

    fn release_shortcut(&mut self) -> Result<(), String> {
        self.shortcut.finish(inject_voice_shortcut)
    }
}

impl Drop for VoiceOutput {
    fn drop(&mut self) {
        let _ = self.release_shortcut();
    }
}

#[derive(Default)]
struct VoiceShortcut {
    held: bool,
}

impl VoiceShortcut {
    fn start(&mut self, mut inject: impl FnMut(bool) -> Result<(), String>) -> Result<(), String> {
        self.finish(&mut inject)?;
        self.held = true;
        inject(true)
    }
    fn finish(&mut self, mut inject: impl FnMut(bool) -> Result<(), String>) -> Result<(), String> {
        if self.held {
            inject(false)?;
            self.held = false;
        }
        Ok(())
    }
}

fn inject_voice_shortcut(pressed: bool) -> Result<(), String> {
    let result = send_voice_chord(pressed, send_voice_edge, std::thread::sleep);
    crate::infrastructure::debug_qa::trace!(format!(
        "remote-voice input pressed={} result={} method=scancode gap_ms=80",
        pressed,
        if result.is_ok() {
            "submitted"
        } else {
            "failed"
        }
    ));
    result
}

fn ensure_voice_modifiers_released() -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(*key as i32) } < 0)
    {
        return Err("请先松开键盘上的 Ctrl、Alt、Shift 和 Win，再按遥控器语音键。".to_owned());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VoiceKeyEdge {
    key: u16,
    pressed: bool,
}

// SayAll measured cold WeType sessions rejecting zero-gap batches and 20 ms.
// Keep one SendInput event per edge and its validated 80 ms modifier gap.
fn send_voice_chord(
    pressed: bool,
    mut sender: impl FnMut(VoiceKeyEdge) -> Result<(), String>,
    mut sleep: impl FnMut(Duration),
) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LCONTROL, VK_LWIN};
    let keys: &[u16] = if pressed {
        &[VK_LCONTROL, VK_LWIN]
    } else {
        &[VK_LWIN, VK_LCONTROL]
    };
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            sleep(Duration::from_millis(80));
        }
        if let Err(error) = sender(VoiceKeyEdge { key: *key, pressed }) {
            let rollback: Vec<_> = if pressed {
                keys[..index].iter().rev().copied().collect()
            } else {
                keys[index..].to_vec()
            };
            let mut release_failed = false;
            for key in rollback {
                release_failed |= sender(VoiceKeyEdge {
                    key,
                    pressed: false,
                })
                .is_err();
            }
            return Err(if release_failed {
                format!("{error}；部分按键释放失败，请松开 Ctrl/Win。")
            } else {
                error
            });
        }
    }
    Ok(())
}

fn send_voice_edge(edge: VoiceKeyEdge) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
    let input = voice_key_input(edge);
    let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
    if sent == 1 {
        Ok(())
    } else {
        Err("输入法快捷键未能完整发送；请检查目标窗口权限并先切换到微信输入法。".to_owned())
    }
}

fn voice_key_input(edge: VoiceKeyEdge) -> windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
        KEYEVENTF_SCANCODE, VK_LWIN,
    };
    // WeType's hold chord needs physical modifier identity, including Win's E0 prefix.
    let (scan_code, extended_flags) = match edge.key {
        VK_LWIN => (0x5B, KEYEVENTF_EXTENDEDKEY),
        _ => (0x1D, 0),
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: scan_code,
                dwFlags: KEYEVENTF_SCANCODE
                    | extended_flags
                    | if edge.pressed { 0 } else { KEYEVENTF_KEYUP },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn api(error: impl std::fmt::Display) -> String {
    format!("Windows 调用失败：{error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_windows_bluetooth_failures_retry_but_permission_and_contract_errors_do_not() {
        use windows::core::{Error, HRESULT};
        for code in [
            0x80004003u32,
            0x80000013,
            0x80070015,
            0x8007048f,
            0x80070490,
            0x800705b4,
            0x80010108,
        ] {
            assert!(matches!(
                bluetooth_error(Error::from_hresult(HRESULT(code as i32))),
                VoiceFailure::Retryable(_)
            ));
        }
        for code in [0x80070005u32, 0x80070057, 0x80040154, 0x80004001] {
            assert!(matches!(
                bluetooth_error(Error::from_hresult(HRESULT(code as i32))),
                VoiceFailure::Permanent(_)
            ));
        }
    }

    #[test]
    fn voice_uses_the_verified_remote_hold_lifecycle() {
        assert_eq!(
            microphone_capabilities().encode().unwrap(),
            [0x0a, 1, 0, 0, 3, 3]
        );
        let mut pipeline = AtvvVoicePipeline::default();
        pipeline
            .handle_control(&[0x0b, 1, 0, 3, 3, 0, 120])
            .unwrap();
        assert!(microphone_request(&pipeline, false).is_none());
        assert_eq!(
            microphone_request(&pipeline, true)
                .unwrap()
                .encode()
                .unwrap(),
            [0x0c, 0]
        );
        pipeline.handle_control(&[4, 3, 2, 127]).unwrap();
        assert!(microphone_request(&pipeline, true).is_none());
        assert!(
            matches!(pipeline.handle_audio(&[0x11; 120]).unwrap(), PipelineOutput::Samples { samples, .. } if samples.len() == 240)
        );
        assert!(matches!(
            pipeline.handle_control(&[0, 2]).unwrap(),
            PipelineOutput::StreamStopped { generation: 1, .. }
        ));
        pipeline.complete_drain(1).unwrap();
        assert_eq!(pipeline.state(), sayall_atvv::VoiceSessionState::Idle);
    }

    #[test]
    fn voice_shortcut_pairs_a_hold_once_and_retries_failed_release() {
        let mut shortcut = VoiceShortcut::default();
        let mut edges = Vec::new();
        shortcut
            .start(|down| {
                edges.push(down);
                Ok(())
            })
            .unwrap();
        assert!(shortcut.held);
        assert!(shortcut.finish(|_| Err("up failed".to_owned())).is_err());
        assert!(shortcut.held);
        shortcut
            .finish(|down| {
                edges.push(down);
                Ok(())
            })
            .unwrap();
        shortcut.finish(|_| panic!("already released")).unwrap();
        assert!(!shortcut.held);
        assert_eq!(edges, [true, false]);
    }

    fn retry_service() -> (tempfile::TempDir, super::super::RemoteVoiceService) {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(
            crate::infrastructure::storage::StorageService::initialize(directory.path()).unwrap(),
        );
        let service = super::super::RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut state = service.shared.lock().unwrap();
            state.settings.enabled = true;
            state.settings.voice_enabled = true;
        }
        (directory, service)
    }

    #[test]
    fn only_transient_gatt_status_retries_and_cleanup_failure_preserves_both_causes() {
        assert!(require_success(GattCommunicationStatus::Success).is_ok());
        assert!(matches!(
            require_success(GattCommunicationStatus::Unreachable),
            Err(VoiceFailure::Retryable(_))
        ));
        for status in [
            GattCommunicationStatus::AccessDenied,
            GattCommunicationStatus::ProtocolError,
        ] {
            assert!(matches!(
                require_success(status),
                Err(VoiceFailure::Permanent(_))
            ));
        }
        let error = finish_voice_attempt(
            require_success(GattCommunicationStatus::Unreachable),
            Err("shortcut release failed".to_owned()),
        )
        .unwrap_err();
        assert!(matches!(error, VoiceFailure::Permanent(_)));
        let message = String::from(error);
        assert!(message.contains("状态 1"));
        assert!(message.contains("shortcut release failed"));
    }

    #[test]
    fn retry_uses_latest_settings_caps_backoff_and_resets_after_ready() {
        let (_directory, service) = retry_service();
        let shared = &service.shared;
        shared.lock().unwrap().runtime.action_error = Some("keep action error".to_owned());
        let stop = AtomicBool::new(false);
        let sink: RemoteEventSink = Arc::new(|_| Ok(()));
        let mut attempts = 0;
        let mut delays = Vec::new();
        run_voice_lifecycle(
            &RemoteVoiceF5Gate::default(),
            shared,
            &sink,
            &stop,
            |settings| {
                attempts += 1;
                if attempts > 1 {
                    assert_eq!(settings.gain_db, 12.0);
                    assert_eq!(settings.audio_output_id.as_deref(), Some("updated-output"));
                }
                if attempts >= 5 {
                    publish_voice_ready(shared, &sink, "test remote");
                }
                if attempts == 6 {
                    stop.store(true, Ordering::Release);
                    Ok(())
                } else {
                    require_success(GattCommunicationStatus::Unreachable)
                }
            },
            |delay| {
                delays.push(delay.as_secs());
                let mut state = shared.lock().unwrap();
                state.settings.gain_db = 12.0;
                state.settings.audio_output_id = Some("updated-output".to_owned());
            },
        );
        assert_eq!(attempts, 6);
        assert_eq!(delays, [2, 5, 10, 10, 2]);
        let state = shared.lock().unwrap();
        assert_eq!(state.runtime.connection_state, "connected");
        assert!(state.runtime.last_error.is_none());
        assert_eq!(
            state.runtime.action_error.as_deref(),
            Some("keep action error")
        );
    }

    #[test]
    fn permanent_voice_failure_never_schedules_another_attempt() {
        let (_directory, service) = retry_service();
        let stop = Arc::new(AtomicBool::new(false));
        let sink_stop = Arc::clone(&stop);
        let sink: RemoteEventSink = Arc::new(move |_| {
            sink_stop.store(true, Ordering::Release);
            Ok(())
        });
        let mut attempts = 0;
        run_voice_lifecycle(
            &RemoteVoiceF5Gate::default(),
            &service.shared,
            &sink,
            &stop,
            |_| {
                attempts += 1;
                require_success(GattCommunicationStatus::AccessDenied)
            },
            |_| panic!("permission failure must not retry"),
        );
        assert_eq!(attempts, 1);
        assert!(service
            .shared
            .lock()
            .unwrap()
            .runtime
            .last_error
            .as_ref()
            .unwrap()
            .contains("状态 3"));
    }

    #[test]
    fn cancelling_retry_wait_never_opens_another_voice_connection() {
        let (_directory, service) = retry_service();
        let stop = AtomicBool::new(false);
        let sink: RemoteEventSink = Arc::new(|_| Ok(()));
        let mut attempts = 0;
        run_voice_lifecycle(
            &RemoteVoiceF5Gate::default(),
            &service.shared,
            &sink,
            &stop,
            |_| {
                attempts += 1;
                require_success(GattCommunicationStatus::Unreachable)
            },
            |delay| {
                assert_eq!(delay.as_secs(), 2);
                stop.store(true, Ordering::Release);
                wait_voice_retry(&service.shared, &stop, delay);
            },
        );
        assert_eq!(attempts, 1);
    }

    #[test]
    fn disabling_voice_during_attempt_or_wait_removes_cancelled_retry_message() {
        for disable_during_attempt in [true, false] {
            let (_directory, service) = retry_service();
            let shared = Arc::clone(&service.shared);
            let sink_shared = Arc::clone(&shared);
            let stop = Arc::new(AtomicBool::new(false));
            let sink_stop = Arc::clone(&stop);
            let sink: RemoteEventSink = Arc::new(move |_| {
                if !sink_shared.lock().unwrap().settings.voice_enabled {
                    sink_stop.store(true, Ordering::Release);
                }
                Ok(())
            });
            let mut attempts = 0;
            let mut waits = 0;
            run_voice_lifecycle(
                &RemoteVoiceF5Gate::default(),
                &shared,
                &sink,
                &stop,
                |_| {
                    attempts += 1;
                    if disable_during_attempt {
                        shared.lock().unwrap().settings.voice_enabled = false;
                    }
                    require_success(GattCommunicationStatus::Unreachable)
                },
                |delay| {
                    waits += 1;
                    shared.lock().unwrap().settings.voice_enabled = false;
                    wait_voice_retry(&shared, &stop, delay);
                },
            );
            assert_eq!(attempts, 1);
            assert_eq!(waits, usize::from(!disable_during_attempt));
            let state = shared.lock().unwrap();
            assert_eq!(state.runtime.connection_state, "listening");
            assert!(state.runtime.last_error.is_none());
        }
    }

    #[test]
    fn disabling_voice_during_attempt_preserves_final_shortcut_release_error() {
        let (_directory, service) = retry_service();
        let stop = Arc::new(AtomicBool::new(false));
        let sink_stop = Arc::clone(&stop);
        let sink: RemoteEventSink = Arc::new(move |_| {
            sink_stop.store(true, Ordering::Release);
            Ok(())
        });
        run_voice_lifecycle(
            &RemoteVoiceF5Gate::default(),
            &service.shared,
            &sink,
            &stop,
            |_| {
                service.shared.lock().unwrap().settings.voice_enabled = false;
                finish_voice_attempt(
                    require_success(GattCommunicationStatus::Unreachable),
                    Err("shortcut release failed".to_owned()),
                )
            },
            |_| panic!("cleanup failure must not retry"),
        );
        let state = service.shared.lock().unwrap();
        let error = state.runtime.last_error.as_ref().unwrap();
        assert!(error.contains("状态 1"));
        assert!(error.contains("shortcut release failed"));
    }

    #[test]
    fn failed_setup_closes_acquired_guards_in_service_then_device_order() {
        use std::cell::RefCell;
        use std::rc::Rc;
        for fail_after_service in [false, true] {
            let closed = Rc::new(RefCell::new(Vec::new()));
            let result: Result<(), VoiceFailure> = (|| {
                let _device = CloseOnDrop {
                    value: ("device", Rc::clone(&closed)),
                    close: |value| value.1.borrow_mut().push(value.0),
                };
                if !fail_after_service {
                    return require_success(GattCommunicationStatus::Unreachable);
                }
                let _service = CloseOnDrop {
                    value: ("service", Rc::clone(&closed)),
                    close: |value| value.1.borrow_mut().push(value.0),
                };
                require_success(GattCommunicationStatus::Unreachable)
            })();
            assert!(result.is_err());
            let expected = if fail_after_service {
                vec!["service", "device"]
            } else {
                vec!["device"]
            };
            assert_eq!(*closed.borrow(), expected);
        }
    }

    #[test]
    fn live_gain_changes_keep_the_route_but_changing_or_disabling_output_releases_it() {
        let mut current = RemoteVoiceSettings {
            audio_output_id: Some("first".into()),
            ..Default::default()
        };
        let mut latest = current.clone();
        latest.gain_db = 6.0;
        latest.button_mappings.clear();
        assert!(!current.refresh_voice_route(&latest));
        assert_eq!(current.gain_db, 6.0);
        assert!(!current.button_mappings.is_empty());
        latest.audio_output_id = Some("second".into());
        assert!(current.refresh_voice_route(&latest));
        assert_eq!(current.audio_output_id, latest.audio_output_id);
        assert!(!current.refresh_voice_route(&latest));
        latest.voice_enabled = false;
        assert!(current.refresh_voice_route(&latest));
        assert!(!current.voice_enabled);
    }

    #[test]
    fn armed_capture_keeps_enhanced_tail_with_fresh_state_even_when_output_fails() {
        use super::super::RemoteVoiceService;
        use crate::infrastructure::storage::StorageService;

        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut shared = service.shared.lock().unwrap();
            shared.settings.enabled = true;
            shared.runtime.connection_state = "connected";
        }
        service.arm_audio_capture().unwrap();
        let sink: RemoteEventSink = Arc::new(|_| Ok(()));
        let mut pipeline = AtvvVoicePipeline::default();
        pipeline
            .handle_control(&[0x0B, 0x01, 0x00, 0x02, 0x03, 0, 4])
            .unwrap();
        let PipelineOutput::StreamStarted { generation, .. } =
            pipeline.handle_control(&[0x04, 0x03, 0x02, 0x07]).unwrap()
        else {
            panic!("expected a new generation");
        };
        let mut voice = VoiceOutput::default();
        voice.gain_db = 12.0;
        // A previous loud session must not suppress the first syllable of this session.
        voice.processor.process(&mut [i16::MAX; 80], voice.gain_db);
        start_voice_session(generation, &mut voice, &service.shared, &sink, |voice| {
            // The absent route fails before any audio endpoint or keyboard API is called.
            voice.start(
                &RemoteVoiceSettings::default(),
                &RemoteVoiceF5Gate::default(),
            )
        })
        .unwrap();
        assert!(service.snapshot().unwrap().runtime.last_error.is_some());
        assert_eq!(service.snapshot().unwrap().audio_capture.state, "recording");
        accept_audio(
            &mut pipeline,
            &mut voice,
            &service.shared,
            &sink,
            &[0, 0x7f],
        )
        .unwrap();
        assert_eq!(service.snapshot().unwrap().audio_capture.sample_count, 0);
        accept_audio(
            &mut pipeline,
            &mut voice,
            &service.shared,
            &sink,
            &[0x80, 0xff],
        )
        .unwrap();
        let PipelineOutput::StreamStopped { generation, .. } =
            pipeline.handle_control(&[0]).unwrap()
        else {
            panic!("expected stream completion after queued tail audio");
        };
        service
            .shared
            .lock()
            .unwrap()
            .audio_capture
            .finish(generation);
        pipeline.complete_drain(generation).unwrap();
        let snapshot = service.snapshot().unwrap();
        assert_eq!(snapshot.audio_capture.state, "ready");
        assert_eq!(snapshot.audio_capture.end_reason, Some("released"));
        assert_eq!(snapshot.audio_capture.sample_count, 8);
        let mut expected = vec![0, 2, 0, -13, -22, -34, -87, -184];
        audio_processing::VoiceProcessor::default().process(&mut expected, 12.0);
        assert_eq!(
            service
                .shared
                .lock()
                .unwrap()
                .audio_capture
                .samples_to_save()
                .unwrap(),
            expected
        );
        assert!(accept_audio(&mut pipeline, &mut voice, &service.shared, &sink, &[0; 4]).is_err());
        assert_eq!(service.snapshot().unwrap().audio_capture.sample_count, 8);
        assert!(voice.audio.is_none());
        assert!(!voice.shortcut.held);
    }

    #[test]
    fn voice_pipeline_failure_keeps_an_interrupted_capture_before_button_only_wait() {
        use super::super::RemoteVoiceService;
        use crate::infrastructure::storage::StorageService;

        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut shared = service.shared.lock().unwrap();
            shared.settings.enabled = true;
            shared.audio_capture.arm().unwrap();
            shared.audio_capture.start(1);
            shared.audio_capture.push(1, &[1, 2, 3]);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let failure_stop = Arc::clone(&stop);
        let (sender, receiver) = mpsc::channel();
        let sink: RemoteEventSink = Arc::new(move |_| {
            let _ = sender.send(());
            Ok(())
        });
        let shared = Arc::clone(&service.shared);
        let thread = std::thread::spawn(move || {
            run_voice_lifecycle(
                &RemoteVoiceF5Gate::default(),
                &shared,
                &sink,
                &failure_stop,
                |_| {
                    Err(VoiceFailure::Permanent(
                        "synthetic stream failure".to_owned(),
                    ))
                },
                |_| panic!("permanent failure cannot retry"),
            );
        });
        let changed = receiver.recv_timeout(Duration::from_secs(1));
        stop.store(true, Ordering::Release);
        thread.join().unwrap();
        changed.unwrap();
        let snapshot = service.snapshot().unwrap();
        assert_eq!(snapshot.runtime.connection_state, "listening");
        assert_eq!(snapshot.audio_capture.state, "ready");
        assert_eq!(snapshot.audio_capture.end_reason, Some("interrupted"));
        assert_eq!(snapshot.audio_capture.sample_count, 3);
    }

    #[test]
    fn disabled_voice_lifecycle_never_opens_atvv_and_stays_listening_until_stop() {
        use super::super::RemoteVoiceService;
        use crate::infrastructure::storage::StorageService;
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut state = service.shared.lock().unwrap();
            state.settings.enabled = true;
            state.settings.voice_enabled = false;
            state.runtime.last_error = Some("previous shortcut release failed".to_owned());
            state.runtime.voice_state = "receiving";
            state.runtime.input_state = "observed";
        }
        let shared = Arc::clone(&service.shared);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let (sender, receiver) = mpsc::channel();
        let sink: RemoteEventSink = Arc::new(move |_| {
            sender.send(()).unwrap();
            Ok(())
        });
        let thread = std::thread::spawn(move || {
            run_voice_lifecycle(
                &RemoteVoiceF5Gate::default(),
                &shared,
                &sink,
                &worker_stop,
                |_| panic!("disabled voice cannot discover ATVV or open its microphone"),
                |_| panic!("disabled voice cannot retry"),
            );
        });
        receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(!thread.is_finished());
        {
            let state = service.shared.lock().unwrap();
            assert_eq!(state.runtime.connection_state, "listening");
            assert_eq!(state.runtime.voice_state, "idle");
            assert_eq!(state.runtime.input_state, "idle");
            assert_eq!(
                state.runtime.last_error.as_deref(),
                Some("previous shortcut release failed")
            );
        }
        stop.store(true, Ordering::Release);
        thread.join().unwrap();
    }

    #[test]
    fn button_worker_drop_signals_stop_and_joins_its_thread() {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let joined = Arc::new(AtomicBool::new(false));
        let worker_joined = Arc::clone(&joined);
        let thread = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_joined.store(true, Ordering::Release);
        });
        drop(ButtonWorker {
            report_capture: None,
            vendor_lease: None,
            stop: Arc::clone(&stop),
            thread: Some(thread),
        });
        assert!(stop.load(Ordering::Acquire));
        assert!(joined.load(Ordering::Acquire));
    }

    #[test]
    fn failed_voice_start_keeps_the_final_cleanup_error_when_receiving_is_published() {
        use super::super::RemoteVoiceService;
        use crate::infrastructure::storage::StorageService;
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        let sink: RemoteEventSink = Arc::new(|_| Ok(()));
        store_voice_error(
            &service.shared,
            &sink,
            "start failed".to_owned(),
            Err("release failed".to_owned()),
        );
        publish_voice_started(&VoiceOutput::default(), &service.shared, &sink, false);
        let state = service.shared.lock().unwrap();
        let error = state.runtime.last_error.as_ref().unwrap();
        assert!(error.contains("start failed"));
        assert!(error.contains("release failed"));
        assert_eq!(state.runtime.input_state, "idle");
    }

    #[test]
    fn buttons_dispatch_after_voice_initialization_failure_without_voice_or_status_dependencies() {
        use super::super::button_worker::ButtonInput;
        use super::super::{RemoteAction, RemoteVoiceService};
        use crate::infrastructure::storage::StorageService;
        use std::sync::atomic::AtomicUsize;

        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        let shared = Arc::clone(&service.shared);
        {
            let mut state = shared.lock().unwrap();
            state.settings.enabled = true;
            state.settings.voice_enabled = true;
            state
                .settings
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == "menu")
                .unwrap()
                .action = RemoteAction::VolumeUp;
        }
        let attempts = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&attempts);
        let (changed, changes) = mpsc::channel();
        let sink: RemoteEventSink = Arc::new(move |event| match event {
            RemoteEvent::Action(RemoteAction::VolumeUp) => {
                if count.fetch_add(1, Ordering::AcqRel) == 0 {
                    Err("recording adapter rejected".to_owned())
                } else {
                    Ok(())
                }
            }
            RemoteEvent::Action(_) => panic!("only the recording adapter may execute"),
            RemoteEvent::Changed => {
                let _ = changed.send(());
                Ok(())
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let voice_stop = Arc::clone(&stop);
        let voice_shared = Arc::clone(&shared);
        let voice_sink = Arc::clone(&sink);
        let voice_thread = std::thread::spawn(move || {
            run_voice_lifecycle(
                &RemoteVoiceF5Gate::default(),
                &voice_shared,
                &voice_sink,
                &voice_stop,
                |_| Err(VoiceFailure::Permanent("ATVV initialize failed".to_owned())),
                |_| panic!("permanent failure cannot retry"),
            );
        });
        changes.recv_timeout(Duration::from_secs(1)).unwrap();
        let (sender, receiver) = mpsc::channel();
        let button_shared = Arc::clone(&shared);
        let button_sink = Arc::clone(&sink);
        let button_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            super::super::button_worker::run(
                button_shared,
                button_stop,
                button_sink,
                receiver,
                || panic!("ordinary buttons cannot query WinRT connection state"),
            );
        });
        let wait_for = |predicate: &dyn Fn(&SharedState) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if predicate(&shared.lock().unwrap()) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "button worker did not publish expected state"
                );
                let _ = changes.recv_timeout(Duration::from_millis(10));
            }
        };
        sender
            .send(ButtonInput::Edge {
                source: ButtonInputSource::RawInput,
                button: "menu",
                pressed: true,
                native_action: None,
            })
            .unwrap();
        wait_for(&|state| state.runtime.action_error.is_some());
        let voice_error = shared.lock().unwrap().runtime.last_error.clone();
        assert!(voice_error
            .as_ref()
            .unwrap()
            .contains("ATVV initialize failed"));
        sender
            .send(ButtonInput::Edge {
                source: ButtonInputSource::RawInput,
                button: "menu",
                pressed: false,
                native_action: None,
            })
            .unwrap();
        sender
            .send(ButtonInput::Edge {
                source: ButtonInputSource::RawInput,
                button: "up",
                pressed: true,
                native_action: None,
            })
            .unwrap();
        wait_for(&|state| state.runtime.last_button.as_deref() == Some("up"));
        assert!(shared.lock().unwrap().runtime.action_error.is_some());
        sender
            .send(ButtonInput::Edge {
                source: ButtonInputSource::RawInput,
                button: "menu",
                pressed: true,
                native_action: None,
            })
            .unwrap();
        wait_for(&|state| state.runtime.action_error.is_none());
        assert_eq!(attempts.load(Ordering::Acquire), 2);
        assert_eq!(shared.lock().unwrap().runtime.last_error, voice_error);
        assert_eq!(shared.lock().unwrap().runtime.input_state, "idle");
        assert_eq!(shared.lock().unwrap().runtime.connection_state, "listening");
        stop.store(true, Ordering::Release);
        thread.join().unwrap();
        voice_thread.join().unwrap();
    }

    #[test]
    fn voice_input_preserves_physical_ctrl_and_extended_windows_identity() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            INPUT_KEYBOARD, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
            VK_LCONTROL, VK_LWIN,
        };
        for pressed in [true, false] {
            for (key, scan_code, extended_flags) in [
                (VK_LCONTROL, 0x1D, 0),
                (VK_LWIN, 0x5B, KEYEVENTF_EXTENDEDKEY),
            ] {
                let input = voice_key_input(VoiceKeyEdge { key, pressed });
                assert_eq!(input.r#type, INPUT_KEYBOARD);
                let keyboard = unsafe { input.Anonymous.ki };
                assert_eq!(keyboard.wVk, 0);
                assert_eq!(keyboard.wScan, scan_code);
                assert_eq!(
                    keyboard.dwFlags,
                    KEYEVENTF_SCANCODE | extended_flags | if pressed { 0 } else { KEYEVENTF_KEYUP }
                );
            }
        }
    }

    #[test]
    fn voice_modifier_edges_are_separate_and_spaced_on_press_and_release() {
        use std::cell::RefCell;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LCONTROL, VK_LWIN};
        #[derive(Debug, PartialEq)]
        enum Call {
            Edge(VoiceKeyEdge),
            Wait(Duration),
        }
        for (pressed, keys) in [
            (true, [VK_LCONTROL, VK_LWIN]),
            (false, [VK_LWIN, VK_LCONTROL]),
        ] {
            let calls = RefCell::new(Vec::new());
            send_voice_chord(
                pressed,
                |edge| {
                    calls.borrow_mut().push(Call::Edge(edge));
                    Ok(())
                },
                |duration| calls.borrow_mut().push(Call::Wait(duration)),
            )
            .unwrap();
            assert_eq!(
                calls.into_inner(),
                vec![
                    Call::Edge(VoiceKeyEdge {
                        key: keys[0],
                        pressed
                    }),
                    Call::Wait(Duration::from_millis(80)),
                    Call::Edge(VoiceKeyEdge {
                        key: keys[1],
                        pressed
                    })
                ]
            );
        }
    }

    #[test]
    fn failed_voice_down_edge_releases_only_previously_delivered_keys() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LCONTROL, VK_LWIN};
        for failure_index in 0..2 {
            let mut calls = Vec::new();
            let result = send_voice_chord(
                true,
                |edge| {
                    let index = calls.len();
                    calls.push(edge);
                    if index == failure_index {
                        Err("injection rejected".to_owned())
                    } else {
                        Ok(())
                    }
                },
                |_| {},
            );
            assert!(result.is_err());
            if failure_index == 0 {
                assert_eq!(
                    calls,
                    vec![VoiceKeyEdge {
                        key: VK_LCONTROL,
                        pressed: true
                    }]
                );
            } else {
                assert_eq!(
                    calls,
                    vec![
                        VoiceKeyEdge {
                            key: VK_LCONTROL,
                            pressed: true
                        },
                        VoiceKeyEdge {
                            key: VK_LWIN,
                            pressed: true
                        },
                        VoiceKeyEdge {
                            key: VK_LCONTROL,
                            pressed: false
                        }
                    ]
                );
            }
        }
    }

    #[test]
    fn failed_voice_release_attempts_all_remaining_ups_and_reports_rollback_failure() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LCONTROL, VK_LWIN};
        let mut calls = Vec::new();
        let result = send_voice_chord(
            false,
            |edge| {
                calls.push(edge);
                Err("rejected".to_owned())
            },
            |_| {},
        );
        assert!(result.unwrap_err().contains("部分按键释放失败"));
        assert_eq!(
            calls,
            vec![
                VoiceKeyEdge {
                    key: VK_LWIN,
                    pressed: false
                },
                VoiceKeyEdge {
                    key: VK_LWIN,
                    pressed: false
                },
                VoiceKeyEdge {
                    key: VK_LCONTROL,
                    pressed: false
                }
            ]
        );
    }

    #[test]
    fn parses_both_paired_ble_identifier_shapes_without_using_adapter_address() {
        assert_eq!(
            address_from_device_id("BluetoothLE#BluetoothLE12:34:56:78:90:ab-e8:55:40:e1:1a:8f"),
            Some("e85540e11a8f".to_owned())
        );
        assert_eq!(address_from_device_id("BluetoothLE#E85540E11A8F"), None);
        assert_eq!(
            address_from_device_id("BTHLE_DEV_E85540E11A8F"),
            Some("E85540E11A8F".to_owned())
        );
    }

    #[test]
    #[ignore = "reads paired device and audio endpoint inventory on the current machine"]
    fn live_device_inventory() {
        let (devices, outputs) = enumerate().unwrap();
        for device in devices {
            println!("remote={} address={}", device.name, device.address);
        }
        for output in outputs {
            println!("output={} virtual={}", output.name, output.is_virtual_cable);
        }
    }

    #[test]
    #[ignore = "connects the paired RC001 only for capabilities, without opening its microphone or sending input"]
    fn live_connect_capabilities_then_close() {
        let address = std::env::var("OPENDESKTOOLS_QA_REMOTE_ADDRESS")
            .expect("set OPENDESKTOOLS_QA_REMOTE_ADDRESS to the selected paired 12-hex address");
        parse_address(&address).unwrap();
        let thread = std::thread::spawn(move || {
            let _apartment = Apartment::initialize().unwrap();
            let stop = AtomicBool::new(false);
            let (control_sender, controls) = mpsc::channel();
            let (audio_sender, _audio) = mpsc::sync_channel(512);
            let settings = RemoteVoiceSettings {
                device_id: Some(address),
                ..RemoteVoiceSettings::default()
            };
            let connection = Connection::open(
                &settings,
                &stop,
                control_sender,
                audio_sender,
                Arc::new(AtomicBool::new(false)),
                Arc::new(RemoteVoiceF5Gate::default()),
                KeyboardHookBroker::default(),
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let message = controls
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("capabilities response before deadline");
                if let Message::Control(bytes) = message {
                    if bytes.first() == Some(&0x0b) {
                        let capabilities = sayall_atvv::AtvvCapabilities::parse(&bytes).unwrap();
                        assert!(capabilities.supports_sayall_audio());
                        println!(
                            "remote_gatt stage=capabilities sample_rate={} frame_size={}",
                            capabilities.sample_rate, capabilities.frame_size
                        );
                        break;
                    }
                }
            }
            drop(connection);
            println!("remote_gatt stage=closed subscriptions_released=true microphone_open_sent=false input_sent=false");
        });
        thread.join().unwrap();
        println!("remote_gatt stage=worker_joined");
    }
}
