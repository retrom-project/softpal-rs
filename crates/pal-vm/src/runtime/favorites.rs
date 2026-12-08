//! Favorite voice/line bookmarks and `fav_mem` storage (category 18 indices 60..=73).
//!
//! Native contract verified against PAL 284 / PAL 300 Game.exe builds:
//! - `18:60` (`favinit`): pops 1 arg (`-1` resets records + 4096-word `fav_mem`,
//!   otherwise sets the persistence filename).
//! - `18:61` (`favadd`): pops `(num, name, voice, text)`. When `name == 0`,
//!   captures the current ADV line's speaker, voice, and body text. Strips
//!   `<...>` directives from the text, assigns `num` (auto-incrementing from
//!   `max + 1` when `num < 0`), and returns the assigned `num` or `-1` if full.
//! - `18:62` (`favdel`): pops `(index)`, marks slot deleted (`num = -1`).
//! - `18:63` (`favswap`): pops `(a, b)`, swaps two slots.
//! - `18:64` / `18:65`: `favload` / `favsave` (0 args).
//! - `18:66` (`favget`): pops `(index, field, dst_str)`. Fields: `0=num`,
//!   `1=flag`, `2=name`, `3=voice`, `4=text`.
//! - `18:67` / `18:68`: `favgetflag(index)` / `favsetflag(index, flag)`.
//! - `18:69` (`favsetdir`): pops `(dir)`.
//! - `18:70` (`favsearchno`): pops `(num)`, returns slot index or `-1`.
//! - `18:71` (`favreload`): saves then reloads if a filename is configured.
//! - `18:72` / `18:73`: `favsetmem(index, value)` / `favgetmem(index)` over a
//!   4096-word (`0..=0xFFF`) persistent table.
use super::*;

const FAV_MAX_RECORDS: usize = 1024;
const FAV_MEM_LEN: usize = 4096;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct FavoriteRecord {
    num: i32,
    name: String,
    text: String,
    voice: String,
    flag: i8,
}

#[derive(Clone, Debug)]
pub(super) struct FavoritesState {
    filename: String,
    directory: String,
    records: Vec<FavoriteRecord>,
    mem: Vec<i32>,
}

impl Default for FavoritesState {
    fn default() -> Self {
        Self {
            filename: String::new(),
            directory: String::new(),
            records: Vec::new(),
            mem: vec![0; FAV_MEM_LEN],
        }
    }
}

fn strip_angle_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
            }
        } else if ch == '<' {
            in_tag = true;
        } else {
            out.push(ch);
        }
    }
    out
}

fn favorites_storage_path(root: &Path, filename: &str) -> Option<PathBuf> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return None;
    }
    let file_name = trimmed
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty() && *segment != "." && *segment != "..")?
        .to_ascii_lowercase();
    Some(root.join("save").join("sena_rs").join("favorites").join(file_name))
}

fn encode_favorites(state: &FavoritesState) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"FAV1");
    let count = state.records.len().min(FAV_MAX_RECORDS) as u32;
    out.extend_from_slice(&count.to_le_bytes());
    for rec in state.records.iter().take(FAV_MAX_RECORDS) {
        out.extend_from_slice(&rec.num.to_le_bytes());
        out.push(rec.flag as u8);
        for s in [&rec.name, &rec.voice, &rec.text] {
            let bytes = s.as_bytes();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
    }
    out.extend_from_slice(&(state.mem.len() as u32).to_le_bytes());
    for &word in &state.mem {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

fn decode_favorites(bytes: &[u8]) -> Option<(Vec<FavoriteRecord>, Vec<i32>)> {
    if bytes.len() < 8 || &bytes[..4] != b"FAV1" {
        return None;
    }
    let mut pos = 4usize;
    let read_u32 = |pos: &mut usize| -> Option<u32> {
        let slice = bytes.get(*pos..*pos + 4)?;
        *pos += 4;
        Some(u32::from_le_bytes(slice.try_into().ok()?))
    };
    let read_str = |pos: &mut usize| -> Option<String> {
        let len = read_u32(pos)? as usize;
        let slice = bytes.get(*pos..*pos + len)?;
        *pos += len;
        Some(String::from_utf8_lossy(slice).into_owned())
    };
    let count = (read_u32(&mut pos)? as usize).min(FAV_MAX_RECORDS);
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        let num = read_u32(&mut pos)? as i32;
        let flag = *bytes.get(pos)? as i8;
        pos += 1;
        let name = read_str(&mut pos)?;
        let voice = read_str(&mut pos)?;
        let text = read_str(&mut pos)?;
        records.push(FavoriteRecord {
            num,
            name,
            text,
            voice,
            flag,
        });
    }
    let mem_len = (read_u32(&mut pos)? as usize).min(FAV_MEM_LEN);
    let mut mem = vec![0; FAV_MEM_LEN];
    for slot in mem.iter_mut().take(mem_len) {
        *slot = read_u32(&mut pos)? as i32;
    }
    Some((records, mem))
}

impl ScriptRuntime {
    pub(super) fn dispatch_favorites_ext(
        &mut self,
        index: u16,
        assets: &CoreAssets,
        nls: Nls,
        resources: Option<&ResourceManager>,
    ) -> ExtCallOutcome {
        match index {
            60 => self.ext_fav_init(assets, nls),
            61 => self.ext_fav_add(assets, nls),
            62 => self.ext_fav_del(),
            63 => self.ext_fav_swap(),
            64 => self.ext_fav_load(resources),
            65 => self.ext_fav_save(resources),
            66 => self.ext_fav_get(),
            67 => self.ext_fav_get_flag(),
            68 => self.ext_fav_set_flag(),
            69 => self.ext_fav_set_dir(assets, nls),
            70 => self.ext_fav_search_no(),
            71 => {
                if !self.favorites.filename.is_empty() {
                    let _ = self.ext_fav_save(resources);
                    let _ = self.ext_fav_load(resources);
                }
                ExtCallOutcome::Value(1)
            }
            72 => self.ext_fav_set_mem(),
            73 => self.ext_fav_get_mem(),
            _ => ExtCallOutcome::Skip,
        }
    }

    fn ext_fav_init(&mut self, assets: &CoreAssets, nls: Nls) -> ExtCallOutcome {
        let args = self.pop_ext_args(1);
        let Some(&arg) = args.first() else {
            return ExtCallOutcome::Block;
        };
        if arg == -1 {
            self.favorites.records.clear();
            self.favorites.mem.fill(0);
        } else {
            self.favorites.filename = self
                .resolve_script_string(arg, assets, nls)
                .or_else(|| self.resolve_resource_string(arg, assets, nls))
                .unwrap_or_default();
        }
        ExtCallOutcome::Value(1)
    }

    fn ext_fav_add(&mut self, assets: &CoreAssets, nls: Nls) -> ExtCallOutcome {
        let args = self.pop_ext_args(4);
        if args.len() != 4 {
            return ExtCallOutcome::Block;
        }
        let (mut num, name_id, voice_id, text_id) = (args[0], args[1], args[2], args[3]);
        let reuse_slot = if self.favorites.records.len() >= FAV_MAX_RECORDS {
            let Some(slot) = self.favorites.records.iter().position(|r| r.num < 0) else {
                return ExtCallOutcome::Value(-1);
            };
            Some(slot)
        } else {
            None
        };
        let (name, voice, raw_text) = if name_id != 0 {
            (
                self.resolve_script_string(name_id, assets, nls).unwrap_or_default(),
                self.resolve_script_string(voice_id, assets, nls).unwrap_or_default(),
                self.resolve_script_string(text_id, assets, nls).unwrap_or_default(),
            )
        } else {
            self.current_adv_text_fields(assets, nls)
        };
        if num < 0 {
            num = self
                .favorites
                .records
                .iter()
                .filter(|r| r.num >= 0)
                .map(|r| r.num)
                .max()
                .map(|m| m.saturating_add(1))
                .unwrap_or(0);
        }
        let text = strip_angle_tags(&raw_text);
        let record = FavoriteRecord {
            num,
            name,
            text,
            voice,
            flag: 0,
        };
        if let Some(slot) = reuse_slot {
            self.favorites.records[slot] = record;
        } else {
            self.favorites.records.push(record);
        }
        ExtCallOutcome::Value(num)
    }

    fn ext_fav_del(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(1);
        let Some(&idx) = args.first() else {
            return ExtCallOutcome::Block;
        };
        let Some(rec) = usize::try_from(idx)
            .ok()
            .and_then(|i| self.favorites.records.get_mut(i))
        else {
            return ExtCallOutcome::Value(0);
        };
        *rec = FavoriteRecord {
            num: -1,
            name: String::new(),
            text: String::new(),
            voice: String::new(),
            flag: 0,
        };
        ExtCallOutcome::Value(1)
    }

    fn ext_fav_swap(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(2);
        if args.len() != 2 {
            return ExtCallOutcome::Block;
        }
        let (Ok(a), Ok(b)) = (usize::try_from(args[0]), usize::try_from(args[1])) else {
            return ExtCallOutcome::Value(0);
        };
        if a >= self.favorites.records.len() || b >= self.favorites.records.len() {
            return ExtCallOutcome::Value(0);
        }
        self.favorites.records.swap(a, b);
        ExtCallOutcome::Value(1)
    }

    fn ext_fav_load(&mut self, resources: Option<&ResourceManager>) -> ExtCallOutcome {
        if let Some(path) =
            resources.and_then(|r| favorites_storage_path(r.root(), &self.favorites.filename))
        {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Some((records, mem)) = decode_favorites(&bytes) {
                    self.favorites.records = records;
                    self.favorites.mem = mem;
                    return ExtCallOutcome::Value(self.favorites.records.len() as i32);
                }
            }
        }
        ExtCallOutcome::Value(self.favorites.records.len() as i32)
    }

    fn ext_fav_save(&mut self, resources: Option<&ResourceManager>) -> ExtCallOutcome {
        if let Some(manager) = resources {
            if let Some(path) = favorites_storage_path(manager.root(), &self.favorites.filename) {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let encoded = encode_favorites(&self.favorites);
                if let Err(err) = std::fs::write(&path, encoded) {
                    log::warn!("favsave failed for {path:?}: {err}");
                    return ExtCallOutcome::Value(0);
                }
                Self::notify_retrom_system_save(manager.root());
            }
        }
        ExtCallOutcome::Value(1)
    }

    fn ext_fav_get(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(3);
        if args.len() != 3 {
            return ExtCallOutcome::Block;
        }
        let (idx, field, dst) = (args[0], args[1], args[2]);
        let Some(rec) = usize::try_from(idx)
            .ok()
            .and_then(|i| self.favorites.records.get(i))
            .filter(|rec| rec.num >= 0)
            .cloned()
        else {
            return ExtCallOutcome::Value(-1);
        };
        match field {
            0 => ExtCallOutcome::Value(rec.num),
            1 => ExtCallOutcome::Value(i32::from(rec.flag)),
            2..=4 => {
                if !is_dynamic_string_handle(dst) {
                    return ExtCallOutcome::Value(-1);
                }
                let value = match field {
                    2 => rec.name,
                    3 => rec.voice,
                    4 => rec.text,
                    _ => unreachable!(),
                };
                self.replace_dynamic_string(dst, value);
                ExtCallOutcome::Value(1)
            }
            _ => ExtCallOutcome::Value(-1),
        }
    }

    fn ext_fav_get_flag(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(1);
        let Some(&idx) = args.first() else {
            return ExtCallOutcome::Block;
        };
        let value = usize::try_from(idx)
            .ok()
            .and_then(|i| self.favorites.records.get(i))
            .map(|rec| i32::from(rec.flag))
            .unwrap_or(0);
        ExtCallOutcome::Value(value)
    }

    fn ext_fav_set_flag(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(2);
        if args.len() != 2 {
            return ExtCallOutcome::Block;
        }
        let Some(rec) = usize::try_from(args[0])
            .ok()
            .and_then(|i| self.favorites.records.get_mut(i))
        else {
            return ExtCallOutcome::Value(0);
        };
        rec.flag = args[1] as i8;
        ExtCallOutcome::Value(1)
    }

    fn ext_fav_set_dir(&mut self, assets: &CoreAssets, nls: Nls) -> ExtCallOutcome {
        let args = self.pop_ext_args(1);
        let Some(&arg) = args.first() else {
            return ExtCallOutcome::Block;
        };
        self.favorites.directory = self
            .resolve_script_string(arg, assets, nls)
            .unwrap_or_default();
        ExtCallOutcome::Value(1)
    }

    fn ext_fav_search_no(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(1);
        let Some(&num) = args.first() else {
            return ExtCallOutcome::Block;
        };
        if num < 0 {
            return ExtCallOutcome::Value(-1);
        }
        let found = self
            .favorites
            .records
            .iter()
            .position(|rec| rec.num == num)
            .map(|i| i as i32)
            .unwrap_or(-1);
        ExtCallOutcome::Value(found)
    }

    fn ext_fav_set_mem(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(2);
        if args.len() != 2 {
            return ExtCallOutcome::Block;
        }
        let idx = args[0] as u32 as usize;
        if idx >= FAV_MEM_LEN {
            return ExtCallOutcome::Value(0);
        }
        self.favorites.mem[idx] = args[1];
        ExtCallOutcome::Continue
    }

    fn ext_fav_get_mem(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(1);
        let Some(&raw_idx) = args.first() else {
            return ExtCallOutcome::Block;
        };
        let idx = raw_idx as u32 as usize;
        let value = self.favorites.mem.get(idx).copied().unwrap_or(0);
        ExtCallOutcome::Value(value)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::empty_core_assets;
    use super::*;

    #[test]
    fn favorites_add_get_swap_del_mem_and_persist_roundtrip() {
        let root = std::env::temp_dir().join(format!(
            "sena_fav_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let manager = ResourceManager::new(&root, Nls::ShiftJis);
        let (assets, _) = empty_core_assets(false);
        let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());

        let fname = vm.store_dynamic_string("fav.dat".into());
        vm.stack = vec![777, fname];
        assert_eq!(
            vm.dispatch_favorites_ext(60, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(1)
        );

        let name = vm.store_dynamic_string("Heroine".into());
        let voice = vm.store_dynamic_string("vo_001".into());
        let text = vm.store_dynamic_string("Hello <s24>world</s>!".into());
        vm.stack.extend([text, voice, name, -1]);
        assert_eq!(
            vm.dispatch_favorites_ext(61, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(0)
        );

        let dst = vm.store_dynamic_string(String::new());
        vm.stack.extend([dst, 4, 0]);
        assert_eq!(
            vm.dispatch_favorites_ext(66, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(1)
        );
        assert_eq!(
            vm.resolve_script_string(dst, &assets, Nls::ShiftJis).as_deref(),
            Some("Hello world!")
        );

        vm.stack.extend([7, 0]);
        assert_eq!(
            vm.dispatch_favorites_ext(68, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(1)
        );
        vm.stack.push(0);
        assert_eq!(
            vm.dispatch_favorites_ext(67, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(7)
        );

        vm.stack.extend([42, 100]);
        assert_eq!(
            vm.dispatch_favorites_ext(72, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Continue
        );
        vm.stack.push(100);
        assert_eq!(
            vm.dispatch_favorites_ext(73, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(42)
        );

        // Save, reset with -1, reload, and verify both record and fav_mem survive
        assert_eq!(
            vm.dispatch_favorites_ext(65, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(1)
        );
        vm.stack.push(-1);
        assert_eq!(
            vm.dispatch_favorites_ext(60, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(1)
        );
        vm.stack.push(100);
        assert_eq!(
            vm.dispatch_favorites_ext(73, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(0)
        );
        assert_eq!(
            vm.dispatch_favorites_ext(64, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(1)
        );
        vm.stack.push(100);
        assert_eq!(
            vm.dispatch_favorites_ext(73, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(42)
        );

        // Delete slot 0 and verify ALL favget fields return -1 and favsearchno(-1) ignores deleted slots
        vm.stack.push(0);
        assert_eq!(
            vm.dispatch_favorites_ext(62, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(1)
        );
        for field in 0..=4 {
            vm.stack.extend([dst, field, 0]);
            assert_eq!(
                vm.dispatch_favorites_ext(66, &assets, Nls::ShiftJis, Some(&manager)),
                ExtCallOutcome::Value(-1),
                "deleted favorite slot must return -1 for field {field}"
            );
        }
        vm.stack.push(-1);
        assert_eq!(
            vm.dispatch_favorites_ext(70, &assets, Nls::ShiftJis, Some(&manager)),
            ExtCallOutcome::Value(-1)
        );
        assert_eq!(vm.stack, [777]);
        assert_eq!(
            favorites_storage_path(&root, "save\\FAV.DAT"),
            Some(root.join("save/sena_rs/favorites/fav.dat"))
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
