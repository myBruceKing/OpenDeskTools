use std::ffi::{c_void, OsString};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ACCESS_DENIED, ERROR_BAD_LENGTH,
    ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW, GetProcAddress,
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows_sys::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_BINARY, REG_DWORD, REG_QWORD,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CreateRemoteThread, GetCurrentProcess, GetExitCodeThread, IsWow64Process, OpenProcess,
    OpenProcessToken, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION,
    PROCESS_VM_READ, PROCESS_VM_WRITE,
};

mod runtime_access;

use super::CaptureFailure;

#[cfg(target_arch = "x86_64")]
pub(super) const AGENT_BYTES: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/remote-input-agent.dll"));
#[cfg(not(target_arch = "x86_64"))]
pub(super) const AGENT_BYTES: &[u8] = &[];
pub(super) const AGENT_SHA256: &str = match option_env!("ODT_NATIVE_AGENT_SHA256") {
    Some(hash) => hash,
    None => "",
};

pub(super) struct TargetHost {
    pub pid: u32,
    address: u64,
}

struct HostMember {
    instance: String,
    pid: u32,
}

pub(super) fn locate_target(address: u64) -> Result<TargetHost, CaptureFailure> {
    let members = scan_hosts()?;
    let pid = select_exclusive_host(&members, address)?;
    // A system device host can deny even query-only access without this privilege.
    let _privilege = DebugPrivilege::enable()?;
    let process = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    verify_host_process(process.0)?;
    Ok(TargetHost { pid, address })
}

pub(super) fn start_agent(
    host: &TargetHost,
    path: &Path,
    config: &Path,
) -> Result<(), CaptureFailure> {
    let _privilege = DebugPrivilege::enable()?;
    let current = locate_target(host.address)?;
    if current.pid != host.pid {
        return Err(CaptureFailure::Retryable(
            "遥控器设备宿主已变化，正在重新确认。".to_owned(),
        ));
    }
    let dll = path.canonicalize().map_err(|_| "按键组件文件不可读取。")?;
    let bytes = std::fs::read(&dll).map_err(|_| "按键组件文件不可读取。")?;
    if format!("{:x}", Sha256::digest(&bytes)) != AGENT_SHA256 || pe_machine(&bytes) != Some(0x8664)
    {
        return Err("按键组件校验失败，需要固定版本的 Windows x64 组件。".into());
    }
    let process = open_process(
        host.pid,
        PROCESS_CREATE_THREAD
            | PROCESS_QUERY_INFORMATION
            | PROCESS_VM_OPERATION
            | PROCESS_VM_READ
            | PROCESS_VM_WRITE,
    )?;
    verify_host_process(process.0)?;
    runtime_access::allow_host_read(process.0, &dll, config, AGENT_SHA256)?;
    let mut modules = process_modules(host.pid)?;
    if !has_loaded_path(&modules, &dll) {
        let loader = remote_load_library_address(&modules)?;
        remote_call(process.0, loader, &dll, "加载原生组件")?;
        modules = process_modules(host.pid)?;
    }
    let expected = normalized_path(&dll.to_string_lossy());
    let module = modules
        .iter()
        .find(|module| normalized_path(&nul_string(&module.szExePath)) == expected)
        .ok_or("设备宿主未加载原生按键组件，请检查管理员权限及系统拦截提示。")?;
    let rva = export_rva(&bytes, b"OpenDeskToolsRemoteStart")
        .ok_or("原生按键组件缺少受支持的启动入口。")?;
    let result = remote_call(
        process.0,
        module.modBaseAddr as usize + rva as usize,
        config,
        "启动原生代理",
    )?;
    if result != 0 {
        return Err(format!("原生按键代理初始化失败（代码 {result}）。").into());
    }
    Ok(())
}

fn remote_call(
    process: HANDLE,
    function: usize,
    argument: &Path,
    stage: &str,
) -> Result<u32, String> {
    let wide = native_runtime_path(argument)
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let allocation = RemoteAllocation::write(process, &wide)?;
    let start = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void) -> u32>(function)
    };
    let thread = owned_handle(
        unsafe {
            CreateRemoteThread(
                process,
                null(),
                0,
                Some(start),
                allocation.pointer,
                0,
                null_mut(),
            )
        },
        "CreateRemoteThread",
    )?;
    let waited = unsafe { WaitForSingleObject(thread.0, 10_000) };
    if waited == WAIT_TIMEOUT {
        // The remote thread may still read this path; freeing it on timeout would be unsafe.
        std::mem::forget(allocation);
        return Err(format!(
            "设备宿主{stage}超时，状态尚未确认；未结束系统宿主。"
        ));
    }
    if waited != WAIT_OBJECT_0 {
        let error = api_error("WaitForSingleObject");
        std::mem::forget(allocation);
        return Err(error);
    }
    let mut result = 0;
    if unsafe { GetExitCodeThread(thread.0, &mut result) } == 0 {
        return Err(api_error("GetExitCodeThread"));
    }
    Ok(result)
}

fn select_exclusive_host(members: &[HostMember], address: u64) -> Result<u32, CaptureFailure> {
    let address = format!("{address:012x}");
    let mut targets = members
        .iter()
        .filter(|member| {
            let instance = member.instance.to_ascii_lowercase();
            instance.starts_with("bthledevice\\{00001812-0000-1000-8000-00805f9b34fb}")
                && instance.contains("vid&012717_pid&32b8_rev&00a4")
                && instance.contains(&address)
        })
        .map(|member| member.pid)
        .collect::<Vec<_>>();
    targets.sort_unstable();
    targets.dedup();
    if targets.is_empty() {
        return Err(CaptureFailure::Retryable(
            "所选遥控器的 HID 设备宿主尚未就绪，等待设备连接。".to_owned(),
        ));
    }
    let [pid] = targets.as_slice() else {
        return Err("无法唯一确认所选遥控器的 HID 设备宿主，完整按键支持未启动。".into());
    };
    if members.iter().any(|member| {
        member.pid == *pid && !member.instance.to_ascii_lowercase().contains(&address)
    }) {
        return Err("该设备宿主还承载其他设备，无法确认隔离范围，完整按键支持未启动。".into());
    }
    Ok(*pid)
}

fn scan_hosts() -> Result<Vec<HostMember>, String> {
    let root = RegKey::open(HKEY_LOCAL_MACHINE, "SYSTEM\\CurrentControlSet\\Enum")?
        .ok_or("Windows 设备注册表不可用。")?;
    let mut members = Vec::new();
    for enumerator_name in root.names()? {
        let Some(enumerator) = RegKey::open(root.0, &enumerator_name)? else {
            continue;
        };
        for device_name in enumerator.names()? {
            let Some(device) = RegKey::open(enumerator.0, &device_name)? else {
                continue;
            };
            for instance_name in device.names()? {
                let diagnostic = format!("{instance_name}\\Device Parameters\\WUDFDiagnosticInfo");
                let Some(diagnostic) = RegKey::open(device.0, &diagnostic)? else {
                    continue;
                };
                if let Some(pid) = diagnostic.host_pid()? {
                    members.push(HostMember {
                        instance: format!("{enumerator_name}\\{device_name}\\{instance_name}"),
                        pid,
                    });
                }
            }
        }
    }
    Ok(members)
}

struct RegKey(HKEY);

impl RegKey {
    fn open(parent: HKEY, path: &str) -> Result<Option<Self>, String> {
        let path = wide(path);
        let mut key = null_mut();
        let status = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ, &mut key) };
        match status {
            ERROR_SUCCESS => Ok(Some(Self(key))),
            // Unrelated system/driver subkeys under HKLM\...\Enum can deny
            // read access even to elevated processes; skip them instead of
            // aborting host discovery permanently.
            ERROR_FILE_NOT_FOUND | ERROR_ACCESS_DENIED => Ok(None),
            error => Err(format!("无法核对设备宿主注册表，Windows 错误 {error}。")),
        }
    }

    fn names(&self) -> Result<Vec<String>, String> {
        let mut names = Vec::new();
        for index in 0.. {
            let mut buffer = [0u16; 256];
            let mut length = buffer.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    buffer.as_mut_ptr(),
                    &mut length,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            match status {
                ERROR_SUCCESS => names.push(String::from_utf16_lossy(&buffer[..length as usize])),
                ERROR_NO_MORE_ITEMS => break,
                error => return Err(format!("无法完整枚举设备宿主，Windows 错误 {error}。")),
            }
        }
        Ok(names)
    }

    fn host_pid(&self) -> Result<Option<u32>, String> {
        let name = wide("HostPid");
        let mut value_type = 0;
        let mut size = 0;
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut value_type,
                null_mut(),
                &mut size,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS || !matches!(size, 4 | 8) {
            return Err("设备宿主进程号读取失败，未加载组件。".to_owned());
        }
        let mut bytes = [0u8; 8];
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut value_type,
                bytes.as_mut_ptr(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("设备宿主进程号读取失败，Windows 错误 {status}。"));
        }
        decode_host_pid(value_type, &bytes[..size as usize])
            .ok_or_else(|| "设备宿主进程号格式不正确，未加载组件。".to_owned())
    }
}

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn decode_host_pid(value_type: u32, bytes: &[u8]) -> Option<Option<u32>> {
    let pid = match (value_type, bytes.len()) {
        (REG_BINARY | REG_DWORD, 4) => u64::from(u32::from_le_bytes(bytes.try_into().ok()?)),
        (REG_BINARY | REG_QWORD, 8) => u64::from_le_bytes(bytes.try_into().ok()?),
        _ => return None,
    };
    Some(if pid == 0 {
        None
    } else {
        Some(u32::try_from(pid).ok()?)
    })
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn owned_handle(handle: HANDLE, stage: &str) -> Result<OwnedHandle, String> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        Err(api_error(stage))
    } else {
        Ok(OwnedHandle(handle))
    }
}

fn open_process(pid: u32, access: u32) -> Result<OwnedHandle, CaptureFailure> {
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if !handle.is_null() {
        return Ok(OwnedHandle(handle));
    }
    let code = unsafe { GetLastError() };
    let message = format!("设备宿主操作 OpenProcess 失败，Windows 错误 {code}。");
    Err(if matches!(code, 87 | 1168) {
        CaptureFailure::Retryable(message)
    } else {
        CaptureFailure::Permanent(message)
    })
}

fn verify_host_process(process: HANDLE) -> Result<(), String> {
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) } == 0 {
        return Err(api_error("QueryFullProcessImageNameW"));
    }
    let actual = String::from_utf16_lossy(&buffer[..length as usize]);
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if length == 0 || length as usize >= buffer.len() {
        return Err(api_error("GetSystemDirectoryW"));
    }
    let expected = format!(
        "{}\\WUDFHost.exe",
        String::from_utf16_lossy(&buffer[..length as usize])
    );
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err("目标进程不是 Windows 系统设备宿主，未加载组件。".to_owned());
    }
    let mut wow64 = 0;
    if unsafe { IsWow64Process(process, &mut wow64) } == 0 {
        return Err(api_error("IsWow64Process"));
    }
    if wow64 != 0 || !cfg!(target_arch = "x86_64") {
        return Err("完整按键组件仅支持当前 Windows x64 设备宿主。".to_owned());
    }
    let image = std::fs::read(&actual).map_err(|_| "无法核对设备宿主架构。")?;
    if pe_machine(&image) != Some(0x8664) {
        return Err("设备宿主不是 Windows x64，未加载组件。".to_owned());
    }
    Ok(())
}

fn process_modules(pid: u32) -> Result<Vec<MODULEENTRY32W>, String> {
    let mut snapshot = INVALID_HANDLE_VALUE;
    for _ in 0..3 {
        snapshot =
            unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) };
        if snapshot != INVALID_HANDLE_VALUE || unsafe { GetLastError() } != ERROR_BAD_LENGTH {
            break;
        }
    }
    let snapshot = owned_handle(snapshot, "CreateToolhelp32Snapshot")?;
    let mut module: MODULEENTRY32W = unsafe { zeroed() };
    module.dwSize = size_of::<MODULEENTRY32W>() as u32;
    let mut modules = Vec::new();
    if unsafe { Module32FirstW(snapshot.0, &mut module) } == 0 {
        return Err(api_error("Module32FirstW"));
    }
    loop {
        modules.push(module);
        if unsafe { Module32NextW(snapshot.0, &mut module) } == 0 {
            let error = unsafe { GetLastError() };
            if error != ERROR_NO_MORE_FILES {
                return Err(format!("设备宿主模块枚举失败，Windows 错误 {error}。"));
            }
            break;
        }
    }
    Ok(modules)
}

fn has_loaded_path(modules: &[MODULEENTRY32W], path: &Path) -> bool {
    let expected = normalized_path(&path.to_string_lossy());
    modules
        .iter()
        .any(|module| normalized_path(&nul_string(&module.szExePath)) == expected)
}

fn remote_load_library_address(modules: &[MODULEENTRY32W]) -> Result<usize, String> {
    let kernel = unsafe { GetModuleHandleW(wide("kernel32.dll").as_ptr()) };
    if kernel.is_null() {
        return Err(api_error("GetModuleHandleW"));
    }
    let function = unsafe { GetProcAddress(kernel, c"LoadLibraryW".as_ptr().cast()) }
        .ok_or_else(|| api_error("GetProcAddress"))? as usize;
    let mut owner = null_mut();
    if unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            function as *const u16,
            &mut owner,
        )
    } == 0
    {
        return Err(api_error("GetModuleHandleExW"));
    }
    let mut path = [0u16; 32768];
    if unsafe { GetModuleFileNameW(owner, path.as_mut_ptr(), path.len() as u32) } == 0 {
        return Err(api_error("GetModuleFileNameW"));
    }
    let owner_path = nul_string(&path);
    let name = Path::new(&owner_path)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("无法定位系统加载器模块。")?;
    let remote = modules
        .iter()
        .find(|module| nul_string(&module.szModule).eq_ignore_ascii_case(name))
        .ok_or("设备宿主中缺少系统加载器模块。")?;
    Ok(remote.modBaseAddr as usize + (function - owner as usize))
}

struct DebugPrivilege {
    token: OwnedHandle,
    previous: TOKEN_PRIVILEGES,
}

impl DebugPrivilege {
    fn enable() -> Result<Self, String> {
        let mut token = null_mut();
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
        } == 0
        {
            return Err(api_error("OpenProcessToken"));
        }
        let token = owned_handle(token, "OpenProcessToken")?;
        let mut requested: TOKEN_PRIVILEGES = unsafe { zeroed() };
        requested.PrivilegeCount = 1;
        requested.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        if unsafe {
            LookupPrivilegeValueW(
                null(),
                wide("SeDebugPrivilege").as_ptr(),
                &mut requested.Privileges[0].Luid,
            )
        } == 0
        {
            return Err(api_error("LookupPrivilegeValueW"));
        }
        let mut previous = unsafe { zeroed() };
        let mut returned = 0;
        unsafe { SetLastError(0) };
        let adjusted = unsafe {
            AdjustTokenPrivileges(
                token.0,
                0,
                &requested,
                size_of::<TOKEN_PRIVILEGES>() as u32,
                &mut previous,
                &mut returned,
            )
        };
        let error = unsafe { GetLastError() };
        if adjusted == 0 || error != 0 {
            return Err(format!(
                "无法取得设备宿主加载权限，请以管理员运行（Windows 错误 {error}）。"
            ));
        }
        Ok(Self { token, previous })
    }
}

impl Drop for DebugPrivilege {
    fn drop(&mut self) {
        if self.previous.PrivilegeCount > 0 {
            unsafe {
                AdjustTokenPrivileges(self.token.0, 0, &self.previous, 0, null_mut(), null_mut())
            };
        }
    }
}

struct RemoteAllocation {
    process: HANDLE,
    pointer: *mut c_void,
}

impl RemoteAllocation {
    fn write(process: HANDLE, value: &[u16]) -> Result<Self, String> {
        let bytes = std::mem::size_of_val(value);
        let pointer = unsafe {
            VirtualAllocEx(
                process,
                null(),
                bytes,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if pointer.is_null() {
            return Err(api_error("VirtualAllocEx"));
        }
        let allocation = Self { process, pointer };
        let mut written = 0;
        if unsafe {
            WriteProcessMemory(process, pointer, value.as_ptr().cast(), bytes, &mut written)
        } == 0
            || written != bytes
        {
            return Err(api_error("WriteProcessMemory"));
        }
        Ok(allocation)
    }
}

impl Drop for RemoteAllocation {
    fn drop(&mut self) {
        unsafe { VirtualFreeEx(self.process, self.pointer, 0, MEM_RELEASE) };
    }
}

fn pe_machine(bytes: &[u8]) -> Option<u16> {
    if bytes.get(..2)? != b"MZ" {
        return None;
    }
    let offset = u32::from_le_bytes(bytes.get(0x3c..0x40)?.try_into().ok()?) as usize;
    if bytes.get(offset..offset + 4)? != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes(
        bytes.get(offset + 4..offset + 6)?.try_into().ok()?,
    ))
}

fn export_rva(bytes: &[u8], name: &[u8]) -> Option<u32> {
    let u16_at = |offset: usize| {
        Some(u16::from_le_bytes(
            bytes.get(offset..offset + 2)?.try_into().ok()?,
        ))
    };
    let u32_at = |offset: usize| {
        Some(u32::from_le_bytes(
            bytes.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    if pe_machine(bytes)? != 0x8664 {
        return None;
    }
    let pe = u32_at(0x3c)? as usize;
    let optional = pe + 24;
    if u16_at(optional)? != 0x20b {
        return None;
    }
    let section_start = optional + u16_at(pe + 20)? as usize;
    let offset_of = |rva: u32| -> Option<usize> {
        if rva < u32_at(optional + 60)? {
            return Some(rva as usize);
        }
        for index in 0..u16_at(pe + 6)? as usize {
            let section = section_start + index * 40;
            let start = u32_at(section + 12)?;
            let size = u32_at(section + 16)?;
            if rva >= start && rva - start < size {
                return Some(u32_at(section + 20)? as usize + (rva - start) as usize);
            }
        }
        None
    };
    let directory_rva = u32_at(optional + 112)?;
    let directory = offset_of(directory_rva)?;
    let count = u32_at(directory + 24)? as usize;
    if directory_rva == 0 || count > bytes.len() / 4 {
        return None;
    }
    let functions = offset_of(u32_at(directory + 28)?)?;
    let names = offset_of(u32_at(directory + 32)?)?;
    let ordinals = offset_of(u32_at(directory + 36)?)?;
    for index in 0..count {
        let string = offset_of(u32_at(names + index * 4)?)?;
        if bytes.get(string..string + name.len())? == name
            && bytes.get(string + name.len()) == Some(&0)
        {
            let ordinal = u16_at(ordinals + index * 2)? as usize;
            if ordinal >= u32_at(directory + 20)? as usize {
                return None;
            }
            let rva = u32_at(functions + ordinal * 4)?;
            // Forwarded exports are strings rather than callable entry points.
            if rva == 0 || (rva >= directory_rva && rva - directory_rva < u32_at(optional + 116)?) {
                return None;
            }
            offset_of(rva)?;
            return Some(rva);
        }
    }
    None
}

fn normalized_path(path: &str) -> String {
    path.strip_prefix("\\\\?\\")
        .unwrap_or(path)
        .to_ascii_lowercase()
}

pub(super) fn native_runtime_path(path: &Path) -> PathBuf {
    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    // Keep native load arguments in ordinary DOS/UNC form without losing UTF-16.
    if wide.starts_with(&[92, 92, 63, 92]) {
        wide.drain(..4);
        if wide.starts_with(&[85, 78, 67, 92]) {
            wide.splice(..4, [92, 92]);
        }
    }
    PathBuf::from(OsString::from_wide(&wide))
}

fn nul_string(value: &[u16]) -> String {
    String::from_utf16_lossy(
        &value[..value
            .iter()
            .position(|value| *value == 0)
            .unwrap_or(value.len())],
    )
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn api_error(stage: &str) -> String {
    let error = unsafe { GetLastError() };
    format!("设备宿主操作 {stage} 失败，Windows 错误 {error}。")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token_diagnostics(process: HANDLE) -> (bool, bool) {
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenElevation, TokenPrivileges, LUID_AND_ATTRIBUTES,
            TOKEN_ELEVATION,
        };
        let mut token = null_mut();
        assert_ne!(
            unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) },
            0
        );
        let token = owned_handle(token, "OpenProcessToken").unwrap();
        let mut elevation: TOKEN_ELEVATION = unsafe { zeroed() };
        let mut size = 0;
        assert_ne!(
            unsafe {
                GetTokenInformation(
                    token.0,
                    TokenElevation,
                    (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                    size_of::<TOKEN_ELEVATION>() as u32,
                    &mut size,
                )
            },
            0
        );
        unsafe { GetTokenInformation(token.0, TokenPrivileges, null_mut(), 0, &mut size) };
        let mut bytes = vec![0u8; size as usize];
        assert_ne!(
            unsafe {
                GetTokenInformation(
                    token.0,
                    TokenPrivileges,
                    bytes.as_mut_ptr().cast(),
                    size,
                    &mut size,
                )
            },
            0
        );
        let mut luid = unsafe { zeroed() };
        assert_ne!(
            unsafe { LookupPrivilegeValueW(null(), wide("SeDebugPrivilege").as_ptr(), &mut luid) },
            0
        );
        let count = unsafe { bytes.as_ptr().cast::<u32>().read_unaligned() } as usize;
        let offset = std::mem::offset_of!(TOKEN_PRIVILEGES, Privileges);
        let enabled = (0..count).any(|index| {
            let privilege = unsafe {
                bytes
                    .as_ptr()
                    .add(offset + index * size_of::<LUID_AND_ATTRIBUTES>())
                    .cast::<LUID_AND_ATTRIBUTES>()
                    .read_unaligned()
            };
            privilege.Luid.LowPart == luid.LowPart
                && privilege.Luid.HighPart == luid.HighPart
                && privilege.Attributes & SE_PRIVILEGE_ENABLED != 0
        });
        (elevation.TokenIsElevated != 0, enabled)
    }

    #[test]
    fn native_runtime_paths_keep_native_spelling_without_extended_prefix() {
        for (input, expected) in [
            (r"D:\Tools\代理\Gadget.dll", r"D:\Tools\代理\Gadget.dll"),
            (r"\\?\D:\Tools\代理\Gadget.dll", r"D:\Tools\代理\Gadget.dll"),
            (
                r"\\?\UNC\Server\Share\Gadget.dll",
                r"\\Server\Share\Gadget.dll",
            ),
        ] {
            assert_eq!(native_runtime_path(Path::new(input)), Path::new(expected));
        }
    }

    #[test]
    #[ignore = "read-only selected-host access check requiring explicit address and administrator token"]
    fn authorized_selected_host_query_uses_scoped_privilege() {
        assert_eq!(
            std::env::var("OPENDESKTOOLS_REPORT_ACCESS_PROBE").as_deref(),
            Ok("selected-device-read-only")
        );
        let address = std::env::var("OPENDESKTOOLS_REPORT_LIVE_ADDRESS")
            .expect("explicit selected device required");
        assert_eq!(address.len(), 12);
        let address = u64::from_str_radix(&address, 16).expect("selected device address");
        let pid = select_exclusive_host(&scan_hosts().unwrap(), address).unwrap();
        if let Ok(app_pid) = std::env::var("OPENDESKTOOLS_REPORT_APPLICATION_PID") {
            let privilege = DebugPrivilege::enable().unwrap();
            let process =
                open_process(app_pid.parse().unwrap(), PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
            let (elevated, debug_enabled) = token_diagnostics(process.0);
            println!("application_token elevated={elevated} debug_enabled={debug_enabled}");
            drop(privilege);
        }
        let mut token = null_mut();
        assert_ne!(
            unsafe {
                OpenProcessToken(
                    GetCurrentProcess(),
                    TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
                    &mut token,
                )
            },
            0
        );
        let token = owned_handle(token, "OpenProcessToken").unwrap();
        let mut disabled: TOKEN_PRIVILEGES = unsafe { zeroed() };
        disabled.PrivilegeCount = 1;
        assert_ne!(
            unsafe {
                LookupPrivilegeValueW(
                    null(),
                    wide("SeDebugPrivilege").as_ptr(),
                    &mut disabled.Privileges[0].Luid,
                )
            },
            0
        );
        let mut previous = unsafe { zeroed() };
        let mut returned = 0;
        unsafe { SetLastError(0) };
        assert_ne!(
            unsafe {
                AdjustTokenPrivileges(
                    token.0,
                    0,
                    &disabled,
                    size_of::<TOKEN_PRIVILEGES>() as u32,
                    &mut previous,
                    &mut returned,
                )
            },
            0
        );
        assert_eq!(unsafe { GetLastError() }, 0);
        let _restore_test_token = DebugPrivilege { token, previous };
        assert!(!token_diagnostics(unsafe { GetCurrentProcess() }).1);
        let before = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION);
        let previously_denied = before.is_err();
        println!(
            "selected_host_access pid={pid} before_scope={}",
            before
                .as_ref()
                .err()
                .map(ToString::to_string)
                .unwrap_or_else(|| "allowed".to_owned())
        );
        drop(before);
        let host =
            locate_target(address).expect("selected host query activates its required privilege");
        assert_eq!(host.pid, pid);
        let after = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION);
        println!(
            "selected_host_access pid={pid} after_scope={}",
            after
                .as_ref()
                .err()
                .map(ToString::to_string)
                .unwrap_or_else(|| "allowed".to_owned())
        );
        if previously_denied {
            assert!(
                after.is_err(),
                "query must restore the previous privilege state"
            );
        }
        {
            let _outer_privilege = DebugPrivilege::enable().unwrap();
            assert_eq!(locate_target(address).unwrap().pid, pid);
            assert!(token_diagnostics(unsafe { GetCurrentProcess() }).1);
        }
        assert!(!token_diagnostics(unsafe { GetCurrentProcess() }).1);
        println!("selected_host_access verified=true component_loaded=false input_sent=false host_modified=false");
    }

    #[test]
    #[ignore = "requires explicit selected-device permission, administrator token and pinned component"]
    fn authorized_native_agent_start_at_explicit_path() {
        assert_eq!(
            std::env::var("OPENDESKTOOLS_REPORT_LOAD_ALLOW").as_deref(),
            Ok("selected-device-only")
        );
        let address = std::env::var("OPENDESKTOOLS_REPORT_LIVE_ADDRESS")
            .expect("explicit selected device required");
        assert_eq!(address.len(), 12);
        let address = u64::from_str_radix(&address, 16).expect("selected device address");
        let path = std::env::var_os("OPENDESKTOOLS_REPORT_LIVE_DLL")
            .expect("explicit fixed component path required");
        let config = std::env::var_os("OPENDESKTOOLS_REPORT_LIVE_CONFIG")
            .expect("explicit session configuration required");
        let host = locate_target(address).expect("exclusive selected-device host");
        start_agent(&host, Path::new(&path), Path::new(&config))
            .expect("authorized native agent start");
        println!("selected_device_component_loaded host_pid={}", host.pid);
    }

    #[test]
    fn host_pid_reads_real_binary_width_without_truncating() {
        assert_eq!(
            decode_host_pid(REG_BINARY, &25456u64.to_le_bytes()),
            Some(Some(25456))
        );
        assert_eq!(
            decode_host_pid(REG_DWORD, &25456u32.to_le_bytes()),
            Some(Some(25456))
        );
        assert_eq!(decode_host_pid(REG_QWORD, &0u64.to_le_bytes()), Some(None));
        assert_eq!(
            decode_host_pid(REG_BINARY, &(u32::MAX as u64 + 1).to_le_bytes()),
            None
        );
        assert_eq!(decode_host_pid(REG_BINARY, &[1, 2]), None);
    }

    #[test]
    fn target_host_requires_selected_address_hid_service_and_exclusive_members() {
        let target = "BTHLEDevice\\{00001812-0000-1000-8000-00805F9B34FB}_Dev_VID&012717_PID&32b8_REV&00a4_E85540E11A8F\\1";
        let mut members = vec![HostMember {
            instance: target.to_owned(),
            pid: 100,
        }];
        assert_eq!(
            select_exclusive_host(&members, 0xE85540E11A8F).unwrap(),
            100
        );
        assert!(matches!(
            select_exclusive_host(&members, 0xE85540E11A80),
            Err(CaptureFailure::Retryable(_))
        ));
        members.push(HostMember {
            instance: "HID\\OtherDevice\\1".to_owned(),
            pid: 100,
        });
        assert!(select_exclusive_host(&members, 0xE85540E11A8F).is_err());
        members[1].pid = 101;
        assert_eq!(
            select_exclusive_host(&members, 0xE85540E11A8F).unwrap(),
            100
        );
        members.push(HostMember {
            instance: target.to_owned(),
            pid: 102,
        });
        assert!(select_exclusive_host(&members, 0xE85540E11A8F).is_err());
    }

    #[test]
    fn embedded_native_agent_hash_machine_and_export_are_checked() {
        assert_eq!(format!("{:x}", Sha256::digest(AGENT_BYTES)), AGENT_SHA256);
        assert_eq!(pe_machine(AGENT_BYTES), Some(0x8664));
        assert!(export_rva(AGENT_BYTES, b"OpenDeskToolsRemoteStart").is_some());
        assert!(export_rva(AGENT_BYTES, b"NoSuchExport").is_none());
        assert!(export_rva(&AGENT_BYTES[..100], b"OpenDeskToolsRemoteStart").is_none());
        let mut bytes = vec![0u8; 0x46];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        bytes[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
        assert_eq!(pe_machine(&bytes), Some(0x8664));
        assert_eq!(pe_machine(&bytes[..0x44]), None);
        assert_eq!(
            normalized_path("\\\\?\\C:\\One.dll"),
            normalized_path("c:\\one.dll")
        );
    }
}
