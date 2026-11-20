use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::super::button_worker::ButtonInput;
use super::super::{
    RemoteAction, RemoteEvent, RemoteEventSink, RemoteVoiceSettings, ReportCaptureSnapshot,
    SharedState,
};
use crate::infrastructure::keyboard_hook::RemoteVoiceF5Gate;

mod native;

const TARGETS: [u16; 14] = [
    0x28, 0x35, 0x3e, 0x4a, 0x4f, 0x50, 0x51, 0x52, 0x65, 0x66, 0x7f, 0x80, 0x81, 0xf1,
];
const INACTIVE_SCRIPT: &str = "rpc.exports = { init() {}, dispose() {} };\n";
static FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
enum CaptureFailure {
    Retryable(String),
    Permanent(String),
}

impl CaptureFailure {
    fn transport(error: std::io::Error) -> Self {
        use std::io::ErrorKind;
        let retry = matches!(
            error.kind(),
            ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::ConnectionRefused
                | ErrorKind::NotConnected
                | ErrorKind::BrokenPipe
                | ErrorKind::UnexpectedEof
                | ErrorKind::TimedOut
                | ErrorKind::Interrupted
        );
        let message = format!("报告层本地通信失败：{error}");
        if retry {
            Self::Retryable(message)
        } else {
            Self::Permanent(message)
        }
    }
}
impl From<String> for CaptureFailure {
    fn from(error: String) -> Self {
        Self::Permanent(error)
    }
}
impl From<&str> for CaptureFailure {
    fn from(error: &str) -> Self {
        Self::Permanent(error.to_owned())
    }
}
impl std::fmt::Display for CaptureFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Retryable(message) | Self::Permanent(message) => formatter.write_str(message),
        }
    }
}

pub(super) struct ReportCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ReportCapture {
    pub(super) fn start(
        address: u64,
        data_root: PathBuf,
        shared: Arc<Mutex<SharedState>>,
        sink: RemoteEventSink,
        sender: mpsc::Sender<ButtonInput>,
        voice_f5: Arc<RemoteVoiceF5Gate>,
    ) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let session = CaptureSession {
            address,
            data_root,
            shared,
            sink,
            sender,
            voice_f5,
            stop: Arc::clone(&stop),
        };
        session.update(|state| {
            state.report_capture = ReportCaptureSnapshot {
                state: "starting",
                backend: Some("native_rust"),
                ..ReportCaptureSnapshot::default()
            };
        });
        let thread = std::thread::Builder::new()
            .name("remote-report-capture".to_owned())
            .spawn(move || {
                let result = session.run();
                session.update(|state| match result {
                    Err(error) => {
                        state.report_capture.state = "error";
                        state.report_capture.error = Some(error);
                    }
                    Ok(()) => state.report_capture.state = "disabled",
                });
            })
            .map_err(|error| format!("报告层工作线程启动失败：{error}"))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for ReportCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct CaptureSession {
    address: u64,
    data_root: PathBuf,
    shared: Arc<Mutex<SharedState>>,
    sink: RemoteEventSink,
    sender: mpsc::Sender<ButtonInput>,
    voice_f5: Arc<RemoteVoiceF5Gate>,
    stop: Arc<AtomicBool>,
}

impl CaptureSession {
    fn update(&self, update: impl FnOnce(&mut SharedState)) {
        if let Ok(mut state) = self.shared.lock() {
            update(&mut state);
        }
        let _ = (self.sink)(RemoteEvent::Changed);
    }

    fn run(&self) -> Result<(), String> {
        self.run_with_recovery(|| self.run_session(), |delay| self.wait_retry(delay))
    }

    fn run_with_recovery(
        &self,
        mut attempt: impl FnMut() -> Result<(), CaptureFailure>,
        mut wait_retry: impl FnMut(Duration),
    ) -> Result<(), String> {
        let mut failures = 0usize;
        while self.retry_enabled() {
            let result = attempt();
            self.voice_f5.set_native_exclusive(false);
            if !self.retry_enabled() {
                break;
            }
            match result {
                Ok(()) => failures = 0,
                Err(CaptureFailure::Permanent(error)) => return Err(error),
                Err(CaptureFailure::Retryable(error)) => {
                    if self
                        .shared
                        .lock()
                        .is_ok_and(|state| state.report_capture.capture_mode.is_some())
                    {
                        failures = 0;
                    }
                    let delay = Duration::from_secs([2, 5, 10][failures.min(2)]);
                    failures = (failures + 1).min(2);
                    crate::infrastructure::debug_qa::trace!(format!(
                        "remote-report state=retrying delay_ms={}",
                        delay.as_millis()
                    ));
                    self.begin_session();
                    self.update(|state| {
                        state.report_capture.error = Some(format!(
                            "{error} 将在 {} 秒后自动重连完整按键支持。",
                            delay.as_secs()
                        ))
                    });
                    wait_retry(delay);
                }
            }
        }
        Ok(())
    }

    fn retry_enabled(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self.shared.lock().is_ok_and(|state| {
                state.settings.enabled && state.settings.enhanced_buttons_enabled
            })
    }

    fn wait_retry(&self, delay: Duration) {
        let deadline = Instant::now() + delay;
        while self.retry_enabled() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn passthrough(&self) -> Result<Vec<u16>, String> {
        let state = self.shared.lock().map_err(super::super::lock_error)?;
        Ok(native_usages(&state.settings))
    }

    fn run_session(&self) -> Result<(), CaptureFailure> {
        let passthrough = self.passthrough()?;
        self.begin_session();
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(CaptureFailure::transport)?;
        listener
            .set_nonblocking(true)
            .map_err(CaptureFailure::transport)?;
        let port = listener
            .local_addr()
            .map_err(CaptureFailure::transport)?
            .port();
        let token = format!(
            "{:?}",
            unsafe { windows::Win32::System::Com::CoCreateGuid() }
                .map_err(|_| "无法生成报告层会话令牌。".to_owned())?
        );
        let host = native::locate_target(self.address)?;
        self.update(|state| state.report_capture.host_pid = Some(host.pid));
        if self.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let files = prepare_runtime(
            &self.data_root,
            self.address,
            host.pid,
            port,
            &token,
            &passthrough,
        )?;
        let result = (|| {
            if self.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            native::start_agent(&host, &files.dll, &files.config)?;
            self.update(|state| state.report_capture.component_loaded = true);
            let mut stream =
                accept_authenticated(&listener, &token, host.pid, &self.stop, &passthrough)?;
            self.update(|state| {
                state.report_capture.capture_mode = Some("selective");
            });
            let result = self.receive_reports(&mut stream, &passthrough);
            let _ = stream.write_all(b"{\"type\":\"bye\"}\n");
            result
        })();
        let _ = fs::remove_file(&files.config);
        if self.stop.load(Ordering::Acquire) {
            Ok(())
        } else {
            result
        }
    }

    fn begin_session(&self) {
        crate::infrastructure::debug_qa::trace!("remote-report state=starting");
        self.update(|state| {
            let capture = &mut state.report_capture;
            capture.state = "starting";
            capture.error = None;
            capture.host_pid = None;
            capture.component_loaded = false;
            capture.capture_mode = None;
        });
    }

    fn receive_reports(
        &self,
        stream: &mut TcpStream,
        policy: &[u16],
    ) -> Result<(), CaptureFailure> {
        let mut reader = LineReader::default();
        let mut held = BTreeSet::new();
        let mut renewed = Instant::now() - Duration::from_secs(1);
        let mut last_received = Instant::now();
        let mut armed = false;
        let result = (|| {
            while !self.stop.load(Ordering::Acquire) {
                if self.passthrough()? != policy {
                    return Ok(());
                }
                if renewed.elapsed() >= Duration::from_millis(500) {
                    stream
                        .write_all(b"{\"type\":\"renew\"}\n")
                        .map_err(CaptureFailure::transport)?;
                    renewed = Instant::now();
                }
                if let Some(line) = reader.poll(stream)? {
                    let message = decode_message(&line)?;
                    last_received = Instant::now();
                    match message {
                        Message::Report {
                            usages,
                            original_blocked,
                            passthrough,
                        } => {
                            if !armed {
                                return Err("原生接管尚未完成续租确认，未执行工具箱动作。".into());
                            }
                            if !original_blocked {
                                return Err(
                                    "原始按键未确认屏蔽，已停止工具箱动作并恢复基本通道。".into()
                                );
                            }
                            let report = validate_report(usages, passthrough, policy)?;
                            self.publish_report(report, &mut held);
                        }
                        Message::Alive => {
                            if !armed {
                                // HELLO confirms installation; the renew ACK proves
                                // the native lease is active before switching sources.
                                self.voice_f5.set_native_exclusive(true);
                                let _ = self.sender.send(ButtonInput::ReportChannel(true));
                                crate::infrastructure::debug_qa::trace!(
                                    "remote-report state=ready"
                                );
                                self.update(|state| state.report_capture.state = "listening");
                                armed = true;
                            }
                        }
                        _ => return Err("报告层会话收到非预期消息。".into()),
                    }
                }
                if last_received.elapsed() >= Duration::from_secs(3) {
                    return Err(CaptureFailure::Retryable(
                        "报告层代理未续报，已停止本次捕获。".to_owned(),
                    ));
                }
            }
            Ok(())
        })();
        self.voice_f5.observe_native_f5(false);
        // End the report channel instead of synthesizing an empty snapshot:
        // switching the channel off cancels active holds while moving any
        // still-held keys into the merger's blocked set so a reconnect cannot
        // fire a duplicate press or restart a cancelled shutdown countdown.
        let _ = self.sender.send(ButtonInput::ReportChannel(false));
        result
    }

    fn publish_report(&self, report: ValidatedReport, held: &mut BTreeSet<ReportButton>) {
        self.voice_f5
            .observe_native_f5(report.captured.contains(&ReportButton::Voice));
        let native_directions = report
            .observed
            .difference(&report.captured)
            .map(|button| button.as_str())
            .filter(|button| matches!(*button, "left" | "right"))
            .collect::<Vec<_>>();
        if !native_directions.is_empty()
            || held
                .iter()
                .any(|button| matches!(button.as_str(), "left" | "right"))
        {
            let _ = self
                .sender
                .send(ButtonInput::NativeDirections(native_directions));
        }
        let _ = self.sender.send(ButtonInput::ReportSnapshot(
            report
                .captured
                .iter()
                .filter(|button| **button != ReportButton::Voice)
                .map(|button| button.as_str())
                .collect(),
        ));
        let native_press = report
            .observed
            .difference(held)
            .find(|button| !report.captured.contains(button))
            .copied();
        *held = report.observed;
        self.update(|state| {
            let capture = &mut state.report_capture;
            capture.report_count = capture.report_count.saturating_add(1);
            if !held.is_empty() {
                capture.state = "observed";
            }
            if !report.captured.is_empty() {
                capture.suppressed_report_count = capture.suppressed_report_count.saturating_add(1);
            }
            if let Some(button) = native_press {
                state.runtime.last_button = Some(button.as_str().to_owned());
            }
            for button in held.iter() {
                if !capture
                    .observed_buttons
                    .iter()
                    .any(|id| id == button.as_str())
                {
                    capture.observed_buttons.push(button.as_str().to_owned());
                }
            }
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ReportButton {
    VolumeUp,
    VolumeDown,
    Back,
    Ok,
    Tv,
    Home,
    Right,
    Left,
    Down,
    Up,
    Menu,
    Power,
    Mute,
    Voice,
}

impl ReportButton {
    fn as_str(self) -> &'static str {
        match self {
            Self::VolumeUp => "volume_up",
            Self::VolumeDown => "volume_down",
            Self::Back => "back",
            Self::Ok => "ok",
            Self::Tv => "tv",
            Self::Home => "home",
            Self::Right => "right",
            Self::Left => "left",
            Self::Down => "down",
            Self::Up => "up",
            Self::Menu => "menu",
            Self::Power => "power",
            Self::Mute => "volume_mute",
            Self::Voice => "voice",
        }
    }
}

fn report_button(usage: u16) -> Result<ReportButton, String> {
    Ok(match usage {
        0x80 => ReportButton::VolumeUp,
        0x81 => ReportButton::VolumeDown,
        0xf1 => ReportButton::Back,
        0x28 => ReportButton::Ok,
        0x35 => ReportButton::Tv,
        0x3e => ReportButton::Voice,
        0x4a => ReportButton::Home,
        0x4f => ReportButton::Right,
        0x50 => ReportButton::Left,
        0x51 => ReportButton::Down,
        0x52 => ReportButton::Up,
        0x65 => ReportButton::Menu,
        0x66 => ReportButton::Power,
        0x7f => ReportButton::Mute,
        _ => return Err("报告层包含非目标按键。".to_owned()),
    })
}

fn native_usages(settings: &RemoteVoiceSettings) -> Vec<u16> {
    TARGETS
        .into_iter()
        .filter(|usage| {
            let Ok(button) = report_button(*usage) else {
                return false;
            };
            settings.button_mappings.iter().any(|mapping| {
                mapping.button == button.as_str() && mapping.action == RemoteAction::Native
            })
        })
        .collect()
}

struct ValidatedReport {
    observed: BTreeSet<ReportButton>,
    captured: BTreeSet<ReportButton>,
}

fn validate_report(
    usages: Vec<u16>,
    passthrough: Vec<u16>,
    policy: &[u16],
) -> Result<ValidatedReport, String> {
    let mut expected: Vec<_> = usages
        .iter()
        .copied()
        .filter(|usage| policy.contains(usage))
        .collect();
    expected.sort_unstable();
    let mut declared = passthrough.clone();
    declared.sort_unstable();
    if declared != expected {
        return Err("报告层原生放行策略不匹配。".to_owned());
    }
    let observed = typed_usages(usages)?;
    let passed = typed_usages(passthrough)?;
    let captured = observed.difference(&passed).copied().collect();
    Ok(ValidatedReport { observed, captured })
}

fn typed_usages(usages: Vec<u16>) -> Result<BTreeSet<ReportButton>, String> {
    if usages.len() > 3 {
        return Err("报告层目标集合无效。".to_owned());
    }
    let mut result = BTreeSet::new();
    for usage in usages {
        let button = report_button(usage)?;
        if !result.insert(button) {
            return Err("报告层目标按键重复。".to_owned());
        }
    }
    Ok(result)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Message {
    Hello {
        token: String,
        pid: u32,
        targets: Vec<u16>,
        #[serde(rename = "hookReady")]
        hook_ready: bool,
        protocol: u32,
        backend: String,
        #[serde(rename = "captureMode")]
        capture_mode: String,
        passthrough: Vec<u16>,
    },
    Report {
        usages: Vec<u16>,
        #[serde(rename = "originalBlocked")]
        original_blocked: bool,
        passthrough: Vec<u16>,
    },
    Alive,
}

fn decode_message(line: &str) -> Result<Message, String> {
    serde_json::from_str(line).map_err(|_| "报告层协议数据无效。".to_owned())
}

#[derive(Default)]
struct LineReader {
    pending: Vec<u8>,
}

impl LineReader {
    fn poll(&mut self, stream: &mut TcpStream) -> Result<Option<String>, CaptureFailure> {
        if let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            return String::from_utf8(line)
                .map(Some)
                .map_err(|_| CaptureFailure::Permanent("报告层消息编码无效。".to_owned()));
        }
        let mut bytes = [0; 512];
        match stream.read(&mut bytes) {
            Ok(0) => return Err(CaptureFailure::Retryable("报告层连接已关闭。".to_owned())),
            Ok(count) => self.pending.extend_from_slice(&bytes[..count]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(CaptureFailure::transport(error)),
        }
        if self.pending.len() > 1024 {
            return Err(CaptureFailure::Permanent(
                "报告层消息超过长度限制。".to_owned(),
            ));
        }
        Ok(None)
    }
}

fn accept_authenticated(
    listener: &TcpListener,
    token: &str,
    pid: u32,
    stop: &AtomicBool,
    passthrough: &[u16],
) -> Result<TcpStream, CaptureFailure> {
    accept_authenticated_with_timeouts(
        listener,
        token,
        pid,
        stop,
        Duration::from_secs(10),
        Duration::from_secs(3),
        passthrough,
    )
}

fn accept_authenticated_with_timeouts(
    listener: &TcpListener,
    token: &str,
    pid: u32,
    stop: &AtomicBool,
    accept_timeout: Duration,
    hello_timeout: Duration,
    passthrough: &[u16],
) -> Result<TcpStream, CaptureFailure> {
    let deadline = Instant::now() + accept_timeout;
    while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, address)) => {
                if !address.ip().is_loopback() {
                    continue;
                }
                stream
                    .set_nonblocking(false)
                    .map_err(CaptureFailure::transport)?;
                stream
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .map_err(CaptureFailure::transport)?;
                stream
                    .set_write_timeout(Some(Duration::from_millis(200)))
                    .map_err(CaptureFailure::transport)?;
                let mut reader = LineReader::default();
                let hello_deadline = Instant::now() + hello_timeout;
                while !stop.load(Ordering::Acquire) && Instant::now() < hello_deadline {
                    if let Some(line) = reader.poll(&mut stream)? {
                        authenticate_hello(decode_message(&line)?, token, pid, passthrough)?;
                        return Ok(stream);
                    }
                }
                return Err(CaptureFailure::Retryable(
                    "报告层 TCP 已连接，但未及时收到完整 HELLO；代理初始化或发送阶段未完成。"
                        .to_owned(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(error) => return Err(CaptureFailure::transport(error)),
        }
    }
    Err(CaptureFailure::Retryable(
        "报告层未建立 TCP 连接；原生组件初始化或本地连接阶段未完成。".to_owned(),
    ))
}

fn authenticate_hello(
    message: Message,
    token: &str,
    pid: u32,
    expected_passthrough: &[u16],
) -> Result<(), String> {
    match message {
        Message::Hello {
            token: supplied,
            pid: supplied_pid,
            targets,
            hook_ready,
            protocol,
            backend,
            capture_mode,
            passthrough,
        } if supplied == token
            && supplied_pid == pid
            && targets == TARGETS
            && hook_ready
            && protocol == 3
            && backend == "native-rust-v3"
            && capture_mode == "selective"
            && passthrough == expected_passthrough =>
        {
            Ok(())
        }
        _ => Err("报告层代理鉴权或钩子初始化未完成。".to_owned()),
    }
}

struct RuntimeFiles {
    dll: PathBuf,
    config: PathBuf,
}

fn prepare_runtime(
    data_root: &Path,
    address: u64,
    pid: u32,
    port: u16,
    token: &str,
    passthrough: &[u16],
) -> Result<RuntimeFiles, String> {
    retire_legacy_agents(data_root, address)?;
    // A mapped DLL cannot be overwritten; its content identity also selects
    // the component directory when a later application build changes the DLL.
    let directory = data_root.join(format!(
        "native/remote-buttons/{address:012X}/native-{}",
        &native::AGENT_SHA256[..16]
    ));
    fs::create_dir_all(&directory).map_err(io_error)?;
    let dll = directory.join("opendesktools-remote-input-agent.dll");
    ensure_runtime_dll(native::AGENT_BYTES, &dll, native::AGENT_SHA256)?;
    let config = directory.join(format!(
        "session-{}-{}.json",
        std::process::id(),
        FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    write_runtime_file(
        &config,
        serde_json::json!({"protocol":3,"pid":pid,"port":port,"token":token,"passthrough":passthrough})
            .to_string()
            .as_bytes(),
    )
    .map_err(io_error)?;
    Ok(RuntimeFiles { dll, config })
}

fn retire_legacy_agents(data_root: &Path, address: u64) -> Result<(), String> {
    let directory = data_root.join(format!("native/remote-buttons/{address:012X}"));
    for name in [
        "agent.js",
        "agent-v2/agent.js",
        "startup-relative-probe/agent.js",
    ] {
        let path = directory.join(name);
        if path.exists() {
            write_runtime_file(&path, INACTIVE_SCRIPT.as_bytes()).map_err(io_error)?;
        }
    }
    Ok(())
}

fn ensure_runtime_dll(source: &[u8], destination: &Path, expected_sha: &str) -> Result<(), String> {
    let bytes = if destination.exists() {
        fs::read(destination).map_err(|_| "原生按键组件不可读取。".to_owned())?
    } else {
        source.to_vec()
    };
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if actual != expected_sha {
        return Err("报告层组件校验失败，未加载或覆盖现有文件。".to_owned());
    }
    if !destination.exists() {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(io_error)?;
        file.write_all(&bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
    }
    Ok(())
}

fn write_runtime_file(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    let nonce = FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_extension(format!("{}.{}.tmp", std::process::id(), nonce));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn io_error(error: std::io::Error) -> String {
    format!("报告层本地通信或文件操作失败：{error}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::{
        keyboard_hook::KeyboardHookBroker, remote_voice::RemoteVoiceService,
        storage::StorageService,
    };

    fn recovery_session() -> (
        tempfile::TempDir,
        CaptureSession,
        mpsc::Receiver<ButtonInput>,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut state = service.shared.lock().unwrap();
            state.settings.enabled = true;
            state.settings.enhanced_buttons_enabled = true;
            for mapping in &mut state.settings.button_mappings {
                mapping.action = RemoteAction::None;
            }
        }
        let (sender, receiver) = mpsc::channel();
        let session = CaptureSession {
            address: 1,
            data_root: directory.path().to_owned(),
            shared: Arc::clone(&service.shared),
            sink: Arc::new(|_| Ok(())),
            sender,
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            stop: Arc::new(AtomicBool::new(false)),
        };
        (directory, session, receiver)
    }

    #[test]
    fn connection_reset_10054_retries_but_files_permissions_and_bad_protocol_do_not() {
        assert!(matches!(
            CaptureFailure::transport(std::io::Error::from_raw_os_error(10054)),
            CaptureFailure::Retryable(_)
        ));
        assert!(matches!(
            CaptureFailure::transport(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "denied"
            )),
            CaptureFailure::Permanent(_)
        ));
        assert!(matches!(
            CaptureFailure::from("invalid authenticated policy"),
            CaptureFailure::Permanent(_)
        ));
    }

    #[test]
    fn socket_eof_reconnects_with_fresh_authentication_and_clears_each_old_source() {
        use std::io::{BufRead, BufReader};
        let (_directory, session, receiver) = recovery_session();
        let mut attempts = 0;
        let mut waits = Vec::new();
        session.run_with_recovery(|| {
            attempts+=1; session.begin_session();
            let listener=TcpListener::bind(("127.0.0.1",0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let address=listener.local_addr().unwrap(); let token=format!("session-{attempts}");
            let client_token=token.clone();
            let client=std::thread::spawn(move || {
                let mut client=TcpStream::connect(address).unwrap();
                client.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let hello=serde_json::json!({"type":"hello","token":client_token,"pid":42,"targets":TARGETS,"hookReady":true,"protocol":3,"backend":"native-rust-v3","captureMode":"selective","passthrough":[]});
                writeln!(client,"{hello}").unwrap();
                let mut renew=String::new(); BufReader::new(client.try_clone().unwrap()).read_line(&mut renew).unwrap();
                assert!(renew.contains("renew"));
                client.write_all(b"{\"type\":\"alive\"}\n{\"type\":\"report\",\"usages\":[128],\"originalBlocked\":true,\"passthrough\":[]}\n").unwrap();
                client.shutdown(std::net::Shutdown::Write).unwrap();
            });
            let mut stream=accept_authenticated(&listener,&token,42,&session.stop,&[])?;
            session.update(|state| state.report_capture.capture_mode=Some("selective"));
            let result=session.receive_reports(&mut stream,&[]); client.join().unwrap();
            assert!(matches!(result,Err(CaptureFailure::Retryable(_))));
            if attempts==2 {session.stop.store(true,Ordering::Release);}
            result
        },|delay| {
            waits.push(delay);
            session.voice_f5.set_enabled(true);
            assert!(session.voice_f5.observe_atvv_control(4),"the failed native source must already be released");
            session.voice_f5.set_enabled(false);
            let state=session.shared.lock().unwrap();
            assert_eq!(state.report_capture.state,"starting"); assert!(state.report_capture.host_pid.is_none());
            assert!(!state.report_capture.component_loaded);
        }).unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(waits, [Duration::from_secs(2)]);
        let events = receiver.try_iter().collect::<Vec<_>>();
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, ButtonInput::ReportChannel(true)))
                .count(),
            2
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, ButtonInput::ReportChannel(false)))
                .count(),
            2
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e,ButtonInput::ReportSnapshot(keys) if keys==&["volume_up"]))
                .count(),
            2
        );
        assert_eq!(
            session.shared.lock().unwrap().report_capture.report_count,
            2
        );
    }

    #[test]
    fn report_recovery_backs_off_resets_after_ready_and_reads_current_enable_flags() {
        let (_directory, session, _receiver) = recovery_session();
        let mut attempts = 0;
        let mut waits = Vec::new();
        session
            .run_with_recovery(
                || {
                    attempts += 1;
                    if attempts == 5 {
                        session.update(|s| s.report_capture.capture_mode = Some("selective"));
                    }
                    if attempts == 6 {
                        session.stop.store(true, Ordering::Release);
                        return Ok(());
                    }
                    Err(CaptureFailure::Retryable("host unavailable".to_owned()))
                },
                |delay| waits.push(delay),
            )
            .unwrap();
        assert_eq!(waits, [2, 5, 10, 10, 2].map(Duration::from_secs));
        for cancel in 0..3 {
            let (_directory, session, _receiver) = recovery_session();
            let mut attempts = 0;
            session
                .run_with_recovery(
                    || {
                        attempts += 1;
                        Err(CaptureFailure::Retryable("gone".to_owned()))
                    },
                    |_| match cancel {
                        0 => session.stop.store(true, Ordering::Release),
                        1 => session.shared.lock().unwrap().settings.enabled = false,
                        _ => {
                            session
                                .shared
                                .lock()
                                .unwrap()
                                .settings
                                .enhanced_buttons_enabled = false
                        }
                    },
                )
                .unwrap();
            assert_eq!(attempts, 1);
        }
    }

    #[test]
    fn report_permanent_failure_is_visible_and_never_reloads_a_component() {
        let (_directory, session, _receiver) = recovery_session();
        let result = session.run_with_recovery(
            || Err(CaptureFailure::Permanent("access denied".to_owned())),
            |_| panic!("no permanent retry"),
        );
        assert_eq!(result.unwrap_err(), "access denied");
    }

    #[test]
    fn real_report_retry_wait_is_promptly_cancelled_on_stop() {
        let (_directory, session, _receiver) = recovery_session();
        let stop = Arc::clone(&session.stop);
        let start = Instant::now();
        let worker = std::thread::spawn(move || session.wait_retry(Duration::from_secs(10)));
        std::thread::sleep(Duration::from_millis(20));
        stop.store(true, Ordering::Release);
        worker.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn new_report_session_resets_load_confirmation_but_keeps_connection_observations() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        service.shared.lock().unwrap().report_capture = ReportCaptureSnapshot {
            state: "error",
            error: Some("previous session".to_owned()),
            host_pid: Some(42),
            component_loaded: true,
            backend: Some("native_rust"),
            capture_mode: Some("selective"),
            observed_buttons: vec!["home".to_owned()],
            report_count: 2,
            suppressed_report_count: 1,
        };
        let (sender, _) = mpsc::channel();
        let session = CaptureSession {
            address: 1,
            data_root: directory.path().to_owned(),
            shared: Arc::clone(&service.shared),
            sink: Arc::new(|_| Ok(())),
            sender,
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            stop: Arc::new(AtomicBool::new(false)),
        };
        session.begin_session();
        let capture = service.snapshot().unwrap().report_capture;
        assert_eq!(capture.state, "starting");
        assert!(capture.error.is_none());
        assert!(capture.host_pid.is_none());
        assert!(!capture.component_loaded);
        assert!(capture.capture_mode.is_none());
        assert_eq!(capture.backend, Some("native_rust"));
        assert_eq!(capture.observed_buttons, ["home"]);
        assert_eq!(capture.report_count, 2);
        assert_eq!(capture.suppressed_report_count, 1);
    }

    #[test]
    fn native_direction_reports_only_observe_release_and_never_dispatch_a_mapped_arrow() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        let (sender, receiver) = mpsc::channel();
        let session = CaptureSession {
            address: 1,
            data_root: directory.path().to_owned(),
            shared: Arc::clone(&service.shared),
            sink: Arc::new(|_| Ok(())),
            sender,
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let mut held = BTreeSet::new();
        for (usages, passed) in [(vec![0x50], vec![0x50]), (vec![], vec![])] {
            session.publish_report(validate_report(usages, passed, &[0x50]).unwrap(), &mut held);
        }
        let events: Vec<_> = receiver.try_iter().collect();
        assert_eq!(events.len(), 4);
        assert!(matches!(&events[0], ButtonInput::NativeDirections(keys) if keys == &["left"]));
        assert!(matches!(&events[1], ButtonInput::ReportSnapshot(keys) if keys.is_empty()));
        assert!(matches!(&events[2], ButtonInput::NativeDirections(keys) if keys.is_empty()));
        assert!(matches!(&events[3], ButtonInput::ReportSnapshot(keys) if keys.is_empty()));
    }

    #[test]
    fn native_and_mapped_reports_keep_observation_but_only_dispatch_captured_keys() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        for mapping in &mut service.shared.lock().unwrap().settings.button_mappings {
            mapping.action = if mapping.button == "home" {
                RemoteAction::Native
            } else {
                RemoteAction::None
            };
        }
        let (sender, receiver) = mpsc::channel();
        let session = CaptureSession {
            address: 1,
            data_root: directory.path().to_owned(),
            shared: Arc::clone(&service.shared),
            sink: Arc::new(|_| Ok(())),
            sender,
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        client.write_all(b"{\"type\":\"alive\"}\n{\"type\":\"report\",\"usages\":[74],\"originalBlocked\":true,\"passthrough\":[74]}\n{\"type\":\"report\",\"usages\":[62,74,128],\"originalBlocked\":true,\"passthrough\":[74]}\n").unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(session.receive_reports(&mut server, &[0x4a]).is_err());
        let events: Vec<_> = receiver.try_iter().collect();
        assert!(matches!(&events[0], ButtonInput::ReportChannel(true)));
        assert!(matches!(&events[1],ButtonInput::ReportSnapshot(keys) if keys.is_empty()));
        assert!(matches!(&events[2],ButtonInput::ReportSnapshot(keys) if keys == &["volume_up"]));
        assert!(matches!(&events[3], ButtonInput::ReportChannel(false)));
        let snapshot = service.snapshot().unwrap();
        assert_eq!(snapshot.runtime.last_button.as_deref(), Some("home"));
        assert_eq!(snapshot.report_capture.report_count, 2);
        assert_eq!(snapshot.report_capture.suppressed_report_count, 1);
        assert!(snapshot
            .report_capture
            .observed_buttons
            .contains(&"home".to_owned()));
    }

    #[test]
    fn native_policy_change_ends_only_the_report_session_before_a_new_mapped_press() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        for mapping in &mut service.shared.lock().unwrap().settings.button_mappings {
            mapping.action = RemoteAction::None;
        }
        let (sender, receiver) = mpsc::channel();
        let session = CaptureSession {
            address: 1,
            data_root: directory.path().to_owned(),
            shared: Arc::clone(&service.shared),
            sink: Arc::new(|_| Ok(())),
            sender,
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        client.write_all(b"{\"type\":\"alive\"}\n").unwrap();
        let thread = std::thread::spawn(move || {
            assert!(session.receive_reports(&mut server, &[]).is_ok());
        });
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(1)).unwrap(),
            ButtonInput::ReportChannel(true)
        ));
        service
            .shared
            .lock()
            .unwrap()
            .settings
            .button_mappings
            .iter_mut()
            .find(|m| m.button == "home")
            .unwrap()
            .action = RemoteAction::Native;
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(1)).unwrap(),
            ButtonInput::ReportChannel(false)
        ));
        thread.join().unwrap();
        assert!(receiver.try_iter().next().is_none());
    }

    #[test]
    fn native_defaults_disable_and_mapping_policies_are_separate_and_voice_stays_captured() {
        let mut settings = RemoteVoiceSettings::default();
        assert_eq!(
            native_usages(&settings),
            TARGETS
                .into_iter()
                .filter(|usage| *usage != 0x3e)
                .collect::<Vec<_>>()
        );
        for mapping in &mut settings.button_mappings {
            mapping.action = RemoteAction::None;
        }
        settings
            .button_mappings
            .iter_mut()
            .find(|m| m.button == "home")
            .unwrap()
            .action = RemoteAction::Native;
        let policy = native_usages(&settings);
        assert_eq!(policy, [0x4a]);
        let report = validate_report(vec![0x3e, 0x4a, 0x80], vec![0x4a], &policy).unwrap();
        assert_eq!(report.observed.len(), 3);
        assert_eq!(
            report.captured,
            BTreeSet::from([ReportButton::Voice, ReportButton::VolumeUp])
        );
        for declared in [vec![], vec![0x3e], vec![0x4a, 0x4a], vec![0x4a, 0x80]] {
            assert!(validate_report(vec![0x3e, 0x4a, 0x80], declared, &policy).is_err());
        }
        assert!(validate_report(vec![0x4a], vec![0x4a], &policy)
            .unwrap()
            .captured
            .is_empty());
    }

    #[test]
    fn protocol_accepts_only_authenticated_ready_host_and_typed_target_reports() {
        let hello = |token: &str, pid, targets, hook_ready| Message::Hello {
            token: token.to_owned(),
            pid,
            targets,
            hook_ready,
            protocol: 3,
            backend: "native-rust-v3".to_owned(),
            capture_mode: "selective".to_owned(),
            passthrough: Vec::new(),
        };
        assert!(authenticate_hello(
            hello("secret", 42, TARGETS.to_vec(), true),
            "secret",
            42,
            &[]
        )
        .is_ok());
        for message in [
            hello("wrong", 42, TARGETS.to_vec(), true),
            hello("secret", 43, TARGETS.to_vec(), true),
            hello("secret", 42, vec![0x52], true),
            hello("secret", 42, TARGETS.to_vec(), false),
            Message::Alive,
        ] {
            assert!(authenticate_hello(message, "secret", 42, &[]).is_err());
        }
        for expected in [vec![0x4a], vec![]] {
            let mut selected = hello("secret", 42, TARGETS.to_vec(), true);
            if let Message::Hello { passthrough, .. } = &mut selected {
                *passthrough = vec![0x4a];
            }
            assert_eq!(
                authenticate_hello(selected, "secret", 42, &expected).is_ok(),
                expected == [0x4a]
            );
        }
        let mut legacy = hello("secret", 42, TARGETS.to_vec(), true);
        if let Message::Hello {
            protocol,
            backend,
            capture_mode,
            ..
        } = &mut legacy
        {
            *protocol = 1;
            *backend = "native-rust-v1".to_owned();
            *capture_mode = "observe".to_owned();
        }
        assert!(authenticate_hello(legacy, "secret", 42, &[]).is_err());
        assert_eq!(typed_usages(vec![0x80, 0x81, 0xf1]).unwrap().len(), 3);
        assert!(typed_usages(vec![0x80, 0x80]).is_err());
        for usage in TARGETS {
            assert_eq!(typed_usages(vec![usage]).unwrap().len(), 1);
        }
        assert!(typed_usages(vec![0x99]).is_err());
        assert!(decode_message(r#"{"type":"report","usages":[128],"text":"ignored"}"#).is_err());
        assert!(decode_message(r#"{"type":"report","usages":[-1]}"#).is_err());
    }

    #[test]
    fn connection_timeout_distinguishes_no_tcp_from_connected_without_hello() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = AtomicBool::new(false);
        let not_connected = accept_authenticated_with_timeouts(
            &listener,
            "test-only",
            42,
            &stop,
            Duration::from_millis(30),
            Duration::from_millis(30),
            &[],
        )
        .unwrap_err();
        assert!(not_connected.to_string().contains("未建立 TCP"));
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let no_hello = accept_authenticated_with_timeouts(
            &listener,
            "test-only",
            42,
            &stop,
            Duration::from_millis(30),
            Duration::from_millis(30),
            &[],
        )
        .unwrap_err();
        assert!(no_hello.to_string().contains("TCP 已连接"));
        assert!(no_hello.to_string().contains("HELLO"));
        assert_ne!(not_connected, no_hello);
    }

    #[test]
    fn native_runtime_uses_embedded_component_and_distinct_session_configurations() {
        let directory = tempfile::tempdir().unwrap();
        let first = prepare_runtime(directory.path(), 1, 42, 1234, "token-1", &[]).unwrap();
        let second = prepare_runtime(directory.path(), 1, 42, 4321, "token-2", &[]).unwrap();
        assert_eq!(first.dll, second.dll);
        assert_ne!(first.config, second.config);
        assert_eq!(fs::read(&first.dll).unwrap(), native::AGENT_BYTES);
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(first.config).unwrap()).unwrap();
        assert_eq!(
            config,
            serde_json::json!({"protocol":3,"pid":42,"port":1234,"token":"token-1","passthrough":[]})
        );
    }

    #[test]
    fn report_session_releases_only_its_source_on_eof_and_exposes_only_observed_targets() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        for mapping in &mut service.shared.lock().unwrap().settings.button_mappings {
            mapping.action = RemoteAction::None;
        }
        let (sender, receiver) = mpsc::channel();
        let session = CaptureSession {
            address: 1,
            data_root: directory.path().to_owned(),
            shared: Arc::clone(&service.shared),
            sink: Arc::new(|_| Ok(())),
            sender,
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        server
            .set_write_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        client
            .write_all(b"{\"type\":\"alive\"}\n{\"type\":\"report\",\"usages\":[40,62,128],\"originalBlocked\":true,\"passthrough\":[]}\n")
            .unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(session.receive_reports(&mut server, &[]).is_err());
        let snapshot = service.snapshot().unwrap().report_capture;
        assert_eq!(snapshot.state, "observed");
        assert_eq!(snapshot.report_count, 1);
        assert_eq!(snapshot.suppressed_report_count, 1);
        assert_eq!(snapshot.observed_buttons, vec!["volume_up", "ok", "voice"]);
        assert!(!snapshot.component_loaded);
        let events: Vec<_> = receiver.try_iter().collect();
        assert_eq!(events.len(), 3);
        assert!(matches!(&events[0], ButtonInput::ReportChannel(true)));
        assert!(
            matches!(&events[1], ButtonInput::ReportSnapshot(buttons) if buttons == &["volume_up", "ok"])
        );
        assert!(matches!(&events[2], ButtonInput::ReportChannel(false)));
    }

    #[test]
    fn unconfirmed_lease_or_suppression_never_forwards_a_mapped_press() {
        for (payload, expected_error, armed) in [
            (b"{\"type\":\"report\",\"usages\":[79],\"originalBlocked\":true,\"passthrough\":[]}\n".as_slice(), "续租确认", false),
            (b"{\"type\":\"alive\"}\n{\"type\":\"report\",\"usages\":[79],\"originalBlocked\":false,\"passthrough\":[]}\n".as_slice(), "未确认屏蔽", true),
        ] {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        for mapping in &mut service.shared.lock().unwrap().settings.button_mappings { mapping.action = RemoteAction::None; }
        let (sender, receiver) = mpsc::channel();
        let session = CaptureSession {
            address: 1,
            data_root: directory.path().to_owned(),
            shared: Arc::clone(&service.shared),
            sink: Arc::new(|_| Ok(())),
            sender,
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        client.write_all(payload).unwrap();
        let error = session.receive_reports(&mut server, &[]).unwrap_err();
        assert!(error.to_string().contains(expected_error));
        let snapshot = service.snapshot().unwrap().report_capture;
        assert_eq!(snapshot.report_count, 0);
        assert_eq!(snapshot.suppressed_report_count, 0);
        assert!(snapshot.observed_buttons.is_empty());
        let events: Vec<_> = receiver.try_iter().collect();
        assert_eq!(events.len(), 1 + usize::from(armed));
        if armed { assert!(matches!(&events[0], ButtonInput::ReportChannel(true))); }
        assert!(matches!(events.last().unwrap(), ButtonInput::ReportChannel(false)));
        }
    }

    #[test]
    fn line_reader_is_bounded_and_retains_fragmented_messages() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        let mut reader = LineReader::default();
        client.write_all(b"{\"type\":").unwrap();
        assert!(reader.poll(&mut server).unwrap().is_none());
        client.write_all(b"\"alive\"}\n").unwrap();
        assert!(reader.poll(&mut server).unwrap().is_none());
        assert!(matches!(
            decode_message(&reader.poll(&mut server).unwrap().unwrap()).unwrap(),
            Message::Alive
        ));
        client.write_all(&[b'x'; 1025]).unwrap();
        assert!(reader.poll(&mut server).unwrap().is_none());
        assert!(reader.poll(&mut server).unwrap().is_none());
        assert!(reader.poll(&mut server).is_err());
    }

    #[test]
    fn legacy_scripts_are_deactivated_without_loading_their_components() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join("native/remote-buttons/000000000001/agent-v2/agent.js");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_runtime_file(&path, b"old fixture").unwrap();
        retire_legacy_agents(directory.path(), 1).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), INACTIVE_SCRIPT);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn runtime_dll_reuses_only_identical_hash_and_preserves_unknown_existing_component() {
        let directory = tempfile::tempdir().unwrap();
        let source = b"known component fixture";
        let destination = directory.path().join("runtime.dll");
        let hash = format!("{:x}", Sha256::digest(b"known component fixture"));
        ensure_runtime_dll(source, &destination, &hash).unwrap();
        ensure_runtime_dll(source, &destination, &hash).unwrap();
        fs::write(&destination, b"unknown").unwrap();
        assert!(ensure_runtime_dll(source, &destination, &hash).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"unknown");
    }
}
