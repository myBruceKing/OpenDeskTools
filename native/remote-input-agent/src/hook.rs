use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use minhook::MinHook;
use windows_sys::Win32::Foundation::{GetLastError, SetLastError, HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::exclusive::{ExclusiveReport, ReportMemory};
use crate::protocol::IOCTL;
use crate::runtime::{now_ms, CaptureState};

type NtDeviceIoControlFile = unsafe extern "system" fn(
    HANDLE,
    HANDLE,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    u32,
    *mut c_void,
    u32,
    *mut c_void,
    u32,
) -> i32;

static ORIGINAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static CAPTURE: Mutex<Option<Arc<CaptureState>>> = Mutex::new(None);
static INSTALLED: OnceLock<Result<(), &'static str>> = OnceLock::new();

pub(crate) fn set_capture(state: Option<Arc<CaptureState>>) -> Result<(), &'static str> {
    *CAPTURE.lock().map_err(|_| "capture lock unavailable")? = state;
    Ok(())
}

pub(crate) fn install() -> Result<(), &'static str> {
    *INSTALLED.get_or_init(|| {
        let name: Vec<u16> = "ntdll.dll".encode_utf16().chain(Some(0)).collect();
        let module = unsafe { GetModuleHandleW(name.as_ptr()) };
        if module.is_null() {
            return Err("ntdll unavailable");
        }
        let target = unsafe { GetProcAddress(module, c"NtDeviceIoControlFile".as_ptr().cast()) }
            .ok_or("target unavailable")?;
        unsafe { install_target(target as *const () as *mut c_void) }
    })
}

unsafe fn install_target(target: *mut c_void) -> Result<(), &'static str> {
    let trampoline = unsafe { MinHook::create_hook(target, detour as *const () as *mut c_void) }
        .map_err(|_| "cannot create hook")?;
    // Publish before enabling. The detour can only run with a valid trampoline.
    ORIGINAL.store(trampoline, Ordering::Release);
    unsafe { MinHook::enable_hook(target) }.map_err(|_| "cannot enable hook")
}

pub(crate) fn copy_memory<const N: usize>(address: *const c_void) -> Option<[u8; N]> {
    if address.is_null() {
        return None;
    }
    let mut bytes = [0; N];
    let mut copied = 0;
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            address,
            bytes.as_mut_ptr().cast(),
            N,
            &mut copied,
        )
    };
    (ok != 0 && copied == N).then_some(bytes)
}

struct ProcessReportMemory(*mut c_void);

impl ReportMemory for ProcessReportMemory {
    fn read(&self) -> Option<[u8; 9]> {
        copy_memory(self.0)
    }

    fn write_slots(&self, slots: &[u8; 6]) -> bool {
        let mut written = 0;
        let ok = unsafe {
            WriteProcessMemory(
                GetCurrentProcess(),
                self.0.cast::<u8>().wrapping_add(3).cast(),
                slots.as_ptr().cast(),
                slots.len(),
                &mut written,
            )
        };
        ok != 0 && written == slots.len()
    }
}

fn prepare(input: *const c_void, output: &ProcessReportMemory) -> Option<ExclusiveReport> {
    let state = CAPTURE
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(Arc::clone));
    let state = state?;
    if !state.active(now_ms()) {
        return None;
    }
    let input = copy_memory::<8>(input)?;
    if input[4..6] != [2, 1] {
        return None;
    }
    ExclusiveReport::begin(output, state, &input, &now_ms)
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn detour(
    file: HANDLE,
    event: HANDLE,
    apc_routine: *mut c_void,
    apc_context: *mut c_void,
    io_status: *mut c_void,
    ioctl: u32,
    input: *mut c_void,
    input_length: u32,
    output: *mut c_void,
    output_length: u32,
) -> i32 {
    let memory = ProcessReportMemory(output);
    let transaction = if ioctl == IOCTL && input_length == 8 && output_length >= 9 {
        let previous_error = unsafe { GetLastError() };
        let transaction =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| prepare(input, &memory)))
                .ok()
                .flatten();
        unsafe { SetLastError(previous_error) };
        transaction
    } else {
        None
    };
    let original: NtDeviceIoControlFile =
        unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    let result = unsafe {
        original(
            file,
            event,
            apc_routine,
            apc_context,
            io_status,
            ioctl,
            input,
            input_length,
            output,
            output_length,
        )
    };
    if let Some(transaction) = transaction {
        let original_error = unsafe { GetLastError() };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            transaction.finish(&memory, result, now_ms());
        }));
        unsafe { SetLastError(original_error) };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::REPORT_CAPACITY;
    use std::sync::mpsc;

    use std::sync::atomic::{AtomicBool, AtomicI32};

    #[derive(Debug)]
    struct Observation {
        arguments: [usize; 10],
        report: Option<[u8; 9]>,
        entry_error: u32,
    }
    static OBSERVATION: Mutex<Option<Observation>> = Mutex::new(None);
    static STATUS: AtomicI32 = AtomicI32::new(0);
    static CHANGE_BUFFER: AtomicBool = AtomicBool::new(false);

    // Only this controlled local function is hooked; the smoke test never hooks ntdll.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe extern "system" fn fixture(
        file: HANDLE,
        event: HANDLE,
        apc: *mut c_void,
        context: *mut c_void,
        status: *mut c_void,
        ioctl: u32,
        input: *mut c_void,
        il: u32,
        output: *mut c_void,
        ol: u32,
    ) -> i32 {
        let entry_error = unsafe { GetLastError() };
        let observed = Observation {
            arguments: [
                file as usize,
                event as usize,
                apc as usize,
                context as usize,
                status as usize,
                ioctl as usize,
                input as usize,
                il as usize,
                output as usize,
                ol as usize,
            ],
            report: copy_memory(output),
            entry_error,
        };
        if let Ok(mut slot) = OBSERVATION.lock() {
            *slot = Some(observed);
        }
        if CHANGE_BUFFER.load(Ordering::Acquire) {
            ProcessReportMemory(output).write_slots(&[0x81, 0, 0, 0, 0, 0]);
        }
        unsafe { SetLastError(0x5678) };
        std::hint::black_box(STATUS.load(Ordering::Acquire))
    }

    #[test]
    fn same_process_hook_exclusively_copies_restores_and_preserves_native_contract() {
        let (sender, receiver) = mpsc::sync_channel(REPORT_CAPACITY);
        let state = Arc::new(CaptureState::new(sender, Vec::new()));
        state.renew(now_ms());
        set_capture(Some(Arc::clone(&state))).unwrap();
        let mut input = [0u8, 0, 0, 0, 2, 1, 0, 0];
        let mut output = [1u8, 0, 0, 0x66, 0, 0x3e, 0, 0xab, 0xcd];
        let original_input = input;
        let original_output = output;
        let invoke: NtDeviceIoControlFile = std::hint::black_box(fixture);
        let arguments = (
            1usize as HANDLE,
            2usize as HANDLE,
            3usize as *mut c_void,
            4usize as *mut c_void,
            5usize as *mut c_void,
        );
        unsafe { install_target(fixture as *const () as *mut c_void) }.unwrap();
        unsafe { SetLastError(0x1234) };
        let actual = unsafe {
            invoke(
                arguments.0,
                arguments.1,
                arguments.2,
                arguments.3,
                arguments.4,
                IOCTL,
                input.as_mut_ptr().cast(),
                8,
                output.as_mut_ptr().cast(),
                9,
            )
        };
        assert_eq!(actual, 0);
        assert_eq!(unsafe { GetLastError() }, 0x5678);
        let observed = OBSERVATION.lock().unwrap().take().unwrap();
        assert_eq!(
            observed.arguments,
            [
                arguments.0 as usize,
                arguments.1 as usize,
                arguments.2 as usize,
                arguments.3 as usize,
                arguments.4 as usize,
                IOCTL as usize,
                input.as_ptr() as usize,
                8,
                output.as_ptr() as usize,
                9
            ]
        );
        assert_eq!(observed.entry_error, 0x1234);
        assert_eq!(observed.report, Some([1, 0, 0, 0, 0, 0, 0, 0xab, 0xcd]));
        assert_eq!(input, original_input);
        assert_eq!(output, original_output);
        assert_eq!(receiver.try_recv().unwrap().usages(), &[0x3e, 0x66]);
        unsafe {
            invoke(
                arguments.0,
                arguments.1,
                arguments.2,
                arguments.3,
                arguments.4,
                IOCTL,
                input.as_mut_ptr().cast(),
                8,
                output.as_mut_ptr().cast(),
                9,
            )
        };
        assert_eq!(
            OBSERVATION.lock().unwrap().take().unwrap().report,
            Some([1, 0, 0, 0, 0, 0, 0, 0xab, 0xcd])
        );
        assert_eq!(output, original_output);
        assert!(receiver.try_recv().is_err());
        output[3] = 0x81;
        for (ioctl, input_len, output_len) in [(0, 8, 9), (IOCTL, 7, 9), (IOCTL, 8, 8)] {
            unsafe {
                invoke(
                    arguments.0,
                    arguments.1,
                    arguments.2,
                    arguments.3,
                    arguments.4,
                    ioctl,
                    input.as_mut_ptr().cast(),
                    input_len,
                    output.as_mut_ptr().cast(),
                    output_len,
                )
            };
            assert_eq!(
                OBSERVATION.lock().unwrap().take().unwrap().report,
                Some(output)
            );
            assert!(receiver.try_recv().is_err());
        }
        unsafe {
            SetLastError(0x1234);
            invoke(
                arguments.0,
                arguments.1,
                arguments.2,
                arguments.3,
                arguments.4,
                IOCTL,
                std::ptr::dangling_mut(),
                8,
                std::ptr::dangling_mut(),
                9,
            );
            assert_eq!(GetLastError(), 0x5678);
        }
        assert!(receiver.try_recv().is_err());
        state.deactivate();
        unsafe {
            invoke(
                arguments.0,
                arguments.1,
                arguments.2,
                arguments.3,
                arguments.4,
                IOCTL,
                input.as_mut_ptr().cast(),
                8,
                output.as_mut_ptr().cast(),
                9,
            )
        };
        assert_eq!(
            OBSERVATION.lock().unwrap().take().unwrap().report,
            Some(output)
        );
        assert!(receiver.try_recv().is_err());

        // Pending and a real original-function buffer update cannot be reported as blocked success.
        for changed in [false, true] {
            let (sender, receiver) = mpsc::sync_channel(REPORT_CAPACITY);
            let state = Arc::new(CaptureState::new(sender, Vec::new()));
            state.renew(now_ms());
            set_capture(Some(Arc::clone(&state))).unwrap();
            output = original_output;
            CHANGE_BUFFER.store(changed, Ordering::Release);
            STATUS.store(if changed { 0 } else { 0x103 }, Ordering::Release);
            let status = unsafe {
                invoke(
                    arguments.0,
                    arguments.1,
                    arguments.2,
                    arguments.3,
                    arguments.4,
                    IOCTL,
                    input.as_mut_ptr().cast(),
                    8,
                    output.as_mut_ptr().cast(),
                    9,
                )
            };
            assert_eq!(status, if changed { 0 } else { 0x103 });
            assert_eq!(unsafe { GetLastError() }, 0x5678);
            assert!(!state.active(now_ms()));
            assert!(receiver.try_recv().is_err());
            assert_eq!(
                output,
                if changed {
                    [1, 0, 0, 0x81, 0, 0, 0, 0, 0]
                } else {
                    crate::protocol::clear_known_slots(&original_output, &[])
                }
            );
        }
        STATUS.store(0, Ordering::Release);
        CHANGE_BUFFER.store(false, Ordering::Release);
        set_capture(None).unwrap();
    }

    #[test]
    fn unreadable_memory_is_rejected_without_dereferencing_it() {
        assert!(copy_memory::<8>(std::ptr::null()).is_none());
        assert!(copy_memory::<8>(std::ptr::dangling::<c_void>()).is_none());
        let fixture = [1u8; 8];
        assert_eq!(copy_memory::<8>(fixture.as_ptr().cast()), Some(fixture));
    }
}
