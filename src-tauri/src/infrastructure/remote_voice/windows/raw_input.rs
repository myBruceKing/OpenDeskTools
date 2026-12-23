//! Device-scoped, observe-only remote button input. Usage mapping follows SayAll;
//! Voice F5 attribution is forwarded to the existing KeyboardHookBroker;
//! this listener does not register another global hook or helper process.
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::mem::size_of;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, RAWINPUTDEVICE,
    RAWINPUTHEADER, RAWKEYBOARD, RIDEV_INPUTSINK, RIDEV_REMOVE, RIDI_DEVICENAME, RID_INPUT,
    RIM_TYPEHID, RIM_TYPEKEYBOARD,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    RegisterClassW, UnregisterClassW, HWND_MESSAGE, MSG, WM_APP, WM_INPUT, WNDCLASSW,
};

use crate::infrastructure::keyboard_hook::RemoteVoiceF5Gate;
use crate::infrastructure::remote_voice::button_worker::{ButtonInput, ButtonInputSource};
use crate::infrastructure::remote_voice::RemoteAction;

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

struct Context {
    voice_f5: Arc<RemoteVoiceF5Gate>,
    address: String,
    sender: mpsc::Sender<ButtonInput>,
    keyboard: BTreeSet<&'static str>,
    hid: BTreeSet<&'static str>,
}

impl Context {
    fn publish_changes(&self, before: BTreeSet<&'static str>, native_action: Option<RemoteAction>) {
        let after: BTreeSet<_> = self.keyboard.union(&self.hid).copied().collect();
        for button in after.difference(&before) {
            let _ = self.sender.send(ButtonInput::Edge {
                source: ButtonInputSource::RawInput,
                button,
                pressed: true,
                native_action,
            });
        }
        for button in before.difference(&after) {
            let _ = self.sender.send(ButtonInput::Edge {
                source: ButtonInputSource::RawInput,
                button,
                pressed: false,
                native_action: None,
            });
        }
    }

    fn apply_hid(&mut self, reports: Vec<BTreeSet<&'static str>>) {
        for report in reports {
            let before = self.keyboard.union(&self.hid).copied().collect();
            self.hid = report;
            self.publish_changes(before, None);
        }
    }
}

pub(super) struct Listener {
    window: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    pub(super) fn start(
        address: u64,
        sender: mpsc::Sender<ButtonInput>,
        voice_f5: Arc<RemoteVoiceF5Gate>,
    ) -> Result<Self, String> {
        let window = Arc::new(AtomicUsize::new(0));
        let thread_window = Arc::clone(&window);
        let (ready, result) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("remote-buttons".to_owned())
            .spawn(move || {
                let result = run(address, sender, thread_window, &ready, voice_f5);
                if let Err(error) = result {
                    let _ = ready.send(Err(error));
                }
            })
            .map_err(|e| e.to_string())?;
        let listener = Self {
            window,
            thread: Some(thread),
        };
        result
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| "遥控器按键监听启动超时。".to_owned())??;
        Ok(listener)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let hwnd = self.window.load(Ordering::Acquire) as HWND;
        if !hwnd.is_null() {
            unsafe { PostMessageW(hwnd, WM_APP + 71, 0, 0) };
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    address: u64,
    sender: mpsc::Sender<ButtonInput>,
    window: Arc<AtomicUsize>,
    ready: &mpsc::SyncSender<Result<(), String>>,
    voice_f5: Arc<RemoteVoiceF5Gate>,
) -> Result<(), String> {
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class: Vec<u16> = "OpenDeskToolsRemoteButtons"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let definition = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { RegisterClassW(&definition) } == 0 {
        return Err("遥控器按键窗口注册失败。".to_owned());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        unsafe { UnregisterClassW(class.as_ptr(), instance) };
        return Err("遥控器按键监听窗口创建失败。".to_owned());
    }
    window.store(hwnd as usize, Ordering::Release);
    CONTEXT.with(|context| {
        *context.borrow_mut() = Some(Context {
            voice_f5,
            address: format!("{address:012x}"),
            sender,
            keyboard: BTreeSet::new(),
            hid: BTreeSet::new(),
        })
    });
    let registrations = devices(RIDEV_INPUTSINK, hwnd);
    let registered = unsafe {
        RegisterRawInputDevices(
            registrations.as_ptr(),
            registrations.len() as u32,
            size_of::<RAWINPUTDEVICE>() as u32,
        )
    } != 0;
    let _ = ready.send(if registered {
        Ok(())
    } else {
        Err("遥控器 Raw Input 注册失败。".to_owned())
    });
    if registered {
        let mut message: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
            if message.message == WM_APP + 71 {
                break;
            }
            unsafe { DispatchMessageW(&message) };
        }
        let removal = devices(RIDEV_REMOVE, std::ptr::null_mut());
        unsafe {
            RegisterRawInputDevices(
                removal.as_ptr(),
                removal.len() as u32,
                size_of::<RAWINPUTDEVICE>() as u32,
            )
        };
    }
    window.store(0, Ordering::Release);
    CONTEXT.with(|context| *context.borrow_mut() = None);
    unsafe {
        DestroyWindow(hwnd);
        UnregisterClassW(class.as_ptr(), instance);
    }
    Ok(())
}

fn devices(flags: u32, hwnd: HWND) -> [RAWINPUTDEVICE; 2] {
    [
        RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 6,
            dwFlags: flags,
            hwndTarget: hwnd,
        },
        RAWINPUTDEVICE {
            usUsagePage: 0x0c,
            usUsage: 1,
            dwFlags: flags,
            hwndTarget: hwnd,
        },
    ]
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_INPUT {
        let _ = receive(lparam);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn receive(lparam: LPARAM) -> Option<()> {
    let mut size = 0;
    let header_size = size_of::<RAWINPUTHEADER>() as u32;
    let handle = lparam as *mut std::ffi::c_void;
    if unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            std::ptr::null_mut(),
            &mut size,
            header_size,
        )
    } == u32::MAX
        || size < header_size
        || size > 65_536
    {
        return None;
    }
    let mut bytes = vec![0u8; size as usize];
    if unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            bytes.as_mut_ptr().cast(),
            &mut size,
            header_size,
        )
    } != size
    {
        return None;
    }
    let header = unsafe { bytes.as_ptr().cast::<RAWINPUTHEADER>().read_unaligned() };
    if header.hDevice.is_null() {
        return None;
    }
    let mut name_size = 0;
    if unsafe {
        GetRawInputDeviceInfoW(
            header.hDevice,
            RIDI_DEVICENAME,
            std::ptr::null_mut(),
            &mut name_size,
        )
    } == u32::MAX
    {
        return None;
    }
    let mut name = vec![0u16; name_size as usize + 1];
    if unsafe {
        GetRawInputDeviceInfoW(
            header.hDevice,
            RIDI_DEVICENAME,
            name.as_mut_ptr().cast(),
            &mut name_size,
        )
    } == u32::MAX
    {
        return None;
    }
    let name = String::from_utf16_lossy(&name[..name_size as usize]).to_ascii_lowercase();
    CONTEXT.with(|context| {
        let mut context = context.borrow_mut();
        let context = context.as_mut()?;
        if !device_matches(&name, &context.address) {
            return None;
        }
        let before: BTreeSet<_> = context.keyboard.union(&context.hid).copied().collect();
        let body = &bytes[header_size as usize..];
        let mut native_action = None;
        if header.dwType == RIM_TYPEKEYBOARD && body.len() >= size_of::<RAWKEYBOARD>() {
            let key = unsafe { body.as_ptr().cast::<RAWKEYBOARD>().read_unaligned() };
            native_action = native_keyboard_action(key.VKey);
            if key.VKey == 0x74 {
                context.voice_f5.observe_remote_f5(key.Flags & 1 == 0);
            }
            if let Some(button) = keyboard_button(key.VKey, key.MakeCode) {
                if key.Flags & 1 == 0 {
                    context.keyboard.insert(button);
                } else {
                    context.keyboard.remove(button);
                }
            }
        } else if header.dwType == RIM_TYPEHID {
            context.apply_hid(hid_button_reports(body)?);
            return Some(());
        }
        context.publish_changes(before, native_action);
        Some(())
    })
}

fn device_matches(path: &str, address: &str) -> bool {
    path.contains(address) && path.contains("2717") && path.contains("32b8")
}

fn native_keyboard_action(virtual_key: u16) -> Option<RemoteAction> {
    match virtual_key {
        0x08 => Some(RemoteAction::Backspace),
        0x0d => Some(RemoteAction::Enter),
        0x25 => Some(RemoteAction::ArrowLeft),
        0x26 => Some(RemoteAction::ArrowUp),
        0x27 => Some(RemoteAction::ArrowRight),
        0x28 => Some(RemoteAction::ArrowDown),
        0xaf => Some(RemoteAction::VolumeUp),
        0xae => Some(RemoteAction::VolumeDown),
        0xad => Some(RemoteAction::VolumeMute),
        _ => None,
    }
}

fn keyboard_button(virtual_key: u16, scan: u16) -> Option<&'static str> {
    if virtual_key == 0xff {
        return match scan {
            0x5e => Some("power"),
            0x6a => Some("back"),
            0x30 => Some("volume_up"),
            0x2e => Some("volume_down"),
            0x20 => Some("volume_mute"),
            _ => None,
        };
    }
    match virtual_key {
        0x27 => Some("right"),
        0x25 => Some("left"),
        0x28 => Some("down"),
        0x26 => Some("up"),
        0x0d => Some("ok"),
        0x24 => Some("home"),
        0x5d => Some("menu"),
        0xc0 => Some("tv"),
        0x5f => Some("power"),
        0xa6 | 0x08 => Some("back"),
        0xad => Some("volume_mute"),
        0xaf => Some("volume_up"),
        0xae => Some("volume_down"),
        _ => None,
    }
}

fn hid_button_reports(body: &[u8]) -> Option<Vec<BTreeSet<&'static str>>> {
    if body.len() < 8 {
        return None;
    }
    let size = u32::from_le_bytes(body[..4].try_into().ok()?) as usize;
    let count = u32::from_le_bytes(body[4..8].try_into().ok()?) as usize;
    let length = size.checked_mul(count)?.checked_add(8)?;
    if size == 0 || body.len() < length {
        return None;
    }
    body[8..length]
        .chunks_exact(size)
        .map(decode_hid_report)
        .collect()
}

fn decode_hid_report(report: &[u8]) -> Option<BTreeSet<&'static str>> {
    let payload = match report.len() {
        9 if report[..3] == [1, 0, 0] => &report[3..],
        7 if report[0] == 1 => &report[1..],
        6 => report,
        _ => return None,
    };
    Some(
        payload
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|slot| match u16::from_le_bytes(*slot) {
                0xf1 => Some("back"),
                0x28 => Some("ok"),
                0x35 => Some("tv"),
                0x4a => Some("home"),
                0x4f => Some("right"),
                0x50 => Some("left"),
                0x51 => Some("down"),
                0x52 => Some("up"),
                0x65 => Some("menu"),
                0x66 => Some("power"),
                0x7f => Some("volume_mute"),
                0x80 => Some("volume_up"),
                0x81 => Some("volume_down"),
                _ => None,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_remote_can_trigger_actions_and_voice_f5_is_reserved() {
        assert!(device_matches(
            "hid#dev_vid&012717_pid&32b8_e85540e11a8f",
            "e85540e11a8f"
        ));
        assert!(!device_matches(
            "hid#dev_vid&012717_pid&32b8_e85540e11a80",
            "e85540e11a8f"
        ));
        assert!(!device_matches(
            "hid#ordinary_keyboard_e85540e11a8f",
            "e85540e11a8f"
        ));
        assert_eq!(keyboard_button(0x74, 0), None);
        assert_eq!(keyboard_button(0xff, 0x6a), Some("back"));
    }

    #[test]
    fn hid_reports_are_bounded_and_map_known_buttons() {
        assert_eq!(
            hid_button_reports(&[6, 0, 0, 0, 1, 0, 0, 0, 0x28, 0, 0, 0, 0, 0]),
            Some(vec![BTreeSet::from(["ok"])])
        );
        assert_eq!(hid_button_reports(&[6, 0, 0, 0, 2, 0, 0, 0, 0x28, 0]), None);
    }

    #[test]
    fn batched_press_release_reports_do_not_lose_short_clicks() {
        let (sender, receiver) = mpsc::channel();
        let mut context = Context {
            voice_f5: Arc::new(RemoteVoiceF5Gate::default()),
            address: String::new(),
            sender,
            keyboard: BTreeSet::new(),
            hid: BTreeSet::new(),
        };
        let reports = hid_button_reports(&[
            6, 0, 0, 0, 2, 0, 0, 0, 0x28, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ])
        .unwrap();
        context.apply_hid(reports);
        assert!(matches!(
            receiver.try_recv().unwrap(),
            ButtonInput::Edge {
                button: "ok",
                pressed: true,
                ..
            }
        ));
        assert!(matches!(
            receiver.try_recv().unwrap(),
            ButtonInput::Edge {
                button: "ok",
                pressed: false,
                ..
            }
        ));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn native_keyboard_actions_do_not_treat_vendor_or_browser_back_as_already_executed() {
        assert_eq!(keyboard_button(0xff, 0x30), Some("volume_up"));
        assert_eq!(keyboard_button(0xa6, 0), Some("back"));
        assert_eq!(keyboard_button(0x08, 0x0e), Some("back"));
        assert_eq!(keyboard_button(0x1b, 1), None);
        assert_eq!(native_keyboard_action(0xff), None);
        assert_eq!(native_keyboard_action(0xa6), None);
        assert_eq!(native_keyboard_action(0x0d), Some(RemoteAction::Enter));
        assert_eq!(native_keyboard_action(0x25), Some(RemoteAction::ArrowLeft));
        assert_eq!(native_keyboard_action(0x26), Some(RemoteAction::ArrowUp));
        assert_eq!(native_keyboard_action(0x27), Some(RemoteAction::ArrowRight));
        assert_eq!(native_keyboard_action(0x28), Some(RemoteAction::ArrowDown));
        assert_eq!(native_keyboard_action(0x08), Some(RemoteAction::Backspace));
        assert_eq!(native_keyboard_action(0xaf), Some(RemoteAction::VolumeUp));
        assert_eq!(native_keyboard_action(0xae), Some(RemoteAction::VolumeDown));
        assert_eq!(native_keyboard_action(0xad), Some(RemoteAction::VolumeMute));
    }
}
