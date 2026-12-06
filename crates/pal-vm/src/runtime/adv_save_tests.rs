use super::*;

#[test]
fn title_operand_profiles_preserve_the_scene_frame_through_save_restore_and_return() {
    for title_operands in [1, 2] {
        let config = ScriptRuntimeConfig::default();
        let mut vm = ScriptRuntime::boot(12, config.clone());
        vm.text_state.initialized = true;
        vm.vars[100] = vm.store_dynamic_string("Current dialogue.".into());
        vm.vars[101] = vm.store_dynamic_string("Speaker".into());
        vm.vars[102] = vm.store_dynamic_string(String::new());
        let (mut assets, _) = tests::empty_core_assets(false);
        assets.window_title_argument_count = title_operands;
        assets.point_table = PointTable::parse(&12u32.to_le_bytes()).unwrap();
        let mut words = vec![
            u32::from_le_bytes(*b"Sv20"),
            0,
            12,
            0x1000b,
            1,
            0x10015, // caller: gosub scene; halt
            0x10020,
            0,
            0x1001f,
            0x9000_0000, // scene: pack_args(0); push arg_base
            0x10002,
            0x9000_0000,
            64,
        ];
        if title_operands == 2 {
            words.extend([0x1001f, 0]);
        }
        words.extend([0x1001f, 0x0fff_ffff, 0x10017, 0xf0002, 0]);
        for value in [0, 0x4000_0064, 0x4000_0065, 0x4000_0066] {
            words.extend([0x1001f, value]);
        }
        words.extend([
            0x10017,
            0x20002,
            0,
            0x1001e,
            0x9000_0000,
            0x10021,
            0,
            0x10018,
        ]);
        assets.script.bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        assert_eq!(
            vm.run_frame(&assets, &config).unwrap().wait_request,
            Some(WaitRequest::Click)
        );
        assert_eq!(
            vm.stack,
            [0, 0],
            "title wrapper consumed a scene frame word"
        );
        let current = vm.resumable_save_snapshot().unwrap();
        assert_eq!(current.stack, [0, 0]);
        assert_eq!(current.argument_base, 64);
        for slot in [0, 999] {
            vm.stack.extend([0, slot]);
            vm.dispatch_save_stub(0, &assets, Nls::ShiftJis, None, None);
            let bytes = encode_runtime_save_snapshot(&vm.save_state.snapshots[&slot]).unwrap();
            let decoded = decode_runtime_save_snapshot(&mut bytes.as_slice()).unwrap();
            let mut fresh = ScriptRuntime::boot(12, config.clone());
            fresh.restore_game_save(decoded, None, &assets);
            assert_eq!(
                fresh.adv_text_parts_for_render(&assets, Nls::ShiftJis).0,
                "Current dialogue."
            );
            fresh.resolve_pending_wait();
            let tick = fresh
                .run_frame(&assets, &config)
                .expect("scene epilogue must retain its call frame");
            assert!(matches!(tick.status, RuntimeStatus::Halted { .. }));
            assert!(fresh.stack.is_empty());
            assert_eq!(fresh.argument_base, 0);
        }
        vm.resolve_pending_wait();
        assert!(matches!(
            vm.run_frame(&assets, &config).unwrap().status,
            RuntimeStatus::Halted { .. }
        ));
    }
}

#[test]
fn every_adv_text_producer_saves_the_current_parked_line_and_resumes_after_it() {
    for text_index in [2, 15, 16, 17] {
        let config = ScriptRuntimeConfig::default();
        let mut vm = ScriptRuntime::boot(12, config.clone());
        vm.text_state.initialized = true;
        let (mut assets, _) = tests::empty_core_assets(false);
        for (slot, text) in [
            (100, "First dialogue."),
            (101, "Second dialogue."),
            (102, "Third dialogue."),
            (150, "Speaker"),
            (151, ""),
        ] {
            vm.vars[slot] = vm.store_dynamic_string(text.to_owned());
        }
        let mut words = vec![u32::from_le_bytes(*b"Sv20"), 0, 12];
        for (line, index) in [(0, 2), (1, text_index), (2, 2)] {
            for value in [0, 0x4000_0064 + line, 0x4000_0096, 0x4000_0097] {
                words.extend([0x1001f, value]);
            }
            words.extend([0x10017, 0x20000 | index, 0]);
        }
        words.push(0x10015);
        assets.script.bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        vm.save_state.armed = true;
        vm.save_state.checkpoint = Some(vm.capture_save_snapshot());

        assert_eq!(
            vm.run_frame(&assets, &config).unwrap().wait_request,
            Some(WaitRequest::Click)
        );
        let first = vm.resumable_save_snapshot().unwrap();
        assert_eq!(first.text_args[1], vm.vars[100]);
        vm.resolve_pending_wait();
        assert_eq!(
            vm.run_frame(&assets, &config).unwrap().wait_request,
            Some(WaitRequest::Click)
        );
        let parked_pc = vm.pc;
        let current = vm.resumable_save_snapshot().unwrap();
        assert_eq!(
            current.text_args[1], vm.vars[101],
            "text producer 2:{text_index}"
        );
        assert_eq!(current.pc, parked_pc);
        assert!(current.resume_wait_click && current.show_wait_mark);
        assert_eq!(current.history_records.len(), 2);

        // Both ordinary and quick slots must store the parked ADV context,
        // independently of the menu PC and the later save-title refresh.
        vm.pc = 0x8000;
        for slot in [0, 999] {
            vm.stack.extend([0, slot]);
            vm.dispatch_save_stub(0, &assets, Nls::ShiftJis, None, None);
            let saved = &vm.save_state.snapshots[&slot];
            let encoded = encode_runtime_save_snapshot(saved).unwrap();
            let decoded = decode_runtime_save_snapshot(&mut encoded.as_slice()).unwrap();
            let mut fresh = ScriptRuntime::boot(12, config.clone());
            fresh.restore_game_save(decoded, None, &assets);
            assert_eq!(fresh.pc, parked_pc);
            assert_eq!(fresh.text_state.last_text_value, vm.vars[101]);
            assert_eq!(
                fresh.adv_text_parts_for_render(&assets, Nls::ShiftJis).0,
                "Second dialogue."
            );
            fresh.resolve_pending_wait();
            assert_eq!(
                fresh.run_frame(&assets, &config).unwrap().wait_request,
                Some(WaitRequest::Click)
            );
            assert_eq!(
                fresh.adv_text_parts_for_render(&assets, Nls::ShiftJis).0,
                "Third dialogue."
            );
        }
    }
}

#[test]
fn auto_text_followed_by_explicit_adv_wait_advances_and_saves_current_context() {
    let config = ScriptRuntimeConfig::default();
    let mut vm = ScriptRuntime::boot(12, config.clone());
    vm.text_state.initialized = true;
    vm.text_auto_enabled = true;
    let (mut assets, _) = tests::empty_core_assets(false);
    for (slot, text) in [
        (100, "First dialogue."),
        (101, "Second dialogue."),
        (150, "Speaker"),
        (151, ""),
    ] {
        vm.vars[slot] = vm.store_dynamic_string(text.to_owned());
    }
    let mut words = vec![u32::from_le_bytes(*b"Sv20"), 0, 12];
    for value in [0, 0x4000_0064, 0x4000_0096, 0x4000_0097] {
        words.extend([0x1001f, value]);
    }
    words.extend([0x10017, 0x2000f, 0]); // text_w
    words.extend([0x1001f, u32::MAX, 0x10017, 0x70001, 0]); // wait_click(-1)
    for value in [0, 0x4000_0065, 0x4000_0096, 0x4000_0097] {
        words.extend([0x1001f, value]);
    }
    words.extend([0x10017, 0x20002, 0, 0x10015]);
    assets.script.bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    vm.save_state.armed = true;
    vm.save_state.checkpoint = Some(vm.capture_save_snapshot());

    let first = vm
        .run_frame(&assets, &config)
        .unwrap()
        .wait_request
        .unwrap();
    assert!(matches!(first, WaitRequest::AutoClickOrTime(_)));
    finish_auto_wait_without_input(first);
    vm.resolve_pending_wait();
    let explicit = vm
        .run_frame(&assets, &config)
        .unwrap()
        .wait_request
        .unwrap();
    assert!(
        matches!(explicit, WaitRequest::AutoClickOrTime(_)),
        "an explicit ADV wait after text_w must not require a click in auto mode"
    );
    let parked_pc = vm.pc;
    let current = vm.resumable_save_snapshot().unwrap();
    assert_eq!(current.pc, parked_pc);
    assert_eq!(current.text_args[1], vm.vars[100]);
    assert!(current.resume_wait_click && current.show_wait_mark);

    // A menu may save while the auto hold is active. Both native slot kinds
    // keep the visible line and restore it as a manual ADV wait.
    for slot in [0, 999] {
        vm.stack.extend([0, slot]);
        vm.dispatch_save_stub(0, &assets, Nls::ShiftJis, None, None);
        let bytes = encode_runtime_save_snapshot(&vm.save_state.snapshots[&slot]).unwrap();
        let saved = decode_runtime_save_snapshot(&mut bytes.as_slice()).unwrap();
        let mut fresh = ScriptRuntime::boot(12, config.clone());
        fresh.restore_game_save(saved, None, &assets);
        assert_eq!(fresh.pc, parked_pc);
        assert_eq!(
            fresh.adv_text_parts_for_render(&assets, Nls::ShiftJis).0,
            "First dialogue."
        );
        fresh.resolve_pending_wait();
        assert_eq!(
            fresh.run_frame(&assets, &config).unwrap().wait_request,
            Some(WaitRequest::Click)
        );
        assert_eq!(
            fresh.adv_text_parts_for_render(&assets, Nls::ShiftJis).0,
            "Second dialogue."
        );
    }
    finish_auto_wait_without_input(explicit);
    vm.resolve_pending_wait();
    let next = vm
        .run_frame(&assets, &config)
        .unwrap()
        .wait_request
        .unwrap();
    assert!(matches!(next, WaitRequest::AutoClickOrTime(_)));
    assert_eq!(
        vm.adv_text_parts_for_render(&assets, Nls::ShiftJis).0,
        "Second dialogue."
    );
    let current = vm.resumable_save_snapshot().unwrap();
    assert_eq!(current.pc, vm.pc);
    assert_eq!(current.text_args[1], vm.vars[101]);
}

fn finish_auto_wait_without_input(request: WaitRequest) {
    let WaitRequest::AutoClickOrTime(duration) = request else {
        panic!("expected an auto hold");
    };
    let mut tasks = TaskSystem::new();
    let mut sprites = SpriteSystem::new();
    let input = PalInputState::default();
    tasks
        .create_wait_click_or_time_gated(duration, true)
        .unwrap();
    tasks.set_pal_time(duration);
    tasks.process(&mut sprites, &input, false, true);
    assert!(
        tasks.has_blocking_task(),
        "voice must still gate the timeout"
    );
    tasks.process(&mut sprites, &input, false, false);
    assert!(
        !tasks.has_blocking_task(),
        "the auto hold must finish without input after voice ends"
    );
}

#[test]
fn auto_does_not_convert_hidden_or_explicitly_timed_ui_waits() {
    let mut vm = ScriptRuntime::boot(12, ScriptRuntimeConfig::default());
    vm.text_auto_enabled = true;
    vm.text_state.last_text_value = 42;
    vm.text_state.visible = false;
    vm.stack.push(-1);
    assert!(matches!(vm.dispatch_wait_ext(1), ExtCallOutcome::Value(1)));
    vm.text_state.visible = true;
    vm.stack.push(250);
    assert!(matches!(
        vm.dispatch_wait_ext(1),
        ExtCallOutcome::Wait {
            request: WaitRequest::ClickOrTime(250),
            ..
        }
    ));
    vm.stack.extend([1, -1]);
    assert!(
        matches!(
            vm.dispatch_wait_ext(0),
            ExtCallOutcome::Wait {
                request: WaitRequest::Click,
                ..
            }
        ),
        "a modal hide wait must still wait for user input"
    );
    vm.text_auto_enabled = false;
    vm.stack.push(-1);
    assert!(matches!(
        vm.dispatch_wait_ext(1),
        ExtCallOutcome::Wait {
            request: WaitRequest::Click,
            ..
        }
    ));
}
