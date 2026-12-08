//! Select the title wrapper's VM operand contract from native PE code.
use super::native_profile::{dword, word};
use pal_asset::vfs;
use std::path::Path;

pub(super) fn argument_count_opt(root: &Path) -> Option<usize> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return None;
    };
    let mut selected = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        {
            continue;
        }
        let Ok(size) = vfs::file_len(&path) else {
            continue;
        };
        if size > 64 * 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = vfs::read_all(&path) else {
            continue;
        };
        if let Some(count) = title_wrapper_arity(&bytes) {
            if selected.is_some_and(|previous| previous != count) {
                return None;
            }
            selected = Some(count);
        }
    }
    selected
}

pub(super) fn argument_count(root: &Path) -> usize {
    argument_count_opt(root).unwrap_or(2)
}

struct Section {
    address: u32,
    file: usize,
    size: usize,
    executable: bool,
}
struct Pe<'a> {
    bytes: &'a [u8],
    base: u32,
    sections: Vec<Section>,
}

impl<'a> Pe<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        if bytes.get(..2)? != b"MZ" {
            return None;
        }
        let header = dword(bytes, 0x3c)? as usize;
        if bytes.get(header..header.checked_add(4)?)? != b"PE\0\0"
            || word(bytes, header.checked_add(4)?)? != 0x14c
        {
            return None;
        }
        let optional = header.checked_add(24)?;
        if word(bytes, optional)? != 0x10b {
            return None;
        }
        let base = dword(bytes, optional.checked_add(28)?)?;
        let count = usize::from(word(bytes, header.checked_add(6)?)?);
        if count == 0 || count > 96 {
            return None;
        }
        let table = optional.checked_add(usize::from(word(bytes, header.checked_add(20)?)?))?;
        let mut sections = Vec::new();
        for index in 0..count {
            let row = table.checked_add(index.checked_mul(40)?)?;
            let file = dword(bytes, row.checked_add(20)?)? as usize;
            let size = dword(bytes, row.checked_add(16)?)? as usize;
            bytes.get(file..file.checked_add(size)?)?;
            sections.push(Section {
                address: base.checked_add(dword(bytes, row.checked_add(12)?)?)?,
                file,
                size,
                executable: dword(bytes, row.checked_add(36)?)? & 0x2000_0000 != 0,
            });
        }
        Some(Self {
            bytes,
            base,
            sections,
        })
    }

    fn at(&self, address: u32, length: usize, executable: bool) -> Option<&'a [u8]> {
        address.checked_sub(self.base)?;
        self.sections.iter().find_map(|section| {
            if executable && !section.executable {
                return None;
            }
            let delta = address.checked_sub(section.address)? as usize;
            if delta.checked_add(length)? > section.size {
                return None;
            }
            let offset = section.file.checked_add(delta)?;
            self.bytes.get(offset..offset.checked_add(length)?)
        })
    }
}

// The native opcode-23 dispatcher resolves high16 through the category table,
// then low16 through that category's handler table. Relocations are read from
// the instruction, never from a game-specific address or an embedded string.
const DISPATCH_PREFIX: &[u8] = &[0x0f, 0xb7, 0x4d, 0xf8, 0x8b, 0x14, 0x8d];
const DISPATCH_SUFFIX: &[u8] = &[
    0x89, 0x55, 0xf4, 0x83, 0x7d, 0xf4, 0, 0x74, 0x17, 0x8b, 0x45, 8, 0x50, 0x0f, 0xb7, 0x4d, 0xf0,
    0x8b, 0x55, 0xf4, 0x8b, 4, 0x8a, 0xff, 0xd0,
];

fn title_wrapper_arity(bytes: &[u8]) -> Option<usize> {
    let pe = Pe::parse(bytes)?;
    let length = DISPATCH_PREFIX.len() + 4 + DISPATCH_SUFFIX.len();
    let mut selected = None;
    for section in pe.sections.iter().filter(|section| section.executable) {
        for code in bytes
            .get(section.file..section.file.checked_add(section.size)?)?
            .windows(length)
        {
            if !code.starts_with(DISPATCH_PREFIX) || &code[11..] != DISPATCH_SUFFIX {
                continue;
            }
            let categories = dword(code, 7)?;
            let category = dword(pe.at(categories, 16 * 4, false)?, 15 * 4)?;
            let handler = dword(pe.at(category, 3 * 4, false)?, 2 * 4)?;
            let count = if single_title_wrapper(&pe, handler) {
                1
            } else {
                2
            };
            if selected.is_some_and(|previous| previous != count) {
                return None;
            }
            selected = Some(count);
        }
    }
    selected
}

fn single_title_wrapper(pe: &Pe<'_>, handler: u32) -> bool {
    let Some(code) = pe.at(handler, 55, true) else {
        return false;
    };
    if code[..10] != [0x55, 0x8b, 0xec, 0x81, 0xec, 0x18, 3, 0, 0, 0xa1]
        || code[14..24] != [0x33, 0xc5, 0x89, 0x45, 0xf8, 0x8b, 0x45, 8, 0x50, 0xe8]
        || code[28..36] != [0x83, 0xc4, 4, 0x89, 0x45, 0xfc, 0xff, 0x15]
        || code[40..44] != [0x85, 0xc0, 0x0f, 0x84]
        || code[48..55] != [0x81, 0x7d, 0xfc, 0xff, 0xff, 0xff, 0x0f]
    {
        return false;
    }
    let displacement = i32::from_le_bytes(code[24..28].try_into().unwrap());
    let Some(pop) = handler
        .checked_add(28)
        .and_then(|next| next.checked_add_signed(displacement))
        .and_then(|address| pe.at(address, 17, true))
    else {
        return false;
    };
    // The linked helper loads the VM stack top and decrements it, rather than
    // merely resembling an arbitrary one-argument C function.
    pop[..9] == [0x55, 0x8b, 0xec, 0x51, 0x8b, 0x45, 8, 0x8b, 0x88]
        && pop[13..17] == [0x83, 0xe9, 1, 0x79]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(base: u32) -> Vec<u8> {
        let mut bytes = vec![0; 0xc00];
        bytes[..2].copy_from_slice(b"MZ");
        let put = |bytes: &mut [u8], offset, value: u32| {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes())
        };
        put(&mut bytes, 0x3c, 0x80);
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        for (offset, value) in [(0x84, 0x14cu16), (0x86, 2), (0x94, 0xe0), (0x98, 0x10b)] {
            bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        put(&mut bytes, 0xb4, base);
        for (row, address, file, flags) in [
            (0x178, 0x1000, 0x400, 0x6000_0020),
            (0x1a0, 0x2000, 0x800, 0x4000_0040),
        ] {
            put(&mut bytes, row + 12, address);
            put(&mut bytes, row + 16, 0x400);
            put(&mut bytes, row + 20, file);
            put(&mut bytes, row + 36, flags);
        }
        bytes[0x400..0x407].copy_from_slice(DISPATCH_PREFIX);
        put(&mut bytes, 0x407, base + 0x2000);
        bytes[0x40b..0x40b + DISPATCH_SUFFIX.len()].copy_from_slice(DISPATCH_SUFFIX);
        put(&mut bytes, 0x83c, base + 0x2100);
        put(&mut bytes, 0x908, base + 0x1100);
        for (offset, code) in [
            (
                0x500,
                &[0x55, 0x8b, 0xec, 0x81, 0xec, 0x18, 3, 0, 0, 0xa1][..],
            ),
            (
                0x50e,
                &[0x33, 0xc5, 0x89, 0x45, 0xf8, 0x8b, 0x45, 8, 0x50, 0xe8][..],
            ),
            (0x51c, &[0x83, 0xc4, 4, 0x89, 0x45, 0xfc, 0xff, 0x15][..]),
            (0x528, &[0x85, 0xc0, 0x0f, 0x84][..]),
            (0x530, &[0x81, 0x7d, 0xfc, 0xff, 0xff, 0xff, 0x0f][..]),
            (
                0x600,
                &[0x55, 0x8b, 0xec, 0x51, 0x8b, 0x45, 8, 0x8b, 0x88][..],
            ),
            (0x60d, &[0x83, 0xe9, 1, 0x79][..]),
        ] {
            bytes[offset..offset + code.len()].copy_from_slice(code);
        }
        put(&mut bytes, 0x518, 0xe4); // linked VM pop at handler+0x100
        bytes
    }

    #[test]
    fn follows_dispatch_tables_and_vm_pop_structure_without_binary_identity() {
        for base in [0x400000, 0x620000] {
            let bytes = image(base);
            assert_eq!(title_wrapper_arity(&bytes), Some(1));
            let mut two_or_unknown = bytes.clone();
            two_or_unknown[0x50e] = 0x90;
            assert_eq!(title_wrapper_arity(&two_or_unknown), Some(2));
            let mut unlinked = bytes.clone();
            unlinked[0x400] = 0x90;
            assert_eq!(title_wrapper_arity(&unlinked), None);
            let mut decoy = bytes.clone();
            decoy[0x19c..0x1a0].copy_from_slice(&0x4000_0040u32.to_le_bytes());
            assert_eq!(
                title_wrapper_arity(&decoy),
                None,
                "data bytes cannot select an ABI"
            );
            let mut corrupt = bytes.clone();
            corrupt[0x908..0x90c].copy_from_slice(&u32::MAX.to_le_bytes());
            assert_eq!(title_wrapper_arity(&corrupt), Some(2));
            for length in [0, 64, 128, 256, 512] {
                assert_eq!(title_wrapper_arity(&bytes[..length]), None);
            }
        }
    }
}
