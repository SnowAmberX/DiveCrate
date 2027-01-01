use super::inventory::{Inventory, MAX_ENTRIES, MAX_TOTAL, clean_path, reject_special};
use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::ptr::{NonNull, null_mut};

const ARCHIVE_OK: c_int = 0;
const ARCHIVE_EOF: c_int = 1;
const AE_IFMT: u32 = 0o170000;
const AE_IFREG: u32 = 0o100000;
const AE_IFDIR: u32 = 0o040000;

type Archive = c_void;
type Entry = c_void;
type Callback = unsafe extern "C" fn(*mut Archive, *mut c_void) -> c_int;
type ReadCallback = unsafe extern "C" fn(*mut Archive, *mut c_void, *mut *const c_void) -> isize;
type SeekCallback = unsafe extern "C" fn(*mut Archive, *mut c_void, i64, c_int) -> i64;
type SkipCallback = unsafe extern "C" fn(*mut Archive, *mut c_void, i64) -> i64;

#[cfg(windows)]
type FileMode = u16;

struct Api {
    archive_read_new: unsafe extern "C" fn() -> *mut Archive,
    archive_read_support_format_zip: unsafe extern "C" fn(*mut Archive) -> c_int,
    archive_read_support_format_7zip: unsafe extern "C" fn(*mut Archive) -> c_int,
    archive_read_support_format_rar: unsafe extern "C" fn(*mut Archive) -> c_int,
    archive_read_support_format_rar5: unsafe extern "C" fn(*mut Archive) -> c_int,
    archive_read_set_seek_callback:
        unsafe extern "C" fn(*mut Archive, Option<SeekCallback>) -> c_int,
    archive_read_open2: unsafe extern "C" fn(
        *mut Archive,
        *mut c_void,
        Option<Callback>,
        Option<ReadCallback>,
        Option<SkipCallback>,
        Option<Callback>,
    ) -> c_int,
    archive_read_next_header: unsafe extern "C" fn(*mut Archive, *mut *mut Entry) -> c_int,
    archive_read_data: unsafe extern "C" fn(*mut Archive, *mut c_void, usize) -> isize,
    archive_read_free: unsafe extern "C" fn(*mut Archive) -> c_int,
    archive_entry_pathname_utf8: unsafe extern "C" fn(*mut Entry) -> *const c_char,
    #[cfg(windows)]
    archive_entry_pathname_w: unsafe extern "C" fn(*mut Entry) -> *const u16,
    archive_entry_filetype: unsafe extern "C" fn(*mut Entry) -> FileMode,
    archive_entry_hardlink: unsafe extern "C" fn(*mut Entry) -> *const c_char,
    archive_entry_symlink: unsafe extern "C" fn(*mut Entry) -> *const c_char,
    #[cfg(windows)]
    archive_entry_hardlink_w: unsafe extern "C" fn(*mut Entry) -> *const u16,
    #[cfg(windows)]
    archive_entry_symlink_w: unsafe extern "C" fn(*mut Entry) -> *const u16,
    archive_entry_is_encrypted: unsafe extern "C" fn(*mut Entry) -> c_int,
    archive_entry_size_is_set: unsafe extern "C" fn(*mut Entry) -> c_int,
    archive_entry_size: unsafe extern "C" fn(*mut Entry) -> i64,
    archive_error_string: unsafe extern "C" fn(*mut Archive) -> *const c_char,
    _library: Library,
}

impl Api {
    fn load() -> Result<Self> {
        let library = decoder_library()?;
        // Symbols use the public libarchive C ABI. The table retains the owning library.
        macro_rules! symbol {
            ($name:ident) => {
                *unsafe { library.get(concat!(stringify!($name), "\0").as_bytes()) }
                    .with_context(|| format!("归档解码器缺少接口 {}", stringify!($name)))?
            };
        }
        Ok(Self {
            archive_read_new: symbol!(archive_read_new),
            archive_read_support_format_zip: symbol!(archive_read_support_format_zip),
            archive_read_support_format_7zip: symbol!(archive_read_support_format_7zip),
            archive_read_support_format_rar: symbol!(archive_read_support_format_rar),
            archive_read_support_format_rar5: symbol!(archive_read_support_format_rar5),
            archive_read_set_seek_callback: symbol!(archive_read_set_seek_callback),
            archive_read_open2: symbol!(archive_read_open2),
            archive_read_next_header: symbol!(archive_read_next_header),
            archive_read_data: symbol!(archive_read_data),
            archive_read_free: symbol!(archive_read_free),
            archive_entry_pathname_utf8: symbol!(archive_entry_pathname_utf8),
            #[cfg(windows)]
            archive_entry_pathname_w: symbol!(archive_entry_pathname_w),
            archive_entry_filetype: symbol!(archive_entry_filetype),
            archive_entry_hardlink: symbol!(archive_entry_hardlink),
            archive_entry_symlink: symbol!(archive_entry_symlink),
            #[cfg(windows)]
            archive_entry_hardlink_w: symbol!(archive_entry_hardlink_w),
            #[cfg(windows)]
            archive_entry_symlink_w: symbol!(archive_entry_symlink_w),
            archive_entry_is_encrypted: symbol!(archive_entry_is_encrypted),
            archive_entry_size_is_set: symbol!(archive_entry_size_is_set),
            archive_entry_size: symbol!(archive_entry_size),
            archive_error_string: symbol!(archive_error_string),
            _library: library,
        })
    }
}

fn decoder_library() -> Result<Library> {
    system_library()
        .context("ARCHIVE_DECODER_UNAVAILABLE: 无法加载系统归档解码器，可以选择已解开的目录")
}

#[cfg(windows)]
fn system_library() -> Result<Library> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buffer = vec![0u16; 32768];
    // The OS writes at most the reported capacity into this local array.
    let size = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        size != 0 && size < buffer.len(),
        "无法确定 Windows 系统目录"
    );
    let path = PathBuf::from(OsString::from_wide(&buffer[..size])).join("archiveint.dll");
    ensure!(path.is_absolute(), "系统归档解码器路径不是绝对路径");
    // Resolve both the primary DLL and its dependencies through Windows system locations.
    let library = unsafe {
        libloading::os::windows::Library::load_with_flags(path, LOAD_LIBRARY_SEARCH_SYSTEM32)
    }?;
    Ok(library.into())
}

#[derive(Clone, Copy)]
enum Format {
    Zip,
    SevenZip,
    Rar4,
    Rar5,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZip => "7z",
            Self::Rar4 | Self::Rar5 => "rar",
        }
    }

    fn identify(data: &[u8]) -> Result<Self> {
        if data.starts_with(b"PK\x07\x08") || data.starts_with(b"PK00") {
            bail!("MULTIVOLUME_ARCHIVE: 不支持分卷 ZIP");
        }
        if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
            return Ok(Self::Zip);
        }
        if data.starts_with(b"7z\xbc\xaf\x27\x1c") {
            return Ok(Self::SevenZip);
        }
        if data.starts_with(b"Rar!\x1a\x07\x00") {
            if let Some(&[lo, hi]) = data.get(10..12) {
                let flags = u16::from_le_bytes([lo, hi]);
                ensure!(flags & 0x0001 == 0, "MULTIVOLUME_ARCHIVE: 不支持分卷 RAR");
                ensure!(flags & 0x0080 == 0, "ENCRYPTED_ARCHIVE: 不支持加密 RAR");
            }
            return Ok(Self::Rar4);
        }
        if data.starts_with(b"Rar!\x1a\x07\x01\x00") {
            check_rar5_volume(data)?;
            return Ok(Self::Rar5);
        }
        bail!("UNSUPPORTED_ARCHIVE: 文件签名不属于 ZIP、RAR 或 7Z")
    }
}

fn vint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, remaining) = bytes.split_first()?;
        *bytes = remaining;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn check_rar5_volume(data: &[u8]) -> Result<()> {
    let mut bytes = data.get(12..).context("DAMAGED_ARCHIVE: RAR5 主头截断")?;
    let (_, kind, flags) = (|| Some((vint(&mut bytes)?, vint(&mut bytes)?, vint(&mut bytes)?)))()
        .context("DAMAGED_ARCHIVE: RAR5 主头字段截断")?;
    ensure!(kind != 4, "ENCRYPTED_ARCHIVE: 不支持加密 RAR5");
    if kind == 1 {
        for mask in [1, 2] {
            if flags & mask != 0 {
                vint(&mut bytes).context("DAMAGED_ARCHIVE: RAR5 扩展头截断")?;
            }
        }
        let flags = vint(&mut bytes).context("DAMAGED_ARCHIVE: RAR5 主头标志截断")?;
        ensure!(flags & 1 == 0, "MULTIVOLUME_ARCHIVE: 不支持分卷 RAR5");
    }
    Ok(())
}

fn zip_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().expect("固定 ZIP 字段"))
}

fn zip_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("固定 ZIP 字段"))
}

fn zip_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("固定 ZIP 字段"))
}

fn check_zip(source: &mut File, length: u64) -> Result<()> {
    // ZIP filenames have explicit lengths. Validate central metadata before the C API can
    // expose a name truncated at NUL, and reject any secondary disk before opening entries.
    let tail_size = length.min(22 + u64::from(u16::MAX));
    let mut tail = vec![0; tail_size as usize];
    source.seek(SeekFrom::Start(length - tail_size))?;
    source.read_exact(&mut tail)?;
    let end_index = tail
        .windows(4)
        .enumerate()
        .rev()
        .find_map(|(index, bytes)| {
            let remaining = &tail[index..];
            (bytes == b"PK\x05\x06"
                && remaining.len() >= 22
                && remaining.len() == 22 + usize::from(zip_u16(remaining, 20)))
            .then_some(index)
        })
        .context("DAMAGED_ARCHIVE: ZIP 目录结束标记缺失")?;
    let eocd = &tail[end_index..];
    let end_offset = length - tail_size + end_index as u64;
    let count = zip_u16(eocd, 10);
    let central_size = zip_u32(eocd, 12);
    let central_offset = zip_u32(eocd, 16);
    ensure!(
        zip_u16(eocd, 4) == 0 && zip_u16(eocd, 6) == 0 && zip_u16(eocd, 8) == count,
        "MULTIVOLUME_ARCHIVE: 不支持分卷 ZIP"
    );

    let (count, central_size, central_offset, central_limit) = if count == u16::MAX
        || central_size == u32::MAX
        || central_offset == u32::MAX
    {
        let locator_offset = end_offset
            .checked_sub(20)
            .context("DAMAGED_ARCHIVE: ZIP64 定位记录缺失")?;
        source.seek(SeekFrom::Start(locator_offset))?;
        let mut locator = [0; 20];
        source.read_exact(&mut locator)?;
        ensure!(
            &locator[..4] == b"PK\x06\x07",
            "DAMAGED_ARCHIVE: ZIP64 定位记录缺失"
        );
        ensure!(
            zip_u32(&locator, 4) == 0 && zip_u32(&locator, 16) == 1,
            "MULTIVOLUME_ARCHIVE: 不支持分卷 ZIP64"
        );
        let offset = zip_u64(&locator, 8);
        ensure!(
            offset
                .checked_add(56)
                .is_some_and(|end| end <= locator_offset),
            "DAMAGED_ARCHIVE: ZIP64 目录结束记录越界"
        );
        source.seek(SeekFrom::Start(offset))?;
        let mut zip64 = [0; 56];
        source.read_exact(&mut zip64)?;
        ensure!(
            &zip64[..4] == b"PK\x06\x06",
            "DAMAGED_ARCHIVE: ZIP64 目录结束记录损坏"
        );
        let count = zip_u64(&zip64, 32);
        ensure!(
            zip_u32(&zip64, 16) == 0 && zip_u32(&zip64, 20) == 0 && zip_u64(&zip64, 24) == count,
            "MULTIVOLUME_ARCHIVE: 不支持分卷 ZIP64"
        );
        (count, zip_u64(&zip64, 40), zip_u64(&zip64, 48), offset)
    } else {
        (
            u64::from(count),
            u64::from(central_size),
            u64::from(central_offset),
            end_offset,
        )
    };
    ensure!(
        count <= MAX_ENTRIES as u64,
        "PACKAGE_LIMIT: ZIP 条目数超过 {MAX_ENTRIES}"
    );
    let central_end = central_offset
        .checked_add(central_size)
        .filter(|end| *end <= central_limit)
        .context("DAMAGED_ARCHIVE: ZIP 中央目录越界")?;
    source.seek(SeekFrom::Start(central_offset))?;
    let mut directory = std::io::BufReader::new(source);
    let mut position = central_offset;
    let mut entry = [0; 46];
    let mut name = Vec::new();
    let mut raw_paths = Inventory::new(MAX_TOTAL);
    for _ in 0..count {
        ensure!(
            position + entry.len() as u64 <= central_end,
            "DAMAGED_ARCHIVE: ZIP 中央目录条目截断"
        );
        directory.read_exact(&mut entry)?;
        ensure!(
            &entry[..4] == b"PK\x01\x02",
            "DAMAGED_ARCHIVE: ZIP 中央目录条目签名错误"
        );
        let flags = zip_u16(&entry, 8);
        ensure!(flags & 0x0041 == 0, "ENCRYPTED_ARCHIVE: ZIP 含加密条目");
        ensure!(
            matches!(zip_u16(&entry, 34), 0 | u16::MAX),
            "MULTIVOLUME_ARCHIVE: 不支持分卷 ZIP"
        );
        let attributes = zip_u32(&entry, 38);
        ensure!(attributes & 0x0400 == 0, "UNSAFE_PATH: ZIP 含重解析点条目");
        let name_length = usize::from(zip_u16(&entry, 28));
        let suffix = u64::from(zip_u16(&entry, 30)) + u64::from(zip_u16(&entry, 32));
        position += entry.len() as u64 + name_length as u64 + suffix;
        ensure!(
            position <= central_end,
            "DAMAGED_ARCHIVE: ZIP 中央目录字段越界"
        );
        ensure!(
            name_length != 0 && name_length <= 8192,
            "UNSAFE_PATH: ZIP 条目名称长度异常"
        );
        name.resize(name_length, 0);
        directory.read_exact(&mut name)?;
        ensure!(!name.contains(&0), "UNSAFE_PATH: ZIP 条目名称含 NUL");
        // libarchive can normalize Unicode before returning a pathname. Check the original
        // spelling where the ZIP encoding is known, including implicit parent directories.
        if flags & 0x0800 != 0 || name.is_ascii() {
            let path = std::str::from_utf8(&name).context("UNSAFE_PATH: ZIP 路径不是有效 UTF-8")?;
            let is_directory = path.ends_with(['/', '\\'])
                || attributes & 0x10 != 0
                || (attributes >> 16) & AE_IFMT == AE_IFDIR;
            raw_paths.register(&clean_path(path, is_directory)?, is_directory)?;
        }
        directory.seek_relative(suffix as i64)?;
    }
    Ok(())
}

struct ArchiveInput<'a> {
    source: &'a mut File,
    buffer: [u8; 64 * 1024],
}

unsafe extern "C" fn read_source(
    _: *mut Archive,
    data: *mut c_void,
    buffer: *mut *const c_void,
) -> isize {
    // open2 installs our live ArchiveInput and supplies writable storage for the buffer pointer.
    let input = unsafe { &mut *data.cast::<ArchiveInput<'_>>() };
    match input.source.read(&mut input.buffer) {
        Ok(size) => {
            unsafe { *buffer = input.buffer.as_ptr().cast() };
            size as isize
        }
        Err(_) => -1,
    }
}

unsafe extern "C" fn seek_source(
    _: *mut Archive,
    data: *mut c_void,
    offset: i64,
    whence: c_int,
) -> i64 {
    // The same ArchiveInput remains live through the reader's entire lifetime.
    let input = unsafe { &mut *data.cast::<ArchiveInput<'_>>() };
    let from = match whence {
        0 if offset >= 0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return -1,
    };
    input
        .source
        .seek(from)
        .ok()
        .and_then(|pos| i64::try_from(pos).ok())
        .unwrap_or(-1)
}

struct Reader<'a, 'file> {
    api: &'a Api,
    archive: NonNull<Archive>,
    input: NonNull<ArchiveInput<'file>>,
}

impl<'a, 'file> Reader<'a, 'file> {
    fn open(api: &'a Api, format: Format, source: &'file mut File) -> Result<Self> {
        // No decoder operations are permitted after free. Reader keeps API and input live.
        let archive =
            NonNull::new(unsafe { (api.archive_read_new)() }).context("无法分配归档解码器")?;
        let input = NonNull::from(Box::leak(Box::new(ArchiveInput {
            source,
            buffer: [0; 64 * 1024],
        })));
        let reader = Self {
            api,
            archive,
            input,
        };
        let enable = match format {
            Format::Zip => api.archive_read_support_format_zip,
            Format::SevenZip => api.archive_read_support_format_7zip,
            Format::Rar4 => api.archive_read_support_format_rar,
            Format::Rar5 => api.archive_read_support_format_rar5,
        };
        unsafe {
            reader.status(enable(archive.as_ptr()))?;
            reader.status((api.archive_read_set_seek_callback)(
                archive.as_ptr(),
                Some(seek_source),
            ))?;
            reader.status((api.archive_read_open2)(
                archive.as_ptr(),
                input.as_ptr().cast(),
                None,
                Some(read_source),
                None,
                None,
            ))?;
        }
        Ok(reader)
    }

    fn archive_error(&self) -> anyhow::Error {
        // The error pointer is library-owned and is read before the next decoder call.
        let pointer = unsafe { (self.api.archive_error_string)(self.archive.as_ptr()) };
        let message = if pointer.is_null() {
            "未知解码错误".to_owned()
        } else {
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        };
        let lower = message.to_ascii_lowercase();
        let code = if ["passphrase", "password", "encrypt"]
            .iter()
            .any(|word| lower.contains(word))
        {
            "ENCRYPTED_ARCHIVE"
        } else if ["multi-volume", "multivolume", "split archive"]
            .iter()
            .any(|word| lower.contains(word))
        {
            "MULTIVOLUME_ARCHIVE"
        } else if ["unsupported", "not supported", "compression method"]
            .iter()
            .any(|word| lower.contains(word))
        {
            "UNSUPPORTED_ARCHIVE_VARIANT"
        } else {
            "DAMAGED_ARCHIVE"
        };
        anyhow::anyhow!("{code}: {message}")
    }

    fn status(&self, status: c_int) -> Result<()> {
        if status == ARCHIVE_OK {
            Ok(())
        } else {
            Err(self.archive_error())
        }
    }

    fn entry_name(&self, entry: NonNull<Entry>) -> Result<String> {
        // The name buffers remain valid until the next header is read. Copy them now.
        let data = unsafe { (self.api.archive_entry_pathname_utf8)(entry.as_ptr()) };
        if !data.is_null()
            && let Ok(name) = unsafe { CStr::from_ptr(data) }.to_str()
        {
            return Ok(name.to_owned());
        }
        #[cfg(windows)]
        {
            let pointer = unsafe { (self.api.archive_entry_pathname_w)(entry.as_ptr()) };
            if !pointer.is_null() {
                for length in 0..=8192 {
                    if unsafe { *pointer.add(length) } == 0 {
                        let slice = unsafe { std::slice::from_raw_parts(pointer, length) };
                        return String::from_utf16(slice)
                            .context("UNSAFE_PATH: 无效 Unicode 归档路径");
                    }
                }
            }
        }
        bail!("UNSAFE_PATH: 归档条目没有可读取的 Unicode 路径")
    }

    fn is_link(&self, entry: NonNull<Entry>) -> bool {
        let entry = entry.as_ptr();
        // Links detected by any supported pathname representation are forbidden.
        unsafe {
            let narrow = !(self.api.archive_entry_hardlink)(entry).is_null()
                || !(self.api.archive_entry_symlink)(entry).is_null();
            #[cfg(windows)]
            let narrow = narrow
                || !(self.api.archive_entry_hardlink_w)(entry).is_null()
                || !(self.api.archive_entry_symlink_w)(entry).is_null();
            narrow
        }
    }

    fn next(&mut self) -> Result<Option<NonNull<Entry>>> {
        let mut entry = null_mut();
        let status =
            unsafe { (self.api.archive_read_next_header)(self.archive.as_ptr(), &mut entry) };
        if status == ARCHIVE_EOF {
            return Ok(None);
        }
        self.status(status)?;
        Ok(Some(
            NonNull::new(entry).context("DAMAGED_ARCHIVE: 条目头缺失")?,
        ))
    }
}

impl Drop for Reader<'_, '_> {
    fn drop(&mut self) {
        // This owns precisely one instance, allocated by archive_read_new.
        unsafe {
            (self.api.archive_read_free)(self.archive.as_ptr());
            drop(Box::from_raw(self.input.as_ptr()));
        }
    }
}

impl Read for Reader<'_, '_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = unsafe {
            (self.api.archive_read_data)(
                self.archive.as_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
            )
        };
        let length = usize::try_from(length).map_err(|_| io::Error::other(self.archive_error()))?;
        if length > buffer.len() {
            return Err(io::Error::other("DAMAGED_ARCHIVE: 解码器返回无效数据长度"));
        }
        Ok(length)
    }
}

pub(super) fn read(source: &mut File, path: &Path, staging: &Path) -> Result<Inventory> {
    let length = source.metadata()?.len();
    let mut header = [0; 64];
    let count = source.read(&mut header)?;
    let format = Format::identify(&header[..count])?;
    if matches!(format, Format::Zip) {
        check_zip(source, length)?;
    }
    source.rewind()?;

    let max_decoded = length
        .saturating_mul(10_000)
        .clamp(64 * 1024 * 1024, MAX_TOTAL);
    let mut inventory = Inventory::new(max_decoded);
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(format.extension()))
    {
        inventory.warn(format!(
            "归档扩展名与实际签名不一致，已按 {} 解码。",
            format.extension()
        ));
    }
    let api = Api::load()?;
    let mut reader = Reader::open(&api, format, source)?;
    while let Some(entry) = reader.next()? {
        let path = reader.entry_name(entry)?;
        // libarchive owns the entry until the next header call.
        let mode = u32::from(unsafe { (api.archive_entry_filetype)(entry.as_ptr()) }) & AE_IFMT;
        let encrypted = unsafe { (api.archive_entry_is_encrypted)(entry.as_ptr()) } != 0;
        ensure!(!encrypted, "ENCRYPTED_ARCHIVE: 包内条目已加密 {path:?}");
        if reader.is_link(entry) || !matches!(mode, AE_IFREG | AE_IFDIR) {
            reject_special(&path)?;
        }
        let directory = mode == AE_IFDIR;
        let path = clean_path(&path, directory)?;
        inventory.register(&path, directory)?;
        let size = if unsafe { (api.archive_entry_size_is_set)(entry.as_ptr()) } != 0 {
            let size = unsafe { (api.archive_entry_size)(entry.as_ptr()) };
            Some(u64::try_from(size).context("DAMAGED_ARCHIVE: 条目长度为负数")?)
        } else {
            None
        };
        if directory {
            ensure!(
                size.is_none_or(|size| size == 0),
                "DAMAGED_ARCHIVE: 归档目录声明了文件数据 {path:?}"
            );
            continue;
        }
        let keep = inventory.materialize(&path)?;
        inventory.ingest(staging, &path, keep, size, &mut reader)?;
    }
    Ok(inventory)
}
