use encoding_rs::{GBK, SHIFT_JIS};

use crate::error::{AssetError, Result};

const MAX_TABLE_ENTRIES: usize = 65_536;

/// Shift-JIS-indexed double-byte remapping table used by SoftPAL localization
/// overlays (`CHS.TBL`).
///
/// Each 16-bit little-endian entry maps a Shift-JIS double-byte code to a
/// big-endian GBK code (`>= 0x0100`). Entries that are zero or below `0x0100`
/// (such as generator placeholders `0x003F` or `0x000A` for symbols absent
/// from GBK) retain their original Shift-JIS decoding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodepageMap {
    entries: Vec<u16>,
}

impl CodepageMap {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() || bytes.len() % 2 != 0 || bytes.len() > MAX_TABLE_ENTRIES * 2 {
            return Err(AssetError::Vfs {
                path: "CHS.TBL".into(),
                reason: format!("invalid codepage map length: {} bytes", bytes.len()),
            });
        }
        let entries = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        Ok(Self { entries })
    }

    pub fn lookup(&self, code: u16) -> u16 {
        self.entries.get(usize::from(code)).copied().unwrap_or(0)
    }

    /// Decode a Shift-JIS-framed byte string through the remapping table into
    /// Unicode, preserving unmapped Japanese kana and symbols.
    pub fn decode(&self, bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len());
        let mut index = 0usize;
        while index < bytes.len() {
            let lead = bytes[index];
            if is_sjis_lead(lead) && index + 1 < bytes.len() {
                let trail = bytes[index + 1];
                let code = (u16::from(lead) << 8) | u16::from(trail);
                let mapped = self.lookup(code);
                if mapped >= 0x0100 {
                    let gbk_pair = [(mapped >> 8) as u8, (mapped & 0xFF) as u8];
                    let (decoded, _, had_errors) = GBK.decode(&gbk_pair);
                    if !had_errors {
                        out.push_str(&decoded);
                        index += 2;
                        continue;
                    }
                }
                let (decoded, _, _) = SHIFT_JIS.decode(&bytes[index..index + 2]);
                out.push_str(&decoded);
                index += 2;
            } else if lead < 0x80 {
                out.push(char::from(lead));
                index += 1;
            } else {
                let (decoded, _, _) = SHIFT_JIS.decode(&bytes[index..index + 1]);
                out.push_str(&decoded);
                index += 1;
            }
        }
        out
    }
}

fn is_sjis_lead(byte: u8) -> bool {
    matches!(byte, 0x81..=0x9F | 0xE0..=0xFC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_gbk_entries_and_preserves_unmapped_sjis_and_low_placeholders() {
        let mut raw = vec![0u8; 0xF000 * 2];
        let mut put = |sjis: u16, val: u16| {
            let off = usize::from(sjis) * 2;
            raw[off..off + 2].copy_from_slice(&val.to_le_bytes());
        };
        // Map SJIS 0x889F -> GBK 0xC4E3 (U+4F60), 0x88A0 -> GBK 0xBAC3 (U+597D),
        // and extended trail byte 0x8C7F -> GBK 0xD1A7 (U+5B66).
        put(0x889F, 0xC4E3);
        put(0x88A0, 0xBAC3);
        put(0x8C7F, 0xD1A7);
        // Low-value generator placeholders must keep the original Shift-JIS symbol.
        put(0x81F4, 0x003F); // U+266A
        put(0x8142, 0x000A); // U+3002

        let map = CodepageMap::parse(&raw).expect("valid table");
        // Mix ASCII, mapped GBK kanji, extended trail byte, unmapped SJIS hiragana (U+3042 = 0x82A0), and symbols.
        let sample = [
            b'H', b'i', 0x88, 0x9F, 0x88, 0xA0, 0x8C, 0x7F, 0x82, 0xA0, 0x81, 0xF4, 0x81, 0x42,
        ];
        assert_eq!(
            map.decode(&sample),
            "Hi\u{4F60}\u{597D}\u{5B66}\u{3042}\u{266A}\u{3002}"
        );
    }

    #[test]
    fn rejects_empty_odd_or_oversized_tables() {
        assert!(CodepageMap::parse(&[]).is_err());
        assert!(CodepageMap::parse(&[0, 1, 2]).is_err());
        assert!(CodepageMap::parse(&vec![0u8; (MAX_TABLE_ENTRIES + 1) * 2]).is_err());
    }
}
