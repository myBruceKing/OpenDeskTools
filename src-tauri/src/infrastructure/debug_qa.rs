use std::ffi::OsString;
use std::time::Duration;

use thiserror::Error;

const OPEN_CLIPBOARD_SURFACE_AFTER_MS: &str = "--qa-open-clipboard-surface-after-ms";
const SCREENSHOT_PROBE: &str = "--qa-screenshot-probe";
const REMOTE_VOICE_FIXTURE: &str = "--qa-remote-voice-fixture";
const SHOW_MAIN_WINDOW: &str = "--qa-show-main-window";
const MINIMUM_MAIN_WINDOW: &str = "--qa-minimum-main-window";
const MAX_QA_DELAY_MS: u64 = 300_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DebugQaOptions {
    pub open_clipboard_surface_after: Option<Duration>,
    pub screenshot_probe: bool,
    pub show_main_window: bool,
    pub minimum_main_window: bool,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DebugQaArgumentError {
    #[error("QA arguments are available only in debug builds")]
    UnavailableInRelease,
    #[error("{OPEN_CLIPBOARD_SURFACE_AFTER_MS} requires a millisecond value")]
    MissingDelay,
    #[error("{OPEN_CLIPBOARD_SURFACE_AFTER_MS} may only be provided once")]
    DuplicateDelay,
    #[error("{SCREENSHOT_PROBE} may only be provided once")]
    DuplicateScreenshotProbe,
    #[error("{REMOTE_VOICE_FIXTURE} requires empty, missing-route, connect-error, long-text, receiving, read-error or loading; provide it once using =")]
    InvalidRemoteVoiceFixture,
    #[error("{SHOW_MAIN_WINDOW} may only be provided once")]
    DuplicateShowMainWindow,
    #[error("{MINIMUM_MAIN_WINDOW} may only be provided once")]
    DuplicateMinimumMainWindow,
    #[error(
        "{OPEN_CLIPBOARD_SURFACE_AFTER_MS} must be an integer from 0 through {MAX_QA_DELAY_MS}"
    )]
    InvalidDelay,
}

pub fn parse(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<DebugQaOptions, DebugQaArgumentError> {
    parse_with_build_mode(arguments, cfg!(debug_assertions))
}

fn parse_with_build_mode(
    arguments: impl IntoIterator<Item = OsString>,
    debug_enabled: bool,
) -> Result<DebugQaOptions, DebugQaArgumentError> {
    let mut arguments = arguments.into_iter();
    let _executable = arguments.next();
    let mut delay = None;
    let mut screenshot_probe = false;
    let mut remote_voice_fixture = false;
    let mut show_main_window = false;
    let mut minimum_main_window = false;
    while let Some(argument) = arguments.next() {
        if argument == MINIMUM_MAIN_WINDOW {
            if !debug_enabled {
                return Err(DebugQaArgumentError::UnavailableInRelease);
            }
            if minimum_main_window {
                return Err(DebugQaArgumentError::DuplicateMinimumMainWindow);
            }
            minimum_main_window = true;
            continue;
        }
        if argument == SHOW_MAIN_WINDOW {
            if !debug_enabled {
                return Err(DebugQaArgumentError::UnavailableInRelease);
            }
            if show_main_window {
                return Err(DebugQaArgumentError::DuplicateShowMainWindow);
            }
            show_main_window = true;
            continue;
        }
        if argument
            .to_str()
            .is_some_and(|value| value.starts_with(REMOTE_VOICE_FIXTURE))
        {
            if !debug_enabled {
                return Err(DebugQaArgumentError::UnavailableInRelease);
            }
            let valid = argument
                .to_str()
                .and_then(|value| value.strip_prefix("--qa-remote-voice-fixture="))
                .is_some_and(|value| {
                    matches!(
                        value,
                        "empty"
                            | "missing-route"
                            | "connect-error"
                            | "long-text"
                            | "receiving"
                            | "read-error"
                            | "loading"
                    )
                });
            if !valid || remote_voice_fixture {
                return Err(DebugQaArgumentError::InvalidRemoteVoiceFixture);
            }
            remote_voice_fixture = true;
            continue;
        }
        if argument == SCREENSHOT_PROBE {
            if !debug_enabled {
                return Err(DebugQaArgumentError::UnavailableInRelease);
            }
            if screenshot_probe {
                return Err(DebugQaArgumentError::DuplicateScreenshotProbe);
            }
            screenshot_probe = true;
            continue;
        }
        let value = if argument == OPEN_CLIPBOARD_SURFACE_AFTER_MS {
            Some(arguments.next().ok_or(DebugQaArgumentError::MissingDelay)?)
        } else {
            argument
                .to_str()
                .and_then(|value| {
                    value.strip_prefix(&format!("{OPEN_CLIPBOARD_SURFACE_AFTER_MS}="))
                })
                .map(OsString::from)
        };
        let Some(value) = value else {
            continue;
        };
        if !debug_enabled {
            return Err(DebugQaArgumentError::UnavailableInRelease);
        }
        if delay.is_some() {
            return Err(DebugQaArgumentError::DuplicateDelay);
        }
        let value = value
            .to_str()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value <= MAX_QA_DELAY_MS)
            .ok_or(DebugQaArgumentError::InvalidDelay)?;
        delay = Some(Duration::from_millis(value));
    }
    Ok(DebugQaOptions {
        open_clipboard_surface_after: delay,
        screenshot_probe,
        show_main_window,
        minimum_main_window,
    })
}

#[cfg(debug_assertions)]
macro_rules! trace {
    ($message:expr) => {
        $crate::infrastructure::debug_qa::write_trace($message)
    };
}

#[cfg(not(debug_assertions))]
macro_rules! trace {
    ($message:expr) => {{
        if false {
            let _ = &$message;
        }
    }};
}

pub(crate) use trace;

#[cfg(debug_assertions)]
pub(crate) fn write_trace(message: impl AsRef<str>) {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::sync::{Mutex, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TRACE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    let line = format!("{timestamp_ms} {}\n", message.as_ref());
    eprint!("[clipboard-surface-qa] {line}");
    let Ok(_guard) = TRACE_LOCK.get_or_init(|| Mutex::new(())).lock() else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(trace_path())
    {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

#[cfg(debug_assertions)]
pub fn trace_path() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "OpenDeskTools-clipboard-surface-qa-{}.log",
        std::process::id()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_voice_fixtures_are_explicit_and_unavailable_in_release() {
        assert!(
            parse_with_build_mode(args(&[MINIMUM_MAIN_WINDOW]), true)
                .unwrap()
                .minimum_main_window
        );
        assert_eq!(
            parse_with_build_mode(args(&[MINIMUM_MAIN_WINDOW]), false),
            Err(DebugQaArgumentError::UnavailableInRelease)
        );
        assert_eq!(
            parse_with_build_mode(args(&[MINIMUM_MAIN_WINDOW, MINIMUM_MAIN_WINDOW]), true),
            Err(DebugQaArgumentError::DuplicateMinimumMainWindow)
        );
        assert!(
            parse_with_build_mode(args(&[SHOW_MAIN_WINDOW]), true)
                .unwrap()
                .show_main_window
        );
        assert_eq!(
            parse_with_build_mode(args(&[SHOW_MAIN_WINDOW]), false),
            Err(DebugQaArgumentError::UnavailableInRelease)
        );
        for mode in [
            "empty",
            "missing-route",
            "connect-error",
            "long-text",
            "receiving",
            "read-error",
            "loading",
        ] {
            let option = format!("--qa-remote-voice-fixture={mode}");
            assert!(parse_with_build_mode(args(&[&option]), true).is_ok());
            assert_eq!(
                parse_with_build_mode(args(&[&option]), false),
                Err(DebugQaArgumentError::UnavailableInRelease)
            );
        }
        assert_eq!(
            parse_with_build_mode(args(&["--qa-remote-voice-fixture=unknown"]), true),
            Err(DebugQaArgumentError::InvalidRemoteVoiceFixture)
        );
        assert_eq!(
            parse_with_build_mode(
                args(&[
                    "--qa-remote-voice-fixture=empty",
                    "--qa-remote-voice-fixture=long-text"
                ]),
                true
            ),
            Err(DebugQaArgumentError::InvalidRemoteVoiceFixture)
        );
    }

    fn args(values: &[&str]) -> Vec<OsString> {
        std::iter::once(OsString::from("open-desk-tools.exe"))
            .chain(values.iter().map(OsString::from))
            .collect()
    }

    #[test]
    fn debug_build_accepts_separate_and_equals_delay_forms() {
        assert_eq!(
            parse_with_build_mode(args(&[OPEN_CLIPBOARD_SURFACE_AFTER_MS, "125"]), true)
                .unwrap()
                .open_clipboard_surface_after,
            Some(Duration::from_millis(125))
        );
        assert_eq!(
            parse_with_build_mode(args(&["--qa-open-clipboard-surface-after-ms=0"]), true)
                .unwrap()
                .open_clipboard_surface_after,
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn screenshot_probe_is_explicit_debug_only_and_unique() {
        assert!(
            parse_with_build_mode(args(&[SCREENSHOT_PROBE]), true)
                .unwrap()
                .screenshot_probe
        );
        assert_eq!(
            parse_with_build_mode(args(&[SCREENSHOT_PROBE]), false),
            Err(DebugQaArgumentError::UnavailableInRelease)
        );
        assert_eq!(
            parse_with_build_mode(args(&[SCREENSHOT_PROBE, SCREENSHOT_PROBE]), true),
            Err(DebugQaArgumentError::DuplicateScreenshotProbe)
        );
    }

    #[test]
    fn release_build_rejects_the_qa_argument() {
        assert_eq!(
            parse_with_build_mode(args(&[OPEN_CLIPBOARD_SURFACE_AFTER_MS, "10"]), false),
            Err(DebugQaArgumentError::UnavailableInRelease)
        );
        assert_eq!(
            parse_with_build_mode(args(&["--qa-open-clipboard-surface-after-ms=10"]), false),
            Err(DebugQaArgumentError::UnavailableInRelease)
        );
    }

    #[test]
    fn debug_delay_rejects_missing_duplicate_invalid_and_excessive_values() {
        assert_eq!(
            parse_with_build_mode(args(&[OPEN_CLIPBOARD_SURFACE_AFTER_MS]), true),
            Err(DebugQaArgumentError::MissingDelay)
        );
        assert_eq!(
            parse_with_build_mode(
                args(&[
                    OPEN_CLIPBOARD_SURFACE_AFTER_MS,
                    "1",
                    OPEN_CLIPBOARD_SURFACE_AFTER_MS,
                    "2"
                ]),
                true
            ),
            Err(DebugQaArgumentError::DuplicateDelay)
        );
        for value in ["-1", "abc", "300001"] {
            assert_eq!(
                parse_with_build_mode(args(&[OPEN_CLIPBOARD_SURFACE_AFTER_MS, value]), true),
                Err(DebugQaArgumentError::InvalidDelay)
            );
        }
    }
}
