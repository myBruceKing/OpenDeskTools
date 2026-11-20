use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{GetLastError, LocalFree, ERROR_INSUFFICIENT_BUFFER, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W,
    GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN,
    TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSID, SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
use windows_sys::Win32::System::Threading::OpenProcessToken;

use super::{api_error, owned_handle};

pub(super) fn allow_host_read(
    process: HANDLE,
    dll: &Path,
    config: &Path,
    hash: &str,
) -> Result<(), String> {
    let directory = component_directory(dll, config, hash)?;
    let mut token = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(api_error("OpenProcessToken(host)"));
    }
    let token = owned_handle(token, "OpenProcessToken(host)")?;
    let mut size = 0;
    unsafe { GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut size) };
    let error = unsafe { GetLastError() };
    if error != ERROR_INSUFFICIENT_BUFFER {
        return Err(access_error("GetTokenInformation(size)", error));
    }
    let mut information = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            information.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(api_error("GetTokenInformation(host user)"));
    }
    // The SID borrows this aligned token buffer through the ACL operation.
    let user = unsafe { &*information.as_ptr().cast::<TOKEN_USER>() };
    grant_directory(&directory, user.User.Sid)
}

fn component_directory(dll: &Path, config: &Path, hash: &str) -> Result<PathBuf, String> {
    let directory = dll.parent().ok_or("原生组件目录不可用。")?;
    let config = config
        .canonicalize()
        .map_err(|_| "原生组件会话配置不可读取。")?;
    let expected = format!("native-{}", &hash[..16]);
    if directory.file_name() != Some(std::ffi::OsStr::new(&expected))
        || config.parent() != Some(directory)
    {
        return Err("原生组件与会话配置必须位于同一专用版本目录，未更改文件权限。".to_owned());
    }
    Ok(directory.to_owned())
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

struct DirectorySecurity {
    _descriptor: LocalMemory,
    acl: *mut ACL,
}

fn read_security(path: &Path) -> Result<DirectorySecurity, String> {
    let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut acl = null_mut();
    let mut descriptor = null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(access_error("GetNamedSecurityInfoW", status));
    }
    Ok(DirectorySecurity {
        _descriptor: LocalMemory(descriptor),
        acl,
    })
}

fn trustee(sid: PSID) -> TRUSTEE_W {
    TRUSTEE_W {
        pMultipleTrustee: null_mut(),
        MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
        TrusteeForm: TRUSTEE_IS_SID,
        TrusteeType: TRUSTEE_IS_UNKNOWN,
        ptstrName: sid.cast(),
    }
}

fn grant_directory(directory: &Path, sid: PSID) -> Result<(), String> {
    let existing = read_security(directory)?;
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        Trustee: trustee(sid),
    };
    let mut acl = null_mut();
    let status = unsafe { SetEntriesInAclW(1, &entry, existing.acl, &mut acl) };
    if status != 0 {
        return Err(access_error("SetEntriesInAclW", status));
    }
    let _acl = LocalMemory(acl.cast());
    let directory: Vec<_> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
    let status = unsafe {
        SetNamedSecurityInfoW(
            directory.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null(),
        )
    };
    if status != 0 {
        return Err(access_error("SetNamedSecurityInfoW", status));
    }
    Ok(())
}

fn access_error(stage: &str, error: u32) -> String {
    format!("原生组件宿主读取权限准备失败（{stage}，Windows 错误 {error}），未加载组件。")
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
        GetEffectiveRightsFromAclW,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, PROTECTED_DACL_SECURITY_INFORMATION,
    };

    fn text(pointer: *const u16, length: u32) -> String {
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(pointer, length as usize) })
            .trim_end_matches('\0')
            .to_owned()
    }

    fn security_string(path: &Path) -> String {
        let security = read_security(path).unwrap();
        let mut value = null_mut();
        let mut length = 0;
        assert_ne!(
            unsafe {
                ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    security._descriptor.0,
                    1,
                    DACL_SECURITY_INFORMATION
                        | OWNER_SECURITY_INFORMATION
                        | GROUP_SECURITY_INFORMATION,
                    &mut value,
                    &mut length,
                )
            },
            0
        );
        let _value = LocalMemory(value.cast());
        text(value, length)
    }

    fn make_private(path: &Path) {
        let existing = read_security(path).unwrap();
        let mut owner = null_mut();
        let mut defaulted = 0;
        assert_ne!(
            unsafe {
                GetSecurityDescriptorOwner(existing._descriptor.0, &mut owner, &mut defaulted)
            },
            0
        );
        let mut owner_text = null_mut();
        assert_ne!(unsafe { ConvertSidToStringSidW(owner, &mut owner_text) }, 0);
        let _owner_text = LocalMemory(owner_text.cast());
        let mut length = 0;
        while unsafe { *owner_text.add(length) } != 0 {
            length += 1;
        }
        let sddl = format!(
            "D:P(A;OICI;FA;;;{})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
            text(owner_text, length as u32)
        );
        let sddl: Vec<_> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut descriptor = null_mut();
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor,
                    null_mut(),
                )
            },
            0
        );
        let _descriptor = LocalMemory(descriptor);
        let mut present = 0;
        let mut acl = null_mut();
        assert_ne!(
            unsafe {
                GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted)
            },
            0
        );
        let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        assert_eq!(
            unsafe {
                SetNamedSecurityInfoW(
                    path.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    acl,
                    null(),
                )
            },
            0
        );
    }

    fn local_service() -> LocalMemory {
        let mut sid = null_mut();
        let value: Vec<_> = "S-1-5-19".encode_utf16().chain(Some(0)).collect();
        assert_ne!(
            unsafe { ConvertStringSidToSidW(value.as_ptr(), &mut sid) },
            0
        );
        LocalMemory(sid)
    }

    fn rights(path: &Path, sid: PSID) -> u32 {
        let security = read_security(path).unwrap();
        let mut rights = 0;
        assert_eq!(
            unsafe { GetEffectiveRightsFromAclW(security.acl, &trustee(sid), &mut rights) },
            0
        );
        rights
    }

    #[test]
    fn component_grant_covers_existing_and_future_files_without_host_write_or_parent_changes() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("native-fixture");
        let sibling = root.path().join("unrelated");
        std::fs::create_dir(&directory).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        make_private(&directory);
        let dll = directory.join("component.dll");
        let config = directory.join("session.json");
        std::fs::write(&dll, b"fixture only").unwrap();
        std::fs::write(&config, b"{}").unwrap();
        let sid = local_service();
        assert_eq!(rights(&dll, sid.0) & FILE_GENERIC_READ, 0);
        let parent_before = security_string(root.path());
        let sibling_before = security_string(&sibling);
        let before = security_string(&directory);
        grant_directory(&directory, sid.0).unwrap();
        let first = security_string(&directory);
        grant_directory(&directory, sid.0).unwrap();
        assert_eq!(security_string(&directory), first);
        assert_eq!(before.split("D:").next(), first.split("D:").next());
        let temporary = directory.join("session.tmp");
        let later = directory.join("later-session.json");
        std::fs::write(&temporary, b"{}").unwrap();
        std::fs::rename(&temporary, &later).unwrap();
        for path in [&dll, &config, &later] {
            let access = rights(path, sid.0);
            assert_eq!(
                access & (FILE_GENERIC_READ | FILE_GENERIC_EXECUTE),
                FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
            );
            assert_eq!(access & (0x2 | 0x4 | 0x10000 | 0x40000 | 0x80000), 0);
            assert!(std::fs::read(path).is_ok());
        }
        assert_eq!(security_string(root.path()), parent_before);
        assert_eq!(security_string(&sibling), sibling_before);
        assert!(grant_directory(&root.path().join("missing"), sid.0).is_err());
    }

    #[test]
    fn permission_scope_requires_same_canonical_component_version_directory() {
        let root = tempfile::tempdir().unwrap();
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let directory = root.path().join("native-0123456789abcdef");
        std::fs::create_dir(&directory).unwrap();
        let dll = directory.join("component.dll");
        let config = directory.join("session.json");
        std::fs::write(&dll, b"fixture").unwrap();
        std::fs::write(&config, b"{}").unwrap();
        let dll = dll.canonicalize().unwrap();
        assert_eq!(
            component_directory(&dll, &config, hash).unwrap(),
            directory.canonicalize().unwrap()
        );
        let outside = root.path().join("outside.json");
        std::fs::write(&outside, b"{}").unwrap();
        assert!(component_directory(&dll, &outside, hash).is_err());
        assert!(component_directory(
            &dll,
            &config,
            "fedcba98765432100123456789abcdef0123456789abcdef0123456789abcdef"
        )
        .is_err());
    }
}
