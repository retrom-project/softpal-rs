//! Persistent registration and continuation of the native recurring VM worker.
use super::*;

#[derive(Clone, Debug, Default)]
pub(super) struct SavedThread {
    time_ms: u32,
    state: ThreadSubsystemState,
    fx_slot: Option<i32>,
}

impl ScriptRuntime {
    pub(super) fn capture_thread(&self) -> SavedThread {
        let mut state = self.thread_state.clone();
        state.ticking = false;
        let fx_slot = state.wait_sprite.or_else(|| state.wait.and_then(|wait| {
            let WaitRequest::SpriteFx(handle) = wait.request else { return None };
            self.game_sprites.iter().find_map(|(&slot, &h)| (h == handle).then_some(slot))
                .or_else(|| self.game_buttons.iter().find_map(|(&(group, index), entry)|
                    (entry.handle == handle).then_some(0x0200_0000 | group << 20 | index)))
        }));
        if let Some(wait) = state.wait.as_mut() {
            if matches!(wait.request, WaitRequest::SpriteFx(_)) {
                wait.request = WaitRequest::SpriteFx(SpriteHandle(0));
            }
        }
        SavedThread { time_ms: self.pal_time_ms, state, fx_slot }
    }

    pub(super) fn restore_thread(&mut self, saved: &SavedThread) {
        self.thread_state = saved.state.clone();
        self.thread_state.ticking = false;
        if let Some(wait) = self.thread_state.wait.as_mut() {
            wait.started_ms = wait.started_ms.wrapping_add(self.pal_time_ms.wrapping_sub(saved.time_ms));
        }
        self.thread_state.wait_sprite = saved.fx_slot;
    }
}

pub(super) fn write(out: &mut Vec<u8>, saved: &SavedThread) -> std::io::Result<()> {
    let state = &saved.state;
    write_u32(out, saved.time_ms)?;
    for value in [state.next_id, state.last_id, state.running, state.target_point, state.argument_base] {
        write_i32(out, value)?;
    }
    write_u32(out, state.target_pc.unwrap_or(u32::MAX))?;
    write_u32(out, state.active.len() as u32)?;
    for (&point, &active) in &state.active {
        write_i32(out, point)?;
        write_u32(out, u32::from(active))?;
    }
    for words in [&state.vars, &state.stack, &state.argument_stack] {
        progress_codec::write_words(out, words)?;
    }
    write_u32_vec(out, &state.call_stack)?;
    write_u32(out, u32::from(state.wait.is_some()))?;
    if let Some(wait) = state.wait {
        let (kind, argument) = match wait.request {
            WaitRequest::Frame(n) => (0, n as u32),
            WaitRequest::Time(ms) => (1, ms),
            WaitRequest::TextReveal(ms) => (2, ms),
            WaitRequest::Click => (3, 0),
            WaitRequest::ClickOrTime(ms) => (4, ms),
            WaitRequest::AutoClickOrTime(ms) => (5, ms),
            WaitRequest::SpriteFx(_) => (6, saved.fx_slot.unwrap_or(i32::MIN) as u32),
        };
        for word in [kind, argument, wait.started_ms, wait.remaining_frames as u32] {
            write_u32(out, word)?;
        }
    }
    Ok(())
}

pub(super) fn read(reader: &mut impl Read) -> std::io::Result<SavedThread> {
    let time_ms = read_u32_from(reader)?;
    let mut state = ThreadSubsystemState {
        next_id: read_i32_from(reader)?, last_id: read_i32_from(reader)?,
        running: read_i32_from(reader)?, target_point: read_i32_from(reader)?,
        argument_base: read_i32_from(reader)?, ..Default::default()
    };
    let pc = read_u32_from(reader)?;
    state.target_pc = (pc != u32::MAX).then_some(pc);
    let count = read_u32_from(reader)?;
    if count > DEFAULT_STACK_LIMIT as u32 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "too many VM workers"));
    }
    for _ in 0..count {
        let point = read_i32_from(reader)?;
        state.active.insert(point, read_u32_from(reader)? != 0);
    }
    state.vars = progress_codec::read_words(reader, DEFAULT_VAR_COUNT)?;
    state.stack = progress_codec::read_words(reader, DEFAULT_STACK_LIMIT)?;
    state.argument_stack = progress_codec::read_words(reader, DEFAULT_STACK_LIMIT)?;
    state.call_stack = read_u32_vec_capped(reader, DEFAULT_STACK_LIMIT)?;
    let mut fx_slot = None;
    if read_u32_from(reader)? != 0 {
        let kind = read_u32_from(reader)?;
        let argument = read_u32_from(reader)?;
        let request = match kind {
            0 => WaitRequest::Frame(argument as i32),
            1 => WaitRequest::Time(argument),
            2 => WaitRequest::TextReveal(argument),
            3 => WaitRequest::Click,
            4 => WaitRequest::ClickOrTime(argument),
            5 => WaitRequest::AutoClickOrTime(argument),
            6 => {
                fx_slot = (argument as i32 != i32::MIN).then_some(argument as i32);
                WaitRequest::SpriteFx(SpriteHandle(0))
            }
            _ => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid VM worker wait")),
        };
        state.wait = Some(ThreadWaitState {
            request, started_ms: read_u32_from(reader)?, remaining_frames: read_i32_from(reader)?,
        });
    }
    Ok(SavedThread { time_ms, state, fx_slot })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker_assets() -> CoreAssets {
        let (mut assets, _) = super::super::tests::empty_core_assets(false);
        // The worker increments user[0] and returns; the main PC is untouched.
        let words = [u32::from_le_bytes(*b"Sv20"), 0, 12, 0x10015,
            0x10001, 0x40000000, 0, 0x10002, 0x10000000, 1, 0x10018];
        assets.script.bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        assets.point_table = PointTable::parse(&4u32.to_le_bytes()).unwrap();
        assets
    }

    #[test]
    fn recurring_worker_keeps_polling_during_a_parked_main_wait() {
        let assets = worker_assets();
        let config = ScriptRuntimeConfig::default();
        let mut vm = ScriptRuntime::boot(12, config.clone());
        vm.stack.push(1);
        vm.dispatch_thread_stub(0, &assets.point_table);
        vm.status = RuntimeStatus::WaitClick { pc: 12 };
        for expected in 1..=3 {
            let tick = vm.run_frame(&assets, &config).unwrap();
            assert_eq!(vm.user_mem[0], expected);
            assert_eq!(tick.status, RuntimeStatus::WaitClick { pc: 12 });
            assert!(tick.wait_request.is_none());
        }
    }

    #[test]
    fn progress_roundtrip_restores_worker_registration_and_remaining_wait() {
        let assets = worker_assets();
        let config = ScriptRuntimeConfig::default();
        let mut vm = ScriptRuntime::boot(12, config.clone());
        let baseline = encode_runtime_save_snapshot(&vm.capture_save_snapshot()).unwrap().len();
        vm.stack.push(1);
        vm.dispatch_thread_stub(0, &assets.point_table);
        vm.set_pal_time(1000);
        vm.thread_state.wait = Some(ThreadWaitState::new(WaitRequest::Time(100), 960));
        let image = encode_runtime_save_snapshot(&vm.capture_save_snapshot()).unwrap();
        assert!(image.len() < baseline + 512, "zero worker banks must remain compact");
        let decoded = decode_runtime_save_snapshot(&mut image.as_slice()).unwrap();
        let mut fresh = ScriptRuntime::boot(12, config.clone());
        fresh.set_pal_time(8000);
        fresh.restore_save_snapshot(decoded);
        fresh.status = RuntimeStatus::WaitClick { pc: 12 };
        fresh.set_pal_time(8059);
        fresh.run_frame(&assets, &config).unwrap();
        assert_eq!(fresh.user_mem[0], 0);
        fresh.set_pal_time(8060);
        fresh.run_frame(&assets, &config).unwrap();
        assert_eq!(fresh.user_mem[0], 1);
        fresh.run_frame(&assets, &config).unwrap();
        assert_eq!(fresh.user_mem[0], 2);
    }
    #[test]
    fn suspended_callback_resumes_without_advancing_the_main_script() {
        let assets = worker_assets();
        let config = ScriptRuntimeConfig::default();
        let mut vm = ScriptRuntime::boot(12, config.clone());
        vm.stack.push(1);
        vm.dispatch_thread_stub(0, &assets.point_table);
        vm.status = RuntimeStatus::WaitFrame { pc: 12 };
        vm.stack.push(0);
        vm.dispatch_thread_stub(2, &assets.point_table);
        vm.run_frame(&assets, &config).unwrap();
        assert_eq!(vm.user_mem[0], 0);
        vm.stack.push(1);
        vm.dispatch_thread_stub(2, &assets.point_table);
        vm.run_frame(&assets, &config).unwrap();
        assert_eq!(vm.user_mem[0], 1);
        vm.dispatch_thread_stub(1, &assets.point_table);
        vm.run_frame(&assets, &config).unwrap();
        assert_eq!(vm.user_mem[0], 1);
        assert_eq!(vm.status, RuntimeStatus::WaitFrame { pc: 12 });
    }

    #[test]
    fn worker_raster_wait_rebinds_to_the_restored_scene_handle() {
        let assets = worker_assets();
        let config = ScriptRuntimeConfig::default();
        let mut vm = ScriptRuntime::boot(12, config.clone());
        let mut sprites = SpriteSystem::new();
        let old = sprites.create_rgba_sprite(1, 1, vec![255; 4], PalVec3::default(), 0, "").unwrap();
        vm.game_sprites.insert(7, old);
        vm.stack.push(1);
        vm.dispatch_thread_stub(0, &assets.point_table);
        vm.thread_state.wait = Some(ThreadWaitState::new(WaitRequest::SpriteFx(old), 0));
        let image = encode_runtime_save_snapshot(&vm.capture_save_snapshot()).unwrap();
        let saved = decode_runtime_save_snapshot(&mut image.as_slice()).unwrap();
        let mut fresh = ScriptRuntime::boot(12, config.clone());
        fresh.restore_save_snapshot(saved);
        // Saving again before the scene is rebuilt must keep the binding.
        let saved_again = fresh.capture_thread();
        assert_eq!(saved_again.fx_slot, Some(7));
        let new = sprites.create_rgba_sprite(1, 1, vec![255; 4], PalVec3::default(), 0, "").unwrap();
        assert_ne!(old, new);
        fresh.game_sprites.insert(7, new);
        sprites.set_sprite_fx_effect(new, 0, 2, 500);
        fresh.status = RuntimeStatus::WaitClick { pc: 12 };
        fresh.run_frame_with_resources(&assets, None, Some(&mut sprites), None, None, None, &config).unwrap();
        assert_eq!(fresh.thread_state.wait.unwrap().request, WaitRequest::SpriteFx(new));
        assert_eq!(fresh.user_mem[0], 0);
        sprites.release_sprite_fx_effect(new);
        fresh.run_frame_with_resources(&assets, None, Some(&mut sprites), None, None, None, &config).unwrap();
        assert_eq!(fresh.user_mem[0], 1);
    }

    #[test]
    fn older_native_progress_keeps_the_existing_worker_registration() {
        let assets = worker_assets();
        let config = ScriptRuntimeConfig::default();
        let mut vm = ScriptRuntime::boot(12, config);
        vm.stack.push(1);
        vm.dispatch_thread_stub(0, &assets.point_table);
        let mut snapshot = vm.capture_save_snapshot();
        snapshot.version = 16;
        snapshot.thread = SavedThread::default();
        vm.restore_save_snapshot(snapshot);
        assert_eq!(vm.thread_state.target_point, 1);
        assert_eq!(vm.thread_state.running, 1);
    }

}
