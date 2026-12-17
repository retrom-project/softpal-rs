use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use crate::archive_dat::{parse_archive_dat_paths, parse_archive_dat_profile};
use crate::decrypt::decrypt_pal_dollar_file;
use crate::error::{AssetError, Result};
use crate::key::{make_pac_key, PacKey};
use crate::nls::Nls;
use crate::pac::PacArchive;
use crate::vfs;

#[derive(Clone, Debug)]
pub enum AssetSource {
    Loose { path: PathBuf },
    Pac { pac_path: PathBuf, key: PacKey },
}

#[derive(Clone, Debug)]
pub struct LoadedAsset {
    pub name: String,
    pub bytes: Vec<u8>,
    pub source: AssetSource,
}

#[derive(Debug)]
pub struct ResourceManager {
    root: PathBuf,
    nls: Nls,
    archive_nls: Nls,
    overlay_roots: Vec<PathBuf>,
    overlay_indices: Vec<HashMap<String, PathBuf>>,
    paths: Vec<String>,
    pacs: HashMap<PathBuf, PacArchive>,
    language_archive: Option<String>,
    last_path_wins: bool,
}

impl ResourceManager {
    pub fn new(root: impl Into<PathBuf>, nls: Nls) -> Self {
        Self {
            root: root.into(),
            nls,
            archive_nls: Nls::ShiftJis,
            overlay_roots: Vec::new(),
            overlay_indices: Vec::new(),
            paths: Vec::new(),
            pacs: HashMap::new(),
            language_archive: None,
            last_path_wins: false,
        }
    }

    pub fn bootstrap(root: impl Into<PathBuf>, nls: Nls) -> Result<Self> {
        Self::bootstrap_with_language(root, nls, None)
    }

    /// [`Self::bootstrap`] plus a per-language archive list.
    ///
    /// The FHD releases ship `archive_cn.dat` / `archive_tc.dat` next to
    /// `archive.dat`. They name the localized archives that carry the
    /// translated screens (`system_cn`, `etc_cn`, `movie_cn`, `update_cn`), and
    /// those are meant to shadow the base archives. The language list is added
    /// before the base list for that reason, and a list that does not exist is
    /// not an error, so a single-language install behaves exactly like
    /// [`Self::bootstrap`].
    pub fn bootstrap_with_language(
        root: impl Into<PathBuf>,
        nls: Nls,
        language_archive: Option<&str>,
    ) -> Result<Self> {
        Self::bootstrap_with_path_order(root, nls, language_archive, false)
    }

    /// Newer PalSystemPathSet prepends each path to its native linked list.
    /// Keep that precedence explicit so older release policies stay intact.
    pub fn bootstrap_with_path_order(
        root: impl Into<PathBuf>,
        nls: Nls,
        language_archive: Option<&str>,
        last_path_wins: bool,
    ) -> Result<Self> {
        Self::bootstrap_with_overlays(root, nls, language_archive, last_path_wins, &[])
    }

    /// Ordered resource layers are explicit and never discovered below metadata.
    pub fn bootstrap_with_overlays(
        root: impl Into<PathBuf>,
        nls: Nls,
        language_archive: Option<&str>,
        last_path_wins: bool,
        overlay_roots: &[PathBuf],
    ) -> Result<Self> {
        let mut manager = Self::new(root, nls);
        manager.overlay_roots = overlay_roots.to_vec();
        manager.overlay_indices = overlay_roots.iter().map(|dir| index_overlay_root(dir)).collect();
        manager.language_archive = language_archive.map(str::to_owned);
        manager.last_path_wins = last_path_wins;
        manager.select_archive_profile(0)?;
        Ok(manager)
    }

    /// Game.exe set_system_path clears the previous paths before reloading
    /// ARCHIVE.DAT. Missing profiles fail with only the bootstrap path left.
    pub fn select_archive_profile(&mut self, profile: usize) -> Result<()> {
        self.paths.clear();
        self.pacs.clear();
        self.add_path("data");
        let archive = match self.open("archive.dat") {
            Ok(asset) => asset,
            Err(AssetError::AssetNotFound { .. }) => {
                let key = make_pac_key("archive.dat", self.archive_nls)?;
                self.try_open_in_base("csv", "archive.dat", &key)?
                    .ok_or_else(|| AssetError::AssetNotFound { name: "archive.dat".into() })?
            }
            Err(err) => return Err(err),
        };
        let paths = parse_archive_dat_profile(&archive.bytes, self.archive_nls, profile)?;
        if let Some(list) = self.language_archive.clone().filter(|_| !self.last_path_wins) {
            self.add_archive_paths(&list)?;
        }
        for path in paths {
            self.add_path(path);
        }
        if let Some(list) = self.language_archive.clone().filter(|_| self.last_path_wins) {
            self.add_archive_paths(&list)?;
        }
        Ok(())
    }

    pub fn last_path_wins(&self) -> bool {
        self.last_path_wins
    }

    pub fn set_last_path_wins(&mut self, enabled: bool) {
        self.last_path_wins = enabled;
    }

    /// Append every search path named by an `archive*.dat` list, which is a
    /// `|`-separated list of base names just like `archive.dat`. Returns
    /// `false` when the list itself is absent.
    pub fn add_archive_paths(&mut self, list_name: &str) -> Result<bool> {
        let list = match self.open(list_name) {
            Ok(list) => list,
            Err(AssetError::AssetNotFound { .. }) => return Ok(false),
            Err(err) => return Err(err),
        };
        for path in parse_archive_dat_paths(&list.bytes, self.archive_nls)? {
            self.add_path(path);
        }
        Ok(true)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn has_overlays(&self) -> bool {
        !self.overlay_roots.is_empty()
    }

    pub fn is_from_overlay(&self, source: &AssetSource) -> bool {
        let path = match source {
            AssetSource::Loose { path } => path,
            AssetSource::Pac { pac_path, .. } => pac_path,
        };
        self.overlay_roots.iter().any(|root| path.starts_with(root))
    }

    pub fn open_overlay_only(&mut self, name: &str) -> Result<Option<LoadedAsset>> {
        if self.overlay_roots.is_empty() || is_metadata_path(name) || unsafe_relative(name) {
            return Ok(None);
        }
        let key = make_pac_key(name, self.archive_nls)?;
        self.open_overlay(name, &key)
    }

    pub fn nls(&self) -> Nls {
        self.nls
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    pub fn add_path(&mut self, path: impl AsRef<str>) {
        let normalized = normalize_relative_path(path.as_ref());
        if normalized.is_empty() || is_metadata_path(&normalized) {
            return;
        }
        if self.last_path_wins {
            // A repeated native registration becomes the newest list node.
            self.paths.retain(|existing| existing != &normalized);
            self.paths.push(normalized);
        } else if !self.paths.iter().any(|existing| existing == &normalized) {
            self.paths.push(normalized);
        }
    }

    pub fn preload_pacs(&mut self) -> Result<()> {
        let paths = self.paths.clone();
        for path in paths {
            let pac_path = self.pac_path_for_base(&path);
            if vfs::is_file(&pac_path) {
                self.ensure_pac_loaded(&pac_path)?;
            }
        }
        Ok(())
    }

    pub fn open(&mut self, name: &str) -> Result<LoadedAsset> {
        if is_metadata_path(name) || unsafe_relative(name) {
            return Err(AssetError::AssetNotFound { name: name.to_owned() });
        }
        // Display encoding never changes the original PAC member-name key.
        let key = make_pac_key(name, self.archive_nls)?;
        if let Some(asset) = self.open_overlay(name, &key)? {
            return Ok(asset);
        }

        let mut paths = self.paths.clone();
        if self.last_path_wins {
            paths.reverse();
        }
        for base in paths {
            if let Some(asset) = self.try_open_in_base(&base, name, &key)? {
                return Ok(asset);
            }
        }

        if let Some(asset) = self.try_open_in_root(name, &key)? {
            return Ok(asset);
        }

        Err(AssetError::AssetNotFound {
            name: name.to_owned(),
        })
    }

    pub fn open_decrypting(&mut self, name: &str) -> Result<LoadedAsset> {
        let mut asset = self.open(name)?;
        // PAC v2 archives carry encrypted '$'-prefixed payloads, whereas legacy
        // PAC v1 archives store them in plaintext. Loose '$TEXT_LIST__' overlays
        // (e.g. extracted directly from virtualized patch executables) may still
        // be encrypted; detect them by checking whether the first record id at
        // offset 0x10 decrypts from > 1 to <= 1.
        let needs_decrypt = match &asset.source {
            AssetSource::Pac { pac_path, .. } => {
                !self.pacs.get(pac_path).is_some_and(PacArchive::is_legacy_v1)
            }
            AssetSource::Loose { .. } => is_encrypted_loose_text_list(&asset.bytes),
        };
        if needs_decrypt {
            decrypt_pal_dollar_file(name, &mut asset.bytes)?;
        }
        Ok(asset)
    }

    pub fn list_loaded_pacs(&self) -> impl Iterator<Item = &PacArchive> {
        self.pacs.values()
    }

    fn open_overlay(&mut self, name: &str, key: &PacKey) -> Result<Option<LoadedAsset>> {
        if self.overlay_roots.is_empty() {
            return Ok(None);
        }
        // All loose resources win over every active archive, including archives
        // in a higher-priority layer. The original mount is considered last.
        for (root, index) in self.overlay_roots.iter().zip(self.overlay_indices.iter()) {
            for base in std::iter::once("").chain(ordered_paths(&self.paths, self.last_path_wins)) {
                if unsafe_relative(base) {
                    continue;
                }
                if let Some(lookup_key) = overlay_lookup_key(base, name) {
                    if let Some(path) = index.get(&lookup_key) {
                        if vfs::is_file(path) {
                            return Ok(Some(LoadedAsset {
                                name: name.to_owned(),
                                bytes: vfs::read_all(path)?,
                                source: AssetSource::Loose { path: path.clone() },
                            }));
                        }
                    }
                }
                let loose = join_pal_path(&join_pal_path(root, base), name);
                if vfs::is_file(&loose) {
                    return Ok(Some(LoadedAsset {
                        name: name.to_owned(),
                        bytes: vfs::read_all(&loose)?,
                        source: AssetSource::Loose { path: loose },
                    }));
                }
            }
        }
        let mut pac_candidates = Vec::new();
        for (root, index) in self.overlay_roots.iter().zip(self.overlay_indices.iter()) {
            for base in ordered_paths(&self.paths, self.last_path_wins) {
                if unsafe_relative(base) {
                    continue;
                }
                let pac_path = overlay_lookup_key("", &format!("{base}.pac"))
                    .and_then(|lookup_key| index.get(&lookup_key).cloned())
                    .unwrap_or_else(|| append_pac_extension(&join_pal_path(root, base)));
                if vfs::is_file(&pac_path) {
                    pac_candidates.push(pac_path);
                }
            }
        }
        for pac_path in pac_candidates {
            if let Some(bytes) = self.ensure_pac_loaded(&pac_path)?.read_key(key)? {
                return Ok(Some(LoadedAsset {
                    name: name.to_owned(),
                    bytes,
                    source: AssetSource::Pac {
                        pac_path,
                        key: *key,
                    },
                }));
            }
        }
        Ok(None)
    }

    fn try_open_in_base(
        &mut self,
        base: &str,
        name: &str,
        key: &PacKey,
    ) -> Result<Option<LoadedAsset>> {
        let loose = self.loose_path_for_base(base, name);
        if vfs::is_file(&loose) {
            let bytes = vfs::read_all(&loose)?;
            return Ok(Some(LoadedAsset {
                name: name.to_owned(),
                bytes,
                source: AssetSource::Loose { path: loose },
            }));
        }

        let pac_path = self.pac_path_for_base(base);
        if !vfs::is_file(&pac_path) {
            return Ok(None);
        }
        let pac = self.ensure_pac_loaded(&pac_path)?;
        if let Some(bytes) = pac.read_key(key)? {
            return Ok(Some(LoadedAsset {
                name: name.to_owned(),
                bytes,
                source: AssetSource::Pac {
                    pac_path,
                    key: *key,
                },
            }));
        }
        Ok(None)
    }

    fn try_open_in_root(&mut self, name: &str, key: &PacKey) -> Result<Option<LoadedAsset>> {
        let loose = join_pal_path(&self.root, name);
        if vfs::is_file(&loose) {
            let bytes = vfs::read_all(&loose)?;
            return Ok(Some(LoadedAsset {
                name: name.to_owned(),
                bytes,
                source: AssetSource::Loose { path: loose },
            }));
        }

        let pac_path = append_pac_extension(&self.root);
        if vfs::is_file(&pac_path) {
            let pac = self.ensure_pac_loaded(&pac_path)?;
            if let Some(bytes) = pac.read_key(key)? {
                return Ok(Some(LoadedAsset {
                    name: name.to_owned(),
                    bytes,
                    source: AssetSource::Pac {
                        pac_path,
                        key: *key,
                    },
                }));
            }
        }
        Ok(None)
    }

    fn loose_path_for_base(&self, base: &str, name: &str) -> PathBuf {
        let base_path = join_pal_path(&self.root, base);
        join_pal_path(&base_path, name)
    }

    fn pac_path_for_base(&self, base: &str) -> PathBuf {
        append_pac_extension(&join_pal_path(&self.root, base))
    }

    fn ensure_pac_loaded(&mut self, pac_path: &Path) -> Result<&PacArchive> {
        if !self.pacs.contains_key(pac_path) {
            let pac = PacArchive::from_file(pac_path)?;
            self.pacs.insert(pac_path.to_path_buf(), pac);
        }
        Ok(self
            .pacs
            .get(pac_path)
            .expect("pac cache entry was just inserted"))
    }
}

fn normalize_relative_path(path: &str) -> String {
    path.trim_matches(|c| c == '\\' || c == '/')
        .replace('/', "\\")
}

fn join_pal_path(base: &Path, pal_path: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in pal_path.split(|c| c == '\\' || c == '/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            out.pop();
            continue;
        }
        out.push(part);
    }
    out
}

fn append_pac_extension(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".pac");
    PathBuf::from(s)
}

#[allow(dead_code)]
fn has_parent_dir(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn unsafe_relative(path: &str) -> bool {
    path.starts_with(['/', '\\']) || path.contains(':') ||
        path.split(['/', '\\']).any(|part| part == "..")
}

fn is_metadata_path(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part.eq_ignore_ascii_case(".retrom"))
}

fn ordered_paths<'a>(paths: &'a [String], reversed: bool) -> Box<dyn Iterator<Item = &'a str> + 'a> {
    if reversed {
        Box::new(paths.iter().rev().map(String::as_str))
    } else {
        Box::new(paths.iter().map(String::as_str))
    }
}

fn overlay_lookup_key(base: &str, name: &str) -> Option<String> {
    let mut parts = Vec::new();
    for segment in [base, name] {
        for part in segment.split(['/', '\\']) {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." || part.eq_ignore_ascii_case(".retrom") {
                return None;
            }
            parts.push(part.to_lowercase());
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn index_overlay_root(root: &Path) -> HashMap<String, PathBuf> {
    const MAX_DEPTH: usize = 32;
    const MAX_ENTRIES: usize = 65_536;
    let mut out = HashMap::new();
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        if depth > MAX_DEPTH || out.len() >= MAX_ENTRIES {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            if out.len() >= MAX_ENTRIES {
                break;
            }
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if name_str.eq_ignore_ascii_case(".retrom") {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let lower = name_str.to_lowercase();
            let key = if prefix.is_empty() {
                lower
            } else {
                format!("{prefix}/{lower}")
            };
            let path = entry.path();
            if file_type.is_dir() {
                stack.push((path, key, depth + 1));
            } else if file_type.is_file() {
                out.entry(key).or_insert(path);
            }
        }
    }
    out
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn index_overlay_root(_root: &Path) -> HashMap<String, PathBuf> {
    HashMap::new()
}

fn is_encrypted_loose_text_list(bytes: &[u8]) -> bool {
    if bytes.len() < 0x14 || !bytes.starts_with(b"$TEXT_LIST__") {
        return false;
    }
    let raw_first_id = u32::from_le_bytes(bytes[0x10..0x14].try_into().unwrap());
    if raw_first_id <= 1 {
        return false;
    }
    let mut probe = [0u8; 0x14];
    probe.copy_from_slice(&bytes[..0x14]);
    if decrypt_pal_dollar_file("$TEXT_LIST__", &mut probe).is_err() {
        return false;
    }
    let decrypted_first_id = u32::from_le_bytes(probe[0x10..0x14].try_into().unwrap());
    decrypted_first_id <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_decrypting_leaves_legacy_pac_v1_dollar_files_plaintext() {
        let payload = b"$POINT_LIST_0123456789abcdef";
        let record_base = 0x02 + 255 * 4;
        let data_offset = record_base + 40;
        let mut pac_bytes = vec![0u8; data_offset + payload.len()];
        pac_bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
        let bucket_off = 0x02 + (b'P' as usize) * 4;
        pac_bytes[bucket_off..bucket_off + 2].copy_from_slice(&0u16.to_le_bytes());
        pac_bytes[bucket_off + 2..bucket_off + 4].copy_from_slice(&1u16.to_le_bytes());
        pac_bytes[record_base..record_base + 9].copy_from_slice(b"POINT.DAT");
        pac_bytes[record_base + 32..record_base + 36]
            .copy_from_slice(&(payload.len() as u32).to_le_bytes());
        pac_bytes[record_base + 36..record_base + 40]
            .copy_from_slice(&(data_offset as u32).to_le_bytes());
        pac_bytes[data_offset..].copy_from_slice(payload);

        let dir = std::env::temp_dir().join(format!("pal-asset-v1-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("data.pac"), &pac_bytes).unwrap();

        let mut manager = ResourceManager::new(&dir, Nls::ShiftJis);
        manager.add_path("data");
        let loaded = manager.open_decrypting("POINT.DAT").expect("opens POINT.DAT");
        assert_eq!(loaded.bytes, payload);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlay_resolves_case_insensitively_and_stays_isolated_without_overlay_roots() {
        let dir = std::env::temp_dir().join(format!(
            "pal-asset-overlay-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let patch_root = dir.join(".retrom/patches/cn");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(patch_root.join("tip")).unwrap();
        std::fs::write(dir.join("data/archive.dat"), b"movie|system").unwrap();
        std::fs::write(dir.join("data/Text.dat"), b"base-text").unwrap();
        std::fs::write(patch_root.join("ARCHIVE.DAT"), b"movie|system|tip").unwrap();
        std::fs::write(patch_root.join("TEXT.DAT"), b"patch-text").unwrap();
        std::fs::write(patch_root.join("CHS.TBL"), b"tbl-bytes").unwrap();
        std::fs::write(patch_root.join("tip/TIP_01.PGD"), b"patch-tip").unwrap();

        let mut base = ResourceManager::bootstrap(&dir, Nls::ShiftJis).unwrap();
        assert!(!base.has_overlays());
        let base_text = base.open("Text.dat").unwrap();
        assert_eq!(base_text.bytes, b"base-text");
        assert!(!base.is_from_overlay(&base_text.source));
        assert!(base.open_overlay_only("CHS.TBL").unwrap().is_none());
        assert!(base.open("TIP_01.PGD").is_err());

        let mut patched = ResourceManager::bootstrap_with_overlays(
            &dir,
            Nls::Utf8,
            None,
            false,
            std::slice::from_ref(&patch_root),
        )
        .unwrap();
        assert!(patched.has_overlays());
        let patched_text = patched.open("Text.dat").unwrap();
        assert_eq!(patched_text.bytes, b"patch-text");
        assert!(patched.is_from_overlay(&patched_text.source));
        let tbl = patched.open_overlay_only("chs.tbl").unwrap().expect("opens CHS.TBL");
        assert_eq!(tbl.bytes, b"tbl-bytes");
        let tip = patched.open("tip_01.pgd").unwrap();
        assert_eq!(tip.bytes, b"patch-tip");
        assert!(patched.is_from_overlay(&tip.source));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_decrypting_decrypts_encrypted_loose_text_list_and_keeps_plaintext() {
        let dir = std::env::temp_dir().join(format!(
            "pal-asset-loose-text-decrypt-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();

        let mut plain = Vec::new();
        plain.extend_from_slice(b"$TEXT_LIST__");
        plain.extend_from_slice(&1u32.to_le_bytes());
        plain.extend_from_slice(&0u32.to_le_bytes());
        plain.extend_from_slice(b"hello\0\0\0");

        // Encrypt using inverse of decrypt_pal_dollar_file for 4-byte aligned words.
        let mut encrypted = plain.clone();
        let aligned = (encrypted.len() - 0x10) & !3;
        let mut rot: u32 = 4;
        for off in (0x10..0x10 + aligned).step_by(4) {
            let value = u32::from_le_bytes(encrypted[off..off + 4].try_into().unwrap())
                ^ 0x084df873
                ^ 0xff987dee;
            encrypted[off..off + 4].copy_from_slice(&value.to_le_bytes());
            let shift = rot & 7;
            encrypted[off] = encrypted[off].rotate_right(shift);
            rot = rot.wrapping_add(1);
        }

        // Encrypted loose $TEXT_LIST__ should be decrypted automatically.
        std::fs::write(dir.join("data/Text.dat"), &encrypted).unwrap();
        let mut manager = ResourceManager::new(&dir, Nls::Gbk);
        manager.add_path("data");
        let loaded_enc = manager.open_decrypting("Text.dat").unwrap();
        assert_eq!(loaded_enc.bytes, plain);

        // Plaintext loose $TEXT_LIST__ must not be double-decrypted.
        std::fs::write(dir.join("data/Text.dat"), &plain).unwrap();
        let loaded_plain = manager.open_decrypting("Text.dat").unwrap();
        assert_eq!(loaded_plain.bytes, plain);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
