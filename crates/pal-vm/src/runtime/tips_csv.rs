//! Tips CSV dictionary extcalls (category 18 indices 82..=87).
//!
//! Native contract verified against PAL 284 / PAL 300 Game.exe builds:
//! - `18:82` (`tips_csv_read`): pops `(csv_resource, acc_filename)`, parses
//!   4-column CSV entries (skipping `//` comments), assigns Japanese gojuon
//!   row indices (`0..=9` or `-1`), loads 2-byte ASCII `'0'`/`'1'` access flags
//!   per entry if saved, and returns the entry count (`0` on error).
//! - `18:83` (`tips_csv_get`): pops `(index, field, dst_str)`. Fields `0..=3`
//!   append the corresponding CSV column to `dst_str` (if a dynamic string
//!   handle) and return the entry's original dictionary index; fields `4`, `5`,
//!   `6` return `kana_row`, `acc0`, `acc1` respectively.
//! - `18:84` (`tips_csv_search`): pops `(term)` and returns the first matching
//!   entry index where column 0 equals `term`, or `-1`.
//! - `18:85` (`tips_csv_sort`): sorts entries ascending by column 1 (reading).
//! - `18:86` (`tips_acc_set`): pops `(index, which, value)`, updates `acc0`
//!   (when `which` is `0` or `5`) or `acc1` (when `which` is `1` or `6`).
//! - `18:87` (`tips_acc_save`): persists the 2-byte-per-entry ASCII flag file.
use super::*;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct TipsCsvEntry {
    dic_no: i32,
    columns: [String; 4],
    kana_row: i32,
    acc0: i8,
    acc1: i8,
}

#[derive(Clone, Debug, Default)]
pub(super) struct TipsCsvState {
    entries: Vec<TipsCsvEntry>,
    acc_filename: String,
}

/// Six native kana rows matching the 49-cell Shift-JIS lookup tables in Game.exe.
/// Every five characters correspond to one gojuon row (`0..=9`).
const KANA_TABLES: [&str; 6] = [
    "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもや\u{3000}ゆ\u{3000}よらりるれろわゐゑを",
    "\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}がぎぐげござじずぜぞだぢづでど\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ばびぶべぼ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ん",
    "ぁぃぅぇぉ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ぱぴぷぺぽ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ゃ\u{3000}ゅ\u{3000}ょ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ゎ\u{3000}\u{3000}ん",
    "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤ\u{3000}ユ\u{3000}ヨラリルレロワヰヱヲ",
    "\u{3000}\u{3000}ヴ\u{3000}\u{3000}ガギグゲゴザジズゼゾダヂヅデド\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}バビブベボ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ン",
    "ァィゥェォ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}パピプペポ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ャ\u{3000}ュ\u{3000}ョ\u{3000}\u{3000}\u{3000}\u{3000}\u{3000}ヮ\u{3000}\u{3000}ン",
];

fn kana_row_for_reading(reading: &str) -> i32 {
    let Some(first) = reading.chars().next() else {
        return -1;
    };
    if first == '\u{3000}' {
        return -1;
    }
    for table in KANA_TABLES {
        if let Some(pos) = table.chars().position(|ch| ch == first) {
            return (pos / 5) as i32;
        }
    }
    -1
}

fn is_double_byte_lead(byte: u8, nls: Nls) -> bool {
    match nls {
        Nls::ShiftJis => (0x81..=0x9F).contains(&byte) || (0xE0..=0xFC).contains(&byte),
        Nls::Utf8 => false,
        _ => byte >= 0x81,
    }
}

/// Tokenizes raw Tips CSV bytes using the native delimiter and `//` comment
/// rules (`sub_4195A0`): commas or line breaks end a field, `//...\n` comments
/// are skipped inside a token, `"` toggles quotation, and leading ASCII
/// spaces/BS before the first non-blank byte are skipped.
///
/// Supports UTF-8 CSV overlays (with or without BOM) even when the VM runs
/// under a legacy NLS such as Shift-JIS, as well as active `CodepageMap`
/// (`CHS.TBL`) overlay decoding when the CSV bytes are non-UTF-8.
fn parse_tips_csv_bytes(
    raw_bytes: &[u8],
    nls: Nls,
    text_overlay: Option<&crate::assets::TextOverlay>,
) -> Vec<TipsCsvEntry> {
    let (bytes, has_utf8_bom) = match raw_bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => (rest, true),
        None => (raw_bytes, false),
    };
    let is_utf8 = has_utf8_bom
        || (bytes.iter().any(|&b| b >= 0x80) && std::str::from_utf8(bytes).is_ok());
    let token_nls = if is_utf8 { Nls::Utf8 } else { nls };
    let mut pos = 0usize;
    let len = bytes.len();
    let mut tokens: Vec<String> = Vec::new();
    while pos < len {
        let mut raw = Vec::new();
        let mut started = false;
        while pos < len && bytes[pos] != b',' && bytes[pos] != b'\r' && bytes[pos] != b'\n' {
            if bytes[pos] == b'/' && pos + 1 < len && bytes[pos + 1] == b'/' {
                while pos < len && bytes[pos] != b'\n' {
                    pos += 1;
                }
                if pos < len && bytes[pos] == b'\n' {
                    pos += 1;
                }
                if pos < len && bytes[pos] == b'\r' {
                    pos += 1;
                }
                if pos < len && bytes[pos] == b'\n' {
                    pos += 1;
                }
                continue;
            }
            let b = bytes[pos];
            if is_double_byte_lead(b, token_nls) {
                raw.push(b);
                pos += 1;
                if pos < len {
                    raw.push(bytes[pos]);
                    pos += 1;
                }
                started = true;
            } else if b == b'"' {
                pos += 1;
                started = true;
            } else if !started && (b == b' ' || b == 0x08) {
                pos += 1;
            } else {
                raw.push(b);
                pos += 1;
                started = true;
            }
        }
        let saw_comma = pos < len && bytes[pos] == b',';
        if saw_comma {
            pos += 1;
        }
        let saw_newline = pos < len && (bytes[pos] == b'\r' || bytes[pos] == b'\n');
        if pos < len && bytes[pos] == b'\r' {
            pos += 1;
        }
        if pos < len && bytes[pos] == b'\n' {
            pos += 1;
        }
        if !started && !saw_comma && (!saw_newline || pos >= len) {
            continue;
        }
        let decoded = if is_utf8 {
            String::from_utf8_lossy(&raw).into_owned()
        } else if let Some(mapped) = text_overlay.and_then(|o| o.decode_codepage_bytes(&raw)) {
            mapped
        } else {
            nls.decode(&raw)
                .unwrap_or_else(|_| String::from_utf8_lossy(&raw).into_owned())
        };
        tokens.push(decoded);
    }

    let mut entries = Vec::new();
    for (idx, chunk) in tokens.chunks_exact(4).enumerate() {
        let kana_row = kana_row_for_reading(&chunk[1]);
        entries.push(TipsCsvEntry {
            dic_no: idx as i32,
            columns: [
                chunk[0].clone(),
                chunk[1].clone(),
                chunk[2].clone(),
                chunk[3].clone(),
            ],
            kana_row,
            acc0: 0,
            acc1: 0,
        });
    }
    entries
}

fn tips_acc_path(root: &Path, name: &str) -> Option<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let file_name = trimmed
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty() && *segment != "." && *segment != "..")?
        .to_ascii_lowercase();
    Some(root.join("save").join("sena_rs").join("tips").join(file_name))
}

impl ScriptRuntime {
    pub(super) fn dispatch_tips_csv_ext(
        &mut self,
        index: u16,
        assets: &CoreAssets,
        nls: Nls,
        resource_manager: Option<&mut ResourceManager>,
    ) -> ExtCallOutcome {
        match index {
            82 => self.ext_tips_csv_read(assets, nls, resource_manager),
            83 => self.ext_tips_csv_get(),
            84 => self.ext_tips_csv_search(assets, nls),
            85 => self.ext_tips_csv_sort(),
            86 => self.ext_tips_acc_set(),
            87 => self.ext_tips_acc_save(resource_manager.as_deref()),
            _ => ExtCallOutcome::Skip,
        }
    }

    fn ext_tips_csv_read(
        &mut self,
        assets: &CoreAssets,
        nls: Nls,
        resource_manager: Option<&mut ResourceManager>,
    ) -> ExtCallOutcome {
        let args = self.pop_ext_args(2);
        if args.len() != 2 {
            return ExtCallOutcome::Block;
        }
        let csv_name = self
            .resolve_resource_string(args[0], assets, nls)
            .unwrap_or_default();
        let acc_name = self
            .resolve_script_string(args[1], assets, nls)
            .or_else(|| self.resolve_resource_string(args[1], assets, nls))
            .unwrap_or_default();
        self.tips_csv.acc_filename = acc_name.clone();
        self.tips_csv.entries.clear();
        let Some(manager) = resource_manager else {
            return ExtCallOutcome::Value(0);
        };
        let asset = manager
            .open(&csv_name)
            .or_else(|_| open_resource_variant(manager, &csv_name, &["csv", "txt"]));
        let Ok(asset) = asset else {
            log::debug!("[trace-tips-csv] tips_csv_read error: {csv_name:?}");
            return ExtCallOutcome::Value(0);
        };
        let mut entries = parse_tips_csv_bytes(&asset.bytes, nls, Some(&assets.text_overlay));
        if entries.is_empty() {
            return ExtCallOutcome::Value(0);
        }
        if let Some(path) = tips_acc_path(manager.root(), &acc_name) {
            if let Ok(bytes) = std::fs::read(&path) {
                for (i, entry) in entries.iter_mut().enumerate() {
                    if let (Some(&b0), Some(&b1)) = (bytes.get(i * 2), bytes.get(i * 2 + 1)) {
                        entry.acc0 = b0.wrapping_sub(b'0') as i8;
                        entry.acc1 = b1.wrapping_sub(b'0') as i8;
                    }
                }
            }
        }
        let count = entries.len() as i32;
        self.tips_csv.entries = entries;
        log::debug!("[trace-tips-csv] tips_csv_read {csv_name:?} count={count}");
        ExtCallOutcome::Value(count)
    }

    fn ext_tips_csv_get(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(3);
        if args.len() != 3 {
            return ExtCallOutcome::Block;
        }
        let (index, field, dst) = (args[0], args[1], args[2]);
        let Some(entry) = usize::try_from(index)
            .ok()
            .and_then(|i| self.tips_csv.entries.get(i))
            .cloned()
        else {
            return ExtCallOutcome::Value(0);
        };
        match field {
            0..=3 => {
                if is_dynamic_string_handle(dst) {
                    self.append_dynamic_string(dst, &entry.columns[field as usize]);
                }
                ExtCallOutcome::Value(entry.dic_no)
            }
            4 => ExtCallOutcome::Value(entry.kana_row),
            5 => ExtCallOutcome::Value(i32::from(entry.acc0)),
            6 => ExtCallOutcome::Value(i32::from(entry.acc1)),
            _ => ExtCallOutcome::Value(entry.dic_no),
        }
    }

    fn ext_tips_csv_search(&mut self, assets: &CoreAssets, nls: Nls) -> ExtCallOutcome {
        let args = self.pop_ext_args(1);
        let Some(&term_id) = args.first() else {
            return ExtCallOutcome::Block;
        };
        let term = self
            .resolve_script_string(term_id, assets, nls)
            .unwrap_or_default();
        let found = self
            .tips_csv
            .entries
            .iter()
            .position(|entry| entry.columns[0] == term)
            .map(|i| i as i32)
            .unwrap_or(-1);
        ExtCallOutcome::Value(found)
    }

    fn ext_tips_csv_sort(&mut self) -> ExtCallOutcome {
        self.tips_csv
            .entries
            .sort_by(|a, b| a.columns[1].cmp(&b.columns[1]));
        ExtCallOutcome::Value(1)
    }

    fn ext_tips_acc_set(&mut self) -> ExtCallOutcome {
        let args = self.pop_ext_args(3);
        if args.len() != 3 {
            return ExtCallOutcome::Block;
        }
        if self.tips_csv.entries.is_empty() {
            return ExtCallOutcome::Continue;
        }
        let (index, which, value) = (args[0], args[1], args[2]);
        let Some(entry) = usize::try_from(index)
            .ok()
            .and_then(|i| self.tips_csv.entries.get_mut(i))
        else {
            return ExtCallOutcome::Value(-1);
        };
        match which {
            0 | 5 => entry.acc0 = value as i8,
            1 | 6 => entry.acc1 = value as i8,
            _ => {}
        }
        ExtCallOutcome::Value(0)
    }

    fn ext_tips_acc_save(&mut self, resources: Option<&ResourceManager>) -> ExtCallOutcome {
        if let Some(manager) = resources {
            if let Some(path) = tips_acc_path(manager.root(), &self.tips_csv.acc_filename) {
                let mut out = Vec::with_capacity(self.tips_csv.entries.len() * 2);
                for entry in &self.tips_csv.entries {
                    out.push((entry.acc0 as u8).wrapping_add(b'0'));
                    out.push((entry.acc1 as u8).wrapping_add(b'0'));
                }
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&path, out) {
                    Ok(()) => Self::notify_retrom_system_save(manager.root()),
                    Err(err) => log::warn!("tips_acc_save failed for {path:?}: {err}"),
                }
            }
        }
        ExtCallOutcome::Value(1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::empty_core_assets;
    use super::*;

    #[test]
    fn tips_csv_read_search_get_acc_and_kana_row_work() {
        let root = std::env::temp_dir().join(format!(
            "sena_tips_csv_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let csv_text = "// comment line\r\nTermA,あいう,Cat1,DescA\r\nTermB,かきく,Cat2,DescB\r\n";
        let csv_bytes = Nls::ShiftJis.encode(csv_text).unwrap();
        std::fs::write(root.join("tips.csv"), csv_bytes).unwrap();
        let mut manager = ResourceManager::new(&root, Nls::ShiftJis);
        let (assets, _) = empty_core_assets(false);
        let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
        let csv_handle = vm.store_dynamic_string("tips.csv".into());
        let acc_handle = vm.store_dynamic_string("tips.acc".into());
        vm.stack = vec![777, acc_handle, csv_handle];
        assert_eq!(
            vm.dispatch_tips_csv_ext(82, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(2)
        );
        assert_eq!(vm.stack, [777]);

        // Search term B
        let query = vm.store_dynamic_string("TermB".into());
        vm.stack.push(query);
        assert_eq!(
            vm.dispatch_tips_csv_ext(84, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(1)
        );

        // Query kana_row (field 4) for index 0 ('あ' -> 0) and index 1 ('か' -> 1)
        vm.stack.extend([0, 4, 0]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(83, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(0)
        );
        vm.stack.extend([0, 4, 1]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(83, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(1)
        );

        // Read description (field 3) into dynamic string
        let dst = vm.store_dynamic_string(String::new());
        vm.stack.extend([dst, 3, 1]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(83, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(1)
        );
        assert_eq!(vm.resolve_script_string(dst, &assets, Nls::ShiftJis).as_deref(), Some("DescB"));

        // Set acc0/acc1, save, and reload
        vm.stack.extend([1, 5, 1]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(86, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(0)
        );
        vm.stack.extend([2, 6, 1]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(86, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(0)
        );
        assert_eq!(
            vm.dispatch_tips_csv_ext(87, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(1)
        );

        // Reload from disk and verify persisted flags
        vm.stack.extend([acc_handle, csv_handle]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(82, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(2)
        );
        vm.stack.extend([0, 5, 1]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(83, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(1)
        );
        vm.stack.extend([0, 6, 1]);
        assert_eq!(
            vm.dispatch_tips_csv_ext(83, &assets, Nls::ShiftJis, Some(&mut manager)),
            ExtCallOutcome::Value(2)
        );
        assert_eq!(vm.stack, [777]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parse_tips_csv_handles_sjis_halfwidth_katakana_lf_only_and_trailing_comments() {
        // Half-width katakana (0xB1 = 'ｱ', 0xB2 = 'ｲ') are single-byte in Shift-JIS
        // and must NOT consume the following comma or LF delimiter.
        let mut raw = Vec::new();
        raw.extend_from_slice(b"// header comment\n");
        raw.extend_from_slice(&[0xB1, 0xB2]); // ｱｲ
        raw.extend_from_slice(b",");
        raw.extend_from_slice(&Nls::ShiftJis.encode("あいう").unwrap());
        raw.extend_from_slice(b",tips00S,tips00B\n");
        raw.extend_from_slice(b"Term2,");
        raw.extend_from_slice(&Nls::ShiftJis.encode("かきく").unwrap());
        raw.extend_from_slice(b",tips01S,");
        raw.extend_from_slice(&[0xB3]); // ｳ directly before LF
        raw.extend_from_slice(b"\n// trailing comment\n");

        let entries = parse_tips_csv_bytes(&raw, Nls::ShiftJis, None);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].columns[0], "ｱｲ");
        assert_eq!(entries[0].columns[1], "あいう");
        assert_eq!(entries[0].columns[2], "tips00S");
        assert_eq!(entries[0].columns[3], "tips00B");
        assert_eq!(entries[0].kana_row, 0);
        assert_eq!(entries[1].columns[0], "Term2");
        assert_eq!(entries[1].columns[1], "かきく");
        assert_eq!(entries[1].columns[2], "tips01S");
        assert_eq!(entries[1].columns[3], "ｳ");
        assert_eq!(entries[1].kana_row, 1);
    }

    #[test]
    fn parse_tips_csv_decodes_utf8_overlay_under_shift_jis_and_splits_windows_acc_paths() {
        // UTF-8 CSV overlay under Shift-JIS VM NLS: the 3-character CJK term
        // below (9 UTF-8 bytes) ends with 0x99 (a Shift-JIS lead byte) directly
        // before ','; UTF-8 detection must preserve delimiter boundaries and
        // compute exact gojuon kana_row indices 0..=9.
        let utf8_csv = "\u{7532}\u{4e59}\u{4e19},\u{3076}\u{3052}\u{3044},tips00S,tips00B\r\n\
            \u{4e01}\u{620a},\u{3080}\u{3089}\u{304f}\u{3082},tips01S,tips01B\r\n\
            \u{5df1}\u{5e9a},\u{304a}\u{308a}\u{304c}\u{307f},tips02S,tips02B\r\n";
        let entries = parse_tips_csv_bytes(utf8_csv.as_bytes(), Nls::ShiftJis, None);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].columns[0], "\u{7532}\u{4e59}\u{4e19}");
        assert_eq!(entries[0].columns[1], "\u{3076}\u{3052}\u{3044}");
        assert_eq!(entries[0].columns[2], "tips00S");
        assert_eq!(entries[0].columns[3], "tips00B");
        assert_eq!(entries[0].kana_row, 5);
        assert_eq!(entries[1].columns[0], "\u{4e01}\u{620a}");
        assert_eq!(entries[1].kana_row, 6);
        assert_eq!(entries[2].columns[0], "\u{5df1}\u{5e9a}");
        assert_eq!(entries[2].kana_row, 0);

        let root = Path::new("/tmp/game");
        assert_eq!(
            tips_acc_path(root, "save\\TIPS.ACC"),
            Some(root.join("save/sena_rs/tips/tips.acc"))
        );
        assert_eq!(
            tips_acc_path(root, "\\tips.acc"),
            Some(root.join("save/sena_rs/tips/tips.acc"))
        );
    }
}
