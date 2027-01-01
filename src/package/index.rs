use super::inventory::{MAX_TOTAL, Role, basename, parent, patch_name};
use super::{Asset, Group, Resource};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};

const MAGIC: u32 = 0xF0000011;
const HEADER: u64 = 72;
const TYPE_RECORD: u64 = 32;
const FILE_RECORD: u64 = 80;
const MAX_RECORDS: u64 = 2_000_000;
const SEGMENT_BUFFER: usize = 64 * 1024;

#[derive(Default)]
struct Parts {
    digits: String,
    main: Option<Asset>,
    gpu: Option<Asset>,
    stream: Option<Asset>,
}

struct IndexBudget {
    rows: u64,
    bytes: u64,
}

pub(super) fn group_assets(assets: impl IntoIterator<Item = Asset>) -> Result<Vec<Group>> {
    let mut parts: BTreeMap<(String, u32, String), Parts> = BTreeMap::new();
    for asset in assets {
        let Some(name) = patch_name(basename(&asset.path))? else {
            continue;
        };
        let key = (name.archive, name.number, parent(&asset.path).to_owned());
        let entry = parts.entry(key).or_default();
        if entry.digits.is_empty() {
            entry.digits = name.digits.to_owned();
        }
        ensure!(
            entry.digits == name.digits,
            "BAD_PATCH: 同目录同编号使用了不同原始编号写法 {:?}",
            asset.path
        );
        let role = match name.role {
            Role::Main => &mut entry.main,
            Role::Gpu => &mut entry.gpu,
            Role::Stream => &mut entry.stream,
        };
        ensure!(
            role.is_none(),
            "BAD_PATCH: patch 组存在重复成员 {:?}",
            asset.path
        );
        *role = Some(asset);
    }
    let mut budget = IndexBudget { rows: 0, bytes: 0 };
    let mut groups = Vec::with_capacity(parts.len());
    for ((archive, number, directory), parts) in parts {
        let Some(main) = parts.main else {
            bail!("BAD_PATCH: 孤立伴随文件 {directory:?} {archive}.patch_{number}");
        };
        let resources = read_index(
            &main,
            parts.stream.as_ref(),
            parts.gpu.as_ref(),
            &mut budget,
        )
        .with_context(|| format!("读取 patch 索引 {:?}", main.path))?;
        let mut files = vec![main];
        files.extend(parts.gpu);
        files.extend(parts.stream);
        groups.push(Group {
            archive,
            number,
            files,
            resources,
        });
    }
    Ok(groups)
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("固定字段在缓冲区内"),
    )
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("固定字段在缓冲区内"),
    )
}

fn read_index(
    main: &Asset,
    stream: Option<&Asset>,
    gpu: Option<&Asset>,
    budget: &mut IndexBudget,
) -> Result<Vec<Resource>> {
    let mut index = BufReader::new(File::open(&main.source)?);
    let mut header = [0; HEADER as usize];
    index
        .read_exact(&mut header[..4])
        .context("BAD_PATCH: 主表缺少文件标记")?;
    let magic = u32_at(&header, 0);
    ensure!(
        magic == MAGIC,
        "UNSUPPORTED_PATCH: 未支持的文件标记 0x{magic:08x}"
    );
    index
        .read_exact(&mut header[4..])
        .context("BAD_PATCH: 主表头截断")?;
    let types = u64::from(u32_at(&header, 4));
    let records = u64::from(u32_at(&header, 8));
    ensure!(
        records <= MAX_RECORDS,
        "PACKAGE_LIMIT: 单组资源记录超过 {MAX_RECORDS}"
    );
    budget.rows += records;
    ensure!(
        budget.rows <= MAX_RECORDS,
        "PACKAGE_LIMIT: 单包资源记录超过 {MAX_RECORDS}"
    );
    let table_start = checked_table_end(HEADER, TYPE_RECORD, types)?;
    let table_end = checked_table_end(table_start, FILE_RECORD, records)?;
    ensure!(
        table_end <= main.size,
        "BAD_PATCH: 类型或文件记录表越过主文件尾部"
    );
    index.seek(SeekFrom::Start(table_start))?;

    let mut segments = [
        Segment::new(Some(main), "主文件")?,
        Segment::new(stream, "stream")?,
        Segment::new(gpu, "GPU")?,
    ];
    let mut resources = Vec::with_capacity(records as usize);
    let mut record = [0; FILE_RECORD as usize];
    let mut buffer = [0; SEGMENT_BUFFER];
    for row in 0..records {
        index
            .read_exact(&mut record)
            .context("BAD_PATCH: 无法完成主表记录读取")?;
        let mut sha256 = Sha256::new();
        sha256.update(b"DiveCrate patch resource v1\0");
        for (i, segment) in segments.iter_mut().enumerate() {
            let length = u64::from(u32_at(&record, 56 + i * 4));
            let start = u64_at(&record, 16 + i * 8);
            sha256.update(length.to_le_bytes());
            if length > 0 {
                budget.bytes += length;
                ensure!(
                    budget.bytes <= MAX_TOTAL,
                    "PACKAGE_LIMIT: 包内资源摘要读取量超过 {MAX_TOTAL} 字节"
                );
                segment
                    .hash(start, length, &mut sha256, &mut buffer)
                    .with_context(|| format!("记录 {} 的 {} 段", row + 1, segment.label))?;
            }
        }
        resources.push(Resource {
            name: u64_at(&record, 0),
            kind: u64_at(&record, 8),
            hash: hex::encode(sha256.finalize()),
        });
    }
    Ok(resources)
}

fn checked_table_end(start: u64, width: u64, entries: u64) -> Result<u64> {
    width
        .checked_mul(entries)
        .and_then(|bytes| start.checked_add(bytes))
        .context("BAD_PATCH: 索引表长度溢出")
}

struct SegmentFile {
    reader: BufReader<File>,
    size: u64,
    cursor: u64,
}

impl SegmentFile {
    fn seek_for_segment(&mut self, start: u64, length: u64) -> Result<bool> {
        if start >= self.cursor {
            let gap = start - self.cursor;
            if gap == 0 {
                return Ok(true);
            }
            if gap <= self.reader.buffer().len() as u64 || gap <= length.min(SEGMENT_BUFFER as u64)
            {
                self.reader.seek_relative(gap as i64)?;
                return Ok(true);
            }
        } else {
            let back = self.cursor - start;
            if back <= SEGMENT_BUFFER as u64 {
                self.reader.seek_relative(-(back as i64))?;
                return Ok(!self.reader.buffer().is_empty());
            }
        }
        self.reader.seek(SeekFrom::Start(start))?;
        Ok(false)
    }
}

struct Segment {
    file: Option<SegmentFile>,
    label: &'static str,
}

impl Segment {
    fn new(asset: Option<&Asset>, label: &'static str) -> Result<Self> {
        let file = asset
            .map(|asset| {
                File::open(&asset.source).map(|file| SegmentFile {
                    reader: BufReader::with_capacity(SEGMENT_BUFFER, file),
                    size: asset.size,
                    cursor: 0,
                })
            })
            .transpose()?;
        Ok(Self { file, label })
    }

    fn hash(
        &mut self,
        start: u64,
        length: u64,
        sha256: &mut Sha256,
        buffer: &mut [u8],
    ) -> Result<()> {
        let file = self
            .file
            .as_mut()
            .context("BAD_PATCH: 非空数据段缺少所属文件")?;
        let end = start
            .checked_add(length)
            .context("BAD_PATCH: 数据段末尾溢出")?;
        ensure!(end <= file.size, "BAD_PATCH: 数据段越过所属文件尾部");
        let buffered = file.seek_for_segment(start, length)?;
        let mut remaining = length;
        while remaining > 0 {
            let chunk = remaining.min(buffer.len() as u64) as usize;
            let read = if buffered {
                file.reader.read_exact(&mut buffer[..chunk])
            } else {
                // An out-of-buffer seek cleared the buffer. Read only this segment.
                file.reader.get_mut().read_exact(&mut buffer[..chunk])
            };
            read.context("BAD_PATCH: 非空数据段读取失败")?;
            sha256.update(&buffer[..chunk]);
            remaining -= chunk as u64;
        }
        file.cursor = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn segment(bytes: &[u8]) -> Result<Segment> {
        let mut file = match std::env::var_os("DIVECRATE_TEST_ROOT") {
            Some(parent) => tempfile::tempfile_in(parent)?,
            None => tempfile::tempfile()?,
        };
        file.write_all(bytes)?;
        file.rewind()?;
        Ok(Segment {
            file: Some(SegmentFile {
                reader: BufReader::with_capacity(SEGMENT_BUFFER, file),
                size: bytes.len() as u64,
                cursor: 0,
            }),
            label: "测试段",
        })
    }

    #[test]
    fn segment_hashes_contiguous_jumps_and_multi_buffer_spans() -> Result<()> {
        let bytes: Vec<_> = (0..SEGMENT_BUFFER * 3)
            .map(|offset| (offset % 251) as u8)
            .collect();
        let mut segment = segment(&bytes)?;
        let mut buffer = [0; SEGMENT_BUFFER];
        for (start, length) in [
            (0, 15),
            (15, 9),
            (2048, 13),
            (128, 19),
            (147, SEGMENT_BUFFER + 27),
            (SEGMENT_BUFFER + 174, 31),
        ] {
            let mut hash = Sha256::new();
            segment.hash(start as u64, length as u64, &mut hash, &mut buffer)?;
            assert_eq!(
                hash.finalize(),
                Sha256::digest(&bytes[start..start + length])
            );
        }
        Ok(())
    }

    #[test]
    fn segment_reuses_buffer_for_small_gaps_and_limits_scattered_reads() -> Result<()> {
        let bytes: Vec<_> = (0..SEGMENT_BUFFER * 4)
            .map(|offset| (offset % 251) as u8)
            .collect();
        let mut segment = segment(&bytes)?;
        let mut buffer = [0; SEGMENT_BUFFER];
        let far = SEGMENT_BUFFER * 2 + 123;
        for (start, length, remaining) in [
            (0, 15, SEGMENT_BUFFER - 15),
            (16, 9, SEGMENT_BUFFER - 25),
            (20, 13, SEGMENT_BUFFER - 33),
            (far, 13, 0),
            (far - 5, 3, 0),
            (far - 1, 4, SEGMENT_BUFFER - 4),
            (128, 17, 0),
        ] {
            let mut hash = Sha256::new();
            segment.hash(start as u64, length as u64, &mut hash, &mut buffer)?;
            assert_eq!(
                hash.finalize(),
                Sha256::digest(&bytes[start..start + length])
            );
            assert_eq!(
                segment.file.as_ref().unwrap().reader.buffer().len(),
                remaining
            );
        }
        Ok(())
    }

    #[test]
    fn segment_rejects_past_end_and_overflow() -> Result<()> {
        let mut segment = segment(b"segment")?;
        let mut buffer = [0; SEGMENT_BUFFER];
        let mut hash = Sha256::new();
        let range_error = segment.hash(5, 3, &mut hash, &mut buffer).unwrap_err();
        assert!(range_error.to_string().contains("数据段越过所属文件尾部"));
        let overflow = segment
            .hash(u64::MAX, 1, &mut hash, &mut buffer)
            .unwrap_err();
        assert!(overflow.to_string().contains("数据段末尾溢出"));
        segment.hash(0, 7, &mut hash, &mut buffer)?;
        assert_eq!(hash.finalize(), Sha256::digest(b"segment"));
        Ok(())
    }
}
