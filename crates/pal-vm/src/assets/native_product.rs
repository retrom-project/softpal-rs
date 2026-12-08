//! Decode the native engine's embedded product record without executing PE code.
use std::path::Path;

/// The native 18:17 helper scans backward for `/**/`, checks a repeated
/// obfuscated u16, and rotates/XORs four of twelve payload bytes. This is data,
/// not a filename or a title-specific compatibility decision.
pub(crate) fn decode(bytes: &[u8]) -> Option<i32> {
    let mut selected = None;
    for record in bytes.windows(20).filter(|record| &record[..4] == b"/**/") {
        let key = u32::from_le_bytes(record[4..8].try_into().ok()?) ^ 0xfefe_fdfc;
        if key >> 16 != key & 0xffff {continue;}
        let key = key as u16;
        let start = usize::from(key >> 8);
        let value = u32::from_be_bytes(std::array::from_fn(|i| record[8 + (i + start) % 12]));
        let value = value.rotate_left(u32::from(key)) ^ 0x1981_0419;
        let mut value = value.to_le_bytes();
        value.swap(0, 3);
        let value = i32::from_le_bytes(value);
        if selected.is_some_and(|previous| previous != value) {return None;}
        selected = Some(value);
    }
    selected
}

pub(crate) fn load_candidates(root: &Path) -> Vec<i32> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > 64 * 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if !bytes.starts_with(b"MZ") {
            continue;
        }
        let Some(value) = decode(&bytes) else {
            continue;
        };
        if !values.contains(&value) {
            values.push(value);
        }
    }
    values.sort_unstable();
    values
}

pub(crate) fn load(root: &Path) -> Option<i32> {
    let candidates = load_candidates(root);
    (candidates.len() == 1).then(|| candidates[0])
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn decodes_metadata_and_rejects_incomplete_corrupt_or_ambiguous_records() {
        let bytes: Vec<u8> = vec![47, 42, 42, 47, 227, 255, 225, 252, 165, 165, 195, 106, 164, 22, 165, 165, 165, 165, 165, 165];
        assert_eq!(decode(&bytes), Some(0x1234_5678));
        assert_eq!(decode(&bytes[..19]), None);
        let mut corrupt = bytes.clone(); corrupt[4] ^= 1;
        assert_eq!(decode(&corrupt), None);
        let mut duplicate = bytes.clone(); duplicate.extend_from_slice(&bytes);
        assert_eq!(decode(&duplicate), Some(0x1234_5678));
        let mut other = bytes.clone(); other[10] ^= 1;
        duplicate.extend_from_slice(&other);
        assert_eq!(decode(&duplicate), None);
    }
}
