use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::protocol::{self, Command, Config, Report, ReportMessage, MAX_LINE};

const LEASE_MS: u64 = 2000;
pub(crate) const REPORT_CAPACITY: usize = 64;

pub(crate) fn now_ms() -> u64 {
    static CLOCK: OnceLock<Instant> = OnceLock::new();
    CLOCK.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub(crate) struct CaptureState {
    pub stop: AtomicBool,
    expires_ms: AtomicU64,
    last_report: Mutex<Option<Report>>,
    sender: mpsc::SyncSender<Report>,
    pub passthrough: Vec<u16>,
}

impl CaptureState {
    pub fn new(sender: mpsc::SyncSender<Report>, passthrough: Vec<u16>) -> Self {
        Self {
            stop: AtomicBool::new(false),
            expires_ms: AtomicU64::new(0),
            last_report: Mutex::new(None),
            sender,
            passthrough,
        }
    }

    pub fn renew(&self, now: u64) {
        if !self.stop.load(Ordering::Acquire) {
            self.expires_ms
                .store(now.saturating_add(LEASE_MS), Ordering::Release);
        }
    }

    pub fn active(&self, now: u64) -> bool {
        let expires = self.expires_ms.load(Ordering::Acquire);
        !self.stop.load(Ordering::Acquire) && expires != 0 && now < expires
    }

    pub fn deactivate(&self) {
        self.stop.store(true, Ordering::Release);
        self.expires_ms.store(0, Ordering::Release);
    }

    pub fn commit_report(&self, report: Report, now: u64) -> bool {
        if !self.active(now) {
            return false;
        }
        let Ok(mut previous) = self.last_report.lock() else {
            self.deactivate();
            return false;
        };
        if !self.active(now) {
            return false;
        }
        if *previous == Some(report) {
            return true;
        }
        // A full queue ends the session instead of silently dropping a release.
        if self.sender.try_send(report).is_err() {
            self.deactivate();
            return false;
        }
        *previous = Some(report);
        true
    }
}

pub(crate) struct Running {
    pub state: Arc<CaptureState>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    pub fn spawn(config: Config) -> Result<Self, &'static str> {
        let (sender, receiver) = mpsc::sync_channel(REPORT_CAPACITY);
        let state = Arc::new(CaptureState::new(sender, config.passthrough.clone()));
        let worker_state = Arc::clone(&state);
        let thread = std::thread::Builder::new()
            .name("odt-remote-input-io".to_owned())
            .spawn(move || {
                let _ = run_io(&config, &worker_state, receiver);
                worker_state.deactivate();
            })
            .map_err(|_| "cannot start IO thread")?;
        Ok(Self {
            state,
            thread: Some(thread),
        })
    }

    pub fn stop_and_join(&mut self) -> bool {
        self.state.deactivate();
        let deadline = Instant::now() + Duration::from_secs(2);
        if let Some(thread) = self.thread.as_ref() {
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if !thread.is_finished() {
                return false;
            }
        }
        self.thread
            .take()
            .is_none_or(|thread| thread.join().is_ok())
    }
}

fn run_io(
    config: &Config,
    state: &CaptureState,
    reports: mpsc::Receiver<Report>,
) -> Result<(), &'static str> {
    let address = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, config.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))
        .map_err(|_| "connect failed")?;
    stream
        .set_nonblocking(false)
        .map_err(|_| "socket mode failed")?;
    stream.set_nodelay(true).map_err(|_| "socket mode failed")?;
    stream
        .set_read_timeout(Some(Duration::from_millis(20)))
        .map_err(|_| "read timeout failed")?;
    stream
        .set_write_timeout(Some(Duration::from_millis(200)))
        .map_err(|_| "write timeout failed")?;
    let result = (|| {
        write_line(&mut stream, &protocol::hello(config))?;
        let mut reader = LineReader::default();
        let connected = now_ms();
        while !state.stop.load(Ordering::Acquire) {
            if let Some(bytes) = reader.poll(&mut stream)? {
                match protocol::decode_command(&bytes)? {
                    Command::Renew {} => {
                        state.renew(now_ms());
                        stream
                            .write_all(b"{\"type\":\"alive\"}\n")
                            .map_err(|_| "write failed")?;
                    }
                    Command::Bye {} => break,
                }
            }
            let now = now_ms();
            if !state.active(now) && now.saturating_sub(connected) >= LEASE_MS {
                break;
            }
            for report in reports.try_iter() {
                if !state.active(now_ms()) {
                    break;
                }
                write_line(
                    &mut stream,
                    &ReportMessage {
                        r#type: "report",
                        usages: report.usages(),
                        passthrough: report
                            .usages()
                            .iter()
                            .copied()
                            .filter(|usage| state.passthrough.contains(usage))
                            .collect(),
                        original_blocked: true,
                    },
                )?;
            }
        }
        Ok(())
    })();
    state.deactivate();
    let _ = stream.shutdown(Shutdown::Both);
    result
}

fn write_line(stream: &mut TcpStream, value: &impl serde::Serialize) -> Result<(), &'static str> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| "encode failed")?;
    if bytes.len() >= MAX_LINE {
        return Err("message exceeds limit");
    }
    bytes.push(b'\n');
    stream.write_all(&bytes).map_err(|_| "write failed")
}

#[derive(Default)]
struct LineReader {
    pending: Vec<u8>,
}

impl LineReader {
    fn poll(&mut self, stream: &mut TcpStream) -> Result<Option<Vec<u8>>, &'static str> {
        if let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            if end >= MAX_LINE {
                return Err("line exceeds limit");
            }
            let mut line: Vec<u8> = self.pending.drain(..=end).collect();
            line.pop();
            return Ok(Some(line));
        }
        let mut buffer = [0; 512];
        match stream.read(&mut buffer) {
            Ok(0) => return Err("EOF"),
            Ok(count) => self.pending.extend_from_slice(&buffer[..count]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Err("read failed"),
        }
        if self.pending.len() > MAX_LINE {
            return Err("line exceeds limit");
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn report(usage: u16) -> Report {
        protocol::decode_report(
            &[0, 0, 0, 0, 2, 1, 0, 0],
            &[1, 0, 0, usage as u8, (usage >> 8) as u8, 0, 0, 0, 0],
        )
        .unwrap()
    }

    #[test]
    fn lease_first_real_empty_report_dedup_and_overflow_stop_are_production_state() {
        let (sender, receiver) = mpsc::sync_channel(REPORT_CAPACITY);
        let state = CaptureState::new(sender, Vec::new());
        assert!(!state.commit_report(report(128), 1));
        assert!(receiver.try_recv().is_err());
        state.renew(10);
        assert!(state.active(2009));
        assert!(!state.active(2010));
        assert!(state.commit_report(report(0), 11));
        assert!(state.commit_report(report(0), 12));
        assert!(receiver.try_recv().unwrap().usages().is_empty());
        assert!(receiver.try_recv().is_err());
        for index in 0..=REPORT_CAPACITY {
            state.commit_report(report(if index % 2 == 0 { 128 } else { 129 }), 20);
        }
        assert!(state.stop.load(Ordering::Acquire));
        state.renew(21);
        assert!(!state.active(22));
    }

    #[test]
    fn io_thread_handshakes_renews_reports_real_state_and_joins_on_bye() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let config = Config {
            protocol: 3,
            pid: 42,
            port: listener.local_addr().unwrap().port(),
            token: "test-only".to_owned(),
            passthrough: vec![0x4a],
        };
        let mut running = Running::spawn(config).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut reader = BufReader::new(peer.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let hello: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(hello["backend"], "native-rust-v3");
        assert_eq!(hello["protocol"], 3);
        assert_eq!(hello["captureMode"], "selective");
        assert_eq!(hello["passthrough"], serde_json::json!([0x4a]));
        peer.write_all(b"{\"type\":\"renew\"}\n").unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("alive"));
        assert!(running.state.active(now_ms()));
        assert!(running.state.commit_report(
            protocol::decode_report(
                &[0, 0, 0, 0, 2, 1, 0, 0],
                &[1, 0, 0, 0x3e, 0, 0x4a, 0, 0x80, 0]
            )
            .unwrap(),
            now_ms()
        ));
        line.clear();
        reader.read_line(&mut line).unwrap();
        let message: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["usages"], serde_json::json!([0x3e, 0x4a, 0x80]));
        assert_eq!(message["originalBlocked"], true);
        assert_eq!(message["passthrough"], serde_json::json!([0x4a]));
        peer.write_all(b"{\"type\":\"bye\"}\n").unwrap();
        assert!(running.stop_and_join());
        assert!(!running.state.active(now_ms()));
    }

    #[test]
    fn io_thread_never_sends_an_initial_synthetic_report_and_expires_without_renew() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let config = Config {
            protocol: 3,
            pid: 42,
            port: listener.local_addr().unwrap().port(),
            token: "test-only".to_owned(),
            passthrough: Vec::new(),
        };
        let mut running = Running::spawn(config).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reader = BufReader::new(peer);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        line.clear();
        assert_eq!(reader.read_line(&mut line).unwrap(), 0);
        assert!(running.stop_and_join());
        assert!(!running.state.active(now_ms()));
    }
}
