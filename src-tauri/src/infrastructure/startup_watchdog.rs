//! Process-level startup health guard.
//!
//! Tauri creates WebView2 windows synchronously on its event-loop thread. A
//! broken or freshly updated WebView2 runtime can therefore leave the native
//! tray and hotkey hosts alive while setup never completes. The watchdog stays
//! outside that event loop and terminates the unhealthy task instance with a
//! non-zero exit code so Task Scheduler can start a clean replacement.

use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use super::diagnostics;

pub const UNHEALTHY_RUNTIME_EXIT_CODE: i32 = 12;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug)]
pub struct StartupWatchdog {
    // Clearing the stage marks completion, even if it precedes the worker's wait.
    stage: Mutex<Option<&'static str>>,
    ready: Condvar,
}

impl StartupWatchdog {
    pub fn start() -> Arc<Self> {
        let watchdog = Arc::new(Self::new());
        let worker = Arc::clone(&watchdog);
        let spawn_result = thread::Builder::new()
            .name("startup-watchdog".to_owned())
            .spawn(move || {
                if let Some(stage) = worker.wait_for_timeout(STARTUP_TIMEOUT) {
                    diagnostics::write_startup_health("timed_out", stage);
                    std::process::exit(UNHEALTHY_RUNTIME_EXIT_CODE);
                }
            });
        if let Err(error) = spawn_result {
            eprintln!("failed to start the startup watchdog: {error}");
        }
        watchdog
    }

    fn new() -> Self {
        Self {
            stage: Mutex::new(Some("tauri_builder")),
            ready: Condvar::new(),
        }
    }

    fn wait_for_timeout(&self, timeout: Duration) -> Option<&'static str> {
        let stage = self.stage.lock().unwrap_or_else(|err| err.into_inner());
        let (stage, _) = self
            .ready
            .wait_timeout_while(stage, timeout, |current| current.is_some())
            .unwrap_or_else(|err| err.into_inner());
        *stage
    }

    pub fn enter(&self, stage: &'static str) {
        if let Some(current) = self
            .stage
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_mut()
        {
            *current = stage;
        }
    }

    pub fn complete(&self) {
        *self.stage.lock().unwrap_or_else(|err| err.into_inner()) = None;
        self.ready.notify_one();
        diagnostics::write_startup_health("ready", "ready");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_reports_the_last_stage() {
        let watchdog = StartupWatchdog::new();
        watchdog.enter("clipboard_surface");
        assert_eq!(
            watchdog.wait_for_timeout(Duration::ZERO),
            Some("clipboard_surface")
        );
    }

    #[test]
    fn completion_releases_the_worker_without_waiting_for_the_deadline() {
        let watchdog = Arc::new(StartupWatchdog::new());
        let worker = Arc::clone(&watchdog);
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            tx.send(worker.wait_for_timeout(STARTUP_TIMEOUT)).unwrap();
        });
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(20)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        watchdog.complete();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), None);
        handle.join().unwrap();
        assert_eq!(watchdog.wait_for_timeout(Duration::ZERO), None);
    }
}
