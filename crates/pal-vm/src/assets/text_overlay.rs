use std::collections::HashMap;

use anyhow::{bail, ensure};
use pal_asset::{CodepageMap, LoadedAsset, ResourceManager};

pub const TEXT_OVERRIDE_MAGIC: &[u8; 8] = b"PALTXOV1";
const MAX_OVERRIDE_BYTES: usize = 64 * 1024 * 1024;
const MAX_OVERRIDE_COUNT: usize = 2_000_000;
const MAX_STRING_BYTES: usize = 1_048_576;

/// Active overlay-only text translation resources (`CHS.TBL` and/or `TEXT_OVERRIDE.BIN`).
///
/// Only loaded when `ResourceManager::has_overlays()` is true so unpatched
/// launches never read patch metadata or change original string decoding.
#[derive(Clone, Debug, Default)]
pub struct TextOverlay {
    codepage_map: Option<CodepageMap>,
    overrides: HashMap<usize, String>,
    fallback_base_sjis: bool,
}

impl TextOverlay {
    pub fn load(
        resource_manager: &mut ResourceManager,
        text_dat: &LoadedAsset,
    ) -> anyhow::Result<Self> {
        if !resource_manager.has_overlays() {
            return Ok(Self::default());
        }
        let text_from_overlay = resource_manager.is_from_overlay(&text_dat.source);
        let codepage_map = if text_from_overlay {
            match resource_manager.open_overlay_only("CHS.TBL")? {
                Some(asset) => Some(CodepageMap::parse(&asset.bytes)?),
                None => None,
            }
        } else {
            None
        };
        let overrides = match resource_manager.open_overlay_only("TEXT_OVERRIDE.BIN")? {
            Some(asset) => parse_text_overrides(&asset.bytes, &text_dat.bytes)?,
            None => HashMap::new(),
        };
        let fallback_base_sjis = !text_from_overlay && !overrides.is_empty();
        Ok(Self {
            codepage_map,
            overrides,
            fallback_base_sjis,
        })
    }

    pub fn is_active(&self) -> bool {
        self.codepage_map.is_some() || !self.overrides.is_empty()
    }

    /// True when `TEXT.DAT` itself came from the original Japanese archive while
    /// an active overlay supplies `TEXT_OVERRIDE.BIN` overrides for translated rows.
    /// Untranslated rows still live in the original Shift-JIS table.
    pub fn fallback_base_sjis(&self) -> bool {
        self.fallback_base_sjis
    }

    /// Decodes a raw byte slice through the active overlay `CodepageMap`
    /// (`CHS.TBL`), if one is loaded.
    pub fn decode_codepage_bytes(&self, bytes: &[u8]) -> Option<String> {
        self.codepage_map.as_ref().map(|map| map.decode(bytes))
    }

    pub fn resolve(&self, offset: usize, text_dat_bytes: &[u8]) -> Option<String> {
        if let Some(value) = self.overrides.get(&offset) {
            return Some(value.clone());
        }
        if let Some(map) = &self.codepage_map {
            if offset < 0x10 {
                return None;
            }
            let start = offset.checked_add(4)?;
            if start >= text_dat_bytes.len() {
                return None;
            }
            let end = text_dat_bytes[start..]
                .iter()
                .position(|&byte| byte == 0)
                .map(|rel| start + rel)
                .unwrap_or(text_dat_bytes.len());
            return Some(map.decode(&text_dat_bytes[start..end]));
        }
        None
    }
}

fn index_text_dat_records(bytes: &[u8]) -> anyhow::Result<HashMap<u32, usize>> {
    ensure!(
        bytes.len() >= 0x10
            && (bytes.starts_with(b"$TEXT_LIST__") || bytes.starts_with(b"_TEXT_LIST__")),
        "TEXT.DAT does not have a valid SoftPAL text list header"
    );
    let mut map = HashMap::new();
    let mut pos = 0x10usize;
    while pos + 4 < bytes.len() {
        let id = u32::from_le_bytes(bytes[pos..pos + 4].try_into().expect("4-byte id"));
        let start = pos + 4;
        let Some(rel_nul) = bytes[start..].iter().position(|&byte| byte == 0) else {
            break;
        };
        map.entry(id).or_insert(pos);
        pos = start + rel_nul + 1;
    }
    Ok(map)
}

pub fn parse_text_overrides(
    bytes: &[u8],
    text_dat_bytes: &[u8],
) -> anyhow::Result<HashMap<usize, String>> {
    ensure!(
        bytes.len() >= 12 && bytes.len() <= MAX_OVERRIDE_BYTES,
        "TEXT_OVERRIDE.BIN size {} is out of bounds",
        bytes.len()
    );
    ensure!(
        &bytes[..8] == TEXT_OVERRIDE_MAGIC,
        "TEXT_OVERRIDE.BIN has invalid magic"
    );
    let count = u32::from_le_bytes(bytes[8..12].try_into().expect("4-byte count")) as usize;
    ensure!(
        count <= MAX_OVERRIDE_COUNT,
        "TEXT_OVERRIDE.BIN entry count {count} exceeds limit"
    );

    let id_to_offset = index_text_dat_records(text_dat_bytes)?;
    let mut overrides = HashMap::with_capacity(count);
    let mut pos = 12usize;

    for index in 0..count {
        ensure!(
            pos + 8 <= bytes.len(),
            "TEXT_OVERRIDE.BIN truncated at entry {index}"
        );
        let record_id = u32::from_le_bytes(bytes[pos..pos + 4].try_into().expect("4-byte id"));
        let byte_len =
            u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().expect("4-byte len")) as usize;
        pos += 8;
        ensure!(
            byte_len <= MAX_STRING_BYTES,
            "TEXT_OVERRIDE.BIN entry {index} exceeds string size limit"
        );
        let end = pos
            .checked_add(byte_len)
            .ok_or_else(|| anyhow::anyhow!("TEXT_OVERRIDE.BIN offset overflow"))?;
        ensure!(
            end <= bytes.len(),
            "TEXT_OVERRIDE.BIN entry {index} extends past end of file"
        );
        let text = std::str::from_utf8(&bytes[pos..end])
            .map_err(|err| anyhow::anyhow!("TEXT_OVERRIDE.BIN entry {index} is invalid UTF-8: {err}"))?;
        pos = end;

        let Some(&offset) = id_to_offset.get(&record_id) else {
            bail!("TEXT_OVERRIDE.BIN references unknown TEXT.DAT record id {record_id}");
        };
        ensure!(
            overrides.insert(offset, text.to_owned()).is_none(),
            "TEXT_OVERRIDE.BIN contains duplicate record id {record_id}"
        );
    }

    ensure!(
        pos == bytes.len(),
        "TEXT_OVERRIDE.BIN has {} trailing bytes",
        bytes.len() - pos
    );
    Ok(overrides)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pal_asset::Nls;

    fn sample_text_dat() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"$TEXT_LIST__");
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0x82, 0xA0, 0x00]); // Shift-JIS U+3042
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(b"world\0");
        bytes
    }

    fn encode_overrides(entries: &[(u32, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(TEXT_OVERRIDE_MAGIC);
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for &(id, text) in entries {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        out
    }

    #[test]
    fn parses_and_resolves_text_override_bin() {
        let text_dat = sample_text_dat();
        let bin = encode_overrides(&[(0, "\u{4F60}\u{597D}")]);
        let overrides = parse_text_overrides(&bin, &text_dat).expect("valid overrides");
        assert_eq!(overrides.get(&0x10).map(String::as_str), Some("\u{4F60}\u{597D}"));
        assert_eq!(overrides.get(&0x17), None);
    }

    #[test]
    fn rejects_corrupt_unknown_or_duplicate_text_overrides() {
        let text_dat = sample_text_dat();
        assert!(parse_text_overrides(b"BADMAGIC\0\0\0\0", &text_dat).is_err());

        let unknown = encode_overrides(&[(99, "nope")]);
        assert!(parse_text_overrides(&unknown, &text_dat).is_err());

        let duplicate = encode_overrides(&[(0, "a"), (0, "b")]);
        assert!(parse_text_overrides(&duplicate, &text_dat).is_err());

        let mut trailing = encode_overrides(&[(1, "ok")]);
        trailing.push(0);
        assert!(parse_text_overrides(&trailing, &text_dat).is_err());

        let mut bad_utf8 = Vec::new();
        bad_utf8.extend_from_slice(TEXT_OVERRIDE_MAGIC);
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        bad_utf8.extend_from_slice(&0u32.to_le_bytes());
        bad_utf8.extend_from_slice(&2u32.to_le_bytes());
        bad_utf8.extend_from_slice(&[0xFF, 0xFE]);
        assert!(parse_text_overrides(&bad_utf8, &text_dat).is_err());
    }

    #[test]
    fn overlay_stays_inactive_when_manager_has_no_overlay_roots() {
        let dir = std::env::temp_dir().join(format!("pal-vm-text-overlay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let patch_root = dir.join(".retrom/patches/cn");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(&patch_root).unwrap();
        let text_dat = sample_text_dat();
        std::fs::write(dir.join("data/archive.dat"), b"movie").unwrap();
        std::fs::write(dir.join("data/Text.dat"), &text_dat).unwrap();
        std::fs::write(patch_root.join("TEXT_OVERRIDE.BIN"), encode_overrides(&[(0, "CN")])).unwrap();

        let mut base = ResourceManager::bootstrap(&dir, Nls::ShiftJis).unwrap();
        let loaded_base = base.open_decrypting("Text.dat").unwrap();
        let base_overlay = TextOverlay::load(&mut base, &loaded_base).unwrap();
        assert!(!base_overlay.is_active());
        assert!(!base_overlay.fallback_base_sjis());

        let mut patched = ResourceManager::bootstrap_with_overlays(
            &dir,
            Nls::Utf8,
            None,
            false,
            std::slice::from_ref(&patch_root),
        )
        .unwrap();
        let loaded_patched = patched.open_decrypting("Text.dat").unwrap();
        let patched_overlay = TextOverlay::load(&mut patched, &loaded_patched).unwrap();
        assert!(patched_overlay.is_active());
        assert!(patched_overlay.fallback_base_sjis());
        assert_eq!(
            patched_overlay.resolve(0x10, &loaded_patched.bytes).as_deref(),
            Some("CN")
        );
        assert_eq!(patched_overlay.resolve(0x17, &loaded_patched.bytes), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codepage_map_overlay_ignores_header_offsets_and_only_activates_on_overlay_text() {
        let dir = std::env::temp_dir().join(format!(
            "pal-vm-chs-overlay-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let patch_root = dir.join(".retrom/patches/cn");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(&patch_root).unwrap();
        let text_dat = sample_text_dat();
        let mut tbl = vec![0u8; 0xF000 * 2];
        let off = usize::from(0x82A0u16) * 2;
        tbl[off..off + 2].copy_from_slice(&0xC4E3u16.to_le_bytes());
        std::fs::write(dir.join("data/archive.dat"), b"movie").unwrap();
        std::fs::write(dir.join("data/Text.dat"), &text_dat).unwrap();
        std::fs::write(patch_root.join("CHS.TBL"), &tbl).unwrap();

        // Without overlay TEXT.DAT, CHS.TBL stays inactive.
        let mut base_text_mgr = ResourceManager::bootstrap_with_overlays(
            &dir,
            Nls::Utf8,
            None,
            false,
            std::slice::from_ref(&patch_root),
        )
        .unwrap();
        let loaded_base = base_text_mgr.open_decrypting("Text.dat").unwrap();
        let inactive = TextOverlay::load(&mut base_text_mgr, &loaded_base).unwrap();
        assert!(!inactive.is_active());

        // With overlay TEXT.DAT, CHS.TBL decodes record offsets >= 0x10 and rejects header offsets.
        std::fs::write(patch_root.join("TEXT.DAT"), &text_dat).unwrap();
        let mut patched = ResourceManager::bootstrap_with_overlays(
            &dir,
            Nls::Utf8,
            None,
            false,
            std::slice::from_ref(&patch_root),
        )
        .unwrap();
        let loaded_patched = patched.open_decrypting("Text.dat").unwrap();
        let overlay = TextOverlay::load(&mut patched, &loaded_patched).unwrap();
        assert!(overlay.is_active());
        assert_eq!(overlay.resolve(0, &loaded_patched.bytes), None);
        assert_eq!(overlay.resolve(0x0C, &loaded_patched.bytes), None);
        assert_eq!(
            overlay.resolve(0x10, &loaded_patched.bytes).as_deref(),
            Some("\u{4F60}")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
