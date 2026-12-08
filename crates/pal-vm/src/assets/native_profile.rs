//! Identify audited native binaries and read capabilities without executing them.
use std::path::Path;

use pal_asset::vfs;
use sha2::{Digest, Sha256};

/// Exact audited PAL/Game pairs, independent of script and export capabilities.
///
/// These variants name the three reviewed releases, not every release of a
/// title or every engine revision with a similar export table.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NativeBuild {
    #[default]
    Unknown,
    Koikake,
    Reference,
    Totsulover,
}

struct BinaryIdentity {
    size: usize,
    sha256: &'static str,
}

struct NativeIdentity {
    build: NativeBuild,
    pal: BinaryIdentity,
    game: BinaryIdentity,
}

// Complete-file hashes from reverse/evidence/native-interface-inventory.json
// and reverse/evidence/totsulover-interface-inventory.json. Both files must
// match the same record: PAL exports alone cannot identify Game VM wrappers.
const NATIVE_IDENTITIES: &[NativeIdentity] = &[
    NativeIdentity {
        build: NativeBuild::Koikake,
        pal: BinaryIdentity {
            size: 1_250_304,
            sha256: "2a43bc4408aff086c18dc73ccd2d35be4f8a56cf8b3e82da7b75f80ffe61625e",
        },
        game: BinaryIdentity {
            size: 773_120,
            sha256: "93f228aa413aece0f047b27ddb1ea26d4e50316304e6c4029eae4a1a844f437b",
        },
    },
    NativeIdentity {
        build: NativeBuild::Reference,
        pal: BinaryIdentity {
            size: 1_233_408,
            sha256: "e676972ddaab2d45fc82210bb89143923f10d1053492a89e50571dbcec54840a",
        },
        game: BinaryIdentity {
            size: 1_053_696,
            sha256: "219395e636f8fb8eb1bc7790345b0de5294671b33f8542edf074b333b0722e8e",
        },
    },
    NativeIdentity {
        build: NativeBuild::Totsulover,
        pal: BinaryIdentity {
            size: 1_282_048,
            sha256: "744219b7c2b2ba80c5bb0440ac556201652ffbcc01d2de1211c4b576ad21db7e",
        },
        game: BinaryIdentity {
            size: 1_152_512,
            sha256: "4778fe70629a7c0ee6cb3caa30ce572cc45440ac392ea998b406ca45ec304483",
        },
    },
];

const PAL_PATHS: &[&str] = &[
    "dll/Pal.dll",
    "dll/PAL.dll",
    "dll/pal.dll",
    "DLL/PAL.DLL",
    "Pal.dll",
    "PAL.dll",
    "pal.dll",
];

const GAME_PATHS: &[&str] = &[
    "koikake.exe",
    "Koikake.exe",
    "KOIKAKE.EXE",
    "Game.exe",
    "game.exe",
    "GAME.EXE",
    "totsulover_try.exe",
    "Totsulover_try.exe",
    "TOTSULOVER_TRY.EXE",
];

pub(crate) fn detect_native_build(root: &Path) -> NativeBuild {
    let pal = identify_candidates(root, PAL_PATHS, |identity| &identity.pal);
    let game = identify_candidates(root, GAME_PATHS, |identity| &identity.game);
    match (pal, game) {
        (Some(pal), Some(game)) if pal == game => pal,
        _ => NativeBuild::Unknown,
    }
}

fn identify_candidates(
    root: &Path,
    names: &[&str],
    binary: fn(&NativeIdentity) -> &BinaryIdentity,
) -> Option<NativeBuild> {
    let mut selected = None;
    for name in names {
        let path = root.join(name);
        if !vfs::is_file(&path) {
            continue;
        }
        let size = vfs::file_len(&path).ok()?;
        // Only read bounded, known candidate sizes. Neither a filename nor a
        // matching size enables a profile without the complete-file digest.
        if !NATIVE_IDENTITIES
            .iter()
            .any(|identity| binary(identity).size == size)
        {
            return None;
        }
        let bytes = vfs::read_range(&path, 0, size).ok()?;
        if bytes.len() != size || vfs::file_len(&path).ok()? != size {
            return None;
        }
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let build = NATIVE_IDENTITIES.iter().find_map(|identity| {
            let expected = binary(identity);
            (expected.size == size && expected.sha256 == digest).then_some(identity.build)
        })?;
        // Ambiguous installations remain unknown, even if one candidate pair
        // matches. Case aliases of the same audited binary are harmless.
        if selected.is_some_and(|previous| previous != build) {
            return None;
        }
        selected = Some(build);
    }
    selected
}

pub(crate) fn has_registered_dispatch_exports(root: &Path) -> bool {
    [
        "dll/Pal.dll",
        "dll/PAL.dll",
        "dll/pal.dll",
        "DLL/PAL.DLL",
        "Pal.dll",
        "PAL.dll",
    ]
    .into_iter()
    .filter_map(|name| vfs::read_all(&root.join(name)).ok())
    .any(|bytes| {
        has_export(&bytes, b"PalSystemPathInit")
            && has_export(&bytes, b"PalGetChangeWindowModeTime")
    })
}

pub(super) fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
    ))
}

pub(super) fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn export_match(bytes: &[u8], requested: &[u8]) -> Option<bool> {
    if bytes.get(..2)? != b"MZ" {
        return Some(false);
    }
    let pe = dword(bytes, 0x3c)? as usize;
    if bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return Some(false);
    }
    let optional = pe.checked_add(24)?;
    if word(bytes, optional)? != 0x10b {
        return Some(false);
    }
    let section_count = word(bytes, pe.checked_add(6)?)? as usize;
    let section_start = optional.checked_add(word(bytes, pe.checked_add(20)?)? as usize)?;
    if section_count > 96 {
        return Some(false);
    }
    let to_file = |rva: u32| -> Option<usize> {
        for index in 0..section_count {
            let section = section_start.checked_add(index.checked_mul(40)?)?;
            let start = dword(bytes, section.checked_add(12)?)?;
            let raw_size = dword(bytes, section.checked_add(16)?)?;
            if let Some(delta) = rva.checked_sub(start) {
                if delta < raw_size {
                    let raw = dword(bytes, section.checked_add(20)?)?;
                    return Some(raw.checked_add(delta)? as usize);
                }
            }
        }
        None
    };
    let directory = to_file(dword(bytes, optional.checked_add(96)?)?)?;
    let count = dword(bytes, directory.checked_add(24)?)? as usize;
    if count > 65536 {
        return Some(false);
    }
    let names = to_file(dword(bytes, directory.checked_add(32)?)?)?;
    for index in 0..count {
        let offset = to_file(dword(bytes, names.checked_add(index.checked_mul(4)?)?)?)?;
        if bytes.get(offset..offset.checked_add(requested.len())?) == Some(requested)
            && bytes.get(offset.checked_add(requested.len())?) == Some(&0)
        {
            return Some(true);
        }
    }
    Some(false)
}

fn has_export(bytes: &[u8], requested: &[u8]) -> bool {
    export_match(bytes, requested).unwrap_or(false)
}

// Resolve code through the PE export directory; an embedded string or byte
// sequence elsewhere in the file cannot select an ABI.
fn export_prefix<'a>(bytes: &'a [u8], name: &[u8], length: usize) -> Option<&'a [u8]> {
    if !has_export(bytes, name) { return None; }
    let pe = dword(bytes, 0x3c)? as usize;
    let optional = pe.checked_add(24)?;
    let sections = word(bytes, pe.checked_add(6)?)? as usize;
    let section_start = optional.checked_add(word(bytes, pe.checked_add(20)?)? as usize)?;
    let to_file = |rva: u32| -> Option<usize> {
        for index in 0..sections {
            let section = section_start.checked_add(index.checked_mul(40)?)?;
            let start = dword(bytes, section.checked_add(12)?)?;
            let raw_size = dword(bytes, section.checked_add(16)?)?;
            if let Some(delta) = rva.checked_sub(start) {
                if delta < raw_size { return Some(dword(bytes, section.checked_add(20)?)?.checked_add(delta)? as usize); }
            }
        }
        None
    };
    let directory = to_file(dword(bytes, optional.checked_add(96)?)?)?;
    let count = dword(bytes, directory.checked_add(24)?)? as usize;
    let names = to_file(dword(bytes, directory.checked_add(32)?)?)?;
    let ordinals = to_file(dword(bytes, directory.checked_add(36)?)?)?;
    let functions = to_file(dword(bytes, directory.checked_add(28)?)?)?;
    let function_count = dword(bytes, directory.checked_add(20)?)? as usize;
    for index in 0..count {
        let text = to_file(dword(bytes, names.checked_add(index.checked_mul(4)?)?)?)?;
        if bytes.get(text..text.checked_add(name.len())?) != Some(name) || bytes.get(text.checked_add(name.len())?) != Some(&0) {continue;}
        let ordinal = word(bytes, ordinals.checked_add(index.checked_mul(2)?)?)? as usize;
        if ordinal >= function_count { return None; }
        let code = to_file(dword(bytes, functions.checked_add(ordinal.checked_mul(4)?)?)?)?;
        return bytes.get(code..code.checked_add(length)?);
    }
    None
}

/// The older video state has no argument-2 flags word. The newer entry point
/// reads `mov dx,[ebp+0xc]` before initializing the same video-state header.
fn video_play_argument_count(bytes: &[u8]) -> Option<usize> {
    let code = export_prefix(bytes, b"PalVideoPlay", 34)?;
    if code[..4] != [0x55,0x8b,0xec,0xa1] {return None;}
    if code[8..12] == [0x66,0x8b,0x55,0x0c] && code[12..16] == [0x53,0x33,0xc9,0x56] {
        return Some(2);
    }
    if code[8..12] == [0x53,0x33,0xc9,0x56] && code[12..18] == [0x8d,0xb0,0x18,0x29,0,0] {
        let lanes = [code[20],code[23],code[26],code[29]];
        if code[18..20] == [0x89,0x4e] && code[21..23] == [0x89,0x4e] &&
           code[24..26] == [0x89,0x4e] && code[27..29] == [0x89,0x4e] &&
           lanes.windows(2).all(|pair| pair[0].checked_add(4) == Some(pair[1])) &&
           code[30..34] == [0x57,0x8b,0x7d,0x08] {return Some(1);}
    }
    None
}

pub(crate) fn movie_play_argument_count_opt(root: &Path) -> Option<usize> {
    let mut selected = None;
    for name in PAL_PATHS {
        let path = root.join(name);
        let Ok(size) = vfs::file_len(&path) else {continue;};
        if size > 16 * 1024 * 1024 {continue;}
        let Ok(bytes) = vfs::read_all(&path) else {continue;};
        if let Some(count) = video_play_argument_count(&bytes) {
            if selected.is_some_and(|previous| previous != count) {return None;}
            selected = Some(count);
        }
    }
    selected
}

pub(crate) fn movie_play_argument_count(root: &Path) -> usize {
    movie_play_argument_count_opt(root).unwrap_or(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video_export_image(prefix: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x800];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x94..0x96].copy_from_slice(&0xe0u16.to_le_bytes());
        bytes[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        for (offset, value) in [(0xf8,0x1000u32),(0x184,0x1000),(0x188,0x600),(0x18c,0x200),
            (0x214,1),(0x218,1),(0x21c,0x1040),(0x220,0x1060),(0x224,0x1050),(0x240,0x1100),(0x260,0x1080)] {
            bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[0x280..0x28d].copy_from_slice(b"PalVideoPlay\0");
        bytes[0x300..0x300+prefix.len()].copy_from_slice(prefix);
        bytes
    }

    #[test]
    fn video_arity_follows_the_exported_state_layout_with_relocated_globals() {
        // Synthetic instructions, with anonymous relocation and state lanes.
        let mut prefix = vec![0x55,0x8b,0xec,0xa1,0x78,0x56,0x34,0x12,0x53,0x33,0xc9,0x56,
            0x8d,0xb0,0x18,0x29,0,0,0x89,0x4e,0x10,0x89,0x4e,0x14,0x89,0x4e,0x18,0x89,0x4e,0x1c,0x57,0x8b,0x7d,0x08];
        let old = video_export_image(&prefix);
        assert_eq!(video_play_argument_count(&old), Some(1));
        prefix[4..8].copy_from_slice(&0x76543210u32.to_le_bytes());
        assert_eq!(video_play_argument_count(&video_export_image(&prefix)), Some(1));
        prefix.splice(8..8,[0x66,0x8b,0x55,0x0c]);
        assert_eq!(video_play_argument_count(&video_export_image(&prefix)), Some(2));
        let mut malformed = old.clone();
        malformed[0x224..0x228].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(video_play_argument_count(&malformed), None);
        let mut unexported = old;
        unexported[0x280] = b'X';
        assert_eq!(video_play_argument_count(&unexported), None);
    }

    #[test]
    fn only_names_reached_through_the_pe_export_directory_match() {
        let mut bytes = vec![0u8; 0x400];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x94..0x96].copy_from_slice(&0xe0u16.to_le_bytes());
        bytes[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        bytes[0xf8..0xfc].copy_from_slice(&0x1000u32.to_le_bytes());
        for (offset, value) in [
            (0x184, 0x1000u32),
            (0x188, 0x200),
            (0x18c, 0x200),
            (0x218, 2),
            (0x220, 0x1040),
            (0x240, 0x1080),
            (0x244, 0x10a0),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[0x280..0x292].copy_from_slice(b"PalSystemPathInit\0");
        bytes[0x2a0..0x2bb].copy_from_slice(b"PalGetChangeWindowModeTime\0");
        assert!(has_export(&bytes, b"PalSystemPathInit"));
        assert!(has_export(&bytes, b"PalGetChangeWindowModeTime"));
        assert!(!has_export(&bytes, b"PalSystemPath"));
        bytes[0x240..0x244].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
        assert!(!has_export(&bytes, b"PalSystemPathInit"));
    }

    #[test]
    fn truncated_pe_does_not_select_a_dispatch_profile() {
        for size in 0..256 {
            let mut bytes = vec![0xff; size];
            if size >= 2 {
                bytes[..2].copy_from_slice(b"MZ");
            }
            assert!(!has_export(&bytes, b"PalSystemPathInit"));
        }
        assert!(!has_export(b"MZPalSystemPathInit\0", b"PalSystemPathInit"));
    }
}
