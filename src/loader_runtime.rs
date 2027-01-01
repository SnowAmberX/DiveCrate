use crate::model::MdlRelease;
use serde_json::{Value, json};

pub(crate) fn report(release: &MdlRelease) -> Value {
    #[cfg(windows)]
    let (state, locations) = {
        use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramData};
        let program = crate::settings::known_directory(&FOLDERID_ProgramData)
            .as_deref()
            .map_or(Probe::UNVERIFIED, |root| {
                probe(root, release.runtime_size, release.runtime_sha256)
            });
        let user = crate::settings::known_directory(&FOLDERID_LocalAppData)
            .as_deref()
            .map_or(Probe::UNVERIFIED, |root| {
                probe(root, release.runtime_size, release.runtime_sha256)
            });
        (
            overall_state(&program.runtime, &user.runtime),
            json!([
                program.location("programData"),
                user.location("localAppData"),
            ]),
        )
    };
    json!({
        "state": state,
        "loaderVersion": release.version,
        "dataHubVersion": release.hub_version,
        "requiredVersion": release.runtime_version,
        "installedVersion": (state == "matched").then_some(release.runtime_version),
        "locations": locations,
    })
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum RuntimeState {
    Matched,
    Missing,
    Mismatch,
    Unverified,
}

#[cfg(windows)]
impl RuntimeState {
    fn label(&self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::Missing => "missing",
            Self::Mismatch => "mismatch",
            Self::Unverified => "unverified",
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum LocalFile {
    Present,
    Missing,
    Unverified,
}

#[cfg(windows)]
impl LocalFile {
    fn label(&self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Missing => "missing",
            Self::Unverified => "unverified",
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
struct Probe {
    runtime: RuntimeState,
    legacy_bridge: LocalFile,
}

#[cfg(any(windows, test))]
impl Probe {
    const UNVERIFIED: Self = Self {
        runtime: RuntimeState::Unverified,
        legacy_bridge: LocalFile::Unverified,
    };

    #[cfg(windows)]
    fn location(&self, root: &str) -> Value {
        json!({
            "root": root,
            "state": self.runtime.label(),
            "legacyBridge": self.legacy_bridge.label(),
        })
    }
}

#[cfg(any(windows, test))]
fn overall_state(program: &RuntimeState, user: &RuntimeState) -> &'static str {
    use RuntimeState::*;

    match (program, user) {
        (Matched, Matched | Missing) | (Missing, Matched) => "matched",
        (Matched, _) | (_, Matched) => "mixed",
        (Missing, Missing) => "missing",
        (Unverified, _) | (_, Unverified) => "unverified",
        _ => "mismatch",
    }
}

#[cfg(any(windows, test))]
fn local_file(path: &std::path::Path) -> LocalFile {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !crate::fsx::link(&meta) => LocalFile::Present,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => LocalFile::Missing,
        _ => LocalFile::Unverified,
    }
}

#[cfg(any(windows, test))]
fn probe(root: &std::path::Path, length: u64, expected: &str) -> Probe {
    use crate::fsx;
    use std::{fs, io::ErrorKind};

    let Some(root) = fsx::local_existing(root, true) else {
        return Probe::UNVERIFIED;
    };
    #[cfg(windows)]
    let Ok(_root_pins) = pin_directories(&root) else {
        return Probe::UNVERIFIED;
    };
    let component = root.join("MDL3");
    if fs::symlink_metadata(&component).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Probe {
            runtime: RuntimeState::Missing,
            legacy_bridge: LocalFile::Missing,
        };
    }
    let Some(directory) = fsx::local_existing(&component, true) else {
        return Probe::UNVERIFIED;
    };
    #[cfg(windows)]
    let Ok(_component_pins) = pin_directories(&directory) else {
        return Probe::UNVERIFIED;
    };
    let dll = directory.join("mdl_core.dll");
    let runtime = match local_file(&dll) {
        LocalFile::Present => check_dll(&dll, length, expected).unwrap_or(RuntimeState::Unverified),
        LocalFile::Missing => RuntimeState::Missing,
        LocalFile::Unverified => RuntimeState::Unverified,
    };
    Probe {
        runtime,
        legacy_bridge: local_file(&directory.join("mdl_native_bridge.dll")),
    }
}

#[cfg(any(windows, test))]
fn check_dll(dll: &std::path::Path, length: u64, expected: &str) -> anyhow::Result<RuntimeState> {
    use crate::fsx;
    use anyhow::{Context, ensure};

    ensure!(length <= 16 * 1024 * 1024, "运行组件超出核对范围");
    let dll = fsx::local_existing(dll, false).context("运行组件路径不可安全访问")?;
    let file = fsx::plain(&dll, true)?;
    let meta = file.metadata()?;
    let identity = fsx::file_id(&file)?;
    let matched = meta.len() == length
        && fsx::hash_to(file.try_clone()?, std::io::sink(), length)? == expected;
    let then = file.metadata()?;
    ensure!(
        fsx::local_existing(&dll, false).as_ref() == Some(&dll)
            && fsx::file_id(&fsx::plain(&dll, true)?)? == identity
            && fsx::file_id(&file)? == identity
            && then.len() == meta.len()
            && then.modified()? == meta.modified()?,
        "运行组件在核对期间发生变化"
    );
    Ok(if matched {
        RuntimeState::Matched
    } else {
        RuntimeState::Mismatch
    })
}

#[cfg(windows)]
fn pin_directories(path: &std::path::Path) -> anyhow::Result<Vec<std::fs::File>> {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let parents = path
        .ancestors()
        .filter(|part| part.has_root())
        .collect::<Vec<_>>();
    let mut handles = Vec::new();
    for parent in parents.into_iter().rev() {
        let directory = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)?;
        let meta = directory.metadata()?;
        anyhow::ensure!(
            meta.is_dir() && !crate::fsx::link(&meta),
            "MDL3 运行组件目录不可安全访问"
        );
        handles.push(directory);
    }
    Ok(handles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{fs, path::PathBuf};

    #[test]
    fn matching_runtime_requires_consistent_evidence_from_both_locations() {
        use RuntimeState::*;
        assert_eq!(overall_state(&Matched, &Missing), "matched");
        assert_eq!(overall_state(&Missing, &Matched), "matched");
        assert_eq!(overall_state(&Matched, &Matched), "matched");
        assert_eq!(overall_state(&Matched, &Mismatch), "mixed");
        assert_eq!(overall_state(&Unverified, &Matched), "mixed");
        assert_eq!(overall_state(&Missing, &Missing), "missing");
        assert_eq!(overall_state(&Mismatch, &Missing), "mismatch");
        assert_eq!(overall_state(&Unverified, &Missing), "unverified");
    }

    #[test]
    fn distinguishes_runtime_mismatch_and_unverified_files_from_absence() -> anyhow::Result<()> {
        let parent = std::env::var_os("DIVECRATE_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
        fs::create_dir_all(&parent)?;
        let fixture = tempfile::tempdir_in(parent)?;
        let bytes = b"synthetic runtime bytes";
        let sha = hex::encode(Sha256::digest(bytes));
        let checked = || probe(fixture.path(), bytes.len() as u64, &sha);
        assert_eq!(checked().runtime, RuntimeState::Missing);
        let md = fixture.path().join("MDL3");
        fs::create_dir(&md)?;
        let dll = md.join("mdl_core.dll");
        fs::write(md.join("mdl_native_bridge.dll.old"), b"backup")?;
        assert_eq!(checked().legacy_bridge, LocalFile::Missing);
        fs::write(md.join("mdl_native_bridge.dll"), b"legacy")?;
        assert_eq!(
            checked(),
            Probe {
                runtime: RuntimeState::Missing,
                legacy_bridge: LocalFile::Present,
            }
        );
        fs::write(&dll, bytes)?;
        assert_eq!(
            checked(),
            Probe {
                runtime: RuntimeState::Matched,
                legacy_bridge: LocalFile::Present,
            }
        );
        fs::write(&dll, b"different length")?;
        assert_eq!(checked().runtime, RuntimeState::Mismatch);
        fs::write(&dll, vec![b'x'; bytes.len()])?;
        assert_eq!(checked().runtime, RuntimeState::Mismatch);
        fs::remove_file(&dll)?;
        fs::create_dir(&dll)?;
        assert_eq!(checked().runtime, RuntimeState::Unverified);
        Ok(())
    }
}
