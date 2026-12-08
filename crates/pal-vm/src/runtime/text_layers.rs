//! Engine-owned ADV window sprites are separate from scene and button slots.
use super::*;

impl ScriptRuntime {
    pub(super) fn adv_window_layer(&self, index: u16) -> Option<SpriteHandle> {
        // MAJOKOI.exe 0x42F980 reserves IDs 0..15 for window internals.
        // 0x4255E0 allocates base=0, body=4, name=5 and mode-1 body=6.
        // The portable wait indicator uses the first of the native icon lanes.
        match index {
            0 => self.text_state.base_sprite,
            1 => self.text_state.wait_sprite,
            4 if self.text_state.init_mode() != 1 => self.text_state.sprite,
            5 => self.text_state.name_sprite,
            6 if self.text_state.init_mode() == 1 => self.text_state.sprite,
            _ => None,
        }
    }

    pub(super) fn release_adv_auxiliary_layers(&mut self, sprites: &mut SpriteSystem) {
        for handle in [self.text_state.base_sprite.take(), self.text_state.wait_sprite.take()]
            .into_iter().flatten()
        {
            sprites.release(handle);
        }
    }

    pub(super) fn hide_adv_auxiliary_layers(&self, sprites: &mut SpriteSystem) {
        for handle in [self.text_state.base_sprite, self.text_state.wait_sprite]
            .into_iter().flatten()
        {
            sprites.view_ctrl(handle, false);
        }
    }

    pub(super) fn sync_adv_auxiliary_layers(
        &mut self,
        sprites: &mut SpriteSystem,
        rebuilt: bool,
        wait_mark: Option<(u32, u32, Vec<u8>, u32, u32)>,
        text_priority: i32,
    ) {
        let Some(cache) = &self.text_state.render_cache else { return; };
        let base_priority = adv_text_render_priority(self.sprite_priority_cursor);
        let wait_priority = text_priority.saturating_add(1);
        if let Some(handle) = self.text_state.base_sprite {
            if rebuilt {
                sprites.replace_sprite_surface(handle, cache.panel_width, cache.panel_height,
                    cache.panel_rgba.clone(), "adv:base".to_owned());
                sprites.set_pos(handle, cache.sprite_x, cache.sprite_y, 0);
            }
            sprites.set_priority(handle, base_priority);
            sprites.view_ctrl(handle, true);
        } else {
            self.text_state.base_sprite = sprites.create_rgba_sprite(
                cache.panel_width, cache.panel_height, cache.panel_rgba.clone(),
                PalVec3::new(cache.sprite_x, cache.sprite_y, 0), base_priority, "adv:base");
        }
        if let Some((width, height, rgba, x, y)) = wait_mark {
            let x = cache.sprite_x.saturating_add(cache.text_origin_x.saturating_add(x) as i32);
            let y = cache.sprite_y.saturating_add(cache.text_origin_y.saturating_add(y).saturating_add(4) as i32);
            if let Some(handle) = self.text_state.wait_sprite {
                sprites.replace_sprite_surface(handle, width, height, rgba, "adv:wait".to_owned());
                sprites.set_pos(handle, x, y, 0);
                sprites.set_priority(handle, wait_priority);
                sprites.view_ctrl(handle, true);
            } else {
                self.text_state.wait_sprite = sprites.create_rgba_sprite(width, height, rgba,
                    PalVec3::new(x, y, 0), wait_priority, "adv:wait");
            }
        } else if let Some(handle) = self.text_state.wait_sprite {
            sprites.view_ctrl(handle, false);
        }
    }
}
