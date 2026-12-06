use super::*;
use ab_glyph::VariableFont;

const VARIABLE: &[u8] = include_bytes!("../../tests/fixtures/regular-weight-variable.ttf");
const LATIN_VARIABLE: &[u8] =
    include_bytes!("../../tests/fixtures/regular-weight-latin-variable.ttf");

fn variable_reference(bytes: &'static [u8], weight: f32) -> FontRef<'static> {
    let mut font = FontRef::try_from_slice(bytes).unwrap();
    assert!(font.set_variation(b"wght", weight));
    font
}

#[test]
fn external_variable_face_uses_regular_weight_for_body_and_outline() {
    let mut actual = PalFontSystem::new();
    assert!(actual.load_external_font(VARIABLE.to_vec()));
    actual.set_color(0xff00_0000, 0xffff_ffff);
    let mut regular = actual.clone();
    regular.fallback.font = variable_reference(VARIABLE, 400.0);
    let mut thin = actual.clone();
    thin.fallback.font = FontRef::try_from_slice(VARIABLE).unwrap();
    assert_eq!(thin.fallback.font.variations()[0].default_value, 100.0);
    for size in [18, 28] {
        for effect in [0, 1, 2] {
            for system in [&mut actual, &mut regular, &mut thin] {
                system.set_font_size(size);
                system.set_effect(effect);
            }
            let expected = regular.rasterize("A\u{4e2d}");
            assert_ne!(expected, thin.rasterize("A\u{4e2d}"));
            assert!(
                actual.rasterize("A\u{4e2d}") == expected,
                "normal text must use weight 400 at size {size}, effect {effect}"
            );
        }
    }
}

#[test]
fn secondary_variable_face_keeps_regular_weight_across_primary_replacements() {
    let mut actual = PalFontSystem::new();
    actual.fallback = PalFontFallback::from_ttf_bytes(VARIABLE.to_vec()).unwrap();
    for _ in 0..2 {
        assert!(actual.load_external_font(LATIN_VARIABLE.to_vec()));
        assert_eq!(actual.fallback.font.glyph_id('\u{4e2d}').0, 0);
        assert_ne!(
            actual.fallback.font_for('\u{4e2d}').glyph_id('\u{4e2d}').0,
            0
        );
        let mut regular = actual.clone();
        regular.fallback.font = variable_reference(LATIN_VARIABLE, 400.0);
        regular.fallback.secondary = Some(variable_reference(VARIABLE, 400.0));
        assert!(
            actual.rasterize("A\u{4e2d}") == regular.rasterize("A\u{4e2d}"),
            "secondary glyphs must retain regular weight after primary replacement"
        );
    }
}

#[test]
fn static_face_keeps_its_original_metrics_and_pixels() {
    let actual = PalFontFallback::from_ttf_bytes(DEFAULT_TTF_BYTES.to_vec()).unwrap();
    let raw = FontRef::try_from_slice(DEFAULT_TTF_BYTES).unwrap();
    assert!(raw.variations().is_empty());
    let reference = PalFontFallback {
        font: raw,
        secondary: None,
    };
    for size in [18.0, 28.0] {
        assert_eq!(
            actual.measure_line("A\u{4e2d}", size),
            reference.measure_line("A\u{4e2d}", size)
        );
        assert_eq!(
            actual.rasterize_line("A\u{4e2d}", size, [255; 4]),
            reference.rasterize_line("A\u{4e2d}", size, [255; 4])
        );
    }
}
