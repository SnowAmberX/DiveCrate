use std::fs;
use std::path::{Component, Path, PathBuf};

// Check each ancestor before looking up its children. A path from source metadata
// or process configuration never grants access to a remote or redirected path.
pub fn local_existing(path: &Path, directory: bool) -> Option<PathBuf> {
    if !path.is_absolute()
        || path.to_str()?.starts_with("//")
        || (directory && path.parent().is_none())
        || path.components().any(|component| match component {
            Component::ParentDir => true,
            Component::Normal(name) => name.to_str().is_none_or(|name| {
                name.chars().any(|ch| {
                    ch.is_control() || matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*')
                }) || name.ends_with([' ', '.'])
            }),
            _ => false,
        })
    {
        return None;
    }
    if !local_mounts(path) {
        return None;
    }
    let chain: Vec<_> = path.ancestors().filter(|item| item.has_root()).collect();
    for part in chain.into_iter().rev() {
        let metadata = fs::symlink_metadata(part).ok()?;
        let valid_kind = if part == path && !directory {
            metadata.is_file()
        } else {
            metadata.is_dir()
        };
        if super::link(&metadata) || !valid_kind {
            return None;
        }
    }
    super::strict(path).ok()
}

#[cfg(windows)]
fn local_mounts(path: &Path) -> bool {
    use std::path::Prefix;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(disk) | Prefix::VerbatimDisk(disk)) = prefix.kind() else {
        return false;
    };
    let root = [u16::from(disk), b':' as u16, b'\\' as u16, 0];
    // The Win32 call only receives the checked drive root, without a source path.
    let drive_type = unsafe { GetDriveTypeW(root.as_ptr()) };
    // DRIVE_REMOVABLE and DRIVE_FIXED are local. Drive mappings and unknown drives are rejected.
    matches!(drive_type, 2 | 3)
}
