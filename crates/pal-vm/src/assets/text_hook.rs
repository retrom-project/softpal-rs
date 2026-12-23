use std::collections::HashMap;

use anyhow::ensure;

pub const TEXT_HOOK_MAGIC: &[u8; 8] = b"RTXTTHK1";
pub const TEXT_HOOK_VERSION: u32 = 1;
pub const TEXT_HOOK_FLAG_FONT_PRIORITY: u32 = 1 << 0;

const MAX_TEXT_HOOK_BYTES: usize = 64 * 1024 * 1024;
const MAX_SECTION_ENTRIES: usize = 2_000_000;
const MAX_STRING_BYTES: usize = 1_048_576;

/// Engine-agnostic zero-latency text hook dictionary (`RTXTTHK1`) loaded into the core.
///
/// Entries are looked up by bound `TEXT.DAT` record offset first (unambiguous
/// per-occurrence match) and fall back to exact/speaker UTF-8 string lookup so
/// dynamic or non-record display strings can also be intercepted without any
/// synchronous host callback.
#[derive(Clone, Debug, Default)]
pub struct TextHook {
    active: bool,
    font_priority: bool,
    speakers: HashMap<String, String>,
    by_record_id: HashMap<u32, String>,
    by_offset: HashMap<usize, String>,
    by_text: HashMap<String, String>,
}

impl TextHook {
    pub fn parse(bytes: &[u8]) -> anyhow::Result<Self> {
        ensure!(
            bytes.len() >= 28 && bytes.len() <= MAX_TEXT_HOOK_BYTES,
            "RTXTTHK1 payload size {} is out of bounds",
            bytes.len()
        );
        ensure!(&bytes[..8] == TEXT_HOOK_MAGIC, "RTXTTHK1 has invalid magic");
        let version = u32::from_le_bytes(bytes[8..12].try_into().expect("4-byte version"));
        ensure!(
            version == TEXT_HOOK_VERSION,
            "RTXTTHK1 unsupported version {version}"
        );
        let flags = u32::from_le_bytes(bytes[12..16].try_into().expect("4-byte flags"));
        let font_priority = (flags & TEXT_HOOK_FLAG_FONT_PRIORITY) != 0;

        let mut pos = 16usize;
        let speakers = read_section(bytes, &mut pos, "speakers")?;
        let by_id = read_section(bytes, &mut pos, "by_id")?;
        let by_text = read_section(bytes, &mut pos, "by_text")?;
        ensure!(
            pos == bytes.len(),
            "RTXTTHK1 has {} trailing bytes",
            bytes.len() - pos
        );

        let mut by_record_id = HashMap::new();
        for (key, value) in &by_id {
            if let Ok(record_id) = key.parse::<u32>() {
                by_record_id.entry(record_id).or_insert_with(|| value.clone());
            }
        }
        let active = !speakers.is_empty() || !by_record_id.is_empty() || !by_text.is_empty();
        Ok(Self {
            active,
            font_priority,
            speakers,
            by_record_id,
            by_offset: HashMap::new(),
            by_text,
        })
    }

    /// Indexes `TEXT.DAT` record offsets once so record-ID lookups are exact,
    /// O(1), and immune to accidental collisions with non-record offsets.
    pub fn bind_text_dat(&mut self, text_dat_bytes: &[u8], multilingual: bool) {
        self.by_offset.clear();
        if self.by_record_id.is_empty()
            || text_dat_bytes.len() < 0x10
            || !(text_dat_bytes.starts_with(b"$TEXT_LIST__")
                || text_dat_bytes.starts_with(b"_TEXT_LIST__"))
        {
            return;
        }
        let mut pos = 0x10usize;
        while pos + 4 < text_dat_bytes.len() {
            let record_id =
                u32::from_le_bytes(text_dat_bytes[pos..pos + 4].try_into().expect("4-byte id"));
            let start = pos + 4;
            let next_pos = if multilingual {
                match utf16_nul_offset(&text_dat_bytes[start..]) {
                    Some(rel) => start + rel + 2,
                    None => break,
                }
            } else {
                match text_dat_bytes[start..].iter().position(|&byte| byte == 0) {
                    Some(rel) => start + rel + 1,
                    None => break,
                }
            };
            if let Some(translated) = self.by_record_id.get(&record_id) {
                self.by_offset.entry(pos).or_insert_with(|| translated.clone());
            }
            pos = next_pos;
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn font_priority(&self) -> bool {
        self.font_priority
    }

    pub fn resolve_offset(&self, offset: usize) -> Option<&str> {
        if !self.active {
            return None;
        }
        self.by_offset.get(&offset).map(String::as_str)
    }

    pub fn resolve_text(&self, text: &str) -> Option<String> {
        if !self.active {
            return None;
        }
        if let Some(mapped) = self.by_text.get(text) {
            return Some(mapped.clone());
        }
        if let Some(mapped) = self.speakers.get(text) {
            return Some(mapped.clone());
        }
        let trimmed = text.trim();
        if let Some(inner) = trimmed
            .strip_prefix('\u{3010}')
            .and_then(|rest| rest.strip_suffix('\u{3011}'))
        {
            if let Some(mapped) = self.speakers.get(inner) {
                return Some(format!("\u{3010}{mapped}\u{3011}"));
            }
        }
        if trimmed != text {
            if let Some(mapped) = self.by_text.get(trimmed) {
                return Some(mapped.clone());
            }
            if let Some(mapped) = self.speakers.get(trimmed) {
                return Some(mapped.clone());
            }
        }
        None
    }
}

fn utf16_nul_offset(bytes: &[u8]) -> Option<usize> {
    let mut pos = 0usize;
    while pos + 2 <= bytes.len() {
        if bytes[pos] == 0 && bytes[pos + 1] == 0 {
            return Some(pos);
        }
        pos += 2;
    }
    None
}

fn read_section(
    bytes: &[u8],
    pos: &mut usize,
    label: &str,
) -> anyhow::Result<HashMap<String, String>> {
    ensure!(
        *pos + 4 <= bytes.len(),
        "RTXTTHK1 truncated reading {label} count"
    );
    let count = u32::from_le_bytes(bytes[*pos..*pos + 4].try_into().expect("4-byte count")) as usize;
    *pos += 4;
    ensure!(
        count <= MAX_SECTION_ENTRIES,
        "RTXTTHK1 {label} entry count {count} exceeds limit"
    );
    let mut map = HashMap::with_capacity(count);
    for index in 0..count {
        let key = read_utf8_string(bytes, pos, label, index)?;
        let value = read_utf8_string(bytes, pos, label, index)?;
        map.insert(key, value);
    }
    Ok(map)
}

fn read_utf8_string(
    bytes: &[u8],
    pos: &mut usize,
    label: &str,
    index: usize,
) -> anyhow::Result<String> {
    ensure!(
        *pos + 4 <= bytes.len(),
        "RTXTTHK1 truncated reading {label}[{index}] length"
    );
    let len = u32::from_le_bytes(bytes[*pos..*pos + 4].try_into().expect("4-byte len")) as usize;
    *pos += 4;
    ensure!(
        len <= MAX_STRING_BYTES,
        "RTXTTHK1 {label}[{index}] exceeds string byte limit"
    );
    let end = pos
        .checked_add(len)
        .ok_or_else(|| anyhow::anyhow!("RTXTTHK1 offset overflow in {label}[{index}]"))?;
    ensure!(
        end <= bytes.len(),
        "RTXTTHK1 {label}[{index}] extends past payload end"
    );
    let text = std::str::from_utf8(&bytes[*pos..end])
        .map_err(|err| anyhow::anyhow!("RTXTTHK1 {label}[{index}] is invalid UTF-8: {err}"))?;
    *pos = end;
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn encode_text_hook(
        font_priority: bool,
        speakers: &[(&str, &str)],
        by_id: &[(&str, &str)],
        by_text: &[(&str, &str)],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(TEXT_HOOK_MAGIC);
        out.extend_from_slice(&TEXT_HOOK_VERSION.to_le_bytes());
        let flags = if font_priority {
            TEXT_HOOK_FLAG_FONT_PRIORITY
        } else {
            0
        };
        out.extend_from_slice(&flags.to_le_bytes());
        for section in [speakers, by_id, by_text] {
            out.extend_from_slice(&(section.len() as u32).to_le_bytes());
            for &(key, val) in section {
                out.extend_from_slice(&(key.len() as u32).to_le_bytes());
                out.extend_from_slice(key.as_bytes());
                out.extend_from_slice(&(val.len() as u32).to_le_bytes());
                out.extend_from_slice(val.as_bytes());
            }
        }
        out
    }

    #[test]
    fn parses_binds_and_resolves_rtxtthk1_entries() {
        let mut text_dat = Vec::new();
        text_dat.extend_from_slice(b"$TEXT_LIST__");
        text_dat.extend_from_slice(&2u32.to_le_bytes());
        let first_offset = text_dat.len();
        text_dat.extend_from_slice(&5u32.to_le_bytes());
        text_dat.extend_from_slice(&[0x82, 0xA0, 0x00]); // SJIS U+3042
        let second_offset = text_dat.len();
        text_dat.extend_from_slice(&6u32.to_le_bytes());
        text_dat.extend_from_slice(b"hello\0");

        let payload = encode_text_hook(
            true,
            &[("Alice", "\u{7231}\u{4E3D}\u{4E1D}")],
            &[("5", "\u{4F60}\u{597D}")],
            &[("hello", "\u{4E16}\u{754C}")],
        );
        let mut hook = TextHook::parse(&payload).expect("valid RTXTTHK1");
        assert!(hook.is_active());
        assert!(hook.font_priority());
        hook.bind_text_dat(&text_dat, false);

        assert_eq!(hook.resolve_offset(first_offset), Some("\u{4F60}\u{597D}"));
        assert_eq!(hook.resolve_offset(second_offset), None);
        assert_eq!(
            hook.resolve_text("hello").as_deref(),
            Some("\u{4E16}\u{754C}")
        );
        assert_eq!(
            hook.resolve_text("\u{3010}Alice\u{3011}").as_deref(),
            Some("\u{3010}\u{7231}\u{4E3D}\u{4E1D}\u{3011}")
        );
        assert_eq!(hook.resolve_text("untouched"), None);
    }

    #[test]
    fn rejects_invalid_rtxtthk1_payloads() {
        assert!(TextHook::parse(b"BADMAGIC").is_err());

        let mut wrong_version = encode_text_hook(true, &[], &[], &[]);
        wrong_version[8..12].copy_from_slice(&2u32.to_le_bytes());
        assert!(TextHook::parse(&wrong_version).is_err());

        let mut trailing = encode_text_hook(false, &[], &[], &[]);
        trailing.push(0);
        assert!(TextHook::parse(&trailing).is_err());

        let empty = encode_text_hook(false, &[], &[], &[]);
        let parsed = TextHook::parse(&empty).expect("empty valid table");
        assert!(!parsed.is_active());
        assert!(!parsed.font_priority());
    }
}
