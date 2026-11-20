#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(not(all(windows, target_arch = "x86_64")))]
compile_error!("remote-input-agent supports Windows x64 only");

mod exclusive;
mod hook;
mod protocol;
mod runtime;

use std::ffi::c_void;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

static RUNNING: Mutex<Option<runtime::Running>> = Mutex::new(None);

/// Starts one exclusive remote report session from an external thread, never DllMain.
///
/// # Safety
/// `config_utf16_path` must point to a NUL-terminated UTF-16 configuration path.
/// Invalid/unreadable addresses are rejected through ReadProcessMemory.
/// Returns 0 after the IO thread starts; 1=config, 2=hook/pin, 3=thread,
/// 4=previous session could not stop within its bound, 5=internal/poisoned state.
#[no_mangle]
pub unsafe extern "system" fn OpenDeskToolsRemoteStart(config_utf16_path: *const u16) -> u32 {
    std::panic::catch_unwind(|| start(config_utf16_path)).unwrap_or(5)
}

fn start(path: *const u16) -> u32 {
    let config = match read_config(path) {
        Ok(config) => config,
        Err(_) => return 1,
    };
    let Ok(mut current) = RUNNING.lock() else {
        return 5;
    };
    if let Some(previous) = current.as_mut() {
        if !previous.stop_and_join() {
            return 4;
        }
    }
    *current = None;
    if hook::set_capture(None).is_err() {
        return 5;
    }
    if pin_module().is_err() || hook::install().is_err() {
        return 2;
    }
    let running = match runtime::Running::spawn(config) {
        Ok(running) => running,
        Err(_) => return 3,
    };
    if hook::set_capture(Some(Arc::clone(&running.state))).is_err() {
        let mut running = running;
        let _ = running.stop_and_join();
        return 5;
    }
    *current = Some(running);
    0
}

fn read_config(address: *const u16) -> Result<protocol::Config, &'static str> {
    let path = read_path(address)?;
    let file = std::fs::File::open(path).map_err(|_| "config unavailable")?;
    let mut bytes = Vec::new();
    file.take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| "config unreadable")?;
    protocol::parse_config(&bytes, unsafe { GetCurrentProcessId() })
}

fn read_path(address: *const u16) -> Result<PathBuf, &'static str> {
    use std::os::windows::ffi::OsStringExt;
    let mut path = Vec::new();
    for offset in 0..32768 {
        let bytes = hook::copy_memory::<2>(address.wrapping_add(offset).cast::<c_void>())
            .ok_or("path unreadable")?;
        let value = u16::from_le_bytes(bytes);
        if value == 0 {
            if path.is_empty() {
                return Err("path empty");
            }
            return Ok(std::ffi::OsString::from_wide(&path).into());
        }
        path.push(value);
    }
    Err("path exceeds limit")
}

fn pin_module() -> Result<(), &'static str> {
    let mut module = std::ptr::null_mut();
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            OpenDeskToolsRemoteStart as *const () as *const u16,
            &mut module,
        )
    };
    if ok == 0 {
        Err("cannot pin module")
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_entry_rejects_invalid_path_before_starting_any_hook_or_session() {
        assert_eq!(unsafe { OpenDeskToolsRemoteStart(std::ptr::null()) }, 1);
        assert_eq!(
            unsafe { OpenDeskToolsRemoteStart(std::ptr::dangling::<u16>()) },
            1
        );
        let empty = [0u16];
        assert_eq!(unsafe { OpenDeskToolsRemoteStart(empty.as_ptr()) }, 1);
    }

    #[test]
    fn utf16_path_preserves_unicode_without_raw_pointer_dereference() {
        let text = "C:\\fixture\\遥控器.json";
        let path: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        assert_eq!(read_path(path.as_ptr()).unwrap(), PathBuf::from(text));
    }
}
