//! All writable locations are explicitly assigned. Never follow a user-provided shortcut.
mod local;
use anyhow::{Context, Result, ensure};
pub use local::local_existing;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

/// Only the embedded controller lives under Data/Runtime. CLI callers retain their own root.
pub fn desktop_root() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = directory(exe.parent().context("BAD_PATH 程序目录不可用")?)?;
    let embedded = exe
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("DiveCrate.Core-"))
        .and_then(|s| s.strip_suffix(".exe"))
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()));
    let named = |path: &Path, name: &str| {
        path.file_name()
            .is_some_and(|part| part.eq_ignore_ascii_case(name))
    };
    if embedded && named(&dir, "Runtime") && dir.parent().is_some_and(|p| named(p, "Data")) {
        return Ok(dir
            .ancestors()
            .nth(2)
            .context("BAD_PATH 缺少便携目录")?
            .to_owned());
    }
    Ok(dir)
}

pub(crate) struct ExclusiveFileLock(File);

impl ExclusiveFileLock {
    pub(crate) fn try_acquire(file: File) -> std::result::Result<Self, fs::TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }
}

impl Drop for ExclusiveFileLock {
    fn drop(&mut self) {
        // Release the lock at the end of this guard even if close is delayed.
        let _ = self.0.unlock();
    }
}

#[cfg(windows)]
pub fn link(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub fn strict(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && path.to_str().is_some()
            && path
                .components()
                .all(|c| !matches!(c, Component::ParentDir)),
        "BAD_PATH 请选择完整的本地路径"
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        ensure!(
            matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
            "BAD_PATH 仅支持本地磁盘"
        );
        for c in path.components() {
            if let Component::Normal(n) = c {
                let s = n.to_str().unwrap_or_default();
                ensure!(
                    !s.contains(':') && !s.ends_with([' ', '.']),
                    "BAD_PATH 不支持备用数据流、尾部空格或点"
                );
            }
        }
    }
    for p in path.ancestors() {
        if !p.as_os_str().is_empty() {
            let meta = fs::symlink_metadata(p).context("PATH_MISSING 目录或文件不可用")?;
            ensure!(!link(&meta), "LINK_REJECTED 不能经过符号链接或目录联接");
        }
    }
    let canon = fs::canonicalize(path)?;
    ensure!(canon.to_str().is_some(), "BAD_PATH 路径不能无损显示");
    Ok(canon)
}
pub fn directory(path: &Path) -> Result<PathBuf> {
    let p = strict(path)?;
    ensure!(p.is_dir(), "BAD_PATH 请选择文件夹");
    Ok(p)
}

/// Total capacity and bytes available to the current user on a directory's volume.
#[cfg(windows)]
pub fn volume_space(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let path = directory(path).ok()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    let mut total = 0;
    // SAFETY: wide is null-terminated and both output pointers are valid.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            &mut total,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some((total, available))
}

pub fn display(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}
#[cfg(windows)]
pub fn on_c(path: &Path) -> bool {
    display(path).to_ascii_lowercase().starts_with("c:")
}

pub fn overlap(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let a = display(a).to_lowercase();
        let b = display(b).to_lowercase();
        Path::new(&a).starts_with(&b) || Path::new(&b).starts_with(&a)
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Identity {
    pub volume: u64,
    pub index: u64,
    pub links: u64,
}
#[cfg(windows)]
pub fn file_id(file: &File) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: the File owns the handle until this function returns. The buffer is read only on success.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
    ensure!(ok != 0, "IDENTITY_UNKNOWN 无法核实文件身份");
    let info = unsafe { info.assume_init() };
    Ok(Identity {
        volume: u64::from(info.dwVolumeSerialNumber),
        index: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        links: u64::from(info.nNumberOfLinks),
    })
}
pub fn directory_id(path: &Path) -> Result<Identity> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    let f = o.open(path)?;
    let meta = f.metadata()?;
    ensure!(meta.is_dir() && !link(&meta), "TARGET_CHANGED 目录已被替换");
    file_id(&f)
}
pub fn is_dir_id(path: &Path, expected: Identity) -> Result<()> {
    let got = directory_id(&directory(path)?)?;
    ensure!(
        got.volume == expected.volume && got.index == expected.index,
        "TARGET_CHANGED 原来的目录已被替换，请重新选择"
    );
    Ok(())
}
pub fn plain(path: &Path, unique: bool) -> Result<File> {
    let m = fs::symlink_metadata(path)?;
    ensure!(m.is_file() && !link(&m), "LINK_REJECTED 只能读取普通文件");
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let f = o.open(path)?;
    let meta = f.metadata()?;
    ensure!(
        meta.is_file() && !link(&meta) && (!unique || file_id(&f)?.links == 1),
        "LINK_REJECTED 文件有其他链接或已被替换"
    );
    Ok(f)
}

pub fn hash_to(mut src: File, mut out: impl Write, expected_size: u64) -> Result<String> {
    ensure!(
        src.metadata()?.len() == expected_size,
        "CONTENT_CHANGED 文件长度变化"
    );
    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        ensure!(bytes <= expected_size, "CONTENT_CHANGED 文件长度变化");
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    ensure!(bytes == expected_size, "CONTENT_CHANGED 文件读取不完整");
    Ok(hex::encode(hash.finalize()))
}

pub fn hash_file(path: &Path, length: u64) -> Result<String> {
    hash_to(plain(path, false)?, std::io::sink(), length)
}
pub fn copy_verified(from: &Path, to: &Path, len: u64, sha: &str) -> Result<()> {
    copy_with_identity(from, to, len, sha).map(|_| ())
}
pub(crate) fn copy_with_identity(from: &Path, to: &Path, len: u64, sha: &str) -> Result<Identity> {
    let reader = plain(from, false)?;
    let mut writer = File::create_new(to).context("CREATE_FAILED 文件已存在或目录不可写")?;
    let hash = hash_to(reader, &mut writer, len)?;
    ensure!(hash == sha, "CORRUPT_OBJECT 内容摘要不一致，已停止");
    writer.sync_all()?;
    file_id(&writer)
}
pub(crate) fn sync_directory(path: &Path) -> Result<()> {
    // Windows publication uses MoveFileExW with MOVEFILE_WRITE_THROUGH.
    #[cfg(windows)]
    let _ = path;
    Ok(())
}
pub fn game_like(path: &Path) -> bool {
    game_like_with(path, |base, relative| base.join(relative).exists())
}

pub(crate) fn game_like_with(path: &Path, mut probe: impl FnMut(&Path, &Path) -> bool) -> bool {
    path.ancestors().any(|p| {
        p.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
            s.eq_ignore_ascii_case("helldivers 2") || s.eq_ignore_ascii_case("helldivers2")
        }) || probe(p, Path::new("bin/helldivers2.exe"))
            || probe(p, Path::new("helldivers2.exe"))
    })
}

pub fn publish_new(from: &Path, to: &Path) -> Result<()> {
    // Publication must fail if the target exists, including an empty directory.
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let a = from
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        let b = to.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        ensure!(
            !a[..a.len() - 1].contains(&0) && !b[..b.len() - 1].contains(&0),
            "BAD_PATH 非法路径"
        );
        // SAFETY: zero-terminated buffers stay allocated. No MOVEFILE_REPLACE_EXISTING flag.
        let rc = unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                a.as_ptr(),
                b.as_ptr(),
                windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
            )
        };
        if rc == 0 {
            return Err(publish_error(std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn publish_error(error: std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::AlreadyExists {
        return anyhow::Error::new(error).context("FOREIGN_TARGET 发布目标已存在");
    }
    let message = format!("PUBLISH_FAILED 无法发布文件或目录（{error}）");
    anyhow::Error::new(error).context(message)
}
