use super::RemoteAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavigationKey {
    Enter,
    Up,
    Down,
    Left,
    Right,
}

impl NavigationKey {
    #[cfg(windows)]
    fn virtual_key(self) -> u16 {
        match self {
            Self::Enter => 0x0d,
            Self::Up => 0x26,
            Self::Down => 0x28,
            Self::Left => 0x25,
            Self::Right => 0x27,
        }
    }
}

pub(crate) trait SystemActionPlatform {
    fn backspace(&mut self) -> Result<(), String>;
    fn navigation_key(&mut self, key: NavigationKey) -> Result<(), String>;
    fn volume_up(&mut self) -> Result<(), String>;
    fn volume_down(&mut self) -> Result<(), String>;
    fn volume_mute(&mut self) -> Result<(), String>;
    fn show_desktop(&mut self) -> Result<(), String>;
    fn screen_off(&mut self) -> Result<(), String>;
    fn switch_window(&mut self) -> Result<(), String>;
    fn shutdown(&mut self) -> Result<(), String>;
}

pub(crate) fn execute(
    action: RemoteAction,
    platform: &mut impl SystemActionPlatform,
) -> Result<(), String> {
    match action {
        RemoteAction::Backspace => platform.backspace(),
        RemoteAction::Enter => platform.navigation_key(NavigationKey::Enter),
        RemoteAction::ArrowUp => platform.navigation_key(NavigationKey::Up),
        RemoteAction::ArrowDown => platform.navigation_key(NavigationKey::Down),
        RemoteAction::ArrowLeft => platform.navigation_key(NavigationKey::Left),
        RemoteAction::ArrowRight => platform.navigation_key(NavigationKey::Right),
        RemoteAction::VolumeUp => platform.volume_up(),
        RemoteAction::VolumeDown => platform.volume_down(),
        RemoteAction::VolumeMute => platform.volume_mute(),
        RemoteAction::ShowDesktop => platform.show_desktop(),
        RemoteAction::ScreenOff => platform.screen_off(),
        RemoteAction::SwitchWindow => platform.switch_window(),
        RemoteAction::ShutdownHold => platform.shutdown(),
        _ => Err("此动作不是系统动作。".to_owned()),
    }
}

pub(crate) struct WindowsSystemActions;

#[cfg(windows)]
const SWITCH_WINDOW_KEYS: [(u16, bool); 6] = {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_MENU, VK_TAB};
    [
        (VK_CONTROL, true),
        (VK_MENU, true),
        (VK_TAB, true),
        (VK_TAB, false),
        (VK_MENU, false),
        (VK_CONTROL, false),
    ]
};

#[cfg(windows)]
impl SystemActionPlatform for WindowsSystemActions {
    fn backspace(&mut self) -> Result<(), String> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_BACK;
        send_keys(&[(VK_BACK, true), (VK_BACK, false)])
    }
    fn navigation_key(&mut self, key: NavigationKey) -> Result<(), String> {
        let key = key.virtual_key();
        send_keys(&[(key, true), (key, false)])
    }
    fn volume_up(&mut self) -> Result<(), String> {
        send_keys(&[(0xaf, true), (0xaf, false)])
    }
    fn volume_down(&mut self) -> Result<(), String> {
        send_keys(&[(0xae, true), (0xae, false)])
    }
    fn volume_mute(&mut self) -> Result<(), String> {
        send_keys(&[(0xad, true), (0xad, false)])
    }
    fn show_desktop(&mut self) -> Result<(), String> {
        ensure_modifiers_released("返回桌面")?;
        send_keys(&[(0x5b, true), (0x44, true), (0x44, false), (0x5b, false)])
    }
    fn screen_off(&mut self) -> Result<(), String> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DefWindowProcW, GetDesktopWindow, SC_MONITORPOWER, WM_SYSCOMMAND,
        };
        let desktop = unsafe { GetDesktopWindow() };
        if desktop.is_null() {
            return Err("无法获取 Windows 桌面，未发送熄屏请求。".to_owned());
        }
        // Let Windows handle one display-power request without broadcasting to every app.
        unsafe { DefWindowProcW(desktop, WM_SYSCOMMAND, SC_MONITORPOWER as usize, 2) };
        Ok(())
    }
    fn switch_window(&mut self) -> Result<(), String> {
        ensure_modifiers_released("切换窗口")?;
        send_keys(&SWITCH_WINDOW_KEYS)
    }
    fn shutdown(&mut self) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let root = std::env::var_os("SystemRoot").ok_or("Windows 系统目录不可用。")?;
        let executable = std::path::PathBuf::from(root)
            .join("System32")
            .join("shutdown.exe");
        let status = std::process::Command::new(executable)
            .args(["/s", "/t", "0"])
            .creation_flags(0x0800_0000)
            .status()
            .map_err(|error| format!("无法提交关机请求：{error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "Windows 未接受关机请求（退出码 {:?}）。",
                status.code()
            ))
        }
    }
}

#[cfg(windows)]
pub(super) fn ensure_modifiers_released(action: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(*key as i32) } < 0)
    {
        Err(format!(
            "请先松开 Ctrl、Alt、Shift 和 Win，再使用{action}。"
        ))
    } else {
        Ok(())
    }
}

#[cfg(windows)]
pub(super) fn send_keys(edges: &[(u16, bool)]) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
    send_keys_with(edges, |inputs| unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        ) as usize
    })
}

#[cfg(windows)]
fn send_keys_with(
    edges: &[(u16, bool)],
    mut send: impl FnMut(&[windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT]) -> usize,
) -> Result<(), String> {
    let inputs: Vec<_> = edges
        .iter()
        .map(|(key, down)| key_input(*key, *down))
        .collect();
    let sent = send(&inputs);
    if sent == inputs.len() {
        return Ok(());
    }
    let mut held = Vec::new();
    for (key, down) in edges.iter().take(sent) {
        if *down {
            held.push(*key);
        } else if let Some(index) = held.iter().rposition(|held_key| held_key == key) {
            held.remove(index);
        }
    }
    let mut release_failed = false;
    for key in held.into_iter().rev() {
        let release = key_input(key, false);
        release_failed |= send(&[release]) != 1;
    }
    Err(if release_failed {
        "系统按键未能完整发送，且部分按键释放失败；请检查按键状态后重试。".to_owned()
    } else {
        "系统按键未能完整发送；请检查目标窗口权限。".to_owned()
    })
}

#[cfg(windows)]
fn key_input(key: u16, down: bool) -> windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
        KEYEVENTF_SCANCODE,
    };
    let (scan, extended) = match key {
        0x0d => (0x1c, false),
        0x25 => (0x4b, true),
        0x26 => (0x48, true),
        0x27 => (0x4d, true),
        0x28 => (0x50, true),
        _ => (0, false),
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan,
                dwFlags: (if down { 0 } else { KEYEVENTF_KEYUP })
                    | if scan != 0 { KEYEVENTF_SCANCODE } else { 0 }
                    | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP};

    fn keyboard_edges(inputs: &[INPUT]) -> Vec<(u16, bool)> {
        inputs
            .iter()
            .map(|input| {
                assert_eq!(input.r#type, INPUT_KEYBOARD);
                let keyboard = unsafe { input.Anonymous.ki };
                (keyboard.wVk, keyboard.dwFlags & KEYEVENTF_KEYUP == 0)
            })
            .collect()
    }

    #[test]
    fn navigation_inputs_use_physical_scans_and_release_the_same_key_after_partial_send() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            KEYEVENTF_EXTENDEDKEY, KEYEVENTF_SCANCODE,
        };
        for (key, scan, extended) in [
            (NavigationKey::Enter, 0x1c, false),
            (NavigationKey::Up, 0x48, true),
            (NavigationKey::Down, 0x50, true),
            (NavigationKey::Left, 0x4b, true),
            (NavigationKey::Right, 0x4d, true),
        ] {
            let vk = key.virtual_key();
            for accepted in 0..=2 {
                let mut batches = Vec::new();
                let result = send_keys_with(&[(vk, true), (vk, false)], |inputs| {
                    batches.push(
                        inputs
                            .iter()
                            .map(|input| unsafe {
                                let k = input.Anonymous.ki;
                                (k.wVk, k.wScan, k.dwFlags)
                            })
                            .collect::<Vec<_>>(),
                    );
                    if batches.len() == 1 {
                        accepted
                    } else {
                        inputs.len()
                    }
                });
                let flags = KEYEVENTF_SCANCODE | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
                assert_eq!(
                    batches[0],
                    [(vk, scan, flags), (vk, scan, flags | KEYEVENTF_KEYUP)]
                );
                assert_eq!(result.is_ok(), accepted == 2);
                if accepted == 1 {
                    assert_eq!(batches[1], [(vk, scan, flags | KEYEVENTF_KEYUP)]);
                } else {
                    assert_eq!(batches.len(), 1);
                }
            }
        }
    }

    #[test]
    fn window_picker_opens_without_committing_a_window_or_leaving_modifiers_held() {
        let mut batches = Vec::new();
        send_keys_with(&SWITCH_WINDOW_KEYS, |inputs| {
            batches.push(keyboard_edges(inputs));
            inputs.len()
        })
        .unwrap();
        assert_eq!(
            batches,
            [vec![
                (0x11, true),
                (0x12, true),
                (0x09, true),
                (0x09, false),
                (0x12, false),
                (0x11, false)
            ]]
        );
    }

    #[test]
    fn window_picker_cleans_each_partial_prefix() {
        for accepted in 0..=6 {
            let mut batches = Vec::new();
            let result = send_keys_with(&SWITCH_WINDOW_KEYS, |inputs| {
                batches.push(keyboard_edges(inputs));
                if batches.len() == 1 {
                    accepted
                } else {
                    inputs.len()
                }
            });
            assert_eq!(
                batches[0],
                [
                    (0x11, true),
                    (0x12, true),
                    (0x09, true),
                    (0x09, false),
                    (0x12, false),
                    (0x11, false)
                ]
            );
            assert_eq!(result.is_ok(), accepted == 6);
            let releases: Vec<_> = batches.into_iter().skip(1).flatten().collect();
            let expected = match accepted {
                1 | 5 => vec![(0x11, false)],
                2 | 4 => vec![(0x12, false), (0x11, false)],
                3 => vec![(0x09, false), (0x12, false), (0x11, false)],
                _ => vec![],
            };
            assert_eq!(releases, expected);
        }
    }

    #[test]
    fn failed_tab_release_still_releases_both_modifiers_and_reports_cleanup_failure() {
        let mut batches = Vec::new();
        let error = send_keys_with(&SWITCH_WINDOW_KEYS, |inputs| {
            batches.push(keyboard_edges(inputs));
            match batches.len() {
                1 => 3,
                2 => 0,
                _ => inputs.len(),
            }
        })
        .unwrap_err();
        assert_eq!(batches[1], [(0x09, false)]);
        assert_eq!(batches[2], [(0x12, false)]);
        assert_eq!(batches[3], [(0x11, false)]);
        assert!(error.contains("部分按键释放失败"));
    }
}

#[cfg(not(windows))]
impl SystemActionPlatform for WindowsSystemActions {
    fn navigation_key(&mut self, _: NavigationKey) -> Result<(), String> {
        Err("此平台不支持回车和方向键动作。".to_owned())
    }
    fn backspace(&mut self) -> Result<(), String> {
        Err("此平台不支持退格按键动作。".to_owned())
    }
    fn volume_up(&mut self) -> Result<(), String> {
        Err("此平台不支持系统音量动作。".to_owned())
    }
    fn volume_down(&mut self) -> Result<(), String> {
        Err("此平台不支持系统音量动作。".to_owned())
    }
    fn volume_mute(&mut self) -> Result<(), String> {
        Err("此平台不支持系统音量动作。".to_owned())
    }
    fn show_desktop(&mut self) -> Result<(), String> {
        Err("此平台不支持返回桌面。".to_owned())
    }
    fn screen_off(&mut self) -> Result<(), String> {
        Err("此平台不支持熄屏。".to_owned())
    }
    fn switch_window(&mut self) -> Result<(), String> {
        Err("此平台不支持切换窗口。".to_owned())
    }
    fn shutdown(&mut self) -> Result<(), String> {
        Err("此平台不支持关机。".to_owned())
    }
}
