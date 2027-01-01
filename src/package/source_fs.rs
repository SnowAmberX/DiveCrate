use super::inventory::{Inventory, clean_path, file_size, reject_special};
use anyhow::{Context, Result, ensure};
use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

pub(super) struct Source {
    pub path: PathBuf,
    pub file: File,
    #[cfg(windows)]
    _ancestors: Vec<File>,
}

pub(super) fn open_source(path: &Path) -> Result<Source> {
    let absolute = std::path::absolute(path)?;
    ensure!(
        !absolute
            .components()
            .any(|part| part == Component::ParentDir),
        "UNSAFE_PATH: 来源路径包含上级跳转"
    );
    platform::open_source(absolute)
}

pub(super) type Identity = (u64, u64);

pub(super) fn identity(file: &File) -> Result<Identity> {
    platform::identity(file)
}

pub(super) fn walk(
    source: &Source,
    staging: &Path,
    scratch: Identity,
    inventory: &mut Inventory,
) -> Result<()> {
    walk_directory(&source.path, &source.file, "", staging, scratch, inventory)
}

fn walk_directory(
    path: &Path,
    opened: &File,
    logical_directory: &str,
    staging: &Path,
    scratch: Identity,
    inventory: &mut Inventory,
) -> Result<()> {
    ensure!(
        identity(opened)? != scratch,
        "UNSAFE_PATH: 来源目录包含读包暂存目录"
    );
    let entries =
        fs::read_dir(platform::enumeration_path(opened, path)).context("无法枚举来源目录")?;
    for entry in entries {
        let entry = entry.context("无法读取来源条目")?;
        let name = entry.file_name();
        let name_str = name
            .to_str()
            .context("UNSAFE_PATH: 来源文件名无法转换为 Unicode")?;
        ensure!(
            !name_str.contains('\\'),
            "UNSAFE_PATH: 来源文件名包含反斜杠 {name_str:?}"
        );
        let logical = if logical_directory.is_empty() {
            clean_path(name_str, false)?
        } else {
            clean_path(&format!("{logical_directory}/{name_str}"), false)?
        };
        let entry_type = entry.file_type()?;
        if !entry_type.is_file() && !entry_type.is_dir() {
            reject_special(&logical)?;
        }
        let entry_path = path.join(name);
        let file = platform::open_child(opened, &entry_path)
            .with_context(|| format!("无法安全打开来源条目 {logical:?}"))?;
        let is_dir = file.metadata()?.is_dir();
        ensure!(
            is_dir == entry_type.is_dir(),
            "SOURCE_CHANGED: 来源条目类型变化 {logical:?}"
        );
        inventory.register(&logical, is_dir)?;
        if is_dir {
            walk_directory(&entry_path, &file, &logical, staging, scratch, inventory)?;
        } else {
            let size = file_size(&file, &logical)?;
            if inventory.materialize(&logical)? {
                inventory.ingest(staging, &logical, true, Some(size), file)?;
            } else {
                inventory.read_optional_settings(&logical, size, file);
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_TYPE_DISK,
        GetFileInformationByHandle, GetFileType,
    };

    fn handle_info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // This query only reads a handle owned by File and initializes caller-allocated info.
        let status = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        if status == 0 {
            return Err(std::io::Error::last_os_error()).context("无法核对来源文件身份");
        }
        Ok(info)
    }

    pub(super) fn identity(file: &File) -> Result<Identity> {
        let info = handle_info(file)?;
        Ok((
            u64::from(info.dwVolumeSerialNumber),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        ))
    }

    fn checked_open(path: &Path) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let info = handle_info(&file)?;
        // The opened handle identifies the path itself because OPEN_REPARSE_POINT was set.
        let disk = unsafe { GetFileType(file.as_raw_handle()) } == FILE_TYPE_DISK;
        ensure!(
            disk && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "UNSAFE_PATH: 来源为重解析点或特殊设备"
        );
        ensure!(
            info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 || info.nNumberOfLinks == 1,
            "UNSAFE_PATH: 来源文件为硬链接或链接数未知"
        );
        Ok(file)
    }

    pub(super) fn open_source(path: PathBuf) -> Result<Source> {
        let mut ancestors = Vec::new();
        let mut ordered: Vec<_> = path.ancestors().skip(1).filter(|p| p.has_root()).collect();
        ordered.reverse();
        // Holding the parent handles with no delete sharing protects each following open.
        for ancestor in ordered {
            let folder = checked_open(ancestor).context("无法安全打开来源的上级目录")?;
            ensure!(
                folder.metadata()?.is_dir(),
                "UNSAFE_PATH: 来源的上级不是目录"
            );
            ancestors.push(folder);
        }
        let file = checked_open(&path).context("无法安全打开来源")?;
        Ok(Source {
            path,
            file,
            _ancestors: ancestors,
        })
    }

    pub(super) fn open_child(_parent: &File, path: &Path) -> Result<File> {
        checked_open(path)
    }

    pub(super) fn enumeration_path(_opened: &File, path: &Path) -> PathBuf {
        path.to_path_buf()
    }
}
