//! Standalone experiment for same-handle writes and interrupted settings inspection.
//! This module has no production entry point and only uses synthetic fixtures.
use super::{SettingsText, fsx, read_limited};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileKey {
    volume: u64,
    index: u64,
}

fn identity(file: &File) -> Result<FileKey> {
    let id = fsx::file_id(file)?;
    ensure!(
        id.links == 1,
        "SETTINGS_RECOVERY_UNSAFE file link count changed"
    );
    Ok(FileKey {
        volume: id.volume,
        index: id.index,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Evidence {
    size: usize,
    sha256: String,
}

fn evidence(bytes: &[u8]) -> Evidence {
    Evidence {
        size: bytes.len(),
        sha256: hex::encode(Sha256::digest(bytes)),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    file: FileKey,
    original: Evidence,
    expected: Evidence,
}

#[derive(Debug, PartialEq, Eq)]
enum Observation {
    Committed,
    NotCommitted,
    PartialNeedsReview,
    NeedsAttention,
}

fn new_sync(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn checked_bytes(file: &mut File) -> Result<Vec<u8>> {
    file.rewind()?;
    read_limited(file)
}

fn prepare(backup: &Path, writer: &mut File, expected: &[u8]) -> Result<()> {
    let original = checked_bytes(writer)?;
    SettingsText::parse(&original)?;
    SettingsText::parse(expected)?;
    let record = Record {
        file: identity(writer)?,
        original: evidence(&original),
        expected: evidence(expected),
    };
    new_sync(&backup.join("original"), &original)?;
    new_sync(&backup.join("expected"), expected)?;
    new_sync(&backup.join("prepared.json"), &serde_json::to_vec(&record)?)?;
    let (written, _, _) = verify_copies(backup)?;
    ensure!(
        written.file == identity(writer)?,
        "SETTINGS_RECOVERY_UNSAFE file identity changed"
    );
    Ok(())
}

fn verify_copies(backup: &Path) -> Result<(Record, Vec<u8>, Vec<u8>)> {
    let raw = checked_bytes(&mut fsx::plain(&backup.join("prepared.json"), true)?)?;
    let record: Record = serde_json::from_slice(&raw)?;
    let original = checked_bytes(&mut fsx::plain(&backup.join("original"), true)?)?;
    let expected = checked_bytes(&mut fsx::plain(&backup.join("expected"), true)?)?;
    ensure!(
        record.original == evidence(&original) && record.expected == evidence(&expected),
        "SETTINGS_RECOVERY_UNSAFE backup evidence changed"
    );
    SettingsText::parse(&original)?;
    SettingsText::parse(&expected)?;
    Ok((record, original, expected))
}

fn exclusive_fixture_write(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let writer = options.open(path)?;
    let metadata = writer.metadata()?;
    ensure!(
        metadata.is_file() && !fsx::link(&metadata),
        "SETTINGS_RECOVERY_UNSAFE file was replaced"
    );
    identity(&writer)?;
    Ok(writer)
}

fn write_same_handle(backup: &Path, writer: &mut File, length: Option<usize>) -> Result<()> {
    let (record, _, expected) = verify_copies(backup)?;
    ensure!(
        record.file == identity(writer)? && record.original == evidence(&checked_bytes(writer)?),
        "SETTINGS_RECOVERY_UNSAFE settings changed before write"
    );
    new_sync(&backup.join("truncate-intent"), b"v1")?;
    writer.rewind()?;
    writer.set_len(0)?;
    writer.write_all(&expected[..length.unwrap_or(expected.len())])?;
    writer.sync_all()?;
    if length.is_none() {
        ensure!(
            expected == checked_bytes(writer)?,
            "SETTINGS_RECOVERY_UNSAFE failed to read back expected bytes"
        );
        SettingsText::parse(&expected)?;
        new_sync(&backup.join("verified"), b"v1")?;
    }
    Ok(())
}

fn observe(backup: &Path, source: &Path) -> Result<Observation> {
    let (record, original, expected) = verify_copies(backup)?;
    let mut file = fsx::plain(source, true)?;
    if record.file != identity(&file)? {
        return Ok(Observation::NeedsAttention);
    }
    let current = checked_bytes(&mut file)?;
    let intent = fs::read(backup.join("truncate-intent"))
        .ok()
        .is_some_and(|bytes| bytes == b"v1");
    if current == expected && intent {
        return Ok(Observation::Committed);
    }
    if current == original {
        return Ok(Observation::NotCommitted);
    }
    if intent && expected.starts_with(&current) && current.len() < expected.len() {
        // A matched prefix, even with identity and intent, cannot exclude a third-party write.
        return Ok(Observation::PartialNeedsReview);
    }
    Ok(Observation::NeedsAttention)
}

const ORIGINAL: &[u8] = b"delay=1\r\nother=3\r\n#end\r\n";
const EXPECTED: &[u8] = b"delay=2\r\nother=3\r\n#end\r\n";

struct Fixture {
    _root: TempDir,
    source: PathBuf,
    backup: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/settings-tests");
        fs::create_dir_all(&base)?;
        let root = tempfile::tempdir_in(base)?;
        let source = root.path().join("demo_settings.txt");
        let backup = root.path().join("data");
        fs::create_dir(&backup)?;
        new_sync(&source, ORIGINAL)?;
        Ok(Self {
            _root: root,
            source,
            backup,
        })
    }
}

#[test]
fn same_handle_reader_sees_verified_write_without_identity_replacement() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut reader = fsx::plain(&fixture.source, true)?;
    let before = identity(&reader)?;
    let mut writer = exclusive_fixture_write(&fixture.source)?;
    prepare(&fixture.backup, &mut writer, EXPECTED)?;
    write_same_handle(&fixture.backup, &mut writer, None)?;
    assert_eq!(identity(&reader)?, before);
    let mut readback = Vec::new();
    reader.read_to_end(&mut readback)?;
    assert_eq!(readback, EXPECTED);
    drop(writer);
    assert_eq!(
        observe(&fixture.backup, &fixture.source)?,
        Observation::Committed
    );
    assert_eq!(
        observe(&fixture.backup, &fixture.source)?,
        Observation::Committed
    );
    Ok(())
}

#[test]
fn incomplete_or_external_prefix_is_preserved_on_reopen() -> Result<()> {
    for length in [0, 8] {
        let fixture = Fixture::new()?;
        let mut writer = exclusive_fixture_write(&fixture.source)?;
        prepare(&fixture.backup, &mut writer, EXPECTED)?;
        write_same_handle(&fixture.backup, &mut writer, Some(length))?;
        drop(writer);
        assert_eq!(
            observe(&fixture.backup, &fixture.source)?,
            Observation::PartialNeedsReview
        );
        assert_eq!(fs::read(&fixture.source)?, &EXPECTED[..length]);
        fs::write(&fixture.source, b"external=1\r\n#end\r\n")?;
        assert_eq!(
            observe(&fixture.backup, &fixture.source)?,
            Observation::NeedsAttention
        );
        fs::write(&fixture.source, &EXPECTED[..length])?;
        assert_eq!(
            observe(&fixture.backup, &fixture.source)?,
            Observation::PartialNeedsReview
        );
        assert_eq!(fs::read(&fixture.source)?, &EXPECTED[..length]);
        assert_eq!(fs::read(fixture.backup.join("original"))?, ORIGINAL);
    }
    Ok(())
}

#[test]
fn backup_or_prewrite_failure_leaves_original_untouched() -> Result<()> {
    let fixture = Fixture::new()?;
    new_sync(&fixture.backup.join("expected"), b"preexisting")?;
    let mut writer = exclusive_fixture_write(&fixture.source)?;
    assert!(prepare(&fixture.backup, &mut writer, EXPECTED).is_err());
    drop(writer);
    assert_eq!(fs::read(&fixture.source)?, ORIGINAL);
    assert!(!fixture.backup.join("truncate-intent").exists());

    let fixture = Fixture::new()?;
    let mut writer = exclusive_fixture_write(&fixture.source)?;
    prepare(&fixture.backup, &mut writer, EXPECTED)?;
    drop(writer);
    assert_eq!(
        observe(&fixture.backup, &fixture.source)?,
        Observation::NotCommitted
    );
    fs::write(&fixture.source, b"delay=9\r\n#end\r\n")?;
    let mut writer = exclusive_fixture_write(&fixture.source)?;
    assert!(write_same_handle(&fixture.backup, &mut writer, None).is_err());
    assert!(!fixture.backup.join("truncate-intent").exists());
    fs::write(fixture.backup.join("expected"), b"tampered")?;
    let error = observe(&fixture.backup, &fixture.source)
        .err()
        .context("tampered backup accepted")?;
    assert!(format!("{error:#}").contains("backup evidence changed"));
    Ok(())
}
