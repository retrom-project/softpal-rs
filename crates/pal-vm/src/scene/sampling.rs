//! Minification for scene captures and native progress-save thumbnails.
use super::{SceneTexture, SpriteDraw};

pub(super) fn sample(texture: &SceneTexture, sprite: &SpriteDraw, at: [f32; 2]) -> [f32; 4] {
    let source = [
        sprite.src.w.abs() * texture.width as f32,
        sprite.src.h.abs() * texture.height as f32,
    ];
    let minified = sprite.dst.w.abs() + 0.001 < source[0] || sprite.dst.h.abs() + 0.001 < source[1];
    if !minified {
        let x = at[0]
            .floor()
            .clamp(0.0, texture.width.saturating_sub(1) as f32) as usize;
        let y = at[1]
            .floor()
            .clamp(0.0, texture.height.saturating_sub(1) as f32) as usize;
        let index = (y * texture.width as usize + x) * 4;
        return std::array::from_fn(|i| texture.pixels[index + i] as f32);
    }
    let max = [texture.width as i32 - 1, texture.height as i32 - 1];
    let low = [
        sprite.source_rect[0].clamp(0, max[0]),
        sprite.source_rect[1].clamp(0, max[1]),
    ];
    let high = [
        sprite.source_rect[2]
            .saturating_sub(1)
            .clamp(low[0], max[0]),
        sprite.source_rect[3]
            .saturating_sub(1)
            .clamp(low[1], max[1]),
    ];
    let position =
        std::array::from_fn::<_, 2, _>(|i| (at[i] - 0.5).clamp(low[i] as f32, high[i] as f32));
    let base = position.map(|x| x.floor() as i32);
    let fraction = [position[0] - base[0] as f32, position[1] - base[1] as f32];
    let alpha_weighted =
        !sprite.effective_blend_state().blend_disabled && matches!(sprite.render_mode, 0..=2);
    let mut sum = [0.0; 4];
    for y in 0..2 {
        for x in 0..2 {
            let sx = (base[0] + x).clamp(low[0], high[0]) as usize;
            let sy = (base[1] + y).clamp(low[1], high[1]) as usize;
            let index = (sy * texture.width as usize + sx) * 4;
            let weight = if x == 0 {
                1.0 - fraction[0]
            } else {
                fraction[0]
            } * if y == 0 {
                1.0 - fraction[1]
            } else {
                fraction[1]
            };
            let alpha = texture.pixels[index + 3] as f32;
            for channel in 0..3 {
                sum[channel] += texture.pixels[index + channel] as f32
                    * weight
                    * if alpha_weighted { alpha / 255.0 } else { 1.0 };
            }
            sum[3] += alpha * weight;
        }
    }
    if alpha_weighted {
        for channel in 0..3 {
            sum[channel] = if sum[3] > 0.0 {
                sum[channel] * 255.0 / sum[3]
            } else {
                0.0
            };
        }
    }
    sum
}
