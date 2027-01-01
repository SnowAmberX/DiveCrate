use super::{Result, Running};
use anyhow::Context;

pub(crate) fn require_closed() -> Result<()> {
    match running() {
        Ok(false) => Ok(()),
        Ok(true) => {
            Err(anyhow::Error::new(Running)
                .context("TARGET_RUNNING 请完全退出《绝地潜兵 2》后重试"))
        }
        Err(_) => Err(anyhow::Error::new(Running)
            .context("TARGET_STATE_UNKNOWN 无法确认游戏已退出，已暂停写入")),
    }
}

#[cfg(windows)]
fn running() -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_NO_MORE_FILES, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
        },
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    struct Snapshot(HANDLE);
    impl Drop for Snapshot {
        fn drop(&mut self) {
            // SAFETY: the snapshot handle is owned by this value.
            unsafe { CloseHandle(self.0) };
        }
    }
    // SAFETY: process enumeration requests a snapshot, not a live process handle.
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error()).context("无法核对进程列表");
    }
    let snapshot = Snapshot(handle);
    let mut process = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the process struct and snapshot are valid until enumeration finishes.
    if unsafe { Process32FirstW(snapshot.0, &mut process) } == 0 {
        return Err(std::io::Error::last_os_error()).context("无法枚举进程名称");
    }
    loop {
        let end = process
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(process.szExeFile.len());
        if String::from_utf16_lossy(&process.szExeFile[..end])
            .eq_ignore_ascii_case("helldivers2.exe")
        {
            return Ok(true);
        }
        // SAFETY: both the snapshot and output struct remain valid.
        if unsafe { Process32NextW(snapshot.0, &mut process) } == 0 {
            // SAFETY: GetLastError does not dereference pointers.
            return if unsafe { GetLastError() } == ERROR_NO_MORE_FILES {
                Ok(false)
            } else {
                Err(std::io::Error::last_os_error()).context("进程名称枚举未完成")
            };
        }
    }
}
