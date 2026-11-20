use std::collections::BTreeSet;

use super::{RemoteAction, RemoteVoiceSettings};

#[derive(Default)]
pub(super) struct WindowPickerNavigation {
    held: BTreeSet<&'static str>,
}

impl WindowPickerNavigation {
    pub(super) fn edge(
        &mut self,
        button: &'static str,
        pressed: bool,
        visible: bool,
        send: &mut impl FnMut(u16) -> Result<(), String>,
    ) -> Result<bool, String> {
        // A confirm/cancel down can close the picker before its release arrives.
        // Keep the entire hold consumed so it cannot run the normal binding.
        if self.held.contains(button) {
            if !pressed {
                self.held.remove(button);
            }
            return Ok(true);
        }
        if !pressed || !visible {
            return Ok(false);
        }
        let key = match button {
            "left" => 0x25,
            "up" => 0x26,
            "right" => 0x27,
            "down" => 0x28,
            "ok" => 0x0d,
            "back" => 0x1b,
            _ => return Ok(false),
        };
        self.held.insert(button);
        send(key)?;
        Ok(true)
    }

    pub(super) fn clear(&mut self) {
        self.held.clear();
    }
}

pub(super) fn enabled(settings: &RemoteVoiceSettings, report_active: bool) -> bool {
    settings.enabled
        && report_active
        && settings
            .button_mappings
            .iter()
            .any(|mapping| mapping.action == RemoteAction::SwitchWindow)
}

#[cfg(windows)]
pub(super) fn is_visible() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
    let mut class = [0_u16; 128];
    let length = unsafe {
        GetClassNameW(
            GetForegroundWindow(),
            class.as_mut_ptr(),
            class.len() as i32,
        )
    };
    length > 0 && is_picker_class(&String::from_utf16_lossy(&class[..length as usize]))
}

#[cfg(not(windows))]
pub(super) fn is_visible() -> bool {
    false
}

#[cfg(any(windows, test))]
fn is_picker_class(class: &str) -> bool {
    // Shell implementation classes for the Windows 10/11 system picker.
    // Check the live foreground, not a cached "open" flag: mouse/keyboard
    // dismissal must immediately return the remote to its saved bindings.
    matches!(
        class,
        "MultitaskingViewFrame" | "XamlExplorerHostIslandWindow"
    )
}

#[cfg(windows)]
pub(super) fn send_key(key: u16) -> Result<(), String> {
    super::system_actions::send_keys(&[(key, true), (key, false)])
}

#[cfg(not(windows))]
pub(super) fn send_key(_: u16) -> Result<(), String> {
    Err("此平台不支持窗口选择。".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_navigation_routes_all_six_keys_once_and_consumes_the_entire_hold() {
        for (button, key) in [
            ("left", 0x25),
            ("up", 0x26),
            ("right", 0x27),
            ("down", 0x28),
            ("ok", 0x0d),
            ("back", 0x1b),
        ] {
            let mut navigation = WindowPickerNavigation::default();
            let mut sent = Vec::new();
            let mut send = |key| {
                sent.push(key);
                Ok(())
            };
            assert!(navigation.edge(button, true, true, &mut send).unwrap());
            assert!(navigation.edge(button, true, false, &mut send).unwrap());
            assert!(navigation.edge(button, false, false, &mut send).unwrap());
            assert!(!navigation.edge(button, true, false, &mut send).unwrap());
            assert_eq!(sent, [key]);
        }
    }

    #[test]
    fn closed_picker_and_other_keys_preserve_bindings_including_volume_and_voice() {
        let mut navigation = WindowPickerNavigation::default();
        let mut send = |_| panic!("no synthetic input outside picker navigation");
        for button in ["left", "right", "up", "down", "ok", "back"] {
            assert!(!navigation.edge(button, true, false, &mut send).unwrap());
            assert!(!navigation.edge(button, false, true, &mut send).unwrap());
        }
        for button in ["tv", "volume_up", "volume_down", "voice", "menu", "power"] {
            assert!(!navigation.edge(button, true, true, &mut send).unwrap());
        }
    }

    #[test]
    fn failed_navigation_does_not_fall_through_to_backspace_and_channel_reset_clears_holds() {
        let mut navigation = WindowPickerNavigation::default();
        assert_eq!(
            navigation.edge("back", true, true, &mut |_| Err("rejected".into())),
            Err("rejected".into())
        );
        assert!(navigation
            .edge("back", true, false, &mut |_| panic!("no retry"))
            .unwrap());
        navigation.clear();
        assert!(!navigation
            .edge("back", true, false, &mut |_| panic!("normal mapping"))
            .unwrap());
    }

    #[test]
    fn navigation_requires_enabled_remote_live_takeover_and_user_selected_window_action() {
        let mut settings = RemoteVoiceSettings {
            enabled: true,
            ..RemoteVoiceSettings::default()
        };
        assert!(!enabled(&settings, true));
        settings.button_mappings[0].action = RemoteAction::SwitchWindow;
        assert!(enabled(&settings, true));
        assert!(!enabled(&settings, false));
        settings.enabled = false;
        assert!(!enabled(&settings, true));
        for class in ["MultitaskingViewFrame", "XamlExplorerHostIslandWindow"] {
            assert!(is_picker_class(class));
        }
        for class in ["", "Notepad", "CabinetWClass", "Shell_TrayWnd"] {
            assert!(!is_picker_class(class));
        }
    }
}
