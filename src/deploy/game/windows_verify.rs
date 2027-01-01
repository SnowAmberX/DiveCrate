use super::*;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Component, Prefix};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetFinalPathNameByHandleW,
};

/// Active installations already have a canonical local root and a trusted layout.
/// Share ancestor verification within one guard invocation, never across a move.
pub(super) fn verified(
    game: &Game,
    store: &Store,
    record: &Record,
    layout: &Layout,
) -> Result<bool> {
    if !std::iter::once(game.root())
        .chain(std::iter::once(store.root.as_path()))
        .chain(
            game.installation
                .files
                .iter()
                .map(|file| file.path.as_path()),
        )
        .all(|path| disk(path).is_some())
    {
        return Ok(false);
    }
    match verify(game, store, record, layout) {
        Ok(()) => Ok(true),
        // Filesystems that do not expose normalized handle names keep the existing verifier.
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| matches!(error.raw_os_error(), Some(1 | 50))) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn verify(game: &Game, store: &Store, record: &Record, layout: &Layout) -> Result<()> {
    store.check()?;
    let mut paths = Directories::default();
    let root = game.root();
    let data = game.data();
    let work = game.work();
    let stage = game.stage();
    let undo = game.undo();
    ensure!(
        paths.directory(root)? == record.game_root
            && paths.directory(&data)? == record.data
            && paths.directory(&store.root)? == record.library_root
            && paths.name(root)? == root
            && paths.name(&store.root)? == store.root
            && !fsx::overlap(root, &store.root),
        "TARGET_CHANGED 游戏或资料库的目录身份发生变化"
    );
    let mut verified_files = Vec::with_capacity(game.installation.files.len());
    for expected in &game.installation.files {
        let (file, identity) = paths
            .file(&expected.path, true)
            .context("GAME_CHANGED 已确认的安装文件不可用")?;
        ensure!(
            identity == expected.identity && normalized(&file)? == expected.path,
            "GAME_CHANGED 游戏文件在确认后发生变化"
        );
        verified_files.push((file, expected));
    }
    ensure!(
        paths.directory(&work)? == layout.anchor
            && paths.directory(&stage)? == layout.stage
            && paths.directory(&undo)? == layout.undo
            && layout.stage.volume == record.data.volume
            && layout.undo.volume == record.data.volume,
        "TARGET_CHANGED 部署暂存目录或锁身份有变化"
    );
    let (owner, marker_key) = paths.file(&work.join("owner"), true)?;
    let (_lock_name, lock_key) = paths.file(&work.join("target.lock"), false)?;
    ensure!(
        layout.marker == marker_key && layout.lock == lock_key,
        "TARGET_CHANGED 部署标记或锁身份有变化"
    );
    let mut text = String::new();
    (&owner).take(256).read_to_string(&mut text)?;
    ensure!(
        text == game.marker_text(store),
        "FOREIGN_TARGET 此安装已绑定其他 DiveCrate 资料库"
    );
    for (file, expected) in verified_files {
        let metadata = file.metadata()?;
        ensure!(
            metadata.len() == expected.bytes
                && metadata.modified()? == expected.changed
                && !fsx::link(&metadata)
                && fsx::file_id(&file)?.links == 1,
            "GAME_CHANGED 游戏文件在确认后发生变化"
        );
    }
    paths.finish()
}

#[derive(Default)]
struct Directories {
    opened: BTreeMap<PathBuf, (File, Key)>,
}

impl Directories {
    fn directory(&mut self, path: &Path) -> Result<Key> {
        if let Some((_, key)) = self.opened.get(path) {
            return Ok(*key);
        }
        let drive = disk(path).context("TARGET_CHANGED 游戏路径不是本机盘符绝对路径")?;
        let mut missing = Vec::new();
        for part in path.ancestors().filter(|part| part.has_root()) {
            if self.opened.contains_key(part) {
                break;
            }
            missing.push(part);
        }
        for part in missing.into_iter().rev() {
            if part.parent().is_none_or(|parent| !parent.has_root()) {
                let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
                // SAFETY: only a local DOS drive root with a trailing NUL is passed.
                ensure!(
                    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3),
                    "TARGET_CHANGED 游戏或资料库的磁盘不可用"
                );
            }
            self.opened.insert(part.to_owned(), open_directory(part)?);
        }
        self.opened
            .get(path)
            .map(|(_, key)| *key)
            .context("TARGET_CHANGED 无法核对部署目录")
    }

    fn name(&self, path: &Path) -> Result<PathBuf> {
        normalized(
            &self
                .opened
                .get(path)
                .context("TARGET_CHANGED 未核对部署目录")?
                .0,
        )
    }

    fn file(&mut self, path: &Path, unique: bool) -> Result<(File, Key)> {
        let parent = path
            .parent()
            .context("TARGET_CHANGED 无法核对安装文件路径")?;
        self.directory(parent)?;
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let metadata = file.metadata()?;
        let id = fsx::file_id(&file)?;
        ensure!(
            metadata.is_file() && !fsx::link(&metadata) && (!unique || id.links == 1),
            "TARGET_CHANGED 部署目录中的文件有额外链接或已被替换"
        );
        Ok((file, id.into()))
    }

    fn finish(self) -> Result<()> {
        for (path, (handle, key)) in &self.opened {
            check_directory(handle)?;
            // Metadata-only access may not prevent another process from
            // renaming a directory. Recheck the name against the handle's ID.
            let (_, current) = open_directory(path)?;
            ensure!(current == *key, "TARGET_CHANGED 部署路径在核对期间发生变化");
        }
        Ok(())
    }
}

fn open_directory(path: &Path) -> Result<(File, Key)> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    check_directory(&file)?;
    let key = fsx::file_id(&file)?.into();
    Ok((file, key))
}

fn check_directory(file: &File) -> Result<()> {
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_dir() && !fsx::link(&metadata),
        "TARGET_CHANGED 部署路径经过符号链接或目录联接"
    );
    Ok(())
}

fn disk(path: &Path) -> Option<u8> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::VerbatimDisk(drive) = prefix.kind() else {
        return None;
    };
    let valid = matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| matches!(part, Component::Normal(name) if name.to_str().is_some_and(|name| {
            !name.ends_with([' ', '.'])
                && !name.chars().any(|ch| ch.is_control() || matches!(ch, ':' | '<' | '>' | '"' | '|'))
        })));
    valid.then_some(drive)
}

fn normalized(file: &File) -> Result<PathBuf> {
    let mut path = [0_u16; 512];
    let read = |buffer: &mut [u16]| {
        // SAFETY: the file handle is live and the output buffer covers the supplied capacity.
        let size = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        };
        if size == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(size as usize)
        }
    };
    let size = read(&mut path)?;
    if size < path.len() {
        return Ok(PathBuf::from(OsString::from_wide(&path[..size])));
    }
    ensure!(size <= 32_768, "TARGET_CHANGED 部署路径超出可核对长度");
    let mut long = vec![0_u16; size + 1];
    let size = read(&mut long)?;
    ensure!(size < long.len(), "TARGET_CHANGED 部署路径在核对期间变化");
    Ok(PathBuf::from(OsString::from_wide(&long[..size])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::game::tests::Fixture;
    use crate::deploy::tests::contains_error;
    use std::{os::windows::process::CommandExt, process::Command};

    #[test]
    fn live_check_rejects_a_junction_changed_owned_directory_and_base_file() -> Result<()> {
        let mut fixture = Fixture::new()?;
        let plan = fixture.preview(Operation::Apply)?;
        fixture.apply(plan)?;
        let game = Game::open(&fixture.store)?;
        let record = game.load(&fixture.store)?;
        let layout = record.layout.as_ref().unwrap();
        assert!(verified(&game, &fixture.store, &record, layout)?);

        let common = fixture.game.parent().unwrap();
        let moved = common.with_file_name("moved-common");
        fs::rename(common, &moved)?;
        let powershell =
            PathBuf::from(std::env::var_os("SystemRoot").context("Test requires Windows")?)
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let result = Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:DIVECRATE_FIXTURE_LINK -Target $env:DIVECRATE_FIXTURE_TARGET | Out-Null"])
            .env("DIVECRATE_FIXTURE_LINK", common)
            .env("DIVECRATE_FIXTURE_TARGET", &moved)
            .creation_flags(0x0800_0000)
            .output()?;
        ensure!(
            result.status.success(),
            "synthetic junction could not be created: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(fsx::link(&fs::symlink_metadata(common)?));
        contains_error(verified(&game, &fixture.store, &record, layout), "目录联接");
        fs::remove_dir(common)?;
        fs::rename(moved, common)?;

        let stage = game.stage();
        let saved = stage.with_file_name("stage-for-test");
        fs::rename(&stage, &saved)?;
        fs::create_dir(&stage)?;
        contains_error(verified(&game, &fixture.store, &record, layout), "暂存目录");
        fs::remove_dir(&stage)?;
        fs::rename(saved, stage)?;
        assert!(verified(&game, &fixture.store, &record, layout)?);
        fs::write(
            game.data().join("bundles.nxa"),
            b"longer synthetic bundle index",
        )?;
        contains_error(
            verified(&game, &fixture.store, &record, layout),
            "游戏文件在确认后发生变化",
        );
        Ok(())
    }
}
