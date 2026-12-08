use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::error::{AssetError, Result};
use crate::key::{first_bucket_byte, key_display_lossy, PacKey};
use crate::nls::Nls;
use crate::vfs;

const PAC_MAGIC: &[u8; 4] = b"PAC ";
const PAC_BUCKET_TABLE_OFFSET: usize = 0x0C;
const PAC_BUCKET_COUNT: usize = 255;
const PAC_BUCKET_TABLE_SIZE: usize = PAC_BUCKET_COUNT * 8;
const PAC_RECORD_BASE: usize = PAC_BUCKET_TABLE_OFFSET + PAC_BUCKET_TABLE_SIZE;
const PAC_V1_BUCKET_TABLE_OFFSET: usize = 0x02;
const PAC_V1_BUCKET_TABLE_SIZE: usize = PAC_BUCKET_COUNT * 4;
const PAC_V1_RECORD_BASE: usize = PAC_V1_BUCKET_TABLE_OFFSET + PAC_V1_BUCKET_TABLE_SIZE;
const PAC_RECORD_SIZE: usize = 40;

#[derive(Clone, Debug)]
pub struct PacBucket {
    pub first_record_index: u32,
    pub record_count: u32,
}

#[derive(Clone, Debug)]
pub struct PacEntry {
    pub key: PacKey,
    pub data_size: u32,
    pub data_offset: u32,
    pub bucket: u8,
}

impl PacEntry {
    pub fn display_name_lossy(&self, nls: Nls) -> String {
        key_display_lossy(&self.key, nls)
    }
}

#[derive(Debug)]
pub struct PacArchive {
    path: PathBuf,
    legacy_v1: bool,
    storage: PacStorage,
    buckets: Vec<PacBucket>,
    entries: Vec<PacEntry>,
    entry_by_key: HashMap<PacKey, usize>,
}

#[derive(Debug)]
enum PacStorage {
    File,
    Memory(Vec<u8>),
}

impl PacArchive {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let len = vfs::file_len(&path)?;
        if len < PAC_V1_RECORD_BASE {
            return Err(AssetError::PacTooSmall { path, len });
        }

        let probe_len = len.min(PAC_RECORD_BASE);
        let header = vfs::read_range(&path, 0, probe_len)?;
        let (record_base, legacy_v1, buckets) = parse_header_buckets(&path, &header)?;
        let record_table_end = record_table_end(&path, len, record_base, &buckets)?;
        let record_bytes_len = record_table_end.saturating_sub(record_base);
        let record_bytes = if record_bytes_len > 0 {
            vfs::read_range(&path, record_base, record_bytes_len)?
        } else {
            Vec::new()
        };
        Self::from_parts(
            path,
            legacy_v1,
            len,
            record_base,
            buckets,
            &record_bytes,
            PacStorage::File,
        )
    }

    pub fn from_bytes(path: PathBuf, bytes: Vec<u8>) -> Result<Self> {
        let len = bytes.len();
        if len < PAC_V1_RECORD_BASE {
            return Err(AssetError::PacTooSmall { path, len });
        }

        let probe_len = len.min(PAC_RECORD_BASE);
        let (record_base, legacy_v1, buckets) = parse_header_buckets(&path, &bytes[..probe_len])?;
        let record_table_end = record_table_end(&path, len, record_base, &buckets)?;
        let record_bytes = bytes[record_base..record_table_end].to_vec();
        Self::from_parts(
            path,
            legacy_v1,
            len,
            record_base,
            buckets,
            &record_bytes,
            PacStorage::Memory(bytes),
        )
    }

    fn from_parts(
        path: PathBuf,
        legacy_v1: bool,
        archive_len: usize,
        record_base: usize,
        buckets: Vec<PacBucket>,
        record_bytes: &[u8],
        storage: PacStorage,
    ) -> Result<Self> {

        let mut entries = Vec::new();
        let mut entry_by_key = HashMap::new();

        for (bucket_index, bucket) in buckets.iter().enumerate() {
            let first = bucket.first_record_index as usize;
            let count = bucket.record_count as usize;
            if count == 0 {
                continue;
            }

            let last_exclusive =
                first
                    .checked_add(count)
                    .ok_or_else(|| AssetError::PacBucketOutOfRange {
                        path: path.clone(),
                        bucket: bucket_index,
                        first: bucket.first_record_index,
                        count: bucket.record_count,
                    })?;
            let last_record_end = record_base
                .checked_add(last_exclusive.checked_mul(PAC_RECORD_SIZE).ok_or_else(|| {
                    AssetError::PacBucketOutOfRange {
                        path: path.clone(),
                        bucket: bucket_index,
                        first: bucket.first_record_index,
                        count: bucket.record_count,
                    }
                })?)
                .ok_or_else(|| AssetError::PacBucketOutOfRange {
                    path: path.clone(),
                    bucket: bucket_index,
                    first: bucket.first_record_index,
                    count: bucket.record_count,
                })?;
            if last_record_end > archive_len {
                return Err(AssetError::PacBucketOutOfRange {
                    path: path.clone(),
                    bucket: bucket_index,
                    first: bucket.first_record_index,
                    count: bucket.record_count,
                });
            }

            for record_index in first..last_exclusive {
                let off = record_index * PAC_RECORD_SIZE;
                let mut key = [0u8; 32];
                key.copy_from_slice(&record_bytes[off..off + 32]);
                let data_size = read_u32_at(record_bytes, off + 32);
                let data_offset = read_u32_at(record_bytes, off + 36);

                let data_end = (data_offset as usize)
                    .checked_add(data_size as usize)
                    .ok_or_else(|| AssetError::PacDataOutOfRange {
                        path: path.clone(),
                        offset: data_offset,
                        size: data_size,
                    })?;
                if data_end > archive_len {
                    return Err(AssetError::PacDataOutOfRange {
                        path: path.clone(),
                        offset: data_offset,
                        size: data_size,
                    });
                }

                let entry_index = entries.len();
                entries.push(PacEntry {
                    key,
                    data_size,
                    data_offset,
                    bucket: bucket_index as u8,
                });
                entry_by_key.insert(key, entry_index);
            }
        }

        Ok(Self {
            path,
            legacy_v1,
            storage,
            buckets,
            entries,
            entry_by_key,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_legacy_v1(&self) -> bool {
        self.legacy_v1
    }

    pub fn buckets(&self) -> &[PacBucket] {
        &self.buckets
    }

    pub fn entries(&self) -> &[PacEntry] {
        &self.entries
    }

    pub fn find_entry(&self, key: &PacKey) -> Result<Option<&PacEntry>> {
        let bucket = first_bucket_byte(key)? as usize;
        if bucket >= PAC_BUCKET_COUNT {
            return Err(AssetError::PacUnsupportedBucket { first_byte: key[0] });
        }
        Ok(self
            .entry_by_key
            .get(key)
            .map(|&index| &self.entries[index]))
    }

    pub fn read_entry(&self, entry: &PacEntry) -> Result<Vec<u8>> {
        let start = entry.data_offset as usize;
        let end = start + entry.data_size as usize;
        match &self.storage {
            PacStorage::Memory(bytes) => Ok(bytes[start..end].to_vec()),
            PacStorage::File => vfs::read_range(&self.path, start, entry.data_size as usize),
        }
    }

    pub fn read_key(&self, key: &PacKey) -> Result<Option<Vec<u8>>> {
        self.find_entry(key)?
            .map(|entry| self.read_entry(entry))
            .transpose()
    }
}

fn parse_header_buckets(path: &Path, bytes: &[u8]) -> Result<(usize, bool, Vec<PacBucket>)> {
    if bytes.starts_with(PAC_MAGIC) {
        return Ok((PAC_RECORD_BASE, false, parse_v2_buckets(path, bytes)?));
    }
    if bytes.len() >= PAC_V1_RECORD_BASE {
        if let Some(buckets) = parse_v1_buckets(bytes) {
            return Ok((PAC_V1_RECORD_BASE, true, buckets));
        }
    }
    Ok((PAC_RECORD_BASE, false, parse_v2_buckets(path, bytes)?))
}

fn parse_v1_buckets(bytes: &[u8]) -> Option<Vec<PacBucket>> {
    if bytes.len() < PAC_V1_RECORD_BASE {
        return None;
    }
    let declared_total = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
    let mut buckets = Vec::with_capacity(PAC_BUCKET_COUNT);
    let mut total = 0usize;
    let mut max_end = 0usize;
    for bucket_index in 0..PAC_BUCKET_COUNT {
        let off = PAC_V1_BUCKET_TABLE_OFFSET + bucket_index * 4;
        let first = u16::from_le_bytes([bytes[off], bytes[off + 1]]) as usize;
        let count = u16::from_le_bytes([bytes[off + 2], bytes[off + 3]]) as usize;
        total = total.checked_add(count)?;
        if count > 0 {
            let end = first.checked_add(count)?;
            if end > declared_total {
                return None;
            }
            max_end = max_end.max(end);
        }
        buckets.push(PacBucket {
            first_record_index: first as u32,
            record_count: count as u32,
        });
    }
    if declared_total == 0 || total != declared_total || max_end != declared_total {
        return None;
    }
    Some(buckets)
}

fn parse_v2_buckets(path: &Path, bytes: &[u8]) -> Result<Vec<PacBucket>> {
    if bytes.len() < PAC_RECORD_BASE {
        return Err(AssetError::PacTooSmall {
            path: path.to_path_buf(),
            len: bytes.len(),
        });
    }
    let mut buckets = Vec::with_capacity(PAC_BUCKET_COUNT);
    for bucket_index in 0..PAC_BUCKET_COUNT {
        let off = PAC_BUCKET_TABLE_OFFSET + bucket_index * 8;
        let first_record_index = read_u32_at(bytes, off);
        let record_count = read_u32_at(bytes, off + 4);
        buckets.push(PacBucket {
            first_record_index,
            record_count,
        });
    }
    Ok(buckets)
}

fn record_table_end(
    path: &Path,
    archive_len: usize,
    record_base: usize,
    buckets: &[PacBucket],
) -> Result<usize> {
    let mut max_record_index = 0usize;
    for (bucket_index, bucket) in buckets.iter().enumerate() {
        let first = bucket.first_record_index as usize;
        let count = bucket.record_count as usize;
        let end = first
            .checked_add(count)
            .ok_or_else(|| AssetError::PacBucketOutOfRange {
                path: path.to_path_buf(),
                bucket: bucket_index,
                first: bucket.first_record_index,
                count: bucket.record_count,
            })?;
        max_record_index = max_record_index.max(end);
    }
    let end = record_base
        .checked_add(
            max_record_index
                .checked_mul(PAC_RECORD_SIZE)
                .ok_or_else(|| AssetError::PacBucketOutOfRange {
                    path: path.to_path_buf(),
                    bucket: 0,
                    first: 0,
                    count: max_record_index as u32,
                })?,
        )
        .ok_or_else(|| AssetError::PacBucketOutOfRange {
            path: path.to_path_buf(),
            bucket: 0,
            first: 0,
            count: max_record_index as u32,
        })?;
    if end > archive_len {
        return Err(AssetError::PacBucketOutOfRange {
            path: path.to_path_buf(),
            bucket: 0,
            first: 0,
            count: max_record_index as u32,
        });
    }
    Ok(end)
}

fn read_u32_at(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::make_pac_key;

    #[test]
    fn parses_legacy_pac_v1_archive_without_magic() {
        let payload = b"Sv20payload";
        let data_offset = PAC_V1_RECORD_BASE + PAC_RECORD_SIZE;
        let mut bytes = vec![0u8; data_offset + payload.len()];
        bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
        let bucket = b'S' as usize;
        let bucket_off = PAC_V1_BUCKET_TABLE_OFFSET + bucket * 4;
        bytes[bucket_off..bucket_off + 2].copy_from_slice(&0u16.to_le_bytes());
        bytes[bucket_off + 2..bucket_off + 4].copy_from_slice(&1u16.to_le_bytes());
        bytes[PAC_V1_RECORD_BASE..PAC_V1_RECORD_BASE + 10].copy_from_slice(b"SCRIPT.SRC");
        bytes[PAC_V1_RECORD_BASE + 32..PAC_V1_RECORD_BASE + 36]
            .copy_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes[PAC_V1_RECORD_BASE + 36..PAC_V1_RECORD_BASE + 40]
            .copy_from_slice(&(data_offset as u32).to_le_bytes());
        bytes[data_offset..].copy_from_slice(payload);

        let pac = PacArchive::from_bytes(PathBuf::from("data.pac"), bytes).expect("PAC v1 loads");
        assert!(pac.is_legacy_v1());
        assert_eq!(pac.entries().len(), 1);
        let key = make_pac_key("script.src", Nls::ShiftJis).unwrap();
        assert_eq!(pac.read_key(&key).unwrap().as_deref(), Some(payload.as_slice()));
    }
}
