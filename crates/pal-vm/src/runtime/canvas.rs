//! Native canvas creation and unblended rectangular pixel copies.
use super::*;

impl ScriptRuntime {
    pub(super) fn ext_sp_create(
        &mut self, assets: &CoreAssets, nls: Nls,
        resources: Option<&mut ResourceManager>, sprites: Option<&mut SpriteSystem>,
    ) -> ExtCallOutcome {
        let args = self.pop_ext_args(6);
        if args.len() != 6 { return ExtCallOutcome::Block; }
        let [slot, name, x, y, width, height] = args.try_into().unwrap();
        if !(-1..=128).contains(&slot) { return ExtCallOutcome::Value(0); }
        let Some(sprites) = sprites else { return ExtCallOutcome::Value(0); };
        if let Some(old) = self.game_sprites.remove(&slot) { sprites.release(old); }
        self.game_sprite_placements.remove(&slot);
        self.game_sprite_native_scales.remove(&slot);
        self.game_sprite_wrapper_visuals.remove(&slot);
        self.game_sprite_child_offsets.remove(&slot);
        self.game_sprite_vis_clip_slots.remove(&slot);
        self.game_sprite_pending_named_animations.remove(&slot);
        self.game_sprite_child_lanes.retain(|(parent, _), lane|
            *parent != slot && lane.child_slot != slot);
        self.clear_alpha_lanes_for_slot(slot);
        self.clear_pending_position_actions_for_slot(slot);
        if name == 0x0fff_ffff { return ExtCallOutcome::Value(1); }
        let Some(name) = self.resolve_resource_string(name, assets, nls) else {
            return ExtCallOutcome::Value(0);
        };
        let (width, height, pixels, source) = if let Some(color) = sprite_surface::parse_paint_color(&name) {
            if width <= 0 || height <= 0 { return ExtCallOutcome::Value(0); }
            let Some(bytes) = (width as usize).checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4)).filter(|&n| n <= CHECKPOINT_SPRITE_BYTES_CAP)
            else { return ExtCallOutcome::Value(0); };
            let rgba = PalColor(color).to_rgba_u8();
            (width as u32, height as u32, rgba.repeat(bytes / 4), format!("sp_create:{slot}"))
        } else {
            let Some(resources) = resources else { return ExtCallOutcome::Value(0); };
            let Ok(asset) = open_resource_variant(resources, &name, IMAGE_EXTENSIONS) else {
                return ExtCallOutcome::Value(0);
            };
            let Ok(image) = decode_asset_image(resources, &asset) else {
                return ExtCallOutcome::Value(0);
            };
            (image.width, image.height, image.rgba, asset.name)
        };
        let (logical_width, logical_height) = self.logical_size();
        let Some(handle) = sprites.create_rgba_sprite(width, height, pixels,
            PalVec3::new(scale_script_x(x, logical_width), scale_script_y(y, logical_height), 0),
            game_sprite_priority(slot, self.sprite_priority_cursor), source)
        else { return ExtCallOutcome::Value(0); };
        self.game_sprites.insert(slot, handle);
        log::debug!("[trace-sprite] sp_create slot={slot} name={name:?} pos=({x},{y}) size={width}x{height}");
        ExtCallOutcome::Value(1)
    }

    pub(super) fn ext_sp_bitblt(&mut self, sprites: Option<&mut SpriteSystem>) -> ExtCallOutcome {
        let args = self.pop_ext_args(9);
        if args.len() != 9 { return ExtCallOutcome::Block; }
        let [destination, x, y, width, height, source, sx, sy, lane] = args.try_into().unwrap();
        if !(-1..=128).contains(&destination) || !(-1..=128).contains(&source)
            || !(-1..=8).contains(&lane) { return ExtCallOutcome::Value(0); }
        if let (Some(sprites), Some(&dst), Some(&src)) =
            (sprites, self.game_sprites.get(&destination), self.game_sprites.get(&source)) {
            sprites.copy_sprite_rgba(dst, x, y, src, sx, sy, width, height);
        }
        ExtCallOutcome::Value(1)
    }
}
