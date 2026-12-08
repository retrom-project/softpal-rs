//! Regression tests for cross-generation SoftPAL bytecode audit fixes
//! verified against PAL 224..300 native Game.exe binaries.
use super::tests::empty_core_assets;
use super::*;

fn call_ext(
    vm: &mut ScriptRuntime,
    assets: &CoreAssets,
    points: &PointTable,
    category: u16,
    index: u16,
    args: &[i32],
    sprites: Option<&mut SpriteSystem>,
    audio: Option<&mut AudioSystem>,
) -> ExtCallOutcome {
    vm.stack.extend(args.iter().rev().copied());
    vm.dispatch_extcall(category, index, &[], assets, points, None, sprites, None, audio, None)
}

#[test]
fn category_guarded_name_dispatch_prevents_spillover_hijacks() {
    let (assets, points) = empty_core_assets(false);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let mut sprites = SpriteSystem::new();

    // Create two 4x4 sprites for 3:63 sp_boxblur: a white pixel at (1,1) on black.
    let mut src_px = vec![0u8; 4 * 4 * 4];
    src_px[(4 + 1) * 4..((4 + 1) * 4 + 4)].copy_from_slice(&[255, 255, 255, 255]);
    let src_h = sprites
        .create_rgba_sprite(4, 4, src_px, PalVec3::new(0, 0, 0), 1, "src")
        .unwrap();
    let dst_h = sprites
        .create_rgba_sprite(4, 4, vec![0u8; 4 * 4 * 4], PalVec3::new(0, 0, 0), 2, "dst")
        .unwrap();
    vm.game_sprites.insert(1, src_h);
    vm.game_sprites.insert(2, dst_h);

    // 3:63 was previously hijacked by `historybegin` (pop 0, opens history!).
    vm.stack = vec![777];
    let out = call_ext(&mut vm, &assets, &points, 3, 63, &[2, 1, 1, 1, 0, 0], Some(&mut sprites), None);
    assert_eq!(out, ExtCallOutcome::Value(1));
    assert_eq!(vm.stack, [777], "3:63 must pop all 6 arguments");
    assert!(!vm.history_state.active, "3:63 must never trigger history_begin");
    let dst_surface = sprites.surface(sprites.get(dst_h).unwrap().surface).unwrap();
    let blurred = dst_surface.to_scene_texture();
    assert!(
        blurred.pixels[(4 + 1) * 4] > 0 && blurred.pixels[(4 + 1) * 4] < 255,
        "box blur should average the impulse pixel with neighbors"
    );

    // 18:115 was previously hijacked by `run_no_wait` (pop 0, sets no_wait_latch!).
    let log_str = vm.store_dynamic_string("entry".into());
    let out = call_ext(&mut vm, &assets, &points, 18, 115, &[log_str], None, None);
    assert_eq!(out, ExtCallOutcome::Value(1));
    assert_eq!(vm.stack, [777], "18:115 must pop 1 argument");
    assert!(!vm.run_pipeline.no_wait_latch, "18:115 must not hijack run_no_wait");

    // 18:123 has spilled-over name "random" in opcodes.rs; must NOT hijack 20:0.
    let out = call_ext(&mut vm, &assets, &points, 18, 123, &[], None, None);
    assert_eq!(out, ExtCallOutcome::Skip);
    assert_eq!(vm.stack, [777]);
}

#[test]
fn sp_set_pos_two_arg_preset_and_four_arg_fallback() {
    let (mut assets, points) = empty_core_assets(false);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    vm.fallback_logical_size = Some((800, 600));
    let mut sprites = SpriteSystem::new();
    let handle = sprites
        .create_rgba_sprite(100, 200, vec![255; 100 * 200 * 4], PalVec3::new(0, 0, 0), 1, "chr")
        .unwrap();
    vm.game_sprites.insert(6, handle);

    // Default / 2-arg preset: preset 0 -> x = -w (-100), y = 600 - 200 (400)
    vm.stack = vec![999];
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 3, 4, &[6, 0], Some(&mut sprites), None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(vm.stack, [999]);
    let pos = sprites.position(handle).unwrap();
    assert_eq!((pos.x as i32, pos.y as i32), (-100, 400));

    // preset 5 (center): (5 - 1) * (800 / 8) - 100 / 2 = 400 - 50 = 350
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 3, 4, &[6, 5], Some(&mut sprites), None),
        ExtCallOutcome::Value(1)
    );
    let pos = sprites.position(handle).unwrap();
    assert_eq!((pos.x as i32, pos.y as i32), (350, 400));

    // preset 10 (right offscreen): x = logical_w (800)
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 3, 4, &[6, 10], Some(&mut sprites), None),
        ExtCallOutcome::Value(1)
    );
    let pos = sprites.position(handle).unwrap();
    assert_eq!((pos.x as i32, pos.y as i32), (800, 400));

    // 4-arg fallback when script_arity(3, 4) == Some(4)
    assets.script_extcall_arities.insert((3, 4), 4);
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 3, 4, &[6, 12, 34, 5], Some(&mut sprites), None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(vm.stack, [999]);
    let pos = sprites.position(handle).unwrap();
    assert_eq!((pos.x as i32, pos.y as i32, pos.z as i32), (12, 34, 5));
}

#[test]
fn sp_cls_transition_three_arg_and_legacy_eight_arg_is_cg_viewed() {
    let (mut assets, points) = empty_core_assets(false);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let mut sprites = SpriteSystem::new();
    let handle = sprites
        .create_rgba_sprite(16, 16, vec![255; 16 * 16 * 4], PalVec3::new(0, 0, 0), 1, "bg")
        .unwrap();
    vm.game_sprites.insert(3, handle);

    // Modern 3-arg sp_cls_transition(slot, effect, duration)
    assets.script_extcall_arities.insert((3, 13), 3);
    vm.stack = vec![555];
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 3, 13, &[3, 1, 500], Some(&mut sprites), None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(vm.stack, [555]);
    assert!(!vm.game_sprites.contains_key(&3));

    // Legacy PAL 224 8-arg is_cg_viewed
    assets.script_extcall_arities.insert((3, 13), 8);
    let sentinel = 0x0FFF_FFFF;
    assert_eq!(
        call_ext(
            &mut vm,
            &assets,
            &points,
            3,
            13,
            &[42, sentinel, sentinel, sentinel, sentinel, sentinel, sentinel, sentinel],
            Some(&mut sprites),
            None
        ),
        ExtCallOutcome::Value(0)
    );
    assert_eq!(vm.stack, [555]);
    vm.mark_resource_accessed(42, "EV01A");
    assert_eq!(
        call_ext(
            &mut vm,
            &assets,
            &points,
            3,
            13,
            &[42, sentinel, sentinel, sentinel, sentinel, sentinel, sentinel, sentinel],
            Some(&mut sprites),
            None
        ),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(vm.stack, [555]);
}

#[test]
fn access_flags_18_12_14_40_and_15_3_follow_native_two_bit_lifecycle() {
    let (mut assets, points) = empty_core_assets(false);
    assets.script_extcall_arities.insert((18, 12), 8);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let s = 0x0FFF_FFFF;
    let cg_name = vm.store_dynamic_string("cg_001.pgd".into());

    vm.stack = vec![888];
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 12, &[cg_name, s, s, s, s, s, s, s], None, None),
        ExtCallOutcome::Value(0)
    );
    // Resource load transitions 0 -> 3 (SEEN | NEW)
    vm.mark_resource_accessed(100, "cg_001.pgd");
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 12, &[cg_name, s, s, s, s, s, s, s], None, None),
        ExtCallOutcome::Value(3)
    );
    // 18:14 update_access clears NEW bit: 3 -> 1
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 14, &[cg_name], None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 12, &[cg_name, s, s, s, s, s, s, s], None, None),
        ExtCallOutcome::Value(1)
    );
    // Re-loading an already seen resource keeps 1 (does not re-add NEW)
    vm.mark_resource_accessed(100, "cg_001.pgd");
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 12, &[cg_name, s, s, s, s, s, s, s], None, None),
        ExtCallOutcome::Value(1)
    );
    // 18:40 access_clear resets to 0
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 40, &[cg_name], None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 12, &[cg_name, s, s, s, s, s, s, s], None, None),
        ExtCallOutcome::Value(0)
    );
    // 15:3 unlocks all
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 15, 3, &[], None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 12, &[cg_name, s, s, s, s, s, s, s], None, None),
        ExtCallOutcome::Value(3)
    );
    assert_eq!(vm.stack, [888]);
}

#[test]
fn bgm_queries_font_color_bgv_auto_volume_and_history_icons_stack_discipline() {
    let (mut assets, points) = empty_core_assets(false);
    assets.script_extcall_arities.insert((9, 55), 1);
    assets.script_extcall_arities.insert((13, 23), 2);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let mut audio = AudioSystem::new(crate::audio::AudioConfig { enabled: false }).unwrap();

    vm.stack = vec![777];
    // 4:16 get_bgm_status(ch) pops 1, returns -1 when no channel active
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 4, 16, &[-1], None, Some(&mut audio)),
        ExtCallOutcome::Value(-1)
    );
    // 4:17 get_bgm_pos(ch, param) pops 2, returns -1 when no channel active
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 4, 17, &[-1, 3], None, Some(&mut audio)),
        ExtCallOutcome::Value(-1)
    );
    // 4:5 bgm_set_volume_users(slot, percent, fade_ms) pops 3
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 4, 5, &[0, 65, 250], None, Some(&mut audio)),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(vm.bgm_user_volume_percent.get(&0), Some(&65));

    // 9:55 get_font_color(0=primary, 1=outline)
    vm.font_state.set_color(0x0011_2233, 0x0044_5566);
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 9, 55, &[0], None, None),
        ExtCallOutcome::Value(0x0011_2233)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 9, 55, &[1], None, None),
        ExtCallOutcome::Value(0x0044_5566)
    );

    // 13:23 set_bgv_auto_volume(ch, prefix) pops 2
    let pfx = vm.store_dynamic_string("BGV_A".into());
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 13, 23, &[2, pfx], None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(vm.bgv_auto_volume_prefixes.get(&2).map(String::as_str), Some("BGV_A"));
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 13, 23, &[-1, pfx], None, None),
        ExtCallOutcome::Value(0)
    );

    // 14:19 history_set_face_sound_release pops 0 without registered_softpal
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 14, 19, &[], None, Some(&mut audio)),
        ExtCallOutcome::Continue
    );

    // 9:57/58/59 history skip target queries
    assert_eq!(call_ext(&mut vm, &assets, &points, 9, 59, &[], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 9, 57, &[4096], None, None), ExtCallOutcome::Continue);
    assert_eq!(call_ext(&mut vm, &assets, &points, 9, 59, &[], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 9, 58, &[], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 9, 59, &[], None, None), ExtCallOutcome::Value(0));

    assert_eq!(vm.stack, [777]);
}

#[test]
fn stack_ptr_string_helpers_buttons_and_get_text_work_without_registered_profile() {
    let (mut assets, points) = empty_core_assets(false);
    // TEXT.DAT records carry a 4-byte numeric header before the NUL-terminated text.
    assets.text_dat.bytes = b"\0\0\0\0Alice\0\0\0\0\0Hello world\0\0\0\0\0vo_01\0".to_vec();
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let mut sprites = SpriteSystem::new();

    // 15:8 get_stack_ptr / 15:9 set_stack_ptr
    vm.stack = vec![10, 20, 30];
    assert_eq!(call_ext(&mut vm, &assets, &points, 15, 8, &[], None, None), ExtCallOutcome::Value(3));
    assert_eq!(call_ext(&mut vm, &assets, &points, 15, 9, &[1], None, None), ExtCallOutcome::Continue);
    assert_eq!(vm.stack, [10]);

    // 2:35 get_text(dst_name, dst_voice, dst_text)
    // Offsets: 0 -> "Alice", 10 -> "Hello world", 26 -> "vo_01"
    vm.text_state.last_text_args = [0, 10, 0, 26];
    let dn = vm.store_dynamic_string(String::new());
    let dv = vm.store_dynamic_string(String::new());
    let dt = vm.store_dynamic_string(String::new());
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 2, 35, &[dn, dv, dt], None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(vm.resolve_script_string(dn, &assets, Nls::ShiftJis).as_deref(), Some("Alice"));
    assert_eq!(vm.resolve_script_string(dv, &assets, Nls::ShiftJis).as_deref(), Some("vo_01"));
    assert_eq!(vm.resolve_script_string(dt, &assets, Nls::ShiftJis).as_deref(), Some("Hello world"));

    // 18:59 strcat, 18:57 strcut, 18:107 strlen, 18:109 stricmp, 18:119 substr, 18:19 time/10
    let s1 = vm.store_dynamic_string("AbC".into());
    let s2 = vm.store_dynamic_string("dEf".into());
    let s3 = vm.store_dynamic_string("abcdef".into());
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 59, &[s1, s2], None, None), ExtCallOutcome::Continue);
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 109, &[s1, s3], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 107, &[s1], None, None), ExtCallOutcome::Value(6));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 57, &[s1, 4], None, None), ExtCallOutcome::Value(6));
    assert_eq!(vm.resolve_script_string(s1, &assets, Nls::ShiftJis).as_deref(), Some("AbCd"));
    let sub = vm.store_dynamic_string(String::new());
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 119, &[sub, s3, 2, 3], None, None), ExtCallOutcome::Continue);
    assert_eq!(vm.resolve_script_string(sub, &assets, Nls::ShiftJis).as_deref(), Some("cde"));
    vm.set_pal_time(250);
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 19, &[], None, None), ExtCallOutcome::Value(25));

    // 8:27 btn_blt, 8:28/30 btn_link, 8:31/32 btn_set_tips
    let sp = sprites
        .create_rgba_sprite(32, 16, vec![200; 32 * 16 * 4], PalVec3::new(0, 0, 0), 1, "src_btn")
        .unwrap();
    vm.game_sprites.insert(4, sp);
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 8, 27, &[1, 2, 4, 100, 0, 0, 1, 32, 16, 0, 0], Some(&mut sprites), None),
        ExtCallOutcome::Value(1)
    );
    assert!(vm.game_buttons.contains_key(&(1, 2)));
    assert_eq!(call_ext(&mut vm, &assets, &points, 8, 28, &[1, 2, 5], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 8, 30, &[1, 2], None, None), ExtCallOutcome::Value(5));
    assert_eq!(call_ext(&mut vm, &assets, &points, 8, 30, &[1, 5], None, None), ExtCallOutcome::Value(2));
    assert_eq!(call_ext(&mut vm, &assets, &points, 8, 31, &[1, 2, 9], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 8, 32, &[1, 2], None, None), ExtCallOutcome::Value(9));

    // 5:8..12 + 5:13 without registered_softpal
    vm.text_state.voice_autopan_limit = 5000;
    assert_eq!(call_ext(&mut vm, &assets, &points, 5, 13, &[20], None, None), ExtCallOutcome::Value(1));
    assert_eq!(vm.registered_se_pan, 5000);
    let se_pfx = vm.store_dynamic_string("SE_".into());
    assert_eq!(call_ext(&mut vm, &assets, &points, 5, 8, &[0, se_pfx, 40, 1], None, None), ExtCallOutcome::Continue);
    assert_eq!(vm.registered_se_prefix_volume("SE_CLICK"), Some(4000));

    // 2:47 text_animation_set_mode without registered_softpal
    assert_eq!(call_ext(&mut vm, &assets, &points, 2, 47, &[1, 1, 0], None, None), ExtCallOutcome::Continue);
    assert!(vm.registered_text_animation.is_some());

    assert_eq!(vm.stack, [10]);
}

#[test]
fn bgm_play_cross_releases_full_group3_before_loading_third_track() {
    let root = std::env::temp_dir().join(format!(
        "sena_bgm_cross_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend(40u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(4u32.to_le_bytes());
    wav.extend([128; 4]);
    for name in ["BGM1.wav", "BGM2.wav", "BGM3.wav"] {
        std::fs::write(root.join(name), &wav).unwrap();
    }
    let mut resources = ResourceManager::new(&root, Nls::ShiftJis);
    let (mut assets, points) = empty_core_assets(false);
    assets.script_extcall_arities.insert((4, 4), 2);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let mut audio = AudioSystem::new(crate::audio::AudioConfig { enabled: false }).unwrap();
    vm.stack = vec![777];
    for name in ["BGM1", "BGM2", "BGM3"] {
        let h = vm.store_dynamic_string(name.into());
        vm.stack.extend([500, h]);
        let out = vm.dispatch_extcall(
            4,
            4,
            &[],
            &assets,
            &points,
            Some(&mut resources),
            None,
            None,
            Some(&mut audio),
            None,
        );
        assert_eq!(out, ExtCallOutcome::Value(1), "crossfade to {name} must succeed");
    }
    assert_eq!(vm.stack, [777]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_four_arg_bgm_play_recycles_group3_without_slot_exhaustion() {
    let root = std::env::temp_dir().join(format!(
        "sena_bgm_4arg_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend(40u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(4u32.to_le_bytes());
    wav.extend([128; 4]);
    for name in ["BGM1.wav", "BGM2.wav", "BGM3.wav", "BGM4.wav"] {
        std::fs::write(root.join(name), &wav).unwrap();
    }
    let mut resources = ResourceManager::new(&root, Nls::ShiftJis);
    let (mut assets, points) = empty_core_assets(false);
    assets.script_extcall_arities.insert((4, 0), 4);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let mut audio = AudioSystem::new(crate::audio::AudioConfig { enabled: false }).unwrap();
    vm.stack = vec![888];
    for (idx, name) in ["BGM1", "BGM2", "BGM3", "BGM4"].iter().enumerate() {
        let h = vm.store_dynamic_string((*name).into());
        let loop_flag = i32::from(idx % 2 == 0);
        // LIFO push order: loop_flag, fade_ms, fade_flag, name
        vm.stack.extend([loop_flag, 500, 1, h]);
        let out = vm.dispatch_extcall(
            4,
            0,
            &[],
            &assets,
            &points,
            Some(&mut resources),
            None,
            None,
            Some(&mut audio),
            None,
        );
        assert_eq!(out, ExtCallOutcome::Continue);
        let slot0 = vm.bgm_slots.get(&0).expect("slot 0 should be populated");
        assert_eq!(slot0.name, *name);
        assert!(slot0.playing, "4-arg bgm_play must load and play {name} without GROUP3 exhaustion");
        assert_eq!(slot0.looping, loop_flag != 0, "fade_flag must not overwrite loop_flag");
    }
    assert_eq!(vm.stack, [888]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn d3d_capability_and_debug_extcalls_match_native_contracts() {
    let (assets, points) = empty_core_assets(false);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    vm.fallback_logical_size = Some((1280, 720));
    vm.set_host_gpu_renderer(true);
    vm.stack = vec![999];

    // 18:96 Pal3DIs -> 8, 18:93/94 max texture size -> 4096, 18:95 pow2_only -> 0, 18:110 VRAM -> 512
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 96, &[], None, None), ExtCallOutcome::Value(8));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 93, &[], None, None), ExtCallOutcome::Value(4096));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 94, &[], None, None), ExtCallOutcome::Value(4096));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 95, &[], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 110, &[], None, None), ExtCallOutcome::Value(512));

    // 18:100 display mode queries: 0=count(1), 1=width(1280), 2=height(720), 3=refresh(60)
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 100, &[0, 0], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 100, &[1, 0], None, None), ExtCallOutcome::Value(1280));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 100, &[2, 0], None, None), ExtCallOutcome::Value(720));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 100, &[3, 0], None, None), ExtCallOutcome::Value(60));

    // 18:106 PalSetPow(flag) pops 1
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 106, &[0], None, None), ExtCallOutcome::Value(1));

    // 18:90 & 18:92 debug formatters pop 8 without registered_softpal
    let fmt = vm.store_dynamic_string("val=%d".into());
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 90, &[fmt, 1, 2, 3, 4, 5, 6, 7], None, None), ExtCallOutcome::Continue);
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 92, &[fmt, 1, 2, 3, 4, 5, 6, 7], None, None), ExtCallOutcome::Continue);

    // 15:0 debug_print and 15:1 messagebox pop 1
    let msg = vm.store_dynamic_string("hello".into());
    assert_eq!(call_ext(&mut vm, &assets, &points, 15, 0, &[msg], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 15, 1, &[msg], None, None), ExtCallOutcome::Value(1));

    // Software mode returns 0 for D3D capability queries
    vm.set_host_gpu_renderer(false);
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 96, &[], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 93, &[], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 94, &[], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 100, &[0, 0], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 110, &[], None, None), ExtCallOutcome::Value(0));

    assert_eq!(vm.stack, [999]);
}

#[test]
fn access_flags_update_clear_after_unlock_all_and_persist_roundtrip() {
    let root = std::env::temp_dir().join(format!(
        "sena_access_persist_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut resources = ResourceManager::new(&root, Nls::ShiftJis);
    let (mut assets, points) = empty_core_assets(false);
    assets.script_extcall_arities.insert((18, 12), 8);

    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let s = 0x0FFF_FFFF;
    let cg_a = vm.store_dynamic_string("cg_a.pgd".into());
    let cg_b = vm.store_dynamic_string("cg_b.pgd".into());
    let cg_c = vm.store_dynamic_string("cg_c.pgd".into());

    // 15:3 unlocks all and immediately persists access.bin
    vm.stack = vec![777];
    let out = vm.dispatch_extcall(15, 3, &[], &assets, &points, Some(&mut resources), None, None, None, None);
    assert_eq!(out, ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 12, &[cg_a, s, s, s, s, s, s, s], None, None), ExtCallOutcome::Value(3));

    // After 15:3, 18:14 clears NEW bit (3 -> 1) and 18:40 clears to 0
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 14, &[cg_a], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 12, &[cg_a, s, s, s, s, s, s, s], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 40, &[cg_b], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 12, &[cg_b, s, s, s, s, s, s, s], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut vm, &assets, &points, 18, 12, &[cg_c, s, s, s, s, s, s, s], None, None), ExtCallOutcome::Value(3));

    // savesystemdata (10:25) persists updated overrides too
    let out = vm.dispatch_extcall(10, 25, &[], &assets, &points, Some(&mut resources), None, None, None, None);
    assert_eq!(out, ExtCallOutcome::Value(1));
    assert_eq!(vm.stack, [777]);

    // Remove system.ini to prove access.bin loads even without system.ini
    let _ = std::fs::remove_file(portable_system_data_path(&root));

    let mut fresh = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    fresh.load_portable_system_data(&root);
    let f_a = fresh.store_dynamic_string("cg_a.pgd".into());
    let f_b = fresh.store_dynamic_string("cg_b.pgd".into());
    let f_c = fresh.store_dynamic_string("cg_c.pgd".into());
    assert_eq!(call_ext(&mut fresh, &assets, &points, 18, 12, &[f_a, s, s, s, s, s, s, s], None, None), ExtCallOutcome::Value(1));
    assert_eq!(call_ext(&mut fresh, &assets, &points, 18, 12, &[f_b, s, s, s, s, s, s, s], None, None), ExtCallOutcome::Value(0));
    assert_eq!(call_ext(&mut fresh, &assets, &points, 18, 12, &[f_c, s, s, s, s, s, s, s], None, None), ExtCallOutcome::Value(3));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn get_save_folder_and_strcat_feed_tips_csv_persistence() {
    let root = std::env::temp_dir().join(format!(
        "sena_save_folder_tips_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let utf8_csv = "\u{7532}\u{4e59}\u{4e19},\u{3042}\u{3044}\u{3046},t0s,t0b\r\n";
    std::fs::write(root.join("TIPS.CSV"), utf8_csv.as_bytes()).unwrap();

    let mut resources = ResourceManager::new(&root, Nls::ShiftJis);
    let (assets, points) = empty_core_assets(false);
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    vm.stack = vec![777];

    // 18:50 get_save_folder into dynamic string handle, then 18:59 strcat("\\tips.acc")
    let acc_path = vm.store_dynamic_string(String::new());
    let suffix = vm.store_dynamic_string("\\tips.acc".into());
    let csv_name = vm.store_dynamic_string("TIPS.CSV".into());
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 50, &[acc_path], None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 50, &[42], None, None),
        ExtCallOutcome::Value(0)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 59, &[acc_path, suffix], None, None),
        ExtCallOutcome::Continue
    );
    assert_eq!(
        vm.resolve_script_string(acc_path, &assets, Nls::ShiftJis).as_deref(),
        Some("save\\tips.acc")
    );

    // 18:82 tips_csv_read(csv_name, acc_path) -> count 1 with kana_row 0, then unlock & save
    vm.stack.extend([acc_path, csv_name]);
    assert_eq!(
        vm.dispatch_extcall(18, 82, &[], &assets, &points, Some(&mut resources), None, None, None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 83, &[0, 4, 0], None, None),
        ExtCallOutcome::Value(0)
    );
    assert_eq!(
        call_ext(&mut vm, &assets, &points, 18, 86, &[0, 5, 1], None, None),
        ExtCallOutcome::Value(0)
    );
    assert_eq!(
        vm.dispatch_extcall(18, 87, &[], &assets, &points, Some(&mut resources), None, None, None, None),
        ExtCallOutcome::Value(1)
    );
    assert!(root.join("save/sena_rs/tips/tips.acc").exists());
    assert_eq!(vm.stack, [777]);

    // Fresh VM reloads tips.acc through the same Windows-style path
    let mut fresh = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    let f_acc = fresh.store_dynamic_string("save\\tips.acc".into());
    let f_csv = fresh.store_dynamic_string("TIPS.CSV".into());
    fresh.stack.extend([f_acc, f_csv]);
    assert_eq!(
        fresh.dispatch_extcall(18, 82, &[], &assets, &points, Some(&mut resources), None, None, None, None),
        ExtCallOutcome::Value(1)
    );
    assert_eq!(
        call_ext(&mut fresh, &assets, &points, 18, 83, &[0, 5, 0], None, None),
        ExtCallOutcome::Value(1)
    );

    // has_native_slot_save stays false with only system/tips data and turns true
    // only once a real saveNNN.dat >= 512 bytes exists.
    assert!(!ScriptRuntime::has_native_slot_save(&root));
    std::fs::write(root.join("save/save000.dat"), vec![0u8; 100]).unwrap();
    assert!(!ScriptRuntime::has_native_slot_save(&root));
    std::fs::write(root.join("save/save000.dat"), vec![0u8; 512]).unwrap();
    assert!(ScriptRuntime::has_native_slot_save(&root));

    std::fs::remove_dir_all(root).unwrap();
}
