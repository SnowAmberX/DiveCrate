use super::fsx;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{OsString, c_void},
    fs::{File, OpenOptions},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree, RPC_E_CHANGED_MODE,
    },
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SE_FILE_OBJECT,
        },
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorControl,
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CREATE_NEW, CreateFileW, DELETE, FILE_ALL_ACCESS, FILE_ATTRIBUTE_NORMAL,
        FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FileDispositionInfo,
        GetVolumeInformationByHandleW, SetFileInformationByHandle,
    },
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
    UI::Shell::{FOLDERID_RoamingAppData, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
};

const NO_BACKUP: &str = "SETTINGS_BACKUP_UNSAFE 资料库不能安全保存这次编辑的写前备份";
const FILE_PERSISTENT_ACLS: u32 = 8;

pub fn current_root() -> Option<PathBuf> {
    let path = known_directory(&FOLDERID_RoamingAppData)?;
    fsx::local_existing(&path.join("Arrowhead/Helldivers2"), true)
}

pub(crate) fn known_directory(folder: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut shell_path = null_mut();
    // SAFETY: COM is initialized for this thread if needed. Shell-owned memory is
    // freed here, including when the call fails with a non-null result.
    unsafe {
        let hresult = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if hresult < 0 && hresult != RPC_E_CHANGED_MODE {
            return None;
        }
        let status = SHGetKnownFolderPath(
            folder,
            KF_FLAG_DONT_VERIFY as u32,
            null_mut(),
            &mut shell_path,
        );
        let path = (status >= 0 && !shell_path.is_null())
            .then(|| PathBuf::from(OsString::from_wide(terminated(shell_path))));
        CoTaskMemFree(shell_path.cast());
        if hresult >= 0 {
            CoUninitialize();
        }
        path
    }
}

// The callers obtain NUL-terminated strings from Win32 APIs and keep the
// underlying allocation alive until they have copied the string.
unsafe fn terminated<'a>(pointer: *const u16) -> &'a [u16] {
    let mut len = 0;
    // SAFETY: the documented NUL terminator is part of the allocation.
    unsafe {
        while *pointer.add(len) != 0 {
            len += 1;
        }
        std::slice::from_raw_parts(pointer, len)
    }
}

pub(super) fn open_pair_member(path: &Path, write: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(write)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .context("SETTINGS_BUSY 无法保护这份设置，请退出游戏或关闭其他编辑器后重试")?;
    identity(&file)?;
    Ok(file)
}

pub(super) fn identity(file: &File) -> Result<fsx::Identity> {
    let meta = file.metadata()?;
    let identity = fsx::file_id(file)?;
    ensure!(
        meta.is_file() && !fsx::link(&meta) && identity.links == 1,
        "SETTINGS_SOURCE_CHANGED 设置文件已变化或存在额外链接"
    );
    Ok(identity)
}

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: the pointer was allocated by a Win32 function requiring LocalFree.
        unsafe { LocalFree(self.0) };
    }
}

struct CurrentUser {
    token_user: Box<[usize; 32]>,
}

impl CurrentUser {
    fn open() -> Result<Self> {
        let mut token = null_mut();
        let mut user = Self {
            token_user: Box::new([0; 32]),
        };
        let mut size = 0;
        // SAFETY: token ownership is transferred after a successful open; the
        // aligned output buffer remains live until this caller extracts the SID.
        unsafe {
            ensure!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0,
                "{NO_BACKUP}"
            );
            let token = OwnedHandle::from_raw_handle(token);
            ensure!(
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    user.token_user.as_mut_ptr().cast(),
                    std::mem::size_of_val(user.token_user.as_ref()) as u32,
                    &mut size,
                ) != 0
                    && size as usize >= std::mem::size_of::<TOKEN_USER>(),
                "{NO_BACKUP}"
            );
        }
        Ok(user)
    }

    fn sid(&self) -> PSID {
        // SAFETY: GetTokenInformation initialized the aligned TOKEN_USER and
        // its SID in the heap allocation, which stays at the same address.
        unsafe { (*self.token_user.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

pub(super) struct PrivateFiles {
    user: CurrentUser,
    descriptor: LocalAllocation,
}

impl PrivateFiles {
    pub(super) fn open(directory: &File) -> Result<Self> {
        let mut flags = 0;
        // SAFETY: the live directory handle and output flag remain valid across the call.
        unsafe {
            ensure!(
                GetVolumeInformationByHandleW(
                    directory.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    null_mut(),
                    &mut flags,
                    null_mut(),
                    0
                ) != 0
                    && flags & FILE_PERSISTENT_ACLS != 0,
                "{NO_BACKUP}"
            );
        }
        let user = CurrentUser::open()?;
        let mut text = null_mut();
        // SAFETY: the SID belongs to the token information and outlives conversion.
        ensure!(
            unsafe { ConvertSidToStringSidW(user.sid(), &mut text) } != 0 && !text.is_null(),
            "{NO_BACKUP}"
        );
        let text = LocalAllocation(text.cast());
        // SAFETY: the conversion succeeded, yielding a NUL-terminated SID string.
        let sid = unsafe { String::from_utf16(terminated(text.0.cast()))? };
        let sddl: Vec<_> = format!("O:{sid}D:P(A;;FA;;;{sid})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = null_mut();
        // SAFETY: the SDDL is terminated and the descriptor is freed by LocalAllocation.
        ensure!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor,
                    null_mut(),
                )
            } != 0,
            "{NO_BACKUP}"
        );
        Ok(Self {
            user,
            descriptor: LocalAllocation(descriptor),
        })
    }

    pub(super) fn create_empty(&self, path: &Path) -> Result<File> {
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: 0,
        };
        // SAFETY: the new pathname and explicit, non-inheritable file security
        // descriptor remain alive until CreateFileW has consumed them.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE | DELETE,
                FILE_SHARE_READ,
                &attrs,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        ensure!(handle != INVALID_HANDLE_VALUE, "{NO_BACKUP}");
        // SAFETY: this handle was opened successfully and is only owned here.
        let file = unsafe { File::from_raw_handle(handle) };
        if let Err(error) = self.verify(&file).and_then(|()| Ok(file.sync_all()?)) {
            let _ = remove_on_close(&file);
            return Err(error.context(NO_BACKUP));
        }
        Ok(file)
    }

    pub(super) fn open_existing(&self, path: &Path) -> Result<File> {
        let file = OpenOptions::new()
            .access_mode(GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .context(NO_BACKUP)?;
        self.verify(&file)?;
        Ok(file)
    }

    fn verify(&self, file: &File) -> Result<()> {
        identity(file)?;
        let mut owner = null_mut();
        let mut dacl: *mut ACL = null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: GetSecurityInfo fills borrowed pointers into the returned,
        // owned descriptor. Only the single verified ACE is inspected.
        unsafe {
            let status = GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            );
            let descriptor = LocalAllocation(descriptor);
            ensure!(
                status == 0
                    && !owner.is_null()
                    && !dacl.is_null()
                    && !descriptor.0.is_null()
                    && EqualSid(owner, self.user.sid()) != 0
                    && (*dacl).AceCount == 1,
                "{NO_BACKUP}"
            );
            let mut control = 0;
            let mut revision = 0;
            ensure!(
                GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) != 0
                    && control & SE_DACL_PROTECTED != 0,
                "{NO_BACKUP}"
            );
            let mut ace = null_mut();
            ensure!(
                GetAce(dacl, 0, &mut ace) != 0 && !ace.is_null(),
                "{NO_BACKUP}"
            );
            let header = &*ace.cast::<ACE_HEADER>();
            ensure!(
                header.AceType == 0
                    && header.AceFlags == 0
                    && usize::from(header.AceSize) >= std::mem::size_of::<ACCESS_ALLOWED_ACE>(),
                "{NO_BACKUP}"
            );
            let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            ensure!(
                ace.Mask == FILE_ALL_ACCESS
                    && EqualSid((&raw const ace.SidStart).cast_mut().cast(), self.user.sid()) != 0,
                "{NO_BACKUP}"
            );
        }
        Ok(())
    }
}

pub(super) fn remove_on_close(file: &File) -> Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this file was opened with DELETE access and is removed by handle,
    // so a different path occupant cannot be deleted.
    ensure!(
        unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } != 0,
        "{NO_BACKUP}"
    );
    Ok(())
}
