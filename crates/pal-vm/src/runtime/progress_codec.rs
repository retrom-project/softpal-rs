//! Compact persistent progress. Immutable content stays in the game archives;
//! mutable canvases use lossless images. This is not a host/WASM memory dump.
use super::*;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Error, ErrorKind, Result};

type SurfaceKey = (u32, u32, [u8; 32]);

fn invalid(message: impl ToString) -> Error {
    Error::new(ErrorKind::InvalidData, message.to_string())
}

pub(super) struct SurfaceWriter<'a> {
    resources: Option<&'a mut ResourceManager>,
    assets: BTreeMap<String, Option<(String, DecodedImage)>>,
    shared: BTreeMap<SurfaceKey, u32>,
    decoded_bytes: usize,
}

impl<'a> SurfaceWriter<'a> {
    pub(super) fn new(resources: Option<&'a mut ResourceManager>) -> Self {
        Self {
            resources,
            assets: BTreeMap::new(),
            shared: BTreeMap::new(),
            decoded_bytes: 0,
        }
    }

    pub(super) fn write(
        &mut self,
        out: &mut Vec<u8>,
        width: u32,
        height: u32,
        pixels: &[u8],
        source: &str,
    ) -> Result<()> {
        validate_saved_rgba(width, height, pixels)?;
        let digest: [u8; 32] = Sha256::digest(pixels).into();
        let key = (width, height, digest);
        if let Some(&id) = self.shared.get(&key) {
            write_u32(out, 3)?;
            return write_u32(out, id);
        }
        self.decoded_bytes = self
            .decoded_bytes
            .checked_add(pixels.len())
            .filter(|&total| total <= CHECKPOINT_SPRITE_BYTES_CAP)
            .ok_or_else(|| invalid("progress surfaces exceed decoded budget"))?;
        self.shared.insert(key, self.shared.len() as u32);
        if pixels.chunks_exact(4).all(|pixel| pixel == &pixels[..4]) {
            write_u32(out, 0)?;
            out.extend_from_slice(&pixels[..4]);
            return Ok(());
        }
        // A source name is only a candidate. Paint, copies, movie frames and
        // cumulative filters must never silently revert to an unmodified asset.
        if !source.is_empty() && self.resources.is_some() {
            let asset = self.assets.entry(source.to_owned()).or_insert_with(|| {
                let manager = self.resources.as_deref_mut()?;
                let asset = open_resource_variant(manager, source, IMAGE_EXTENSIONS).ok()?;
                let image = decode_asset_image(manager, &asset).ok()?;
                Some((asset.name, image))
            });
            if let Some((name, image)) = asset {
                if image.width == width && image.height == height && image.rgba == pixels {
                    write_u32(out, 1)?;
                    write_name(out, name)?;
                    out.extend_from_slice(&digest);
                    return Ok(());
                }
            }
        }
        write_u32(out, 2)?;
        let mut image = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut image, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().map_err(invalid)?;
            writer.write_image_data(pixels).map_err(invalid)?;
        }
        write_bytes(out, &image, CHECKPOINT_SPRITE_BYTES_CAP + 1024 * 1024)
    }
}

pub(super) struct SurfaceReader<'a> {
    resources: Option<&'a mut ResourceManager>,
    shared: Vec<(u32, u32, Arc<Vec<u8>>)>,
    decoded_bytes: usize,
}

impl<'a> SurfaceReader<'a> {
    pub(super) fn new(resources: Option<&'a mut ResourceManager>) -> Self {
        Self {
            resources,
            shared: Vec::new(),
            decoded_bytes: 0,
        }
    }

    pub(super) fn read(
        &mut self,
        reader: &mut impl Read,
        width: u32,
        height: u32,
    ) -> Result<Arc<Vec<u8>>> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|count| count.checked_mul(4))
            .filter(|&count| count != 0 && count <= CHECKPOINT_SPRITE_BYTES_CAP)
            .ok_or_else(|| invalid("invalid progress surface dimensions"))?;
        let kind = read_u32_from(reader)?;
        if kind == 3 {
            let id = read_u32_from(reader)? as usize;
            let (w, h, pixels) = self
                .shared
                .get(id)
                .ok_or_else(|| invalid("invalid shared progress surface"))?;
            if (*w, *h) != (width, height) {
                return Err(invalid("shared progress surface dimensions mismatch"));
            }
            return Ok(pixels.clone());
        }
        self.decoded_bytes = self
            .decoded_bytes
            .checked_add(expected)
            .filter(|&total| total <= CHECKPOINT_SPRITE_BYTES_CAP)
            .ok_or_else(|| invalid("progress surfaces exceed decoded budget"))?;
        let pixels = match kind {
            0 => {
                let mut color = [0; 4];
                reader.read_exact(&mut color)?;
                color.repeat(expected / 4)
            }
            1 => {
                let name = read_name(reader)?;
                let mut digest = [0; 32];
                reader.read_exact(&mut digest)?;
                let manager = self
                    .resources
                    .as_deref_mut()
                    .ok_or_else(|| invalid("game resources required to load progress"))?;
                let asset = manager.open(&name).map_err(invalid)?;
                let image = decode_asset_image(manager, &asset).map_err(invalid)?;
                if (image.width, image.height) != (width, height)
                    || <[u8; 32]>::from(Sha256::digest(&image.rgba)) != digest
                {
                    return Err(invalid("saved game resource content mismatch"));
                }
                image.rgba
            }
            2 => {
                let image = read_bytes_capped(reader, CHECKPOINT_SPRITE_BYTES_CAP + 1024 * 1024)?;
                let mut decoder = png::Decoder::new(Cursor::new(image));
                decoder.set_limits(png::Limits {
                    bytes: CHECKPOINT_SPRITE_BYTES_CAP,
                });
                let mut png = decoder.read_info().map_err(invalid)?;
                let info = png.info();
                if (info.width, info.height) != (width, height)
                    || info.color_type != png::ColorType::Rgba
                    || info.bit_depth != png::BitDepth::Eight
                    || png.output_buffer_size() != expected
                {
                    return Err(invalid("saved canvas dimensions/format mismatch"));
                }
                let mut pixels = vec![0; expected];
                png.next_frame(&mut pixels).map_err(invalid)?;
                pixels
            }
            _ => return Err(invalid("invalid progress surface kind")),
        };
        validate_saved_rgba(width, height, &pixels)?;
        let pixels = Arc::new(pixels);
        self.shared.push((width, height, pixels.clone()));
        Ok(pixels)
    }
}

pub(super) fn write_name(out: &mut Vec<u8>, name: &str) -> Result<()> {
    if name.len() > 4096 {
        return Err(invalid("progress source name too long"));
    }
    write_bytes(out, name.as_bytes(), 4096)
}

pub(super) fn read_name(reader: &mut impl Read) -> Result<String> {
    String::from_utf8(read_bytes_capped(reader, 4096)?).map_err(invalid)
}

/// Keep exact bank lengths and every nonzero word, including high addresses.
/// Zero runs use a pair of indices instead of persisting unused VM capacity.
pub(super) fn write_words(out: &mut Vec<u8>, values: &[i32]) -> Result<()> {
    write_u32(out, values.len() as u32)?;
    let mut runs = Vec::new();
    let mut at = 0;
    while at < values.len() {
        if values[at] == 0 {
            at += 1;
            continue;
        }
        let start = at;
        while at < values.len() && values[at] != 0 {
            at += 1;
        }
        runs.push((start, at));
    }
    // Alternating zero/nonzero banks are cheaper as dense words.
    let sparse_bytes = runs
        .iter()
        .map(|&(start, end)| 8 + 4 * (end - start))
        .sum::<usize>();
    if sparse_bytes >= values.len() * 4 {
        write_u32(out, u32::MAX)?;
        for &value in values {
            write_i32(out, value)?;
        }
    } else {
        write_u32(out, runs.len() as u32)?;
        for (start, end) in runs {
            write_u32(out, start as u32)?;
            write_u32(out, (end - start) as u32)?;
            for &value in &values[start..end] {
                write_i32(out, value)?;
            }
        }
    }
    Ok(())
}

pub(super) fn read_words(reader: &mut impl Read, cap: usize) -> Result<Vec<i32>> {
    let len = read_u32_from(reader)? as usize;
    if len > cap {
        return Err(invalid("progress word bank exceeds limit"));
    }
    let count = read_u32_from(reader)?;
    let mut values = vec![0; len];
    if count == u32::MAX {
        for value in &mut values {
            *value = read_i32_from(reader)?;
        }
    } else {
        if count as usize > len {
            return Err(invalid("invalid progress word run count"));
        }
        let mut previous_end = 0;
        for _ in 0..count {
            let start = read_u32_from(reader)? as usize;
            let count = read_u32_from(reader)? as usize;
            let end = start
                .checked_add(count)
                .filter(|&end| end <= len)
                .ok_or_else(|| invalid("invalid progress word run"))?;
            if start < previous_end || count == 0 {
                return Err(invalid("overlapping or empty progress word run"));
            }
            for value in &mut values[start..end] {
                *value = read_i32_from(reader)?;
            }
            previous_end = end;
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) {
        let mut encoder = png::Encoder::new(File::create(path).unwrap(), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(pixels)
            .unwrap();
    }

    #[test]
    fn progress_reopens_assets_after_fresh_launch_and_preserves_modified_pixels() {
        let root = std::env::temp_dir().join(format!(
            "pal-progress-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let (width, height) = (1280, 720);
        let pixels: Vec<u8> = (0..width * height)
            .flat_map(|i| {
                [
                    (i % 251) as u8,
                    ((i / width) % 239) as u8,
                    (i % 137) as u8,
                    255,
                ]
            })
            .collect();
        let image_path = root.join("owned.png");
        write_png(&image_path, width, height, &pixels);
        let mut manager = ResourceManager::new(&root, Nls::ShiftJis);
        let mut vm = ScriptRuntime::boot(0x1000, ScriptRuntimeConfig::default());
        vm.vars[DEFAULT_VAR_COUNT - 1] = -123;
        let mut sprites = SpriteSystem::new();
        let handle = sprites
            .create_rgba_sprite(
                width,
                height,
                pixels.clone(),
                PalVec3::new(23, 45, 7),
                10,
                "owned.png",
            )
            .unwrap();
        vm.game_sprites.insert(0, handle);
        let original = vm.capture_resumable_scene(Some(&sprites));
        let path = vm
            .write_original_save_using(&root, 0, &original, Nls::ShiftJis, Some(&mut manager))
            .unwrap();
        assert!(
            std::fs::metadata(&path).unwrap().len() < 128 * 1024,
            "immutable scene content must remain in the game's resources"
        );
        drop(manager);
        drop(vm);
        drop(sprites);
        let mut manager = ResourceManager::new(&root, Nls::ShiftJis);
        let restored = read_runtime_save_snapshot_using(&root, 0, Some(&mut manager)).unwrap();
        let mut fresh = ScriptRuntime::boot(0, ScriptRuntimeConfig::default());
        let (assets, _) = super::super::tests::empty_core_assets(false);
        let mut sprites = SpriteSystem::new();
        fresh.restore_game_save(restored, Some(&mut sprites), &assets);
        assert_eq!(fresh.pc, 0x1000);
        assert_eq!(fresh.vars[DEFAULT_VAR_COUNT - 1], -123);
        let handle = fresh.game_sprites[&0];
        assert_eq!(sprites.get(handle).unwrap().source_name, "owned.png");
        assert_eq!(sprites.get(handle).unwrap().position.x, 23.0);
        assert_eq!(
            &*sprites
                .surface(sprites.get(handle).unwrap().surface)
                .unwrap()
                .pixels,
            &pixels
        );

        // Mutating an asset-backed canvas must persist the changed pixels and
        // the unfiltered reset image, rather than treating its name as proof.
        sprites.set_option(handle, 2);
        sprites.paint_rect(handle, Some(PalRect::new(0, 0, 2, 2)), PalColor(0xff123456));
        let changed = fresh.capture_resumable_scene(Some(&sprites));
        fresh
            .write_original_save_using(&root, 1, &changed, Nls::ShiftJis, Some(&mut manager))
            .unwrap();
        let loaded = read_runtime_save_snapshot_using(&root, 1, Some(&mut manager)).unwrap();
        assert_eq!(loaded.sprites[0].rgba, changed.sprites[0].rgba);
        assert_ne!(&*loaded.sprites[0].rgba, &pixels);
        fresh.restore_game_save(loaded, Some(&mut sprites), &assets);
        let handle = fresh.game_sprites[&0];
        sprites.set_option(handle, 0);
        assert_eq!(
            &*sprites
                .surface(sprites.get(handle).unwrap().surface)
                .unwrap()
                .pixels,
            &pixels
        );

        std::fs::remove_file(&image_path).unwrap();
        assert!(read_runtime_save_snapshot_using(&root, 0, Some(&mut manager)).is_err());
        write_png(
            &image_path,
            width,
            height,
            &[1, 2, 3, 255].repeat((width * height) as usize),
        );
        assert!(
            read_runtime_save_snapshot_using(&root, 0, Some(&mut manager)).is_err(),
            "a different game image must not silently replace the saved scene"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn surface_sharing_checks_dimensions_and_sparse_words_reject_overlap() {
        let mut writer = SurfaceWriter::new(None);
        let mut bytes = Vec::new();
        writer
            .write(&mut bytes, 2, 1, &[1, 2, 3, 4, 5, 6, 7, 8], "")
            .unwrap();
        writer
            .write(&mut bytes, 2, 1, &[1, 2, 3, 4, 5, 6, 7, 8], "")
            .unwrap();
        let mut reader = SurfaceReader::new(None);
        let mut input = bytes.as_slice();
        let first = reader.read(&mut input, 2, 1).unwrap();
        let second = reader.read(&mut input, 2, 1).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        let mut reader = SurfaceReader::new(None);
        let mut input = bytes.as_slice();
        reader.read(&mut input, 2, 1).unwrap();
        assert!(reader.read(&mut input, 1, 2).is_err());
        for words in [
            vec![0; 65536],
            vec![-1; 17],
            (0..100).map(|i| i % 2).collect(),
        ] {
            let mut bytes = Vec::new();
            write_words(&mut bytes, &words).unwrap();
            assert_eq!(read_words(&mut bytes.as_slice(), 65536).unwrap(), words);
        }
        let words: Vec<u8> = [4_u32, 2, 1, 1, 42, 1, 1, 43]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        assert!(read_words(&mut words.as_slice(), 65536).is_err());
    }
}
